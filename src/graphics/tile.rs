//! PC-Engine BG tile decoder (HuC6270 4bpp pattern format).
//!
//! ## Format
//!
//! Each BG tile is 8x8 pixels at 4 bits-per-pixel (16-color palette index).
//! That is 32 bytes per tile, organised as **bit-plane interleaved pairs**:
//!
//! ```text
//! bytes  0..16   plane-0 / plane-1, two bytes per scanline (line 0 .. 7)
//! bytes 16..32   plane-2 / plane-3, two bytes per scanline (line 0 .. 7)
//! ```
//!
//! For pixel `(x, y)` (`x ∈ 0..8`, leftmost = MSB; `y ∈ 0..8`):
//!
//! ```text
//! bit_in_byte = 7 - x
//! p0 = (bytes[2*y]          >> bit_in_byte) & 1
//! p1 = (bytes[2*y + 1]      >> bit_in_byte) & 1
//! p2 = (bytes[16 + 2*y]     >> bit_in_byte) & 1
//! p3 = (bytes[16 + 2*y + 1] >> bit_in_byte) & 1
//! color_index = (p3 << 3) | (p2 << 2) | (p1 << 1) | p0
//! ```
//!
//! References:
//! - HuC6270 CMOS Video Display Controller Manual (Hudson, 1989).
//! - MAME `huc6270.cpp`, Mednafen `vdc.cpp`.

/// One decoded 8x8 tile, row-major, each pixel is a 4-bit palette index 0..15.
pub type DecodedTile = [u8; 64];

/// Bytes per encoded BG tile (4bpp, 8x8).
pub const BG_TILE_BYTES: usize = 32;

/// Decode one 32-byte BG tile into a flat row-major 8x8 grid of 4-bit indices.
pub fn decode_bg_tile(bytes: &[u8; BG_TILE_BYTES]) -> DecodedTile {
    let mut out = [0u8; 64];
    for y in 0..8 {
        let p0_byte = bytes[2 * y];
        let p1_byte = bytes[2 * y + 1];
        let p2_byte = bytes[16 + 2 * y];
        let p3_byte = bytes[16 + 2 * y + 1];
        for x in 0..8 {
            let shift = 7 - x;
            let p0 = (p0_byte >> shift) & 1;
            let p1 = (p1_byte >> shift) & 1;
            let p2 = (p2_byte >> shift) & 1;
            let p3 = (p3_byte >> shift) & 1;
            out[y * 8 + x] = (p3 << 3) | (p2 << 2) | (p1 << 1) | p0;
        }
    }
    out
}

/// Encode a flat row-major 8x8 grid of 4-bit indices into a 32-byte BG tile —
/// the exact inverse of [`decode_bg_tile`] (bit-plane interleaved pairs, MSB =
/// leftmost pixel). Matches `madou1pcetools` `PcePattern::write`.
pub fn encode_bg_tile(tile: &DecodedTile) -> [u8; BG_TILE_BYTES] {
    let mut out = [0u8; BG_TILE_BYTES];
    for y in 0..8 {
        for x in 0..8 {
            let idx = tile[y * 8 + x] & 0x0F;
            let mask = 0x80u8 >> x;
            if idx & 0x01 != 0 {
                out[2 * y] |= mask;
            }
            if idx & 0x02 != 0 {
                out[2 * y + 1] |= mask;
            }
            if idx & 0x04 != 0 {
                out[16 + 2 * y] |= mask;
            }
            if idx & 0x08 != 0 {
                out[16 + 2 * y + 1] |= mask;
            }
        }
    }
    out
}

/// Decode many tiles. Trailing bytes shorter than [`BG_TILE_BYTES`] are
/// silently ignored — callers may want to validate length up front.
pub fn decode_bg_tiles(bytes: &[u8]) -> Vec<DecodedTile> {
    let count = bytes.len() / BG_TILE_BYTES;
    let mut tiles = Vec::with_capacity(count);
    for i in 0..count {
        let start = i * BG_TILE_BYTES;
        let chunk: &[u8; BG_TILE_BYTES] = bytes[start..start + BG_TILE_BYTES]
            .try_into()
            .expect("32 bytes");
        tiles.push(decode_bg_tile(chunk));
    }
    tiles
}

#[cfg(test)]
#[path = "tile_tests.rs"]
mod tests;
