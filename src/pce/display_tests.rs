use super::super::decode::decode;
use super::*;

fn fmt(bytes: &[u8], pc: u16) -> String {
    let inst = decode(bytes, pc).unwrap();
    format_instruction(&inst, pc)
}

#[test]
fn implied_has_no_operand() {
    assert_eq!(fmt(&[0x60], 0), "RTS");
    assert_eq!(fmt(&[0x18], 0), "CLC");
    assert_eq!(fmt(&[0xEA], 0), "NOP");
    assert_eq!(fmt(&[0xD4], 0), "CSH");
    assert_eq!(fmt(&[0x54], 0), "CSL");
    assert_eq!(fmt(&[0xF4], 0), "SET");
}

#[test]
fn accumulator_uses_a() {
    assert_eq!(fmt(&[0x0A], 0), "ASL A");
    assert_eq!(fmt(&[0x2A], 0), "ROL A");
    assert_eq!(fmt(&[0x1A], 0), "INC A");
    assert_eq!(fmt(&[0x3A], 0), "DEC A");
}

#[test]
fn immediate_8bit_uppercase_hex() {
    assert_eq!(fmt(&[0xA9, 0x55], 0), "LDA #$55");
    assert_eq!(fmt(&[0xA9, 0xFF], 0), "LDA #$FF");
    assert_eq!(fmt(&[0x53, 0x80], 0), "TAM #$80");
}

#[test]
fn zero_page_modes() {
    assert_eq!(fmt(&[0xA5, 0x80], 0), "LDA $80");
    assert_eq!(fmt(&[0xB5, 0x80], 0), "LDA $80,X");
    assert_eq!(fmt(&[0xB6, 0x80], 0), "LDX $80,Y");
}

#[test]
fn absolute_modes() {
    assert_eq!(fmt(&[0xAD, 0x34, 0x12], 0), "LDA $1234");
    assert_eq!(fmt(&[0xBD, 0x00, 0x40], 0), "LDA $4000,X");
    assert_eq!(fmt(&[0xB9, 0x00, 0x40], 0), "LDA $4000,Y");
}

#[test]
fn indirect_modes() {
    // (zp,X)
    assert_eq!(fmt(&[0xA1, 0x80], 0), "LDA ($80,X)");
    // (zp),Y
    assert_eq!(fmt(&[0xB1, 0x80], 0), "LDA ($80),Y");
    // (zp) — 65C02
    assert_eq!(fmt(&[0xB2, 0x80], 0), "LDA ($80)");
    // (abs) — JMP only
    assert_eq!(fmt(&[0x6C, 0xFE, 0xFF], 0), "JMP ($FFFE)");
    // (abs,X) — JMP only
    assert_eq!(fmt(&[0x7C, 0x00, 0x40], 0), "JMP ($4000,X)");
}

#[test]
fn relative_branch_resolves_to_absolute_target() {
    // BNE +4 at PC=$8000 → "BNE $8006"
    assert_eq!(fmt(&[0xD0, 0x04], 0x8000), "BNE $8006");
    // BNE -5 at PC=$8000 → "BNE $7FFD"
    assert_eq!(fmt(&[0xD0, 0xFB], 0x8000), "BNE $7FFD");
    // BRA at $E100 +1 → "BRA $E103"
    assert_eq!(fmt(&[0x80, 0x01], 0xE100), "BRA $E103");
    // BSR -3 at $9000 → "BSR $8FFF"
    assert_eq!(fmt(&[0x44, 0xFD], 0x9000), "BSR $8FFF");
}

#[test]
fn bbr_bbs_show_zp_and_target() {
    // BBR3 $80,$8008 at PC=$8000 (3-byte instruction, offset +5)
    assert_eq!(fmt(&[0x3F, 0x80, 0x05], 0x8000), "BBR3 $80,$8008");
    // BBS0 $42,$9001 at PC=$9000 (offset -2)
    assert_eq!(fmt(&[0x8F, 0x42, 0xFE], 0x9000), "BBS0 $42,$9001");
}

