//! Cutscene subtitle ASM driver — the in-house re-authored display core
//! (docs/17 hooks B + E).
//!
//! The Japanese cutscene player (resident overlay `intro_21.bin`, which drives
//! all three Arcade-Card cutscenes) has no subtitle code at all. We add it by
//! splicing a handful of hooks into the player and placing our own routines +
//! globals in the 0x90A-byte `$FF` free run at the tail of bank 0 (file
//! `0x16F6`, logical `$56F6`, the region the reference patch `unbackground`s).
//!
//! Two hook groups live here:
//!
//! - **B — SAT injection** (`generateSubtitleSat` @ `$50AA`): every frame, if
//!   captions are on, prepend the caption sprites into the low SAT slots before
//!   the game sprites are emitted.
//! - **E — palette forcing**: pin sprite palette line 15 (`$1F`) to a grayscale
//!   caption ramp and keep it immune to the cutscene fade-out (so white glyphs
//!   stay full-brightness through fades).
//!
//! Everything is re-authored from the reverse-engineered algorithm + verified
//! hardware facts (docs/17) and assembled by the in-house
//! [`crate::pce::assembler`] — no external assembler, no copied compiled bytes.
//! The whole bank-0 free block is one assembly pass so every routine/global
//! label resolves together; each hook is a small separate patch that references
//! the resolved routine address. All splice sites' displaced bytes were
//! byte-verified against the JP base by disassembly (see `subtitle_asm_tests`).

use anyhow::Result;

use crate::build::asm_patch::BinaryPatch;
use crate::build::subtitle_patch::AssembledSubtitles;
use crate::pce::assembler::Asm;
use crate::pce::instruction::{AddrMode, Operation};

/// Bank 0 of `intro_21.bin` maps to slot 2 at cutscene time (logical `$4000`);
/// file offset = logical − `$4000`.
const SLOT2_BASE: u16 = 0x4000;
/// Free run at the tail of bank 0 for the driver block (0x90A bytes of `$FF`).
const FREE_FILE_OFF: usize = 0x16F6;
const FREE_LOGICAL: u16 = SLOT2_BASE + FREE_FILE_OFF as u16;
/// Byte length of the free run (`$16F6..=$1FFF`) — the block must fit.
const FREE_RUN_LEN: usize = 0x2000 - FREE_FILE_OFF;

// --- B (SAT injection) constants (docs/17 hardware reference) ---
const HOOK_SAT_FILE: u32 = 0x10AA; // logical $50AA
const BASE_X: u16 = 0x0040; // subtitleBaseX = $20 + 32
const BASE_Y: u16 = 0x00C0; // subtitleBaseY = 192
const FLAGS: u16 = 0x008F; // sprite palette 15 + foreground priority
const VDC_DL: u16 = 0x0002; // VRAM/register data low
const VDC_DH: u16 = 0x0003; // VRAM/register data high
const SAT_LO: u8 = 0x17; // running SAT VRAM write address (low)
const SAT_HI: u8 = 0x18; // running SAT VRAM write address (high)
const SAT_IDX: u8 = 0x19; // running SAT slot index
const SATBASE_HI: u16 = 0x2215; // satBase high byte (displaced make-up work)

// --- E (palette forcing) constants ---
const SUB_PAL_INDEX: u16 = 0x1F; // caption sprite palette line
const PAL_LINE_SIZE: u16 = 0x20; // 16 colours × 2 bytes
const LOCAL_BASE_PALETTE: u16 = 0x29C5; // work-RAM base palette image
const TRUE_DISPLAY_PALETTE: u16 = 0xA600; // live display palette (post-fade)
/// Destination of the caption ramp inside the base-palette image.
const BASE_PAL_DST: u16 = LOCAL_BASE_PALETTE + SUB_PAL_INDEX * PAL_LINE_SIZE; // $2DA5
/// Destination of the caption ramp inside the live display palette.
const DISPLAY_PAL_DST: u16 = TRUE_DISPLAY_PALETTE + SUB_PAL_INDEX * PAL_LINE_SIZE; // $A9E0

// E splice sites (all in intro_21.bin), file offsets + verified displaced work.
const HOOK_PF1_FILE: u32 = 0x14AB; // $54AB: displaced `stz $2C / stz $2D`
const HOOK_PINIT_FILE: u32 = 0x16C5; // $56C5: initial palette-image line $1F (data)
const HOOK_PF4_FILE: u32 = 0x13B7; // $53B7: displaced `lda $35 / tam #$20`
const HOOK_PF5_FILE: u32 = 0x009B; // $409B: displaced `lda #0 / ldy #8` (→ $409F)
const HOOK_NF1_FILE: u32 = 0x225C; // $625C: fade-loop bound `cmp #$20` → `cmp #$1F`
const HOOK_NF2_FILE: u32 = 0x2265; // $6265: displaced `sta $538C`

// Make-up-work targets displaced by the E hooks (verified by disassembly).
const PF_STZ_A: u8 = 0x2C;
const PF_STZ_B: u8 = 0x2D;
const PF2_LDA_ZP: u8 = 0x35;
const PF2_TAM_MASK: u8 = 0x20; // tam #$20 → MPR5
const SCENE_BACK_TO_FRONT: u16 = 0x61C0; // jsr: copy back→front palettes at 0 brightness
const SCENE_MODIFIED_FLAG: u16 = 0x5390; // sta #$80: flag last palette line as modified
const SCENE_RETURN: u16 = 0x409F; // jmp: displaced `jsr addActiveTask`
const NF_STA_538C: u16 = 0x538C; // sta: make-up for the displaced palette-modified store

// --- C/D (opcode dispatch + frame load path) constants ---
const HOOK_DISPATCH_FILE: u32 = 0x00C7; // $40C7: jmp extraOpsCheck (over lda $2865,X)
const HOOK_FREESLOTS_FILE: u32 = 0x0FFB; // $4FFB: jsr freeHighPrioritySlots (over stx $15/clx)
/// Reference-patch hook that disables the tall-scene automatic graphics load.
/// The tilemap autoload remains active; the subtitle cue plan performs the
/// graphics transfers manually after each caption has been retired.
const HOOK_TALL_AUTOLOAD_FILE: u32 = 0x7B4B; // logical $7B4B: `pha / cmp #$00`
const TALL_AUTOLOAD_SKIP: u16 = 0x7B5A;
const BANK0B_FILE: usize = 0x17A00; // bank $0B `$FF` free run ($17A00..=$17FFF)
const BANK0B_LOGICAL: u16 = 0x7A00; // bank $0B mapped into slot 3 ($6000 + $1A00)
const BANK0B_FREE_LEN: usize = 0x18000 - 0x17A00;
const BANK0B_ROMBANK: u8 = 0x0B; // loader bank number (`lda #:setUpSceneById`)
const NEW_OP_BANK: u8 = 0x08; // newCutOpBankNum — script-data bank mapped into slot 3
const NEW_OP_TOKEN: u8 = 0xFF; // newCutOpBankToken

