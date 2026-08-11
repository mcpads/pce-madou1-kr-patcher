//! `build-rom` — assemble a portable 32-track CUE/BIN directory under
//! `out/build/`.
//!
//! The no-argument command is the production build: every implemented patch
//! stage is enabled, text is restricted to approved `complete/` translations,
//! and external authored PNGs are read from ignored `local-assets/`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use clap::Parser;
use serde::Serialize;

use crate::build::{self, BuildOptions, RegionStatus, TextEntryOverride, TextPatchResult};
use crate::script::translations::Stage;

const MAP_MESSAGE_REGION_ID: u8 = 0;
const MAP_MESSAGE_ENTRY_INDEX: u32 = 29;
const MAP_MESSAGE_DEFAULT_KO: &str =
    "{rightbox}{clear}마도탑{dungeon_floor_label}층이야{br}지도야{end}";

#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the input `.cue`. If omitted, the first `.cue` under `roms/` is used.
    #[arg(long)]
    pub cue: Option<PathBuf>,

    /// Parent directory for the versioned portable disc bundle.
    #[arg(short = 'O', long, default_value = "out/build")]
    pub output_dir: PathBuf,

    /// Shared bundle/CUE/track filename stem.
    #[arg(long, default_value_t = build::default_output_name())]
    pub output_name: String,

    /// Diagnostic build: emit only patched Track 02 and reference unchanged
    /// tracks at their original paths. The default emits a portable 32-track
    /// directory suitable for copying to another device.
    #[arg(long)]
    pub track2_only: bool,

    /// Also create one apply-verified BPS patch from the exact original raw
    /// Track 02 BIN to the rebuilt Korean Track 02 BIN.
    #[arg(long)]
    pub bps_output: Option<PathBuf>,

    /// Root directory of the five-stage translation tree.
    #[arg(short = 't', long, default_value = "assets/translations/scripts")]
    pub translations: PathBuf,

    /// Translation stages to consider (priority-ordered). Repeatable.
    /// Recognised values: `raw`, `in_progress`, `needs_review`,
    /// `needs_human_review`, `complete`. When omitted, production builds use
    /// only `complete`; preview builds must opt into draft stages explicitly.
    #[arg(long = "include-stages", value_delimiter = ',')]
    pub include_stages: Vec<String>,

    /// Region IDs to include (repeatable). When unset, every region is built.
    #[arg(long = "only-region")]
    pub only_region: Vec<u8>,

    /// Region IDs to skip. Applied after `--only-region`.
    #[arg(long = "except-region")]
    pub except_region: Vec<u8>,

    /// Focused full-font PoC: patch the first dungeon map message
    /// (`region_00_01` entry 29) while using the normal full font/hook
    /// stage. This proves an accessible text box reaches the full-glyph
    /// lookup path without requiring every translated region to build.
    #[arg(long = "map-message-poc")]
    pub map_message_poc: bool,

    /// Override the Korean line used by `--map-message-poc`.
    #[arg(long = "map-message-ko")]
    pub map_message_ko: Option<String>,

    /// Skip the text patch stage. Defaults to false now that the stage
    /// is implemented; flip on for empty-build sanity checks.
    #[arg(long, default_value_t = false)]
    pub skip_text: bool,

    /// Diagnostic only: allow an artifact even when selected text regions fail.
    #[arg(long)]
    pub allow_partial_text: bool,

    /// Compatibility flag; the full Korean font stage is enabled by default.
    #[arg(long)]
    pub with_font: bool,

    /// Skip the font patch stage even if another wrapper enables it.
    #[arg(long)]
    pub skip_font: bool,

    /// Compatibility flag; baked-text graphics are enabled by default.
    #[arg(long)]
    pub with_graphics: bool,

    /// Skip the graphics patch stage even if another wrapper enables it.
    #[arg(long)]
    pub skip_graphics: bool,

    /// Directory of authored KR graphic PNGs (build_kr_graphics.py output).
    /// Palettes + sprite bases are sourced from the disc itself.
    #[arg(long, default_value = "local-assets/graphics")]
    pub graphics_dir: PathBuf,

    /// Skip the 82-frame cutscene subtitle stage.
    #[arg(long)]
    pub skip_subtitles: bool,

    /// Directory containing `intro.tsv`, `preboss.tsv`, and `ending.tsv`.
    #[arg(long, default_value = "assets/translations/subtitles")]
    pub subtitle_translations: PathBuf,

    /// TTF/OTF used to typeset all 82 captions during this build.
    #[arg(long, default_value = "assets/fonts/MaplestoryBold.ttf")]
    pub subtitle_font: PathBuf,

    /// Directory containing the five preboss/ending BG-support PNGs.
    #[arg(long, default_value = "local-assets/subtitle-support")]
    pub subtitle_support_dir: PathBuf,

    /// Keep the original Japanese credits.
    #[arg(long)]
    pub skip_credits: bool,

    /// Source-controlled fixed-region credits script.
    #[arg(long, default_value = "assets/translations/credits.txt")]
    pub credits: PathBuf,

    /// Slot table shared by text encoding and the full font patch stage.
    #[arg(long, default_value = "assets/korean_slot_table.tsv")]
    pub slot_table: PathBuf,

    /// TTF/OTF font used by the full font patch stage.
    #[arg(short = 'f', long, default_value = "assets/fonts/neodgm.ttf")]
    pub font: PathBuf,

    /// Fallback TTF/OTF used only for glyphs absent from `--font`.
    #[arg(long, default_value = "assets/fonts/MaplestoryBold.ttf")]
    pub fallback_font: PathBuf,

    /// Glyph rasterisation size in pixels for the full font patch stage.
    #[arg(long, default_value_t = 16.0)]
    pub glyph_size: f32,

    /// Glyph on/off threshold for the full font patch stage.
    #[arg(long, default_value_t = 128)]
    pub glyph_threshold: u8,

    /// Glyph vertical offset for the full font patch stage.
    #[arg(long, default_value_t = 0)]
    pub glyph_y_offset: i32,

    /// Do not recompute the EDC for modified sectors.
    #[arg(long)]
    pub no_edc: bool,

    /// Do not recompute the ECC for modified sectors.
    #[arg(long)]
    pub no_ecc: bool,

    /// Run all stages but do not write any output files.
    #[arg(long)]
    pub dry_run: bool,

    /// Write a JSON report for text-patch outcomes and relocated entries.
    #[arg(long)]
    pub text_report: Option<PathBuf>,

    /// Verbose progress output.
    #[arg(short, long)]
    pub verbose: bool,
}

