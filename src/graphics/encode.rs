//! PNG → PC-Engine tile/sprite byte encoders.
//!
//! The inverse of the decoders in [`super::tile`] / [`super::sprite`], mirroring
//! the `madou1pcetools` reference tools (`grpundmp_pce`, `spriteundmp_pce`) so
//! encoded output is byte-identical. Colour matching goes through
//! [`Palette::match_index`], an exact 9-bit match with no nearest fallback.
//!
//! Layout note: both tools walk patterns left-to-right, `patterns_per_row` per
//! row, top-to-bottom, extracting an 8x8 (BG) or 16x16 (sprite) block from the
//! source image at each step.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::palette::{Palette, pce_color_to_rgb, rgb_to_pce_native};
use super::sprite::SPRITE_BYTES;
use super::tile::{BG_TILE_BYTES, decode_bg_tile, encode_bg_tile};

/// A decoded RGBA8 image (row-major, 4 bytes/pixel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

/// Pixel region that an authored fixed-tilemap edit is allowed to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl PixelRect {
    pub fn contains(self, x: usize, y: usize) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

impl RgbaImage {
    /// RGBA of pixel `(x, y)`; out-of-bounds reads as transparent black — the
    /// reference `TGraphic::getPixel` treats the canvas as padded.
    pub fn pixel(&self, x: usize, y: usize) -> (u8, u8, u8, u8) {
        if x >= self.width || y >= self.height {
            return (0, 0, 0, 0);
        }
        let o = (y * self.width + x) * 4;
        (
            self.data[o],
            self.data[o + 1],
            self.data[o + 2],
            self.data[o + 3],
        )
    }

    /// Write as an RGBA8 PNG.
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create dir: {}", parent.display()))?;
        }
        let file = std::fs::File::create(path)
            .with_context(|| format!("create png: {}", path.display()))?;
        let mut enc = png::Encoder::new(
            std::io::BufWriter::new(file),
            self.width as u32,
            self.height as u32,
        );
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .context("png header")?
            .write_image_data(&self.data)
            .context("png data")?;
        Ok(())
    }

    /// A `w x h` sub-image at `(x0, y0)` (out-of-bounds → transparent).
    pub fn crop(&self, x0: usize, y0: usize, w: usize, h: usize) -> RgbaImage {
        let mut data = vec![0u8; w * h * 4];
        for j in 0..h {
            for i in 0..w {
                let (r, g, b, a) = self.pixel(x0 + i, y0 + j);
                let o = (j * w + i) * 4;
                data[o] = r;
                data[o + 1] = g;
                data[o + 2] = b;
                data[o + 3] = a;
            }
        }
        RgbaImage {
            width: w,
            height: h,
            data,
        }
    }

    /// Reduce an opaque RGB master to a smaller exact raster by integrating
    /// every source pixel's covered area. This is deterministic for arbitrary
    /// integer dimensions and avoids the non-uniform crop/stretch path that
    /// invalidated the earlier title candidate.
    pub fn area_reduce_opaque(&self, target_width: usize, target_height: usize) -> Result<Self> {
        if target_width == 0 || target_height == 0 {
            bail!("area reduction target dimensions must be non-zero");
        }
        if self.width < target_width || self.height < target_height {
            bail!(
                "area reduction does not support enlargement: {}x{} -> {target_width}x{target_height}",
                self.width,
                self.height
            );
        }
        if let Some(pixel) = self.data.chunks_exact(4).position(|rgba| rgba[3] != 0xFF) {
            bail!(
                "area reduction requires an opaque master; alpha {} at ({},{})",
                self.data[pixel * 4 + 3],
                pixel % self.width,
                pixel / self.width
            );
        }

        let total_weight = (self.width as u64) * (self.height as u64);
        let mut target = vec![0u8; target_width * target_height * 4];
        for target_y in 0..target_height {
            let y0 = target_y * self.height;
            let y1 = (target_y + 1) * self.height;
            let source_y_start = y0 / target_height;
            let source_y_end = y1.div_ceil(target_height);
            for target_x in 0..target_width {
                let x0 = target_x * self.width;
                let x1 = (target_x + 1) * self.width;
                let source_x_start = x0 / target_width;
                let source_x_end = x1.div_ceil(target_width);
                let mut sums = [0u64; 3];
                for source_y in source_y_start..source_y_end {
                    let weight_y = ((source_y + 1) * target_height).min(y1)
                        - (source_y * target_height).max(y0);
                    for source_x in source_x_start..source_x_end {
                        let weight_x = ((source_x + 1) * target_width).min(x1)
                            - (source_x * target_width).max(x0);
                        let weight = (weight_x as u64) * (weight_y as u64);
                        let source_pixel = (source_y * self.width + source_x) * 4;
                        for (channel, sum) in sums.iter_mut().enumerate() {
                            *sum += u64::from(self.data[source_pixel + channel]) * weight;
                        }
                    }
                }
                let target_pixel = (target_y * target_width + target_x) * 4;
                for (channel, sum) in sums.iter().enumerate() {
                    target[target_pixel + channel] =
                        ((*sum + total_weight / 2) / total_weight) as u8;
                }
                target[target_pixel + 3] = 0xFF;
            }
        }
        Ok(Self {
            width: target_width,
            height: target_height,
            data: target,
        })
    }

    /// Replace one exact rectangle with an equally sized opaque image.
    pub fn replace_rect(&mut self, rect: PixelRect, replacement: &Self) -> Result<()> {
        if replacement.width != rect.width || replacement.height != rect.height {
            bail!(
                "replacement is {}x{}, expected {}x{}",
                replacement.width,
                replacement.height,
                rect.width,
                rect.height
            );
        }
        if rect.x + rect.width > self.width || rect.y + rect.height > self.height {
            bail!(
                "replacement rectangle ({},{}) {}x{} exceeds {}x{} image",
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                self.width,
                self.height
            );
        }
        for y in 0..replacement.height {
            for x in 0..replacement.width {
                let source = (y * replacement.width + x) * 4;
                if replacement.data[source + 3] != 0xFF {
                    bail!(
                        "replacement pixel ({x},{y}) is not opaque: alpha {}",
                        replacement.data[source + 3]
                    );
                }
                let target = ((rect.y + y) * self.width + rect.x + x) * 4;
                self.data[target..target + 4]
                    .copy_from_slice(&replacement.data[source..source + 4]);
            }
        }
        Ok(())
    }
}

