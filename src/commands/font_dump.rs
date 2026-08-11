//! `font-dump` — visualise PCE BG tiles (or 16x16 sprites) as a PNG sheet.
//!
//! Reads a flat binary that contains 4bpp 8x8 pattern data (e.g. an 8x8 ANK
//! font, dungeon logo tiles, etc.) and packs the decoded tiles into a single
//! `cols × rows` PNG. Defaults to grayscale; pass `--palette <pal.bin>` to use
//! a real PCE 9-bit BRG palette.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::graphics::sprite::SPRITE_BYTES;
use crate::graphics::tile::BG_TILE_BYTES;
use crate::graphics::{Palette, SheetLayout, decode_bg_tile, decode_sprite, render_sheet};
use crate::util::parse_usize;

#[derive(Debug, Parser)]
pub struct Args {
    /// Input binary (raw pattern data; no header).
    #[arg(short = 'i', long)]
    pub input: PathBuf,

    /// Output PNG path.
    #[arg(short = 'o', long)]
    pub output: PathBuf,

    /// Tiles per row.
    #[arg(long, default_value_t = 16)]
    pub cols: usize,

    /// Integer scale factor (1 = native size).
    #[arg(long, default_value_t = 1)]
    pub scale: usize,

    /// Optional 32-byte (16-colour) `.pal` file. Without this, a 16-step
    /// grayscale ramp is used.
    #[arg(long)]
    pub palette: Option<PathBuf>,

    /// Skip this many bytes from the start of the input. Accepts decimal,
    /// `0x...`, or `$...` hex.
    #[arg(long, default_value = "0", value_parser = parse_usize)]
    pub start: usize,

    /// Decode at most this many tiles. Default = until end of input.
    #[arg(long, value_parser = parse_usize)]
    pub count: Option<usize>,

    /// Decode 16x16 sprites instead of 8x8 BG tiles.
    #[arg(long)]
    pub sprite: bool,
}

pub fn run(args: Args) -> Result<()> {
    let data = fs::read(&args.input).with_context(|| format!("read: {}", args.input.display()))?;

    if args.start > data.len() {
        bail!(
            "--start 0x{:X} exceeds input length 0x{:X}",
            args.start,
            data.len()
        );
    }
    let tail = &data[args.start..];

    let palette = match &args.palette {
        Some(p) => Palette::from_pal_path(p)?,
        None => Palette::grayscale(),
    };

    let (tiles, layout, mode) = if args.sprite {
        let max = tail.len() / SPRITE_BYTES;
        let n = args.count.unwrap_or(max).min(max);
        let mut tiles = Vec::with_capacity(n);
        for i in 0..n {
            let off = i * SPRITE_BYTES;
            let chunk: &[u8; SPRITE_BYTES] =
                tail[off..off + SPRITE_BYTES].try_into().expect("128 bytes");
            tiles.push(decode_sprite(chunk).to_vec());
        }
        (
            tiles,
            SheetLayout::for_sprite(args.cols, args.scale),
            "sprite",
        )
    } else {
        let max = tail.len() / BG_TILE_BYTES;
        let n = args.count.unwrap_or(max).min(max);
        let mut tiles = Vec::with_capacity(n);
        for i in 0..n {
            let off = i * BG_TILE_BYTES;
            let chunk: &[u8; BG_TILE_BYTES] =
                tail[off..off + BG_TILE_BYTES].try_into().expect("32 bytes");
            tiles.push(decode_bg_tile(chunk).to_vec());
        }
        (tiles, SheetLayout::for_bg(args.cols, args.scale), "bg")
    };

    if tiles.is_empty() {
        bail!(
            "no whole {} tiles in input (start=0x{:X}, available={} bytes)",
            mode,
            args.start,
            tail.len()
        );
    }

    let (w, h) = render_sheet(&tiles, layout, &palette, &args.output)?;

    println!(
        "font-dump: {} {} tiles ({}x{} px each, scale {}x) → {} ({}x{} px)",
        tiles.len(),
        mode,
        layout.tile_w,
        layout.tile_h,
        layout.scale,
        args.output.display(),
        w,
        h,
    );
    if args.palette.is_none() {
        println!("  palette: grayscale fallback (pass --palette for real colours)");
    }
    Ok(())
}
