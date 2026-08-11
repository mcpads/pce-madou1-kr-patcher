//! Unit tests for the static MPR / A-register interpreter.
//!
//! Each test assembles a tiny byte stream, runs it through
//! [`crate::pce::decode::decode`] (so we exercise the same opcode mapping
//! as the rest of the disassembler) and either:
//!
//! - calls [`apply`] directly to check single-instruction transitions, or
//! - feeds the whole map through [`analyze`] to check fixpoint /
//!   merge behaviour.

use std::collections::BTreeMap;

use super::*;
use crate::pce::decode::decode;
use crate::pce::instruction::Instruction;

// ---------- helpers ----------

/// Decode a contiguous byte stream into a PC-keyed map starting at
/// `base_pc`. Bails on the first decode error to keep the tests honest
/// (every test stream is expected to be fully valid HuC6280).
fn decode_stream(bytes: &[u8], base_pc: u16) -> BTreeMap<u16, Instruction> {
    let mut out = BTreeMap::new();
    let mut off = 0usize;
    while off < bytes.len() {
        let pc = base_pc.wrapping_add(off as u16);
        let inst = decode(&bytes[off..], pc).expect("decode");
        out.insert(pc, inst);
        off += inst.length as usize;
    }
    out
}

fn lda_imm(value: u8) -> [u8; 2] {
    [0xA9, value]
}
fn tam(mask: u8) -> [u8; 2] {
    [0x53, mask]
}
fn tma(mask: u8) -> [u8; 2] {
    [0x43, mask]
}

// ---------- MprState basics ----------

#[test]
fn unknown_state_has_no_information() {
    let s = MprState::unknown();
    assert!(s.mpr.iter().all(|m| m.is_none()));
    assert!(s.a.is_none());
    assert_eq!(s.physical_byte(0x4000), None);
}

#[test]
fn join_keeps_only_matching_values() {
    let mut a = MprState::unknown();
    a.mpr[0] = Some(0xFF);
    a.mpr[1] = Some(0xF8);
    a.a = Some(0x12);

    let mut b = MprState::unknown();
    b.mpr[0] = Some(0xFF);
    b.mpr[1] = Some(0x80);
    b.a = Some(0x12);

    let joined = a.join(&b);
    assert_eq!(joined.mpr[0], Some(0xFF), "mpr0 agrees → preserved");
    assert_eq!(joined.mpr[1], None, "mpr1 disagrees → unknown");
    assert_eq!(joined.mpr[2], None, "both unknown → unknown");
    assert_eq!(joined.a, Some(0x12));
}

#[test]
fn join_is_commutative() {
    let mut a = MprState::unknown();
    a.mpr[3] = Some(0x01);
    a.a = Some(0x55);
    let mut b = MprState::unknown();
    b.mpr[3] = Some(0x02);
    b.a = Some(0x55);
    assert_eq!(a.join(&b), b.join(&a));
}

#[test]
fn physical_byte_resolves_via_correct_page() {
    // MPR2 maps $4000-$5FFF. With MPR2 = $80, physical address of
    // $4123 is 0x80 << 13 | 0x123 = 0x10_0123.
    let mut s = MprState::unknown();
    s.mpr[2] = Some(0x80);
    assert_eq!(s.physical_byte(0x4123), Some(0x10_0123));
    // MPR7 still unknown → no physical address for $E000.
    assert_eq!(s.physical_byte(0xE000), None);
}

#[test]
fn physical_byte_uses_top_three_bits_for_page_select() {
    // Boundary: $1FFF is the last byte of MPR0, $2000 is first of MPR1.
    let mut s = MprState::unknown();
    s.mpr[0] = Some(0x10);
    s.mpr[1] = Some(0xF8);
    assert_eq!(s.physical_byte(0x1FFF), Some(0x10 << 13 | 0x1FFF));
    assert_eq!(s.physical_byte(0x2000), Some(0xF8 << 13));
}

// ---------- apply: per-instruction transitions ----------

#[test]
fn apply_lda_imm_sets_a_to_known_value() {
    let inst = decode(&lda_imm(0xF8), 0x4000).unwrap();
    let after = apply(&MprState::unknown(), &inst);
    assert_eq!(after.a, Some(0xF8));
}

#[test]
fn apply_lda_zp_clears_a() {
    // LDA $80 — memory load, A becomes unknown.
    let inst = decode(&[0xA5, 0x80], 0x4000).unwrap();
    let mut start = MprState::unknown();
    start.a = Some(0x12);
    let after = apply(&start, &inst);
    assert_eq!(after.a, None, "A loaded from RAM is not statically known");
}

