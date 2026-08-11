//! 16x16 1bpp Korean glyph rasteriser.
//!
//! The PCE System Card BIOS routine `ex_getfnt` ($E060) returns a glyph
//! as **16 rows × 2 bytes/row, MSB-first** (32 byte total). Our hook
//! replacement for Korean syllables has to emit the *exact* same byte
//! layout, so this module renders a TTF glyph onto a 16×16 canvas and
//! packs it into the same 32-byte format.
//!
//! Layout (`docs/09_korean_display_feasibility.md` § 7):
//!
//! ```text
//! byte 0  = row 0 left  (px 0..7,  MSB = px 0)
//! byte 1  = row 0 right (px 8..15, MSB = px 8)
//! byte 2  = row 1 left
//! ...
//! byte 30 = row 15 left
//! byte 31 = row 15 right
//! ```
//!
//! `bit = 1` means "ink on" (foreground), `bit = 0` means "off"
//! (background). After this hook returns, the original $69CD-$69FE
//! expand loop replicates the same byte into the two 4bpp planes, so
//! the on/off semantics match what the BIOS would have produced for a
//! solid (single-colour) glyph.

use std::fs;
use std::io::BufWriter;
use std::path::Path;

use anyhow::{Context, Result};
use fontdue::{Font, FontSettings};

/// 16×16 single-bit glyph. 32 byte total (2 byte/row × 16 rows, MSB =
/// leftmost pixel).
pub type Glyph16 = [u8; 32];

/// One on/off bit in [`Glyph16`] order — `[row][col]`, both 0..16.
pub type GlyphBitmap = [[bool; 16]; 16];

/// TTF-backed renderer that produces PCE-compatible 32-byte glyphs.
#[derive(Debug, Clone)]
pub struct GlyphRenderer {
    font: Font,
    /// Ordered fallback chain used only when the primary font has no cmap
    /// entry for a character. This prevents fontdue's visible `.notdef`
    /// glyph from being mistaken for real coverage.
    fallback_fonts: Vec<Font>,
    /// fontdue rasterisation size in pixels. For a 16×16 cell this is
    /// usually 16.0; some fonts look better at 14–15 px because of
    /// built-in side-bearings.
    pub size_px: f32,
    /// Coverage threshold for the 1bpp quantisation (0..=255). A pixel
    /// is "on" when the antialiased coverage is `> threshold`.
    pub threshold: u8,
    /// Vertical baseline nudge (positive = move glyph **down** on the
    /// canvas). Useful when a font's natural ascent leaves the syllable
    /// floating in the upper rows.
    pub y_offset: i32,
}

impl GlyphRenderer {
    /// Load a TTF/OTF file and prepare a renderer at `size_px` pixels.
    pub fn from_ttf(path: &Path, size_px: f32) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("read TTF: {}", path.display()))?;
        Self::from_bytes(&bytes, size_px)
    }

    /// Load from in-memory TTF bytes (handy for tests / embedded
    /// fonts).
    pub fn from_bytes(ttf: &[u8], size_px: f32) -> Result<Self> {
        let font = Font::from_bytes(
            ttf,
            FontSettings {
                scale: size_px,
                ..FontSettings::default()
            },
        )
        .map_err(|e| anyhow::anyhow!("fontdue: {e}"))?;
        Ok(Self {
            font,
            fallback_fonts: Vec::new(),
            size_px,
            threshold: 128,
            y_offset: 0,
        })
    }

    /// Append a TTF/OTF fallback used when the primary font has no glyph for
    /// a character.
    pub fn with_fallback_ttf(mut self, path: &Path) -> Result<Self> {
        let bytes =
            fs::read(path).with_context(|| format!("read fallback TTF: {}", path.display()))?;
        self.fallback_fonts.push(load_font(&bytes, self.size_px)?);
        Ok(self)
    }

    /// Return whether the primary font or any configured fallback has a real
    /// cmap entry for `ch`.
    pub fn has_glyph(&self, ch: char) -> bool {
        self.font.has_glyph(ch) || self.fallback_fonts.iter().any(|font| font.has_glyph(ch))
    }

    /// Override the on/off threshold (defaults to 128).
    pub fn with_threshold(mut self, threshold: u8) -> Self {
        self.threshold = threshold;
        self
    }

    /// Override the vertical offset (defaults to 0).
    pub fn with_y_offset(mut self, y: i32) -> Self {
        self.y_offset = y;
        self
    }

    /// Rasterise `ch` onto a 16×16 canvas and return the boolean
    /// bitmap (no packing yet). Useful for tests / debug renders.
    pub fn render_bitmap(&self, ch: char) -> GlyphBitmap {
        let mut canvas = [[false; 16]; 16];
        let font = self.font_for(ch);
        let (metrics, raster) = font.rasterize(ch, self.size_px);

        if metrics.width == 0 || metrics.height == 0 {
            return canvas;
        }

        // Baseline-aware placement (mirrors ../ss_madou/src/font/korean.rs).
        // Without horizontal_line_metrics we fall back to plain centring.
        let (mut y_off, x_off): (i32, i32) =
            if let Some(lm) = font.horizontal_line_metrics(self.size_px) {
                let ascent = lm.ascent as i32;
                let baseline = (16 + ascent) / 2;
                let y = baseline - metrics.ymin - metrics.height as i32;
                let x = (16 - metrics.width as i32) / 2;
                (y, x)
            } else {
                let y = (16 - metrics.height as i32) / 2;
                let x = (16 - metrics.width as i32) / 2;
                (y, x)
            };
        y_off += self.y_offset;

        for row in 0..metrics.height {
            for col in 0..metrics.width {
                let cy = y_off + row as i32;
                let cx = x_off + col as i32;
                if (0..16).contains(&cy) && (0..16).contains(&cx) {
                    let cov = raster[row * metrics.width + col];
                    if cov > self.threshold {
                        canvas[cy as usize][cx as usize] = true;
                    }
                }
            }
        }
        canvas
    }

    /// Rasterise `ch` and pack it into the PCE 32-byte 1bpp format.
    pub fn render(&self, ch: char) -> Glyph16 {
        pack_bitmap(&self.render_bitmap(ch))
    }

    /// Convenience: render a list of syllables in one call. Order is
    /// preserved; duplicates are kept (caller may dedupe).
    pub fn render_many<I: IntoIterator<Item = char>>(&self, chars: I) -> Vec<(char, Glyph16)> {
        chars.into_iter().map(|c| (c, self.render(c))).collect()
    }

    fn font_for(&self, ch: char) -> &Font {
        if self.font.has_glyph(ch) {
            return &self.font;
        }
        self.fallback_fonts
            .iter()
            .find(|font| font.has_glyph(ch))
            .unwrap_or(&self.font)
    }
}

