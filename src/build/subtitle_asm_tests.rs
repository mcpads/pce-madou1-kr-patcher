use super::*;
use crate::pce::decode::decode;
use crate::pce::instruction::Instruction;

fn hook<'a>(d: &'a SubtitleDriver, label: &str) -> &'a BinaryPatch {
    d.hooks
        .iter()
        .find(|h| h.label == label)
        .unwrap_or_else(|| panic!("hook '{label}' present"))
}

/// Linearly decode the routine at `addr` in `code` (which starts at CPU `base`)
/// up to and including its terminating `RTS`/`JMP`.
fn routine_in(code: &[u8], base: u16, addr: u16) -> Vec<Instruction> {
    let mut i = (addr - base) as usize;
    let mut pc = addr;
    let mut out = Vec::new();
    while i < code.len() {
        let inst = decode(&code[i..], pc).expect("every routine byte must decode");
        i += inst.length as usize;
        pc = pc.wrapping_add(inst.length as u16);
        let terminal = matches!(inst.op, Operation::Rts | Operation::Jmp);
        out.push(inst);
        if terminal {
            break;
        }
    }
    out
}

/// Decode a routine in the bank-0 driver block.
fn routine(d: &SubtitleDriver, addr: u16) -> Vec<Instruction> {
    routine_in(&d.block.bytes, FREE_LOGICAL, addr)
}

/// Decode a routine in the bank-$0B loader block.
fn loader_routine(d: &SubtitleDriver, addr: u16) -> Vec<Instruction> {
    routine_in(&d.loader_block.bytes, super::BANK0B_LOGICAL, addr)
}

// ---- B: SAT injection ----

#[test]
fn sat_hook_is_jsr_plus_two_nops() {
    let d = build_driver().unwrap();
    let h = hook(&d, "subtitle-sat-hook");
    // $50AA → file 0x10AA; must exactly cover the displaced `lda $2215 / sta $18`.
    assert_eq!(h.file_offset, 0x10AA);
    assert_eq!(h.bytes.len(), 5);
    assert_eq!(h.bytes[0], 0x20); // JSR
    assert_eq!(
        u16::from_le_bytes([h.bytes[1], h.bytes[2]]),
        d.routines.generate_sat
    );
    assert_eq!(&h.bytes[3..], &[0xEA, 0xEA]);
}

#[test]
fn globals_precede_routines_and_block_fits_free_run() {
    let d = build_driver().unwrap();
    assert_eq!(d.block.file_offset, 0x16F6);
    // 64-byte attr buffer, then five 1-byte globals, then two curPattern bytes.
    assert_eq!(d.globals.attr_buffer, FREE_LOGICAL);
    assert_eq!(d.globals.num_patterns, FREE_LOGICAL + 64);
    assert_eq!(d.globals.base_pattern, FREE_LOGICAL + 65);
    assert_eq!(d.globals.subtitles_on, FREE_LOGICAL + 67);
    assert_eq!(d.globals.scene_id, FREE_LOGICAL + 68);
    // gen starts right after the 71 bytes of globals.
    assert_eq!(d.routines.generate_sat, FREE_LOGICAL + 71);
    // Whole block must fit the 0x90A-byte free run at the tail of bank 0.
    assert!(
        d.block.bytes.len() <= FREE_RUN_LEN,
        "block {} > free run",
        d.block.bytes.len()
    );
}

#[test]
fn sat_routine_injects_four_words_and_ends_in_rts() {
    let d = build_driver().unwrap();
    let ops: Vec<_> = routine(&d, d.routines.generate_sat)
        .iter()
        .map(|i| i.op)
        .collect();
    assert_eq!(ops.first(), Some(&Operation::Lda)); // make-up `lda $2215`
    assert_eq!(ops.last(), Some(&Operation::Rts));
    // VDC data-port writes for the four SATB words.
    assert!(ops.contains(&Operation::St0));
    assert!(ops.contains(&Operation::St1));
    assert!(ops.contains(&Operation::St2));
    // Two `dex` per sprite (y then x attribute), predecremented pattern, etc.
    assert!(ops.iter().filter(|&&o| o == Operation::Dex).count() >= 2);
}

