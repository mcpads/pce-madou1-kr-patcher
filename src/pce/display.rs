//! HuC6280 instruction text formatting.
//!
//! Output style follows the Hudson software manual / PCEAS conventions:
//! uppercase mnemonics, `$` prefix for hex (`$80` zero-page, `$8000`
//! absolute), `#` prefix for immediates, indirection in parentheses.
//! Relative branches and `BBR`/`BBS` are rendered with their resolved
//! absolute targets so listings read top-down without manual arithmetic.

use std::fmt::Write;

use super::instruction::{AddrMode, FlowKind, Instruction, Operation};

/// Text mnemonic for an [`Operation`] (e.g. `"LDA"`, `"BBR3"`, `"TII"`).
pub fn format_op(op: Operation) -> String {
    use Operation::*;
    match op {
        Adc => "ADC".into(),
        And => "AND".into(),
        Asl => "ASL".into(),
        Bcc => "BCC".into(),
        Bcs => "BCS".into(),
        Beq => "BEQ".into(),
        Bit => "BIT".into(),
        Bmi => "BMI".into(),
        Bne => "BNE".into(),
        Bpl => "BPL".into(),
        Brk => "BRK".into(),
        Bvc => "BVC".into(),
        Bvs => "BVS".into(),
        Clc => "CLC".into(),
        Cld => "CLD".into(),
        Cli => "CLI".into(),
        Clv => "CLV".into(),
        Cmp => "CMP".into(),
        Cpx => "CPX".into(),
        Cpy => "CPY".into(),
        Dec => "DEC".into(),
        Dex => "DEX".into(),
        Dey => "DEY".into(),
        Eor => "EOR".into(),
        Inc => "INC".into(),
        Inx => "INX".into(),
        Iny => "INY".into(),
        Jmp => "JMP".into(),
        Jsr => "JSR".into(),
        Lda => "LDA".into(),
        Ldx => "LDX".into(),
        Ldy => "LDY".into(),
        Lsr => "LSR".into(),
        Nop => "NOP".into(),
        Ora => "ORA".into(),
        Pha => "PHA".into(),
        Php => "PHP".into(),
        Pla => "PLA".into(),
        Plp => "PLP".into(),
        Rol => "ROL".into(),
        Ror => "ROR".into(),
        Rti => "RTI".into(),
        Rts => "RTS".into(),
        Sbc => "SBC".into(),
        Sec => "SEC".into(),
        Sed => "SED".into(),
        Sei => "SEI".into(),
        Sta => "STA".into(),
        Stx => "STX".into(),
        Sty => "STY".into(),
        Tax => "TAX".into(),
        Tay => "TAY".into(),
        Tsx => "TSX".into(),
        Txa => "TXA".into(),
        Txs => "TXS".into(),
        Tya => "TYA".into(),
        Bra => "BRA".into(),
        Phx => "PHX".into(),
        Phy => "PHY".into(),
        Plx => "PLX".into(),
        Ply => "PLY".into(),
        Stz => "STZ".into(),
        Trb => "TRB".into(),
        Tsb => "TSB".into(),
        Rmb { bit } => format!("RMB{bit}"),
        Smb { bit } => format!("SMB{bit}"),
        Bbr { bit } => format!("BBR{bit}"),
        Bbs { bit } => format!("BBS{bit}"),
        Tam => "TAM".into(),
        Tma => "TMA".into(),
        Tii => "TII".into(),
        Tdd => "TDD".into(),
        Tin => "TIN".into(),
        Tia => "TIA".into(),
        Tai => "TAI".into(),
        St0 => "ST0".into(),
        St1 => "ST1".into(),
        St2 => "ST2".into(),
        Csl => "CSL".into(),
        Csh => "CSH".into(),
        Set => "SET".into(),
        Cla => "CLA".into(),
        Clx => "CLX".into(),
        Cly => "CLY".into(),
        Sax => "SAX".into(),
        Say => "SAY".into(),
        Sxy => "SXY".into(),
        Tst => "TST".into(),
        Bsr => "BSR".into(),
    }
}

/// Resolve a relative branch to an absolute target using the instruction's
/// post-PC. Mirrors the same arithmetic the decoder uses.
fn resolve_target(pc: u16, length: u8, offset: i8) -> u16 {
    pc.wrapping_add(length as u16)
        .wrapping_add(offset as i16 as u16)
}

