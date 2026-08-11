use super::super::instruction::*;
use super::*;

#[test]
fn empty_buffer_is_truncated() {
    let err = decode(&[], 0).unwrap_err();
    assert!(matches!(err, DecodeError::Truncated { .. }));
}

#[test]
fn lda_immediate() {
    // A9 55 → LDA #$55
    let inst = decode(&[0xA9, 0x55], 0x8000).unwrap();
    assert_eq!(inst.opcode, 0xA9);
    assert_eq!(inst.op, Operation::Lda);
    assert_eq!(inst.mode, AddrMode::Immediate { imm: 0x55 });
    assert_eq!(inst.length, 2);
    assert_eq!(inst.flow, FlowKind::Sequential);
}

#[test]
fn jsr_absolute_call() {
    // 20 34 12 → JSR $1234
    let inst = decode(&[0x20, 0x34, 0x12], 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Jsr);
    assert_eq!(inst.mode, AddrMode::Absolute { addr: 0x1234 });
    assert_eq!(inst.length, 3);
    assert_eq!(inst.flow, FlowKind::Call { target: 0x1234 });
}

#[test]
fn jmp_absolute_unconditional_branch() {
    // 4C 00 E0 → JMP $E000
    let inst = decode(&[0x4C, 0x00, 0xE0], 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Jmp);
    assert_eq!(inst.flow, FlowKind::Branch { target: 0xE000 });
}

#[test]
fn jmp_indirect_is_indirect_jump() {
    let inst = decode(&[0x6C, 0xFE, 0xFF], 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Jmp);
    assert_eq!(inst.mode, AddrMode::Indirect { addr: 0xFFFE });
    assert_eq!(inst.flow, FlowKind::IndirectJump);
}

#[test]
fn jmp_abs_indirect_x_is_indirect_jump() {
    let inst = decode(&[0x7C, 0x00, 0x40], 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Jmp);
    assert_eq!(inst.mode, AddrMode::AbsIndirectX { addr: 0x4000 });
    assert_eq!(inst.flow, FlowKind::IndirectJump);
}

#[test]
fn rts_returns() {
    let inst = decode(&[0x60], 0x9000).unwrap();
    assert_eq!(inst.op, Operation::Rts);
    assert_eq!(inst.flow, FlowKind::Return);
    assert_eq!(inst.length, 1);
}

#[test]
fn rti_returns() {
    let inst = decode(&[0x40], 0x9000).unwrap();
    assert_eq!(inst.op, Operation::Rti);
    assert_eq!(inst.flow, FlowKind::Return);
}

#[test]
fn brk_software_interrupt() {
    // BRK is 2 bytes on hardware: opcode + signature byte (any value).
    let inst = decode(&[0x00, 0x42], 0x9000).unwrap();
    assert_eq!(inst.op, Operation::Brk);
    assert_eq!(inst.flow, FlowKind::SoftwareInterrupt);
    assert_eq!(inst.length, 2);
}

#[test]
fn brk_truncated_without_signature_byte() {
    let err = decode(&[0x00], 0x9000).unwrap_err();
    assert_eq!(
        err,
        DecodeError::Truncated {
            opcode: 0x00,
            need: 1
        }
    );
}

#[test]
fn brk_recursive_fall_through_skips_signature_byte() {
    // Recursive sweep should resume at PC + 2, not PC + 1.
    use crate::pce::recursive::disassemble;
    // E000  00 FF      BRK (signature 0xFF)
    // E002  60         RTS  ← must be reached after BRK
    let bytes = [0x00, 0xFF, 0x60];
    let r = disassemble(&bytes, 0xE000, [0xE000]);
    assert!(r.instructions.contains_key(&0xE000));
    assert!(r.instructions.contains_key(&0xE002));
    assert_eq!(r.instructions[&0xE002].op, Operation::Rts);
}

