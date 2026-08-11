//! Render a sequence of decoded tiles into an RGBA8 sheet PNG.
//!
//! Tiles are placed left-to-right, then top-to-bottom, on a `cols × rows`
//! grid. Empty cells in the bottom row are filled with index-0 (black/
//! palette colour 0). Optional integer scale enlarges every pixel.

use std::path::Path;

use anyhow::{Context, Result};

use super::palette::Palette;

/// Per-tile size in pixels (before scaling). BG tiles are 8x8, sprites 16x16.
#[derive(Debug, Clone, Copy)]
pub struct SheetLayout {
    pub tile_w: usize,
    pub tile_h: usize,
    pub cols: usize,
    pub scale: usize,
}

impl SheetLayout {
    pub fn for_bg(cols: usize, scale: usize) -> Self {
        Self {
            tile_w: 8,
            tile_h: 8,
            cols: cols.max(1),
            scale: scale.max(1),
        }
    }

    pub fn for_sprite(cols: usize, scale: usize) -> Self {
        Self {
            tile_w: 16,
            tile_h: 16,
            cols: cols.max(1),
            scale: scale.max(1),
        }
    }

    fn rows(&self, n_tiles: usize) -> usize {
        n_tiles.div_ceil(self.cols)
    }

    /// Output image dimensions in pixels (after scaling).
    pub fn output_size(&self, n_tiles: usize) -> (u32, u32) {
        let rows = self.rows(n_tiles);
        (
            (self.cols * self.tile_w * self.scale) as u32,
            (rows * self.tile_h * self.scale) as u32,
        )
    }
}

/// Pack `tiles` (each = `tile_w * tile_h` palette indices) onto a sheet and
/// write the result as an RGBA8 PNG to `output`.
pub fn render_sheet(
    tiles: &[Vec<u8>],
    layout: SheetLayout,
    palette: &Palette,
    output: impl AsRef<Path>,
) -> Result<(u32, u32)> {
    let (w, h) = layout.output_size(tiles.len());
    let pixels = pack_rgba(tiles, layout, palette);

    let path = output.as_ref();
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create dir: {}", parent.display()))?;
    }
    let file =
        std::fs::File::create(path).with_context(|| format!("create png: {}", path.display()))?;
    let bw = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(bw, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().context("write png header")?;
    writer.write_image_data(&pixels).context("write png data")?;
    Ok((w, h))
}

/// Pack tiles into an RGBA8 buffer. Public for tests.
pub fn pack_rgba(tiles: &[Vec<u8>], layout: SheetLayout, palette: &Palette) -> Vec<u8> {
    let (w, h) = layout.output_size(tiles.len());
    let w = w as usize;
    let h = h as usize;
    let mut buf = vec![0u8; w * h * 4];

    let tile_w = layout.tile_w;
    let tile_h = layout.tile_h;
    let scale = layout.scale;
    let cols = layout.cols;
    let stride = w * 4;

    for (idx, tile) in tiles.iter().enumerate() {
        let cx = idx % cols;
        let cy = idx / cols;
        let base_x = cx * tile_w * scale;
        let base_y = cy * tile_h * scale;
        for ty in 0..tile_h {
            for tx in 0..tile_w {
                let pi = ty * tile_w + tx;
                if pi >= tile.len() {
                    continue;
                }
                let (r, g, b) = palette.rgb(tile[pi]);
                for sy in 0..scale {
                    let py = base_y + ty * scale + sy;
                    if py >= h {
                        continue;
                    }
                    for sx in 0..scale {
                        let px = base_x + tx * scale + sx;
                        if px >= w {
                            continue;
                        }
                        let off = py * stride + px * 4;
                        buf[off] = r;
                        buf[off + 1] = g;
                        buf[off + 2] = b;
                        buf[off + 3] = 0xFF;
                    }
                }
            }
        }
    }
    buf
}

#[cfg(test)]
#[path = "sheet_tests.rs"]
mod tests;