/// Read a PNG into RGBA8. Palette / grayscale inputs are expanded; RGB gains a
/// fully-opaque alpha.
pub fn read_rgba_png(path: impl AsRef<Path>) -> Result<RgbaImage> {
    let path = path.as_ref();
    let file =
        std::fs::File::open(path).with_context(|| format!("open png: {}", path.display()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder
        .read_info()
        .with_context(|| format!("png info: {}", path.display()))?;
    let bufsize = reader
        .output_buffer_size()
        .context("png output buffer size")?;
    let mut buf = vec![0u8; bufsize];
    let info = reader.next_frame(&mut buf).context("decode png frame")?;
    let (w, h) = (info.width as usize, info.height as usize);
    if info.bit_depth != png::BitDepth::Eight {
        bail!(
            "png {}: unsupported bit depth {:?}",
            path.display(),
            info.bit_depth
        );
    }
    let src = &buf[..info.buffer_size()];
    let mut data = vec![0u8; w * h * 4];
    match info.color_type {
        png::ColorType::Rgba => data.copy_from_slice(src),
        png::ColorType::Rgb => {
            for i in 0..w * h {
                data[i * 4] = src[i * 3];
                data[i * 4 + 1] = src[i * 3 + 1];
                data[i * 4 + 2] = src[i * 3 + 2];
                data[i * 4 + 3] = 0xFF;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for i in 0..w * h {
                let v = src[i * 2];
                data[i * 4] = v;
                data[i * 4 + 1] = v;
                data[i * 4 + 2] = v;
                data[i * 4 + 3] = src[i * 2 + 1];
            }
        }
        png::ColorType::Grayscale => {
            for i in 0..w * h {
                let v = src[i];
                data[i * 4] = v;
                data[i * 4 + 1] = v;
                data[i * 4 + 2] = v;
                data[i * 4 + 3] = 0xFF;
            }
        }
        other => bail!(
            "png {}: unsupported colour type {:?}",
            path.display(),
            other
        ),
    }
    Ok(RgbaImage {
        width: w,
        height: h,
        data,
    })
}

/// Extract a `cell x cell` block of palette indices at `(ox, oy)`.
fn read_block(
    img: &RgbaImage,
    ox: usize,
    oy: usize,
    cell: usize,
    palette: &Palette,
    transparency: bool,
) -> Result<Vec<u8>> {
    let mut out = vec![0u8; cell * cell];
    for j in 0..cell {
        for i in 0..cell {
            let (r, g, b, a) = img.pixel(ox + i, oy + j);
            out[j * cell + i] = palette
                .match_index(r, g, b, a, transparency)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "pixel ({},{}) rgba ({r},{g},{b},{a}) has no palette match",
                        ox + i,
                        oy + j
                    )
                })?;
        }
    }
    Ok(out)
}

