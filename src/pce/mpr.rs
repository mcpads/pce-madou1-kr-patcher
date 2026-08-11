//! Static abstract interpreter for the HuC6280 MPR (Memory Page Register) bank
//! and the accumulator.
//!
//! The HuC6280 has eight 8-bit MPRs (`MPR0..MPR7`) that map the CPU's 16-bit
//! logical address space onto a 21-bit physical space in 8 KB pages:
//!
//! - `$0000-$1FFF` → MPR0 (mask `%00000001`)
//! - `$2000-$3FFF` → MPR1 (mask `%00000010`)
//! - …
//! - `$E000-$FFFF` → MPR7 (mask `%10000000`)
//!
//! `TAM #imm` writes A into every MPR whose bit is set in `imm` (so
//! `TAM #$FF` loads all eight at once with the same value). `TMA #imm`
//! reads MPR[i] into A when exactly one bit `i` is set; multiple bits is
//! undefined hardware behaviour and is modelled here as an unknown A.
//!
//! The interpreter is *intra-procedural*: subroutine calls do not
//! propagate side effects from the callee into the caller's successor
//! state — A is conservatively cleared at call sites and the MPR bank is
//! preserved. This is enough for the common pattern
//!
//! ```text
//!     LDA #$f8
//!     TAM #$02     ; → MPR1 = $f8 (work RAM)
//!     LDA #$01
//!     TAM #$08     ; → MPR3 = $01
//!     ...
//! ```
//!
//! where the dataflow we want to recover is *contained* inside one
//! routine. Cross-procedure analysis is intentionally out of scope.

use std::collections::{BTreeMap, VecDeque};

use super::instruction::{AddrMode, FlowKind, Instruction, Operation};

/// Static reasoning state for the eight MPRs and the accumulator.
///
/// Every field is `Option<u8>`: `None` means "could be anything" (e.g. two
/// branches reached this instruction with different concrete values, or the
/// previous instruction loaded A from memory). Concrete values flow through
/// `LDA #imm` → `TAM` and `TMA` → `A`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MprState {
    /// `mpr[i]` is the inferred value of `MPRi` (8 KB physical-page index).
    pub mpr: [Option<u8>; 8],
    /// Inferred A register value, or `None` if not statically known.
    pub a: Option<u8>,
}

impl MprState {
    /// All-unknown state. Use this when boot defaults are not known.
    pub const fn unknown() -> Self {
        Self {
            mpr: [None; 8],
            a: None,
        }
    }

    /// Lattice join: agree-or-`None`. Used to merge dataflow at points
    /// where multiple predecessors meet (e.g. branch fall-through +
    /// branch target).
    pub fn join(&self, other: &Self) -> Self {
        let mut mpr = [None; 8];
        // i 가 self.mpr[i] 와 other.mpr[i] 양쪽 인덱스로 사용 — iterator 변환 시 가독성 손실.
        #[allow(clippy::needless_range_loop)]
        for i in 0..8 {
            mpr[i] = match (self.mpr[i], other.mpr[i]) {
                (Some(a), Some(b)) if a == b => Some(a),
                _ => None,
            };
        }
        let a = match (self.a, other.a) {
            (Some(x), Some(y)) if x == y => Some(x),
            _ => None,
        };
        Self { mpr, a }
    }

    /// Map a 16-bit logical PC onto a 21-bit physical byte address using
    /// the inferred MPR. Returns `None` if the relevant MPR is unknown.
    pub fn physical_byte(&self, logical: u16) -> Option<u32> {
        let page = (logical >> 13) as usize & 0b111;
        let offset = (logical as u32) & 0x1FFF;
        let bank = self.mpr[page]? as u32;
        Some((bank << 13) | offset)
    }
}

impl Default for MprState {
    fn default() -> Self {
        Self::unknown()
    }
}

