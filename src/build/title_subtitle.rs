//! Deterministic Korean typesetting for the title plaque.
//!
//! The generated title master supplies the metalwork and plaque, but its tiny
//! subtitle does not survive the 320x160 hardware reduction cleanly. The Rust
//! build clears only the plaque interior and draws a palette-exact Hangul
//! layer. The existing title-overlay stage then derives the matching
//! high-priority sprites from these same yellow BG pixels.

use anyhow::{Result, anyhow, ensure};
use fontdue::layout::{CoordinateSystem, Layout, LayoutSettings, TextStyle};
use fontdue::{Font, FontSettings};

use crate::graphics::{PixelRect, RgbaImage};

const TITLE_SUBTITLE: &str = "불꽃의 꼬마 졸업생";
const TITLE_SUBTITLE_FONT: &[u8] = include_bytes!("../../assets/fonts/Galmuri9.ttf");
const TITLE_SUBTITLE_FONT_SIZE_PX: u8 = 10;
const TITLE_SUBTITLE_COVERAGE_THRESHOLD: u8 = 64;
const PLAQUE_BACKGROUND: [u8; 4] = [36, 36, 72, 255];
const TEXT_SHADOW: [u8; 4] = [72, 72, 0, 255];
const TEXT_OUTLINE: [u8; 4] = [255, 255, 0, 255];
const TEXT_FILL: [u8; 4] = [182, 182, 0, 255];

