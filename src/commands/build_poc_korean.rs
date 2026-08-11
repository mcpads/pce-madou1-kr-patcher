//! `build-poc-korean` — end-to-end Korean PoC builder.
//!
//! Pipeline (mirrors `docs/09 § 5`):
//!
//! 1. Load the source `.cue` and lift Track 02 into a [`TrackedDisc`].
//! 2. Pull `dungeon_12B1.bin` out as a working byte buffer.
//! 3. Render the chosen syllables through [`GlyphRenderer`] → `N * 32`
//!    byte 1bpp glyph sheet.
//! 4. Pick a hook slot in bank 0x0B (`find_free_space`, default 0xFF).
//! 5. Encode the table-driven hook ASM and the 3-byte `JSR <hook>` replacement
//!    via the in-tree HuC6280 encoder.
//! 6. Apply the three patches (hook + glyph + JSR) to the dungeon copy.
//! 7. Write the modified dungeon back into the [`TrackedDisc`].
//! 8. Re-emit region 14 entry 0 with the first `(trigger_lead, trigger_trail)`
//!    pair as `unknown_byte` tokens — the JSON edit is held in memory and
//!    fed straight into the text-patch stage. Region 14 entry 0 is only
//!    3 bytes long, so the multi-glyph trigger is not expanded there.
//! 9. Run text-patch on every region (so the dungeon binary keeps its
//!    full Japanese content; only entry 0 of region 14 changes).
//! 10. Stamp the first few trigger pairs over the initial inventory
//!     item name (`region_15_01` entry 0, `らっきょ`), which is reachable from
//!     the first dungeon item menu and gives an immediate visual emulator check.
//! 11. Finalize EDC/ECC and write `out/build/madou1_kr_poc.{bin,cue}`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use serde_json::{Value, json};

use crate::build::asm_patch::find_free_space;
use crate::build::korean_poc::{
    BANK_0B_FILE_START, BANK_0B_LOGICAL_BASE, BANK_0B_SIZE, BANK_10_FILE_START,
    BANK_10_LOGICAL_BASE, BANK_10_SIZE, GlyphSheetPlacement, KoreanPocOptions, KoreanPocResult,
    apply_korean_poc_patches,
};
use crate::build::text_patch::{TextPatchOptions, apply_text_patch};
use crate::build::{cue_writer, find_default_cue};
use crate::disc::catalog::BASE_FILES;
use crate::disc::cue::{CueSheet, Track, TrackMode};
use crate::disc::sector::USER_DATA_SIZE;
use crate::disc::tracked::TrackedDisc;
use crate::script::build::ScriptBuildOptions;
use crate::script::encoding::{KoreanSlotTable, Slot, SlotBytes};
use crate::script::translations::{Stage, StageDirs};

/// Runtime-reachable visual trigger:
/// `region_15_01.json` entry 0, "らっきょ{end}", at dungeon offset 0x17883.
///
/// The original SJIS pairs are `82 E7 82 C1 82 AB 82 E5` ("らっきょ").
/// Replacing a prefix of those pairs with Korean triggers keeps the string
/// length unchanged; e.g. `F0 41 F0 42 82 AB 82 E5 0A` renders as
/// `한글きょ{end}` when a two-glyph hook is active.
const VISIBLE_TRIGGER_OFFSET: usize = 0x17883;
const VISIBLE_TRIGGER_ORIGINAL: [u8; 8] = [0x82, 0xE7, 0x82, 0xC1, 0x82, 0xAB, 0x82, 0xE5];

const REPRESENTATIVE_DIALOGUE_REGION_ID: u8 = 0;
const REPRESENTATIVE_DIALOGUE_FILE: &str = "region_00_01.json";
const REPRESENTATIVE_DIALOGUE_ENTRY_INDEX: u32 = 3;
const REPRESENTATIVE_DIALOGUE_DEFAULT_KO: &str = "{rightbox}{op2B:17}{delay:1E}{clear}미숙해{br}처음부터{br}다시해라{wait_for_voice}{clear_and_close}{end}";
const MAP_MESSAGE_ENTRY_INDEX: u32 = 29;
const MAP_MESSAGE_DEFAULT_KO: &str =
    "{rightbox}{clear}마도탑{dungeon_floor_label}층이야{br}지도야{end}";
const STORAGE_EXPANSION_DEFAULT_KO: &str = "{rightbox}{clear}마법연구실{br}별빛열쇠야{end}";
const STORAGE_EXPANSION_DEFAULT_GLYPHS: &str = "가나다라거너더러고노도로누두루그느드르기니디리바사아자차카타파하버서어저처커터퍼허보소오마법연구실푸른별빛문장새길열쇠야";

#[derive(Debug, Clone)]
struct DialogueOverride {
    label: &'static str,
    entry_index: u32,
    ko: String,
}

#[derive(Debug, Parser)]
pub struct Args {
    /// TTF/OTF font with Korean coverage. Defaults to the project's
    /// in-tree MaplestoryBold (the docs/10 § 5.5 1차 후보 — popular
    /// Korean game pixel font, fits PCE's 16×16 cell with bold strokes).
    /// Override with another `assets/fonts/<X>.ttf` to A/B-test.
    #[arg(short = 'f', long, default_value = "assets/fonts/MaplestoryBold.ttf")]
    pub font: PathBuf,

