//! Cutscene subtitle sprite-block encode/decode.
//!
//! The PC-Engine version's cutscenes are voice-only in the Japanese original;
//! the reference English patch (`madou1pcetools`) added captions by storing each
//! subtitle frame as a compact **sprite block** appended to the cutscene's
//! Arcade Card data. The Korean track reimplements the same on-disc format in
//! Rust so the shipped pipeline has no external-tool dependency — the reference
//! `spriteblockmaker` is used only as a byte-check oracle in the unit tests.
//!
//! ## Format (reverse-engineered from `spriteblockmaker.cpp`)
//!
//! ```text
//! [count: u8]                                   number of 16×16 patterns
//! [count × 128-byte sprite patterns]            super::encode::encode_sprite layout
//! [count × (x: u8, y: u8)]                       per-pattern position
//! ```
//!
//! The non-transparent bounding box of the source image is tiled into 16×16
//! cells, and fully-transparent cells are skipped — so only cells that actually
//! carry text are stored (sparse, compact). Pixel indices are the grayscale
//! **luminance high nibble** (`(r & 0xF0) >> 4`; transparent → 0), matching the
//! reference's palette-less `PceSpritePattern::fromGraphic`. The subtitle
//! palette line is forced separately by the cutscene ASM.
//!
//! Stored positions are absolute pixel coordinates in the source canvas, shifted
//! by `(x_off, y_off)` (the reference's `-x`/`-y` options — the intro cutscene
//! passes `y_off = -8` for frames 03–15), with a fixed `+64` always added to y
//! (the reference's sprite-Y base for the cutscene SAT).

use super::encode::RgbaImage;
use super::encode::encode_sprite;
use super::sprite::{SPRITE_BYTES, decode_sprite};

/// Sprite cell edge (16×16).
const CELL: usize = 16;

/// The fixed Y base the reference adds to every stored sprite position.
pub const SUBTITLE_Y_BASE: i32 = 64;

/// A placed pattern: absolute source-canvas position plus its 16×16 index block.
struct Placed {
    x: usize,
    y: usize,
    indices: [u8; CELL * CELL],
}