#[test]
fn sat_makeup_reads_satbase_high() {
    let d = build_driver().unwrap();
    let start = (d.routines.generate_sat - FREE_LOGICAL) as usize;
    let inst = decode(&d.block.bytes[start..], d.routines.generate_sat).unwrap();
    assert_eq!(inst.op, Operation::Lda);
    assert_eq!(inst.mode, AddrMode::Absolute { addr: 0x2215 });
}

// ---- E: palette forcing ----

#[test]
fn palette_force_hooks_target_their_routines() {
    let d = build_driver().unwrap();

    // palette force 1 @ $54AB: JSR doSubtitlePaletteForce ; NOP (over stz $2C/$2D).
    let pf1 = hook(&d, "palette-force-1");
    assert_eq!(pf1.file_offset, 0x14AB);
    assert_eq!(pf1.bytes.len(), 4);
    assert_eq!(pf1.bytes[0], 0x20);
    assert_eq!(
        u16::from_le_bytes([pf1.bytes[1], pf1.bytes[2]]),
        d.routines.do_palette_force
    );
    assert_eq!(pf1.bytes[3], 0xEA);

    // palette force 4 @ $53B7: JSR doSubtitlePaletteForce2 ; NOP (over lda $35/tam #$20).
    let pf4 = hook(&d, "palette-force-4");
    assert_eq!(pf4.file_offset, 0x13B7);
    assert_eq!(pf4.bytes.len(), 4);
    assert_eq!(
        u16::from_le_bytes([pf4.bytes[1], pf4.bytes[2]]),
        d.routines.do_palette_force2
    );

    // palette force 5 @ $409B: JMP forceSubtitlePaletteAtSceneStart (over lda #0/ldy #8).
    let pf5 = hook(&d, "palette-force-5");
    assert_eq!(pf5.file_offset, 0x009B);
    assert_eq!(pf5.bytes.len(), 3);
    assert_eq!(pf5.bytes[0], 0x4C);
    assert_eq!(
        u16::from_le_bytes([pf5.bytes[1], pf5.bytes[2]]),
        d.routines.force_palette_at_scene_start
    );

    // fade-loop tail @ $6265: JMP copySubtitlePalette (over sta $538C).
    let nf2 = hook(&d, "palette-nofade-2");
    assert_eq!(nf2.file_offset, 0x2265);
    assert_eq!(nf2.bytes[0], 0x4C);
    assert_eq!(
        u16::from_le_bytes([nf2.bytes[1], nf2.bytes[2]]),
        d.routines.copy_subtitle_palette
    );
}

#[test]
fn palette_routines_reproduce_displaced_work() {
    let d = build_driver().unwrap();

    // doSubtitlePaletteForce: TII ramp→$2DA5,$20 ; STZ $2C ; STZ $2D ; RTS.
    let r1 = routine(&d, d.routines.do_palette_force);
    assert_eq!(r1[0].op, Operation::Tii);
    assert_eq!(
        r1[0].mode,
        AddrMode::BlockTransfer {
            src: d.routines.palette_data,
            dst: 0x2DA5,
            len: 0x20
        }
    );
    assert_eq!(r1[1].mode, AddrMode::ZeroPage { addr: 0x2C });
    assert_eq!(r1[2].mode, AddrMode::ZeroPage { addr: 0x2D });
    assert_eq!(r1.last().unwrap().op, Operation::Rts);

    // doSubtitlePaletteForce2: TII ... ; LDA $35 ; TAM #$20 ; RTS.
    let r2 = routine(&d, d.routines.do_palette_force2);
    assert_eq!(r2[0].op, Operation::Tii);
    assert_eq!(r2[1].op, Operation::Lda);
    assert_eq!(r2[1].mode, AddrMode::ZeroPage { addr: 0x35 });
    assert_eq!(r2[2].op, Operation::Tam);
    assert_eq!(r2[2].mode, AddrMode::Immediate { imm: 0x20 });

    // forceSubtitlePaletteAtSceneStart ends by jumping back to $409F.
    let r3 = routine(&d, d.routines.force_palette_at_scene_start);
    assert_eq!(r3.last().unwrap().op, Operation::Jmp);
    assert_eq!(r3.last().unwrap().mode, AddrMode::Absolute { addr: 0x409F });

    // copySubtitlePalette: TII ramp→$A9E0,$20 ; STA $538C ; RTS.
    let r4 = routine(&d, d.routines.copy_subtitle_palette);
    assert_eq!(
        r4[0].mode,
        AddrMode::BlockTransfer {
            src: d.routines.palette_data,
            dst: 0xA9E0,
            len: 0x20
        }
    );
    assert_eq!(r4[1].op, Operation::Sta);
    assert_eq!(r4[1].mode, AddrMode::Absolute { addr: 0x538C });
}