    /// Korean syllable to embed (default `한`).
    /// Ignored when `--glyphs` is supplied.
    #[arg(long = "char", default_value_t = '한')]
    pub character: char,

    /// Ordered Korean glyph inventory to embed. Duplicates are removed while
    /// preserving first occurrence order. Example: `--glyphs 한글`.
    #[arg(long = "glyphs")]
    pub glyphs: Option<String>,

    /// Patch the first dungeon map message (`region_00_01` entry 29).
    /// This is the reachable E2E text-box PoC: open the first dungeon
    /// menu, choose `地図`, and verify the Korean message on screen.
    #[arg(long = "map-message-poc")]
    pub map_message_poc: bool,

    /// Override the Korean line used by `--map-message-poc`.
    #[arg(long = "map-message-ko")]
    pub map_message_ko: Option<String>,

    /// Storage-capacity PoC. Uses the reachable map-message path, but
    /// embeds a 60-glyph sheet in bank 0x10 and makes the visible text use
    /// high-index glyphs from that sheet.
    #[arg(long = "storage-expansion-poc")]
    pub storage_expansion_poc: bool,

    /// Patch a representative in-engine dialogue (`region_00_01` entry 3)
    /// with a compact Korean PoC line. This proves text insertion with
    /// control codes, line breaks, wait/clear behaviour, and pointer rebuilds
    /// rather than only an item-name visual trigger.
    #[arg(long = "representative-dialogue-poc", alias = "early-dialogue-poc")]
    pub representative_dialogue_poc: bool,

    /// Override the compact Korean line used by `--representative-dialogue-poc`.
    /// Inline control codes such as `{br}` and `{end}` are accepted.
    #[arg(long = "representative-dialogue-ko", alias = "early-dialogue-ko")]
    pub representative_dialogue_ko: Option<String>,

    /// Entry index in `region_00_01` for `--representative-dialogue-poc`.
    /// Defaults to the documented early representative block.
    #[arg(
        long = "representative-dialogue-entry-index",
        alias = "early-dialogue-entry-index",
        default_value_t = REPRESENTATIVE_DIALOGUE_ENTRY_INDEX
    )]
    pub representative_dialogue_entry_index: u32,

    /// SJIS-style lead byte the hook recognises as "Korean". Must be
    /// `>= 0xF0`. Defaults to `0xF0`.
    #[arg(long = "trigger-lead", default_value_t = 0xF0, value_parser = parse_byte)]
    pub trigger_lead: u8,

    /// Trail byte stamped into region 14 entry 0 alongside the lead.
    /// Anything `0x40..=0xFC` (excluding `0x7F`) works. Defaults to
    /// `0x41`.
    #[arg(long = "trigger-trail", default_value_t = 0x41, value_parser = parse_byte)]
    pub trigger_trail: u8,

    /// Region whose entry 0 we rewrite as the trigger. Default `14`
    /// ("Random colors for Colored Pencils item") — the smallest
    /// region in the catalog and easiest to reach in-game.
    #[arg(long = "region", default_value_t = 14)]
    pub region_id: u8,

    /// Optional explicit hook offset in `dungeon_12B1.bin`. When omitted,
    /// the scanner picks an 0xFF (or 0x00) run large enough for the hook
    /// plus the generated glyph sheet inside bank 0x0B.
    #[arg(long = "hook-offset", value_parser = parse_offset)]
    pub hook_offset: Option<u32>,

    /// Store the glyph sheet in a free run inside bank 0x10 and switch MPR4
    /// around the glyph copy. Implied by `--storage-expansion-poc`.
    #[arg(long = "bank10-glyph-sheet")]
    pub bank10_glyph_sheet: bool,

    /// Source `.cue`. Defaults to the first `.cue` under `roms/`.
    #[arg(long)]
    pub cue: Option<PathBuf>,

    /// Output directory (default `out/build`).
    #[arg(short = 'O', long, default_value = "out/build")]
    pub output_dir: PathBuf,

    /// Translation root (default `assets/translations/scripts`). The
    /// PoC builder falls back to SJIS for every region, so a missing
    /// translation tree is tolerated.
    #[arg(short = 't', long, default_value = "assets/translations/scripts")]
    pub translations: PathBuf,

    /// Glyph rasterisation size in pixels.
    #[arg(long, default_value_t = 16.0)]
    pub glyph_size: f32,

    /// Glyph on/off threshold (0..=255).
    #[arg(long, default_value_t = 128, value_parser = parse_byte)]
    pub glyph_threshold: u8,

    /// Glyph vertical offset (positive = down).
    #[arg(long, default_value_t = 0)]
    pub glyph_y_offset: i32,

    /// Skip the EDC pass (debug only).
    #[arg(long)]
    pub no_edc: bool,
    /// Skip the ECC pass (debug only).
    #[arg(long)]
    pub no_ecc: bool,

    /// Don't actually write the output BIN/CUE.
    #[arg(long)]
    pub dry_run: bool,

    /// Verbose progress.
    #[arg(short, long)]
    pub verbose: bool,
}