#[test]
fn apply_lda_abs_clears_a() {
    let inst = decode(&[0xAD, 0x00, 0x20], 0x4000).unwrap();
    let mut start = MprState::unknown();
    start.a = Some(0x12);
    assert_eq!(apply(&start, &inst).a, None);
}

#[test]
fn apply_tam_writes_a_to_each_set_bit() {
    let mut state = MprState::unknown();
    state.a = Some(0xF8);
    // TAM #$02 → MPR1 = A
    let inst = decode(&tam(0x02), 0x4000).unwrap();
    let after = apply(&state, &inst);
    assert_eq!(after.mpr[1], Some(0xF8));
    assert_eq!(after.mpr[0], None);
    assert_eq!(after.mpr[2], None);
    assert_eq!(after.a, Some(0xF8), "TAM does not change A");
}

#[test]
fn apply_tam_ff_loads_all_eight_mprs() {
    let mut state = MprState::unknown();
    state.a = Some(0x55);
    let inst = decode(&tam(0xFF), 0x4000).unwrap();
    let after = apply(&state, &inst);
    for i in 0..8 {
        assert_eq!(after.mpr[i], Some(0x55), "MPR{i}");
    }
}

#[test]
fn apply_tam_with_unknown_a_writes_none() {
    let inst = decode(&tam(0x04), 0x4000).unwrap();
    // A is unknown by default.
    let after = apply(&MprState::unknown(), &inst);
    assert_eq!(after.mpr[2], None);
}

#[test]
fn apply_tma_single_bit_loads_mpr_into_a() {
    let mut state = MprState::unknown();
    state.mpr[3] = Some(0x01);
    let inst = decode(&tma(0x08), 0x4000).unwrap(); // bit 3
    let after = apply(&state, &inst);
    assert_eq!(after.a, Some(0x01));
}

#[test]
fn apply_tma_multi_bit_makes_a_unknown() {
    let mut state = MprState::unknown();
    state.mpr[0] = Some(0xFF);
    state.mpr[1] = Some(0xF8);
    state.a = Some(0xAA);
    let inst = decode(&tma(0x03), 0x4000).unwrap();
    let after = apply(&state, &inst);
    assert_eq!(after.a, None, "TMA with multiple bits is undefined");
}

#[test]
fn apply_arithmetic_on_a_clears_a() {
    let mut state = MprState::unknown();
    state.a = Some(0x10);
    // ADC #$01
    let inst = decode(&[0x69, 0x01], 0x4000).unwrap();
    assert_eq!(apply(&state, &inst).a, None);
}

#[test]
fn apply_sta_preserves_a_and_mpr() {
    let mut state = MprState::unknown();
    state.a = Some(0x12);
    state.mpr[2] = Some(0x80);
    let inst = decode(&[0x8D, 0x00, 0x40], 0x4000).unwrap(); // STA $4000
    let after = apply(&state, &inst);
    assert_eq!(after.a, Some(0x12));
    assert_eq!(after.mpr[2], Some(0x80));
}

#[test]
fn apply_cla_zeroes_a() {
    let inst = decode(&[0x62], 0x4000).unwrap(); // CLA
    let mut state = MprState::unknown();
    state.a = Some(0xFF);
    assert_eq!(apply(&state, &inst).a, Some(0));
}

#[test]
fn apply_jsr_clears_a_but_preserves_mpr() {
    let mut state = MprState::unknown();
    state.a = Some(0x12);
    state.mpr[1] = Some(0xF8);
    let inst = decode(&[0x20, 0x00, 0x80], 0x4000).unwrap();
    let after = apply(&state, &inst);
    assert_eq!(after.a, None, "callee may clobber A");
    assert_eq!(
        after.mpr[1],
        Some(0xF8),
        "MPR survives intra-procedural call"
    );
}

// ---------- analyze: forward dataflow ----------

#[test]
fn analyze_propagates_lda_then_tam_through_straight_line() {
    // LDA #$F8     A9 F8
    // TAM #$02     53 02
    // LDA #$01     A9 01
    // TAM #$08     53 08
    // RTS          60
    let bytes = [0xA9, 0xF8, 0x53, 0x02, 0xA9, 0x01, 0x53, 0x08, 0x60];
    let map = decode_stream(&bytes, 0x4000);
    let result = analyze(MprState::unknown(), &map, &[0x4000]);

    // At PC of TAM #$02 (0x4002), incoming state has A = $F8.
    assert_eq!(result[&0x4002].a, Some(0xF8));

    // After the second TAM, fall-through is into RTS @ 0x4008.
    let rts_state = result[&0x4008];
    assert_eq!(rts_state.mpr[1], Some(0xF8));
    assert_eq!(rts_state.mpr[3], Some(0x01));
    assert_eq!(rts_state.a, Some(0x01));
}