// ---- C: opcode dispatch ----

#[test]
fn dispatch_hook_and_extra_ops_check() {
    let d = build_driver().unwrap();
    // $40C7 → file 0x00C7: JMP extraOpsCheck over the displaced `lda $2865,X`.
    let h = hook(&d, "opcode-dispatch");
    assert_eq!(h.file_offset, 0x00C7);
    assert_eq!(h.bytes[0], 0x4C);
    assert_eq!(
        u16::from_le_bytes([h.bytes[1], h.bytes[2]]),
        d.routines.extra_ops_check
    );

    // extraOpsCheck reproduces the read, tests the $FF token, and falls back.
    let r = routine(&d, d.routines.extra_ops_check);
    assert_eq!(r[0].op, Operation::Lda);
    assert_eq!(r[0].mode, AddrMode::AbsoluteX { addr: 0x2865 }); // make-up
    assert_eq!(r[1].op, Operation::Cmp);
    assert_eq!(r[1].mode, AddrMode::Immediate { imm: 0xFF });
    assert_eq!(r[2].op, Operation::Beq);
    // the not-a-new-op path jumps to the original dispatcher $40CA.
    assert_eq!(r[3].op, Operation::Jmp);
    assert_eq!(r[3].mode, AddrMode::Absolute { addr: 0x40CA });
}

#[test]
fn jump_table_has_twelve_handlers_inside_the_block() {
    let d = build_driver().unwrap();
    let start = (d.routines.new_op_jump_table - FREE_LOGICAL) as usize;
    let block_end = FREE_LOGICAL + d.block.bytes.len() as u16;
    for i in 0..12 {
        let lo = d.block.bytes[start + i * 2];
        let hi = d.block.bytes[start + i * 2 + 1];
        let target = u16::from_le_bytes([lo, hi]);
        assert!(
            (FREE_LOGICAL..block_end).contains(&target),
            "jump-table entry {i} → {target:#06X} outside driver block",
        );
    }
}

#[test]
fn free_slots_hook_reproduces_stx_and_clx() {
    let d = build_driver().unwrap();
    // $4FFB → file 0x0FFB: JSR freeHighPrioritySlots over `stx $15 / clx`.
    let h = hook(&d, "free-high-prio-slots");
    assert_eq!(h.file_offset, 0x0FFB);
    assert_eq!(h.bytes.len(), 3);
    assert_eq!(h.bytes[0], 0x20);
    assert_eq!(
        u16::from_le_bytes([h.bytes[1], h.bytes[2]]),
        d.routines.free_high_priority_slots
    );
    let r = routine(&d, d.routines.free_high_priority_slots);
    assert_eq!(
        (r[0].op, r[0].mode),
        (Operation::Stx, AddrMode::ZeroPage { addr: 0x15 })
    );
    assert_eq!(r[1].op, Operation::Clx);
}

#[test]
fn tall_scene_auto_graphics_loader_is_disabled_like_the_reference_patch() {
    let d = build_driver().unwrap();
    let h = hook(&d, "disable-tall-scene-auto-graphics-load");

    // JP bytes at file $7B4B are `PHA / CMP #$00`. Replacing them with this
    // jump skips only task $32 (automatic pattern loading); execution resumes
    // at the PHA that drives the still-required automatic tilemap loader.
    assert_eq!(h.file_offset, 0x7B4B);
    assert_eq!(h.bytes, vec![0x4C, 0x5A, 0x7B]);
}

// ---- D: self-modifying loaders ----

