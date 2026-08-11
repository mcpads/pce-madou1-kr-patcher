use super::super::decode::decode;
use super::super::instruction::*;
use super::*;

/// Build an `Instruction` directly. Length is taken from the addressing mode.
fn inst(opcode: u8, op: Operation, mode: AddrMode, flow: FlowKind) -> Instruction {
    let length = 1 + mode.operand_bytes();
    Instruction {
        opcode,
        op,
        mode,
        length,
        flow,
    }
}

// ---------- 256-opcode round-trip ----------

/// For every possible first byte, build a full 7-byte buffer, decode it, then
/// re-encode and assert byte-equality with the prefix the decoder consumed.
///
/// 22 of the 256 slots map to `(Nop, Implied)` — the canonical NOP byte is
/// `0xEA`, so on those aliases the encoder will return `0xEA` regardless of
/// the input opcode. The test special-cases that.
#[test]
fn roundtrip_every_decodable_byte_sequence() {
    for opc in 0..=255u8 {
        let bytes = [opc, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC];
        let inst = decode(&bytes, 0x8000).expect("decoder must accept every byte");
        let re = encode(&inst, 0x8000).expect("encoder must accept every decoded inst");

        let consumed = &bytes[..inst.length as usize];
        let nop_alias = inst.op == Operation::Nop && inst.mode == AddrMode::Implied && opc != 0xEA;

        if nop_alias {
            // Canonicalised: encoder always emits 0xEA for (Nop, Implied).
            assert_eq!(
                re.as_slice(),
                &[0xEA],
                "NOP alias 0x{opc:02X} should canonicalise to 0xEA"
            );
        } else if inst.op == Operation::Brk {
            // BRK signature byte isn't stored on the Instruction; the encoder
            // always emits 0x00 for it, so the round-trip preserves only the
            // opcode + a zero placeholder.
            assert_eq!(re.as_slice(), &[0x00, 0x00]);
            assert_eq!(consumed, &[0x00, 0x12]);
        } else {
            assert_eq!(
                re.as_slice(),
                consumed,
                "opcode 0x{opc:02X} round-trip failed: decoded {inst:?}"
            );
        }
    }
}

/// Stronger property: `decode(encode(inst)) == inst` for every decodable byte,
/// modulo NOP aliasing. The decoder maps 22 distinct opcodes to (Nop, Implied)
/// but the encoder always emits 0xEA, so for those aliases the round-tripped
/// `Instruction` differs only in its `opcode` field (the canonical 0xEA).
#[test]
fn decode_after_encode_is_identity_for_every_opcode() {
    for opc in 0..=255u8 {
        let bytes = [opc, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC];
        let inst = decode(&bytes, 0x8000).unwrap();
        let re = encode(&inst, 0x8000).unwrap();
        let again = decode(&re, 0x8000).unwrap();

        let nop_alias = inst.op == Operation::Nop && inst.mode == AddrMode::Implied && opc != 0xEA;
        if nop_alias {
            // Canonicalised to 0xEA; everything else (op, mode, length, flow)
            // must match.
            assert_eq!(again.opcode, 0xEA);
            assert_eq!(inst.op, again.op);
            assert_eq!(inst.mode, again.mode);
            assert_eq!(inst.length, again.length);
            assert_eq!(inst.flow, again.flow);
        } else {
            // BRK round-trips structurally — the signature byte is not
            // captured on the Instruction, so the second decode produces an
            // identical Instruction value even though the encoded bytes
            // differ from the original input.
            assert_eq!(
                inst, again,
                "decode(encode(inst)) != inst for opcode 0x{opc:02X}"
            );
        }
    }
}

// ---------- Basic mode round-trip ----------