// JP cutscene-player addresses reproduced or called by C/D.
const DISP_ORIG: u16 = 0x40CA; // original opcode dispatcher continuation
const DISP_JSR_SLOT: u16 = 0x40E1; // the JP dispatcher's self-modified `jsr $0000`
const DISP_JSR_LO: u16 = 0x40E2; // ...its operand low byte
const DISP_JSR_HI: u16 = 0x40E3; // ...and high byte
const MEM_BASE: u16 = 0x2701; // memBaseOffset (runtime bank base added before tam)
const TAM_SLOT3: u8 = 0x08; // `tam #$08` maps A into slot 3
const OP_BANK_TABLE: u16 = 0x2865; // per-task bank-number table (dispatch make-up read)
const OP_ID_TABLE: u16 = 0x2845; // per-task op-id table
const ADD_ACTIVE_TASK: u16 = 0x42A3;
const ADD_IDLE_TASK: u16 = 0x4380;
const TILE_LOAD: u16 = 0x61EB; // JP AC→VRAM tile-load entry (loadSubs / progressive tail)
const SCRIPT_PTR: u8 = 0x41; // scriptPtr zero-page pointer
const BUTTONS_PRESSED: u16 = 0x2228;
const BUTTON_MASK: u8 = 0x45;
const WAIT_ENTRY: u16 = 0x6671; // JP timed-wait entry (cut_waitStd tail)
const WAIT_FLAG: u16 = 0x6651; // "button not yet pressed" flag cleared before waiting
const AC_DATA: u16 = 0x1A00; // Arcade Card ch0 data port (TAI source)
const AC_ADDR_LO: u16 = 0x1A02;
const AC_ADDR_MID: u16 = 0x1A03;
const AC_ADDR_HI: u16 = 0x1A04;
const AC_OFF_LO: u16 = 0x1A05;
const AC_OFF_HI: u16 = 0x1A06;

// Bank-0 globals live at a fixed layout at the head of the free block; the
// separate bank-$0B loader block references them by these constant addresses.
const G_ATTR_BUFFER: u16 = FREE_LOGICAL; // $56F6
const G_NUM_PATTERNS: u16 = FREE_LOGICAL + 64; // $5736
const G_BASE_PATTERN: u16 = FREE_LOGICAL + 65; // $5737 (lo), +66 (hi)
const G_SCENE_ID: u16 = FREE_LOGICAL + 68; // $573A

// Op ids within the new-op jump table (bank token $FF).
const OP_SHOW_SUBS_DELAYED_SUBTASK: u8 = 0x07;
const OP_CLEAR_SUBS_DELAYED_SUBTASK: u8 = 0x09;

/// Per-cutscene frame counts (intro 16, preboss 56, ending 10) — the size of
/// each scene's per-frame load tables. The Grp/Attr/Num/Size tables are filled
/// at build time from `assemble_subtitles`; the driver emits zero placeholders.
const SCENE_FRAME_COUNTS: [usize; 3] = [16, 56, 10];

/// Per-frame VRAM destination (word address) for each caption's patterns —
/// reverse-engineered from the reference `cutscene_tables.inc` (`sceneNVramDstTable`).
/// This is a data-*independent* VRAM layout (the free-VRAM slots around each
/// cutscene's own graphics are unchanged), so it is baked into the driver;
/// only Grp/Attr/Num/Size depend on the Korean caption sizes. A KR caption that
/// is larger than the EN one at the same frame could overflow its slot — an
/// Arcade-Card-emulator check, flagged in docs/17.
const VRAMDST_INTRO: [u16; 16] = [
    0x7800, 0x7800, 0x7800, 0x6200, 0x0E00, 0x2200, 0x3900, 0x4900, 0x7000, 0x2000, 0x2000, 0x5800,
    0x5800, 0x5800, 0x0900, 0x0900,
];
const VRAMDST_PREBOSS: [u16; 56] = [
    0x6000, 0x6000, 0x6000, 0x6000, 0x6000, 0x6000, 0x6000, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900,
    0x0900, 0x0900, 0x0900, 0x0900, 0x7D00, 0x7D00, 0x7D00, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900,
    0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900,
    0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900,
    0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900,
];
const VRAMDST_ENDING: [u16; 10] = [
    0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x0900, 0x6DC0, 0x6DC0, 0x6DC0, 0x0900,
];

fn vramdst(scene: usize) -> &'static [u16] {
    match scene {
        0 => &VRAMDST_INTRO,
        1 => &VRAMDST_PREBOSS,
        _ => &VRAMDST_ENDING,
    }
}

fn imm(v: u8) -> AddrMode {
    AddrMode::Immediate { imm: v }
}
fn zp(a: u8) -> AddrMode {
    AddrMode::ZeroPage { addr: a }
}
fn av(a: u16) -> AddrMode {
    AddrMode::Absolute { addr: a }
}

/// The assembled driver: one free-block patch, the hook splices, and the
/// resolved addresses other hooks (C/D/F) will reference.
pub struct SubtitleDriver {
    /// The whole bank-0 free block (globals + B/E/C/D routines) at file `0x16F6`.
    pub block: BinaryPatch,
    /// The bank-$0B free block (self-modifying loaders + scene tables) at file
    /// `0x17A00`. Its scene-table bytes are placeholders filled at build time.
    pub loader_block: BinaryPatch,
    /// Every splice patch (SAT + palette + dispatch hooks), each labelled for
    /// conflict diagnostics.
    pub hooks: Vec<BinaryPatch>,
    /// Runtime globals the other driver hooks read/write.
    pub globals: SubtitleGlobals,
    /// Resolved routine addresses (for docs/tests/later hooks).
    pub routines: DriverRoutines,
}

/// Addresses (in the `$56F6+` free block) of the globals the driver hooks set:
/// the (x,y) attribute buffer, pattern count, base pattern, the on/off flag,
/// and the scene id.
#[derive(Debug, Clone, Copy)]
pub struct SubtitleGlobals {
    pub attr_buffer: u16,
    pub num_patterns: u16,
    pub base_pattern: u16,
    pub subtitles_on: u16,
    pub scene_id: u16,
}

/// Resolved CPU addresses of the driver routines.
#[derive(Debug, Clone, Copy)]
pub struct DriverRoutines {
    pub generate_sat: u16,
    pub palette_data: u16,
    pub do_palette_force: u16,
    pub do_palette_force2: u16,
    pub force_palette_at_scene_start: u16,
    pub copy_subtitle_palette: u16,
    // C/D
    pub extra_ops_check: u16,
    pub free_high_priority_slots: u16,
    pub new_op_jump_table: u16,
    pub set_up_scene_by_id: u16,
    pub prep_sub_load_args: u16,
    pub load_sub_attributes: u16,
}