/// Operand text for a given mode. `pc` is the address of the instruction
/// and `length` is its total encoded byte count — both are needed to
/// resolve PC-relative targets.
pub fn format_mode(mode: &AddrMode, pc: u16, length: u8) -> String {
    match *mode {
        AddrMode::Implied => String::new(),
        AddrMode::Accumulator => "A".into(),
        AddrMode::Immediate { imm } => format!("#${imm:02X}"),
        AddrMode::ZeroPage { addr } => format!("${addr:02X}"),
        AddrMode::ZeroPageX { addr } => format!("${addr:02X},X"),
        AddrMode::ZeroPageY { addr } => format!("${addr:02X},Y"),
        AddrMode::Absolute { addr } => format!("${addr:04X}"),
        AddrMode::AbsoluteX { addr } => format!("${addr:04X},X"),
        AddrMode::AbsoluteY { addr } => format!("${addr:04X},Y"),
        AddrMode::Indirect { addr } => format!("(${addr:04X})"),
        AddrMode::IndirectX { addr } => format!("(${addr:02X},X)"),
        AddrMode::IndirectY { addr } => format!("(${addr:02X}),Y"),
        AddrMode::ZpIndirect { addr } => format!("(${addr:02X})"),
        AddrMode::AbsIndirectX { addr } => format!("(${addr:04X},X)"),
        AddrMode::Relative { offset } => {
            let target = resolve_target(pc, length, offset);
            format!("${target:04X}")
        }
        AddrMode::ZpRel { addr, offset } => {
            let target = resolve_target(pc, length, offset);
            format!("${addr:02X},${target:04X}")
        }
        AddrMode::BlockTransfer { src, dst, len } => {
            format!("${src:04X},${dst:04X},${len:04X}")
        }
        AddrMode::ImmZeroPage { imm, addr } => format!("#${imm:02X},${addr:02X}"),
        AddrMode::ImmZeroPageX { imm, addr } => format!("#${imm:02X},${addr:02X},X"),
        AddrMode::ImmAbsolute { imm, addr } => format!("#${imm:02X},${addr:04X}"),
        AddrMode::ImmAbsoluteX { imm, addr } => format!("#${imm:02X},${addr:04X},X"),
    }
}

/// Format a full decoded instruction at `pc` as `"MNEMONIC OPERANDS"`.
///
/// Implied/accumulator-only mnemonics are rendered without trailing
/// whitespace (e.g. `"RTS"`, not `"RTS "`).
pub fn format_instruction(inst: &Instruction, pc: u16) -> String {
    let op = format_op(inst.op);
    let operand = format_mode(&inst.mode, pc, inst.length);
    if operand.is_empty() {
        op
    } else {
        let mut out = String::with_capacity(op.len() + 1 + operand.len());
        out.push_str(&op);
        out.push(' ');
        out.push_str(&operand);
        out
    }
}

/// Format the raw bytes of an instruction as a fixed-width column
/// (e.g. `"A9 55      "` for a 2-byte instruction in a 7-byte slot).
pub fn format_bytes(bytes: &[u8], slot_bytes: usize) -> String {
    let mut s = String::with_capacity(slot_bytes * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        write!(s, "{b:02X}").expect("write to String never fails");
    }
    // Pad to slot width: each byte = 2 hex + 1 space (last has no space).
    let used = bytes.len() * 3 - if bytes.is_empty() { 0 } else { 1 };
    let total = slot_bytes * 3 - 1;
    if used < total {
        for _ in 0..(total - used) {
            s.push(' ');
        }
    }
    s
}

/// Convenience: human-readable hint text for the static control flow.
pub fn format_flow(flow: FlowKind) -> Option<String> {
    match flow {
        FlowKind::Sequential => None,
        FlowKind::Branch { target } => Some(format!("→ ${target:04X}")),
        FlowKind::BranchConditional { target } => Some(format!("?→ ${target:04X}")),
        FlowKind::Call { target } => Some(format!("call ${target:04X}")),
        FlowKind::IndirectJump => Some("→ (indirect)".into()),
        FlowKind::Return => Some("return".into()),
        FlowKind::SoftwareInterrupt => Some("BRK → IRQ2".into()),
    }
}

#[cfg(test)]
#[path = "display_tests.rs"]
mod tests;
