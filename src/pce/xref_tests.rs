use super::*;
use crate::pce::decode::decode;
use std::collections::BTreeMap;

fn decode_at(pc: u16, bytes: &[u8]) -> (u16, super::super::instruction::Instruction) {
    (pc, decode(bytes, pc).unwrap())
}

fn make_map(items: &[(u16, &[u8])]) -> BTreeMap<u16, super::super::instruction::Instruction> {
    let mut m = BTreeMap::new();
    for (pc, bytes) in items {
        let (k, v) = decode_at(*pc, bytes);
        m.insert(k, v);
    }
    m
}

#[test]
fn jsr_creates_call_xref() {
    let m = make_map(&[(0xE000, &[0x20, 0x03, 0xE0])]); // JSR $E003
    let db = build(&m);
    let to = db.xrefs_to(0xE003);
    assert_eq!(to.len(), 1);
    assert_eq!(to[0].kind, XRefKind::Call);
    assert_eq!(to[0].from, 0xE000);
    assert_eq!(db.callers(0xE003), vec![0xE000]);
}

#[test]
fn bsr_creates_call_xref_with_resolved_target() {
    // BSR +5 at PC=$E000 → target $E007
    let m = make_map(&[(0xE000, &[0x44, 0x05])]);
    let db = build(&m);
    let to = db.xrefs_to(0xE007);
    assert_eq!(to.len(), 1);
    assert_eq!(to[0].kind, XRefKind::Call);
}

#[test]
fn jmp_creates_branch_xref() {
    let m = make_map(&[(0xE000, &[0x4C, 0x34, 0x12])]);
    let db = build(&m);
    assert!(
        db.xrefs_to(0x1234)
            .iter()
            .any(|x| x.kind == XRefKind::Branch)
    );
}

#[test]
fn bne_creates_branch_conditional_xref() {
    // BNE +4 at $E000 → target $E006
    let m = make_map(&[(0xE000, &[0xD0, 0x04])]);
    let db = build(&m);
    let to = db.xrefs_to(0xE006);
    assert_eq!(to[0].kind, XRefKind::BranchConditional);
}

#[test]
fn lda_absolute_creates_data_load() {
    // LDA $1234
    let m = make_map(&[(0xE000, &[0xAD, 0x34, 0x12])]);
    let db = build(&m);
    let to = db.xrefs_to(0x1234);
    assert_eq!(to.len(), 1);
    assert_eq!(to[0].kind, XRefKind::DataLoad);
}

#[test]
fn sta_absolute_creates_data_store() {
    let m = make_map(&[(0xE000, &[0x8D, 0x34, 0x12])]);
    let db = build(&m);
    assert_eq!(db.xrefs_to(0x1234)[0].kind, XRefKind::DataStore);
}

#[test]
fn inc_absolute_is_read_write() {
    // INC $1234 (opcode 0xEE)
    let m = make_map(&[(0xE000, &[0xEE, 0x34, 0x12])]);
    let db = build(&m);
    assert_eq!(db.xrefs_to(0x1234)[0].kind, XRefKind::DataReadWrite);
}

#[test]
fn block_transfer_records_both_endpoints() {
    // TII $4000, $8000, $0010
    let m = make_map(&[(0xE000, &[0x73, 0x00, 0x40, 0x00, 0x80, 0x10, 0x00])]);
    let db = build(&m);
    let src_to = db.xrefs_to(0x4000);
    let dst_to = db.xrefs_to(0x8000);
    assert_eq!(src_to[0].kind, XRefKind::BlockTransferEndpoint);
    assert_eq!(dst_to[0].kind, XRefKind::BlockTransferEndpoint);
}

#[test]
fn zero_page_modes_do_not_emit_xrefs() {
    // LDA $80 (zero page) — must not produce a data xref
    let m = make_map(&[(0xE000, &[0xA5, 0x80])]);
    let db = build(&m);
    assert!(db.is_empty());
}

#[test]
fn multiple_callers_aggregate() {
    let m = make_map(&[
        (0xE000, &[0x20, 0x10, 0xE0]), // JSR $E010
        (0xE003, &[0x20, 0x10, 0xE0]), // JSR $E010 again
        (0xE006, &[0x60]),             // RTS
    ]);
    let db = build(&m);
    let mut callers = db.callers(0xE010);
    callers.sort();
    assert_eq!(callers, vec![0xE000, 0xE003]);
}

#[test]
fn xrefs_from_lists_outgoing_edges() {
    // JSR $E010 + LDA $1234 → two xrefs (Call + DataLoad)
    let m = make_map(&[(0xE000, &[0x20, 0x10, 0xE0]), (0xE003, &[0xAD, 0x34, 0x12])]);
    let db = build(&m);
    let from_jsr = db.xrefs_from(0xE000);
    assert_eq!(from_jsr.len(), 1);
    assert_eq!(from_jsr[0].kind, XRefKind::Call);
    let from_lda = db.xrefs_from(0xE003);
    assert_eq!(from_lda.len(), 1);
    assert_eq!(from_lda[0].kind, XRefKind::DataLoad);
}

#[test]
fn code_and_data_targets_are_separate_sets() {
    let m = make_map(&[
        (0xE000, &[0x20, 0x10, 0xE0]), // JSR $E010 — code
        (0xE003, &[0x8D, 0x00, 0x20]), // STA $2000 — data
    ]);
    let db = build(&m);
    assert!(db.code_targets().contains(&0xE010));
    assert!(db.data_targets().contains(&0x2000));
    assert!(!db.code_targets().contains(&0x2000));
    assert!(!db.data_targets().contains(&0xE010));
}

#[test]
fn indirect_jump_does_not_emit_branch_xref() {
    // JMP ($FFFE) — indirect, no static target
    let m = make_map(&[(0xE000, &[0x6C, 0xFE, 0xFF])]);
    let db = build(&m);
    assert!(db.is_empty());
}

#[test]
fn tst_imm_absolute_creates_data_load() {
    // TST #$55, $1234 (opcode 0x93)
    let m = make_map(&[(0xE000, &[0x93, 0x55, 0x34, 0x12])]);
    let db = build(&m);
    let to = db.xrefs_to(0x1234);
    assert_eq!(to.len(), 1);
    assert_eq!(to[0].kind, XRefKind::DataLoad);
    assert_eq!(to[0].from, 0xE000);
}

#[test]
fn tst_imm_absolute_x_creates_data_load() {
    // TST #$55, $1234,X (opcode 0xB3)
    let m = make_map(&[(0xE000, &[0xB3, 0x55, 0x34, 0x12])]);
    let db = build(&m);
    let to = db.xrefs_to(0x1234);
    assert_eq!(to.len(), 1);
    assert_eq!(to[0].kind, XRefKind::DataLoad);
}