#[test]
fn bne_relative_target_resolved_forward() {
    // D0 04 at PC=$8000 → BNE +4 → target $8006
    let inst = decode(&[0xD0, 0x04], 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Bne);
    assert_eq!(inst.mode, AddrMode::Relative { offset: 4 });
    assert_eq!(inst.flow, FlowKind::BranchConditional { target: 0x8006 });
}

#[test]
fn bne_relative_target_resolved_backward() {
    // D0 FB at PC=$8000 → BNE -5 → target $7FFD
    let inst = decode(&[0xD0, 0xFB], 0x8000).unwrap();
    assert_eq!(inst.flow, FlowKind::BranchConditional { target: 0x7FFD });
}

#[test]
fn bra_unconditional_branch() {
    // 80 02 at PC=$8000 → BRA +2 → target $8004
    let inst = decode(&[0x80, 0x02], 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Bra);
    assert_eq!(inst.flow, FlowKind::Branch { target: 0x8004 });
}

#[test]
fn bsr_short_call() {
    // 44 10 at PC=$8000 → BSR +0x10 → target $8012
    let inst = decode(&[0x44, 0x10], 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Bsr);
    assert_eq!(inst.flow, FlowKind::Call { target: 0x8012 });
}

#[test]
fn pce_extension_tam() {
    // 53 04 → TAM #$04 (load A into MPR2)
    let inst = decode(&[0x53, 0x04], 0).unwrap();
    assert_eq!(inst.op, Operation::Tam);
    assert_eq!(inst.mode, AddrMode::Immediate { imm: 0x04 });
}

#[test]
fn pce_extension_tma() {
    // 43 80 → TMA #$80 (read MPR7)
    let inst = decode(&[0x43, 0x80], 0).unwrap();
    assert_eq!(inst.op, Operation::Tma);
    assert_eq!(inst.mode, AddrMode::Immediate { imm: 0x80 });
}

#[test]
fn pce_extension_st0() {
    let inst = decode(&[0x03, 0x05], 0).unwrap();
    assert_eq!(inst.op, Operation::St0);
    assert_eq!(inst.mode, AddrMode::Immediate { imm: 0x05 });
}

#[test]
fn pce_extension_csh_csl() {
    assert_eq!(decode(&[0x54], 0).unwrap().op, Operation::Csl);
    assert_eq!(decode(&[0xD4], 0).unwrap().op, Operation::Csh);
    assert_eq!(decode(&[0xF4], 0).unwrap().op, Operation::Set);
}

#[test]
fn pce_extension_swap_clear() {
    assert_eq!(decode(&[0x02], 0).unwrap().op, Operation::Sxy);
    assert_eq!(decode(&[0x22], 0).unwrap().op, Operation::Sax);
    assert_eq!(decode(&[0x42], 0).unwrap().op, Operation::Say);
    assert_eq!(decode(&[0x62], 0).unwrap().op, Operation::Cla);
    assert_eq!(decode(&[0x82], 0).unwrap().op, Operation::Clx);
    assert_eq!(decode(&[0xC2], 0).unwrap().op, Operation::Cly);
}

#[test]
fn pce_extension_block_transfer_tii() {
    // 73 src_lo src_hi dst_lo dst_hi len_lo len_hi
    let bytes = [0x73, 0x00, 0x40, 0x00, 0x80, 0x00, 0x10];
    let inst = decode(&bytes, 0x8000).unwrap();
    assert_eq!(inst.op, Operation::Tii);
    assert_eq!(
        inst.mode,
        AddrMode::BlockTransfer {
            src: 0x4000,
            dst: 0x8000,
            len: 0x1000,
        }
    );
    assert_eq!(inst.length, 7);
    assert_eq!(inst.flow, FlowKind::Sequential);
}

#[test]
fn pce_extension_block_transfer_truncated() {
    // 73 with only 4 operand bytes → truncated
    let err = decode(&[0x73, 0x00, 0x40, 0x00, 0x80], 0).unwrap_err();
    assert!(matches!(err, DecodeError::Truncated { opcode: 0x73, .. }));
}

