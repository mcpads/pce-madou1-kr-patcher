//! HuC6280 instruction data model.
//!
//! - [`Operation`] — mnemonic alone (95 entries). RMB/SMB/BBR/BBS carry a
//!   3-bit `bit` field (0..=7) instead of being expanded to 32 unique
//!   variants — disassembly still prints `RMB3 $80` etc by construction.
//! - [`AddrMode`] — addressing mode + operand bytes, including HuC6280
//!   specials (`BlockTransfer`, the four `Imm*` variants used by `TST`).
//! - [`Instruction`] — the decoded result (`opcode`, `op`, `mode`, `length`,
//!   `flow`). Encoding length is 1..=7 bytes; block transfers are the longest.
//! - [`FlowKind`] — static control-flow classification used by recursive
//!   disassembly and the cross-reference builder.
//!
//! Decoder and display routines live alongside this module (added in the
//! next step) and operate purely on these types.

/// Mnemonic identity. Operands live on [`AddrMode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operation {
    // ---- 6502 (NMOS) base ----
    Adc,
    And,
    Asl,
    Bcc,
    Bcs,
    Beq,
    Bit,
    Bmi,
    Bne,
    Bpl,
    Brk,
    Bvc,
    Bvs,
    Clc,
    Cld,
    Cli,
    Clv,
    Cmp,
    Cpx,
    Cpy,
    Dec,
    Dex,
    Dey,
    Eor,
    Inc,
    Inx,
    Iny,
    Jmp,
    Jsr,
    Lda,
    Ldx,
    Ldy,
    Lsr,
    Nop,
    Ora,
    Pha,
    Php,
    Pla,
    Plp,
    Rol,
    Ror,
    Rti,
    Rts,
    Sbc,
    Sec,
    Sed,
    Sei,
    Sta,
    Stx,
    Sty,
    Tax,
    Tay,
    Tsx,
    Txa,
    Txs,
    Tya,

    // ---- 65C02 additions ----
    Bra,
    Phx,
    Phy,
    Plx,
    Ply,
    Stz,
    Trb,
    Tsb,
    /// `RMBn $zp` — clear bit `n` of zero-page byte. `bit ∈ 0..=7`.
    Rmb {
        bit: u8,
    },
    /// `SMBn $zp` — set bit `n`. `bit ∈ 0..=7`.
    Smb {
        bit: u8,
    },
    /// `BBRn $zp,rel` — branch if bit `n` clear. `bit ∈ 0..=7`.
    Bbr {
        bit: u8,
    },
    /// `BBSn $zp,rel` — branch if bit `n` set. `bit ∈ 0..=7`.
    Bbs {
        bit: u8,
    },

    // ---- HuC6280 extensions ----
    /// `TAM #imm` — transfer A to MPR(s) selected by `imm`'s bits.
    Tam,
    /// `TMA #imm` — transfer MPR (single bit set in `imm`) to A.
    Tma,

    /// Block transfer: source ++, destination ++.
    Tii,
    /// Block transfer: source --, destination --.
    Tdd,
    /// Block transfer: destination fixed, source ++.
    Tin,
    /// Block transfer: destination toggles each byte, source ++.
    Tia,
    /// Block transfer: source toggles, destination ++.
    Tai,

    /// `ST0 #imm` — write `imm` to VDC register-select port (`$FF:0000`).
    St0,
    /// `ST1 #imm` — write `imm` to VDC data LSB (`$FF:0002`).
    St1,
    /// `ST2 #imm` — write `imm` to VDC data MSB (`$FF:0003`).
    St2,

    /// CPU low speed (1.79 MHz).
    Csl,
    /// CPU high speed (7.16 MHz).
    Csh,

    /// Set T flag (memory-operand mode).
    Set,

    /// Clear A.
    Cla,
    /// Clear X.
    Clx,
    /// Clear Y.
    Cly,

    /// Swap A ↔ X.
    Sax,
    /// Swap A ↔ Y.
    Say,
    /// Swap X ↔ Y.
    Sxy,

    /// `TST #imm, ...` — test memory bits against `imm`. Z/N/V are set
    /// from the memory operand; A is preserved.
    Tst,

    /// `BSR rel` — short subroutine call (signed 8-bit displacement).
    Bsr,
}