#[test]
fn rmb_smb_have_bit_suffix() {
    assert_eq!(fmt(&[0x07, 0x80], 0), "RMB0 $80");
    assert_eq!(fmt(&[0x77, 0x80], 0), "RMB7 $80");
    assert_eq!(fmt(&[0x87, 0x80], 0), "SMB0 $80");
    assert_eq!(fmt(&[0xF7, 0x80], 0), "SMB7 $80");
}

#[test]
fn block_transfer_three_args() {
    // TII $4000, $8000, $1000
    assert_eq!(
        fmt(&[0x73, 0x00, 0x40, 0x00, 0x80, 0x00, 0x10], 0),
        "TII $4000,$8000,$1000"
    );
    // TDD
    assert_eq!(
        fmt(&[0xC3, 0xFF, 0x40, 0xFF, 0x80, 0x00, 0x10], 0),
        "TDD $40FF,$80FF,$1000"
    );
}

#[test]
fn tst_four_modes() {
    // TST #$AA, $80
    assert_eq!(fmt(&[0x83, 0xAA, 0x80], 0), "TST #$AA,$80");
    // TST #$AA, $80,X
    assert_eq!(fmt(&[0xA3, 0xAA, 0x80], 0), "TST #$AA,$80,X");
    // TST #$AA, $1234
    assert_eq!(fmt(&[0x93, 0xAA, 0x34, 0x12], 0), "TST #$AA,$1234");
    // TST #$AA, $1234,X
    assert_eq!(fmt(&[0xB3, 0xAA, 0x34, 0x12], 0), "TST #$AA,$1234,X");
}

#[test]
fn jsr_and_jmp() {
    assert_eq!(fmt(&[0x20, 0x00, 0xE0], 0), "JSR $E000");
    assert_eq!(fmt(&[0x4C, 0x34, 0x12], 0), "JMP $1234");
}

#[test]
fn pce_extension_mnemonics() {
    assert_eq!(fmt(&[0x02], 0), "SXY");
    assert_eq!(fmt(&[0x22], 0), "SAX");
    assert_eq!(fmt(&[0x42], 0), "SAY");
    assert_eq!(fmt(&[0x62], 0), "CLA");
    assert_eq!(fmt(&[0x82], 0), "CLX");
    assert_eq!(fmt(&[0xC2], 0), "CLY");
    assert_eq!(fmt(&[0x03, 0x05], 0), "ST0 #$05");
    assert_eq!(fmt(&[0x13, 0x05], 0), "ST1 #$05");
    assert_eq!(fmt(&[0x23, 0x05], 0), "ST2 #$05");
}

#[test]
fn format_bytes_pads_to_slot() {
    // Width formula: bytes·3 − 1 (last byte has no trailing space).
    // 2 bytes in 2-slot → "AB CD" (5 chars).
    assert_eq!(format_bytes(&[0xA9, 0x55], 2), "A9 55");
    // 2 bytes in 4-slot: 5 used, 11 total → 6 trailing spaces.
    assert_eq!(format_bytes(&[0xA9, 0x55], 4), "A9 55      ");
    // 1 byte in 2-slot: 2 used, 5 total → 3 trailing spaces.
    assert_eq!(format_bytes(&[0xA9], 2), "A9   ");
}

#[test]
fn flow_hints_show_resolved_targets() {
    let inst = decode(&[0x4C, 0x34, 0x12], 0).unwrap();
    assert_eq!(format_flow(inst.flow), Some("→ $1234".into()));
    let inst = decode(&[0x60], 0).unwrap();
    assert_eq!(format_flow(inst.flow), Some("return".into()));
    let inst = decode(&[0xA9, 0x00], 0).unwrap();
    assert_eq!(format_flow(inst.flow), None);
}
