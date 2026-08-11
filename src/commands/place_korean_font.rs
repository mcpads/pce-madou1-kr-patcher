//! `place-korean-font` — embed a full Korean glyph sheet into the loaded
//! dungeon block and emit the placement manifest a full runtime hook will use.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;
use crc32fast::Hasher;
use serde::Serialize;

use crate::build::korean_font_placement::{
    DEFAULT_FREE_FILL, DEFAULT_RESERVED_HOOK_BANK, GlyphPlacementPlan, apply_glyph_sheet_placement,
    build_runtime_lookup_table, plan_glyph_sheet_placement,
};

#[derive(Debug, Parser)]
pub struct Args {
    /// Extracted dungeon binary to patch.
    #[arg(long, default_value = "out/extracted/base/dungeon_12B1.bin")]
    pub dungeon: PathBuf,

    /// Packed 16x16 1bpp Korean glyph sheet from `build-korean-font`.
    #[arg(long, default_value = "out/build/current_needs_review_font_sheet.bin")]
    pub glyph_sheet: PathBuf,

    /// Output patched dungeon binary.
    #[arg(
        short = 'o',
        long,
        default_value = "out/build/dungeon_12B1_korean_font.bin"
    )]
    pub output: PathBuf,

    /// Output placement manifest JSON.
    #[arg(
        long,
        default_value = "out/build/dungeon_12B1_korean_font_placement.json"
    )]
    pub manifest: PathBuf,

    /// Output compact runtime lookup table for the full fetch hook.
    #[arg(long, default_value = "out/build/dungeon_12B1_korean_font_lookup.bin")]
    pub lookup_table: PathBuf,

    /// Free-space fill byte to consume.
    #[arg(long, default_value_t = DEFAULT_FREE_FILL, value_parser = parse_byte)]
    pub fill_byte: u8,

    /// Reserve this 8KB dungeon bank for the runtime hook/table.
    #[arg(long, default_value_t = DEFAULT_RESERVED_HOOK_BANK, value_parser = parse_byte)]
    pub reserve_hook_bank: u8,

    /// Allow glyph placement in the reserved hook bank.
    #[arg(long)]
    pub include_reserved_hook_bank: bool,
}

#[derive(Debug, Serialize)]
struct PlacementManifest {
    dungeon_path: String,
    glyph_sheet_path: String,
    output_path: String,
    lookup_table_path: String,
    glyph_sheet_crc32: String,
    plan: GlyphPlacementPlan,
    runtime_lookup: crate::build::korean_font_placement::RuntimeLookupTable,
}

pub fn run(args: Args) -> Result<()> {
    let mut dungeon =
        fs::read(&args.dungeon).with_context(|| format!("read {}", args.dungeon.display()))?;
    let glyph_sheet = fs::read(&args.glyph_sheet)
        .with_context(|| format!("read {}", args.glyph_sheet.display()))?;
    let reserved_hook_bank = if args.include_reserved_hook_bank {
        None
    } else {
        Some(args.reserve_hook_bank)
    };

    let plan = plan_glyph_sheet_placement(
        &dungeon,
        glyph_sheet.len(),
        args.fill_byte,
        reserved_hook_bank,
    )?;
    apply_glyph_sheet_placement(&mut dungeon, &glyph_sheet, &plan)?;

    create_parent_dir(&args.output)?;
    create_parent_dir(&args.manifest)?;
    create_parent_dir(&args.lookup_table)?;
    fs::write(&args.output, &dungeon)
        .with_context(|| format!("write {}", args.output.display()))?;
    let lookup = build_runtime_lookup_table(&plan)?;
    fs::write(&args.lookup_table, &lookup.bytes)
        .with_context(|| format!("write {}", args.lookup_table.display()))?;

    let manifest = PlacementManifest {
        dungeon_path: args.dungeon.display().to_string(),
        glyph_sheet_path: args.glyph_sheet.display().to_string(),
        output_path: args.output.display().to_string(),
        lookup_table_path: args.lookup_table.display().to_string(),
        glyph_sheet_crc32: format!("0x{:08X}", crc32(&glyph_sheet)),
        plan: plan.clone(),
        runtime_lookup: lookup.clone(),
    };
    fs::write(&args.manifest, serde_json::to_string_pretty(&manifest)?)
        .with_context(|| format!("write {}", args.manifest.display()))?;

    println!("dungeon: {}", args.dungeon.display());
    println!("glyph sheet: {}", args.glyph_sheet.display());
    println!(
        "placed: {} glyph(s), {} bytes, {} chunk(s)",
        plan.total_glyphs,
        plan.placed_bytes,
        plan.chunks.len()
    );
    println!(
        "runtime lookup: {} bytes, {} record(s)",
        lookup.byte_len, lookup.record_count
    );
    if let Some(bank) = reserved_hook_bank {
        println!("reserved hook bank: 0x{bank:02X}");
    }
    println!("output: {}", args.output.display());
    println!("lookup table: {}", args.lookup_table.display());
    println!("manifest: {}", args.manifest.display());
    Ok(())
}

fn parse_byte(s: &str) -> Result<u8, String> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u8::from_str_radix(rest, 16).map_err(|e| format!("not a hex byte: {s} ({e})"))
    } else {
        s.parse::<u8>()
            .or_else(|_| u8::from_str_radix(s, 16))
            .map_err(|e| format!("not a byte: {s} ({e})"))
    }
}

fn create_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).with_context(|| format!("mkdir {}", parent.display()))?;
    }
    Ok(())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(bytes);
    hasher.finalize()
}