/// The 16-colour grayscale caption ramp, as VCE colour words (`G<<6|R<<3|B`
/// with `G=R=B=count/2`) in little-endian bytes. Shared by the free-block copy
/// source and the initial-palette-image overwrite.
fn grayscale_ramp() -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    for count in 0u16..16 {
        let v = count / 2; // 0..7
        let word = v | (v << 3) | (v << 6);
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

/// Assemble the whole subtitle ASM driver (hooks B + E).
pub fn build_driver() -> Result<SubtitleDriver> {
    let mut a = Asm::new(FREE_LOGICAL);

    // ---- globals (writable CD-RAM; these bytes are the initial image) ----
    a.label("attrBuffer").db(vec![0u8; 64]); // 32 sprites × (x,y)
    a.label("numPatterns").db(vec![0u8]);
    a.label("basePattern_lo").db(vec![0u8]);
    a.label("basePattern_hi").db(vec![0u8]);
    a.label("subtitlesOn").db(vec![0u8]);
    a.label("sceneId").db(vec![0xFFu8]);
    a.label("curPattern_lo").db(vec![0u8]);
    a.label("curPattern_hi").db(vec![0u8]);

    // ---- B: generateSubtitleSat ----
    build_generate_sat(&mut a);

    // ---- E: palette-force data + routines ----
    a.label("paletteData").db(grayscale_ramp());
    build_palette_routines(&mut a);

    // ---- C + D (bank 0): dispatch, jump table, handlers, helpers ----
    // Assemble the bank-$0B loaders first so the handlers can call them by their
    // resolved addresses (the loaders in turn reference bank-0 globals, which sit
    // at the fixed G_* addresses at the head of this block).
    let loader_asm = build_loaders_bank0b()?;
    let loaders = LoaderAddrs {
        set_up_scene: loader_asm.labels["setUpSceneById"],
        prep_args: loader_asm.labels["prepSubLoadArgs"],
        load_attrs: loader_asm.labels["loadSubAttributes"],
    };
    build_ops_bank0(&mut a, &loaders);

    let block = a.assemble()?;
    let lbl = |n: &str| block.labels[n];

    let globals = SubtitleGlobals {
        attr_buffer: lbl("attrBuffer"),
        num_patterns: lbl("numPatterns"),
        base_pattern: lbl("basePattern_lo"),
        subtitles_on: lbl("subtitlesOn"),
        scene_id: lbl("sceneId"),
    };
    // The bank-$0B loaders were assembled against these fixed global addresses;
    // the actual layout must agree or their absolute references are wrong.
    debug_assert_eq!(globals.attr_buffer, G_ATTR_BUFFER);
    debug_assert_eq!(globals.num_patterns, G_NUM_PATTERNS);
    debug_assert_eq!(globals.base_pattern, G_BASE_PATTERN);
    debug_assert_eq!(globals.scene_id, G_SCENE_ID);
    let routines = DriverRoutines {
        generate_sat: lbl("gen"),
        palette_data: lbl("paletteData"),
        do_palette_force: lbl("doSubtitlePaletteForce"),
        do_palette_force2: lbl("doSubtitlePaletteForce2"),
        force_palette_at_scene_start: lbl("forceSubtitlePaletteAtSceneStart"),
        copy_subtitle_palette: lbl("copySubtitlePalette"),
        extra_ops_check: lbl("extraOpsCheck"),
        free_high_priority_slots: lbl("freeHighPrioritySlots"),
        new_op_jump_table: lbl("newOpJumpTable"),
        set_up_scene_by_id: loaders.set_up_scene,
        prep_sub_load_args: loaders.prep_args,
        load_sub_attributes: loaders.load_attrs,
    };

    if block.bytes.len() > FREE_RUN_LEN {
        anyhow::bail!(
            "subtitle driver block {} bytes exceeds bank-0 free run {}",
            block.bytes.len(),
            FREE_RUN_LEN
        );
    }

    let hooks = vec![
        // B — SAT hook: `JSR gen ; NOP ; NOP` over displaced `lda $2215/sta $18`.
        jsr_pad("subtitle-sat-hook", HOOK_SAT_FILE, routines.generate_sat, 2),
        // E — palette force 1: `JSR doSubtitlePaletteForce ; NOP` over `stz $2C/stz $2D`.
        jsr_pad(
            "palette-force-1",
            HOOK_PF1_FILE,
            routines.do_palette_force,
            1,
        ),
        // E — palette force 4: `JSR doSubtitlePaletteForce2 ; NOP` over `lda $35/tam #$20`.
        jsr_pad(
            "palette-force-4",
            HOOK_PF4_FILE,
            routines.do_palette_force2,
            1,
        ),
        // E — palette force 5: `JMP forceSubtitlePaletteAtSceneStart` over `lda #0/ldy #8`.
        jmp_hook(
            "palette-force-5",
            HOOK_PF5_FILE,
            routines.force_palette_at_scene_start,
        ),
        // E — initial palette image: overwrite line $1F with the caption ramp.
        BinaryPatch::new("palette-init", HOOK_PINIT_FILE, grayscale_ramp()),
        // E — fade-loop bound: `cmp #$1F` so the fade skips the caption line.
        BinaryPatch::new(
            "palette-nofade-1",
            HOOK_NF1_FILE,
            encode_cmp_imm(SUB_PAL_INDEX as u8),
        ),
        // E — fade-loop tail: `JMP copySubtitlePalette` over `sta $538C`.
        jmp_hook(
            "palette-nofade-2",
            HOOK_NF2_FILE,
            routines.copy_subtitle_palette,
        ),
        // C — new-op dispatch: `JMP extraOpsCheck` over displaced `lda $2865,X`.
        jmp_hook(
            "opcode-dispatch",
            HOOK_DISPATCH_FILE,
            routines.extra_ops_check,
        ),
        // D-aux — free high-priority slots: `JSR freeHighPrioritySlots` over `stx $15/clx`.
        jsr_pad(
            "free-high-prio-slots",
            HOOK_FREESLOTS_FILE,
            routines.free_high_priority_slots,
            0,
        ),
        // Reference cutscene prerequisite: suppress the one tall scene's
        // automatic pattern loader. The cue plan below reproduces those
        // transfers manually after captions are no longer using the VRAM.
        jmp_hook(
            "disable-tall-scene-auto-graphics-load",
            HOOK_TALL_AUTOLOAD_FILE,
            TALL_AUTOLOAD_SKIP,
        ),
    ];

    Ok(SubtitleDriver {
        block: BinaryPatch::new("subtitle-driver", FREE_FILE_OFF as u32, block.bytes),
        loader_block: BinaryPatch::new("subtitle-loaders", BANK0B_FILE as u32, loader_asm.bytes),
        hooks,
        globals,
        routines,
    })
}

/// B — the SAT-injection routine. Runs at the `$50AA` splice, before the JP
/// builder emits game sprites; prepends caption sprites into the low SAT slots.
fn build_generate_sat(a: &mut Asm) {
    a.label("gen");
    // make-up work: the displaced `lda $2215 / sta $18`.
    a.insn(Operation::Lda, av(SATBASE_HI));
    a.insn(Operation::Sta, zp(SAT_HI));
    // gate: nothing to do if captions are off.
    a.abs(Operation::Lda, "subtitlesOn");
    a.branch(Operation::Beq, "gen_done");
    a.abs(Operation::Lda, "numPatterns");
    a.insn(Operation::Phy, AddrMode::Implied);
    // X = 2 × count (two attribute bytes per sprite, consumed back-to-front).
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.insn(Operation::Tax, AddrMode::Implied);
    // The game reserves the first two SAT slots: skip them.
    a.insn(Operation::Inc, zp(SAT_IDX));
    a.insn(Operation::Inc, zp(SAT_IDX));
    // Advance the VRAM write cursor $17/$18 by 8 words (2 sprites × 4 words).
    a.insn(Operation::Lda, zp(SAT_LO));
    a.insn(Operation::Clc, AddrMode::Implied);
    a.insn(Operation::Adc, imm(8));
    a.insn(Operation::Sta, zp(SAT_LO));
    a.insn(Operation::Cla, AddrMode::Implied);
    a.insn(Operation::Adc, zp(SAT_HI));
    a.insn(Operation::Sta, zp(SAT_HI));
    // curPattern = basePattern (consumed by predecrement in the loop).
    a.abs(Operation::Lda, "basePattern_lo");
    a.abs(Operation::Sta, "curPattern_lo");
    a.abs(Operation::Lda, "basePattern_hi");
    a.abs(Operation::Sta, "curPattern_hi");

    a.label("gen_loop");
    // Set MAWR = $17/$18 (word address), then bump $17/$18 by 4 for next sprite.
    a.insn(Operation::St0, imm(0x00)); // select MAWR
    a.insn(Operation::Lda, zp(SAT_LO));
    a.insn(Operation::Sta, av(VDC_DL));
    a.insn(Operation::Clc, AddrMode::Implied);
    a.insn(Operation::Adc, imm(4));
    a.insn(Operation::Sta, zp(SAT_LO));
    a.insn(Operation::Lda, zp(SAT_HI));
    a.insn(Operation::Sta, av(VDC_DH)); // commits MAWR
    a.insn(Operation::Adc, imm(0x00));
    a.insn(Operation::Sta, zp(SAT_HI));
    a.insn(Operation::St0, imm(0x02)); // select VWR — begin writing the 4 words

    // word 0: Y = attrBuffer[--X] + BASE_Y
    a.insn(Operation::Dex, AddrMode::Implied);
    a.abs_x(Operation::Lda, "attrBuffer");
    a.insn(Operation::Clc, AddrMode::Implied);
    a.insn(Operation::Adc, imm(BASE_Y as u8));
    a.insn(Operation::Sta, av(VDC_DL));
    a.insn(Operation::Cla, AddrMode::Implied);
    a.insn(Operation::Adc, imm((BASE_Y >> 8) as u8));
    a.insn(Operation::Sta, av(VDC_DH));
    // word 1: X = attrBuffer[--X] + BASE_X
    a.insn(Operation::Dex, AddrMode::Implied);
    a.abs_x(Operation::Lda, "attrBuffer");
    a.insn(Operation::Clc, AddrMode::Implied);
    a.insn(Operation::Adc, imm(BASE_X as u8));
    a.insn(Operation::Sta, av(VDC_DL));
    a.insn(Operation::Cla, AddrMode::Implied);
    a.insn(Operation::Adc, imm((BASE_X >> 8) as u8));
    a.insn(Operation::Sta, av(VDC_DH));
    // word 2: pattern code = curPattern, predecremented by 2 (patterns run in reverse)
    a.abs(Operation::Lda, "curPattern_lo");
    a.insn(Operation::Sec, AddrMode::Implied);
    a.insn(Operation::Sbc, imm(2));
    a.insn(Operation::Sta, av(VDC_DL));
    a.abs(Operation::Sta, "curPattern_lo");
    a.abs(Operation::Lda, "curPattern_hi");
    a.insn(Operation::Sbc, imm(0x00));
    a.insn(Operation::Sta, av(VDC_DH));
    a.abs(Operation::Sta, "curPattern_hi");
    // word 3: attribute flags (palette 15 + foreground priority)
    a.insn(Operation::St1, imm(FLAGS as u8));
    a.insn(Operation::St2, imm((FLAGS >> 8) as u8));
    // next SAT slot; loop until all attribute bytes consumed.
    a.insn(Operation::Inc, zp(SAT_IDX));
    a.insn(Operation::Cpx, imm(0x00));
    a.branch(Operation::Bne, "gen_loop");
    a.insn(Operation::Ply, AddrMode::Implied);
    a.insn(Operation::Ldx, zp(SAT_IDX)); // hand the updated slot index back to the JP builder
    a.label("gen_done");
    a.insn(Operation::Rts, AddrMode::Implied);
}

/// E — the palette-force routines: keep the caption sprite palette line pinned
/// to the grayscale ramp and immune to the cutscene fade-out.
fn build_palette_routines(a: &mut Asm) {
    // Copy the ramp into the base-palette image, then reproduce the displaced
    // `stz $2C / stz $2D` (a palette-init routine's zeroing of two work bytes).
    a.label("doSubtitlePaletteForce");
    a.block_from_label(Operation::Tii, "paletteData", BASE_PAL_DST, PAL_LINE_SIZE);
    a.insn(Operation::Stz, zp(PF_STZ_A));
    a.insn(Operation::Stz, zp(PF_STZ_B));
    a.insn(Operation::Rts, AddrMode::Implied);

    // Same copy, but reproduce the displaced `lda $35 / tam #$20` (a bank map
    // into MPR5) as make-up work.
    a.label("doSubtitlePaletteForce2");
    a.block_from_label(Operation::Tii, "paletteData", BASE_PAL_DST, PAL_LINE_SIZE);
    a.insn(Operation::Lda, zp(PF2_LDA_ZP));
    a.insn(Operation::Tam, imm(PF2_TAM_MASK));
    a.insn(Operation::Rts, AddrMode::Implied);

    // At scene start: copy back→front palettes at zero brightness (the caption
    // line is special-cased to stay bright), flag the caption line modified,
    // then reproduce the displaced `lda #0 / ldy #8` and return to `$409F`
    // (the `jsr addActiveTask` that followed).
    a.label("forceSubtitlePaletteAtSceneStart");
    a.insn(Operation::Cla, AddrMode::Implied);
    a.insn(Operation::Jsr, av(SCENE_BACK_TO_FRONT));
    a.insn(Operation::Lda, imm(0x80));
    a.insn(Operation::Sta, av(SCENE_MODIFIED_FLAG));
    a.insn(Operation::Lda, imm(0x00));
    a.insn(Operation::Ldy, imm(0x08));
    a.insn(Operation::Jmp, av(SCENE_RETURN));

    // On fade-out completion: copy the caption ramp straight into the live
    // display palette (so it shows at full brightness), then reproduce the
    // displaced `sta $538C` (A = 1 flows in from the caller).
    a.label("copySubtitlePalette");
    a.block_from_label(
        Operation::Tii,
        "paletteData",
        DISPLAY_PAL_DST,
        PAL_LINE_SIZE,
    );
    a.insn(Operation::Sta, av(NF_STA_538C));
    a.insn(Operation::Rts, AddrMode::Implied);
}

/// Emit the `lda #bank / clc / adc memBase / tam #$08` idiom that maps a runtime
/// bank into slot 3.
fn map_bank_slot3(a: &mut Asm, bank: u8) {
    a.insn(Operation::Lda, imm(bank));
    a.insn(Operation::Clc, AddrMode::Implied);
    a.insn(Operation::Adc, av(MEM_BASE));
    a.insn(Operation::Tam, imm(TAM_SLOT3));
}

/// C + D (bank 0, slot 2) — the new-op dispatcher, jump table, twelve op
/// handlers, and their helpers, plus `freeHighPrioritySlots`. Appended to the
/// same bank-0 free block as B/E so every label resolves together; the handlers
/// call the bank-$0B loaders by their resolved addresses (`loaders`).
fn build_ops_bank0(a: &mut Asm, loaders: &LoaderAddrs) {
    // freeHighPrioritySlots ($4FFB): preboss (scene 1) reserves slots 0-11 for
    // captions. Reproduces the displaced `stx $15 / clx`.
    a.label("freeHighPrioritySlots");
    a.insn(Operation::Stx, zp(0x15));
    a.insn(Operation::Clx, AddrMode::Implied);
    a.insn(Operation::Pha, AddrMode::Implied);
    a.abs(Operation::Lda, "sceneId");
    a.insn(Operation::Cmp, imm(1));
    a.branch(Operation::Bne, "fhpsSkip");
    a.insn(Operation::Ldx, imm(12));
    a.label("fhpsSkip");
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Rts, AddrMode::Implied);

    // extraOpsCheck ($40C7 splice target): if the task bank is the $FF token,
    // dispatch through newOpJumpTable; otherwise fall back to the JP dispatcher.
    a.label("extraOpsCheck");
    a.insn(
        Operation::Lda,
        AddrMode::AbsoluteX {
            addr: OP_BANK_TABLE,
        },
    ); // make-up lda $2865,X
    a.insn(Operation::Cmp, imm(NEW_OP_TOKEN));
    a.branch(Operation::Beq, "extraNew");
    a.insn(Operation::Jmp, av(DISP_ORIG)); // jmp $40CA
    a.label("extraNew");
    map_bank_slot3(a, NEW_OP_BANK);
    a.insn(Operation::Lda, AddrMode::AbsoluteX { addr: OP_ID_TABLE }); // op id
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.insn(Operation::Tax, AddrMode::Implied);
    a.abs_x(Operation::Lda, "newOpJumpTable");
    a.insn(Operation::Sta, av(DISP_JSR_LO)); // patch $40E2
    a.abs_x_off(Operation::Lda, "newOpJumpTable", 1);
    a.insn(Operation::Sta, av(DISP_JSR_HI)); // patch $40E3
    a.insn(Operation::Jmp, av(DISP_JSR_SLOT)); // jmp $40E1 (re-enter the self-modified jsr)

    // helpers
    a.label("continueInterpreter");
    a.insn(Operation::Lda, imm(1));
    a.insn(Operation::Ldy, imm(8));
    a.insn(Operation::Jmp, av(ADD_ACTIVE_TASK));

    a.label("loadScriptDataBank");
    map_bank_slot3(a, NEW_OP_BANK);
    a.insn(Operation::Rts, AddrMode::Implied);

    a.label("fetchScriptByte");
    a.insn(Operation::Lda, AddrMode::ZpIndirect { addr: SCRIPT_PTR });
    a.insn(Operation::Inc, zp(SCRIPT_PTR));
    a.branch(Operation::Bne, "fsbSkip");
    a.insn(Operation::Inc, zp(SCRIPT_PTR + 1));
    a.label("fsbSkip");
    a.insn(Operation::Rts, AddrMode::Implied);

    a.label("cancelIfButtonPressed");
    a.insn(Operation::Pha, AddrMode::Implied);
    a.insn(Operation::Lda, av(BUTTONS_PRESSED));
    a.insn(Operation::And, zp(BUTTON_MASK));
    a.branch(Operation::Beq, "cibpSkip");
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Pla, AddrMode::Implied); // discard caller return address too
    a.branch(Operation::Bra, "continueInterpreter");
    a.label("cibpSkip");
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Rts, AddrMode::Implied);

    // jump table (12 entries)
    a.label("newOpJumpTable");
    for h in [
        "cut_showSubs",
        "cut_clearSubs",
        "cut_setUpScene",
        "cut_loadSubs",
        "cut_initProgAcToVram",
        "cut_doProgAcToVram",
        "cut_showSubsDelayed",
        "cut_showSubsDelayed_subtask",
        "cut_clearSubsDelayed",
        "cut_clearSubsDelayed_subtask",
        "cut_waitStd",
        "cut_wait1FrameStd",
    ] {
        a.dw_label(h);
    }

    // op 00: showSubs
    a.label("cut_showSubs");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.abs(Operation::Jsr, "cancelIfButtonPressed");
    a.insn(Operation::Lda, imm(0xFF));
    a.abs(Operation::Sta, "subtitlesOn");
    a.abs(Operation::Jmp, "continueInterpreter");

    // op 01: clearSubs
    a.label("cut_clearSubs");
    a.abs(Operation::Stz, "subtitlesOn");
    a.abs(Operation::Jmp, "continueInterpreter");

    // op 02: setUpScene id
    a.label("cut_setUpScene");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.abs(Operation::Jsr, "fetchScriptByte");
    a.insn(Operation::Pha, AddrMode::Implied);
    map_bank_slot3(a, BANK0B_ROMBANK);
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Jsr, av(loaders.set_up_scene));
    a.abs(Operation::Jmp, "continueInterpreter");

    // op 03: loadSubs id
    a.label("cut_loadSubs");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.abs(Operation::Jsr, "fetchScriptByte");
    a.abs(Operation::Jsr, "cancelIfButtonPressed");
    a.insn(Operation::Tax, AddrMode::Implied);
    map_bank_slot3(a, BANK0B_ROMBANK);
    a.insn(Operation::Txa, AddrMode::Implied);
    a.insn(Operation::Pha, AddrMode::Implied);
    a.insn(Operation::Jsr, av(loaders.load_attrs));
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Jsr, av(loaders.prep_args));
    map_bank_slot3(a, NEW_OP_BANK);
    a.insn(Operation::Jmp, av(TILE_LOAD)); // jmp $61EB (JP AC→VRAM tile load)

    // op 04: initProgressiveAcToVramWrite (reads 7 script bytes)
    a.label("cut_initProgAcToVram");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.insn(Operation::Lda, AddrMode::ZpIndirect { addr: SCRIPT_PTR });
    a.abs(Operation::Sta, "progAcSrc");
    a.insn(Operation::Ldy, imm(1));
    for (y, off) in [(1, 1), (2, 2)] {
        a.insn(Operation::Lda, AddrMode::IndirectY { addr: SCRIPT_PTR });
        a.abs_off(Operation::Sta, "progAcSrc", off);
        if y != 2 {
            a.insn(Operation::Iny, AddrMode::Implied);
        }
    }
    a.insn(Operation::Iny, AddrMode::Implied);
    a.insn(Operation::Lda, AddrMode::IndirectY { addr: SCRIPT_PTR });
    a.abs(Operation::Sta, "progAcDst");
    a.insn(Operation::Iny, AddrMode::Implied);
    a.insn(Operation::Lda, AddrMode::IndirectY { addr: SCRIPT_PTR });
    a.abs_off(Operation::Sta, "progAcDst", 1);
    a.insn(Operation::Iny, AddrMode::Implied);
    a.insn(Operation::Lda, AddrMode::IndirectY { addr: SCRIPT_PTR });
    a.abs(Operation::Sta, "progAcSize");
    a.abs(Operation::Sta, "progAcWordSize");
    a.insn(Operation::Iny, AddrMode::Implied);
    a.insn(Operation::Lda, AddrMode::IndirectY { addr: SCRIPT_PTR });
    a.abs_off(Operation::Sta, "progAcSize", 1);
    a.abs_off(Operation::Sta, "progAcWordSize", 1);
    // word size = byte size / 2
    a.abs_off(Operation::Lsr, "progAcWordSize", 1);
    a.abs(Operation::Ror, "progAcWordSize");
    // advance scriptPtr by 7
    a.insn(Operation::Lda, imm(7));
    a.insn(Operation::Clc, AddrMode::Implied);
    a.insn(Operation::Adc, zp(SCRIPT_PTR));
    a.insn(Operation::Sta, zp(SCRIPT_PTR));
    a.insn(Operation::Cla, AddrMode::Implied);
    a.insn(Operation::Adc, zp(SCRIPT_PTR + 1));
    a.insn(Operation::Sta, zp(SCRIPT_PTR + 1));
    a.abs(Operation::Jmp, "continueInterpreter");

    // op 05: doProgressiveAcToVramWrite (one chunk per call)
    a.label("cut_doProgAcToVram");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.abs(Operation::Jsr, "cancelIfButtonPressed");
    // src → $1E-20, advance src by size
    a.abs(Operation::Lda, "progAcSrc");
    a.insn(Operation::Sta, zp(0x1E));
    a.insn(Operation::Clc, AddrMode::Implied);
    a.abs(Operation::Adc, "progAcSize");
    a.abs(Operation::Sta, "progAcSrc");
    a.abs_off(Operation::Lda, "progAcSrc", 1);
    a.insn(Operation::Sta, zp(0x1F));
    a.abs_off(Operation::Adc, "progAcSize", 1);
    a.abs_off(Operation::Sta, "progAcSrc", 1);
    a.abs_off(Operation::Lda, "progAcSrc", 2);
    a.insn(Operation::Sta, zp(0x20));
    a.insn(Operation::Adc, imm(0));
    a.abs_off(Operation::Sta, "progAcSrc", 2);
    // dst → $24-25, advance dst by word size
    a.abs(Operation::Lda, "progAcDst");
    a.insn(Operation::Sta, zp(0x24));
    a.insn(Operation::Clc, AddrMode::Implied);
    a.abs(Operation::Adc, "progAcWordSize");
    a.abs(Operation::Sta, "progAcDst");
    a.abs_off(Operation::Lda, "progAcDst", 1);
    a.insn(Operation::Sta, zp(0x25));
    a.abs_off(Operation::Adc, "progAcWordSize", 1);
    a.abs_off(Operation::Sta, "progAcDst", 1);
    // size → $22-23
    a.abs(Operation::Lda, "progAcSize");
    a.insn(Operation::Sta, zp(0x22));
    a.abs_off(Operation::Lda, "progAcSize", 1);
    a.insn(Operation::Sta, zp(0x23));
    a.insn(Operation::Jmp, av(TILE_LOAD)); // jmp $61EB

    // op 06/07: showSubsDelayed id (+ its self-rescheduling subtask)
    a.label("cut_showSubsDelayed");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.abs(Operation::Jsr, "fetchScriptByte");
    a.abs(Operation::Jsr, "cancelIfButtonPressed");
    a.abs(Operation::Sta, "subDelayCounter");
    a.branch(Operation::Bsr, "showSubsAddSelf");
    a.abs(Operation::Jmp, "continueInterpreter");

    a.label("cut_showSubsDelayed_subtask");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.abs(Operation::Dec, "subDelayCounter");
    a.branch(Operation::Bne, "showSubsAddSelf");
    a.insn(Operation::Lda, imm(0xFF));
    a.abs(Operation::Sta, "subtitlesOn");
    a.insn(Operation::Rts, AddrMode::Implied);
    a.label("showSubsAddSelf");
    a.insn(Operation::Lda, imm(OP_SHOW_SUBS_DELAYED_SUBTASK));
    a.insn(Operation::Ldy, imm(NEW_OP_TOKEN));
    a.insn(Operation::Ldx, imm(1));
    a.insn(Operation::Jmp, av(ADD_IDLE_TASK));

    // op 08/09: clearSubsDelayed id (+ subtask)
    a.label("cut_clearSubsDelayed");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.abs(Operation::Jsr, "fetchScriptByte");
    a.abs(Operation::Jsr, "cancelIfButtonPressed");
    a.abs(Operation::Sta, "subClearDelayCounter");
    a.branch(Operation::Bsr, "clearSubsAddSelf");
    a.abs(Operation::Jmp, "continueInterpreter");

    a.label("cut_clearSubsDelayed_subtask");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.abs(Operation::Dec, "subClearDelayCounter");
    a.branch(Operation::Bne, "clearSubsAddSelf");
    a.abs(Operation::Stz, "subtitlesOn");
    a.insn(Operation::Rts, AddrMode::Implied);
    a.label("clearSubsAddSelf");
    a.insn(Operation::Lda, imm(OP_CLEAR_SUBS_DELAYED_SUBTASK));
    a.insn(Operation::Ldy, imm(NEW_OP_TOKEN));
    a.insn(Operation::Ldx, imm(1));
    a.insn(Operation::Jmp, av(ADD_IDLE_TASK));

    // op 0A: waitStd (2-byte delay)
    a.label("cut_waitStd");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.insn(Operation::Lda, AddrMode::ZpIndirect { addr: SCRIPT_PTR });
    a.insn(Operation::Sta, zp(0x43));
    a.insn(Operation::Ldy, imm(1));
    a.insn(Operation::Lda, AddrMode::IndirectY { addr: SCRIPT_PTR });
    a.insn(Operation::Sta, zp(0x44));
    a.insn(Operation::Lda, zp(SCRIPT_PTR));
    a.insn(Operation::Clc, AddrMode::Implied);
    a.insn(Operation::Adc, imm(2));
    a.insn(Operation::Sta, zp(SCRIPT_PTR));
    a.insn(Operation::Cla, AddrMode::Implied);
    a.insn(Operation::Adc, zp(SCRIPT_PTR + 1));
    a.insn(Operation::Sta, zp(SCRIPT_PTR + 1));
    a.label("waitFinish");
    a.insn(Operation::Stz, av(WAIT_FLAG)); // $6651: flag as not yet pressed
    a.insn(Operation::Lda, imm(0x08));
    a.insn(Operation::Sta, zp(BUTTON_MASK));
    a.insn(Operation::Jmp, av(WAIT_ENTRY)); // jmp $6671

    // op 0B: wait1FrameStd
    a.label("cut_wait1FrameStd");
    a.abs(Operation::Jsr, "loadScriptDataBank");
    a.insn(Operation::Lda, imm(1));
    a.insn(Operation::Sta, zp(0x43));
    a.insn(Operation::Stz, zp(0x44));
    a.branch(Operation::Bra, "waitFinish");

    // op globals (bank 0)
    a.label("progAcSrc").db(vec![0u8; 3]);
    a.label("progAcDst").db(vec![0u8; 2]);
    a.label("progAcSize").db(vec![0u8; 2]);
    a.label("progAcWordSize").db(vec![0u8; 2]);
    a.label("subDelayCounter").db(vec![0u8]);
    a.label("subClearDelayCounter").db(vec![0u8]);
}