pub fn run(args: Args) -> Result<()> {
    let text_report = args.text_report.clone();
    let cue_path = match args.cue {
        Some(p) => p,
        None => build::find_default_cue(Path::new("roms"))?,
    };

    let wants_map_poc = args.map_message_poc || args.map_message_ko.is_some();

    let include_stages = resolve_include_stages(&args.include_stages, wants_map_poc)?;

    let only_regions = if wants_map_poc && args.only_region.is_empty() {
        Some(vec![MAP_MESSAGE_REGION_ID])
    } else if args.only_region.is_empty() {
        None
    } else {
        Some(args.only_region.clone())
    };

    let mut text_overrides = Vec::new();
    if wants_map_poc {
        text_overrides.push(TextEntryOverride {
            region_id: MAP_MESSAGE_REGION_ID,
            entry_index: MAP_MESSAGE_ENTRY_INDEX,
            ko: args
                .map_message_ko
                .unwrap_or_else(|| MAP_MESSAGE_DEFAULT_KO.to_string()),
        });
    }

    let opts = BuildOptions {
        cue_path,
        output_dir: args.output_dir,
        output_name: args.output_name,
        track2_only: args.track2_only,
        bps_output: args.bps_output,
        skip_text: args.skip_text,
        allow_partial_text: args.allow_partial_text,
        skip_font: args.skip_font,
        skip_graphics: args.skip_graphics,
        graphics_kr_dir: args.graphics_dir,
        skip_subtitles: args.skip_subtitles,
        subtitle_translations_dir: args.subtitle_translations,
        subtitle_font_path: args.subtitle_font,
        subtitle_support_dir: args.subtitle_support_dir,
        skip_credits: args.skip_credits,
        credits_path: args.credits,
        slot_table_path: args.slot_table,
        font_path: args.font,
        fallback_font_path: Some(args.fallback_font),
        glyph_size_px: args.glyph_size,
        glyph_threshold: args.glyph_threshold,
        glyph_y_offset: args.glyph_y_offset,
        translations_dir: args.translations,
        include_stages,
        only_regions,
        except_regions: args.except_region,
        text_overrides,
        no_edc: args.no_edc,
        no_ecc: args.no_ecc,
        dry_run: args.dry_run,
        verbose: args.verbose,
    };

    let artifacts = build::build(&opts)?;
    if let Some(report_path) = text_report {
        let text = artifacts
            .text_patch
            .as_ref()
            .ok_or_else(|| anyhow!("--text-report requires the text patch stage"))?;
        write_text_report(&report_path, &opts, text)?;
        println!("text report: {}", report_path.display());
    }

    if let Some(text) = &artifacts.text_patch {
        println!("text patch:");
        println!("  regions built:     {}", text.regions_built());
        println!("  regions skipped:   {}", text.regions_skipped());
        let failed = text.regions_failed();
        if !failed.is_empty() {
            println!("  regions failed:    {failed:?}");
            for o in &text.outcomes {
                if let RegionStatus::BuildFailed { reason } = &o.status {
                    println!("    r{:>2} → {}", o.region_id, reason);
                }
                if let RegionStatus::PayloadOverflow {
                    entry_index,
                    ptr_value,
                    wrote,
                    available,
                } = &o.status
                {
                    println!(
                        "    r{:>2} OVERFLOW entry {} @ 0x{:04X}: wrote {} B / {} available",
                        o.region_id, entry_index, ptr_value, wrote, available
                    );
                }
            }
        }
        println!("  payload bytes:     {}", text.total_payload_bytes());
        println!("  relocated entries: {}", text.total_relocated_entries());
    }
    if let Some(font) = &artifacts.font_patch {
        println!("font patch:");
        println!("  slot table:        {}", font.slot_table_path.display());
        println!("  font:              {}", font.font_path.display());
        if let Some(fallback) = &font.fallback_font_path {
            println!("  fallback font:     {}", fallback.display());
        }
        println!("  glyphs:            {}", font.glyph_count);
        println!("  glyph bytes:       {}", font.glyph_sheet_bytes);
        println!("  sheet crc32:       {}", font.glyph_sheet_crc32);
        println!(
            "  compressed font:   {} block bytes + {} metadata bytes",
            font.compressed_font.compressed_block_bytes, font.compressed_font.metadata_bytes_len
        );
        println!(
            "  placement blocks:  {} verified dungeon range block(s)",
            font.compressed_font.blocks.len()
        );
        println!(
            "  hook:              PC=0x{:04X} file_off=0x{:05X} ({} bytes)",
            font.hook_pc, font.hook_offset, font.hook_bytes
        );
        println!(
            "  metadata:          PC=0x{:04X} file_off=0x{:05X}",
            font.compressed_font.metadata_pc, font.compressed_font.metadata_offset
        );
        println!(
            "  literal shim:      PC=0x{:04X} file_off=0x{:05X} ({} bytes)",
            font.literal_shim_pc, font.literal_shim_offset, font.literal_shim_bytes
        );
        println!("  literal dispatch:  compact one-byte slots + two-byte aliases");
        println!(
            "  dynamic text:      {} fixed-width patch(es)",
            font.dynamic_text_patches
        );
    }
    if let Some(cutscene) = &artifacts.cutscene_patch {
        if let Some(credits) = &cutscene.credits {
            println!(
                "credits:            {} / {} bytes",
                credits.source_bytes, credits.capacity
            );
        }
        if let Some(subtitles) = &cutscene.subtitles {
            println!(
                "subtitles:          {} frames / {} cut-mods",
                subtitles.total_frames, subtitles.cutmod_count
            );
        }
    }
    println!("modified sectors: {}", artifacts.modified_sectors);
    println!("finalized sectors: {}", artifacts.finalized_sectors);
    if let Some(bps) = &artifacts.bps_patch {
        println!("bps patch:");
        println!("  path:              {}", bps.path.display());
        println!("  bytes:             {}", bps.bytes);
        println!("  source CRC32:      {:08X}", bps.source_crc32);
        println!("  target CRC32:      {:08X}", bps.target_crc32);
        println!("  apply round-trip:  PASS");
    }
    if opts.dry_run {
        println!("dry-run: nothing written");
    } else {
        println!("disc bundle: {}", artifacts.bundle_dir.display());
        println!("cue: {}", artifacts.cue_path.display());
        println!("patched Track 02: {}", artifacts.bin_path.display());
        println!("track files: {}", artifacts.track_paths.len());
    }
    Ok(())
}

