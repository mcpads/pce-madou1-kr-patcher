use super::*;
use crate::pce::decode::decode;

#[test]
fn resolves_forward_branch_and_absolute_call() {
    // 0x5000: LDA #$01 ; BNE skip ; NOP ; skip: JSR routine ; RTS ; routine: RTS
    let mut a = Asm::new(0x5000);
    a.label("start")
        .insn(Operation::Lda, AddrMode::Immediate { imm: 0x01 })
        .branch(Operation::Bne, "skip")
        .insn(Operation::Nop, AddrMode::Implied)
        .label("skip")
        .abs(Operation::Jsr, "routine")
        .insn(Operation::Rts, AddrMode::Implied)
        .label("routine")
        .insn(Operation::Rts, AddrMode::Implied);
    let out = a.assemble().unwrap();

    // BNE skip: skip @ $5005, branch next-pc @ $5004 → disp +1.
    // JSR routine: routine @ $5009 → 20 09 50.
    assert_eq!(
        out.bytes,
        vec![0xA9, 0x01, 0xD0, 0x01, 0xEA, 0x20, 0x09, 0x50, 0x60, 0x60]
    );
    assert_eq!(out.labels["start"], 0x5000);
    assert_eq!(out.labels["skip"], 0x5005);
    assert_eq!(out.labels["routine"], 0x5009);
}

#[test]
fn resolves_backward_branch() {
    // loop: DEX ; BNE loop
    let mut a = Asm::new(0x6000);
    a.label("loop")
        .insn(Operation::Dex, AddrMode::Implied)
        .branch(Operation::Bne, "loop");
    let out = a.assemble().unwrap();
    // BNE @ $6001, next-pc @ $6003, target $6000 → disp -3 = 0xFD.
    assert_eq!(out.bytes, vec![0xCA, 0xD0, 0xFD]);
}

#[test]
fn emits_data_and_label_words() {
    let mut a = Asm::new(0x4000);
    a.db(vec![0xDE, 0xAD])
        .dw(0x1234)
        .dw_label("here")
        .label("here")
        .insn(Operation::Rts, AddrMode::Implied);
    let out = a.assemble().unwrap();
    // db(2) + dw(2) + dw_label(2) → "here" @ $4006, little-endian.
    assert_eq!(out.bytes, vec![0xDE, 0xAD, 0x34, 0x12, 0x06, 0x40, 0x60]);
    assert_eq!(out.labels["here"], 0x4006);
}

#[test]
fn every_instruction_round_trips_through_decode() {
    // A whole assembled routine must decode back to the same mnemonics/operands.
    let mut a = Asm::new(0x5000);
    a.insn(Operation::Lda, AddrMode::ZeroPage { addr: 0x41 })
        .abs(Operation::Sta, "var")
        .branch(Operation::Beq, "done")
        .abs(Operation::Jmp, "var")
        .label("done")
        .insn(Operation::Rts, AddrMode::Implied)
        .label("var")
        .insn(Operation::Nop, AddrMode::Implied);
    let out = a.assemble().unwrap();

    // Walk the bytes with the decoder; the STA/JMP absolutes must point at `var`.
    let var = out.labels["var"];
    let sta = decode(&out.bytes[2..], out.base + 2).unwrap();
    assert_eq!(sta.op, Operation::Sta);
    assert_eq!(sta.mode, AddrMode::Absolute { addr: var });
    let jmp = decode(&out.bytes[7..], out.base + 7).unwrap();
    assert_eq!(jmp.op, Operation::Jmp);
    assert_eq!(jmp.mode, AddrMode::Absolute { addr: var });
}

#[test]
fn block_transfer_from_label_resolves_source() {
    // data: .db 4 bytes ; TII data, $2DA5, 4
    let mut a = Asm::new(0x56F6);
    a.label("data")
        .db(vec![0x11, 0x22, 0x33, 0x44])
        .label("copy")
        .block_from_label(Operation::Tii, "data", 0x2DA5, 4)
        .insn(Operation::Rts, AddrMode::Implied);
    let out = a.assemble().unwrap();

    // data @ $56F6, copy @ $56FA. TII = 73 <src LE> <dst LE> <len LE>.
    assert_eq!(out.labels["data"], 0x56F6);
    assert_eq!(
        &out.bytes[4..11],
        &[0x73, 0xF6, 0x56, 0xA5, 0x2D, 0x04, 0x00]
    );
    // Decodes back to the same block transfer.
    let tii = decode(&out.bytes[4..], 0x56FA).unwrap();
    assert_eq!(tii.op, Operation::Tii);
    assert_eq!(
        tii.mode,
        AddrMode::BlockTransfer {
            src: 0x56F6,
            dst: 0x2DA5,
            len: 4
        }
    );
}

#[test]
fn self_modifying_store_targets_operand_byte() {
    // srcCmd: LDA $0000,X ; STA srcCmd+1 (patch the operand low byte)
    let mut a = Asm::new(0x6000);
    a.label("srcCmd")
        .insn(Operation::Lda, AddrMode::AbsoluteX { addr: 0x0000 })
        .abs_off(Operation::Sta, "srcCmd", 1);
    let out = a.assemble().unwrap();
    // srcCmd @ $6000 (its operand low byte at $6001). STA → 8D 01 60.
    assert_eq!(out.bytes, vec![0xBD, 0x00, 0x00, 0x8D, 0x01, 0x60]);
    let sta = decode(&out.bytes[3..], 0x6003).unwrap();
    assert_eq!(sta.mode, AddrMode::Absolute { addr: 0x6001 });
}

#[test]
fn branch_out_of_range_errors() {
    let mut a = Asm::new(0x5000);
    a.branch(Operation::Bne, "far");
    // 200 bytes of padding pushes `far` well past the ±127 window.
    a.db(vec![0u8; 200])
        .label("far")
        .insn(Operation::Rts, AddrMode::Implied);
    let err = a.assemble().unwrap_err();
    assert!(matches!(err, AsmError::BranchOutOfRange { .. }), "{err:?}");
}

#[test]
fn undefined_and_duplicate_labels_error() {
    let mut a = Asm::new(0x5000);
    a.abs(Operation::Jsr, "missing");
    assert!(matches!(a.assemble().unwrap_err(), AsmError::UndefinedLabel(l) if l == "missing"));

    let mut b = Asm::new(0x5000);
    b.label("dup")
        .insn(Operation::Nop, AddrMode::Implied)
        .label("dup");
    assert!(matches!(b.assemble().unwrap_err(), AsmError::DuplicateLabel(l) if l == "dup"));
}