/// Extract an 8x8 block while retaining an original palette index when its
/// colour still matches. PCE palettes often contain duplicate RGB entries;
/// choosing the first matching index would otherwise make a visually
/// identical decode/encode cycle byte-different.
fn read_block_preserving_indices(
    img: &RgbaImage,
    ox: usize,
    oy: usize,
    palette: &Palette,
    original: &[u8; 64],
) -> Result<[u8; 64]> {
    let mut out = [0u8; 64];
    for y in 0..8 {
        for x in 0..8 {
            let (r, g, b, a) = img.pixel(ox + x, oy + y);
            let old = original[y * 8 + x] as usize;
            let native = rgb_to_pce_native(r, g, b);
            out[y * 8 + x] = if a != 0 && palette.native[old] == native {
                old as u8
            } else {
                palette.match_index(r, g, b, a, false).ok_or_else(|| {
                    anyhow::anyhow!(
                        "pixel ({},{}) rgba ({r},{g},{b},{a}) has no palette match",
                        ox + x,
                        oy + y
                    )
                })?
            };
        }
    }
    Ok(out)
}

/// Re-encode a tilemapped image without reallocating BAT entries or tile
/// slots. Unreferenced tile bytes remain untouched. If two cells share one
/// tile but an edit would make their pixels differ, fail instead of silently
/// corrupting the other consumer.
pub fn encode_tilemap_preserving(
    img: &RgbaImage,
    map: &[u8],
    original_tiles: &[u8],
    lines: &[Palette],
    load_addr: usize,
) -> Result<Vec<u8>> {
    encode_tilemap_preserving_impl(img, map, original_tiles, lines, load_addr, None)
}

/// Re-encode a fixed tilemap while allowing colour edits only inside
/// `editable`. Unchanged pixels retain their original palette indices; edited
/// pixels are deterministically mapped to the nearest colour in that BAT
/// cell's existing palette line. Pixels outside the declared rectangle and
/// divergent consumers of a shared tile fail closed.
pub fn encode_tilemap_preserving_edit(
    img: &RgbaImage,
    map: &[u8],
    original_tiles: &[u8],
    lines: &[Palette],
    load_addr: usize,
    editable: PixelRect,
) -> Result<Vec<u8>> {
    encode_tilemap_preserving_impl(img, map, original_tiles, lines, load_addr, Some(editable))
}

/// Re-encode an edited fixed tilemap and allocate divergent tile patterns.
///
/// Existing tile bytes outside `allocation` are immutable. Within the range,
/// a referenced slot is reclaimable only when none of its BAT consumers still
/// needs the original pattern; an unreferenced slot is usable only when its
/// source bytes are all zero. This preserves unreferenced non-zero animation
/// or transition data while allowing a shared background tile to split into
/// newly-authored title tiles.
pub fn encode_tilemap_allocating_edit(
    img: &RgbaImage,
    map: &[u8],
    original_tiles: &[u8],
    lines: &[Palette],
    load_addr: usize,
    editable: PixelRect,
    allocation: Range<usize>,
) -> Result<(Vec<u8>, Vec<u8>)> {
    encode_tilemap_allocating_edit_impl(
        img,
        map,
        original_tiles,
        lines,
        load_addr,
        editable,
        allocation,
        &BTreeMap::new(),
    )
}

/// Re-encode an edited fixed tilemap while forcing selected pixels to exact
/// 4-bit palette indices. Tile allocation and shared-pattern protection are
/// identical to [`encode_tilemap_allocating_edit`].
#[allow(clippy::too_many_arguments)]
pub fn encode_tilemap_allocating_palette_index_edit(
    img: &RgbaImage,
    map: &[u8],
    original_tiles: &[u8],
    lines: &[Palette],
    load_addr: usize,
    editable: PixelRect,
    allocation: Range<usize>,
    palette_index_edits: &BTreeMap<(usize, usize), u8>,
) -> Result<(Vec<u8>, Vec<u8>)> {
    for (&(x, y), &index) in palette_index_edits {
        if !editable.contains(x, y) {
            bail!(
                "fixed tilemap palette-index edit: pixel ({x},{y}) is outside editable rectangle"
            );
        }
        if index >= 16 {
            bail!("fixed tilemap palette-index edit: pixel ({x},{y}) uses invalid index {index}");
        }
    }
    encode_tilemap_allocating_edit_impl(
        img,
        map,
        original_tiles,
        lines,
        load_addr,
        editable,
        allocation,
        palette_index_edits,
    )
}