/// Compute the next [`MprState`] after executing `inst`.
///
/// Conservative — anything that could touch A in a way we can't track is
/// modelled as `a = None`. MPRs are only written by `TAM`. Other
/// instructions preserve the bank.
pub fn apply(state: &MprState, inst: &Instruction) -> MprState {
    let mut next = *state;
    match inst.op {
        // ---- MPR-touching instructions ----
        Operation::Tam => {
            if let AddrMode::Immediate { imm } = inst.mode {
                let value = state.a;
                for i in 0..8 {
                    if imm & (1 << i) != 0 {
                        next.mpr[i] = value;
                    }
                }
            }
            // Mode anomaly is impossible for a real decoded TAM, but be safe.
        }
        Operation::Tma => {
            if let AddrMode::Immediate { imm } = inst.mode {
                next.a = if imm.count_ones() == 1 {
                    let i = imm.trailing_zeros() as usize;
                    state.mpr[i]
                } else {
                    // Multiple bits or zero bits → undefined. Treat as unknown.
                    None
                };
            } else {
                next.a = None;
            }
        }

        // ---- A-defining instructions ----
        Operation::Lda => {
            next.a = if let AddrMode::Immediate { imm } = inst.mode {
                Some(imm)
            } else {
                None
            };
        }
        // Inter-register transfers / clears that overwrite A.
        Operation::Txa | Operation::Tya | Operation::Pla => {
            // X / Y / stack contents are not tracked.
            next.a = None;
        }
        Operation::Cla => {
            next.a = Some(0);
        }
        // Swaps that change A's value.
        Operation::Sax | Operation::Say => {
            // We don't track X or Y, so the post-swap A is unknown.
            next.a = None;
        }
        // Arithmetic / logic always modify A regardless of where the
        // second operand comes from (`ADC #imm`, `AND $abs`, etc.).
        Operation::Adc | Operation::Sbc | Operation::And | Operation::Ora | Operation::Eor => {
            next.a = None;
        }
        // Shifts and INC/DEC only touch A when the addressing mode is
        // the implicit accumulator (`ASL A`, `INC A`); memory variants
        // (`ASL $80`, `INC $80`) leave A alone.
        Operation::Asl
        | Operation::Lsr
        | Operation::Rol
        | Operation::Ror
        | Operation::Inc
        | Operation::Dec => {
            if matches!(inst.mode, AddrMode::Accumulator) {
                next.a = None;
            }
        }

        // ---- Flow / unrelated to A ----
        // A subroutine call (JSR/BSR) returns with A potentially clobbered.
        // This is the intra-procedural assumption: we don't know what the
        // callee does, so we conservatively forget A on the fall-through
        // edge. (The call target itself is analysed independently.)
        Operation::Jsr | Operation::Bsr => {
            next.a = None;
        }

        // Everything else preserves A and the MPR bank: stores, branches,
        // CMP/BIT/TST, stack pushes, flag manipulation, block transfers
        // (which copy memory but don't touch A), VDC stores (ST0/1/2),
        // CSL/CSH, NOP, RTS/RTI, BRK, etc.
        _ => {}
    }
    next
}

/// Run a forward dataflow over the instructions reached by recursive
/// disassembly and compute the most-conservative `MprState` at every PC.
///
/// `entry_points` are the PCs at which `initial` is the assumed live-in
/// state. Every other PC starts with no information; it gets a state only
/// when at least one predecessor reaches it. PCs that are never reachable
/// from any entry remain absent from the result.
///
/// The lattice — eight `Option<u8>` MPRs plus one `Option<u8>` A — is
/// finite, so a worklist fixpoint that only re-queues successors when
/// the join changes the in-state always terminates.
pub fn analyze(
    initial: MprState,
    instructions: &BTreeMap<u16, Instruction>,
    entry_points: &[u16],
) -> BTreeMap<u16, MprState> {
    let mut in_state: BTreeMap<u16, MprState> = BTreeMap::new();
    let mut queue: VecDeque<u16> = VecDeque::new();

    for &ep in entry_points {
        if instructions.contains_key(&ep) {
            in_state.insert(ep, initial);
            queue.push_back(ep);
        }
    }

    while let Some(pc) = queue.pop_front() {
        let inst = match instructions.get(&pc) {
            Some(i) => i,
            None => continue,
        };
        let cur = in_state[&pc];
        let next_state = apply(&cur, inst);

        for succ in successors(pc, inst) {
            // Only propagate to PCs that we actually have decoded.
            if !instructions.contains_key(&succ) {
                continue;
            }
            let merged = match in_state.get(&succ) {
                Some(existing) => existing.join(&next_state),
                None => next_state,
            };
            let changed = match in_state.get(&succ) {
                Some(existing) => *existing != merged,
                None => true,
            };
            if changed {
                in_state.insert(succ, merged);
                queue.push_back(succ);
            }
        }
    }

    in_state
}

/// Successor PCs for `inst` at `pc`, intra-procedurally.
///
/// - `Sequential` / `BranchConditional` / `SoftwareInterrupt` → fall-through
/// - `Branch` → branch target only (no fall-through)
/// - `BranchConditional` → fall-through + target
/// - `Call` → fall-through (we model the caller continuing past the call;
///   the callee is reachable as its own entry but its side effects are
///   *not* propagated back. See module docs.)
/// - `Return` / `IndirectJump` → no static successor
fn successors(pc: u16, inst: &Instruction) -> Vec<u16> {
    let next = pc.wrapping_add(inst.length as u16);
    match inst.flow {
        FlowKind::Sequential => vec![next],
        FlowKind::Branch { target } => vec![target],
        FlowKind::BranchConditional { target } => vec![target, next],
        FlowKind::Call { .. } => vec![next],
        FlowKind::IndirectJump => vec![],
        FlowKind::Return => vec![],
        FlowKind::SoftwareInterrupt => vec![next],
    }
}

#[cfg(test)]
#[path = "mpr_tests.rs"]
mod tests;