#[test]
fn set_up_scene_wires_every_loader_operand() {
    // The self-modifying loaders each read a scene-table base through a
    // `lda $0000,X` whose operand `setUpSceneById` patches per scene. Verify
    // setUpSceneById stores into *exactly* those operand byte addresses.
    let d = build_driver().unwrap();
    let base = super::BANK0B_LOGICAL;

    // Every self-modified `lda $0000,X` operand address in the loader block.
    let mut operand_addrs = Vec::new();
    let mut i = 0usize;
    let mut pc = base;
    while i < d.loader_block.bytes.len() {
        let inst = decode(&d.loader_block.bytes[i..], pc).unwrap();
        if inst.op == Operation::Lda && inst.mode == (AddrMode::AbsoluteX { addr: 0x0000 }) {
            operand_addrs.push(pc + 1); // low byte of the absolute operand
        }
        i += inst.length as usize;
        pc = pc.wrapping_add(inst.length as u16);
    }
    // Three loaders: prep src/dst/size (3) + load src/size (2) = 5 patched reads.
    assert_eq!(operand_addrs.len(), 5);

    // Every STA target in setUpSceneById.
    let mut sta_targets = Vec::new();
    for inst in loader_routine(&d, d.routines.set_up_scene_by_id) {
        if inst.op == Operation::Sta
            && let AddrMode::Absolute { addr } = inst.mode
        {
            sta_targets.push(addr);
        }
    }
    // Each operand's low (+0) and high (+1) byte must be a store target.
    for op in operand_addrs {
        assert!(sta_targets.contains(&op), "operand lo {op:#06X} not wired");
        assert!(
            sta_targets.contains(&(op + 1)),
            "operand hi {:#06X} not wired",
            op + 1
        );
    }
}

#[test]
fn load_sub_attributes_self_modifies_the_tai_length() {
    // loadSubAttributes stores the (num patterns × 2) length into the operand of
    // its `tai $1A00,attrBuffer,$0000` transfer (self-modify at transferCommand+5).
    let d = build_driver().unwrap();
    let insts = loader_routine(&d, d.routines.load_sub_attributes);
    // The TAI targets the AC data port → the bank-0 attr buffer.
    let tai = insts
        .iter()
        .find(|i| i.op == Operation::Tai)
        .expect("tai present");
    assert_eq!(
        tai.mode,
        AddrMode::BlockTransfer {
            src: 0x1A00,
            dst: d.globals.attr_buffer,
            len: 0
        }
    );
    // It writes subtitleNumPatterns (the bank-0 global) too.
    assert!(insts.iter().any(|i| i.op == Operation::Sta
        && i.mode
            == AddrMode::Absolute {
                addr: d.globals.num_patterns
            }));
}

#[test]
fn loader_block_fits_bank0b_free_run() {
    let d = build_driver().unwrap();
    assert_eq!(d.loader_block.file_offset, 0x17A00);
    assert!(d.loader_block.bytes.len() <= super::BANK0B_FREE_LEN);
    // Scene tables total (16+56+10) frames × (3+2+2+3+1) bytes + 5×3 base ptrs.
    // Just assert the block is non-trivial (loaders + tables present).
    assert!(d.loader_block.bytes.len() > 1000);
}

// ---- D: scene-table data fill ----

/// A well-formed sprite block of `n` patterns (contents irrelevant to offsets).
fn blk(n: usize) -> Vec<u8> {
    let mut b = vec![n as u8];
    b.extend(std::iter::repeat_n(0u8, n * 128 + n * 2));
    b
}

#[test]
fn vramdst_baked_grp_zeroed_before_fill() {
    let loader = build_loaders_bank0b().unwrap();
    // scene0 VramDst frame 0 = $7800 (little-endian 00 78), RE'd + baked in.
    let voff = (loader.labels["scene0Vram"] - BANK0B_LOGICAL) as usize;
    assert_eq!(&loader.bytes[voff..voff + 2], &[0x00, 0x78]);
    // scene0 Grp table is zeroed until scene_table_patches fills it.
    let goff = (loader.labels["scene0Grp"] - BANK0B_LOGICAL) as usize;
    assert!(loader.bytes[goff..goff + 16 * 3].iter().all(|&b| b == 0));
}

