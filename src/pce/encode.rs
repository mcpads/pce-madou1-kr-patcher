//! HuC6280 instruction encoder.
//!
//! Inverse of [`super::decode`] — turns a fully-resolved [`Instruction`] back
//! into the raw byte sequence it was decoded from. Used by the Korean PoC ASM
//! hook patcher: small synthesized instruction streams (~30 lines) get encoded
//! to bytes and stitched into the existing ROM image.
//!
//! Inverse contract: for any input `bytes` of length 1..=7 that
//! [`super::decode::decode`] accepts at PC `pc`, the following holds —
//!
//! ```text
//! let inst = decode(bytes, pc).unwrap();
//! let re   = encode(&inst, pc).unwrap();
//! assert_eq!(re.as_slice(), &bytes[..inst.length as usize]);
//! ```
//!
//! Additionally `decode(encode(inst, pc), pc) == inst` for any `Instruction`
//! that this encoder accepts (i.e. the `(Operation, AddrMode)` pair is one of
//! the 256 mappings from the decoder matrix; the four undefined `Nop` slots
//! all alias to the canonical 1-byte `EA` `Nop`).
//!
//! NOTE: the decoder maps several distinct opcodes (`0x0B`, `0x1B`, `0x2B`,
//! `0x33`, `0x3B`, `0x4B`, `0x5B`, `0x5C`, `0x6B`, `0x7B`, `0x8B`, `0x9B`,
//! `0xAB`, `0xBB`, `0xCB`, `0xDB`, `0xDC`, `0xE2`, `0xEA`, `0xEB`, `0xFB`,
//! `0xFC`) all to `(Nop, Implied)`. The encoder always emits the canonical
//! `0xEA` for that pair; decoding it again yields the same `Instruction`, but
//! the raw byte differs from the input if the original opcode was an
//! "undefined" alias. See [`opcode_for`] for the full table.

use thiserror::Error;

use super::instruction::{AddrMode, Instruction, Operation};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EncodeError {
    #[error("operation {op} cannot use addressing mode {mode}")]
    InvalidOperandPair { op: String, mode: String },
    #[error("relative branch offset {offset} from PC ${pc:04X} doesn't reach target ${target:04X}")]
    BranchOutOfRange { pc: u16, offset: i8, target: u16 },
    #[error("RMB/SMB/BBR/BBS bit field {bit} out of range (0..=7)")]
    InvalidBitIndex { bit: u8 },
}

/// Encode a single decoded instruction back to its raw byte sequence.
///
/// `pc` is currently used only for error reporting on relative branches; the
/// stored offset on [`AddrMode::Relative`] / [`AddrMode::ZpRel`] is already an
/// `i8`, so it is by construction in range. We still take `pc` as a parameter
/// for symmetry with [`super::decode::decode`] and to make future validation
/// (e.g. cross-checking a target) easy to add.
///
/// The returned vector has length `inst.length` (1..=7).
pub fn encode(inst: &Instruction, pc: u16) -> Result<Vec<u8>, EncodeError> {
    let opcode = opcode_for(inst.op, &inst.mode)?;
    let mut out = Vec::with_capacity(inst.length as usize);
    out.push(opcode);
    encode_operands(&inst.mode, &mut out, pc)?;
    // BRK is encoded as opcode + signature byte (zero) so the on-disk length
    // is 2 even though the addressing mode is Implied. Match the decoder.
    if matches!(inst.op, Operation::Brk) && out.len() == 1 {
        out.push(0);
    }

    debug_assert_eq!(
        out.len(),
        inst.length as usize,
        "encoder length disagrees with Instruction.length for {:?} {:?}",
        inst.op,
        inst.mode
    );
    Ok(out)
}

