//! Production cutscene stage: ending credits plus all Korean subtitles.
//!
//! This is the sole owner of the cutscene-player base writes. It composes the
//! fixed credits replacement, native subtitle driver, scene tables, cut-mods,
//! BG-support assets, and Arcade-Card blobs before the caller finalizes the
//! disc. No reference-patch executable or generated binary is a build input.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};

use crate::disc::catalog::BASE_FILES;
use crate::disc::tracked::TrackedDisc;
use crate::graphics::{encode_sprite_block, spriteblock_scanline_peak};

use super::asm_patch::{BinaryPatch, apply_patches};
use super::credits_patch::{CreditsPatchResult, plan_credits_patch};
use super::font_patch::DUNGEON_STAGE_LABEL;
use super::subtitle_asm::{build_driver, scene_table_patches};
use super::subtitle_patch::{
    AssembledSubtitles, CATALOG, Cutscene, assemble_subtitles, inject_subtitles, load_size_patch,
};
use super::subtitle_plan::{build_full_cutmods, build_title_overlay_cutmods};
use super::subtitle_support::{
    attach_support_from_pngs, inject_scene_base_patches, read_cutscene_base,
};
use super::subtitle_typeset::{CaptionTypesetter, load_scene_captions};
use super::title_overlay::{TitleOverlayAsset, TitleOverlayScript, title_overlay_intro_patches};

const MAX_CAPTION_SPRITES_PER_SCANLINE: usize = 14;
const CUTSCENE_STAGE_LABEL: &str = "cutscene";