/// Resolved addresses of the bank-$0B loader routines the bank-0 handlers call.
#[derive(Debug, Clone, Copy)]
struct LoaderAddrs {
    set_up_scene: u16,
    prep_args: u16,
    load_attrs: u16,
}

/// D (bank $0B, slot 3) — the self-modifying per-frame loaders + scene tables.
/// `setUpSceneById` wires each loader's table-base operand for the active scene;
/// `loadSubAttributes` DMAs the (x,y) attribute pairs from the Arcade Card into
/// the bank-0 attr buffer and records the pattern count; `prepSubLoadArgs`
/// derives the VRAM pattern base. All three read per-frame tables whose bytes
/// are filled at build time from `assemble_subtitles` (zero placeholders here).
fn build_loaders_bank0b() -> Result<crate::pce::assembler::Assembled> {
    let mut a = Asm::new(BANK0B_LOGICAL);

    // setUpSceneById: A = scene id → patch each loader's table-base operand.
    a.label("setUpSceneById");
    a.insn(Operation::Sta, av(G_SCENE_ID));
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.insn(Operation::Tax, AddrMode::Implied);
    for (base, cmd) in [
        ("sceneGrpBaseTable", "prepSrcCmd"),
        ("sceneVramDstBaseTable", "prepDstCmd"),
        ("scenePatternSizeBaseTable", "prepSizeCmd"),
        ("sceneAttrBaseTable", "loadSrcCmd"),
        ("sceneNumPatternsBaseTable", "loadSizeCmd"),
    ] {
        a.abs_x(Operation::Lda, base);
        a.abs_off(Operation::Sta, cmd, 1);
        a.abs_x_off(Operation::Lda, base, 1);
        a.abs_off(Operation::Sta, cmd, 2);
    }
    a.insn(Operation::Rts, AddrMode::Implied);

    a.label("argLoadTemp").db(vec![0u8]);

    // prepSubLoadArgs: A = frame id → src ptr $1E-20, VRAM pattern base.
    a.label("prepSubLoadArgs");
    a.insn(Operation::Pha, AddrMode::Implied);
    // X = id*3
    a.abs(Operation::Sta, "argLoadTemp");
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.insn(Operation::Clc, AddrMode::Implied);
    a.abs(Operation::Adc, "argLoadTemp");
    a.insn(Operation::Tax, AddrMode::Implied);
    a.insn(Operation::Ldy, imm(3));
    a.label("prepLoop1");
    a.label("prepSrcCmd");
    a.insn(Operation::Lda, AddrMode::AbsoluteX { addr: 0 }); // self-modified base
    a.insn(Operation::Pha, AddrMode::Implied);
    a.insn(Operation::Inx, AddrMode::Implied);
    a.insn(Operation::Dey, AddrMode::Implied);
    a.branch(Operation::Bne, "prepLoop1");
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, zp(0x20)); // high
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, zp(0x1F)); // mid
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, zp(0x1E)); // lo
    a.insn(Operation::Pla, AddrMode::Implied);
    // dst: X = id*2
    a.insn(Operation::Pha, AddrMode::Implied);
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.insn(Operation::Tax, AddrMode::Implied);
    a.insn(Operation::Ldy, imm(2));
    a.label("prepLoop2");
    a.label("prepDstCmd");
    a.insn(Operation::Lda, AddrMode::AbsoluteX { addr: 0 });
    a.insn(Operation::Pha, AddrMode::Implied);
    a.insn(Operation::Inx, AddrMode::Implied);
    a.insn(Operation::Dey, AddrMode::Implied);
    a.branch(Operation::Bne, "prepLoop2");
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, zp(0x25));
    a.insn(Operation::Sta, av(G_BASE_PATTERN + 1)); // subtitleBasePattern+1
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, zp(0x24));
    a.insn(Operation::Sta, av(G_BASE_PATTERN)); // subtitleBasePattern+0
    // reduce raw VRAM address to a pattern number (>>5).
    for _ in 0..5 {
        a.insn(Operation::Lsr, av(G_BASE_PATTERN + 1));
        a.insn(Operation::Ror, av(G_BASE_PATTERN));
    }
    a.insn(Operation::Pla, AddrMode::Implied);
    // size: X = id*2
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.insn(Operation::Tax, AddrMode::Implied);
    a.insn(Operation::Ldy, imm(2));
    a.label("prepLoop3");
    a.label("prepSizeCmd");
    a.insn(Operation::Lda, AddrMode::AbsoluteX { addr: 0 });
    a.insn(Operation::Pha, AddrMode::Implied);
    a.insn(Operation::Inx, AddrMode::Implied);
    a.insn(Operation::Dey, AddrMode::Implied);
    a.branch(Operation::Bne, "prepLoop3");
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, zp(0x23)); // high
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, zp(0x22)); // lo
    // basePattern += lastLoadedSubNumPatterns*2 (the loader's expected format).
    a.abs(Operation::Lda, "lastLoadedSubNumPatterns");
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.insn(Operation::Clc, AddrMode::Implied);
    a.insn(Operation::Adc, av(G_BASE_PATTERN));
    a.insn(Operation::Sta, av(G_BASE_PATTERN));
    a.insn(Operation::Cla, AddrMode::Implied);
    a.insn(Operation::Adc, av(G_BASE_PATTERN + 1));
    a.insn(Operation::Sta, av(G_BASE_PATTERN + 1));
    a.insn(Operation::Rts, AddrMode::Implied);

    a.label("lastLoadedSubNumPatterns").db(vec![0u8]);

    // loadSubAttributes: A = frame id → AC attr DMA into the bank-0 attr buffer.
    a.label("loadSubAttributes");
    a.insn(Operation::Pha, AddrMode::Implied);
    a.abs(Operation::Sta, "argLoadTemp");
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.insn(Operation::Clc, AddrMode::Implied);
    a.abs(Operation::Adc, "argLoadTemp");
    a.insn(Operation::Tax, AddrMode::Implied);
    a.insn(Operation::Ldy, imm(3));
    a.label("loadLoopA");
    a.label("loadSrcCmd");
    a.insn(Operation::Lda, AddrMode::AbsoluteX { addr: 0 });
    a.insn(Operation::Pha, AddrMode::Implied);
    a.insn(Operation::Inx, AddrMode::Implied);
    a.insn(Operation::Dey, AddrMode::Implied);
    a.branch(Operation::Bne, "loadLoopA");
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, av(AC_ADDR_HI)); // $1A04
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, av(AC_ADDR_MID)); // $1A03
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Sta, av(AC_ADDR_LO)); // $1A02
    a.insn(Operation::Pla, AddrMode::Implied);
    a.insn(Operation::Stz, av(AC_OFF_LO)); // $1A05
    a.insn(Operation::Stz, av(AC_OFF_HI)); // $1A06
    a.insn(Operation::Tax, AddrMode::Implied); // X = id (num-patterns table is 1 byte/frame)
    a.label("loadSizeCmd");
    a.insn(Operation::Lda, AddrMode::AbsoluteX { addr: 0 });
    a.abs(Operation::Sta, "lastLoadedSubNumPatterns");
    a.insn(Operation::Sta, av(G_NUM_PATTERNS)); // subtitleNumPatterns
    a.insn(Operation::Asl, AddrMode::Accumulator);
    a.abs_off(Operation::Sta, "transferCommand", 5); // self-modify TAI length low
    a.label("transferCommand");
    a.insn(
        Operation::Tai,
        AddrMode::BlockTransfer {
            src: AC_DATA,
            dst: G_ATTR_BUFFER,
            len: 0,
        },
    );
    a.insn(Operation::Rts, AddrMode::Implied);

    // --- scene tables (contents filled at build time; zero placeholders) ---
    emit_scene_tables(&mut a);

    let out = a.assemble()?;
    if out.bytes.len() > BANK0B_FREE_LEN {
        anyhow::bail!(
            "bank-$0B loader block {} bytes exceeds free run {}",
            out.bytes.len(),
            BANK0B_FREE_LEN
        );
    }
    Ok(out)
}

