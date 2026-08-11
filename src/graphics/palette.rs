//! PC-Engine VCE (HuC6260) palette handling.
//!
//! ## 9-bit BRG word format
//!
//! Each colour entry in VCE memory is a 9-bit value packed into a 16-bit
//! little-endian word. The bit assignment is **B (low) / R (mid) / G (high)**:
//!
//! ```text
//! word: 0 0 0 0 0 0 0 G G G  R R R  B B B
//! bits:                8 7 6  5 4 3  2 1 0
//! ```
//!
//! Each channel is 0..=7 (3 bits). To map to 8-bit RGB we use
//! `value * 255 / 7` (integer division), matching the convention used by
//! Mednafen and `madou1pcetools/grpdmp_pce`.
//!
//! ## File formats
//!
//! On-disk `.pal` files for Madou Monogatari I are 16 colours per palette
//! stored as little-endian 16-bit words → **32 bytes per 16-colour palette**.
//! Multiple palettes may be concatenated (e.g. `dungeon.pal` is 1024 bytes =
//! 32 palettes).

use std::path::Path;

use anyhow::{Context, Result, bail};

/// One 16-colour palette. Index 0 is conventionally transparent on the VDC,
/// but here we render it as black for visualization.
///
/// `native` keeps the raw 9-bit BRG words for encode-time colour matching
/// (see [`Palette::match_index`]).
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub colors: [(u8, u8, u8); 16],
    pub native: [u16; 16],
}

impl Palette {
    /// A grayscale ramp: index `i` → RGB(`i*16`, `i*16`, `i*16`). Useful as a
    /// fallback when no `.pal` is supplied so the user can still see the
    /// shape of decoded tiles.
    pub fn grayscale() -> Self {
        let mut colors = [(0u8, 0u8, 0u8); 16];
        for (i, c) in colors.iter_mut().enumerate() {
            let v = (i as u8).saturating_mul(16);
            *c = (v, v, v);
        }
        Self {
            colors,
            native: [0; 16],
        }
    }

    /// Look up an RGB triple by 4-bit palette index. Indices `>= 16` saturate
    /// to colour 15 (decoded tiles only ever produce 0..=15 anyway).
    pub fn rgb(&self, index: u8) -> (u8, u8, u8) {
        let i = (index as usize).min(15);
        self.colors[i]
    }

    /// Parse a `.pal` byte slice as 16 little-endian 9-bit BRG words.
    /// Requires exactly 32 bytes.
    pub fn from_pce_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != 32 {
            bail!(
                "palette: expected 32 bytes (16 colours × 2 bytes), got {}",
                bytes.len()
            );
        }
        let mut colors = [(0u8, 0u8, 0u8); 16];
        let mut native = [0u16; 16];
        for i in 0..16 {
            let lo = bytes[i * 2] as u16;
            let hi = bytes[i * 2 + 1] as u16;
            let word = lo | (hi << 8);
            colors[i] = pce_color_to_rgb(word);
            native[i] = word & 0x1FF;
        }
        Ok(Self { colors, native })
    }

    /// Map an 8-bit RGBA pixel to a 4-bit palette index, mirroring
    /// `madou1pcetools` `PcePaletteLine::matchColor` exactly so encoded tiles
    /// are byte-identical to the reference `grpundmp_pce`/`spriteundmp_pce`.
    ///
    /// With `transparency`, a fully-transparent pixel (`a == 0`) is index 0 and
    /// the search skips index 0. The input RGB is quantised to a 9-bit BRG word
    /// and must **exactly** equal a palette entry — no nearest-colour fallback.
    /// Returns `None` if nothing matches (the reference returns -1 / fails).
    pub fn match_index(&self, r: u8, g: u8, b: u8, a: u8, transparency: bool) -> Option<u8> {
        if transparency && a == 0 {
            return Some(0);
        }
        let native = rgb_to_pce_native(r, g, b);
        let start = if transparency { 1 } else { 0 };
        (start..16)
            .find(|&k| self.native[k] == native)
            .map(|k| k as u8)
    }

    /// Read the **first** 16-colour palette from a `.pal` file. Files
    /// containing multiple concatenated palettes (e.g. `dungeon.pal` =
    /// 32 × 32 bytes) just have the rest of the file ignored.
    pub fn from_pal_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let data =
            std::fs::read(path).with_context(|| format!("read palette: {}", path.display()))?;
        if data.len() < 32 {
            bail!(
                "palette {} is {} bytes, need at least 32",
                path.display(),
                data.len()
            );
        }
        Self::from_pce_bytes(&data[..32])
    }
}

/// Convert a 9-bit BRG VCE word to 8-bit RGB.
///
/// Bits 0..=2 = B, 3..=5 = R, 6..=8 = G. Each 3-bit channel maps to 0..=255
/// via `c * 255 / 7`.
pub fn pce_color_to_rgb(word: u16) -> (u8, u8, u8) {
    let b = (word & 0b111) as u32;
    let r = ((word >> 3) & 0b111) as u32;
    let g = ((word >> 6) & 0b111) as u32;
    let rr = (r * 255 / 7) as u8;
    let gg = (g * 255 / 7) as u8;
    let bb = (b * 255 / 7) as u8;
    (rr, gg, bb)
}

/// Quantise an 8-bit channel to a 3-bit VCE level, matching `PceColor::getNative`
/// (`round(c / 255 * 7)`). This is the inverse of [`pce_color_to_rgb`]'s
/// `c * 255 / 7` expansion and round-trips the eight canonical levels.
fn quantize_channel(c: u8) -> u16 {
    ((c as f64 / 255.0 * 7.0).round() as u16).min(7)
}

/// 8-bit RGB → 9-bit BRG native word (`G<<6 | R<<3 | B`), for encode matching.
pub fn rgb_to_pce_native(r: u8, g: u8, b: u8) -> u16 {
    (quantize_channel(g) << 6) | (quantize_channel(r) << 3) | quantize_channel(b)
}

#[cfg(test)]
#[path = "palette_tests.rs"]
mod tests;