#[derive(Debug, Clone)]
pub struct CutscenePatchOptions {
    pub caption_translations_dir: PathBuf,
    pub caption_font_path: PathBuf,
    pub support_dir: PathBuf,
    pub credits_source: Option<PathBuf>,
    pub subtitles: bool,
    pub title_overlay: Option<TitleOverlayAsset>,
    pub verbose: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleSceneResult {
    pub name: &'static str,
    pub frames: usize,
    pub appended_bytes: usize,
    pub max_caption_sprites_per_scanline: usize,
    pub min_font_size_px: u8,
    pub max_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitlePatchResult {
    pub scenes: Vec<SubtitleSceneResult>,
    pub total_frames: usize,
    pub cutmod_count: usize,
    pub bank0_fragment_bytes: usize,
    pub bank8_fragment_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutscenePatchResult {
    pub credits: Option<CreditsPatchResult>,
    pub subtitles: Option<SubtitlePatchResult>,
    pub title_overlay: Option<TitleOverlayPatchResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleOverlayPatchResult {
    pub sprites: u8,
    pub pattern_bytes: usize,
    pub arcade_card_offset: u32,
}

/// Apply credits, cutscene subtitles, and/or the title's runtime subtitle
/// overlay. Passing all three disabled is accepted as a no-op.
pub fn apply_cutscene_patch(
    disc: &mut TrackedDisc,
    pregap: u32,
    options: &CutscenePatchOptions,
) -> Result<CutscenePatchResult> {
    let intro_original = read_base_file(disc, pregap, "intro_21.bin")?;
    let (credits_patch, credits_result) = match &options.credits_source {
        Some(path) => {
            let (patch, result) = plan_credits_patch(&intro_original, path)?;
            (Some(patch), Some(result))
        }
        None => (None, None),
    };

    if !options.subtitles {
        let mut intro_group = Vec::new();
        if let Some(patch) = credits_patch {
            intro_group.push(patch);
        }
        let title_overlay = if let Some(asset) = &options.title_overlay {
            let source_offset = u32::try_from(CATALOG[0].base_len)?;
            let script = title_overlay_script(asset, source_offset)?;
            let built = build_title_overlay_cutmods(script)?;
            intro_group.extend(built.patches);
            intro_group.extend(title_overlay_intro_patches(asset));
            Some(TitleOverlayPatchResult {
                sprites: asset.sprite_count,
                pattern_bytes: asset.patterns.len(),
                arcade_card_offset: source_offset,
            })
        } else {
            None
        };
        if !intro_group.is_empty() {
            patch_base_file(
                disc,
                pregap,
                "intro_21.bin",
                &[intro_group],
                CUTSCENE_STAGE_LABEL,
            )?;
        }
        if let Some(asset) = &options.title_overlay {
            patch_base_file(
                disc,
                pregap,
                "boot2_1121.bin",
                &[vec![load_size_patch(&CATALOG[0], asset.patterns.len())?]],
                CUTSCENE_STAGE_LABEL,
            )?;
            inject_subtitles(disc, pregap, &CATALOG[0], &asset.patterns)?;
        }
        return Ok(CutscenePatchResult {
            credits: credits_result,
            subtitles: None,
            title_overlay,
        });
    }

    let typesetter = CaptionTypesetter::from_ttf(&options.caption_font_path)?;
    let mut scene_results = Vec::with_capacity(CATALOG.len());
    let mut assembled = Vec::with_capacity(CATALOG.len());
    for cutscene in CATALOG {
        let (scene, result) =
            assemble_scene(cutscene, &options.caption_translations_dir, &typesetter)?;
        if options.verbose {
            println!(
                "subtitle {}: {} frame(s), {} bytes, scanline peak {}/{}, min font {}px, max {} line(s)",
                result.name,
                result.frames,
                result.appended_bytes,
                result.max_caption_sprites_per_scanline,
                MAX_CAPTION_SPRITES_PER_SCANLINE,
                result.min_font_size_px,
                result.max_lines,
            );
        }
        assembled.push(scene);
        scene_results.push(result);
    }
    let mut scenes: [AssembledSubtitles; 3] = assembled
        .try_into()
        .map_err(|_| anyhow!("subtitle catalog must contain exactly three scenes"))?;

    // The support encoder self-sources scene palettes and BATs, then consumes
    // only the five authored PNGs supplied with the external asset bundle.
    let preboss_base = read_cutscene_base(disc, pregap, &CATALOG[1])?;
    let ending_base = read_cutscene_base(disc, pregap, &CATALOG[2])?;
    let (support, base_patches) = attach_support_from_pngs(
        &mut scenes,
        &preboss_base,
        &ending_base,
        &options.support_dir,
    )?;

    let (title_overlay_script, title_overlay_result) = if let Some(asset) = &options.title_overlay {
        let source_offset = u32::try_from(CATALOG[0].base_len + scenes[0].appended.len())?;
        let script = title_overlay_script(asset, source_offset)?;
        scenes[0].appended.extend_from_slice(&asset.patterns);
        (
            Some(script),
            Some(TitleOverlayPatchResult {
                sprites: asset.sprite_count,
                pattern_bytes: asset.patterns.len(),
                arcade_card_offset: source_offset,
            }),
        )
    } else {
        (None, None)
    };

    let driver = build_driver()?;
    let scene_patches = scene_table_patches(&scenes)?;
    let full = build_full_cutmods(
        driver.block.range().1,
        &support,
        title_overlay_script,
        &intro_original,
    )?;

    // Driver + cut-mods and credits are disjoint, but the per-frame scene
    // tables intentionally overwrite placeholders in the loader block, so
    // they are applied as a second validated group.
    let mut intro_group = vec![driver.block, driver.loader_block];
    intro_group.extend(driver.hooks);
    intro_group.extend(full.patches);
    if let Some(asset) = &options.title_overlay {
        intro_group.extend(title_overlay_intro_patches(asset));
    }
    if let Some(patch) = credits_patch {
        intro_group.push(patch);
    }
    patch_base_file(
        disc,
        pregap,
        "intro_21.bin",
        &[intro_group, scene_patches],
        CUTSCENE_STAGE_LABEL,
    )?;

    patch_base_file(
        disc,
        pregap,
        "boot2_1121.bin",
        &[vec![load_size_patch(
            &CATALOG[0],
            scenes[0].appended.len(),
        )?]],
        CUTSCENE_STAGE_LABEL,
    )?;
    patch_base_file(
        disc,
        pregap,
        "dungeon_12B1.bin",
        &[vec![
            load_size_patch(&CATALOG[1], scenes[1].appended.len())?,
            load_size_patch(&CATALOG[2], scenes[2].appended.len())?,
        ]],
        // Text/font already own the whole dungeon image. Reusing their label
        // makes this one composed writer instead of a false sector conflict.
        DUNGEON_STAGE_LABEL,
    )?;

    inject_scene_base_patches(disc, pregap, &base_patches)?;
    for (cutscene, scene) in CATALOG.iter().zip(&scenes) {
        inject_subtitles(disc, pregap, cutscene, &scene.appended)?;
    }

    let total_frames = scene_results.iter().map(|scene| scene.frames).sum();
    Ok(CutscenePatchResult {
        credits: credits_result,
        subtitles: Some(SubtitlePatchResult {
            scenes: scene_results,
            total_frames,
            cutmod_count: full.cutmod_count,
            bank0_fragment_bytes: full.bank0_fragment_bytes,
            bank8_fragment_bytes: full.bank8_fragment_bytes,
        }),
        title_overlay: title_overlay_result,
    })
}

fn title_overlay_script(
    asset: &TitleOverlayAsset,
    source_offset: u32,
) -> Result<TitleOverlayScript> {
    if source_offset > 0x00FF_FFFF {
        anyhow::bail!("title overlay Arcade-Card offset {source_offset:#x} exceeds 24 bits");
    }
    let pattern_bytes = u16::try_from(asset.patterns.len())
        .context("title overlay pattern data exceeds one cut_acToVram transfer")?;
    Ok(TitleOverlayScript {
        source_offset,
        pattern_bytes,
    })
}

fn assemble_scene(
    cutscene: &Cutscene,
    translations_dir: &Path,
    typesetter: &CaptionTypesetter,
) -> Result<(AssembledSubtitles, SubtitleSceneResult)> {
    let captions = load_scene_captions(translations_dir, cutscene.name, cutscene.frame_count)?;
    let mut blocks = Vec::with_capacity(cutscene.frame_count);
    let mut max_peak = 0usize;
    let mut min_font_size_px = u8::MAX;
    let mut max_lines = 0usize;
    for caption in captions {
        let rendered = typesetter.render(&caption.text).with_context(|| {
            format!(
                "typeset subtitle {}/{}: {:?}",
                cutscene.name, caption.frame, caption.text
            )
        })?;
        let block = encode_sprite_block(&rendered.image, 0, cutscene.frame_y_off(caption.frame));
        let peak = spriteblock_scanline_peak(&block)?;
        if peak > MAX_CAPTION_SPRITES_PER_SCANLINE {
            anyhow::bail!(
                "{}/{}: {peak} caption sprites share one scanline; limit is {}",
                cutscene.name,
                caption.frame,
                MAX_CAPTION_SPRITES_PER_SCANLINE
            );
        }
        max_peak = max_peak.max(peak);
        min_font_size_px = min_font_size_px.min(rendered.font_size_px);
        max_lines = max_lines.max(rendered.lines.len());
        blocks.push(block);
    }
    let assembled = assemble_subtitles(cutscene.base_len, cutscene.region_capacity(), &blocks)?;
    let result = SubtitleSceneResult {
        name: cutscene.name,
        frames: assembled.frames.len(),
        appended_bytes: assembled.appended.len(),
        max_caption_sprites_per_scanline: max_peak,
        min_font_size_px,
        max_lines,
    };
    Ok((assembled, result))
}

fn read_base_file(disc: &TrackedDisc, pregap: u32, name: &str) -> Result<Vec<u8>> {
    let base = BASE_FILES
        .iter()
        .find(|file| file.name == name)
        .with_context(|| format!("unknown base file {name}"))?;
    let lba = pregap + base.lba;
    let mut bytes = Vec::with_capacity(base.size() as usize);
    for sector in 0..base.sectors {
        bytes.extend_from_slice(
            disc.read_user_data(lba + sector)
                .map_err(|error| anyhow!("read {name} LBA {}: {error}", lba + sector))?,
        );
    }
    Ok(bytes)
}

fn patch_base_file(
    disc: &mut TrackedDisc,
    pregap: u32,
    name: &str,
    groups: &[Vec<BinaryPatch>],
    label: &str,
) -> Result<()> {
    let base = BASE_FILES
        .iter()
        .find(|file| file.name == name)
        .with_context(|| format!("unknown base file {name}"))?;
    let mut bytes = read_base_file(disc, pregap, name)?;
    for group in groups {
        apply_patches(&mut bytes, group).with_context(|| format!("patch {name}"))?;
    }
    disc.write_user_data(pregap + base.lba, &bytes, label)
        .map_err(|error| anyhow!("write {name}: {error}"))?;
    Ok(())
}