/// Fill the per-frame Grp/Attr/Num/Size scene tables from the assembled
/// Korean-caption blobs (`assemble_subtitles` output for intro/preboss/ending).
/// Returns one patch per (scene, table) overwriting the loader block's zero
/// placeholders in the bank-$0B free run. `VramDst` is data-independent and
/// already baked into the driver by [`emit_scene_tables`].
///
/// Table entry widths match the loaders' reads: Grp/Attr = 3-byte Arcade-Card
/// offsets (`patterns_offset` / `attributes_offset`, absolute in the loaded
/// blob), Size = 2-byte `patterns_size`, Num = 1-byte `num_patterns`.
pub fn scene_table_patches(scenes: &[AssembledSubtitles; 3]) -> Result<Vec<BinaryPatch>> {
    let loader = build_loaders_bank0b()?;
    let mut patches = Vec::new();
    for (s, sub) in scenes.iter().enumerate() {
        if sub.frames.len() != SCENE_FRAME_COUNTS[s] {
            anyhow::bail!(
                "scene {s}: {} caption frames, expected {}",
                sub.frames.len(),
                SCENE_FRAME_COUNTS[s]
            );
        }
        let (mut grp, mut attr, mut num, mut size) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (frame, f) in sub.frames.iter().enumerate() {
            let dst = vramdst(s)[frame] as usize;
            let words = f.patterns_size.div_ceil(2);
            if dst + words > 0x8000 {
                anyhow::bail!(
                    "scene {s} frame {frame}: subtitle patterns end at VRAM {:#06X}, beyond 0x8000",
                    dst + words
                );
            }
            grp.extend_from_slice(&(f.patterns_offset as u32).to_le_bytes()[..3]);
            attr.extend_from_slice(&(f.attributes_offset as u32).to_le_bytes()[..3]);
            num.push(f.num_patterns);
            size.extend_from_slice(&(f.patterns_size as u16).to_le_bytes());
        }
        for (per, bytes) in [("Grp", grp), ("Attr", attr), ("Num", num), ("Size", size)] {
            let addr = loader.labels[&format!("scene{s}{per}")];
            let file_off = BANK0B_FILE as u32 + (addr - BANK0B_LOGICAL) as u32;
            patches.push(BinaryPatch::new(
                format!("scene{s}-{per}-table"),
                file_off,
                bytes,
            ));
        }
    }
    Ok(patches)
}