#[test]
fn analyze_merges_branches_with_different_values_to_unknown() {
    // 4000 LDA #$F8     A9 F8
    // 4002 BRA $4007    80 03           ← skip the second LDA
    // 4004 LDA #$01     A9 01
    // 4006 NOP          EA              ← merge point fall-through? actually 0x4006 is reached
    // 4007 TAM #$02     53 02
    //
    // To make a clean merge we use BNE so both paths reach $4007.
    //
    // 4000 LDA #$F8     A9 F8
    // 4002 BNE $4006    D0 02           (target = $4006)
    // 4004 LDA #$01     A9 01
    // 4006 TAM #$02     53 02
    // 4008 RTS          60
    let bytes = [0xA9, 0xF8, 0xD0, 0x02, 0xA9, 0x01, 0x53, 0x02, 0x60];
    let map = decode_stream(&bytes, 0x4000);
    let result = analyze(MprState::unknown(), &map, &[0x4000]);

    let tam_state = result[&0x4006];
    assert_eq!(
        tam_state.a, None,
        "branches loaded different A values; merge → unknown"
    );

    // After TAM #$02, MPR1 is also unknown (since A was unknown).
    let after_tam = result[&0x4008];
    assert_eq!(after_tam.mpr[1], None);
}

#[test]
fn analyze_loop_reaches_fixpoint() {
    // Tight loop. The LDA before the loop establishes A = $FF.
    // Inside the loop A is preserved (only DEX/BNE), so the fixpoint at
    // the loop header should still know A = $FF.
    //
    // 4000 LDA #$FF     A9 FF
    // 4002 LDX #$10     A2 10        ← X tracking is out of scope but doesn't disturb A
    // 4004 DEX          CA           ← does not touch A
    // 4005 BNE $4004    D0 FD        ← back-edge to 4004
    // 4007 TAM #$01     53 01
    // 4009 RTS          60
    let bytes = [0xA9, 0xFF, 0xA2, 0x10, 0xCA, 0xD0, 0xFD, 0x53, 0x01, 0x60];
    let map = decode_stream(&bytes, 0x4000);
    let result = analyze(MprState::unknown(), &map, &[0x4000]);

    // Loop body and TAM both see A = $FF.
    assert_eq!(result[&0x4004].a, Some(0xFF));
    assert_eq!(result[&0x4007].a, Some(0xFF));
    let after_tam = result[&0x4009];
    assert_eq!(after_tam.mpr[0], Some(0xFF));
}

#[test]
fn analyze_call_does_not_propagate_callee_effects() {
    // 4000 LDA #$F8     A9 F8
    // 4002 JSR $5000    20 00 50      ← intra-procedural: A unknown after, MPR preserved
    // 4005 TAM #$02     53 02
    // 4007 RTS          60
    let bytes = [0xA9, 0xF8, 0x20, 0x00, 0x50, 0x53, 0x02, 0x60];
    let map = decode_stream(&bytes, 0x4000);
    let result = analyze(MprState::unknown(), &map, &[0x4000]);

    let tam_state = result[&0x4005];
    assert_eq!(tam_state.a, None, "JSR conservatively forgets A on return");
    let after_tam = result[&0x4007];
    assert_eq!(after_tam.mpr[1], None);
}

#[test]
fn analyze_respects_initial_state_at_entry() {
    // Empty body — TMA reads MPR3 into A. With initial MPR3 = $01, A = $01.
    // 4000 TMA #$08     43 08
    // 4002 RTS          60
    let bytes = [0x43, 0x08, 0x60];
    let map = decode_stream(&bytes, 0x4000);

    let mut initial = MprState::unknown();
    initial.mpr[3] = Some(0x01);
    let result = analyze(initial, &map, &[0x4000]);

    assert_eq!(result[&0x4002].a, Some(0x01));
}

#[test]
fn analyze_skips_unreachable_instructions() {
    // 4000 RTS          60         ← single-instruction routine
    // 4001 LDA #$F8     A9 F8      ← unreachable from 4000
    let bytes = [0x60, 0xA9, 0xF8];
    let map = decode_stream(&bytes, 0x4000);
    let result = analyze(MprState::unknown(), &map, &[0x4000]);

    assert!(result.contains_key(&0x4000));
    assert!(
        !result.contains_key(&0x4001),
        "PC 0x4001 not reachable from entry, must be absent"
    );
}
