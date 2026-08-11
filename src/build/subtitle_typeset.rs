//! Deterministic Korean cutscene-caption typesetting.
//!
//! Source-controlled TSV text and a source-controlled TTF are the production
//! inputs.  The generated 256x32 RGBA strip is an in-memory intermediate that
//! feeds the existing sprite-block encoder; pre-rendered caption PNGs are not a
//! build input.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail, ensure};
use fontdue::layout::{CoordinateSystem, Layout, LayoutSettings, TextStyle};
use fontdue::{Font, FontSettings};

use crate::graphics::RgbaImage;

pub const CAPTION_WIDTH: usize = 256;
pub const CAPTION_HEIGHT: usize = 32;
pub const CAPTION_SAFE_WIDTH: usize = 14 * 16;
pub const CAPTION_MAX_LINES: usize = 2;
const CAPTION_FONT_SIZE_MAX: u8 = 15;
const CAPTION_FONT_SIZE_MIN: u8 = 9;
const CAPTION_OUTLINE: u8 = 0x24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionStatus {
    NeedsReview,
    NeedsHumanReview,
    Complete,
}

impl CaptionStatus {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "needs_review" => Ok(Self::NeedsReview),
            "needs_human_review" => Ok(Self::NeedsHumanReview),
            "complete" => Ok(Self::Complete),
            other => bail!("unsupported caption status {other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionFrame {
    pub frame: usize,
    pub speaker: String,
    pub text: String,
    pub status: CaptionStatus,
}

#[derive(Debug)]
pub struct RenderedCaption {
    pub image: RgbaImage,
    pub lines: Vec<String>,
    pub font_size_px: u8,
}

pub struct CaptionTypesetter {
    font: Font,
}

impl CaptionTypesetter {
    pub fn from_ttf(path: &Path) -> Result<Self> {
        let bytes =
            fs::read(path).with_context(|| format!("read caption font: {}", path.display()))?;
        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|error| anyhow!("load caption font {}: {error}", path.display()))?;
        Ok(Self { font })
    }

    pub fn render(&self, text: &str) -> Result<RenderedCaption> {
        ensure!(!text.is_empty(), "caption text is empty");
        ensure!(
            text == text.trim(),
            "caption has leading or trailing whitespace: {text:?}"
        );
        ensure!(
            !text.chars().any(char::is_control),
            "caption contains a control character: {text:?}"
        );

        let missing = text
            .chars()
            .filter(|ch| !ch.is_whitespace() && !self.font.has_glyph(*ch))
            .collect::<BTreeSet<_>>();
        if !missing.is_empty() {
            let display = missing.iter().collect::<String>();
            bail!("caption font is missing glyph(s): {display}");
        }

        for font_size_px in (CAPTION_FONT_SIZE_MIN..=CAPTION_FONT_SIZE_MAX).rev() {
            let size = f32::from(font_size_px);
            let Some(lines) = self.wrap(text, size)? else {
                continue;
            };
            if let Some(image) = self.render_lines(&lines, size)? {
                return Ok(RenderedCaption {
                    image,
                    lines,
                    font_size_px,
                });
            }
        }

        bail!(
            "caption does not fit {CAPTION_SAFE_WIDTH}x{CAPTION_HEIGHT} at \
             {CAPTION_FONT_SIZE_MIN}..={CAPTION_FONT_SIZE_MAX} px: {text:?}"
        )
    }

    fn wrap(&self, text: &str, size: f32) -> Result<Option<Vec<String>>> {
        if self.outlined_width(text, size)? <= CAPTION_SAFE_WIDTH {
            return Ok(Some(vec![text.to_string()]));
        }

        let mut best: Option<(usize, Vec<String>)> = None;
        for (index, ch) in text.char_indices() {
            if ch != ' ' {
                continue;
            }
            let left = text[..index].trim_end();
            let right = text[index + ch.len_utf8()..].trim_start();
            if left.is_empty() || right.is_empty() {
                continue;
            }
            let left_width = self.outlined_width(left, size)?;
            let right_width = self.outlined_width(right, size)?;
            if left_width <= CAPTION_SAFE_WIDTH && right_width <= CAPTION_SAFE_WIDTH {
                let score = left_width.max(right_width);
                if best.as_ref().is_none_or(|candidate| score < candidate.0) {
                    best = Some((score, vec![left.to_string(), right.to_string()]));
                }
            }
        }
        if let Some((_, lines)) = best {
            return Ok(Some(lines));
        }

        let mut lines = Vec::new();
        let mut current = String::new();
        for ch in text.chars() {
            let mut trial = current.clone();
            trial.push(ch);
            if !current.is_empty() && self.outlined_width(trial.trim(), size)? > CAPTION_SAFE_WIDTH
            {
                let completed = current.trim_end();
                if completed.is_empty() {
                    return Ok(None);
                }
                lines.push(completed.to_string());
                current.clear();
                if ch != ' ' {
                    current.push(ch);
                }
                if lines.len() >= CAPTION_MAX_LINES {
                    return Ok(None);
                }
            } else {
                current.push(ch);
            }
        }
        if !current.trim().is_empty() {
            lines.push(current.trim_start().to_string());
        }
        if lines.is_empty() || lines.len() > CAPTION_MAX_LINES {
            return Ok(None);
        }
        for line in &lines {
            if self.outlined_width(line, size)? > CAPTION_SAFE_WIDTH {
                return Ok(None);
            }
        }
        Ok(Some(lines))
    }