/// Emit the scene-table label structure: five base tables of per-scene pointers,
/// then each scene's per-frame tables. Entry widths: grp/attr = 3-byte AC
/// offsets, vram-dst/size = 2 bytes, num-patterns = 1 byte. Values are zeroed
/// placeholders — a build-time step fills them from `assemble_subtitles`.
fn emit_scene_tables(a: &mut Asm) {
    for (base, per) in [
        ("sceneGrpBaseTable", "Grp"),
        ("sceneVramDstBaseTable", "Vram"),
        ("scenePatternSizeBaseTable", "Size"),
        ("sceneAttrBaseTable", "Attr"),
        ("sceneNumPatternsBaseTable", "Num"),
    ] {
        a.label(base);
        for s in 0..3 {
            a.dw_label(format!("scene{s}{per}"));
        }
    }
    for (s, &count) in SCENE_FRAME_COUNTS.iter().enumerate() {
        for (per, width) in [
            ("Grp", 3),
            ("Vram", 2),
            ("Size", 2),
            ("Attr", 3),
            ("Num", 1),
        ] {
            let bytes = if per == "Vram" {
                // Data-independent RE'd VRAM layout — baked in.
                vramdst(s).iter().flat_map(|w| w.to_le_bytes()).collect()
            } else {
                // Grp/Attr/Num/Size — filled at build time (scene_table_patches).
                vec![0u8; count * width]
            };
            a.label(format!("scene{s}{per}")).db(bytes);
        }
    }
}

/// Assemble `JSR target` followed by `pad` × `NOP` (5-byte hooks are `JSR`+2).
fn jsr_pad(label: &str, file_off: u32, target: u16, pad: usize) -> BinaryPatch {
    let mut h = Asm::new(SLOT2_BASE + file_off as u16);
    h.insn(Operation::Jsr, av(target));
    for _ in 0..pad {
        h.insn(Operation::Nop, AddrMode::Implied);
    }
    BinaryPatch::new(label.to_string(), file_off, h.assemble().unwrap().bytes)
}

/// Assemble a bare `JMP target` splice.
fn jmp_hook(label: &str, file_off: u32, target: u16) -> BinaryPatch {
    let mut h = Asm::new(0);
    h.insn(Operation::Jmp, av(target));
    BinaryPatch::new(label.to_string(), file_off, h.assemble().unwrap().bytes)
}

/// `CMP #imm` (2 bytes) — used to narrow the fade loop's palette-line bound.
fn encode_cmp_imm(imm_val: u8) -> Vec<u8> {
    let mut h = Asm::new(0);
    h.insn(Operation::Cmp, imm(imm_val));
    h.assemble().unwrap().bytes
}

#[cfg(test)]
#[path = "subtitle_asm_tests.rs"]
mod tests;