#[test]
fn roundtrip_implied_rts() {
    let bytes = [0x60];
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_implied_clc() {
    let bytes = [0x18];
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_implied_csl() {
    let bytes = [0x54];
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_accumulator_asl() {
    let bytes = [0x0A]; // ASL A
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_immediate_lda() {
    let bytes = [0xA9, 0x55]; // LDA #$55
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_zero_page_lda() {
    let bytes = [0xA5, 0x80]; // LDA $80
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_zero_page_x_lda() {
    let bytes = [0xB5, 0x80]; // LDA $80,X
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_zero_page_y_ldx() {
    let bytes = [0xB6, 0x80]; // LDX $80,Y
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_absolute_lda() {
    let bytes = [0xAD, 0x34, 0x12]; // LDA $1234
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_absolute_x_lda() {
    let bytes = [0xBD, 0x34, 0x12]; // LDA $1234,X
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_absolute_y_lda() {
    let bytes = [0xB9, 0x34, 0x12]; // LDA $1234,Y
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_indirect_x_lda() {
    let bytes = [0xA1, 0x40]; // LDA ($40,X)
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_indirect_y_lda() {
    let bytes = [0xB1, 0x40]; // LDA ($40),Y
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_zp_indirect_lda() {
    let bytes = [0xB2, 0x40]; // LDA ($40)
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_jmp_indirect() {
    let bytes = [0x6C, 0xFE, 0xFF]; // JMP ($FFFE)
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_jmp_abs_indirect_x() {
    let bytes = [0x7C, 0x00, 0x40]; // JMP ($4000,X)
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

// ---------- Branches ----------

#[test]
fn roundtrip_bne_forward() {
    // D0 04 at PC=$8000 → BNE +4 → target $8006
    let bytes = [0xD0, 0x04];
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_bne_backward() {
    // D0 FB → BNE -5
    let bytes = [0xD0, 0xFB];
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_bra() {
    let bytes = [0x80, 0x10]; // BRA +0x10
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_bsr() {
    let bytes = [0x44, 0x12]; // BSR +0x12
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

// ---------- BBR/BBS (ZpRel) ----------

#[test]
fn roundtrip_bbr0() {
    let bytes = [0x0F, 0x40, 0x10]; // BBR0 $40, +0x10
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Bbr { bit: 0 });
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_bbr3() {
    let bytes = [0x3F, 0x80, 0xFE]; // BBR3 $80, -2
    let inst = decode(&bytes, 0x9000).unwrap();
    assert_eq!(inst.op, Operation::Bbr { bit: 3 });
    assert_eq!(encode(&inst, 0x9000).unwrap(), bytes);
}

#[test]
fn roundtrip_bbs7() {
    let bytes = [0xFF, 0x12, 0x34]; // BBS7 $12, +0x34
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Bbs { bit: 7 });
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

// ---------- RMB/SMB ----------

#[test]
fn roundtrip_rmb_all_bits() {
    for bit in 0..=7u8 {
        let opc = 0x07 | (bit << 4);
        let bytes = [opc, 0x80];
        let inst = decode(&bytes, 0x8000).unwrap();
        assert_eq!(inst.op, Operation::Rmb { bit });
        assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
    }
}

#[test]
fn roundtrip_smb_all_bits() {
    for bit in 0..=7u8 {
        let opc = 0x87 | (bit << 4);
        let bytes = [opc, 0x80];
        let inst = decode(&bytes, 0x8000).unwrap();
        assert_eq!(inst.op, Operation::Smb { bit });
        assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
    }
}

// ---------- PCE extensions ----------

#[test]
fn roundtrip_tam() {
    let bytes = [0x53, 0x02]; // TAM #$02
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_tma() {
    let bytes = [0x43, 0x10]; // TMA #$10
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_st0_st1_st2() {
    let st0 = [0x03, 0x05];
    let st1 = [0x13, 0x80];
    let st2 = [0x23, 0xC0];
    for bytes in [st0, st1, st2] {
        let inst = decode(&bytes, 0x8000).unwrap();
        assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
    }
}

#[test]
fn roundtrip_pce_implied() {
    // CSL, CSH, SET, SXY, SAX, SAY, CLA, CLX, CLY
    for opc in [0x54u8, 0xD4, 0xF4, 0x02, 0x22, 0x42, 0x62, 0x82, 0xC2] {
        let bytes = [opc];
        let inst = decode(&bytes, 0x8000).unwrap();
        assert_eq!(
            encode(&inst, 0x8000).unwrap(),
            bytes,
            "opcode 0x{opc:02X} round-trip failed"
        );
    }
}

// ---------- Block transfer ----------

#[test]
fn roundtrip_tii_block_transfer() {
    let bytes = [0x73, 0x00, 0x40, 0x00, 0x80, 0x00, 0x10]; // TII $4000,$8000,$1000
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(inst.length, 7);
    assert_eq!(
        inst.mode,
        AddrMode::BlockTransfer {
            src: 0x4000,
            dst: 0x8000,
            len: 0x1000,
        }
    );
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_all_block_transfers() {
    for opc in [0x73u8, 0xC3, 0xD3, 0xE3, 0xF3] {
        let bytes = [opc, 0x34, 0x12, 0x78, 0x56, 0xBC, 0x9A];
        let inst = decode(&bytes, 0x8000).unwrap();
        assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
    }
}

// ---------- TST 4 modes ----------

#[test]
fn roundtrip_tst_imm_zp() {
    let bytes = [0x83, 0x55, 0x80]; // TST #$55, $80
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_tst_imm_zp_x() {
    let bytes = [0xA3, 0x55, 0x80]; // TST #$55, $80,X
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_tst_imm_abs() {
    let bytes = [0x93, 0x55, 0x34, 0x12]; // TST #$55, $1234
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(inst.length, 4);
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_tst_imm_abs_x() {
    let bytes = [0xB3, 0x55, 0x34, 0x12]; // TST #$55, $1234,X
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(inst.length, 4);
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

// ---------- JSR/JMP ----------

#[test]
fn roundtrip_jsr_absolute() {
    let bytes = [0x20, 0x34, 0x12]; // JSR $1234
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

#[test]
fn roundtrip_jmp_absolute() {
    let bytes = [0x4C, 0x00, 0xE0]; // JMP $E000
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(encode(&inst, 0x8000).unwrap(), bytes);
}

// ---------- Sequence ----------

#[test]
fn encode_sequence_concatenates() {
    // LDA #$55 ; STA $80 ; RTS  → A9 55 85 80 60
    let pgm = [0xA9u8, 0x55, 0x85, 0x80, 0x60];
    let i1 = decode(&pgm[0..2], 0x8000).unwrap();
    let i2 = decode(&pgm[2..4], 0x8002).unwrap();
    let i3 = decode(&pgm[4..5], 0x8004).unwrap();
    let bytes = encode_sequence(&[i1, i2, i3], 0x8000).unwrap();
    assert_eq!(bytes, pgm);
}

#[test]
fn encode_sequence_handles_branch_pc_advance() {
    // BNE -3 ; RTS  → D0 FD 60
    let pgm = [0xD0u8, 0xFD, 0x60];
    let i1 = decode(&pgm[0..2], 0x9000).unwrap();
    let i2 = decode(&pgm[2..3], 0x9002).unwrap();
    let bytes = encode_sequence(&[i1, i2], 0x9000).unwrap();
    assert_eq!(bytes, pgm);
}

// ---------- Error cases ----------

#[test]
fn invalid_pair_bne_implied_rejected() {
    // Manually construct an `Instruction` with an impossible (op, mode) pair.
    let bad = inst(
        0x00,
        Operation::Bne,
        AddrMode::Implied,
        FlowKind::Sequential,
    );
    let err = encode(&bad, 0x8000).unwrap_err();
    assert!(matches!(err, EncodeError::InvalidOperandPair { .. }));
}

#[test]
fn invalid_pair_lda_relative_rejected() {
    let bad = inst(
        0x00,
        Operation::Lda,
        AddrMode::Relative { offset: 0 },
        FlowKind::Sequential,
    );
    assert!(matches!(
        encode(&bad, 0x8000),
        Err(EncodeError::InvalidOperandPair { .. })
    ));
}

#[test]
fn invalid_bit_index_rmb_rejected() {
    let bad = inst(
        0x00,
        Operation::Rmb { bit: 9 },
        AddrMode::ZeroPage { addr: 0x80 },
        FlowKind::Sequential,
    );
    assert_eq!(
        encode(&bad, 0x8000).unwrap_err(),
        EncodeError::InvalidBitIndex { bit: 9 }
    );
}

#[test]
fn invalid_bit_index_bbs_rejected() {
    let bad = inst(
        0x00,
        Operation::Bbs { bit: 8 },
        AddrMode::ZpRel {
            addr: 0x80,
            offset: 0,
        },
        FlowKind::Sequential,
    );
    assert_eq!(
        encode(&bad, 0x8000).unwrap_err(),
        EncodeError::InvalidBitIndex { bit: 8 }
    );
}

#[test]
fn invalid_pair_jmp_immediate_rejected() {
    let bad = inst(
        0x00,
        Operation::Jmp,
        AddrMode::Immediate { imm: 0 },
        FlowKind::Sequential,
    );
    assert!(matches!(
        encode(&bad, 0x8000),
        Err(EncodeError::InvalidOperandPair { .. })
    ));
}

// ---------- BranchOutOfRange (constructable only with synthesized i8) ----------
//
// `AddrMode::Relative { offset: i8 }` makes encoder-time range violation
// statically impossible — the offset is always in range. We document that
// here as a regression: any branch you can build with a valid `i8` encodes.

#[test]
fn branch_offset_extremes_encode() {
    // i8::MIN = -128, i8::MAX = 127 — both must encode cleanly.
    for off in [i8::MIN, -1, 0, 1, i8::MAX] {
        let i = inst(
            0xD0,
            Operation::Bne,
            AddrMode::Relative { offset: off },
            FlowKind::BranchConditional { target: 0 },
        );
        let b = encode(&i, 0x8000).unwrap();
        assert_eq!(b, vec![0xD0, off as u8]);
    }
}

// ---------- encode_instruction_with_validation ----------

#[test]
fn validation_accepts_correct_relative_target() {
    // BNE +4 at PC=$8000 → target $8006
    let i = inst(
        0xD0,
        Operation::Bne,
        AddrMode::Relative { offset: 4 },
        FlowKind::BranchConditional { target: 0x8006 },
    );
    let b = encode_instruction_with_validation(&i, 0x8000, 0x8006).unwrap();
    assert_eq!(b, vec![0xD0, 0x04]);
}

#[test]
fn validation_rejects_wrong_relative_target() {
    // Offset +4 actually reaches $8006, but caller claims $8010.
    let i = inst(
        0xD0,
        Operation::Bne,
        AddrMode::Relative { offset: 4 },
        FlowKind::BranchConditional { target: 0x8010 },
    );
    let err = encode_instruction_with_validation(&i, 0x8000, 0x8010).unwrap_err();
    assert!(matches!(
        err,
        EncodeError::BranchOutOfRange {
            pc: 0x8000,
            offset: 4,
            target: 0x8010,
        }
    ));
}

#[test]
fn validation_accepts_correct_zprel_target() {
    // BBR0 $40, +5 at PC=$8000 → target $8000 + 3 + 5 = $8008
    let i = inst(
        0x0F,
        Operation::Bbr { bit: 0 },
        AddrMode::ZpRel {
            addr: 0x40,
            offset: 5,
        },
        FlowKind::BranchConditional { target: 0x8008 },
    );
    let b = encode_instruction_with_validation(&i, 0x8000, 0x8008).unwrap();
    assert_eq!(b, vec![0x0F, 0x40, 0x05]);
}

#[test]
fn validation_rejects_wrong_zprel_target() {
    let i = inst(
        0x0F,
        Operation::Bbr { bit: 0 },
        AddrMode::ZpRel {
            addr: 0x40,
            offset: 5,
        },
        FlowKind::BranchConditional { target: 0x9000 },
    );
    let err = encode_instruction_with_validation(&i, 0x8000, 0x9000).unwrap_err();
    assert!(matches!(err, EncodeError::BranchOutOfRange { .. }));
}

#[test]
fn validation_ignores_target_for_non_branch() {
    // LDA #$55 has no relative target; validation must be a no-op.
    let i = inst(
        0xA9,
        Operation::Lda,
        AddrMode::Immediate { imm: 0x55 },
        FlowKind::Sequential,
    );
    let b = encode_instruction_with_validation(&i, 0x8000, 0xDEAD).unwrap();
    assert_eq!(b, vec![0xA9, 0x55]);
}

// ---------- Length field consistency ----------

#[test]
fn encoded_length_matches_instruction_length_field() {
    // Spot-check a few different-length modes.
    for bytes in [
        vec![0x60u8],                                   // 1
        vec![0xA9, 0x55],                               // 2
        vec![0xAD, 0x34, 0x12],                         // 3
        vec![0xB3, 0x55, 0x34, 0x12],                   // 4 (TST #imm,abs,X)
        vec![0x73, 0x00, 0x40, 0x00, 0x80, 0x00, 0x10], // 7 (TII)
    ] {
        let inst = decode(&bytes, 0x8000).unwrap();
        let re = encode(&inst, 0x8000).unwrap();
        assert_eq!(re.len(), inst.length as usize);
        assert_eq!(re, bytes);
    }
}