    fn outlined_width(&self, text: &str, size: f32) -> Result<usize> {
        let line = self.raster_line(text, size)?;
        Ok(line.width() + 2)
    }

    fn raster_line(&self, text: &str, size: f32) -> Result<LineRaster> {
        let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
        layout.reset(&LayoutSettings {
            wrap_hard_breaks: false,
            ..LayoutSettings::default()
        });
        layout.append(&[&self.font], &TextStyle::new(text, size, 0));

        let mut pixels = Vec::new();
        let (mut left, mut top) = (i32::MAX, i32::MAX);
        let (mut right, mut bottom) = (i32::MIN, i32::MIN);
        for glyph in layout.glyphs() {
            if glyph.width == 0 || glyph.height == 0 {
                continue;
            }
            let (metrics, bitmap) = self.font.rasterize_config(glyph.key);
            ensure!(
                metrics.width == glyph.width && metrics.height == glyph.height,
                "caption layout/raster metrics disagree for {:?}",
                glyph.parent
            );
            for y in 0..metrics.height {
                for x in 0..metrics.width {
                    let coverage = bitmap[y * metrics.width + x];
                    if coverage == 0 {
                        continue;
                    }
                    let px = glyph.x as i32 + x as i32;
                    let py = glyph.y as i32 + y as i32;
                    left = left.min(px);
                    top = top.min(py);
                    right = right.max(px + 1);
                    bottom = bottom.max(py + 1);
                    pixels.push(InkPixel { px, py, coverage });
                }
            }
        }
        ensure!(
            !pixels.is_empty(),
            "caption rendered no visible pixels: {text:?}"
        );
        Ok(LineRaster {
            pixels,
            left,
            top,
            right,
            bottom,
        })
    }