fn parse_byte(s: &str) -> Result<u8, String> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u8::from_str_radix(rest, 16).map_err(|e| format!("not a hex byte: {s} ({e})"))
    } else {
        // No 0x prefix → decimal first, then fall back to hex.
        s.parse::<u8>()
            .or_else(|_| u8::from_str_radix(s, 16))
            .map_err(|e| format!("not a byte: {s} ({e})"))
    }
}

fn parse_offset(s: &str) -> Result<u32, String> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(rest, 16).map_err(|e| format!("not a hex u32: {s} ({e})"))
    } else {
        s.parse::<u32>()
            .or_else(|_| u32::from_str_radix(s, 16))
            .map_err(|e| format!("not a u32: {s} ({e})"))
    }
}

fn dialogue_override(args: &Args) -> Result<Option<DialogueOverride>> {
    let wants_map =
        args.map_message_poc || args.map_message_ko.is_some() || args.storage_expansion_poc;
    let wants_representative =
        args.representative_dialogue_poc || args.representative_dialogue_ko.is_some();
    if wants_map && wants_representative {
        bail!(
            "choose only one dialogue PoC target: --map-message-poc or --representative-dialogue-poc"
        );
    }
    if wants_map {
        let label = if args.storage_expansion_poc {
            "storage expansion PoC"
        } else {
            "map message PoC"
        };
        let default_ko = if args.storage_expansion_poc {
            STORAGE_EXPANSION_DEFAULT_KO
        } else {
            MAP_MESSAGE_DEFAULT_KO
        };
        return Ok(Some(DialogueOverride {
            label,
            entry_index: MAP_MESSAGE_ENTRY_INDEX,
            ko: args
                .map_message_ko
                .clone()
                .unwrap_or_else(|| default_ko.to_string()),
        }));
    }
    if wants_representative {
        return Ok(Some(DialogueOverride {
            label: "representative dialogue PoC",
            entry_index: args.representative_dialogue_entry_index,
            ko: args
                .representative_dialogue_ko
                .clone()
                .unwrap_or_else(|| REPRESENTATIVE_DIALOGUE_DEFAULT_KO.to_string()),
        }));
    }
    Ok(None)
}