#[test]
fn scene_tables_fill_from_assembled_offsets() {
    use crate::build::subtitle_patch::assemble_subtitles;
    let mk = |count: usize, pat: usize| {
        let blocks: Vec<_> = (0..count).map(|_| blk(pat)).collect();
        assemble_subtitles(0x1000, 0x200000, &blocks).unwrap()
    };
    let intro = mk(16, 3);
    let (off0, attr0, num0, size0) = (
        intro.frames[0].patterns_offset as u32,
        intro.frames[0].attributes_offset as u32,
        intro.frames[0].num_patterns,
        intro.frames[0].patterns_size as u16,
    );
    let patches = scene_table_patches(&[intro, mk(56, 2), mk(10, 4)]).unwrap();
    assert_eq!(patches.len(), 12); // 3 scenes × (Grp/Attr/Num/Size)

    let find = |label: &str| patches.iter().find(|p| p.label == label).unwrap();
    // scene0 tables land in the bank-$0B free run and carry the frame-0 offsets.
    let grp = find("scene0-Grp-table");
    assert!(grp.file_offset >= 0x17A00);
    assert_eq!(grp.bytes.len(), 16 * 3);
    assert_eq!(&grp.bytes[0..3], &off0.to_le_bytes()[..3]);
    assert_eq!(
        &find("scene0-Attr-table").bytes[0..3],
        &attr0.to_le_bytes()[..3]
    );
    assert_eq!(find("scene0-Num-table").bytes[0], num0);
    assert_eq!(find("scene0-Num-table").bytes.len(), 16);
    assert_eq!(&find("scene0-Size-table").bytes[0..2], &size0.to_le_bytes());
    // preboss/ending land at their (larger/smaller) sizes.
    assert_eq!(find("scene1-Num-table").bytes.len(), 56);
    assert_eq!(find("scene2-Num-table").bytes.len(), 10);
}

#[test]
fn scene_tables_reject_vram_wraparound() {
    use crate::build::subtitle_patch::assemble_subtitles;
    let mk = |count: usize, pat: usize| {
        let blocks: Vec<_> = (0..count).map(|_| blk(pat)).collect();
        assemble_subtitles(0x1000, 0x200000, &blocks).unwrap()
    };
    let err = scene_table_patches(&[mk(16, 1), mk(56, 32), mk(10, 1)]).unwrap_err();
    assert!(err.to_string().contains("beyond 0x8000"), "{err}");
}

#[test]
fn scene_table_fill_rejects_wrong_frame_count() {
    use crate::build::subtitle_patch::assemble_subtitles;
    let short = assemble_subtitles(0x1000, 0x200000, &[blk(1)]).unwrap(); // 1 frame, need 16
    let ok56 = assemble_subtitles(
        0x1000,
        0x200000,
        &(0..56).map(|_| blk(1)).collect::<Vec<_>>(),
    )
    .unwrap();
    let ok10 = assemble_subtitles(
        0x1000,
        0x200000,
        &(0..10).map(|_| blk(1)).collect::<Vec<_>>(),
    )
    .unwrap();
    let err = scene_table_patches(&[short, ok56, ok10]).unwrap_err();
    assert!(err.to_string().contains("expected 16"), "{err}");
}

#[test]
fn fade_loop_bound_narrowed_and_ramp_shared() {
    let d = build_driver().unwrap();

    // fade-loop bound @ $625C: cmp #$1F so the fade stops before the caption line.
    let nf1 = hook(&d, "palette-nofade-1");
    assert_eq!(nf1.file_offset, 0x225C);
    assert_eq!(nf1.bytes, vec![0xC9, 0x1F]);

    // initial-palette overwrite @ $56C5: the 32-byte grayscale ramp.
    let init = hook(&d, "palette-init");
    assert_eq!(init.file_offset, 0x16C5);
    assert_eq!(init.bytes.len(), 32);
    assert_eq!(&init.bytes[0..2], &[0x00, 0x00]); // index 0 = black
    assert_eq!(&init.bytes[30..32], &[0xFF, 0x01]); // index 15 = brightest ($01FF)

    // the free-block ramp source is byte-identical to the overwrite table.
    let ds = (d.routines.palette_data - FREE_LOGICAL) as usize;
    assert_eq!(&d.block.bytes[ds..ds + 32], &init.bytes[..]);
}