#[allow(clippy::too_many_arguments)]
fn encode_tilemap_allocating_edit_impl(
    img: &RgbaImage,
    map: &[u8],
    original_tiles: &[u8],
    lines: &[Palette],
    load_addr: usize,
    editable: PixelRect,
    allocation: Range<usize>,
    palette_index_edits: &BTreeMap<(usize, usize), u8>,
) -> Result<(Vec<u8>, Vec<u8>)> {
    const COLS: usize = 64;
    if !map.len().is_multiple_of(2) {
        bail!("fixed tilemap: odd map length {}", map.len());
    }
    if !original_tiles.len().is_multiple_of(BG_TILE_BYTES) {
        bail!(
            "fixed tilemap: tile byte length {} is not a multiple of {}",
            original_tiles.len(),
            BG_TILE_BYTES
        );
    }
    let tile_count = original_tiles.len() / BG_TILE_BYTES;
    if allocation.start >= allocation.end || allocation.end > tile_count {
        bail!(
            "fixed tilemap: invalid allocation range 0x{:X}..0x{:X} for {tile_count} tiles",
            allocation.start,
            allocation.end
        );
    }
    let cells = map.len() / 2;
    let rows = cells.div_ceil(COLS);
    ensure_image_size(img, COLS * 8, rows * 8, "fixed tilemap")?;

    let mut references = vec![0usize; tile_count];
    let mut desired = Vec::with_capacity(cells);
    for cell in 0..cells {
        let entry = u16::from_le_bytes([map[cell * 2], map[cell * 2 + 1]]);
        let palette_index = (entry >> 12) as usize;
        let stored_index = (entry & 0x0FFF) as usize;
        let Some(tile_index) = stored_index.checked_sub(load_addr) else {
            desired.push(None);
            continue;
        };
        if tile_index >= tile_count {
            desired.push(None);
            continue;
        }
        references[tile_index] += 1;
        let palette = lines.get(palette_index).ok_or_else(|| {
            anyhow::anyhow!("fixed tilemap: palette line {palette_index} is unavailable")
        })?;
        let tile_off = tile_index * BG_TILE_BYTES;
        let original = decode_bg_tile(
            original_tiles[tile_off..tile_off + BG_TILE_BYTES]
                .try_into()
                .expect("32-byte tile"),
        );
        let x = (cell % COLS) * 8;
        let y = (cell / COLS) * 8;
        let encoded = encode_bg_tile(&read_block_preserving_edit(
            img,
            x,
            y,
            palette,
            &original,
            editable,
            palette_index_edits,
        )?);
        desired.push(Some((tile_index, encoded)));
    }

    let mut keep_original = vec![false; tile_count];
    for (tile_index, encoded) in desired.iter().flatten() {
        let off = *tile_index * BG_TILE_BYTES;
        if encoded.as_slice() == &original_tiles[off..off + BG_TILE_BYTES] {
            keep_original[*tile_index] = true;
        }
    }

    let mut free = BTreeSet::new();
    for tile_index in allocation.clone() {
        let off = tile_index * BG_TILE_BYTES;
        let source = &original_tiles[off..off + BG_TILE_BYTES];
        let reclaimable_reference = references[tile_index] != 0 && !keep_original[tile_index];
        let verified_empty = references[tile_index] == 0 && source.iter().all(|&byte| byte == 0);
        if reclaimable_reference || verified_empty {
            free.insert(tile_index);
        }
    }

    let mut pattern_slots: BTreeMap<[u8; BG_TILE_BYTES], usize> = BTreeMap::new();
    for tile_index in 0..tile_count {
        if free.contains(&tile_index) {
            continue;
        }
        let off = tile_index * BG_TILE_BYTES;
        let pattern: [u8; BG_TILE_BYTES] = original_tiles[off..off + BG_TILE_BYTES]
            .try_into()
            .expect("32-byte tile");
        pattern_slots.entry(pattern).or_insert(tile_index);
    }

    let mut out_map = map.to_vec();
    let mut out_tiles = original_tiles.to_vec();
    for (cell, item) in desired.into_iter().enumerate() {
        let Some((original_index, pattern)) = item else {
            continue;
        };
        let original_off = original_index * BG_TILE_BYTES;
        if pattern.as_slice() == &original_tiles[original_off..original_off + BG_TILE_BYTES] {
            continue;
        }
        let tile_index = if let Some(&existing) = pattern_slots.get(&pattern) {
            existing
        } else {
            let next = free.pop_first().ok_or_else(|| {
                anyhow::anyhow!(
                    "fixed tilemap: allocation range 0x{:X}..0x{:X} exhausted",
                    allocation.start,
                    allocation.end
                )
            })?;
            let off = next * BG_TILE_BYTES;
            out_tiles[off..off + BG_TILE_BYTES].copy_from_slice(&pattern);
            pattern_slots.insert(pattern, next);
            next
        };
        let stored = tile_index + load_addr;
        if stored > 0x0FFF {
            bail!("fixed tilemap: allocated BAT index 0x{stored:X} exceeds 12 bits");
        }
        let old_entry = u16::from_le_bytes([out_map[cell * 2], out_map[cell * 2 + 1]]);
        let new_entry = (old_entry & 0xF000) | stored as u16;
        out_map[cell * 2..cell * 2 + 2].copy_from_slice(&new_entry.to_le_bytes());
    }

    Ok((out_map, out_tiles))
}