/// Addressing mode + operand bytes captured at decode time.
///
/// All multi-byte numeric operands are little-endian on the wire and stored
/// as native integers here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddrMode {
    /// No operand bytes (e.g. `CLC`, `RTS`, `INX`, `CSL`).
    Implied,
    /// `OP A` — accumulator target (e.g. `ASL A`).
    Accumulator,
    /// `#$nn`
    Immediate { imm: u8 },
    /// `$nn`
    ZeroPage { addr: u8 },
    /// `$nn,X`
    ZeroPageX { addr: u8 },
    /// `$nn,Y` — only `LDX`/`STX` use this on 6502.
    ZeroPageY { addr: u8 },
    /// `$nnnn`
    Absolute { addr: u16 },
    /// `$nnnn,X`
    AbsoluteX { addr: u16 },
    /// `$nnnn,Y`
    AbsoluteY { addr: u16 },
    /// `($nnnn)` — used by `JMP` only.
    Indirect { addr: u16 },
    /// `($nn,X)` — pre-indexed indirect.
    IndirectX { addr: u8 },
    /// `($nn),Y` — post-indexed indirect.
    IndirectY { addr: u8 },
    /// `($nn)` — 65C02 zero-page indirect.
    ZpIndirect { addr: u8 },
    /// `($nnnn,X)` — 65C02 absolute indexed indirect (used by `JMP`).
    AbsIndirectX { addr: u16 },
    /// Signed 8-bit branch displacement (relative to next instruction).
    Relative { offset: i8 },

    /// `$zp,rel` for `BBRn` / `BBSn` (bit number is on [`Operation`]).
    ZpRel { addr: u8, offset: i8 },

    /// HuC6280 block transfer operand (6 bytes after opcode):
    /// source pointer, destination pointer, length in bytes.
    BlockTransfer { src: u16, dst: u16, len: u16 },

    /// `TST #imm, $zp`
    ImmZeroPage { imm: u8, addr: u8 },
    /// `TST #imm, $zp,X`
    ImmZeroPageX { imm: u8, addr: u8 },
    /// `TST #imm, $abs`
    ImmAbsolute { imm: u8, addr: u16 },
    /// `TST #imm, $abs,X`
    ImmAbsoluteX { imm: u8, addr: u16 },
}

impl AddrMode {
    /// Number of operand bytes following the opcode (0..=6).
    pub fn operand_bytes(&self) -> u8 {
        match self {
            AddrMode::Implied | AddrMode::Accumulator => 0,
            AddrMode::Immediate { .. }
            | AddrMode::ZeroPage { .. }
            | AddrMode::ZeroPageX { .. }
            | AddrMode::ZeroPageY { .. }
            | AddrMode::IndirectX { .. }
            | AddrMode::IndirectY { .. }
            | AddrMode::ZpIndirect { .. }
            | AddrMode::Relative { .. } => 1,
            AddrMode::Absolute { .. }
            | AddrMode::AbsoluteX { .. }
            | AddrMode::AbsoluteY { .. }
            | AddrMode::Indirect { .. }
            | AddrMode::AbsIndirectX { .. }
            | AddrMode::ZpRel { .. }
            | AddrMode::ImmZeroPage { .. }
            | AddrMode::ImmZeroPageX { .. } => 2,
            AddrMode::ImmAbsolute { .. } | AddrMode::ImmAbsoluteX { .. } => 3,
            AddrMode::BlockTransfer { .. } => 6,
        }
    }
}

/// Static control-flow classification used by the recursive disassembler
/// and the cross-reference builder.
///
/// Flow targets are absolute, post-decode addresses (relative branches are
/// resolved at decode time using the instruction's PC and length).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowKind {
    /// Execution continues at PC + length.
    Sequential,
    /// Unconditional jump to a known address (`JMP $nnnn`, `BRA rel`).
    Branch { target: u16 },
    /// Branch that may be taken; otherwise falls through.
    BranchConditional { target: u16 },
    /// Subroutine call with a known static target (`JSR $nnnn`, `BSR rel`).
    /// Execution after `RTS` resumes at PC + length.
    Call { target: u16 },
    /// Indirect unconditional jump (`JMP ($nnnn)`, `JMP ($nnnn,X)`).
    /// No static target; recursive disassembly stops here.
    IndirectJump,
    /// Return from subroutine (`RTS`) or interrupt (`RTI`).
    Return,
    /// Software interrupt (`BRK`) — pushes PC + 2 and vectors via `$FFF6/7`.
    SoftwareInterrupt,
}

/// One decoded HuC6280 instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instruction {
    /// First byte of the instruction.
    pub opcode: u8,
    /// Mnemonic.
    pub op: Operation,
    /// Addressing mode and operand data.
    pub mode: AddrMode,
    /// Total encoded length in bytes (1..=7).
    pub length: u8,
    /// Static control-flow classification.
    pub flow: FlowKind,
}

impl Instruction {
    /// Convenience: the instruction's PC-relative successor (where execution
    /// would resume after fall-through, before any branch is taken).
    pub fn fallthrough_pc(&self, pc: u16) -> u16 {
        pc.wrapping_add(self.length as u16)
    }
}

#[cfg(test)]
#[path = "instruction_tests.rs"]
mod tests;