/// Tight bounding box of non-transparent (`a != 0`) pixels as `(x, y, w, h)`.
/// `None` when the image has no visible pixels.
fn bounding_box(img: &RgbaImage) -> Option<(usize, usize, usize, usize)> {
    let (mut left, mut top) = (img.width, img.height);
    let (mut right, mut bottom) = (0usize, 0usize);
    let mut any = false;
    for y in 0..img.height {
        for x in 0..img.width {
            if img.pixel(x, y).3 != 0 {
                any = true;
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
                bottom = bottom.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    Some((left, top, right - left + 1, bottom - top + 1))
}

/// Encode `img` into the subtitle sprite-block byte format.
///
/// `x_off`/`y_off` shift every stored position; a fixed `+64` is always added to
/// y on top of `y_off`. Positions are written as bytes (wrapping), matching the
/// reference's `writeu8`.
pub fn encode_sprite_block(img: &RgbaImage, x_off: i32, y_off: i32) -> Vec<u8> {
    let mut placed: Vec<Placed> = Vec::new();
    if let Some((bx, by, bw, bh)) = bounding_box(img) {
        let num_h = bw.div_ceil(CELL);
        let num_v = bh.div_ceil(CELL);
        for cj in 0..num_v {
            for ci in 0..num_h {
                let mut indices = [0u8; CELL * CELL];
                let mut empty = true;
                for j in 0..CELL {
                    for i in 0..CELL {
                        let (r, _g, _b, a) = img.pixel(bx + ci * CELL + i, by + cj * CELL + j);
                        if a != 0 {
                            empty = false;
                            indices[j * CELL + i] = (r & 0xF0) >> 4;
                        }
                    }
                }
                if empty {
                    continue;
                }
                placed.push(Placed {
                    x: bx + ci * CELL,
                    y: by + cj * CELL,
                    indices,
                });
            }
        }
    }

    let mut out = Vec::with_capacity(1 + placed.len() * (SPRITE_BYTES + 2));
    out.push(placed.len() as u8);
    for p in &placed {
        out.extend_from_slice(&encode_sprite(&p.indices));
    }
    for p in &placed {
        out.push((p.x as i32 + x_off) as u8);
        out.push((p.y as i32 + y_off + SUBTITLE_Y_BASE) as u8);
    }
    out
}

/// One decoded sprite-block pattern: stored `(x, y)` position and its 16×16
/// row-major 4-bit index block.
pub struct BlockPattern {
    pub x: u8,
    pub y: u8,
    pub indices: [u8; CELL * CELL],
}

/// Parse a sprite block into its patterns (positions kept as stored, i.e. still
/// carrying the `+64`/offset). Errors on a truncated block.
pub fn decode_sprite_block(bytes: &[u8]) -> anyhow::Result<Vec<BlockPattern>> {
    if bytes.is_empty() {
        anyhow::bail!("sprite block empty (missing count byte)");
    }
    let count = bytes[0] as usize;
    let expected = 1 + count * (SPRITE_BYTES + 2);
    if bytes.len() < expected {
        anyhow::bail!(
            "sprite block truncated: {} bytes, need {} for {} patterns",
            bytes.len(),
            expected,
            count
        );
    }
    let attr_base = 1 + count * SPRITE_BYTES;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let pat: &[u8; SPRITE_BYTES] = bytes[1 + i * SPRITE_BYTES..1 + (i + 1) * SPRITE_BYTES]
            .try_into()
            .unwrap();
        out.push(BlockPattern {
            x: bytes[attr_base + i * 2],
            y: bytes[attr_base + i * 2 + 1],
            indices: decode_sprite(pat),
        });
    }
    Ok(out)
}

/// Return the greatest number of 16x16 patterns that overlap one horizontal
/// scanline. The PCE VDC can draw at most 16 sprites per scanline; the cutscene
/// player reserves two entries ahead of captions, so subtitle builds use this
/// value to enforce a peak of at most 14.
pub fn spriteblock_scanline_peak(bytes: &[u8]) -> anyhow::Result<usize> {
    let patterns = decode_sprite_block(bytes)?;
    let mut peak = 0usize;
    for scanline in 0u16..=u8::MAX as u16 {
        let count = patterns
            .iter()
            .filter(|p| {
                let top = p.y as u16;
                scanline >= top && scanline < top + CELL as u16
            })
            .count();
        peak = peak.max(count);
    }
    Ok(peak)
}

/// Render a decoded sprite block back onto a `width × height` grayscale canvas
/// for inspection/dumping. Each pattern is drawn at `(x - x_off, y - y_off -
/// 64)`; index 0 stays transparent, otherwise the pixel is grayscale
/// `index * 0x11` (the inverse of the luminance-nibble quantisation). This is a
/// visual aid, not a pixel-exact inverse (the nibble quantisation is lossy).
pub fn render_sprite_block(
    bytes: &[u8],
    width: usize,
    height: usize,
    x_off: i32,
    y_off: i32,
) -> anyhow::Result<RgbaImage> {
    let patterns = decode_sprite_block(bytes)?;
    let mut data = vec![0u8; width * height * 4];
    for p in patterns {
        let ox = p.x as i32 - x_off;
        let oy = p.y as i32 - y_off - SUBTITLE_Y_BASE;
        for j in 0..CELL {
            for i in 0..CELL {
                let idx = p.indices[j * CELL + i];
                if idx == 0 {
                    continue;
                }
                let px = ox + i as i32;
                let py = oy + j as i32;
                if px < 0 || py < 0 || px as usize >= width || py as usize >= height {
                    continue;
                }
                let o = (py as usize * width + px as usize) * 4;
                let v = idx * 0x11;
                data[o] = v;
                data[o + 1] = v;
                data[o + 2] = v;
                data[o + 3] = 0xFF;
            }
        }
    }
    Ok(RgbaImage {
        width,
        height,
        data,
    })
}

#[cfg(test)]
#[path = "spriteblock_tests.rs"]
mod tests;