const PLAQUE_TEXT_RECT: PixelRect = PixelRect {
    x: 108,
    y: 97,
    width: 108,
    height: 13,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TitleSubtitleOverlay {
    pub font_size_px: u8,
    pub fill_pixels: usize,
    pub outline_pixels: usize,
    pub shadow_pixels: usize,
}

struct TextRaster {
    pixels: Vec<(i32, i32)>,
    left: i32,
    top: i32,
    width: usize,
    height: usize,
}

pub fn overlay_title_subtitle(image: &mut RgbaImage) -> Result<TitleSubtitleOverlay> {
    ensure!(
        PLAQUE_TEXT_RECT.x + PLAQUE_TEXT_RECT.width <= image.width
            && PLAQUE_TEXT_RECT.y + PLAQUE_TEXT_RECT.height <= image.height,
        "title plaque text rectangle exceeds {}x{} image",
        image.width,
        image.height
    );

    let font = Font::from_bytes(TITLE_SUBTITLE_FONT, FontSettings::default())
        .map_err(|error| anyhow!("load title subtitle font: {error}"))?;
    for character in TITLE_SUBTITLE
        .chars()
        .filter(|character| !character.is_whitespace())
    {
        ensure!(
            font.has_glyph(character),
            "title subtitle font is missing {character:?}"
        );
    }

    let raster = rasterize_text(&font, f32::from(TITLE_SUBTITLE_FONT_SIZE_PX))?;
    ensure!(
        raster.width + 3 <= PLAQUE_TEXT_RECT.width && raster.height + 3 <= PLAQUE_TEXT_RECT.height,
        "10px Galmuri9 title subtitle is {}x{} and does not fit the {}x{} plaque",
        raster.width + 3,
        raster.height + 3,
        PLAQUE_TEXT_RECT.width,
        PLAQUE_TEXT_RECT.height
    );

    fill_rect(image, PLAQUE_TEXT_RECT, PLAQUE_BACKGROUND);
    let core_left = PLAQUE_TEXT_RECT.x + (PLAQUE_TEXT_RECT.width - raster.width) / 2;
    let core_top = PLAQUE_TEXT_RECT.y + (PLAQUE_TEXT_RECT.height - raster.height) / 2;
    let mut core = vec![false; PLAQUE_TEXT_RECT.width * PLAQUE_TEXT_RECT.height];
    for &(pixel_x, pixel_y) in &raster.pixels {
        let x = core_left + usize::try_from(pixel_x - raster.left)?;
        let y = core_top + usize::try_from(pixel_y - raster.top)?;
        let local_x = x - PLAQUE_TEXT_RECT.x;
        let local_y = y - PLAQUE_TEXT_RECT.y;
        core[local_y * PLAQUE_TEXT_RECT.width + local_x] = true;
    }

    let mut outline = vec![false; PLAQUE_TEXT_RECT.width * PLAQUE_TEXT_RECT.height];
    for y in 0..PLAQUE_TEXT_RECT.height {
        for x in 0..PLAQUE_TEXT_RECT.width {
            if !core[y * PLAQUE_TEXT_RECT.width + x] {
                continue;
            }
            for near_y in y.saturating_sub(1)..=(y + 1).min(PLAQUE_TEXT_RECT.height - 1) {
                for near_x in x.saturating_sub(1)..=(x + 1).min(PLAQUE_TEXT_RECT.width - 1) {
                    if core[near_y * PLAQUE_TEXT_RECT.width + near_x] {
                        continue;
                    }
                    outline[near_y * PLAQUE_TEXT_RECT.width + near_x] = true;
                }
            }
        }
    }

    let mut shadow = vec![false; PLAQUE_TEXT_RECT.width * PLAQUE_TEXT_RECT.height];
    for y in 0..PLAQUE_TEXT_RECT.height - 1 {
        for x in 0..PLAQUE_TEXT_RECT.width - 1 {
            let source = y * PLAQUE_TEXT_RECT.width + x;
            let target = (y + 1) * PLAQUE_TEXT_RECT.width + x + 1;
            if (core[source] || outline[source]) && !core[target] && !outline[target] {
                shadow[target] = true;
            }
        }
    }

    let mut shadow_pixels = 0;
    let mut outline_pixels = 0;
    let mut fill_pixels = 0;
    for y in 0..PLAQUE_TEXT_RECT.height {
        for x in 0..PLAQUE_TEXT_RECT.width {
            let index = y * PLAQUE_TEXT_RECT.width + x;
            let target_x = PLAQUE_TEXT_RECT.x + x;
            let target_y = PLAQUE_TEXT_RECT.y + y;
            if shadow[index] {
                set_pixel(image, target_x, target_y, TEXT_SHADOW);
                shadow_pixels += 1;
            }
            if outline[index] {
                set_pixel(image, target_x, target_y, TEXT_OUTLINE);
                outline_pixels += 1;
            }
            if core[index] {
                set_pixel(image, target_x, target_y, TEXT_FILL);
                fill_pixels += 1;
            }
        }
    }
    ensure!(fill_pixels > 0, "title subtitle rendered no fill pixels");
    ensure!(
        outline_pixels > 0,
        "title subtitle rendered no outline pixels"
    );
    ensure!(
        shadow_pixels > 0,
        "title subtitle rendered no shadow pixels"
    );

    Ok(TitleSubtitleOverlay {
        font_size_px: TITLE_SUBTITLE_FONT_SIZE_PX,
        fill_pixels,
        outline_pixels,
        shadow_pixels,
    })
}

fn rasterize_text(font: &Font, size: f32) -> Result<TextRaster> {
    let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.reset(&LayoutSettings {
        wrap_hard_breaks: false,
        ..LayoutSettings::default()
    });
    layout.append(&[font], &TextStyle::new(TITLE_SUBTITLE, size, 0));

    let mut pixels = Vec::new();
    let (mut left, mut top) = (i32::MAX, i32::MAX);
    let (mut right, mut bottom) = (i32::MIN, i32::MIN);
    for glyph in layout.glyphs() {
        if glyph.width == 0 || glyph.height == 0 {
            continue;
        }
        let (metrics, bitmap) = font.rasterize_config(glyph.key);
        ensure!(
            metrics.width == glyph.width && metrics.height == glyph.height,
            "title subtitle layout and raster metrics disagree"
        );
        for y in 0..metrics.height {
            for x in 0..metrics.width {
                if bitmap[y * metrics.width + x] < TITLE_SUBTITLE_COVERAGE_THRESHOLD {
                    continue;
                }
                let pixel_x = glyph.x as i32 + x as i32;
                let pixel_y = glyph.y as i32 + y as i32;
                left = left.min(pixel_x);
                top = top.min(pixel_y);
                right = right.max(pixel_x + 1);
                bottom = bottom.max(pixel_y + 1);
                pixels.push((pixel_x, pixel_y));
            }
        }
    }
    ensure!(!pixels.is_empty(), "title subtitle raster is empty");
    Ok(TextRaster {
        pixels,
        left,
        top,
        width: usize::try_from(right - left)?,
        height: usize::try_from(bottom - top)?,
    })
}

fn fill_rect(image: &mut RgbaImage, rect: PixelRect, rgba: [u8; 4]) {
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            set_pixel(image, x, y, rgba);
        }
    }
}

fn set_pixel(image: &mut RgbaImage, x: usize, y: usize, rgba: [u8; 4]) {
    let offset = (y * image.width + x) * 4;
    image.data[offset..offset + 4].copy_from_slice(&rgba);
}

#[cfg(test)]
fn tuple(rgba: [u8; 4]) -> (u8, u8, u8, u8) {
    (rgba[0], rgba[1], rgba[2], rgba[3])
}

#[cfg(test)]
#[path = "title_subtitle_tests.rs"]
mod tests;
