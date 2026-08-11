//! Assemble decoded tiles into full RGBA images — the dump direction that
//! mirrors the reference `grpdmp_pce` (linear) and `grpunmap_pce` (tilemap).
//! Used by `dump-graphics` to recover the JP-original surfaces from the disc so
//! the authoring inputs don't depend on the madou1pcetools tree.

use super::encode::RgbaImage;
use super::palette::Palette;
use super::tile::decode_bg_tile;

use anyhow::{Result, ensure};

const TRANSPARENT: (u8, u8, u8, u8) = (0, 0, 0, 0);

/// Decode `num` linear 4bpp BG tiles into a `per_row`-wide RGBA image
/// (grpdmp_pce). Palette index 0 is rendered transparent (sprite/linear
/// convention), others opaque via `pal`.
pub fn decode_linear(tiles: &[u8], per_row: usize, pal: &Palette) -> RgbaImage {
    let n = tiles.len() / 32;
    let per_row = per_row.max(1);
    let rows = n.div_ceil(per_row);
    let w = per_row * 8;
    let h = rows.max(1) * 8;
    let mut img = RgbaImage {
        width: w,
        height: h,
        data: vec![0u8; w * h * 4],
    };
    for i in 0..n {
        let tile = decode_bg_tile(tiles[i * 32..i * 32 + 32].try_into().unwrap());
        let ox = (i % per_row) * 8;
        let oy = (i / per_row) * 8;
        blit_tile(&mut img, &tile, ox, oy, pal, true);
    }
    img
}

/// Decode a 64x64 BAT tilemap (`map`, 8192 bytes) + unique tiles (`tiles`) into
/// a 512x512 RGBA image (grpunmap_pce). Each BAT entry is little-endian
/// `(palette<<12)|(idx+load_addr)`; index 0 renders opaque (tilemap convention).
pub fn decode_tilemap(map: &[u8], tiles: &[u8], lines: &[Palette], load_addr: usize) -> RgbaImage {
    let cols = 64;
    let cells = map.len() / 2;
    let rows = cells / cols;
    let w = cols * 8;
    let h = rows * 8;
    let mut img = RgbaImage {
        width: w,
        height: h,
        data: vec![0u8; w * h * 4],
    };
    let ntiles = tiles.len() / 32;
    for cell in 0..cells {
        let entry = u16::from_le_bytes([map[cell * 2], map[cell * 2 + 1]]);
        let pal_line = (entry >> 12) as usize;
        let idx = (entry & 0x0FFF) as usize;
        let tile_idx = idx.wrapping_sub(load_addr);
        let pal = lines
            .get(pal_line)
            .copied()
            .unwrap_or_else(Palette::grayscale);
        let (ox, oy) = ((cell % cols) * 8, (cell / cols) * 8);
        if tile_idx < ntiles {
            let tile = decode_bg_tile(tiles[tile_idx * 32..tile_idx * 32 + 32].try_into().unwrap());
            blit_tile(&mut img, &tile, ox, oy, &pal, false);
        } else {
            // reference tile 0 / background
            blit_solid(&mut img, ox, oy, pal.rgb(0));
        }
    }
    img
}

/// Decode the dungeon renderer's 128x96 front-view source surface.
///
/// The disc stores eight 16-pixel-wide vertical strips. Each strip reserves
/// 32 BG-tile slots even though the visible 16x96 strip consumes only 24:
///
/// ```text
/// tile = (x / 2) * 32 + y * 2 + (x % 2)
/// ```
///
/// Keeping the eight padding tiles in every strip is important for a byte
/// exact no-op round trip; they are part of the source block even though they
/// are not visible in the 128x96 surface.
pub fn decode_dungeon_view(tiles: &[u8], pal: &Palette) -> Result<RgbaImage> {
    const WIDTH_TILES: usize = 16;
    const HEIGHT_TILES: usize = 12;
    const STRIP_SLOTS: usize = 32;
    const REQUIRED_TILES: usize = (WIDTH_TILES / 2) * STRIP_SLOTS;

    ensure!(
        tiles.len() == REQUIRED_TILES * 32,
        "dungeon view: expected {} tile bytes, got {}",
        REQUIRED_TILES * 32,
        tiles.len()
    );

    let mut img = RgbaImage {
        width: WIDTH_TILES * 8,
        height: HEIGHT_TILES * 8,
        data: vec![0u8; WIDTH_TILES * 8 * HEIGHT_TILES * 8 * 4],
    };
    for y in 0..HEIGHT_TILES {
        for x in 0..WIDTH_TILES {
            let tile_index = (x / 2) * STRIP_SLOTS + y * 2 + (x % 2);
            let off = tile_index * 32;
            let tile = decode_bg_tile(tiles[off..off + 32].try_into().expect("32-byte tile"));
            blit_tile(&mut img, &tile, x * 8, y * 8, pal, false);
        }
    }
    Ok(img)
}

fn blit_tile(
    img: &mut RgbaImage,
    tile: &[u8; 64],
    ox: usize,
    oy: usize,
    pal: &Palette,
    transparent_zero: bool,
) {
    for y in 0..8 {
        for x in 0..8 {
            let idx = tile[y * 8 + x];
            let px = if idx == 0 && transparent_zero {
                TRANSPARENT
            } else {
                let (r, g, b) = pal.rgb(idx);
                (r, g, b, 0xFF)
            };
            put(img, ox + x, oy + y, px);
        }
    }
}

fn blit_solid(img: &mut RgbaImage, ox: usize, oy: usize, rgb: (u8, u8, u8)) {
    for y in 0..8 {
        for x in 0..8 {
            put(img, ox + x, oy + y, (rgb.0, rgb.1, rgb.2, 0xFF));
        }
    }
}

fn put(img: &mut RgbaImage, x: usize, y: usize, px: (u8, u8, u8, u8)) {
    if x >= img.width || y >= img.height {
        return;
    }
    let o = (y * img.width + x) * 4;
    img.data[o] = px.0;
    img.data[o + 1] = px.1;
    img.data[o + 2] = px.2;
    img.data[o + 3] = px.3;
}