pub fn run(args: Args) -> Result<()> {
    let dialogue_override = dialogue_override(&args)?;
    let cue_path = match args.cue {
        Some(p) => p,
        None => find_default_cue(Path::new("roms"))?,
    };

    let cue = CueSheet::from_path(&cue_path)
        .with_context(|| format!("read cue: {}", cue_path.display()))?;
    let data_track = pick_data_track(&cue)?;

    if args.verbose {
        println!("cue: {}", cue_path.display());
        println!(
            "data track: T{:02} ({})",
            data_track.number,
            data_track.file.display()
        );
        println!(
            "trigger: lead=0x{:02X} trail_base=0x{:02X}",
            args.trigger_lead, args.trigger_trail
        );
    }

    let mut inline_glyph_sources = Vec::new();
    if let Some(dialogue) = &dialogue_override {
        inline_glyph_sources.push(dialogue.ko.as_str());
    }

    let glyph_source = if args.storage_expansion_poc && args.glyphs.is_none() {
        Some(STORAGE_EXPANSION_DEFAULT_GLYPHS)
    } else {
        args.glyphs.as_deref()
    };
    let glyphs = selected_glyphs(args.character, glyph_source, &inline_glyph_sources)?;
    validate_trigger_pairs(args.trigger_trail, glyphs.len())?;
    let trigger_pairs = trigger_pairs(args.trigger_lead, args.trigger_trail, glyphs.len());
    let slot_table = slot_table_for_glyphs(&glyphs, args.trigger_lead, args.trigger_trail)?;
    let slot_table_tsv = slot_table.to_tsv_string();
    if args.verbose {
        let inventory: String = glyphs.iter().collect();
        println!("glyphs: {} glyph(s) [{}]", glyphs.len(), inventory);
        if args.storage_expansion_poc {
            println!(
                "storage expansion: bank 0x10 glyph sheet enabled, {} glyphs = {} bytes",
                glyphs.len(),
                glyphs.len() * 32
            );
        }
        for (idx, ((lead, trail), ch)) in trigger_pairs.iter().zip(glyphs.iter()).enumerate() {
            println!(
                "  glyph #{idx}: {:02X} {:02X} -> '{}' (U+{:04X})",
                lead, trail, ch, *ch as u32
            );
        }
        if let Some(dialogue) = &dialogue_override {
            println!(
                "{}: {} entry {} -> {}",
                dialogue.label, REPRESENTATIVE_DIALOGUE_FILE, dialogue.entry_index, dialogue.ko
            );
        }
    }

    let mut disc = TrackedDisc::from_path(&data_track.file)
        .with_context(|| format!("load data track: {}", data_track.file.display()))?;

    let pregap = data_track_pregap(data_track);
    let (logical_lba, byte_size) = dungeon_extents();
    let file_lba = pregap + logical_lba;
    let sector_count = byte_size / USER_DATA_SIZE as u32;

    // 1. Pull dungeon out of the disc into a working buffer.
    let mut dungeon: Vec<u8> = Vec::with_capacity(byte_size as usize);
    for i in 0..sector_count {
        let lba = file_lba + i;
        let user = disc
            .read_user_data(lba)
            .map_err(|e| anyhow!("read dungeon LBA {lba}: {e}"))?;
        dungeon.extend_from_slice(user);
    }
    if args.verbose {
        println!(
            "dungeon: {} bytes ({} sectors @ LBA 0x{:X})",
            dungeon.len(),
            sector_count,
            file_lba
        );
    }
    let glyph_sheet_placement = if args.storage_expansion_poc || args.bank10_glyph_sheet {
        GlyphSheetPlacement::Bank10Mpr4
    } else {
        GlyphSheetPlacement::InlineAfterHook
    };

    // 2. Optional pre-scan log: where does the scanner think free space is?
    if args.verbose {
        let runs = vec![
            (
                "0xFF",
                find_free_space(&dungeon, BANK_0B_FILE_START, BANK_0B_SIZE, 49, 0xFF),
            ),
            (
                "0x00",
                find_free_space(&dungeon, BANK_0B_FILE_START, BANK_0B_SIZE, 49, 0x00),
            ),
        ];
        for (label, off) in runs {
            match off {
                Some(o) => {
                    let pc = BANK_0B_LOGICAL_BASE + (o - BANK_0B_FILE_START) as u16;
                    println!("  free-space scan {label}: file_off=0x{o:05X} pc=0x{pc:04X}");
                }
                None => println!("  free-space scan {label}: <none>"),
            }
        }
        if glyph_sheet_placement == GlyphSheetPlacement::Bank10Mpr4 {
            let sheet_len = glyphs.len() as u32 * 32;
            let off = find_free_space(&dungeon, BANK_10_FILE_START, BANK_10_SIZE, sheet_len, 0xFF)
                .or_else(|| {
                    find_free_space(&dungeon, BANK_10_FILE_START, BANK_10_SIZE, sheet_len, 0x00)
                });
            match off {
                Some(o) => {
                    let pc = BANK_10_LOGICAL_BASE + (o - BANK_10_FILE_START) as u16;
                    println!(
                        "  bank10 glyph scan: {sheet_len} bytes @ file_off=0x{o:05X} pc=0x{pc:04X}"
                    );
                }
                None => println!("  bank10 glyph scan: <none for {sheet_len} bytes>"),
            }
        }
    }

    // 3. Run the text-patch stage first. It overwrites the entire
    //    dungeon image (under label `"text"`), so we must apply our
    //    PoC patches AFTER the text-patch so the hook+glyph+JSR
    //    bytes win.
    let region_trigger_count = 1;
    let stages = build_override_stages(
        &args.translations,
        args.region_id,
        args.trigger_lead,
        args.trigger_trail,
        region_trigger_count,
        dialogue_override.as_ref(),
    )?;
    let mut only_regions = vec![args.region_id];
    if dialogue_override.is_some() && !only_regions.contains(&REPRESENTATIVE_DIALOGUE_REGION_ID) {
        only_regions.push(REPRESENTATIVE_DIALOGUE_REGION_ID);
    }
    let text_opts = TextPatchOptions {
        stages: stages.dirs.clone(),
        // Pull only from `raw/` so the PoC isn't perturbed by partial
        // translations in `in_progress/`. The override file we wrote
        // into the scratch tree lives under `raw/`.
        include_stages: vec![Stage::Raw],
        only_regions: Some(only_regions),
        except_regions: Vec::new(),
        fallback_to_shift_jis: true,
        script_opts: ScriptBuildOptions {
            slot_table,
            fallback_to_shift_jis: true,
            ..ScriptBuildOptions::default()
        },
        compact_all_text: false,
        entry_overrides: Vec::new(),
        verbose: args.verbose,
    };
    let text_result = apply_text_patch(&mut disc, file_lba, byte_size, &text_opts)?;
    if args.verbose {
        println!(
            "text patch: built {} regions, {} skipped, {} failed",
            text_result.regions_built(),
            text_result.regions_skipped(),
            text_result.regions_failed().len()
        );
    }
    drop(stages);

    // 4. Re-read the dungeon (post-text-patch), apply the Korean PoC
    //    patches on top, and write back under the same `"text"` label
    //    (TrackedDisc treats same-label re-writes as idempotent).
    let mut dungeon: Vec<u8> = Vec::with_capacity(byte_size as usize);
    for i in 0..sector_count {
        let lba = file_lba + i;
        let user = disc
            .read_user_data(lba)
            .map_err(|e| anyhow!("read dungeon LBA {lba}: {e}"))?;
        dungeon.extend_from_slice(user);
    }
    let opts = KoreanPocOptions {
        korean_glyph_codepoint: args.character,
        korean_glyphs: glyphs.clone(),
        font_path: args.font.clone(),
        trigger_lead: args.trigger_lead,
        trigger_trail: args.trigger_trail,
        region_id: args.region_id,
        entry_index: 0,
        hook_offset_in_dungeon: args.hook_offset,
        glyph_sheet_placement,
        glyph_size_px: args.glyph_size,
        glyph_threshold: args.glyph_threshold,
        glyph_y_offset: args.glyph_y_offset,
    };
    let poc = apply_korean_poc_patches(&mut dungeon, &opts)?;
    let visible_count = trigger_pairs.len().min(VISIBLE_TRIGGER_ORIGINAL.len() / 2);
    patch_visible_trigger(&mut dungeon, &trigger_pairs[..visible_count])?;
    if args.verbose {
        log_poc_result(&poc);
        println!(
            "visible trigger: item name @ 0x{VISIBLE_TRIGGER_OFFSET:05X} -> first {visible_count} glyph pair(s)"
        );
    }
    disc.write_user_data(file_lba, &dungeon, "text")
        .map_err(|e| anyhow!("write patched dungeon: {e}"))?;

    // 7. Finalize EDC/ECC + write artefacts.
    let finalized = if args.no_edc || args.no_ecc {
        if args.verbose {
            println!(
                "skip finalize (no_edc={}, no_ecc={})",
                args.no_edc, args.no_ecc
            );
        }
        0
    } else {
        let n = disc.finalize_changed_sectors();
        if args.verbose {
            println!("finalized {n} sectors (EDC+ECC)");
        }
        n
    };

    let bin_path = args.output_dir.join("madou1_kr_poc.bin");
    let cue_out_path = args.output_dir.join("madou1_kr_poc.cue");
    let slot_table_path = args.output_dir.join("madou1_kr_poc_slots.tsv");

    if args.dry_run {
        println!(
            "dry-run: would write {}, {}, and {}",
            bin_path.display(),
            cue_out_path.display(),
            slot_table_path.display()
        );
    } else {
        fs::create_dir_all(&args.output_dir)
            .with_context(|| format!("create output dir: {}", args.output_dir.display()))?;
        fs::write(&slot_table_path, slot_table_tsv)
            .with_context(|| format!("write slot table: {}", slot_table_path.display()))?;
        disc.save_to(&bin_path)
            .with_context(|| format!("save bin: {}", bin_path.display()))?;
        cue_writer::write_cue(&cue, &bin_path, &cue_out_path)
            .with_context(|| format!("write cue: {}", cue_out_path.display()))?;
        println!("slot table: {}", slot_table_path.display());
        println!("bin: {}", bin_path.display());
        println!("cue: {}", cue_out_path.display());
    }

    println!("modified sectors: {}", disc.modified_sector_count());
    println!("finalized sectors: {finalized}");
    println!(
        "hook PC=0x{:04X}  hook file_off=0x{:05X}  glyph PC=0x{:04X}  glyph file_off=0x{:05X}",
        poc.hook_pc, poc.hook_offset, poc.glyph_pc, poc.glyph_offset
    );
    if let Some(page) = poc.glyph_mpr_page {
        println!("glyph MPR4 page=0x{page:02X}");
    }
    Ok(())
}

