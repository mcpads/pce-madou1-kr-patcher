//! Runtime sprite overlay for the title subtitle.
//!
//! The title's yellow subtitle is present twice at runtime: once in the BG
//! tilemap and once as high-priority sprites that survive the palette-cycle
//! effect. Replacing only the BG surface leaves the original Japanese sprite
//! overlay on top of the Korean artwork. This module derives a matching sprite
//! overlay from the already-encoded Korean BG title and emits the checked
//! `intro_21.bin` patches needed to display it.

use anyhow::{Context, Result, bail};

use crate::build::asm_patch::BinaryPatch;
use crate::graphics::{
    Palette, PixelRect, decode_tilemap, encode_sprite, palette_lines_from_bytes,
};

const TITLE_WIDTH_TILES: usize = 64;
const SUBTITLE_BG_PALETTE: usize = 1;
const SUBTITLE_SPRITE_PALETTE_OFFSET: usize = 0x220;
const CYCLING_COLOUR_START: u8 = 9;
const OVERLAY_TARGET_WIDTH: usize = 256;
const OVERLAY_TARGET_HEIGHT: usize = 32;
const OVERLAY_BASE_PATTERN: u16 = 0x140;
const OVERLAY_INFO: u16 = 0x0081;
const OVERLAY_LAYOUT_FILE_OFFSET: u32 = 0x7E6C;
const OVERLAY_LAYOUT_LOGICAL: u16 = 0x7E6C;
const OVERLAY_LAYOUT_CAPACITY: usize = 0x194;