fn load_font(ttf: &[u8], size_px: f32) -> Result<Font> {
    Font::from_bytes(
        ttf,
        FontSettings {
            scale: size_px,
            ..FontSettings::default()
        },
    )
    .map_err(|e| anyhow::anyhow!("fontdue: {e}"))
}

/// Pack a 16×16 boolean bitmap into the PCE 32-byte format. Bit 7 of
/// the first byte in a row maps to pixel column 0; bit 7 of the second
/// byte maps to pixel column 8.
pub fn pack_bitmap(bitmap: &GlyphBitmap) -> Glyph16 {
    let mut out = [0u8; 32];
    for row in 0..16 {
        let mut left = 0u8;
        let mut right = 0u8;
        for col in 0..8 {
            if bitmap[row][col] {
                left |= 0x80 >> col;
            }
            if bitmap[row][col + 8] {
                right |= 0x80 >> col;
            }
        }
        out[row * 2] = left;
        out[row * 2 + 1] = right;
    }
    out
}

/// Reverse of [`pack_bitmap`] — handy for tests / debug renders.
pub fn unpack_glyph(g: &Glyph16) -> GlyphBitmap {
    let mut out = [[false; 16]; 16];
    for row in 0..16 {
        let left = g[row * 2];
        let right = g[row * 2 + 1];
        for col in 0..8 {
            out[row][col] = (left & (0x80 >> col)) != 0;
            out[row][col + 8] = (right & (0x80 >> col)) != 0;
        }
    }
    out
}

/// Render a 32-byte glyph as a 16×16 ASCII grid (`#` = on, `.` = off).
/// Each row is terminated by `\n`; the final newline is included so
/// the output prints flush.
pub fn glyph_to_ascii(g: &Glyph16) -> String {
    let bitmap = unpack_glyph(g);
    let mut out = String::with_capacity(17 * 16);
    for row in &bitmap {
        for cell in row {
            out.push(if *cell { '#' } else { '.' });
        }
        out.push('\n');
    }
    out
}

/// Save a 32-byte glyph as a 16×16 (or scaled) grayscale PNG. Black
/// pixel = on, white pixel = off — matches the convention used by
/// `font-dump` for visual diff.
pub fn glyph_to_png(g: &Glyph16, scale: u32, out_path: &Path) -> Result<()> {
    anyhow::ensure!(scale >= 1, "scale must be >= 1");
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("mkdir parent of {}", out_path.display()))?;
    }
    let bitmap = unpack_glyph(g);
    let w = 16 * scale;
    let h = 16 * scale;
    let mut buf = vec![0xFFu8; (w * h) as usize];
    // 인덱스 row/col 가 bitmap 조회와 buf 좌표 계산 양쪽에 쓰이므로 iterator 변환은 가독성을 떨어뜨린다.
    #[allow(clippy::needless_range_loop)]
    for row in 0..16 {
        for col in 0..16 {
            if bitmap[row][col] {
                for sy in 0..scale {
                    for sx in 0..scale {
                        let y = row as u32 * scale + sy;
                        let x = col as u32 * scale + sx;
                        buf[(y * w + x) as usize] = 0x00;
                    }
                }
            }
        }
    }

    let file =
        fs::File::create(out_path).with_context(|| format!("create {}", out_path.display()))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, w, h);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .with_context(|| format!("png header: {}", out_path.display()))?;
    writer
        .write_image_data(&buf)
        .with_context(|| format!("png data: {}", out_path.display()))?;
    Ok(())
}

#[cfg(test)]
#[path = "korean_glyph_tests.rs"]
mod tests;
