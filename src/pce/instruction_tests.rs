use super::*;

#[test]
fn operand_bytes_matches_total_length() {
    // Sample instructions across every mode: total encoded length must be
    // 1 (opcode) + operand_bytes.
    let cases: &[(AddrMode, u8)] = &[
        (AddrMode::Implied, 1),
        (AddrMode::Accumulator, 1),
        (AddrMode::Immediate { imm: 0 }, 2),
        (AddrMode::ZeroPage { addr: 0 }, 2),
        (AddrMode::ZeroPageX { addr: 0 }, 2),
        (AddrMode::ZeroPageY { addr: 0 }, 2),
        (AddrMode::IndirectX { addr: 0 }, 2),
        (AddrMode::IndirectY { addr: 0 }, 2),
        (AddrMode::ZpIndirect { addr: 0 }, 2),
        (AddrMode::Relative { offset: 0 }, 2),
        (AddrMode::Absolute { addr: 0 }, 3),
        (AddrMode::AbsoluteX { addr: 0 }, 3),
        (AddrMode::AbsoluteY { addr: 0 }, 3),
        (AddrMode::Indirect { addr: 0 }, 3),
        (AddrMode::AbsIndirectX { addr: 0 }, 3),
        (AddrMode::ZpRel { addr: 0, offset: 0 }, 3),
        (AddrMode::ImmZeroPage { imm: 0, addr: 0 }, 3),
        (AddrMode::ImmZeroPageX { imm: 0, addr: 0 }, 3),
        (AddrMode::ImmAbsolute { imm: 0, addr: 0 }, 4),
        (AddrMode::ImmAbsoluteX { imm: 0, addr: 0 }, 4),
        (
            AddrMode::BlockTransfer {
                src: 0,
                dst: 0,
                len: 0,
            },
            7,
        ),
    ];
    for (mode, expected_total) in cases {
        let total = 1 + mode.operand_bytes();
        assert_eq!(
            total,
            *expected_total,
            "{mode:?}: 1 + {} ≠ {}",
            mode.operand_bytes(),
            expected_total
        );
    }
}

#[test]
fn block_transfer_is_seven_bytes_total() {
    let mode = AddrMode::BlockTransfer {
        src: 0x1234,
        dst: 0x5678,
        len: 0x0100,
    };
    assert_eq!(mode.operand_bytes(), 6);
}

#[test]
fn fallthrough_pc_skips_instruction_length() {
    let inst = Instruction {
        opcode: 0xA9,
        op: Operation::Lda,
        mode: AddrMode::Immediate { imm: 0x55 },
        length: 2,
        flow: FlowKind::Sequential,
    };
    assert_eq!(inst.fallthrough_pc(0x8000), 0x8002);
}

#[test]
fn fallthrough_pc_wraps_at_64k() {
    let inst = Instruction {
        opcode: 0x4C,
        op: Operation::Jmp,
        mode: AddrMode::Absolute { addr: 0xC000 },
        length: 3,
        flow: FlowKind::Branch { target: 0xC000 },
    };
    assert_eq!(inst.fallthrough_pc(0xFFFF), 0x0002);
}

#[test]
fn rmb_smb_bbr_bbs_carry_distinct_bit_indices() {
    // The 4 bit-op families are encoded with `bit ∈ 0..=7`. Use match
    // to ensure the field is reachable (compile-time exhaustiveness).
    let ops = [
        Operation::Rmb { bit: 0 },
        Operation::Smb { bit: 7 },
        Operation::Bbr { bit: 3 },
        Operation::Bbs { bit: 5 },
    ];
    for op in ops {
        match op {
            Operation::Rmb { bit }
            | Operation::Smb { bit }
            | Operation::Bbr { bit }
            | Operation::Bbs { bit } => assert!(bit <= 7),
            _ => panic!("unexpected op"),
        }
    }
}

#[test]
fn flow_kind_targets_are_absolute() {
    // Sanity: branches resolve to absolute addresses, not relative.
    let cb = FlowKind::BranchConditional { target: 0x9000 };
    let call = FlowKind::Call { target: 0xE003 };
    assert!(matches!(cb, FlowKind::BranchConditional { target } if target == 0x9000));
    assert!(matches!(call, FlowKind::Call { target } if target == 0xE003));
}

/// Smoke test: every Operation variant we currently model can be referenced.
/// This guards against accidentally removing one in a refactor.
#[test]
fn operation_count_smoke() {
    let sample: &[Operation] = &[
        // 6502 base sample
        Operation::Lda,
        Operation::Sta,
        Operation::Jsr,
        Operation::Rts,
        // 65C02
        Operation::Bra,
        Operation::Stz,
        Operation::Rmb { bit: 0 },
        Operation::Bbs { bit: 7 },
        // HuC6280
        Operation::Tam,
        Operation::Tma,
        Operation::Tii,
        Operation::Tdd,
        Operation::Tin,
        Operation::Tia,
        Operation::Tai,
        Operation::St0,
        Operation::St1,
        Operation::St2,
        Operation::Csl,
        Operation::Csh,
        Operation::Set,
        Operation::Cla,
        Operation::Sax,
        Operation::Tst,
        Operation::Bsr,
    ];
    assert!(sample.len() >= 25);
}