fn encode_tilemap_preserving_impl(
    img: &RgbaImage,
    map: &[u8],
    original_tiles: &[u8],
    lines: &[Palette],
    load_addr: usize,
    editable: Option<PixelRect>,
) -> Result<Vec<u8>> {
    let cols = 64;
    let cells = map.len() / 2;
    let rows = cells.div_ceil(cols);
    ensure_image_size(img, cols * 8, rows * 8, "fixed tilemap")?;
    if !map.len().is_multiple_of(2) {
        bail!("fixed tilemap: odd map length {}", map.len());
    }
    if !original_tiles.len().is_multiple_of(BG_TILE_BYTES) {
        bail!(
            "fixed tilemap: tile byte length {} is not a multiple of {}",
            original_tiles.len(),
            BG_TILE_BYTES
        );
    }

    let mut out = original_tiles.to_vec();
    let mut planned: BTreeMap<usize, [u8; BG_TILE_BYTES]> = BTreeMap::new();
    let palette_index_edits = BTreeMap::new();
    for cell in 0..cells {
        let entry = u16::from_le_bytes([map[cell * 2], map[cell * 2 + 1]]);
        let palette_index = (entry >> 12) as usize;
        let stored_index = (entry & 0x0FFF) as usize;
        let Some(tile_index) = stored_index.checked_sub(load_addr) else {
            continue;
        };
        let tile_off = tile_index * BG_TILE_BYTES;
        if tile_off + BG_TILE_BYTES > original_tiles.len() {
            continue;
        }
        let palette = lines.get(palette_index).ok_or_else(|| {
            anyhow::anyhow!("fixed tilemap: palette line {palette_index} is unavailable")
        })?;
        let original = decode_bg_tile(
            original_tiles[tile_off..tile_off + BG_TILE_BYTES]
                .try_into()
                .expect("32-byte tile"),
        );
        let x = (cell % cols) * 8;
        let y = (cell / cols) * 8;
        let pixels = if let Some(editable) = editable {
            read_block_preserving_edit(
                img,
                x,
                y,
                palette,
                &original,
                editable,
                &palette_index_edits,
            )?
        } else {
            read_block_preserving_indices(img, x, y, palette, &original)?
        };
        let encoded = encode_bg_tile(&pixels);
        if let Some(previous) = planned.insert(tile_index, encoded)
            && previous != encoded
        {
            bail!(
                "fixed tilemap: shared tile 0x{tile_index:X} diverges after edit; tile allocation is required"
            );
        }
    }
    for (tile_index, encoded) in planned {
        let off = tile_index * BG_TILE_BYTES;
        out[off..off + BG_TILE_BYTES].copy_from_slice(&encoded);
    }
    Ok(out)
}

fn read_block_preserving_edit(
    img: &RgbaImage,
    ox: usize,
    oy: usize,
    palette: &Palette,
    original: &[u8; 64],
    editable: PixelRect,
    palette_index_edits: &BTreeMap<(usize, usize), u8>,
) -> Result<[u8; 64]> {
    let mut out = [0u8; 64];
    for y in 0..8 {
        for x in 0..8 {
            let px = ox + x;
            let py = oy + y;
            let (r, g, b, a) = img.pixel(px, py);
            if a != 0xFF {
                bail!("fixed tilemap edit: pixel ({px},{py}) must be opaque, alpha is {a}");
            }
            if let Some(&index) = palette_index_edits.get(&(px, py)) {
                out[y * 8 + x] = index;
                continue;
            }
            let old = original[y * 8 + x] as usize;
            let native = rgb_to_pce_native(r, g, b);
            if palette.native[old] == native {
                out[y * 8 + x] = old as u8;
                continue;
            }
            if !editable.contains(px, py) {
                bail!("fixed tilemap edit: pixel ({px},{py}) changed outside editable rectangle");
            }
            out[y * 8 + x] = nearest_palette_index(palette, r, g, b);
        }
    }
    Ok(out)
}

fn nearest_palette_index(palette: &Palette, r: u8, g: u8, b: u8) -> u8 {
    palette
        .colors
        .iter()
        .enumerate()
        .min_by_key(|(_, color)| {
            let (pr, pg, pb) = **color;
            let dr = i32::from(r) - i32::from(pr);
            let dg = i32::from(g) - i32::from(pg);
            let db = i32::from(b) - i32::from(pb);
            dr * dr + dg * dg + db * db
        })
        .map(|(index, _)| index as u8)
        .expect("a PCE palette always has 16 colours")
}

