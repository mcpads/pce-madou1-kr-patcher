//! Cross-reference index over a set of decoded instructions.
//!
//! A cross-reference (XRef) is an edge between two virtual addresses:
//! the source instruction's PC, and the address it touches (a branch /
//! call target, or a memory operand). [`XRefDb`] holds both directions
//! ("who references X?" and "what does Y reference?") so queries like
//! "find every caller of $E003" or "everything that loads from $2000"
//! are O(log N) lookups instead of full sweeps.
//!
//! Built from a [`BTreeMap<u16, Instruction>`] (the recursive sweep's
//! output) — one [`XRef`] per code/data target the instruction touches.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::instruction::{AddrMode, FlowKind, Instruction};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum XRefKind {
    /// Unconditional branch / `JMP $abs` / `BRA`.
    Branch,
    /// Conditional branch (`Bcc`, `BBR`/`BBS`).
    BranchConditional,
    /// Subroutine call (`JSR`, `BSR`).
    Call,
    /// Read from a 16-bit absolute address (e.g. `LDA $1234`).
    DataLoad,
    /// Write to a 16-bit absolute address (e.g. `STA $1234`, `STZ $1234`).
    DataStore,
    /// Read-modify-write at a 16-bit absolute address (e.g. `INC $1234`,
    /// `ASL $1234`, `TRB $1234`, `ROL $1234,X`).
    DataReadWrite,
    /// Block transfer endpoint (source / destination of `TII` etc.).
    BlockTransferEndpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XRef {
    pub from: u16,
    pub to: u16,
    pub kind: XRefKind,
}

#[derive(Debug, Default, Clone)]
pub struct XRefDb {
    to_xrefs: HashMap<u16, Vec<XRef>>,
    from_xrefs: HashMap<u16, Vec<XRef>>,
    code_targets: BTreeSet<u16>,
    data_targets: BTreeSet<u16>,
}

impl XRefDb {
    pub fn add(&mut self, xref: XRef) {
        self.to_xrefs.entry(xref.to).or_default().push(xref);
        self.from_xrefs.entry(xref.from).or_default().push(xref);
        match xref.kind {
            XRefKind::Branch | XRefKind::BranchConditional | XRefKind::Call => {
                self.code_targets.insert(xref.to);
            }
            XRefKind::DataLoad
            | XRefKind::DataStore
            | XRefKind::DataReadWrite
            | XRefKind::BlockTransferEndpoint => {
                self.data_targets.insert(xref.to);
            }
        }
    }

    /// All references *to* `addr` (anyone calling/jumping/touching it).
    pub fn xrefs_to(&self, addr: u16) -> &[XRef] {
        self.to_xrefs
            .get(&addr)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// All references *from* the instruction at `pc`.
    pub fn xrefs_from(&self, pc: u16) -> &[XRef] {
        self.from_xrefs
            .get(&pc)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Subroutine entry points reachable through any `Call` xref.
    pub fn callers(&self, target: u16) -> Vec<u16> {
        self.xrefs_to(target)
            .iter()
            .filter(|x| x.kind == XRefKind::Call)
            .map(|x| x.from)
            .collect()
    }

    pub fn code_targets(&self) -> &BTreeSet<u16> {
        &self.code_targets
    }

    pub fn data_targets(&self) -> &BTreeSet<u16> {
        &self.data_targets
    }

    pub fn is_empty(&self) -> bool {
        self.to_xrefs.is_empty()
    }
}

/// Build an [`XRefDb`] from a map of decoded instructions.
///
/// Code targets come from each instruction's [`FlowKind`]; data targets
/// come from absolute / absolute-indexed memory operands. Zero-page
/// references and immediates are ignored — they are usually too noisy to
/// be useful for cross-reference queries.
pub fn build(instructions: &BTreeMap<u16, Instruction>) -> XRefDb {
    let mut db = XRefDb::default();
    for (&pc, inst) in instructions {
        // 1. Code references derived from FlowKind.
        match inst.flow {
            FlowKind::Branch { target } => db.add(XRef {
                from: pc,
                to: target,
                kind: XRefKind::Branch,
            }),
            FlowKind::BranchConditional { target } => db.add(XRef {
                from: pc,
                to: target,
                kind: XRefKind::BranchConditional,
            }),
            FlowKind::Call { target } => db.add(XRef {
                from: pc,
                to: target,
                kind: XRefKind::Call,
            }),
            FlowKind::Sequential
            | FlowKind::IndirectJump
            | FlowKind::Return
            | FlowKind::SoftwareInterrupt => {}
        }

        // 2. Data references derived from the addressing mode.
        for (target, kind) in mem_xrefs(inst) {
            db.add(XRef {
                from: pc,
                to: target,
                kind,
            });
        }
    }
    db
}

/// Yield (target, kind) for every absolute memory location the instruction
/// touches as data. Ignores zero-page and (zp,X)/(zp),Y forms — they
/// aren't statically resolvable to a single 16-bit address.
fn mem_xrefs(inst: &Instruction) -> Vec<(u16, XRefKind)> {
    use super::instruction::Operation::*;
    let mut out = Vec::new();

    // Block transfers are handled first — they're not loads/stores in the
    // 6502 sense but they always touch two absolute endpoints.
    if let AddrMode::BlockTransfer { src, dst, .. } = inst.mode {
        out.push((src, XRefKind::BlockTransferEndpoint));
        out.push((dst, XRefKind::BlockTransferEndpoint));
        return out;
    }

    let load_or_store_kind = match inst.op {
        // Pure loads.
        Lda | Ldx | Ldy | Cmp | Cpx | Cpy | Bit => XRefKind::DataLoad,
        // Pure stores.
        Sta | Stx | Sty | Stz => XRefKind::DataStore,
        // Read-modify-write.
        Asl | Lsr | Rol | Ror | Inc | Dec | Trb | Tsb => XRefKind::DataReadWrite,
        // TST #imm,abs[,X] reads memory and updates flags only.
        Tst => XRefKind::DataLoad,
        // Anything else: try to classify by addressing mode (e.g. AND $1234
        // is a load-and-discard, treat as DataLoad).
        And | Ora | Eor | Adc | Sbc => XRefKind::DataLoad,
        _ => return out,
    };

    if let AddrMode::Absolute { addr }
    | AddrMode::AbsoluteX { addr }
    | AddrMode::AbsoluteY { addr }
    | AddrMode::ImmAbsolute { addr, .. }
    | AddrMode::ImmAbsoluteX { addr, .. } = inst.mode
    {
        out.push((addr, load_or_store_kind));
    }

    out
}

#[cfg(test)]
#[path = "xref_tests.rs"]
mod tests;
