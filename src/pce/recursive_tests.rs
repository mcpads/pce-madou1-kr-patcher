use super::*;
use crate::pce::instruction::Operation;

#[test]
fn straight_line_then_rts_terminates() {
    // SEI; CLD; LDA #$FF; STA $80; RTS; (junk byte that should NOT be decoded)
    let bytes = [0x78, 0xD8, 0xA9, 0xFF, 0x85, 0x80, 0x60, 0x42];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    assert_eq!(r.instructions.len(), 5);
    assert!(r.instructions.contains_key(&0xE000));
    assert!(r.instructions.contains_key(&0xE006)); // RTS
    // 0xE007 (the junk 0x42 byte) should NOT be decoded
    assert!(!r.instructions.contains_key(&0xE007));
}

#[test]
fn jmp_unconditional_skips_intervening_data() {
    // 4C 06 E0   JMP $E006
    // 00 00 00   ← three garbage bytes (should NOT be decoded)
    // 60         RTS
    let bytes = [0x4C, 0x06, 0xE0, 0x00, 0x00, 0x00, 0x60];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    assert!(r.instructions.contains_key(&0xE000));
    assert!(r.instructions.contains_key(&0xE006));
    // 0xE003..0xE005 must not have been decoded.
    assert!(!r.instructions.contains_key(&0xE003));
    assert!(!r.instructions.contains_key(&0xE004));
    assert!(!r.instructions.contains_key(&0xE005));
}

#[test]
fn conditional_branch_visits_both_paths() {
    // E000  D0 02   BNE $E004      ; conditional → both paths reachable
    // E002  A9 11   LDA #$11       ; fall-through path
    // E004  A9 22   LDA #$22       ; taken path
    // E006  60      RTS
    let bytes = [0xD0, 0x02, 0xA9, 0x11, 0xA9, 0x22, 0x60];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    let pcs: Vec<_> = r.instructions.keys().copied().collect();
    assert_eq!(pcs, vec![0xE000, 0xE002, 0xE004, 0xE006]);
}

#[test]
fn jsr_visits_callee_and_returns_to_fallthrough() {
    // E000  20 06 E0   JSR $E006
    // E003  A9 22      LDA #$22       (fall-through after RTS)
    // E005  60         RTS
    // E006  A9 11      LDA #$11       (callee)
    // E008  60         RTS
    let bytes = [0x20, 0x06, 0xE0, 0xA9, 0x22, 0x60, 0xA9, 0x11, 0x60];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    let pcs: Vec<_> = r.instructions.keys().copied().collect();
    assert_eq!(pcs, vec![0xE000, 0xE003, 0xE005, 0xE006, 0xE008]);
}

#[test]
fn call_to_external_address_is_recorded() {
    // E000  20 03 E0   JSR $E003   (external — beyond data)
    // E003  60         RTS         ← this fall-through is in range
    // (data only covers PC E000..E001, so $E003 is out of range)
    let bytes = [0x20, 0x03, 0xE0]; // 3 bytes, only PC range E000..E002
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    assert!(r.external_targets.contains(&0xE003));
    // The fall-through after JSR is $E003 too (length 3) — also external.
    assert_eq!(r.external_targets.len(), 1);
    assert_eq!(r.instructions.len(), 1);
}

#[test]
fn indirect_jump_recorded_no_followers() {
    // E000  6C FE FF   JMP ($FFFE)  → indirect, no static successor
    // E003  EA          NOP          ← would be "after" jmp, not reachable
    let bytes = [0x6C, 0xFE, 0xFF, 0xEA];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    assert!(r.indirect_jumps.contains(&0xE000));
    assert!(!r.instructions.contains_key(&0xE003));
}

#[test]
fn loop_self_branch_terminates() {
    // E000  4C 00 E0   JMP $E000   (infinite loop, but visited once)
    let bytes = [0x4C, 0x00, 0xE0];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    assert_eq!(r.instructions.len(), 1);
}

#[test]
fn multiple_entry_points() {
    // E000  60        RTS  (entry 1)
    // E001  EA        NOP
    // E002  60        RTS  (entry 2)
    let bytes = [0x60, 0xEA, 0x60];
    let r = disassemble(&bytes, 0xE000, [0xE000, 0xE002]);
    let pcs: Vec<_> = r.instructions.keys().copied().collect();
    assert_eq!(pcs, vec![0xE000, 0xE002]);
    // E001 is unreachable (no fall-through into it)
    assert!(!r.instructions.contains_key(&0xE001));
}

#[test]
fn truncation_records_pc() {
    // E000  20      JSR (truncated — needs 2 more bytes)
    let bytes = [0x20];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    assert!(r.truncations.contains(&0xE000));
    assert!(r.instructions.is_empty());
}

#[test]
fn covered_bytes_expand_by_instruction_length() {
    // LDA #$55 (2 bytes) at E000, RTS (1 byte) at E002
    let bytes = [0xA9, 0x55, 0x60];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    let covered = r.covered_bytes();
    assert!(covered.contains(&0xE000));
    assert!(covered.contains(&0xE001)); // operand byte
    assert!(covered.contains(&0xE002));
    assert_eq!(covered.len(), 3);
}

#[test]
fn entry_outside_data_records_external() {
    let bytes = [0xEA, 0x60]; // E000 NOP, E001 RTS (entry is from outside)
    let r = disassemble(&bytes, 0xE000, [0xC000]);
    assert!(r.external_targets.contains(&0xC000));
    assert!(r.instructions.is_empty());
}

#[test]
fn smoke_realistic_subroutine() {
    // E000  78        SEI
    // E001  D8        CLD
    // E002  A2 FF     LDX #$FF
    // E004  9A        TXS
    // E005  D4        CSH
    // E006  20 0F E0  JSR $E00F
    // E009  D0 03     BNE $E00E
    // E00B  4C 06 E0  JMP $E006   (loop on success)
    // E00E  60        RTS
    // E00F  A9 01     LDA #$01    (subroutine)
    // E011  60        RTS
    let bytes = [
        0x78, 0xD8, 0xA2, 0xFF, 0x9A, 0xD4, // E000-E005
        0x20, 0x0F, 0xE0, // E006 JSR
        0xD0, 0x03, // E009 BNE
        0x4C, 0x06, 0xE0, // E00B JMP $E006
        0x60, // E00E RTS
        0xA9, 0x01, 0x60, // E00F LDA, RTS
    ];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    // Every byte should be reachable in this design.
    let expected_pcs = [
        0xE000, 0xE001, 0xE002, 0xE004, 0xE005, 0xE006, 0xE009, 0xE00B, 0xE00E, 0xE00F, 0xE011,
    ];
    for pc in expected_pcs {
        assert!(r.instructions.contains_key(&pc), "missing PC ${pc:04X}");
    }
    // The subroutine target was followed.
    assert_eq!(r.instructions[&0xE00F].op, Operation::Lda);
}