fn log_poc_result(r: &KoreanPocResult) {
    let hex: Vec<String> = r.hook_bytes.iter().map(|b| format!("{b:02X}")).collect();
    println!("hook ASM ({} bytes): {}", r.hook_bytes.len(), hex.join(" "));
    println!(
        "glyph sheet: {} glyph(s), {} bytes",
        r.glyph_count,
        r.glyph_sheet_bytes.len()
    );
    let glyph_hex: Vec<String> = r.glyph_bytes.iter().map(|b| format!("{b:02X}")).collect();
    println!("glyph #0 (32 bytes): {}", glyph_hex.join(" "));
    println!(
        "patched: JSR @ 0x{:05X}, hook @ 0x{:05X} (PC=0x{:04X}), glyph @ 0x{:05X}",
        r.jsr_replacement_offset, r.hook_offset, r.hook_pc, r.glyph_offset
    );
    println!(
        "glyph source: placement={:?}, pc=0x{:04X}, mpr_page={}",
        r.glyph_sheet_placement,
        r.glyph_pc,
        r.glyph_mpr_page
            .map(|page| format!("0x{page:02X}"))
            .unwrap_or_else(|| "inline".to_string())
    );
}

/// A scratch translation tree that mirrors the user's
/// `assets/translations` for every region except `region_id`, where
/// entry 0 has been rewritten to emit `(lead, trail)` as two
/// `unknown_byte` tokens (so they survive `serialise_tokens` verbatim).
///
/// Lives under `<scratch_root>` (typically `out/build/_poc_scripts`) so
/// we don't take a runtime dep on `tempfile`. Cleared on construction.
struct OverrideStages {
    dirs: StageDirs,
    /// Owned scratch root. Removed on drop (best-effort).
    root: PathBuf,
}

