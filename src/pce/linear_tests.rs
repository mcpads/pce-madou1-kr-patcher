use super::*;
use crate::pce::instruction::Operation;

#[test]
fn empty_input_yields_no_lines() {
    assert!(disassemble(&[], 0).is_empty());
}

#[test]
fn straight_run_advances_by_instruction_length() {
    // SEI; CLD; LDA #$FF; STA $80; RTS
    let bytes = [0x78, 0xD8, 0xA9, 0xFF, 0x85, 0x80, 0x60];
    let lines = disassemble(&bytes, 0xE000);
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0].pc, 0xE000);
    assert_eq!(lines[0].bytes, vec![0x78]);
    assert_eq!(lines[1].pc, 0xE001);
    assert_eq!(lines[2].pc, 0xE002);
    assert_eq!(lines[2].bytes, vec![0xA9, 0xFF]);
    assert_eq!(lines[3].pc, 0xE004);
    assert_eq!(lines[4].pc, 0xE006);
    // All lines must be successful instruction decodes here.
    for l in &lines {
        assert!(matches!(l.kind, LineKind::Instruction(_)));
    }
}

#[test]
fn truncated_tail_falls_back_to_db() {
    // LDA #$55  (2-byte)  then a stray 0x20 (JSR needs 2 more, truncated)
    let bytes = [0xA9, 0x55, 0x20];
    let lines = disassemble(&bytes, 0x8000);
    assert_eq!(lines.len(), 2);
    assert!(matches!(lines[0].kind, LineKind::Instruction(_)));
    assert!(matches!(lines[1].kind, LineKind::Bytes));
    assert_eq!(lines[1].bytes, vec![0x20]);
}

#[test]
fn block_transfer_consumes_seven_bytes() {
    // TII $4000,$8000,$0010 then RTS
    let bytes = [0x73, 0x00, 0x40, 0x00, 0x80, 0x10, 0x00, 0x60];
    let lines = disassemble(&bytes, 0xE000);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].bytes.len(), 7);
    if let LineKind::Instruction(i) = &lines[0].kind {
        assert_eq!(i.op, Operation::Tii);
    } else {
        panic!("expected TII");
    }
    assert_eq!(lines[1].pc, 0xE007);
}

#[test]
fn render_includes_pc_bytes_mnemonic_and_flow_hint() {
    let lines = disassemble(&[0x4C, 0x34, 0x12], 0x8000);
    let text = lines[0].render(3);
    // "8000  4C 34 12   JMP $1234    ; → $1234"
    assert!(text.starts_with("8000  4C 34 12"));
    assert!(text.contains("JMP $1234"));
    assert!(text.contains("→ $1234"));
}

#[test]
fn render_db_for_truncated_bytes() {
    let lines = disassemble(&[0x20], 0x8000);
    assert_eq!(lines.len(), 1);
    let text = lines[0].render(3);
    assert!(text.starts_with("8000  20"));
    assert!(text.ends_with(".db $20"));
}

#[test]
fn pc_wraps_around_64k() {
    // 5 bytes starting near the top of the 16-bit space — PC must wrap
    // through 0 cleanly.
    let bytes = [0x78, 0xD8, 0xEA, 0xEA, 0x60];
    let lines = disassemble(&bytes, 0xFFFE);
    assert_eq!(lines[0].pc, 0xFFFE);
    assert_eq!(lines[1].pc, 0xFFFF);
    assert_eq!(lines[2].pc, 0x0000);
    assert_eq!(lines[3].pc, 0x0001);
    assert_eq!(lines[4].pc, 0x0002);
}

#[test]
fn disassemble_n_stops_after_limit() {
    let bytes = [0xEA; 100];
    let lines = disassemble_n(&bytes, 0, 7);
    assert_eq!(lines.len(), 7);
}

#[test]
fn smoke_real_instruction_sequence() {
    // Common HuC6280 boot prologue:
    //   78          SEI
    //   D8          CLD
    //   A2 FF       LDX #$FF
    //   9A          TXS
    //   D4          CSH
    //   20 00 E0    JSR $E000
    //   60          RTS
    let bytes = [0x78, 0xD8, 0xA2, 0xFF, 0x9A, 0xD4, 0x20, 0x00, 0xE0, 0x60];
    let lines = disassemble(&bytes, 0xE100);
    let ops: Vec<_> = lines
        .iter()
        .filter_map(|l| match &l.kind {
            LineKind::Instruction(i) => Some(i.op),
            _ => None,
        })
        .collect();
    assert_eq!(
        ops,
        vec![
            Operation::Sei,
            Operation::Cld,
            Operation::Ldx,
            Operation::Txs,
            Operation::Csh,
            Operation::Jsr,
            Operation::Rts,
        ]
    );
}