/// Re-encode the dungeon renderer's 128x96 front-view source while preserving
/// the eight unused tile slots in every 16-pixel-wide strip.
pub fn encode_dungeon_view(
    img: &RgbaImage,
    palette: &Palette,
    original_tiles: &[u8],
) -> Result<Vec<u8>> {
    const WIDTH_TILES: usize = 16;
    const HEIGHT_TILES: usize = 12;
    const STRIP_SLOTS: usize = 32;
    const REQUIRED_TILES: usize = (WIDTH_TILES / 2) * STRIP_SLOTS;

    ensure_image_size(img, WIDTH_TILES * 8, HEIGHT_TILES * 8, "dungeon view")?;
    if original_tiles.len() != REQUIRED_TILES * BG_TILE_BYTES {
        bail!(
            "dungeon view: expected {} tile bytes, got {}",
            REQUIRED_TILES * BG_TILE_BYTES,
            original_tiles.len()
        );
    }

    let mut out = original_tiles.to_vec();
    for y in 0..HEIGHT_TILES {
        for x in 0..WIDTH_TILES {
            let tile_index = (x / 2) * STRIP_SLOTS + y * 2 + (x % 2);
            let off = tile_index * BG_TILE_BYTES;
            let original = decode_bg_tile(
                original_tiles[off..off + BG_TILE_BYTES]
                    .try_into()
                    .expect("32-byte tile"),
            );
            let encoded = encode_bg_tile(&read_block_preserving_indices(
                img,
                x * 8,
                y * 8,
                palette,
                &original,
            )?);
            out[off..off + BG_TILE_BYTES].copy_from_slice(&encoded);
        }
    }
    Ok(out)
}

fn ensure_image_size(img: &RgbaImage, width: usize, height: usize, what: &str) -> Result<()> {
    if img.width != width || img.height != height {
        bail!(
            "{what}: expected {width}x{height} image, got {}x{}",
            img.width,
            img.height
        );
    }
    Ok(())
}

/// Encode `num_patterns` linear 8x8 BG tiles from `img`, `patterns_per_row` per
/// row — the `grpundmp_pce <img> <num_patterns> <out> -r <per_row>` equivalent.
pub fn encode_linear(
    img: &RgbaImage,
    num_patterns: usize,
    patterns_per_row: usize,
    palette: &Palette,
    transparency: bool,
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(num_patterns * BG_TILE_BYTES);
    let (mut x, mut y) = (0usize, 0usize);
    for _ in 0..num_patterns {
        let block = read_block(img, x, y, 8, palette, transparency)?;
        let tile: [u8; 64] = block.try_into().expect("8x8 block");
        out.extend_from_slice(&encode_bg_tile(&tile));
        x += 8;
        if (x / 8) % patterns_per_row == 0 {
            x = 0;
            y += 8;
        }
    }
    Ok(out)
}

/// Encode a 16x16 sprite (row-major 4-bit indices) → 128 bytes — the exact
/// inverse of [`super::sprite::decode_sprite`] and a match for
/// `madou1pcetools` `PceSpritePattern::write`: 4 bitplanes, 16 little-endian
/// words per plane, pixel `i` at word bit `0x8000 >> i`.
pub fn encode_sprite(sprite: &[u8; 256]) -> [u8; SPRITE_BYTES] {
    let mut out = [0u8; SPRITE_BYTES];
    for plane in 0..4u8 {
        let plane_off = plane as usize * 32;
        for y in 0..16 {
            let mut word: u16 = 0;
            for i in 0..16 {
                if (sprite[y * 16 + i] >> plane) & 1 != 0 {
                    word |= 0x8000u16 >> i;
                }
            }
            out[plane_off + 2 * y] = (word & 0xFF) as u8;
            out[plane_off + 2 * y + 1] = (word >> 8) as u8;
        }
    }
    out
}

/// Encode `num_sprites` 16x16 sprites from `img`, `sprites_per_row` per row —
/// the `spriteundmp_pce <img> <out> -n <num> -r <per_row>` equivalent.
pub fn encode_sprites(
    img: &RgbaImage,
    num_sprites: usize,
    sprites_per_row: usize,
    palette: &Palette,
    transparency: bool,
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(num_sprites * SPRITE_BYTES);
    for i in 0..num_sprites {
        let x = (i % sprites_per_row) * 16;
        let y = (i / sprites_per_row) * 16;
        let block = read_block(img, x, y, 16, palette, transparency)?;
        let block: [u8; 256] = block.try_into().expect("16x16 block");
        out.extend_from_slice(&encode_sprite(&block));
    }
    Ok(out)
}

/// Parse up to 16 palette lines (16 colours each) from raw bytes — the layout
/// `PcePalette::read` consumes (16 lines × 32 bytes = 512 bytes). More lines are
/// truncated to 16; fewer are padded with all-black lines.
pub fn palette_lines_from_bytes(data: &[u8]) -> Result<Vec<Palette>> {
    let mut lines = Vec::with_capacity(16);
    for i in 0..16 {
        let off = i * 32;
        if off + 32 <= data.len() {
            lines.push(Palette::from_pce_bytes(&data[off..off + 32])?);
        } else {
            lines.push(Palette::grayscale());
        }
    }
    Ok(lines)
}