#[test]
fn pce_extension_tst_imm_zp() {
    // 83 imm zp → TST #$AA, $80
    let inst = decode(&[0x83, 0xAA, 0x80], 0).unwrap();
    assert_eq!(inst.op, Operation::Tst);
    assert_eq!(
        inst.mode,
        AddrMode::ImmZeroPage {
            imm: 0xAA,
            addr: 0x80,
        }
    );
    assert_eq!(inst.length, 3);
}

#[test]
fn pce_extension_tst_imm_abs_x() {
    // B3 imm lo hi → TST #imm, $hi:lo,X (4 bytes)
    let inst = decode(&[0xB3, 0x55, 0x00, 0x40], 0).unwrap();
    assert_eq!(inst.op, Operation::Tst);
    assert_eq!(
        inst.mode,
        AddrMode::ImmAbsoluteX {
            imm: 0x55,
            addr: 0x4000,
        }
    );
    assert_eq!(inst.length, 4);
}

#[test]
fn rmb_smb_bit_indices_match_opcode_high_nibble() {
    // RMB0..7 at 0x07, 0x17, 0x27, ..., 0x77
    for bit in 0..8u8 {
        let opc = 0x07 | (bit << 4);
        let inst = decode(&[opc, 0x80], 0).unwrap();
        assert_eq!(inst.op, Operation::Rmb { bit });
        assert_eq!(inst.mode, AddrMode::ZeroPage { addr: 0x80 });
    }
    // SMB0..7 at 0x87, 0x97, ..., 0xF7
    for bit in 0..8u8 {
        let opc = 0x87 | (bit << 4);
        let inst = decode(&[opc, 0x80], 0).unwrap();
        assert_eq!(inst.op, Operation::Smb { bit });
    }
}

#[test]
fn bbr_branches_use_three_byte_relative() {
    // 0F zp rel at PC=$8000, rel=+5 → target = $8000 + 3 + 5 = $8008
    for bit in 0..8u8 {
        let opc = 0x0F | (bit << 4);
        let inst = decode(&[opc, 0x42, 0x05], 0x8000).unwrap();
        assert_eq!(inst.op, Operation::Bbr { bit });
        assert_eq!(
            inst.mode,
            AddrMode::ZpRel {
                addr: 0x42,
                offset: 5,
            }
        );
        assert_eq!(inst.length, 3);
        assert_eq!(inst.flow, FlowKind::BranchConditional { target: 0x8008 });
    }
}

#[test]
fn bbs_branches_resolve_negative_offset() {
    // 8F zp FE at PC=$9000 → target = $9003 + (-2) = $9001
    let inst = decode(&[0x8F, 0x42, 0xFE], 0x9000).unwrap();
    assert_eq!(inst.op, Operation::Bbs { bit: 0 });
    assert_eq!(inst.flow, FlowKind::BranchConditional { target: 0x9001 });
}

#[test]
fn every_opcode_decodes_to_some_op() {
    // Smoke test: feed up to 7 zero bytes after each opcode and ensure no
    // panic. All 256 opcodes must have a defined decoding.
    let mut padded = [0u8; 8];
    for opc in 0..=255u8 {
        padded[0] = opc;
        let inst = decode(&padded, 0x8000).expect("decode failed");
        assert_eq!(inst.opcode, opc);
        // length must be in [1, 7]
        assert!(
            (1..=7).contains(&inst.length),
            "opcode 0x{opc:02X} length={}",
            inst.length
        );
    }
}

#[test]
fn truncation_errors_carry_offending_opcode() {
    // 0xA9 needs 1 operand byte
    let err = decode(&[0xA9], 0).unwrap_err();
    assert_eq!(
        err,
        DecodeError::Truncated {
            opcode: 0xA9,
            need: 1
        }
    );
}