/// Encode a sequence of instructions starting at `base_pc`, concatenating
/// their bytes. Each instruction's PC is advanced by its predecessor's
/// `length` field — we trust the caller's `Instruction` values rather than
/// recomputing length from the mode.
pub fn encode_sequence(insts: &[Instruction], base_pc: u16) -> Result<Vec<u8>, EncodeError> {
    let mut out = Vec::new();
    let mut pc = base_pc;
    for inst in insts {
        let bytes = encode(inst, pc)?;
        pc = pc.wrapping_add(inst.length as u16);
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

/// Encode a single instruction and verify that any relative branch reaches
/// `intended_target`. Used by ASM-hook patchers where the caller knows the
/// absolute target address and wants the encoder to catch off-by-one errors
/// in the synthesised `i8` displacement.
///
/// Non-branch instructions are encoded identically to [`encode`]; the
/// `intended_target` argument is ignored for them.
pub fn encode_instruction_with_validation(
    inst: &Instruction,
    pc: u16,
    intended_target: u16,
) -> Result<Vec<u8>, EncodeError> {
    if let Some(actual) = relative_branch_target(inst, pc)
        && actual != intended_target
    {
        let offset = match inst.mode {
            AddrMode::Relative { offset } | AddrMode::ZpRel { offset, .. } => offset,
            _ => unreachable!("relative_branch_target only returns Some for relative modes"),
        };
        return Err(EncodeError::BranchOutOfRange {
            pc,
            offset,
            target: intended_target,
        });
    }
    encode(inst, pc)
}

/// Resolve the absolute target a relative-branch instruction would jump to
/// when placed at `pc`. Returns `None` for non-branch instructions.
fn relative_branch_target(inst: &Instruction, pc: u16) -> Option<u16> {
    let offset = match inst.mode {
        AddrMode::Relative { offset } | AddrMode::ZpRel { offset, .. } => offset,
        _ => return None,
    };
    Some(
        pc.wrapping_add(inst.length as u16)
            .wrapping_add(offset as i16 as u16),
    )
}

/// Validate that `bit` is in 0..=7. Used for `RMB`/`SMB`/`BBR`/`BBS`.
fn check_bit(bit: u8) -> Result<u8, EncodeError> {
    if bit > 7 {
        Err(EncodeError::InvalidBitIndex { bit })
    } else {
        Ok(bit)
    }
}

/// Build an [`EncodeError::InvalidOperandPair`] from an `(Operation, AddrMode)`
/// pair using their `Debug` representation — the messages aren't displayed
/// verbatim to end users, this is internal dev-tooling.
fn invalid_pair(op: Operation, mode: &AddrMode) -> EncodeError {
    EncodeError::InvalidOperandPair {
        op: format!("{op:?}"),
        mode: format!("{mode:?}"),
    }
}

/// Inverse of the 256-entry opcode matrix in [`super::decode::decode_op`].
///
/// For each `(Operation, AddrMode)` pair that the decoder produces, return the
/// canonical opcode byte that would have decoded to it. Pairs that the
/// decoder never emits return [`EncodeError::InvalidOperandPair`].
///
/// The single non-injective case is `(Nop, Implied)`: 22 distinct decoder
/// slots all map to it, but we always return the canonical `0xEA`.
fn opcode_for(op: Operation, mode: &AddrMode) -> Result<u8, EncodeError> {
    use Operation::*;

    // Convenience helpers for "this op only takes this one mode".
    macro_rules! only {
        ($expected:pat, $byte:expr) => {
            match mode {
                $expected => Ok($byte),
                _ => Err(invalid_pair(op, mode)),
            }
        };
    }

    match op {
        // ---------- Implied-only mnemonics ----------
        Brk => only!(AddrMode::Implied, 0x00),
        Php => only!(AddrMode::Implied, 0x08),
        Clc => only!(AddrMode::Implied, 0x18),
        Plp => only!(AddrMode::Implied, 0x28),
        Sec => only!(AddrMode::Implied, 0x38),
        Rti => only!(AddrMode::Implied, 0x40),
        Pha => only!(AddrMode::Implied, 0x48),
        Cli => only!(AddrMode::Implied, 0x58),
        Phy => only!(AddrMode::Implied, 0x5A),
        Rts => only!(AddrMode::Implied, 0x60),
        Pla => only!(AddrMode::Implied, 0x68),
        Sei => only!(AddrMode::Implied, 0x78),
        Ply => only!(AddrMode::Implied, 0x7A),
        Dey => only!(AddrMode::Implied, 0x88),
        Txa => only!(AddrMode::Implied, 0x8A),
        Tya => only!(AddrMode::Implied, 0x98),
        Txs => only!(AddrMode::Implied, 0x9A),
        Tay => only!(AddrMode::Implied, 0xA8),
        Tax => only!(AddrMode::Implied, 0xAA),
        Clv => only!(AddrMode::Implied, 0xB8),
        Tsx => only!(AddrMode::Implied, 0xBA),
        Iny => only!(AddrMode::Implied, 0xC8),
        Dex => only!(AddrMode::Implied, 0xCA),
        Cld => only!(AddrMode::Implied, 0xD8),
        Phx => only!(AddrMode::Implied, 0xDA),
        Inx => only!(AddrMode::Implied, 0xE8),
        Sed => only!(AddrMode::Implied, 0xF8),
        Plx => only!(AddrMode::Implied, 0xFA),

        // PCE-extension implied-only.
        Sxy => only!(AddrMode::Implied, 0x02),
        Sax => only!(AddrMode::Implied, 0x22),
        Say => only!(AddrMode::Implied, 0x42),
        Csl => only!(AddrMode::Implied, 0x54),
        Cla => only!(AddrMode::Implied, 0x62),
        Clx => only!(AddrMode::Implied, 0x82),
        Cly => only!(AddrMode::Implied, 0xC2),
        Csh => only!(AddrMode::Implied, 0xD4),
        Set => only!(AddrMode::Implied, 0xF4),

        // Canonical NOP byte. The decoder maps 22 different opcodes to this
        // pair; we always emit 0xEA.
        Nop => only!(AddrMode::Implied, 0xEA),

        // ---------- Immediate-only ST0/1/2, TMA, TAM ----------
        St0 => only!(AddrMode::Immediate { .. }, 0x03),
        St1 => only!(AddrMode::Immediate { .. }, 0x13),
        St2 => only!(AddrMode::Immediate { .. }, 0x23),
        Tma => only!(AddrMode::Immediate { .. }, 0x43),
        Tam => only!(AddrMode::Immediate { .. }, 0x53),

        // ---------- Block transfers (one mode each) ----------
        Tii => only!(AddrMode::BlockTransfer { .. }, 0x73),
        Tdd => only!(AddrMode::BlockTransfer { .. }, 0xC3),
        Tin => only!(AddrMode::BlockTransfer { .. }, 0xD3),
        Tia => only!(AddrMode::BlockTransfer { .. }, 0xE3),
        Tai => only!(AddrMode::BlockTransfer { .. }, 0xF3),

        // ---------- Conditional branches (relative-only) ----------
        Bpl => only!(AddrMode::Relative { .. }, 0x10),
        Bmi => only!(AddrMode::Relative { .. }, 0x30),
        Bvc => only!(AddrMode::Relative { .. }, 0x50),
        Bvs => only!(AddrMode::Relative { .. }, 0x70),
        Bcc => only!(AddrMode::Relative { .. }, 0x90),
        Bcs => only!(AddrMode::Relative { .. }, 0xB0),
        Bne => only!(AddrMode::Relative { .. }, 0xD0),
        Beq => only!(AddrMode::Relative { .. }, 0xF0),
        Bra => only!(AddrMode::Relative { .. }, 0x80),
        Bsr => only!(AddrMode::Relative { .. }, 0x44),

        // ---------- BBR / BBS (ZpRel + bit) ----------
        Bbr { bit } => match mode {
            AddrMode::ZpRel { .. } => Ok(0x0F | (check_bit(bit)? << 4)),
            _ => Err(invalid_pair(op, mode)),
        },
        Bbs { bit } => match mode {
            AddrMode::ZpRel { .. } => Ok(0x8F | (check_bit(bit)? << 4)),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- RMB / SMB (zero-page + bit) ----------
        Rmb { bit } => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x07 | (check_bit(bit)? << 4)),
            _ => Err(invalid_pair(op, mode)),
        },
        Smb { bit } => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x87 | (check_bit(bit)? << 4)),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- TST (4 immediate-prefixed modes) ----------
        Tst => match mode {
            AddrMode::ImmZeroPage { .. } => Ok(0x83),
            AddrMode::ImmAbsolute { .. } => Ok(0x93),
            AddrMode::ImmZeroPageX { .. } => Ok(0xA3),
            AddrMode::ImmAbsoluteX { .. } => Ok(0xB3),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- JMP (Absolute / Indirect / AbsIndirectX) ----------
        Jmp => match mode {
            AddrMode::Absolute { .. } => Ok(0x4C),
            AddrMode::Indirect { .. } => Ok(0x6C),
            AddrMode::AbsIndirectX { .. } => Ok(0x7C),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- JSR (Absolute only) ----------
        Jsr => only!(AddrMode::Absolute { .. }, 0x20),

        // ---------- Multi-mode ALU/load/store ----------
        Ora => match mode {
            AddrMode::IndirectX { .. } => Ok(0x01),
            AddrMode::ZeroPage { .. } => Ok(0x05),
            AddrMode::Immediate { .. } => Ok(0x09),
            AddrMode::Absolute { .. } => Ok(0x0D),
            AddrMode::IndirectY { .. } => Ok(0x11),
            AddrMode::ZpIndirect { .. } => Ok(0x12),
            AddrMode::ZeroPageX { .. } => Ok(0x15),
            AddrMode::AbsoluteY { .. } => Ok(0x19),
            AddrMode::AbsoluteX { .. } => Ok(0x1D),
            _ => Err(invalid_pair(op, mode)),
        },
        And => match mode {
            AddrMode::IndirectX { .. } => Ok(0x21),
            AddrMode::ZeroPage { .. } => Ok(0x25),
            AddrMode::Immediate { .. } => Ok(0x29),
            AddrMode::Absolute { .. } => Ok(0x2D),
            AddrMode::IndirectY { .. } => Ok(0x31),
            AddrMode::ZpIndirect { .. } => Ok(0x32),
            AddrMode::ZeroPageX { .. } => Ok(0x35),
            AddrMode::AbsoluteY { .. } => Ok(0x39),
            AddrMode::AbsoluteX { .. } => Ok(0x3D),
            _ => Err(invalid_pair(op, mode)),
        },
        Eor => match mode {
            AddrMode::IndirectX { .. } => Ok(0x41),
            AddrMode::ZeroPage { .. } => Ok(0x45),
            AddrMode::Immediate { .. } => Ok(0x49),
            AddrMode::Absolute { .. } => Ok(0x4D),
            AddrMode::IndirectY { .. } => Ok(0x51),
            AddrMode::ZpIndirect { .. } => Ok(0x52),
            AddrMode::ZeroPageX { .. } => Ok(0x55),
            AddrMode::AbsoluteY { .. } => Ok(0x59),
            AddrMode::AbsoluteX { .. } => Ok(0x5D),
            _ => Err(invalid_pair(op, mode)),
        },
        Adc => match mode {
            AddrMode::IndirectX { .. } => Ok(0x61),
            AddrMode::ZeroPage { .. } => Ok(0x65),
            AddrMode::Immediate { .. } => Ok(0x69),
            AddrMode::Absolute { .. } => Ok(0x6D),
            AddrMode::IndirectY { .. } => Ok(0x71),
            AddrMode::ZpIndirect { .. } => Ok(0x72),
            AddrMode::ZeroPageX { .. } => Ok(0x75),
            AddrMode::AbsoluteY { .. } => Ok(0x79),
            AddrMode::AbsoluteX { .. } => Ok(0x7D),
            _ => Err(invalid_pair(op, mode)),
        },
        Sta => match mode {
            AddrMode::IndirectX { .. } => Ok(0x81),
            AddrMode::ZeroPage { .. } => Ok(0x85),
            AddrMode::Absolute { .. } => Ok(0x8D),
            AddrMode::IndirectY { .. } => Ok(0x91),
            AddrMode::ZpIndirect { .. } => Ok(0x92),
            AddrMode::ZeroPageX { .. } => Ok(0x95),
            AddrMode::AbsoluteY { .. } => Ok(0x99),
            AddrMode::AbsoluteX { .. } => Ok(0x9D),
            _ => Err(invalid_pair(op, mode)),
        },
        Lda => match mode {
            AddrMode::IndirectX { .. } => Ok(0xA1),
            AddrMode::ZeroPage { .. } => Ok(0xA5),
            AddrMode::Immediate { .. } => Ok(0xA9),
            AddrMode::Absolute { .. } => Ok(0xAD),
            AddrMode::IndirectY { .. } => Ok(0xB1),
            AddrMode::ZpIndirect { .. } => Ok(0xB2),
            AddrMode::ZeroPageX { .. } => Ok(0xB5),
            AddrMode::AbsoluteY { .. } => Ok(0xB9),
            AddrMode::AbsoluteX { .. } => Ok(0xBD),
            _ => Err(invalid_pair(op, mode)),
        },
        Cmp => match mode {
            AddrMode::IndirectX { .. } => Ok(0xC1),
            AddrMode::ZeroPage { .. } => Ok(0xC5),
            AddrMode::Immediate { .. } => Ok(0xC9),
            AddrMode::Absolute { .. } => Ok(0xCD),
            AddrMode::IndirectY { .. } => Ok(0xD1),
            AddrMode::ZpIndirect { .. } => Ok(0xD2),
            AddrMode::ZeroPageX { .. } => Ok(0xD5),
            AddrMode::AbsoluteY { .. } => Ok(0xD9),
            AddrMode::AbsoluteX { .. } => Ok(0xDD),
            _ => Err(invalid_pair(op, mode)),
        },
        Sbc => match mode {
            AddrMode::IndirectX { .. } => Ok(0xE1),
            AddrMode::ZeroPage { .. } => Ok(0xE5),
            AddrMode::Immediate { .. } => Ok(0xE9),
            AddrMode::Absolute { .. } => Ok(0xED),
            AddrMode::IndirectY { .. } => Ok(0xF1),
            AddrMode::ZpIndirect { .. } => Ok(0xF2),
            AddrMode::ZeroPageX { .. } => Ok(0xF5),
            AddrMode::AbsoluteY { .. } => Ok(0xF9),
            AddrMode::AbsoluteX { .. } => Ok(0xFD),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- Shift/rotate/inc/dec ----------
        Asl => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x06),
            AddrMode::Accumulator => Ok(0x0A),
            AddrMode::Absolute { .. } => Ok(0x0E),
            AddrMode::ZeroPageX { .. } => Ok(0x16),
            AddrMode::AbsoluteX { .. } => Ok(0x1E),
            _ => Err(invalid_pair(op, mode)),
        },
        Rol => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x26),
            AddrMode::Accumulator => Ok(0x2A),
            AddrMode::Absolute { .. } => Ok(0x2E),
            AddrMode::ZeroPageX { .. } => Ok(0x36),
            AddrMode::AbsoluteX { .. } => Ok(0x3E),
            _ => Err(invalid_pair(op, mode)),
        },
        Lsr => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x46),
            AddrMode::Accumulator => Ok(0x4A),
            AddrMode::Absolute { .. } => Ok(0x4E),
            AddrMode::ZeroPageX { .. } => Ok(0x56),
            AddrMode::AbsoluteX { .. } => Ok(0x5E),
            _ => Err(invalid_pair(op, mode)),
        },
        Ror => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x66),
            AddrMode::Accumulator => Ok(0x6A),
            AddrMode::Absolute { .. } => Ok(0x6E),
            AddrMode::ZeroPageX { .. } => Ok(0x76),
            AddrMode::AbsoluteX { .. } => Ok(0x7E),
            _ => Err(invalid_pair(op, mode)),
        },
        Inc => match mode {
            AddrMode::Accumulator => Ok(0x1A),
            AddrMode::ZeroPage { .. } => Ok(0xE6),
            AddrMode::Absolute { .. } => Ok(0xEE),
            AddrMode::ZeroPageX { .. } => Ok(0xF6),
            AddrMode::AbsoluteX { .. } => Ok(0xFE),
            _ => Err(invalid_pair(op, mode)),
        },
        Dec => match mode {
            AddrMode::Accumulator => Ok(0x3A),
            AddrMode::ZeroPage { .. } => Ok(0xC6),
            AddrMode::Absolute { .. } => Ok(0xCE),
            AddrMode::ZeroPageX { .. } => Ok(0xD6),
            AddrMode::AbsoluteX { .. } => Ok(0xDE),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- BIT (immediate added by 65C02) ----------
        Bit => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x24),
            AddrMode::Absolute { .. } => Ok(0x2C),
            AddrMode::Immediate { .. } => Ok(0x89),
            AddrMode::ZeroPageX { .. } => Ok(0x34),
            AddrMode::AbsoluteX { .. } => Ok(0x3C),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- TRB / TSB ----------
        Tsb => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x04),
            AddrMode::Absolute { .. } => Ok(0x0C),
            _ => Err(invalid_pair(op, mode)),
        },
        Trb => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x14),
            AddrMode::Absolute { .. } => Ok(0x1C),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- STZ ----------
        Stz => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x64),
            AddrMode::ZeroPageX { .. } => Ok(0x74),
            AddrMode::Absolute { .. } => Ok(0x9C),
            AddrMode::AbsoluteX { .. } => Ok(0x9E),
            _ => Err(invalid_pair(op, mode)),
        },

        // ---------- Index loads/stores/compares ----------
        Sty => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x84),
            AddrMode::Absolute { .. } => Ok(0x8C),
            AddrMode::ZeroPageX { .. } => Ok(0x94),
            _ => Err(invalid_pair(op, mode)),
        },
        Stx => match mode {
            AddrMode::ZeroPage { .. } => Ok(0x86),
            AddrMode::Absolute { .. } => Ok(0x8E),
            AddrMode::ZeroPageY { .. } => Ok(0x96),
            _ => Err(invalid_pair(op, mode)),
        },
        Ldy => match mode {
            AddrMode::Immediate { .. } => Ok(0xA0),
            AddrMode::ZeroPage { .. } => Ok(0xA4),
            AddrMode::Absolute { .. } => Ok(0xAC),
            AddrMode::ZeroPageX { .. } => Ok(0xB4),
            AddrMode::AbsoluteX { .. } => Ok(0xBC),
            _ => Err(invalid_pair(op, mode)),
        },
        Ldx => match mode {
            AddrMode::Immediate { .. } => Ok(0xA2),
            AddrMode::ZeroPage { .. } => Ok(0xA6),
            AddrMode::Absolute { .. } => Ok(0xAE),
            AddrMode::ZeroPageY { .. } => Ok(0xB6),
            AddrMode::AbsoluteY { .. } => Ok(0xBE),
            _ => Err(invalid_pair(op, mode)),
        },
        Cpy => match mode {
            AddrMode::Immediate { .. } => Ok(0xC0),
            AddrMode::ZeroPage { .. } => Ok(0xC4),
            AddrMode::Absolute { .. } => Ok(0xCC),
            _ => Err(invalid_pair(op, mode)),
        },
        Cpx => match mode {
            AddrMode::Immediate { .. } => Ok(0xE0),
            AddrMode::ZeroPage { .. } => Ok(0xE4),
            AddrMode::Absolute { .. } => Ok(0xEC),
            _ => Err(invalid_pair(op, mode)),
        },
    }
}