/// Read 16 palette lines from a `.pal` file (see [`palette_lines_from_bytes`]).
pub fn read_palette_lines(path: impl AsRef<Path>) -> Result<Vec<Palette>> {
    let path = path.as_ref();
    let data = std::fs::read(path).with_context(|| format!("read palette: {}", path.display()))?;
    palette_lines_from_bytes(&data)
}

/// Encode a tilemapped image (`tilemapper_pce` equivalent, no freepalettes /
/// blacklist): dedup 8x8 BG tiles across the image and emit the BAT tilemap +
/// unique-tile bin. Returns `(map_bytes, tile_bytes)`.
///
/// Each tile is assigned the **first** palette line whose colours all match
/// (via [`Palette::match_index`]); dedup compares palette-relative index grids.
/// Map entries are 2-byte little-endian `(palette << 12) | (index + load_addr)`.
/// Errors if a tile matches no palette line or unique tiles exceed `max_tiles`.
pub fn encode_tilemap(
    img: &RgbaImage,
    lines: &[Palette],
    load_addr: usize,
    transparency: bool,
    max_tiles: usize,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let tw = img.width / 8;
    let th = img.height / 8;
    let mut raw_tiles: Vec<[u8; 64]> = Vec::new();
    let mut map = Vec::with_capacity(tw * th * 2);

    for j in 0..th {
        for i in 0..tw {
            let mut chosen: Option<(usize, [u8; 64])> = None;
            'lines: for (pn, line) in lines.iter().enumerate() {
                let mut grid = [0u8; 64];
                for y in 0..8 {
                    for x in 0..8 {
                        let (r, g, b, a) = img.pixel(i * 8 + x, j * 8 + y);
                        match line.match_index(r, g, b, a, transparency) {
                            Some(v) => grid[y * 8 + x] = v,
                            None => continue 'lines,
                        }
                    }
                }
                chosen = Some((pn, grid));
                break;
            }
            let (pn, grid) =
                chosen.ok_or_else(|| anyhow::anyhow!("tile ({i},{j}) matches no palette line"))?;
            let pat = raw_tiles
                .iter()
                .position(|t| t == &grid)
                .unwrap_or_else(|| {
                    raw_tiles.push(grid);
                    raw_tiles.len() - 1
                });
            let raw = ((pn as u16) << 12) | (((pat + load_addr) as u16) & 0x0FFF);
            map.push((raw & 0xFF) as u8);
            map.push((raw >> 8) as u8);
        }
    }

    if raw_tiles.len() > max_tiles {
        bail!(
            "tile limit exceeded: {} unique tiles > max {}",
            raw_tiles.len(),
            max_tiles
        );
    }

    let mut tiles = Vec::with_capacity(raw_tiles.len() * BG_TILE_BYTES);
    for t in &raw_tiles {
        tiles.extend_from_slice(&encode_bg_tile(t));
    }
    Ok((map, tiles))
}

