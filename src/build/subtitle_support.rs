//! Support graphics used by the full subtitle choreography.
//!
//! The reference patch replaces a few cutscene sprite overlays with BG tiles so
//! the PCE's 16-sprites-per-scanline limit still leaves room for captions. This
//! module encodes the five authored PNGs directly, sourcing their initial
//! palettes and BATs from the original disc. The ignored reference checkout is
//! therefore an oracle for development, not an input to the production build.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::disc::tracked::TrackedDisc;
use crate::graphics::{
    encode_tilemap_with_free_palettes, palette_lines_from_bytes, palette_lines_to_bytes,
    read_rgba_png,
};

use super::subtitle_patch::{AssembledSubtitles, CATALOG, Cutscene};

const SECTOR: usize = 0x800;
const MAP_BYTES: usize = 0x1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetSpan {
    /// Absolute Arcade-Card byte offset from the start of the scene region.
    pub offset: u32,
    pub size: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceSupportLayout {
    pub preboss_patch0_grp: AssetSpan,
    pub preboss_patch1_grp: AssetSpan,
    pub preboss_patch1_map: AssetSpan,
    pub preboss_patch2_grp: AssetSpan,
    pub preboss_patch2_map: AssetSpan,
    pub preboss_patch3_grp: AssetSpan,
    pub preboss_patch3_map: AssetSpan,
    pub ending_patch0_grp: AssetSpan,
    pub ending_patch0_map: AssetSpan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneBasePatch {
    pub scene_index: usize,
    pub region_offset: usize,
    pub bytes: Vec<u8>,
    pub label: &'static str,
}

#[derive(Debug)]
struct EncodedSupport {
    map: Vec<u8>,
    tiles: Vec<u8>,
}

fn encode_support(
    source_dir: &Path,
    name: &str,
    palette: &mut [crate::graphics::Palette],
    free_palette_lines: &[usize],
    load_addr: usize,
    max_tiles: usize,
) -> Result<EncodedSupport> {
    let path = source_dir.join(format!("{name}.png"));
    let image = read_rgba_png(&path)
        .with_context(|| format!("encode subtitle support PNG: {}", path.display()))?;
    let (map, tiles) = encode_tilemap_with_free_palettes(
        &image,
        palette,
        free_palette_lines,
        load_addr,
        true,
        max_tiles,
    )
    .with_context(|| format!("encode subtitle support asset {name}"))?;
    Ok(EncodedSupport { map, tiles })
}

fn append_asset(
    scene: &mut AssembledSubtitles,
    cutscene: &Cutscene,
    bytes: Vec<u8>,
    label: &str,
) -> Result<AssetSpan> {
    let offset = cutscene.base_len + scene.appended.len();
    let end = offset + bytes.len();
    if end > cutscene.region_capacity() {
        bail!(
            "{label}: support asset ends at {end:#x}, beyond {} capacity {:#x}",
            cutscene.name,
            cutscene.region_capacity()
        );
    }
    let size = u16::try_from(bytes.len())
        .with_context(|| format!("{label}: {} bytes exceed u16 cut-op size", bytes.len()))?;
    scene.appended.extend_from_slice(&bytes);
    Ok(AssetSpan {
        offset: offset as u32,
        size,
    })
}

fn patched_map(base: &[u8], patch: &[u8], x: usize, y: usize, width: usize) -> Result<Vec<u8>> {
    if base.len() != MAP_BYTES {
        bail!("base map is {} bytes, expected {MAP_BYTES}", base.len());
    }
    if !patch.len().is_multiple_of(width * 2) {
        bail!(
            "patch map {} bytes is not row-aligned for width {width}",
            patch.len()
        );
    }
    let height = patch.len() / (width * 2);
    if x + width > 64 || y + height > 32 {
        bail!("patch map rectangle {x},{y} {width}x{height} exceeds 64x32 BAT window");
    }
    let mut out = base.to_vec();
    for row in 0..height {
        let src = row * width * 2;
        let dst = ((y + row) * 64 + x) * 2;
        out[dst..dst + width * 2].copy_from_slice(&patch[src..src + width * 2]);
    }
    Ok(out)
}

/// Encode and append the BG-support assets after the Korean caption blocks,
/// returning the absolute AC offsets used by the typed cut-mod plan.
/// `source_dir` contains the five authored PNGs and is the only external input;
/// initial palettes and tilemaps are always taken from `preboss_base` and
/// `ending_base`.
pub fn attach_support_from_pngs(
    scenes: &mut [AssembledSubtitles; 3],
    preboss_base: &[u8],
    ending_base: &[u8],
    source_dir: &Path,
) -> Result<(ReferenceSupportLayout, Vec<SceneBasePatch>)> {
    if preboss_base.len() < CATALOG[1].base_len || ending_base.len() < CATALOG[2].base_len {
        bail!("cutscene base input is shorter than the catalogued base length");
    }

    let mut preboss_palette0 = palette_lines_from_bytes(&preboss_base[0x1A001..0x1A201])?;
    let p0 = encode_support(
        source_dir,
        "preboss_0",
        &mut preboss_palette0,
        &[3, 4],
        0x7A0,
        0x60,
    )?;
    let p1 = encode_support(
        source_dir,
        "preboss_1",
        &mut preboss_palette0,
        &[5, 6, 7],
        0x7A8,
        0x58,
    )?;

    let mut preboss_palette2 = palette_lines_from_bytes(&preboss_base[0x5BE01..0x5C001])?;
    let p2 = encode_support(
        source_dir,
        "preboss_2",
        &mut preboss_palette2,
        &[3, 4, 5, 6, 7],
        0x780,
        0x80,
    )?;
    let p3 = encode_support(
        source_dir,
        "preboss_3",
        &mut preboss_palette2,
        &[8, 9, 10, 11, 12],
        0x100,
        0x100,
    )?;

    let mut ending_palette = palette_lines_from_bytes(&ending_base[0x31001..0x31201])?;
    let e0 = encode_support(
        source_dir,
        "ending_0",
        &mut ending_palette,
        &[8, 9, 10, 11, 12],
        0x440,
        0xC0,
    )?;

    // Preboss patch 0 is resident in the base map; later variants are appended
    // as complete 0x1000-byte BATs and loaded by the cut-mod choreography.
    let resident_preboss_map = patched_map(&preboss_base[0x0B001..0x0C001], &p0.map, 10, 25, 10)?;

    let p1_map = patched_map(&resident_preboss_map, &p1.map, 10, 25, 10)?;
    let p2_map = patched_map(&preboss_base[0x5F001..0x60001], &p2.map, 10, 24, 23)?;
    let p3_map = patched_map(&preboss_base[0x5F001..0x60001], &p3.map, 9, 20, 24)?;
    let e0_map = patched_map(&ending_base[0x23801..0x24801], &e0.map, 13, 24, 14)?;

    let preboss = &mut scenes[1];
    let preboss_patch0_grp = append_asset(preboss, &CATALOG[1], p0.tiles, "preboss-patch0-grp")?;
    let preboss_patch1_grp = append_asset(preboss, &CATALOG[1], p1.tiles, "preboss-patch1-grp")?;
    let preboss_patch1_map = append_asset(preboss, &CATALOG[1], p1_map, "preboss-patch1-map")?;
    let preboss_patch2_grp = append_asset(preboss, &CATALOG[1], p2.tiles, "preboss-patch2-grp")?;
    let preboss_patch2_map = append_asset(preboss, &CATALOG[1], p2_map, "preboss-patch2-map")?;
    let preboss_patch3_grp = append_asset(preboss, &CATALOG[1], p3.tiles, "preboss-patch3-grp")?;
    let preboss_patch3_map = append_asset(preboss, &CATALOG[1], p3_map, "preboss-patch3-map")?;

    let ending = &mut scenes[2];
    let ending_patch0_grp = append_asset(ending, &CATALOG[2], e0.tiles, "ending-patch0-grp")?;
    let ending_patch0_map = append_asset(ending, &CATALOG[2], e0_map, "ending-patch0-map")?;

    let base_patches = vec![
        SceneBasePatch {
            scene_index: 1,
            region_offset: 0x0B001,
            bytes: resident_preboss_map,
            label: "preboss-support-map0",
        },
        SceneBasePatch {
            scene_index: 1,
            region_offset: 0x1A001,
            bytes: palette_lines_to_bytes(&preboss_palette0)?,
            label: "preboss-support-palette0",
        },
        SceneBasePatch {
            scene_index: 1,
            region_offset: 0x5BE01,
            bytes: palette_lines_to_bytes(&preboss_palette2)?,
            label: "preboss-support-palette2",
        },
        SceneBasePatch {
            scene_index: 2,
            region_offset: 0x31001,
            bytes: palette_lines_to_bytes(&ending_palette)?,
            label: "ending-support-palette0",
        },
    ];

    Ok((
        ReferenceSupportLayout {
            preboss_patch0_grp,
            preboss_patch1_grp,
            preboss_patch1_map,
            preboss_patch2_grp,
            preboss_patch2_map,
            preboss_patch3_grp,
            preboss_patch3_map,
            ending_patch0_grp,
            ending_patch0_map,
        },
        base_patches,
    ))
}

pub fn read_cutscene_base(disc: &TrackedDisc, pregap: u32, cutscene: &Cutscene) -> Result<Vec<u8>> {
    let lba = pregap as usize + cutscene.region_sector;
    let sectors = cutscene.base_len.div_ceil(SECTOR);
    let mut out = Vec::with_capacity(sectors * SECTOR);
    for i in 0..sectors {
        out.extend_from_slice(disc.read_user_data((lba + i) as u32)?);
    }
    out.truncate(cutscene.base_len);
    Ok(out)
}

pub fn inject_scene_base_patches(
    disc: &mut TrackedDisc,
    pregap: u32,
    patches: &[SceneBasePatch],
) -> Result<()> {
    for patch in patches {
        let cutscene = CATALOG
            .get(patch.scene_index)
            .context("support patch scene index")?;
        let stream = (pregap as usize + cutscene.region_sector) * SECTOR + patch.region_offset;
        let lba = stream / SECTOR;
        let within = stream % SECTOR;
        let span = (within + patch.bytes.len()).div_ceil(SECTOR);
        let mut buf = Vec::with_capacity(span * SECTOR);
        for i in 0..span {
            buf.extend_from_slice(disc.read_user_data((lba + i) as u32)?);
        }
        buf[within..within + patch.bytes.len()].copy_from_slice(&patch.bytes);
        disc.write_user_data(lba as u32, &buf, "subtitles")?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "subtitle_support_tests.rs"]
mod tests;
