//! `generate-korean-glyph` — TTF + syllable → 32-byte PCE glyph(s).
//!
//! Implements step 1 of the Korean PoC pipeline (`docs/09 § 5.1`): take
//! one (or many) Korean characters, rasterise them at 16×16 with
//! fontdue, and emit the BIOS-compatible 32-byte 1bpp encoding. The
//! same bytes can be embedded into `dungeon_12B1.bin` free space and
//! returned by our `ex_getfnt` hook (`$69CA`).

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::font::korean_glyph::{GlyphRenderer, glyph_to_ascii, glyph_to_png};

#[derive(Debug, Parser)]
pub struct Args {
    /// TTF/OTF font file. Korean syllable coverage is required (e.g.
    /// `assets/fonts/Galmuri11.ttf`).
    #[arg(short = 'f', long)]
    pub font: PathBuf,

    /// Characters to render (one rendering per char).
    #[arg(short = 'c', long)]
    pub chars: String,

    /// Output directory for `.bin` / `.png` artefacts (default
    /// `out/font/korean`).
    #[arg(short = 'O', long, default_value = "out/font/korean")]
    pub output_dir: PathBuf,

    /// Rasterisation size in pixels (fontdue scale). Default 16.0.
    #[arg(long, default_value_t = 16.0)]
    pub size: f32,

    /// Coverage threshold (0..=255). Pixels with antialias coverage
    /// strictly greater than this become "on".
    #[arg(long, default_value_t = 128)]
    pub threshold: u8,

    /// Vertical offset (positive = down). Use to nudge fonts whose
    /// natural ascent leaves the syllable floating in the upper rows.
    #[arg(long, default_value_t = 0)]
    pub y_offset: i32,

    /// Print a 16×16 ASCII grid for each glyph.
    #[arg(long)]
    pub ascii: bool,

    /// Save each glyph as a PNG (`<U+XXXX>.png`) under `--output-dir`.
    #[arg(long)]
    pub png: bool,

    /// Save each glyph's raw 32-byte payload (`<U+XXXX>.bin`).
    #[arg(long)]
    pub bin: bool,

    /// PNG scale factor (1 = native 16×16). Used together with --png.
    #[arg(long, default_value_t = 4)]
    pub png_scale: u32,
}

pub fn run(args: Args) -> Result<()> {
    if args.chars.is_empty() {
        bail!("--chars must be non-empty");
    }
    let renderer = GlyphRenderer::from_ttf(&args.font, args.size)
        .with_context(|| format!("load font: {}", args.font.display()))?
        .with_threshold(args.threshold)
        .with_y_offset(args.y_offset);

    if args.bin || args.png {
        fs::create_dir_all(&args.output_dir)
            .with_context(|| format!("mkdir -p {}", args.output_dir.display()))?;
    }

    println!(
        "font: {} @ {} px, threshold={}, y_offset={}",
        args.font.display(),
        args.size,
        args.threshold,
        args.y_offset,
    );
    println!("chars: {:?}", args.chars);

    let mut written_bin = 0usize;
    let mut written_png = 0usize;
    let chars: Vec<char> = args.chars.chars().collect();
    let glyphs = renderer.render_many(chars.iter().copied());
    for (ch, glyph) in &glyphs {
        let codepoint = *ch as u32;
        println!("  '{ch}' (U+{codepoint:04X}):");
        let hex: Vec<String> = glyph.iter().map(|b| format!("{b:02X}")).collect();
        println!("    32 byte: {}", hex.join(" "));
        if args.ascii {
            for line in glyph_to_ascii(glyph).trim_end().split('\n') {
                println!("    {line}");
            }
        }
        if args.bin {
            let path = args.output_dir.join(format!("U+{codepoint:04X}.bin"));
            fs::write(&path, glyph).with_context(|| format!("write {}", path.display()))?;
            written_bin += 1;
        }
        if args.png {
            let path = args.output_dir.join(format!("U+{codepoint:04X}.png"));
            glyph_to_png(glyph, args.png_scale, &path)?;
            written_png += 1;
        }
    }

    if args.bin || args.png {
        println!(
            "output: {} ({} .bin, {} .png)",
            args.output_dir.display(),
            written_bin,
            written_png,
        );
    }
    println!("total: {} glyphs rendered", glyphs.len());
    Ok(())
}