/// Encode a tilemap while allowing selected palette lines to acquire colours
/// from the source PNG. This is the native equivalent of the reference
/// `tilemapper_pce freepalettes=` path used by the cutscene subtitle support
/// graphics.
///
/// Palette index 0 is never allocated: with `transparency`, fully transparent
/// pixels always map to index 0. Other free indices are claimed from low to
/// high. Tiles are processed row-major, choose the first compatible palette
/// line, and are deduplicated by their 4-bit index grid exactly like the
/// reference tool.
pub fn encode_tilemap_with_free_palettes(
    img: &RgbaImage,
    lines: &mut [Palette],
    free_palette_lines: &[usize],
    load_addr: usize,
    transparency: bool,
    max_tiles: usize,
) -> Result<(Vec<u8>, Vec<u8>)> {
    if img.width == 0
        || img.height == 0
        || !img.width.is_multiple_of(8)
        || !img.height.is_multiple_of(8)
    {
        bail!(
            "tilemap image must have non-zero 8-pixel-aligned dimensions, got {}x{}",
            img.width,
            img.height
        );
    }
    if lines.len() != 16 {
        bail!(
            "dynamic tilemap needs exactly 16 palette lines, got {}",
            lines.len()
        );
    }
    if free_palette_lines.iter().any(|&line| line >= lines.len()) {
        bail!("free palette line is outside 0..{}", lines.len() - 1);
    }

    // true = available. Index zero remains reserved even for a free line.
    let mut available = vec![[false; 16]; lines.len()];
    for &line in free_palette_lines {
        available[line][1..].fill(true);
    }

    let tw = img.width / 8;
    let th = img.height / 8;
    let mut raw_tiles: Vec<[u8; 64]> = Vec::new();
    let mut map = Vec::with_capacity(tw * th * 2);

    for ty in 0..th {
        for tx in 0..tw {
            let ox = tx * 8;
            let oy = ty * 8;
            let mut chosen = None;

            // First try the current palette without changing it. A match that
            // uses an as-yet-free index is unstable and must be rejected.
            for (line_index, line) in lines.iter().enumerate() {
                if let Some(grid) = tile_indices(img, ox, oy, line, transparency)
                    && grid
                        .iter()
                        .all(|&index| !available[line_index][index as usize])
                {
                    chosen = Some((line_index, grid));
                    break;
                }
            }

            if chosen.is_none() {
                // `TColor::operator<` in the reference orders RGBA by
                // r | g<<8 | b<<16 | a<<24. Preserve that order so palette
                // allocation and therefore the emitted bytes are deterministic.
                let mut used = BTreeMap::<u32, (u8, u8, u8, u8)>::new();
                for y in 0..8 {
                    for x in 0..8 {
                        let rgba = img.pixel(ox + x, oy + y);
                        let key = rgba.0 as u32
                            | ((rgba.1 as u32) << 8)
                            | ((rgba.2 as u32) << 16)
                            | ((rgba.3 as u32) << 24);
                        used.insert(key, rgba);
                    }
                }
                if used.len() > 16 {
                    bail!(
                        "tile ({tx},{ty}) uses {} RGBA colours; limit is 16",
                        used.len()
                    );
                }

                'palette: for line_index in 0..lines.len() {
                    let mut needs_insert = Vec::with_capacity(used.len());
                    let mut free_needed = 0usize;
                    for &rgba in used.values() {
                        let matched = lines[line_index]
                            .match_index(rgba.0, rgba.1, rgba.2, rgba.3, transparency)
                            .filter(|&index| !available[line_index][index as usize]);
                        let needs = matched.is_none();
                        needs_insert.push((rgba, needs));
                        free_needed += usize::from(needs);
                    }
                    if available[line_index].iter().filter(|&&free| free).count() < free_needed {
                        continue;
                    }

                    for (rgba, needs) in needs_insert {
                        if !needs {
                            continue;
                        }
                        let index = available[line_index]
                            .iter()
                            .position(|&free| free)
                            .expect("capacity checked");
                        available[line_index][index] = false;
                        let native = rgb_to_pce_native(rgba.0, rgba.1, rgba.2);
                        lines[line_index].native[index] = native;
                        lines[line_index].colors[index] = pce_color_to_rgb(native);
                    }

                    let Some(grid) = tile_indices(img, ox, oy, &lines[line_index], transparency)
                    else {
                        bail!("tile ({tx},{ty}) failed after palette line {line_index} allocation");
                    };
                    chosen = Some((line_index, grid));
                    break 'palette;
                }
            }

            let (palette_index, grid) = chosen.ok_or_else(|| {
                anyhow::anyhow!("tile ({tx},{ty}) fits no allocatable palette line")
            })?;
            let tile_index = raw_tiles
                .iter()
                .position(|tile| tile == &grid)
                .unwrap_or_else(|| {
                    raw_tiles.push(grid);
                    raw_tiles.len() - 1
                });
            let pattern = load_addr + tile_index;
            if pattern > 0x0FFF {
                bail!("tile ({tx},{ty}) pattern {pattern:#x} exceeds the 12-bit BAT field");
            }
            let bat = ((palette_index as u16) << 12) | pattern as u16;
            map.extend_from_slice(&bat.to_le_bytes());
        }
    }

    if raw_tiles.len() > max_tiles {
        bail!(
            "tile limit exceeded: {} unique tiles > max {max_tiles}",
            raw_tiles.len()
        );
    }
    let mut tiles = Vec::with_capacity(raw_tiles.len() * BG_TILE_BYTES);
    for tile in &raw_tiles {
        tiles.extend_from_slice(&encode_bg_tile(tile));
    }
    Ok((map, tiles))
}

fn tile_indices(
    img: &RgbaImage,
    ox: usize,
    oy: usize,
    palette: &Palette,
    transparency: bool,
) -> Option<[u8; 64]> {
    let mut grid = [0u8; 64];
    for y in 0..8 {
        for x in 0..8 {
            let (r, g, b, a) = img.pixel(ox + x, oy + y);
            grid[y * 8 + x] = palette.match_index(r, g, b, a, transparency)?;
        }
    }
    Some(grid)
}

/// Serialize 16 palette lines as the 512-byte VCE palette image consumed by
/// the cutscene loader.
pub fn palette_lines_to_bytes(lines: &[Palette]) -> Result<Vec<u8>> {
    if lines.len() != 16 {
        bail!(
            "palette serialization needs exactly 16 lines, got {}",
            lines.len()
        );
    }
    let mut out = Vec::with_capacity(512);
    for line in lines {
        for &word in &line.native {
            out.extend_from_slice(&(word & 0x01FF).to_le_bytes());
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "encode_tests.rs"]
mod tests;
