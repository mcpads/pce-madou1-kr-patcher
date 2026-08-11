//! `build-korean-font` — render a slot table into a packed Korean glyph sheet.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;
use crc32fast::Hasher;
use serde::Serialize;

use crate::font::{GLYPH16_BYTES, GlyphRenderer, GlyphSheetChar, render_glyph_sheet};
use crate::script::encoding::KoreanSlotTable;

#[derive(Debug, Parser)]
pub struct Args {
    /// Slot-table TSV generated from the current translation corpus.
    #[arg(long, default_value = "assets/korean_slot_table.tsv")]
    pub slot_table: PathBuf,

    /// TTF/OTF font used to render 16x16 1bpp glyphs.
    #[arg(short = 'f', long, default_value = "assets/fonts/MaplestoryBold.ttf")]
    pub font: PathBuf,

    /// Output binary glyph sheet. Slot N starts at N * 32 bytes.
    #[arg(short = 'o', long, default_value = "out/build/korean_font_sheet.bin")]
    pub output: PathBuf,

    /// Output JSON manifest describing the generated sheet.
    #[arg(long, default_value = "out/build/korean_font_sheet.json")]
    pub manifest: PathBuf,

    /// Rasterisation size in pixels.
    #[arg(long, default_value_t = 16.0)]
    pub size: f32,

    /// Coverage threshold (0..=255). Pixels with antialias coverage
    /// strictly greater than this become "on".
    #[arg(long, default_value_t = 128)]
    pub threshold: u8,

    /// Vertical offset (positive = down).
    #[arg(long, default_value_t = 0)]
    pub y_offset: i32,

    /// Allow all-zero glyphs in the rendered sheet. By default they are
    /// treated as a build error because they usually mean missing font
    /// coverage or a bad translation character.
    #[arg(long)]
    pub allow_empty_glyphs: bool,
}

#[derive(Debug, Serialize)]
struct FontSheetManifest {
    slot_table_path: String,
    font_path: String,
    output_path: String,
    glyph_size_px: f32,
    threshold: u8,
    y_offset: i32,
    glyph_bytes: usize,
    assigned_slots: usize,
    total_slots: usize,
    sheet_bytes: usize,
    crc32: String,
    gap_glyph_ids: Vec<u16>,
    empty_glyphs: Vec<GlyphSheetChar>,
}

pub fn run(args: Args) -> Result<()> {
    let table = KoreanSlotTable::from_tsv_path(&args.slot_table)
        .with_context(|| format!("load slot table {}", args.slot_table.display()))?;
    if table.is_empty() {
        bail!(
            "slot table {} has no rows; run check-glyphs --emit-slot-table first",
            args.slot_table.display()
        );
    }

    let renderer = GlyphRenderer::from_ttf(&args.font, args.size)
        .with_context(|| format!("load font {}", args.font.display()))?
        .with_threshold(args.threshold)
        .with_y_offset(args.y_offset);
    let sheet = render_glyph_sheet(&table, &renderer)?;
    if !args.allow_empty_glyphs && !sheet.empty_glyphs.is_empty() {
        let preview = sheet
            .empty_glyphs
            .iter()
            .take(16)
            .map(|g| format!("{}({})", g.symbol, g.codepoint))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "font rendered {} empty glyph(s): {}",
            sheet.empty_glyphs.len(),
            preview
        );
    }

    create_parent_dir(&args.output)?;
    create_parent_dir(&args.manifest)?;
    fs::write(&args.output, &sheet.bytes)
        .with_context(|| format!("write glyph sheet {}", args.output.display()))?;

    let manifest = FontSheetManifest {
        slot_table_path: args.slot_table.display().to_string(),
        font_path: args.font.display().to_string(),
        output_path: args.output.display().to_string(),
        glyph_size_px: args.size,
        threshold: args.threshold,
        y_offset: args.y_offset,
        glyph_bytes: GLYPH16_BYTES,
        assigned_slots: sheet.assigned_slots,
        total_slots: sheet.total_slots,
        sheet_bytes: sheet.byte_len(),
        crc32: format!("0x{:08X}", crc32(&sheet.bytes)),
        gap_glyph_ids: sheet.gap_glyph_ids.clone(),
        empty_glyphs: sheet.empty_glyphs.clone(),
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)?;
    fs::write(&args.manifest, manifest_json)
        .with_context(|| format!("write manifest {}", args.manifest.display()))?;

    println!("slot table: {}", args.slot_table.display());
    println!("font: {}", args.font.display());
    println!(
        "glyph sheet: {} assigned slot(s), {} physical slot(s), {} bytes",
        sheet.assigned_slots,
        sheet.total_slots,
        sheet.byte_len()
    );
    println!("output: {}", args.output.display());
    println!("manifest: {}", args.manifest.display());
    println!("crc32: {}", manifest.crc32);
    if !sheet.gap_glyph_ids.is_empty() {
        println!("gap glyph ids: {:?}", sheet.gap_glyph_ids);
    }
    if sheet.empty_glyphs.is_empty() {
        println!("empty glyphs: 0");
    } else {
        println!("empty glyphs: {}", sheet.empty_glyphs.len());
    }
    Ok(())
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

#[cfg(test)]
#[path = "build_korean_font_tests.rs"]
mod tests;
