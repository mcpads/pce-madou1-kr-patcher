//! Recursive (control-flow-following) disassembler.
//!
//! Starts from one or more entry points and walks the program graph,
//! visiting only addresses that are reachable through static control
//! flow. Compared to [`crate::pce::linear`], this avoids decoding
//! interleaved data tables as code at the cost of missing code that is
//! only reachable through indirect jumps or computed addresses.
//!
//! Targets that fall outside the supplied byte slice are recorded as
//! "external" but not followed; indirect jumps are recorded as
//! unresolved and the path is dropped (recursive sweep can resume from
//! that PC if the user supplies it as another entry point).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::decode::{DecodeError, decode};
use super::instruction::{FlowKind, Instruction};

/// Result of a recursive sweep.
#[derive(Debug, Default, Clone)]
pub struct RecursiveResult {
    /// Reachable instructions, keyed by virtual PC.
    pub instructions: BTreeMap<u16, Instruction>,
    /// Branch / call targets that fall outside the supplied byte range.
    /// Useful to spot calls into ROM banks (e.g. `$E000+` System Card BIOS)
    /// that were not part of the input.
    pub external_targets: BTreeSet<u16>,
    /// PCs of indirect jumps (`JMP ($nnnn)` / `JMP ($nnnn,X)`) — unresolved
    /// statically.
    pub indirect_jumps: BTreeSet<u16>,
    /// Bytes that we tried to decode but the slice was too short. Useful
    /// to flag mid-call truncation.
    pub truncations: BTreeSet<u16>,
    /// Entry points fed into the sweep (for reporting).
    pub entry_points: BTreeSet<u16>,
}

impl RecursiveResult {
    /// PCs covered by any decoded instruction (i.e. every byte that is
    /// known-code, expanded by instruction length).
    pub fn covered_bytes(&self) -> BTreeSet<u16> {
        let mut out = BTreeSet::new();
        for (&pc, inst) in &self.instructions {
            for i in 0..inst.length as u16 {
                out.insert(pc.wrapping_add(i));
            }
        }
        out
    }
}

/// Disassemble starting from each entry point, following static control flow.
///
/// `data` is interpreted as `data[i]` corresponding to virtual PC
/// `base_pc.wrapping_add(i as u16)`. Addresses outside `[base_pc, base_pc + data.len())`
/// are *not* decoded — they are recorded in [`RecursiveResult::external_targets`].
pub fn disassemble<I: IntoIterator<Item = u16>>(
    data: &[u8],
    base_pc: u16,
    entry_points: I,
) -> RecursiveResult {
    let mut result = RecursiveResult::default();
    let mut queue: VecDeque<u16> = VecDeque::new();
    let mut seen: BTreeSet<u16> = BTreeSet::new();

    for ep in entry_points {
        result.entry_points.insert(ep);
        queue.push_back(ep);
    }

    while let Some(pc) = queue.pop_front() {
        if !seen.insert(pc) {
            continue;
        }

        let offset = match pc_to_offset(pc, base_pc, data.len()) {
            Some(o) => o,
            None => {
                result.external_targets.insert(pc);
                continue;
            }
        };

        match decode(&data[offset..], pc) {
            Ok(inst) => {
                result.instructions.insert(pc, inst);
                push_successors(&inst, pc, &mut queue);
            }
            Err(DecodeError::Truncated { .. }) => {
                result.truncations.insert(pc);
            }
        }
    }

    // Mark indirect jumps in their own set after the sweep.
    for (&pc, inst) in &result.instructions {
        if matches!(inst.flow, FlowKind::IndirectJump) {
            result.indirect_jumps.insert(pc);
        }
    }

    result
}

fn pc_to_offset(pc: u16, base_pc: u16, len: usize) -> Option<usize> {
    let delta = pc.wrapping_sub(base_pc) as usize;
    if delta < len { Some(delta) } else { None }
}

fn push_successors(inst: &Instruction, pc: u16, queue: &mut VecDeque<u16>) {
    let next = pc.wrapping_add(inst.length as u16);
    match inst.flow {
        FlowKind::Sequential => queue.push_back(next),
        FlowKind::Branch { target } => queue.push_back(target),
        FlowKind::BranchConditional { target } => {
            queue.push_back(target);
            queue.push_back(next);
        }
        FlowKind::Call { target } => {
            queue.push_back(target);
            queue.push_back(next);
        }
        FlowKind::IndirectJump => { /* no static successor */ }
        FlowKind::Return => { /* end of block */ }
        FlowKind::SoftwareInterrupt => {
            // BRK pushes PC+2; the IRQ handler skips the signature byte and
            // returns there. `next` is already PC + length (=2) so this lands
            // past the signature byte, matching hardware.
            queue.push_back(next);
        }
    }
}

#[cfg(test)]
#[path = "recursive_tests.rs"]
mod tests;