    fn render_lines(&self, lines: &[String], size: f32) -> Result<Option<RgbaImage>> {
        ensure!(
            !lines.is_empty() && lines.len() <= CAPTION_MAX_LINES,
            "caption must contain one or two lines"
        );
        let line_metrics = self
            .font
            .horizontal_line_metrics(size)
            .context("caption font has no horizontal line metrics")?;
        let line_height = line_metrics.new_line_size.ceil() as i32;
        ensure!(line_height > 0, "caption font has non-positive line height");

        let rasters = lines
            .iter()
            .map(|line| self.raster_line(line, size))
            .collect::<Result<Vec<_>>>()?;
        if rasters
            .iter()
            .any(|line| line.width() + 2 > CAPTION_SAFE_WIDTH)
        {
            return Ok(None);
        }

        let group_top = rasters
            .iter()
            .enumerate()
            .map(|(index, line)| line.top + index as i32 * line_height)
            .min()
            .expect("one or two lines");
        let group_bottom = rasters
            .iter()
            .enumerate()
            .map(|(index, line)| line.bottom + index as i32 * line_height)
            .max()
            .expect("one or two lines");
        let outlined_height = group_bottom - group_top + 2;
        if outlined_height > CAPTION_HEIGHT as i32 {
            return Ok(None);
        }
        let group_y_shift = (CAPTION_HEIGHT as i32 - outlined_height) / 2 - (group_top - 1);

        let mut core = vec![0u8; CAPTION_WIDTH * CAPTION_HEIGHT];
        for (line_index, line) in rasters.iter().enumerate() {
            let outlined_width = line.width() + 2;
            let x_shift = (CAPTION_WIDTH as i32 - outlined_width as i32) / 2 - (line.left - 1);
            let y_shift = group_y_shift + line_index as i32 * line_height;
            for pixel in &line.pixels {
                let x = pixel.px + x_shift;
                let y = pixel.py + y_shift;
                if !(0..CAPTION_WIDTH as i32).contains(&x)
                    || !(0..CAPTION_HEIGHT as i32).contains(&y)
                {
                    return Ok(None);
                }
                let index = y as usize * CAPTION_WIDTH + x as usize;
                core[index] = core[index].max(pixel.coverage);
            }
        }

        let mut luminance = vec![0u8; core.len()];
        for y in 0..CAPTION_HEIGHT {
            for x in 0..CAPTION_WIDTH {
                let index = y * CAPTION_WIDTH + x;
                if core[index] != 0 {
                    luminance[index] = core[index].max(CAPTION_OUTLINE);
                    continue;
                }
                let mut neighbour_ink = false;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let nx = x as i32 + dx;
                        let ny = y as i32 + dy;
                        if (0..CAPTION_WIDTH as i32).contains(&nx)
                            && (0..CAPTION_HEIGHT as i32).contains(&ny)
                            && core[ny as usize * CAPTION_WIDTH + nx as usize] != 0
                        {
                            neighbour_ink = true;
                        }
                    }
                }
                if neighbour_ink {
                    luminance[index] = CAPTION_OUTLINE;
                }
            }
        }

        let mut data = vec![0u8; CAPTION_WIDTH * CAPTION_HEIGHT * 4];
        for (index, value) in luminance.into_iter().enumerate() {
            if value == 0 {
                continue;
            }
            let out = index * 4;
            data[out] = value;
            data[out + 1] = value;
            data[out + 2] = value;
            data[out + 3] = 0xFF;
        }
        Ok(Some(RgbaImage {
            width: CAPTION_WIDTH,
            height: CAPTION_HEIGHT,
            data,
        }))
    }
}

#[derive(Debug)]
struct InkPixel {
    px: i32,
    py: i32,
    coverage: u8,
}

#[derive(Debug)]
struct LineRaster {
    pixels: Vec<InkPixel>,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl LineRaster {
    fn width(&self) -> usize {
        (self.right - self.left) as usize
    }
}

pub fn load_scene_captions(
    translations_dir: &Path,
    scene: &str,
    expected_frames: usize,
) -> Result<Vec<CaptionFrame>> {
    let path = translations_dir.join(format!("{scene}.tsv"));
    let source = fs::read_to_string(&path)
        .with_context(|| format!("read subtitle translations: {}", path.display()))?;
    let mut lines = source.lines();
    let header = lines
        .next()
        .context("subtitle TSV is empty")?
        .trim_end_matches('\r');
    ensure!(
        header == "frame\tspeaker\tkr\tstatus\tnote",
        "{}: unexpected TSV header {header:?}",
        path.display()
    );

    let mut frames = Vec::new();
    for (line_index, raw_line) in lines.enumerate() {
        let line_number = line_index + 2;
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let columns = line.splitn(5, '\t').collect::<Vec<_>>();
        ensure!(
            (4..=5).contains(&columns.len()),
            "{}:{line_number}: expected 4 or 5 TSV columns, got {}",
            path.display(),
            columns.len()
        );
        let frame = columns[0].parse::<usize>().with_context(|| {
            format!(
                "{}:{line_number}: invalid frame {:?}",
                path.display(),
                columns[0]
            )
        })?;
        ensure!(
            frame == frames.len(),
            "{}:{line_number}: expected frame {:02}, got {frame:02}",
            path.display(),
            frames.len()
        );
        ensure!(
            !columns[1].is_empty(),
            "{}:{line_number}: speaker is empty",
            path.display()
        );
        ensure!(
            !columns[2].is_empty(),
            "{}:{line_number}: Korean caption is empty",
            path.display()
        );
        ensure!(
            columns[2] == columns[2].trim(),
            "{}:{line_number}: Korean caption has edge whitespace",
            path.display()
        );
        let status = CaptionStatus::parse(columns[3])
            .with_context(|| format!("{}:{line_number}", path.display()))?;
        frames.push(CaptionFrame {
            frame,
            speaker: columns[1].to_string(),
            text: columns[2].to_string(),
            status,
        });
    }

    ensure!(
        frames.len() == expected_frames,
        "{}: expected {expected_frames} frames, found {}",
        path.display(),
        frames.len()
    );
    Ok(frames)
}

#[cfg(test)]
#[path = "subtitle_typeset_tests.rs"]
mod tests;