pub const TITLE_SUBTITLE_RECT: PixelRect = PixelRect {
    x: 40,
    y: 96,
    width: 240,
    height: 24,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleOverlayAsset {
    pub patterns: Vec<u8>,
    pub layout: Vec<u8>,
    pub sprite_count: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TitleOverlayScript {
    /// Arcade-Card byte offset within the intro cutscene blob.
    pub source_offset: u32,
    pub pattern_bytes: u16,
}

/// Build the sprite patterns and SAT-source layout from the final encoded BG
/// title. Only palette indices 9..15 of BG palette line 1 are duplicated: they
/// are the cycling yellow subtitle pixels. The dark plaque remains solely in
/// the BG layer, exactly like the original title composition.
pub fn build_title_overlay_asset(
    map: &[u8],
    tiles: &[u8],
    full_palette: &[u8],
    load_addr: usize,
) -> Result<TitleOverlayAsset> {
    if full_palette.len() != 1024 {
        bail!(
            "title overlay needs the complete 1024-byte BG+sprite palette, got {}",
            full_palette.len()
        );
    }
    let bg_lines = palette_lines_from_bytes(&full_palette[..512])?;
    let bg_palette = bg_lines
        .get(SUBTITLE_BG_PALETTE)
        .context("title subtitle BG palette line is unavailable")?;
    let sprite_palette = Palette::from_pce_bytes(
        &full_palette[SUBTITLE_SPRITE_PALETTE_OFFSET..SUBTITLE_SPRITE_PALETTE_OFFSET + 32],
    )?;
    for index in CYCLING_COLOUR_START as usize..16 {
        if bg_palette.native[index] != sprite_palette.native[index] {
            bail!("title overlay palette index {index} differs between BG and sprite lines");
        }
    }

    let title = decode_tilemap(map, tiles, &bg_lines, load_addr);
    let mut visible = vec![0u8; TITLE_SUBTITLE_RECT.width * TITLE_SUBTITLE_RECT.height];
    for y in 0..TITLE_SUBTITLE_RECT.height {
        for x in 0..TITLE_SUBTITLE_RECT.width {
            let px = TITLE_SUBTITLE_RECT.x + x;
            let py = TITLE_SUBTITLE_RECT.y + y;
            let cell = (py / 8) * TITLE_WIDTH_TILES + (px / 8);
            let map_offset = cell * 2;
            if map_offset + 2 > map.len() {
                bail!("title subtitle pixel ({px},{py}) is outside the BAT map");
            }
            let entry = u16::from_le_bytes([map[map_offset], map[map_offset + 1]]);
            let palette_line = (entry >> 12) as usize;
            if palette_line != SUBTITLE_BG_PALETTE {
                bail!(
                    "title subtitle BAT cell ({},{}) uses palette line {palette_line}, expected {SUBTITLE_BG_PALETTE}",
                    px / 8,
                    py / 8
                );
            }
            let (r, g, b, a) = title.pixel(px, py);
            let index = bg_palette
                .match_index(r, g, b, a, false)
                .with_context(|| format!("match title subtitle pixel ({px},{py})"))?;
            if index >= CYCLING_COLOUR_START {
                visible[y * TITLE_SUBTITLE_RECT.width + x] = index;
            }
        }
    }

    let Some((left, top, right, bottom)) = bounding_box(&visible) else {
        bail!("title subtitle contains no cycling-colour pixels for the runtime overlay");
    };
    let box_width = right - left + 1;
    let box_height = bottom - top + 1;
    let columns = box_width.div_ceil(16);
    let rows = box_height.div_ceil(16);
    let graphic_x = (OVERLAY_TARGET_WIDTH - TITLE_SUBTITLE_RECT.width) / 2;
    let source_rows = TITLE_SUBTITLE_RECT.height.div_ceil(16);
    let graphic_y = (OVERLAY_TARGET_HEIGHT - source_rows * 16) / 2;

    let mut patterns = Vec::new();
    let mut records = Vec::new();
    for row in 0..rows {
        for column in 0..columns {
            let mut sprite = [0u8; 256];
            let mut nonempty = false;
            for y in 0..16 {
                for x in 0..16 {
                    let source_x = left + column * 16 + x;
                    let source_y = top + row * 16 + y;
                    let index = if source_x < TITLE_SUBTITLE_RECT.width
                        && source_y < TITLE_SUBTITLE_RECT.height
                    {
                        visible[source_y * TITLE_SUBTITLE_RECT.width + source_x]
                    } else {
                        0
                    };
                    sprite[y * 16 + x] = index;
                    nonempty |= index != 0;
                }
            }
            if !nonempty {
                continue;
            }
            let pattern_number = u16::try_from(patterns.len() / 128)
                .context("title overlay pattern count exceeds u16")?;
            patterns.extend_from_slice(&encode_sprite(&sprite));
            records.push((
                u16::try_from(graphic_y + top + row * 16)?,
                u16::try_from(graphic_x + left + column * 16)?,
                (OVERLAY_BASE_PATTERN + pattern_number) * 2,
                OVERLAY_INFO,
            ));
        }
    }

    let sprite_count = u8::try_from(records.len()).context("title overlay exceeds 255 sprites")?;
    if sprite_count == 0 || sprite_count > 30 {
        bail!("title overlay uses {sprite_count} sprites; expected 1..=30");
    }
    let mut layout = Vec::with_capacity(1 + records.len() * 8);
    layout.push(sprite_count);
    for (y, x, pattern, info) in records {
        layout.extend_from_slice(&y.to_le_bytes());
        layout.extend_from_slice(&x.to_le_bytes());
        layout.extend_from_slice(&pattern.to_le_bytes());
        layout.extend_from_slice(&info.to_le_bytes());
    }
    if layout.len() > OVERLAY_LAYOUT_CAPACITY {
        bail!(
            "title overlay layout is {} bytes, exceeds bank-3 free run {OVERLAY_LAYOUT_CAPACITY}",
            layout.len()
        );
    }
    if patterns.len() != usize::from(sprite_count) * 128 {
        bail!("title overlay pattern/layout count diverged");
    }

    Ok(TitleOverlayAsset {
        patterns,
        layout,
        sprite_count,
    })
}

fn bounding_box(indices: &[u8]) -> Option<(usize, usize, usize, usize)> {
    let mut left = TITLE_SUBTITLE_RECT.width;
    let mut top = TITLE_SUBTITLE_RECT.height;
    let mut right = 0usize;
    let mut bottom = 0usize;
    let mut found = false;
    for y in 0..TITLE_SUBTITLE_RECT.height {
        for x in 0..TITLE_SUBTITLE_RECT.width {
            if indices[y * TITLE_SUBTITLE_RECT.width + x] == 0 {
                continue;
            }
            found = true;
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
    }
    found.then_some((left, top, right, bottom))
}

/// Checked direct edits in intro bank 3: reserve enough sprite slots, point at
/// the newly generated layout, and use the reference hardware-biased base
/// coordinates (screen x=40, y=96 after the PCE sprite offsets).
pub fn title_overlay_intro_patches(asset: &TitleOverlayAsset) -> Vec<BinaryPatch> {
    let count = asset.sprite_count;
    vec![
        BinaryPatch::replace(
            "title-overlay-reserve",
            0x62C7,
            vec![0xA9, 0x04],
            vec![0xA9, count],
        ),
        BinaryPatch::replace(
            "title-overlay-cleanup",
            0x6300,
            vec![0xA9, 0x04],
            vec![0xA9, count],
        ),
        BinaryPatch::replace(
            "title-overlay-state",
            0x642D,
            vec![0xA9, 0x04],
            vec![0xA9, count],
        ),
        BinaryPatch::replace(
            "title-overlay-position",
            0x645A,
            vec![0x80, 0x00, 0x98, 0x00],
            vec![0x40, 0x00, 0xA0, 0x00],
        ),
        BinaryPatch::replace(
            "title-overlay-layout-pointer",
            0x645E,
            vec![0x64, 0x38],
            OVERLAY_LAYOUT_LOGICAL.to_be_bytes().to_vec(),
        ),
        BinaryPatch::replace(
            "title-overlay-layout",
            OVERLAY_LAYOUT_FILE_OFFSET,
            vec![0xFF; asset.layout.len()],
            asset.layout.clone(),
        ),
    ]
}

#[cfg(test)]
#[path = "title_overlay_tests.rs"]
mod tests;
