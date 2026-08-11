//! HuC6280 instruction decoder.
//!
//! Translates a byte slice + program counter into a fully-resolved
//! [`Instruction`] (including absolute branch/call targets).
//!
//! Source of opcode mapping: HuC6280 Software Manual (Hudson, 1989) plus
//! cross-checks against MAME `h6280.cpp` and the silentdebuggers PCE wiki.
//! The 256 entries below match the standard PCE assembler's view; the
//! handful of "undefined" slots (e.g. `0x0B`, `0x33`, `0xE2`, `0xFC`) are
//! decoded as 1-byte `NOP` per MAME's 2-cycle NOP behavior.

use thiserror::Error;

use super::instruction::{AddrMode, FlowKind, Instruction, Operation};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("buffer too short for opcode 0x{opcode:02X} (need {need} more byte(s))")]
    Truncated { opcode: u8, need: usize },
}

/// Decode one instruction starting at `bytes[0]` with virtual `pc`.
///
/// `pc` is used to resolve relative branch/call targets to absolute addresses
/// in [`FlowKind`]. The byte slice must contain the full encoded instruction
/// (1..=7 bytes); shorter slices yield [`DecodeError::Truncated`].
pub fn decode(bytes: &[u8], pc: u16) -> Result<Instruction, DecodeError> {
    if bytes.is_empty() {
        return Err(DecodeError::Truncated { opcode: 0, need: 1 });
    }
    let opcode = bytes[0];
    let operands = &bytes[1..];
    let (op, mode, flow) = decode_op(opcode, operands, pc)?;
    // BRK pushes PC+2 and the IRQ handler skips the byte after the opcode
    // (the signature / break-mark byte). Report length=2 so fall-through PCs
    // and the encoder match hardware. The signature byte itself is not stored
    // on the Instruction — recursive sweep simply resumes at PC+2.
    let length = if matches!(op, Operation::Brk) {
        if operands.is_empty() {
            return Err(DecodeError::Truncated { opcode, need: 1 });
        }
        2
    } else {
        1 + mode.operand_bytes()
    };
    Ok(Instruction {
        opcode,
        op,
        mode,
        length,
        flow,
    })
}

fn read1(operands: &[u8], idx: usize, opcode: u8) -> Result<u8, DecodeError> {
    operands
        .get(idx)
        .copied()
        .ok_or(DecodeError::Truncated { opcode, need: 1 })
}

fn read2(operands: &[u8], idx: usize, opcode: u8) -> Result<u16, DecodeError> {
    let lo = read1(operands, idx, opcode)?;
    let hi = read1(operands, idx + 1, opcode)?;
    Ok(u16::from_le_bytes([lo, hi]))
}

/// Resolve a signed PC-relative offset to an absolute target,
/// using the post-instruction PC (i.e. PC + total length).
fn rel_target(pc: u16, length: u8, offset: i8) -> u16 {
    pc.wrapping_add(length as u16)
        .wrapping_add(offset as i16 as u16)
}

