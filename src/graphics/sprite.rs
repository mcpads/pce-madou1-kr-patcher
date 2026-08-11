//! PC-Engine sprite tile decoder (HuC6270 16x16 4bpp pattern).
//!
//! ## Format
//!
//! One sprite cell is 16x16 pixels at 4 bits-per-pixel = **128 bytes**.
//! Storage is plane-major, two bytes per scanline (because each scanline is
//! 16 px wide → 2 bytes per plane per line):
//!
//! ```text
//! bytes  0..32   plane 0, 16 lines × 2 bytes (line 0 hi byte first? — see below)
//! bytes 32..64   plane 1, 16 lines × 2 bytes
//! bytes 64..96   plane 2, 16 lines × 2 bytes
//! bytes 96..128  plane 3, 16 lines × 2 bytes
//! ```
//!
//! Within a 16-pixel scanline the encoding is **two bytes per line**, packed
//! as a big-endian 16-bit word. Reference (`PceSpritePattern.cpp`) reads each
//! line via `readu16le()` and tests bit 15 (MSB) for pixel 0; bit 15 of the
//! 16-bit word lives in **the high byte = on-disc offset `2*y + 1`**, which
//! therefore covers the **left half** (pixels 0..=7). The low byte at
//! offset `2*y` covers the **right half** (pixels 8..=15).
//!
//! Note: the VDC actually treats sprites as 16 colour-bit-planes per line in
//! VRAM; here we pack/unpack assuming the on-disc layout dumped by
//! `madou1pcetools/spritedmp_pce`. That tool was the cross-reference used to
//! validate this routine, but for the moment **the Korean-patch pipeline only
//! depends on BG tile decoding** (fonts and most logos are 8x8 patterns).

/// One decoded sprite, row-major, each pixel is a 4-bit palette index 0..15.
pub type DecodedSprite = [u8; 256];

/// Bytes per encoded sprite (4bpp, 16x16).
pub const SPRITE_BYTES: usize = 128;

/// Decode one 128-byte sprite into a flat row-major 16x16 grid of 4-bit
/// indices.
pub fn decode_sprite(bytes: &[u8; SPRITE_BYTES]) -> DecodedSprite {
    let mut out = [0u8; 256];
    for plane in 0..4u8 {
        let plane_off = plane as usize * 32;
        for y in 0..16 {
            // Reference reads `u16le` then uses bit `15-k` for pixel k. In
            // little-endian byte order, the high byte of that word lives at
            // offset 2*y + 1 and contributes pixels 0..=7 (left half); the
            // low byte at 2*y contributes pixels 8..=15 (right half).
            let left_byte = bytes[plane_off + 2 * y + 1];
            let right_byte = bytes[plane_off + 2 * y];
            for x in 0..8 {
                let shift = 7 - x;
                let lbit = (left_byte >> shift) & 1;
                let rbit = (right_byte >> shift) & 1;
                out[y * 16 + x] |= lbit << plane;
                out[y * 16 + (8 + x)] |= rbit << plane;
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "sprite_tests.rs"]
mod tests;