/// Append the operand bytes for `mode` to `out`, in the same little-endian
/// order the decoder consumes.
fn encode_operands(mode: &AddrMode, out: &mut Vec<u8>, _pc: u16) -> Result<(), EncodeError> {
    match *mode {
        AddrMode::Implied | AddrMode::Accumulator => {}
        AddrMode::Immediate { imm } => out.push(imm),
        AddrMode::ZeroPage { addr }
        | AddrMode::ZeroPageX { addr }
        | AddrMode::ZeroPageY { addr }
        | AddrMode::IndirectX { addr }
        | AddrMode::IndirectY { addr }
        | AddrMode::ZpIndirect { addr } => out.push(addr),
        AddrMode::Relative { offset } => out.push(offset as u8),
        AddrMode::Absolute { addr }
        | AddrMode::AbsoluteX { addr }
        | AddrMode::AbsoluteY { addr }
        | AddrMode::Indirect { addr }
        | AddrMode::AbsIndirectX { addr } => {
            out.extend_from_slice(&addr.to_le_bytes());
        }
        AddrMode::ZpRel { addr, offset } => {
            out.push(addr);
            out.push(offset as u8);
        }
        AddrMode::BlockTransfer { src, dst, len } => {
            out.extend_from_slice(&src.to_le_bytes());
            out.extend_from_slice(&dst.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
        }
        AddrMode::ImmZeroPage { imm, addr } | AddrMode::ImmZeroPageX { imm, addr } => {
            out.push(imm);
            out.push(addr);
        }
        AddrMode::ImmAbsolute { imm, addr } | AddrMode::ImmAbsoluteX { imm, addr } => {
            out.push(imm);
            out.extend_from_slice(&addr.to_le_bytes());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "encode_tests.rs"]
mod tests;