impl Drop for OverrideStages {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn build_override_stages(
    real_root: &Path,
    region_id: u8,
    lead: u8,
    trail: u8,
    glyph_count: usize,
    dialogue_override: Option<&DialogueOverride>,
) -> Result<OverrideStages> {
    let scratch_root =
        std::env::temp_dir().join(format!("pce_madou_1_poc_scripts_{}", std::process::id()));
    // Reset.
    let _ = fs::remove_dir_all(&scratch_root);
    fs::create_dir_all(&scratch_root)
        .with_context(|| format!("mkdir scratch {}", scratch_root.display()))?;
    // Mirror every stage's region_NN.json files, unmodified, except
    // region_id which we patch.
    let real = StageDirs::under(real_root);
    let mirror = StageDirs::under(&scratch_root);
    for stage in Stage::all() {
        let src_dir = real.dir_for(stage);
        let dst_dir = mirror.dir_for(stage);
        if !src_dir.exists() {
            continue;
        }
        fs::create_dir_all(dst_dir).with_context(|| format!("mkdir {}", dst_dir.display()))?;
        for entry in fs::read_dir(src_dir).with_context(|| format!("read {}", src_dir.display()))? {
            let entry = entry?;
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let dst = dst_dir.join(p.file_name().unwrap_or_default());
            let mut body =
                fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
            // Patch the requested region in-place; pass everything else
            // through verbatim.
            let target_filename = format!("region_{region_id:02}.json");
            let file_name = entry.file_name();
            if file_name == std::ffi::OsString::from(&target_filename) {
                body = patch_region_entry0(&body, lead, trail, glyph_count)
                    .with_context(|| format!("patch {}", p.display()))?;
            }
            if file_name == REPRESENTATIVE_DIALOGUE_FILE
                && let Some(dialogue) = dialogue_override
            {
                body = patch_entry_ko(&body, dialogue.entry_index, &dialogue.ko)
                    .with_context(|| format!("patch {} {}", dialogue.label, p.display()))?;
            }
            fs::write(&dst, body).with_context(|| format!("write {}", dst.display()))?;
        }
    }
    Ok(OverrideStages {
        dirs: mirror,
        root: scratch_root,
    })
}

fn patch_entry_ko(body: &str, target_index: u32, ko: &str) -> Result<String> {
    let mut doc: Value = serde_json::from_str(body).context("parse region JSON")?;
    let entries = doc
        .get_mut("entries")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| anyhow!("missing entries[] in region JSON"))?;
    let pos = entries
        .iter()
        .position(|entry| entry.get("index").and_then(Value::as_u64) == Some(target_index as u64))
        .ok_or_else(|| anyhow!("missing entry index {target_index}"))?;
    let entry = &mut entries[pos];
    entry["ko"] = json!(ko);
    entry["status"] = json!("draft");
    serde_json::to_string_pretty(&doc).context("serialize region JSON")
}

/// Take a region JSON body and rewrite entry 0's tokens to:
///   `[unknown_byte 0x{lead}, unknown_byte 0x{trail_base + i}, ..., op end]`
///
/// The serialiser already passes `unknown_byte` tokens through
/// verbatim, so the patched payload is exactly the generated trigger
/// sequence followed by `0A`.
fn patch_region_entry0(body: &str, lead: u8, trail: u8, glyph_count: usize) -> Result<String> {
    let mut doc: Value = serde_json::from_str(body).context("parse region JSON")?;
    let entries = doc
        .get_mut("entries")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| anyhow!("missing entries[] in region JSON"))?;
    if entries.is_empty() {
        bail!("region has no entries");
    }
    let entry0 = &mut entries[0];
    let preserve_index = entry0.get("index").cloned().unwrap_or(json!(0));
    let preserve_indexes = entry0.get("indexes").cloned().unwrap_or(json!([0]));
    let preserve_ptr = entry0.get("ptr_value").cloned().unwrap_or(json!("0x0000"));
    let preserve_abs = entry0
        .get("absolute_offset_in_dungeon")
        .cloned()
        .unwrap_or(json!("0x0"));
    let mut tokens = Vec::with_capacity(glyph_count * 2 + 1);
    for (_, pair_trail) in trigger_pairs(lead, trail, glyph_count) {
        tokens.push(json!({
            "kind": "unknown_byte",
            "byte": format!("0x{:02X}", lead),
            "offset": "0x0"
        }));
        tokens.push(json!({
            "kind": "unknown_byte",
            "byte": format!("0x{:02X}", pair_trail),
            "offset": "0x0"
        }));
    }
    tokens.push(json!({"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x0"}));
    *entry0 = json!({
        "index": preserve_index,
        "indexes": preserve_indexes,
        "ptr_value": preserve_ptr,
        "absolute_offset_in_dungeon": preserve_abs,
        "tokens": tokens
    });
    let _ = preserve_indexes_used(&entries[0]); // suppress unused warning helper
    serde_json::to_string_pretty(&doc).context("serialize region JSON")
}

fn preserve_indexes_used(_v: &Value) -> Option<()> {
    None
}