#[derive(Debug, Serialize)]
struct TextReport<'a> {
    cue_path: String,
    translations_dir: String,
    include_stages: Vec<Stage>,
    only_regions: Option<Vec<u8>>,
    except_regions: Vec<u8>,
    text_patch: &'a TextPatchResult,
}

fn write_text_report(path: &Path, opts: &BuildOptions, text: &TextPatchResult) -> Result<()> {
    create_parent_dir(path)?;
    let report = TextReport {
        cue_path: opts.cue_path.display().to_string(),
        translations_dir: opts.translations_dir.display().to_string(),
        include_stages: opts.include_stages.clone(),
        only_regions: opts.only_regions.clone(),
        except_regions: opts.except_regions.clone(),
        text_patch: text,
    };
    fs::write(path, serde_json::to_string_pretty(&report)?)
        .map_err(|e| anyhow!("write text report {}: {e}", path.display()))
}

fn create_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| anyhow!("mkdir {}: {e}", parent.display()))?;
    }
    Ok(())
}

fn resolve_include_stages(requested: &[String], wants_map_poc: bool) -> Result<Vec<Stage>> {
    let mut stages = Vec::new();
    for name in requested {
        let stage =
            Stage::from_name(name.trim()).ok_or_else(|| anyhow!("unknown stage {name:?}"))?;
        stages.push(stage);
    }
    if stages.is_empty() {
        stages.push(if wants_map_poc {
            Stage::Raw
        } else {
            Stage::Complete
        });
    }
    Ok(stages)
}

#[cfg(test)]
#[path = "build_rom_tests.rs"]
mod tests;