#[allow(clippy::too_many_lines)]
fn decode_op(
    opcode: u8,
    operands: &[u8],
    pc: u16,
) -> Result<(Operation, AddrMode, FlowKind), DecodeError> {
    use Operation::*;
    let r1 = |idx: usize| read1(operands, idx, opcode);
    let r2 = |idx: usize| read2(operands, idx, opcode);

    // Helpers for the most common modes, returning (Op, Mode, Flow=Sequential).
    let imm =
        |op, b| Ok::<_, DecodeError>((op, AddrMode::Immediate { imm: b }, FlowKind::Sequential));
    let zp = |op, b| Ok((op, AddrMode::ZeroPage { addr: b }, FlowKind::Sequential));
    let zpx = |op, b| Ok((op, AddrMode::ZeroPageX { addr: b }, FlowKind::Sequential));
    let zpy = |op, b| Ok((op, AddrMode::ZeroPageY { addr: b }, FlowKind::Sequential));
    let abs = |op, w| Ok((op, AddrMode::Absolute { addr: w }, FlowKind::Sequential));
    let absx = |op, w| Ok((op, AddrMode::AbsoluteX { addr: w }, FlowKind::Sequential));
    let absy = |op, w| Ok((op, AddrMode::AbsoluteY { addr: w }, FlowKind::Sequential));
    let ix = |op, b| Ok((op, AddrMode::IndirectX { addr: b }, FlowKind::Sequential));
    let iy = |op, b| Ok((op, AddrMode::IndirectY { addr: b }, FlowKind::Sequential));
    let zpi = |op, b| Ok((op, AddrMode::ZpIndirect { addr: b }, FlowKind::Sequential));
    let acc = |op| Ok((op, AddrMode::Accumulator, FlowKind::Sequential));
    let imp = |op| Ok((op, AddrMode::Implied, FlowKind::Sequential));

    // Conditional 2-byte relative branch (Bcc).
    let cbr_2 = |op, off: i8| {
        let target = rel_target(pc, 2, off);
        Ok((
            op,
            AddrMode::Relative { offset: off },
            FlowKind::BranchConditional { target },
        ))
    };

    match opcode {
        // ---- 0x0X ----
        0x00 => Ok((Brk, AddrMode::Implied, FlowKind::SoftwareInterrupt)),
        0x01 => ix(Ora, r1(0)?),
        0x02 => imp(Sxy),
        0x03 => imm(St0, r1(0)?),
        0x04 => zp(Tsb, r1(0)?),
        0x05 => zp(Ora, r1(0)?),
        0x06 => zp(Asl, r1(0)?),
        0x07 => zp(Rmb { bit: 0 }, r1(0)?),
        0x08 => imp(Php),
        0x09 => imm(Ora, r1(0)?),
        0x0A => acc(Asl),
        0x0B => imp(Nop),
        0x0C => abs(Tsb, r2(0)?),
        0x0D => abs(Ora, r2(0)?),
        0x0E => abs(Asl, r2(0)?),
        0x0F => decode_bbr_bbs(opcode, operands, pc, Bbr { bit: 0 }),

        // ---- 0x1X ----
        0x10 => cbr_2(Bpl, r1(0)? as i8),
        0x11 => iy(Ora, r1(0)?),
        0x12 => zpi(Ora, r1(0)?),
        0x13 => imm(St1, r1(0)?),
        0x14 => zp(Trb, r1(0)?),
        0x15 => zpx(Ora, r1(0)?),
        0x16 => zpx(Asl, r1(0)?),
        0x17 => zp(Rmb { bit: 1 }, r1(0)?),
        0x18 => imp(Clc),
        0x19 => absy(Ora, r2(0)?),
        0x1A => acc(Inc),
        0x1B => imp(Nop),
        0x1C => abs(Trb, r2(0)?),
        0x1D => absx(Ora, r2(0)?),
        0x1E => absx(Asl, r2(0)?),
        0x1F => decode_bbr_bbs(opcode, operands, pc, Bbr { bit: 1 }),

        // ---- 0x2X ----
        0x20 => {
            let target = r2(0)?;
            Ok((
                Jsr,
                AddrMode::Absolute { addr: target },
                FlowKind::Call { target },
            ))
        }
        0x21 => ix(And, r1(0)?),
        0x22 => imp(Sax),
        0x23 => imm(St2, r1(0)?),
        0x24 => zp(Bit, r1(0)?),
        0x25 => zp(And, r1(0)?),
        0x26 => zp(Rol, r1(0)?),
        0x27 => zp(Rmb { bit: 2 }, r1(0)?),
        0x28 => imp(Plp),
        0x29 => imm(And, r1(0)?),
        0x2A => acc(Rol),
        0x2B => imp(Nop),
        0x2C => abs(Bit, r2(0)?),
        0x2D => abs(And, r2(0)?),
        0x2E => abs(Rol, r2(0)?),
        0x2F => decode_bbr_bbs(opcode, operands, pc, Bbr { bit: 2 }),

        // ---- 0x3X ----
        0x30 => cbr_2(Bmi, r1(0)? as i8),
        0x31 => iy(And, r1(0)?),
        0x32 => zpi(And, r1(0)?),
        0x33 => imp(Nop),
        0x34 => zpx(Bit, r1(0)?),
        0x35 => zpx(And, r1(0)?),
        0x36 => zpx(Rol, r1(0)?),
        0x37 => zp(Rmb { bit: 3 }, r1(0)?),
        0x38 => imp(Sec),
        0x39 => absy(And, r2(0)?),
        0x3A => acc(Dec),
        0x3B => imp(Nop),
        0x3C => absx(Bit, r2(0)?),
        0x3D => absx(And, r2(0)?),
        0x3E => absx(Rol, r2(0)?),
        0x3F => decode_bbr_bbs(opcode, operands, pc, Bbr { bit: 3 }),

        // ---- 0x4X ----
        0x40 => Ok((Rti, AddrMode::Implied, FlowKind::Return)),
        0x41 => ix(Eor, r1(0)?),
        0x42 => imp(Say),
        0x43 => imm(Tma, r1(0)?),
        0x44 => {
            // BSR rel — short subroutine call
            let off = r1(0)? as i8;
            let target = rel_target(pc, 2, off);
            Ok((
                Bsr,
                AddrMode::Relative { offset: off },
                FlowKind::Call { target },
            ))
        }
        0x45 => zp(Eor, r1(0)?),
        0x46 => zp(Lsr, r1(0)?),
        0x47 => zp(Rmb { bit: 4 }, r1(0)?),
        0x48 => imp(Pha),
        0x49 => imm(Eor, r1(0)?),
        0x4A => acc(Lsr),
        0x4B => imp(Nop),
        0x4C => {
            let target = r2(0)?;
            Ok((
                Jmp,
                AddrMode::Absolute { addr: target },
                FlowKind::Branch { target },
            ))
        }
        0x4D => abs(Eor, r2(0)?),
        0x4E => abs(Lsr, r2(0)?),
        0x4F => decode_bbr_bbs(opcode, operands, pc, Bbr { bit: 4 }),

        // ---- 0x5X ----
        0x50 => cbr_2(Bvc, r1(0)? as i8),
        0x51 => iy(Eor, r1(0)?),
        0x52 => zpi(Eor, r1(0)?),
        0x53 => imm(Tam, r1(0)?),
        0x54 => imp(Csl),
        0x55 => zpx(Eor, r1(0)?),
        0x56 => zpx(Lsr, r1(0)?),
        0x57 => zp(Rmb { bit: 5 }, r1(0)?),
        0x58 => imp(Cli),
        0x59 => absy(Eor, r2(0)?),
        0x5A => imp(Phy),
        0x5B => imp(Nop),
        0x5C => imp(Nop),
        0x5D => absx(Eor, r2(0)?),
        0x5E => absx(Lsr, r2(0)?),
        0x5F => decode_bbr_bbs(opcode, operands, pc, Bbr { bit: 5 }),

        // ---- 0x6X ----
        0x60 => Ok((Rts, AddrMode::Implied, FlowKind::Return)),
        0x61 => ix(Adc, r1(0)?),
        0x62 => imp(Cla),
        0x63 => imp(Nop),
        0x64 => zp(Stz, r1(0)?),
        0x65 => zp(Adc, r1(0)?),
        0x66 => zp(Ror, r1(0)?),
        0x67 => zp(Rmb { bit: 6 }, r1(0)?),
        0x68 => imp(Pla),
        0x69 => imm(Adc, r1(0)?),
        0x6A => acc(Ror),
        0x6B => imp(Nop),
        0x6C => {
            let addr = r2(0)?;
            Ok((Jmp, AddrMode::Indirect { addr }, FlowKind::IndirectJump))
        }
        0x6D => abs(Adc, r2(0)?),
        0x6E => abs(Ror, r2(0)?),
        0x6F => decode_bbr_bbs(opcode, operands, pc, Bbr { bit: 6 }),

        // ---- 0x7X ----
        0x70 => cbr_2(Bvs, r1(0)? as i8),
        0x71 => iy(Adc, r1(0)?),
        0x72 => zpi(Adc, r1(0)?),
        0x73 => decode_block_transfer(opcode, operands, Tii),
        0x74 => zpx(Stz, r1(0)?),
        0x75 => zpx(Adc, r1(0)?),
        0x76 => zpx(Ror, r1(0)?),
        0x77 => zp(Rmb { bit: 7 }, r1(0)?),
        0x78 => imp(Sei),
        0x79 => absy(Adc, r2(0)?),
        0x7A => imp(Ply),
        0x7B => imp(Nop),
        0x7C => {
            let addr = r2(0)?;
            Ok((Jmp, AddrMode::AbsIndirectX { addr }, FlowKind::IndirectJump))
        }
        0x7D => absx(Adc, r2(0)?),
        0x7E => absx(Ror, r2(0)?),
        0x7F => decode_bbr_bbs(opcode, operands, pc, Bbr { bit: 7 }),

        // ---- 0x8X ----
        0x80 => {
            let off = r1(0)? as i8;
            let target = rel_target(pc, 2, off);
            Ok((
                Bra,
                AddrMode::Relative { offset: off },
                FlowKind::Branch { target },
            ))
        }
        0x81 => ix(Sta, r1(0)?),
        0x82 => imp(Clx),
        0x83 => {
            let imm_b = r1(0)?;
            let addr = r1(1)?;
            Ok((
                Tst,
                AddrMode::ImmZeroPage { imm: imm_b, addr },
                FlowKind::Sequential,
            ))
        }
        0x84 => zp(Sty, r1(0)?),
        0x85 => zp(Sta, r1(0)?),
        0x86 => zp(Stx, r1(0)?),
        0x87 => zp(Smb { bit: 0 }, r1(0)?),
        0x88 => imp(Dey),
        0x89 => imm(Bit, r1(0)?),
        0x8A => imp(Txa),
        0x8B => imp(Nop),
        0x8C => abs(Sty, r2(0)?),
        0x8D => abs(Sta, r2(0)?),
        0x8E => abs(Stx, r2(0)?),
        0x8F => decode_bbr_bbs(opcode, operands, pc, Bbs { bit: 0 }),

        // ---- 0x9X ----
        0x90 => cbr_2(Bcc, r1(0)? as i8),
        0x91 => iy(Sta, r1(0)?),
        0x92 => zpi(Sta, r1(0)?),
        0x93 => {
            let imm_b = r1(0)?;
            let addr = r2(1)?;
            Ok((
                Tst,
                AddrMode::ImmAbsolute { imm: imm_b, addr },
                FlowKind::Sequential,
            ))
        }
        0x94 => zpx(Sty, r1(0)?),
        0x95 => zpx(Sta, r1(0)?),
        0x96 => zpy(Stx, r1(0)?),
        0x97 => zp(Smb { bit: 1 }, r1(0)?),
        0x98 => imp(Tya),
        0x99 => absy(Sta, r2(0)?),
        0x9A => imp(Txs),
        0x9B => imp(Nop),
        0x9C => abs(Stz, r2(0)?),
        0x9D => absx(Sta, r2(0)?),
        0x9E => absx(Stz, r2(0)?),
        0x9F => decode_bbr_bbs(opcode, operands, pc, Bbs { bit: 1 }),

        // ---- 0xAX ----
        0xA0 => imm(Ldy, r1(0)?),
        0xA1 => ix(Lda, r1(0)?),
        0xA2 => imm(Ldx, r1(0)?),
        0xA3 => {
            let imm_b = r1(0)?;
            let addr = r1(1)?;
            Ok((
                Tst,
                AddrMode::ImmZeroPageX { imm: imm_b, addr },
                FlowKind::Sequential,
            ))
        }
        0xA4 => zp(Ldy, r1(0)?),
        0xA5 => zp(Lda, r1(0)?),
        0xA6 => zp(Ldx, r1(0)?),
        0xA7 => zp(Smb { bit: 2 }, r1(0)?),
        0xA8 => imp(Tay),
        0xA9 => imm(Lda, r1(0)?),
        0xAA => imp(Tax),
        0xAB => imp(Nop),
        0xAC => abs(Ldy, r2(0)?),
        0xAD => abs(Lda, r2(0)?),
        0xAE => abs(Ldx, r2(0)?),
        0xAF => decode_bbr_bbs(opcode, operands, pc, Bbs { bit: 2 }),

        // ---- 0xBX ----
        0xB0 => cbr_2(Bcs, r1(0)? as i8),
        0xB1 => iy(Lda, r1(0)?),
        0xB2 => zpi(Lda, r1(0)?),
        0xB3 => {
            let imm_b = r1(0)?;
            let addr = r2(1)?;
            Ok((
                Tst,
                AddrMode::ImmAbsoluteX { imm: imm_b, addr },
                FlowKind::Sequential,
            ))
        }
        0xB4 => zpx(Ldy, r1(0)?),
        0xB5 => zpx(Lda, r1(0)?),
        0xB6 => zpy(Ldx, r1(0)?),
        0xB7 => zp(Smb { bit: 3 }, r1(0)?),
        0xB8 => imp(Clv),
        0xB9 => absy(Lda, r2(0)?),
        0xBA => imp(Tsx),
        0xBB => imp(Nop),
        0xBC => absx(Ldy, r2(0)?),
        0xBD => absx(Lda, r2(0)?),
        0xBE => absy(Ldx, r2(0)?),
        0xBF => decode_bbr_bbs(opcode, operands, pc, Bbs { bit: 3 }),

        // ---- 0xCX ----
        0xC0 => imm(Cpy, r1(0)?),
        0xC1 => ix(Cmp, r1(0)?),
        0xC2 => imp(Cly),
        0xC3 => decode_block_transfer(opcode, operands, Tdd),
        0xC4 => zp(Cpy, r1(0)?),
        0xC5 => zp(Cmp, r1(0)?),
        0xC6 => zp(Dec, r1(0)?),
        0xC7 => zp(Smb { bit: 4 }, r1(0)?),
        0xC8 => imp(Iny),
        0xC9 => imm(Cmp, r1(0)?),
        0xCA => imp(Dex),
        0xCB => imp(Nop),
        0xCC => abs(Cpy, r2(0)?),
        0xCD => abs(Cmp, r2(0)?),
        0xCE => abs(Dec, r2(0)?),
        0xCF => decode_bbr_bbs(opcode, operands, pc, Bbs { bit: 4 }),

        // ---- 0xDX ----
        0xD0 => cbr_2(Bne, r1(0)? as i8),
        0xD1 => iy(Cmp, r1(0)?),
        0xD2 => zpi(Cmp, r1(0)?),
        0xD3 => decode_block_transfer(opcode, operands, Tin),
        0xD4 => imp(Csh),
        0xD5 => zpx(Cmp, r1(0)?),
        0xD6 => zpx(Dec, r1(0)?),
        0xD7 => zp(Smb { bit: 5 }, r1(0)?),
        0xD8 => imp(Cld),
        0xD9 => absy(Cmp, r2(0)?),
        0xDA => imp(Phx),
        0xDB => imp(Nop),
        0xDC => imp(Nop),
        0xDD => absx(Cmp, r2(0)?),
        0xDE => absx(Dec, r2(0)?),
        0xDF => decode_bbr_bbs(opcode, operands, pc, Bbs { bit: 5 }),

        // ---- 0xEX ----
        0xE0 => imm(Cpx, r1(0)?),
        0xE1 => ix(Sbc, r1(0)?),
        0xE2 => imp(Nop),
        0xE3 => decode_block_transfer(opcode, operands, Tia),
        0xE4 => zp(Cpx, r1(0)?),
        0xE5 => zp(Sbc, r1(0)?),
        0xE6 => zp(Inc, r1(0)?),
        0xE7 => zp(Smb { bit: 6 }, r1(0)?),
        0xE8 => imp(Inx),
        0xE9 => imm(Sbc, r1(0)?),
        0xEA => imp(Nop),
        0xEB => imp(Nop),
        0xEC => abs(Cpx, r2(0)?),
        0xED => abs(Sbc, r2(0)?),
        0xEE => abs(Inc, r2(0)?),
        0xEF => decode_bbr_bbs(opcode, operands, pc, Bbs { bit: 6 }),

        // ---- 0xFX ----
        0xF0 => cbr_2(Beq, r1(0)? as i8),
        0xF1 => iy(Sbc, r1(0)?),
        0xF2 => zpi(Sbc, r1(0)?),
        0xF3 => decode_block_transfer(opcode, operands, Tai),
        0xF4 => imp(Set),
        0xF5 => zpx(Sbc, r1(0)?),
        0xF6 => zpx(Inc, r1(0)?),
        0xF7 => zp(Smb { bit: 7 }, r1(0)?),
        0xF8 => imp(Sed),
        0xF9 => absy(Sbc, r2(0)?),
        0xFA => imp(Plx),
        0xFB => imp(Nop),
        0xFC => imp(Nop),
        0xFD => absx(Sbc, r2(0)?),
        0xFE => absx(Inc, r2(0)?),
        0xFF => decode_bbr_bbs(opcode, operands, pc, Bbs { bit: 7 }),
    }
}

fn decode_bbr_bbs(
    opcode: u8,
    operands: &[u8],
    pc: u16,
    op: Operation,
) -> Result<(Operation, AddrMode, FlowKind), DecodeError> {
    let addr = read1(operands, 0, opcode)?;
    let offset = read1(operands, 1, opcode)? as i8;
    let target = rel_target(pc, 3, offset);
    Ok((
        op,
        AddrMode::ZpRel { addr, offset },
        FlowKind::BranchConditional { target },
    ))
}

fn decode_block_transfer(
    opcode: u8,
    operands: &[u8],
    op: Operation,
) -> Result<(Operation, AddrMode, FlowKind), DecodeError> {
    let src = read2(operands, 0, opcode)?;
    let dst = read2(operands, 2, opcode)?;
    let len = read2(operands, 4, opcode)?;
    Ok((
        op,
        AddrMode::BlockTransfer { src, dst, len },
        FlowKind::Sequential,
    ))
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