fn patch_visible_trigger(dungeon: &mut [u8], pairs: &[(u8, u8)]) -> Result<()> {
    if pairs.is_empty() {
        bail!("visible trigger requires at least one trigger pair");
    }
    if pairs.len() > VISIBLE_TRIGGER_ORIGINAL.len() / 2 {
        bail!(
            "visible trigger can hold at most {} glyph pairs, got {}",
            VISIBLE_TRIGGER_ORIGINAL.len() / 2,
            pairs.len()
        );
    }
    let write_len = pairs.len() * 2;
    let end = VISIBLE_TRIGGER_OFFSET + write_len;
    if dungeon.len() < end {
        bail!("dungeon image too small for visible trigger at 0x{VISIBLE_TRIGGER_OFFSET:05X}");
    }
    let current = &dungeon[VISIBLE_TRIGGER_OFFSET..end];
    if current != &VISIBLE_TRIGGER_ORIGINAL[..write_len] {
        bail!(
            "visible trigger bytes at 0x{VISIBLE_TRIGGER_OFFSET:05X} changed: \
             expected {}, got {}",
            hex_bytes(&VISIBLE_TRIGGER_ORIGINAL[..write_len]),
            hex_bytes(current)
        );
    }
    for (idx, (lead, trail)) in pairs.iter().enumerate() {
        let off = VISIBLE_TRIGGER_OFFSET + idx * 2;
        dungeon[off] = *lead;
        dungeon[off + 1] = *trail;
    }
    Ok(())
}

fn selected_glyphs(
    character: char,
    glyphs: Option<&str>,
    inline_texts: &[&str],
) -> Result<Vec<char>> {
    let mut raw: Vec<char> = Vec::new();
    if let Some(source) = glyphs
        && !source.is_empty()
    {
        raw.extend(source.chars().filter(|ch| !ch.is_whitespace()));
    }
    for text in inline_texts {
        raw.extend(inline_hangul_syllables(text));
    }
    if raw.is_empty() {
        raw.push(character);
    }
    if raw.is_empty() {
        bail!("glyph inventory is empty");
    }
    let mut seen = std::collections::BTreeSet::new();
    Ok(raw.into_iter().filter(|ch| seen.insert(*ch)).collect())
}

fn inline_hangul_syllables(inline: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut in_control = false;
    for ch in inline.chars() {
        match (in_control, ch) {
            (false, '{') => in_control = true,
            (true, '}') => in_control = false,
            (true, _) => {}
            (false, ch) if is_hangul_syllable(ch) => out.push(ch),
            (false, _) => {}
        }
    }
    out
}

fn is_hangul_syllable(ch: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&ch)
}

fn slot_table_for_glyphs(glyphs: &[char], lead: u8, trail_base: u8) -> Result<KoreanSlotTable> {
    let mut table = KoreanSlotTable::empty();
    for (idx, ch) in glyphs.iter().enumerate() {
        table
            .insert(Slot {
                glyph_id: idx as u16,
                bytes: SlotBytes::TwoByte([lead, trail_base.wrapping_add(idx as u8)]),
                codepoint: *ch,
                symbol: Some(ch.to_string()),
            })
            .with_context(|| {
                format!(
                    "insert slot for '{}' at {:02X} {:02X}",
                    ch,
                    lead,
                    trail_base.wrapping_add(idx as u8)
                )
            })?;
    }
    Ok(table)
}

fn validate_trigger_pairs(trail_base: u8, glyph_count: usize) -> Result<()> {
    if glyph_count == 0 {
        bail!("glyph_count must be at least 1");
    }
    if glyph_count > u8::MAX as usize {
        bail!("too many glyphs for one PoC hook: {glyph_count}");
    }
    if !(0x40..=0xFC).contains(&trail_base) || trail_base == 0x7F {
        bail!("trigger_trail 0x{trail_base:02X} must be in 0x40..=0xFC excluding 0x7F");
    }
    let end = trail_base as u16 + glyph_count as u16 - 1;
    if end > 0xFC {
        bail!("trigger trail window 0x{trail_base:02X}..=0x{end:02X} exceeds 0xFC");
    }
    if (trail_base as u16) <= 0x7F && end >= 0x7F {
        bail!("trigger trail window 0x{trail_base:02X}..=0x{end:02X} crosses reserved 0x7F");
    }
    Ok(())
}

fn trigger_pairs(lead: u8, trail_base: u8, glyph_count: usize) -> Vec<(u8, u8)> {
    (0..glyph_count)
        .map(|idx| (lead, trail_base.wrapping_add(idx as u8)))
        .collect()
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn pick_data_track(cue: &CueSheet) -> Result<&Track> {
    if let Some(t) = cue
        .tracks
        .iter()
        .find(|t| t.number == 2 && matches!(t.mode, TrackMode::Mode1_2352))
    {
        return Ok(t);
    }
    if let Some(t) = cue.data_track() {
        return Ok(t);
    }
    bail!("no MODE1/2352 data track found in cue");
}

fn data_track_pregap(track: &Track) -> u32 {
    let i01 = track
        .indices
        .iter()
        .find(|i| i.number == 1)
        .map(|i| i.sector);
    let i00 = track
        .indices
        .iter()
        .find(|i| i.number == 0)
        .map(|i| i.sector);
    match (i00, i01) {
        (Some(a), Some(b)) => b.saturating_sub(a),
        _ => 0,
    }
}

fn dungeon_extents() -> (u32, u32) {
    for f in BASE_FILES {
        if f.name == "dungeon_12B1.bin" {
            return (f.lba, f.size());
        }
    }
    (0x12B1, 101 * 2048)
}

// Unused helper kept to keep the signature symmetric with future code
// paths (token re-serialisation may want a BTreeMap of overrides).
#[allow(dead_code)]
fn _placeholder_btreemap() -> BTreeMap<u8, Value> {
    BTreeMap::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dungeon_with_visible_trigger() -> Vec<u8> {
        let mut dungeon = vec![0u8; VISIBLE_TRIGGER_OFFSET + 8];
        dungeon[VISIBLE_TRIGGER_OFFSET..VISIBLE_TRIGGER_OFFSET + 7]
            .copy_from_slice(&[0x82, 0xE7, 0x82, 0xC1, 0x82, 0xAB, 0x82]);
        dungeon[VISIBLE_TRIGGER_OFFSET + 7] = 0xE5;
        dungeon.push(0x0A);
        dungeon
    }

    #[test]
    fn visible_trigger_rewrites_only_first_sjis_pair() {
        let mut dungeon = dungeon_with_visible_trigger();

        patch_visible_trigger(&mut dungeon, &[(0xF0, 0x41), (0xF0, 0x42)]).unwrap();

        assert_eq!(
            &dungeon[VISIBLE_TRIGGER_OFFSET..VISIBLE_TRIGGER_OFFSET + 9],
            &[0xF0, 0x41, 0xF0, 0x42, 0x82, 0xAB, 0x82, 0xE5, 0x0A]
        );
    }

    #[test]
    fn visible_trigger_rejects_unexpected_source_bytes() {
        let mut dungeon = dungeon_with_visible_trigger();
        dungeon[VISIBLE_TRIGGER_OFFSET] = 0x91;

        let err = patch_visible_trigger(&mut dungeon, &[(0xF0, 0x41)]).unwrap_err();

        assert!(
            err.to_string().contains("visible trigger bytes"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn inline_hangul_syllables_skip_control_sequences_and_punctuation() {
        let chars: String = inline_hangul_syllables("{centerbox}{clear}으아!{br}몸이 이상해{end}")
            .into_iter()
            .collect();

        assert_eq!(chars, "으아몸이이상해");
    }

    #[test]
    fn selected_glyphs_adds_early_dialogue_literals() {
        let glyphs = selected_glyphs('한', Some("한글"), &["{clear}글몸몸{end}"]).unwrap();

        assert_eq!(glyphs, vec!['한', '글', '몸']);
    }

    #[test]
    fn representative_dialogue_default_fits_current_bank_tail_budget() {
        let glyphs = selected_glyphs('한', None, &[REPRESENTATIVE_DIALOGUE_DEFAULT_KO]).unwrap();

        assert_eq!(
            glyphs,
            vec!['미', '숙', '해', '처', '음', '부', '터', '다', '시', '라']
        );
    }

    #[test]
    fn map_message_default_fits_current_bank_tail_budget() {
        let glyphs = selected_glyphs('한', None, &[MAP_MESSAGE_DEFAULT_KO]).unwrap();

        assert_eq!(glyphs, vec!['마', '도', '탑', '층', '이', '야', '지']);
    }

    #[test]
    fn storage_expansion_default_uses_high_index_visible_glyphs() {
        let glyphs = selected_glyphs(
            '한',
            Some(STORAGE_EXPANSION_DEFAULT_GLYPHS),
            &[STORAGE_EXPANSION_DEFAULT_KO],
        )
        .unwrap();

        assert_eq!(glyphs.len(), 60);
        assert_eq!(
            &glyphs[44..],
            &[
                '마', '법', '연', '구', '실', '푸', '른', '별', '빛', '문', '장', '새', '길', '열',
                '쇠', '야'
            ]
        );
    }

    #[test]
    fn dialogue_override_rejects_two_targets() {
        let args = Args {
            font: PathBuf::from("font.ttf"),
            character: '한',
            glyphs: None,
            map_message_poc: true,
            map_message_ko: None,
            storage_expansion_poc: false,
            representative_dialogue_poc: true,
            representative_dialogue_ko: None,
            representative_dialogue_entry_index: REPRESENTATIVE_DIALOGUE_ENTRY_INDEX,
            trigger_lead: 0xF0,
            trigger_trail: 0x41,
            region_id: 14,
            hook_offset: None,
            bank10_glyph_sheet: false,
            cue: None,
            output_dir: PathBuf::from("out"),
            translations: PathBuf::from("assets/translations/scripts"),
            glyph_size: 16.0,
            glyph_threshold: 128,
            glyph_y_offset: 0,
            no_edc: false,
            no_ecc: false,
            dry_run: false,
            verbose: false,
        };

        let err = dialogue_override(&args).unwrap_err();

        assert!(
            err.to_string()
                .contains("choose only one dialogue PoC target")
        );
    }

    #[test]
    fn patch_entry_ko_sets_target_index_only() {
        let body = r#"{
  "entries": [
    {"index": 0, "text": "A{end}", "ko": ""},
    {"index": 1, "text": "B{end}", "ko": ""}
  ]
}"#;

        let patched = patch_entry_ko(body, 1, "으아{end}").unwrap();
        let doc: Value = serde_json::from_str(&patched).unwrap();
        let entries = doc["entries"].as_array().unwrap();

        assert_eq!(entries[0]["ko"], "");
        assert_eq!(entries[1]["ko"], "으아{end}");
        assert_eq!(entries[1]["status"], "draft");
    }
}
