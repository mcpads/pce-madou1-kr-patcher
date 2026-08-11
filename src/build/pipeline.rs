//! Build orchestrator for the versioned Korean disc bundle.
//!
//! Loads the original `.cue`, identifies Track 02 (the only data track we
//! rebuild — Track 32 is left as-is), copies it into a [`TrackedDisc`],
//! applies text, font, baked graphics, credits, and subtitles, finalizes
//! EDC/ECC over the sectors that were touched, and writes a self-contained
//! CUE/BIN directory. Every production stage is enabled by default; explicit
//! skip flags retain byte-identical diagnostic builds.

use std::collections::BTreeSet;
use std::fs;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};

use crate::disc::catalog::BASE_FILES;
use crate::disc::cue::{CueSheet, Track, TrackMode};
use crate::disc::identity::{identify_bytes, verify_supported_track02};
use crate::disc::tracked::TrackedDisc;
use crate::script::translations::{Stage, StageDirs};

use super::cue_writer;
use super::cutscene_pipeline::{CutscenePatchOptions, CutscenePatchResult, apply_cutscene_patch};
use super::font_patch::{self, FontPatchOptions, FontPatchResult};
use super::text_patch::{self, RegionStatus, TextEntryOverride, TextPatchOptions, TextPatchResult};

const OUTPUT_TITLE: &str = "Madou Monogatari I - Honoo no Sotsuenji (PC Engine CD) KR";

/// Default release filename stem. The package version is the single version
/// source, so a version bump updates the CUE and every track name together.
pub fn default_output_name() -> String {
    format!("{OUTPUT_TITLE} v{}", env!("CARGO_PKG_VERSION"))
}

/// Inputs to the build pipeline.
pub struct BuildOptions {
    pub cue_path: PathBuf,
    /// Parent directory under which the named portable bundle is created.
    pub output_dir: PathBuf,
    /// Shared filename stem for the bundle directory, CUE, and all tracks.
    pub output_name: String,
    /// Diagnostic mode that writes only patched Track 02 and a CUE referencing
    /// the remaining original files. Production builds leave this false.
    pub track2_only: bool,
    /// Optional BPS release artifact. The source is always the exact original
    /// raw MODE1/2352 Track 02 and is rejected unless its full identity matches
    /// the supported dump.
    pub bps_output: Option<PathBuf>,
    /// Skip the text patch stage (regions stay as the original JP). When
    /// the Korean translation is incomplete this flag lets the CLI still
    /// produce a byte-identical empty build for sanity checks.
    pub skip_text: bool,
    /// Diagnostic escape hatch: keep building when a selected text region is
    /// missing, invalid, unencodable, or overflows. Production builds leave
    /// this false and fail before writing an artifact.
    pub allow_partial_text: bool,
    /// Skip the Korean font sheet, lookup hook, and fixed dynamic literals.
    pub skip_font: bool,
    /// Skip the baked-text graphics patch stage. When enabled, authored KR
    /// PNGs under `graphics_kr_dir` are encoded and injected (see `docs/16`).
    /// Palettes + sprite bases are sourced from the disc itself.
    pub skip_graphics: bool,
    /// Authored KR graphic PNGs (`scripts/build_kr_graphics.py` output).
    pub graphics_kr_dir: PathBuf,
    /// Skip all 82 Korean cutscene captions and their runtime driver.
    pub skip_subtitles: bool,
    /// Source-controlled caption TSVs (`intro.tsv`, `preboss.tsv`, `ending.tsv`).
    pub subtitle_translations_dir: PathBuf,
    /// TTF/OTF used to typeset all cutscene captions during the build.
    pub subtitle_font_path: PathBuf,
    /// Five authored BG-support PNGs used by dense preboss/ending scenes.
    pub subtitle_support_dir: PathBuf,
    /// Keep the original Japanese credits unchanged.
    pub skip_credits: bool,
    /// Source-controlled romanized original-staff credits.
    pub credits_path: PathBuf,
    /// Slot table shared by the text encoder and the font sheet builder.
    pub slot_table_path: PathBuf,
    /// TTF/OTF used by the full font patch stage.
    pub font_path: PathBuf,
    /// Optional fallback used only for characters missing from `font_path`.
    pub fallback_font_path: Option<PathBuf>,
    pub glyph_size_px: f32,
    pub glyph_threshold: u8,
    pub glyph_y_offset: i32,
    /// Root directory of the five-stage translation tree. Stage folders
    /// `raw/`, `in_progress/`, `needs_review/`, `needs_human_review/`,
    /// `complete/` are looked up under this path.
    pub translations_dir: PathBuf,
    /// Stages to consider when resolving a region's translation.
    /// Empty == all five stages (priority-ordered).
    pub include_stages: Vec<Stage>,
    /// Region IDs to include. `None` = every region.
    pub only_regions: Option<Vec<u8>>,
    /// Region IDs to skip even if `only_regions` would have included them.
    pub except_regions: Vec<u8>,
    /// Focused build-time text overrides for PoC verification.
    pub text_overrides: Vec<TextEntryOverride>,
    pub no_edc: bool,
    pub no_ecc: bool,
    /// Don't actually write the BIN/CUE; everything else still runs.
    pub dry_run: bool,
    pub verbose: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            cue_path: PathBuf::new(),
            output_dir: PathBuf::from("out/build"),
            output_name: default_output_name(),
            track2_only: false,
            bps_output: None,
            // Real text-patch stage is implemented; the default "build
            // everything" still does the patch. CLI tests that want a
            // strict byte-identical empty build flip `skip_text=true`.
            skip_text: false,
            allow_partial_text: false,
            skip_font: false,
            skip_graphics: false,
            graphics_kr_dir: PathBuf::from("local-assets/graphics"),
            skip_subtitles: false,
            subtitle_translations_dir: PathBuf::from("assets/translations/subtitles"),
            subtitle_font_path: PathBuf::from("assets/fonts/MaplestoryBold.ttf"),
            subtitle_support_dir: PathBuf::from("local-assets/subtitle-support"),
            skip_credits: false,
            credits_path: PathBuf::from("assets/translations/credits.txt"),
            slot_table_path: PathBuf::from("assets/korean_slot_table.tsv"),
            font_path: PathBuf::from("assets/fonts/neodgm.ttf"),
            fallback_font_path: Some(PathBuf::from("assets/fonts/MaplestoryBold.ttf")),
            glyph_size_px: 16.0,
            glyph_threshold: 128,
            glyph_y_offset: 0,
            translations_dir: PathBuf::from("assets/translations/scripts"),
            include_stages: Vec::new(),
            only_regions: None,
            except_regions: Vec::new(),
            text_overrides: Vec::new(),
            no_edc: false,
            no_ecc: false,
            dry_run: false,
            verbose: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BpsArtifact {
    pub path: PathBuf,
    pub bytes: usize,
    pub source_crc32: u32,
    pub target_crc32: u32,
}

/// What the build produced.
pub struct BuildArtifacts {
    pub bundle_dir: PathBuf,
    pub bin_path: PathBuf,
    pub cue_path: PathBuf,
    /// Track files emitted into the bundle. Production builds contain all 32;
    /// `track2_only` diagnostic builds contain only Track 02.
    pub track_paths: Vec<PathBuf>,
    /// Apply-verified Track 02 BPS artifact. `None` unless `bps_output` was set.
    pub bps_patch: Option<BpsArtifact>,
    /// Distinct sectors touched by one or more patch stages.
    pub modified_sectors: u32,
    /// Distinct sectors finalized (EDC+ECC re-computed). Equal to
    /// `modified_sectors` unless `no_edc`/`no_ecc` skipped the pass.
    pub finalized_sectors: u32,
    /// Per-region outcome from the text-patch stage. `None` when the
    /// stage was skipped (`skip_text = true`).
    pub text_patch: Option<TextPatchResult>,
    /// Full Korean font/hook patch outcome. `None` when skipped.
    pub font_patch: Option<FontPatchResult>,
    /// Baked-text graphics patch outcome. `None` when skipped.
    pub graphics_patch: Option<super::graphics_patch::GraphicsPatchResult>,
    /// Credits/subtitle outcome. `None` only when both stages were skipped.
    pub cutscene_patch: Option<CutscenePatchResult>,
}

/// Run the full build. Returns the paths to the artifacts on disk (or
/// the would-be paths when `dry_run = true`).
pub fn build(options: &BuildOptions) -> Result<BuildArtifacts> {
    cue_writer::validate_output_name(&options.output_name)?;

    let cue = CueSheet::from_path(&options.cue_path)
        .with_context(|| format!("read cue: {}", options.cue_path.display()))?;
    validate_source_cue(&cue, !options.track2_only)?;

    let data_track = pick_data_track(&cue)?;
    if options.verbose {
        println!(
            "data track: T{:02} ({})",
            data_track.number,
            data_track.file.display()
        );
    }

    let bundle_dir = options.output_dir.join(&options.output_name);
    let cue_path = bundle_dir.join(cue_writer::cue_file_name(&options.output_name));
    let bin_path = bundle_dir.join(cue_writer::track_file_name(
        &options.output_name,
        data_track.number,
    ));
    let track_paths = if options.track2_only {
        vec![bin_path.clone()]
    } else {
        cue.tracks
            .iter()
            .map(|track| {
                bundle_dir.join(cue_writer::track_file_name(
                    &options.output_name,
                    track.number,
                ))
            })
            .collect()
    };

    if let Some(output) = &options.bps_output
        && (output == &cue_path || track_paths.iter().any(|path| path == output))
    {
        bail!(
            "BPS output path must differ from every CUE/BIN output: {}",
            output.display()
        );
    }

    let bps_source = if options.bps_output.is_some() {
        let source = fs::read(&data_track.file)
            .with_context(|| format!("read BPS source: {}", data_track.file.display()))?;
        let identity = identify_bytes(&source);
        verify_supported_track02(&identity)?;
        Some(source)
    } else {
        None
    };

    // Load the data track into the tracking wrapper so any patch is
    // recorded with a label and can later be EDC/ECC-finalized.
    let mut disc = TrackedDisc::from_path(&data_track.file)
        .with_context(|| format!("load data track: {}", data_track.file.display()))?;

    let slot_table = if options.slot_table_path.exists() {
        Some(
            font_patch::load_slot_table(&options.slot_table_path).with_context(|| {
                format!("load slot table {}", options.slot_table_path.display())
            })?,
        )
    } else {
        None
    };

    let text_patch = if !options.skip_text {
        let pregap = data_track_pregap(data_track);
        let result = run_text_patch(&mut disc, pregap, options, slot_table.clone())?;
        if !options.allow_partial_text {
            let blockers = text_patch_blockers(&result);
            if !blockers.is_empty() {
                bail!("text patch is incomplete:\n  {}", blockers.join("\n  "));
            }
        }
        Some(result)
    } else {
        if options.verbose {
            println!("text patch: skipped");
        }
        None
    };
    let font_patch = if !options.skip_font {
        let pregap = data_track_pregap(data_track);
        Some(run_font_patch(&mut disc, pregap, options)?)
    } else {
        if options.verbose {
            println!("font patch: skipped");
        }
        None
    };
    let graphics_patch = if !options.skip_graphics {
        let pregap = data_track_pregap(data_track);
        let gopts = super::graphics_patch::GraphicsPatchOptions {
            kr_dir: options.graphics_kr_dir.clone(),
            surfaces: Vec::new(),
            verbose: options.verbose,
        };
        let res = super::graphics_patch::apply_graphics_patch(&mut disc, pregap, &gopts)?;
        if options.verbose {
            println!(
                "graphics patch: {} surface(s), {} placement(s){}",
                res.applied.len(),
                res.placements.len(),
                if res.skipped.is_empty() {
                    String::new()
                } else {
                    format!(" (skipped: {})", res.skipped.join(", "))
                }
            );
        }
        Some(res)
    } else {
        if options.verbose {
            println!("graphics patch: skipped");
        }
        None
    };
    let title_overlay = graphics_patch
        .as_ref()
        .and_then(|result| result.title_overlay.clone());
    let cutscene_patch =
        if !options.skip_subtitles || !options.skip_credits || title_overlay.is_some() {
            let pregap = data_track_pregap(data_track);
            let copt = CutscenePatchOptions {
                caption_translations_dir: options.subtitle_translations_dir.clone(),
                caption_font_path: options.subtitle_font_path.clone(),
                support_dir: options.subtitle_support_dir.clone(),
                credits_source: (!options.skip_credits).then(|| options.credits_path.clone()),
                subtitles: !options.skip_subtitles,
                title_overlay,
                verbose: options.verbose,
            };
            let result = apply_cutscene_patch(&mut disc, pregap, &copt)?;
            if options.verbose {
                if let Some(credits) = &result.credits {
                    println!(
                        "credits patch: {} / {} bytes in original slot",
                        credits.source_bytes, credits.capacity
                    );
                }
                if let Some(subtitles) = &result.subtitles {
                    println!(
                        "subtitle patch: {} frame(s), {} cut-mod(s)",
                        subtitles.total_frames, subtitles.cutmod_count
                    );
                }
                if let Some(overlay) = &result.title_overlay {
                    println!(
                        "title subtitle overlay: {} sprite(s), {} pattern bytes @ AC {:#x}",
                        overlay.sprites, overlay.pattern_bytes, overlay.arcade_card_offset
                    );
                }
            }
            Some(result)
        } else {
            if options.verbose {
                println!("credits/subtitle patch: skipped");
            }
            None
        };

    let modified_sectors = disc.modified_sector_count();

    let finalized_sectors = if options.no_edc || options.no_ecc {
        if options.verbose {
            println!(
                "skip finalize (no_edc={}, no_ecc={})",
                options.no_edc, options.no_ecc
            );
        }
        0
    } else {
        let n = disc.finalize_changed_sectors();
        if options.verbose && n > 0 {
            println!("finalized {n} sectors (EDC+ECC)");
        }
        n
    };

    let generated_bps = match (&options.bps_output, &bps_source) {
        (Some(output), Some(source)) => {
            let patch = crate::bps::create_verified_bps(source, disc.as_bytes())
                .context("generate and apply-verify Track 02 BPS")?;
            let artifact = BpsArtifact {
                path: output.clone(),
                bytes: patch.len(),
                source_crc32: crc32fast::hash(source),
                target_crc32: crc32fast::hash(disc.as_bytes()),
            };
            Some((artifact, patch))
        }
        (None, None) => None,
        _ => unreachable!("BPS source and output are created together"),
    };

    if options.dry_run {
        if options.verbose {
            println!("dry-run: would write bundle {}", bundle_dir.display());
            println!("dry-run: would write {} track file(s)", track_paths.len());
            println!("dry-run: would write {}", cue_path.display());
            if let Some((artifact, _)) = &generated_bps {
                println!("dry-run: would write {}", artifact.path.display());
            }
        }
    } else {
        write_disc_bundle(
            &cue,
            &disc,
            &options.output_dir,
            &bundle_dir,
            &options.output_name,
            options.track2_only,
        )?;
        if let Some((artifact, patch)) = &generated_bps {
            crate::bps::write_patch(patch, &artifact.path)?;
        }
        if options.verbose {
            println!("wrote bundle {}", bundle_dir.display());
            println!("wrote {} track file(s)", track_paths.len());
            println!("wrote {}", cue_path.display());
            if let Some((artifact, _)) = &generated_bps {
                println!("wrote {}", artifact.path.display());
            }
        }
    }

    Ok(BuildArtifacts {
        bundle_dir,
        bin_path,
        cue_path,
        track_paths,
        bps_patch: generated_bps.map(|(artifact, _)| artifact),
        modified_sectors,
        finalized_sectors,
        text_patch,
        font_patch,
        graphics_patch,
        cutscene_patch,
    })
}

fn validate_source_cue(cue: &CueSheet, require_complete_bundle: bool) -> Result<()> {
    ensure!(!cue.tracks.is_empty(), "source CUE contains no tracks");

    let mut track_numbers = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    for (position, track) in cue.tracks.iter().enumerate() {
        ensure!(
            track_numbers.insert(track.number),
            "source CUE repeats Track {:02}",
            track.number
        );
        ensure!(
            track.indices.iter().any(|index| index.number == 1),
            "Track {:02} has no INDEX 01",
            track.number
        );

        let metadata = fs::metadata(&track.file)
            .with_context(|| format!("read Track {:02}: {}", track.number, track.file.display()))?;
        ensure!(
            metadata.is_file(),
            "Track {:02} is not a regular file: {}",
            track.number,
            track.file.display()
        );
        ensure!(
            metadata.len() > 0 && metadata.len() % u64::from(track.mode.sector_size()) == 0,
            "Track {:02} size {} is not a non-zero multiple of {}",
            track.number,
            metadata.len(),
            track.mode.sector_size()
        );
        let sectors = metadata.len() / u64::from(track.mode.sector_size());
        for index in &track.indices {
            ensure!(
                u64::from(index.sector) < sectors,
                "Track {:02} INDEX {:02} points outside the BIN (sector {} of {})",
                track.number,
                index.number,
                index.sector,
                sectors
            );
        }

        if require_complete_bundle {
            ensure!(
                track.number as usize == position + 1,
                "portable source CUE tracks must be ordered 01..32; position {} is Track {:02}",
                position + 1,
                track.number
            );
            let canonical = fs::canonicalize(&track.file).with_context(|| {
                format!(
                    "resolve Track {:02} source: {}",
                    track.number,
                    track.file.display()
                )
            })?;
            ensure!(
                source_files.insert(canonical),
                "portable source CUE must use one distinct BIN per track; Track {:02} reuses {}",
                track.number,
                track.file.display()
            );
        }
    }

    if require_complete_bundle {
        ensure!(
            cue.tracks.len() == 32,
            "portable Madou I bundle requires exactly 32 tracks, found {}",
            cue.tracks.len()
        );
        for track in &cue.tracks {
            let expected = if track.number == 2 || track.number == 32 {
                TrackMode::Mode1_2352
            } else {
                TrackMode::Audio
            };
            ensure!(
                track.mode == expected,
                "Track {:02} has {:?}, expected {:?}",
                track.number,
                track.mode,
                expected
            );
        }
    }

    Ok(())
}

fn write_disc_bundle(
    cue: &CueSheet,
    disc: &TrackedDisc,
    output_root: &Path,
    bundle_dir: &Path,
    output_name: &str,
    track2_only: bool,
) -> Result<()> {
    fs::create_dir_all(output_root)
        .with_context(|| format!("create output root: {}", output_root.display()))?;
    let staging_dir = unique_work_path(output_root, "staging");
    fs::create_dir(&staging_dir)
        .with_context(|| format!("create staging dir: {}", staging_dir.display()))?;

    let staged = (|| -> Result<()> {
        for track in &cue.tracks {
            if track.number != 2 && track2_only {
                continue;
            }
            let destination =
                staging_dir.join(cue_writer::track_file_name(output_name, track.number));
            if track.number == 2 {
                disc.save_to(&destination).with_context(|| {
                    format!("write patched Track 02: {}", destination.display())
                })?;
            } else {
                let source_size = fs::metadata(&track.file)
                    .with_context(|| format!("stat source: {}", track.file.display()))?
                    .len();
                let copied = fs::copy(&track.file, &destination).with_context(|| {
                    format!(
                        "copy Track {:02}: {} -> {}",
                        track.number,
                        track.file.display(),
                        destination.display()
                    )
                })?;
                ensure!(
                    copied == source_size,
                    "short copy for Track {:02}: copied {} of {} bytes",
                    track.number,
                    copied,
                    source_size
                );
            }
        }

        let staged_cue = staging_dir.join(cue_writer::cue_file_name(output_name));
        let staged_track2 = staging_dir.join(cue_writer::track_file_name(output_name, 2));
        if track2_only {
            cue_writer::write_cue(cue, &staged_track2, &staged_cue)?;
        } else {
            cue_writer::write_portable_cue(cue, output_name, &staged_cue)?;
        }
        verify_staged_bundle(
            cue,
            disc,
            &staged_cue,
            &staging_dir,
            output_name,
            track2_only,
        )
    })();

    if let Err(error) = staged {
        let _ = remove_generated_path(&staging_dir);
        return Err(error);
    }

    if let Err(error) = publish_staged_bundle(&staging_dir, bundle_dir) {
        let _ = remove_generated_path(&staging_dir);
        return Err(error);
    }
    verify_published_cue(
        &bundle_dir.join(cue_writer::cue_file_name(output_name)),
        bundle_dir,
        !track2_only,
    )
}

fn verify_staged_bundle(
    original: &CueSheet,
    disc: &TrackedDisc,
    staged_cue: &Path,
    staging_dir: &Path,
    output_name: &str,
    track2_only: bool,
) -> Result<()> {
    let reparsed = CueSheet::from_path(staged_cue)
        .with_context(|| format!("reparse generated CUE: {}", staged_cue.display()))?;
    ensure!(
        reparsed.catalog == original.catalog,
        "generated CUE changed the catalog"
    );
    ensure!(
        reparsed.tracks.len() == original.tracks.len(),
        "generated CUE changed track count: {} -> {}",
        original.tracks.len(),
        reparsed.tracks.len()
    );

    for (actual, expected) in reparsed.tracks.iter().zip(&original.tracks) {
        ensure!(
            actual.number == expected.number
                && actual.mode == expected.mode
                && actual.indices == expected.indices,
            "generated CUE changed Track {:02} metadata",
            expected.number
        );

        let expected_path = if expected.number == 2 || !track2_only {
            staging_dir.join(cue_writer::track_file_name(output_name, expected.number))
        } else {
            expected.file.clone()
        };
        let actual_path = fs::canonicalize(&actual.file)
            .with_context(|| format!("resolve generated Track {:02}", actual.number))?;
        let expected_path = fs::canonicalize(&expected_path)
            .with_context(|| format!("resolve expected Track {:02}", expected.number))?;
        ensure!(
            actual_path == expected_path,
            "generated CUE points Track {:02} at {}, expected {}",
            actual.number,
            actual_path.display(),
            expected_path.display()
        );

        if expected.number == 2 {
            verify_file_matches_bytes(&actual_path, disc.as_bytes())
                .with_context(|| "verify patched Track 02".to_string())?;
        } else if !track2_only {
            verify_files_equal(&expected.file, &actual_path)
                .with_context(|| format!("verify copied Track {:02}", expected.number))?;
        }
    }

    Ok(())
}

fn verify_published_cue(cue_path: &Path, bundle_dir: &Path, portable: bool) -> Result<()> {
    let cue = CueSheet::from_path(cue_path)
        .with_context(|| format!("reparse published CUE: {}", cue_path.display()))?;
    let bundle_dir = fs::canonicalize(bundle_dir)
        .with_context(|| format!("resolve bundle: {}", bundle_dir.display()))?;
    for track in &cue.tracks {
        let path = fs::canonicalize(&track.file).with_context(|| {
            format!(
                "published CUE Track {:02} is missing: {}",
                track.number,
                track.file.display()
            )
        })?;
        if portable {
            ensure!(
                path.parent() == Some(bundle_dir.as_path()),
                "portable CUE Track {:02} escapes the bundle: {}",
                track.number,
                path.display()
            );
        }
    }
    Ok(())
}

fn verify_files_equal(source: &Path, output: &Path) -> Result<()> {
    let source_len = fs::metadata(source)?.len();
    let output_len = fs::metadata(output)?.len();
    ensure!(
        source_len == output_len,
        "size mismatch: {} has {}, {} has {}",
        source.display(),
        source_len,
        output.display(),
        output_len
    );

    let mut source = BufReader::with_capacity(1 << 20, File::open(source)?);
    let mut output = BufReader::with_capacity(1 << 20, File::open(output)?);
    let mut source_buf = vec![0u8; 1 << 20];
    let mut output_buf = vec![0u8; 1 << 20];
    loop {
        let source_read = source.read(&mut source_buf)?;
        let output_read = output.read(&mut output_buf)?;
        ensure!(
            source_read == output_read && source_buf[..source_read] == output_buf[..output_read],
            "copied file differs from source"
        );
        if source_read == 0 {
            break;
        }
    }
    Ok(())
}

fn verify_file_matches_bytes(path: &Path, expected: &[u8]) -> Result<()> {
    let size = fs::metadata(path)?.len();
    ensure!(
        size == expected.len() as u64,
        "{} has {} bytes, expected {}",
        path.display(),
        size,
        expected.len()
    );
    let mut reader = BufReader::with_capacity(1 << 20, File::open(path)?);
    let mut offset = 0usize;
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        ensure!(
            buffer[..read] == expected[offset..offset + read],
            "{} differs from the patched Track 02 at byte {}",
            path.display(),
            offset
        );
        offset += read;
    }
    ensure!(
        offset == expected.len(),
        "short read from {}",
        path.display()
    );
    Ok(())
}

fn unique_work_path(output_root: &Path, kind: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    output_root.join(format!(
        ".pce_madou_1-{kind}-{}-{nonce}",
        std::process::id()
    ))
}

fn publish_staged_bundle(staging_dir: &Path, bundle_dir: &Path) -> Result<()> {
    let backup = unique_work_path(
        bundle_dir.parent().unwrap_or_else(|| Path::new(".")),
        "backup",
    );
    let had_previous = bundle_dir.try_exists()?;
    if had_previous {
        fs::rename(bundle_dir, &backup).with_context(|| {
            format!(
                "move previous bundle aside: {} -> {}",
                bundle_dir.display(),
                backup.display()
            )
        })?;
    }

    if let Err(error) = fs::rename(staging_dir, bundle_dir) {
        if had_previous {
            let _ = fs::rename(&backup, bundle_dir);
        }
        return Err(error).with_context(|| {
            format!(
                "publish bundle: {} -> {}",
                staging_dir.display(),
                bundle_dir.display()
            )
        });
    }

    if had_previous {
        remove_generated_path(&backup)
            .with_context(|| format!("remove previous bundle: {}", backup.display()))?;
    }
    Ok(())
}

fn remove_generated_path(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn text_patch_blockers(result: &TextPatchResult) -> Vec<String> {
    result
        .outcomes
        .iter()
        .filter_map(|outcome| match &outcome.status {
            RegionStatus::Built | RegionStatus::Filtered => None,
            RegionStatus::MissingTranslation => {
                Some(format!("region {}: missing translation", outcome.region_id))
            }
            RegionStatus::BuildFailed { reason } => {
                Some(format!("region {}: {reason}", outcome.region_id))
            }
            RegionStatus::PayloadOverflow {
                entry_index,
                ptr_value,
                wrote,
                available,
            } => Some(format!(
                "region {} entry {} at 0x{ptr_value:04X}: {wrote} bytes exceed {available}",
                outcome.region_id, entry_index
            )),
            RegionStatus::JsonInvalid { reason } => Some(format!(
                "region {}: invalid JSON: {reason}",
                outcome.region_id
            )),
        })
        .collect()
}

/// Compute the cue's pregap for a track in sectors. Mirrors
/// `extract-base`'s helper.
fn data_track_pregap(track: &Track) -> u32 {
    let i01 = track
        .indices
        .iter()
        .find(|i| i.number == 1)
        .map(|i| i.sector);
    let i00 = track
        .indices
        .iter()
        .find(|i| i.number == 0)
        .map(|i| i.sector);
    match (i00, i01) {
        (Some(a), Some(b)) => b.saturating_sub(a),
        _ => 0,
    }
}

/// Locate the dungeon binary's LBA + byte size in [`BASE_FILES`].
fn dungeon_extents() -> (u32, u32) {
    for f in BASE_FILES {
        if f.name == "dungeon_12B1.bin" {
            return (f.lba, f.size());
        }
    }
    // Fallback to documented constants — `BASE_FILES` is a hard-coded
    // catalog so this branch is only reached when the catalog is mutated
    // away from the canonical layout.
    (0x12B1, 101 * 2048)
}

/// Apply the text patch to `disc`. Internal wrapper that translates the
/// pipeline-level options into the [`text_patch`] shape.
fn run_text_patch(
    disc: &mut TrackedDisc,
    pregap_sectors: u32,
    options: &BuildOptions,
    slot_table: Option<crate::script::encoding::KoreanSlotTable>,
) -> Result<TextPatchResult> {
    let (logical_lba, byte_size) = dungeon_extents();
    let file_lba = pregap_sectors + logical_lba;

    let stages = StageDirs::under(&options.translations_dir);
    let mut script_opts = crate::script::build::ScriptBuildOptions::default();
    if let Some(table) = slot_table {
        script_opts.slot_table = table;
        // Production keeps the 77 canonical one-byte slots compact. The font
        // stage installs the corresponding literal shim and still accepts
        // two-byte aliases for the rest of the sheet.
        script_opts.prefer_two_byte_slots = false;
    }
    let opts = TextPatchOptions {
        stages,
        include_stages: options.include_stages.clone(),
        only_regions: options.only_regions.clone(),
        except_regions: options.except_regions.clone(),
        fallback_to_shift_jis: true,
        script_opts,
        compact_all_text: !options.skip_font,
        entry_overrides: options.text_overrides.clone(),
        verbose: options.verbose,
    };
    text_patch::apply_text_patch(disc, file_lba, byte_size, &opts)
}

fn run_font_patch(
    disc: &mut TrackedDisc,
    pregap_sectors: u32,
    options: &BuildOptions,
) -> Result<FontPatchResult> {
    let (logical_lba, byte_size) = dungeon_extents();
    let file_lba = pregap_sectors + logical_lba;
    let opts = FontPatchOptions {
        slot_table_path: options.slot_table_path.clone(),
        font_path: options.font_path.clone(),
        fallback_font_path: options.fallback_font_path.clone(),
        glyph_size_px: options.glyph_size_px,
        glyph_threshold: options.glyph_threshold,
        glyph_y_offset: options.glyph_y_offset,
        verbose: options.verbose,
    };
    font_patch::apply_font_patch(disc, file_lba, byte_size, &opts)
}

/// Pick the data track to rebuild. Madou 1 has T02 (game data) and T32
/// (System Card BIOS metadata, untouched). We rebuild T02 only.
fn pick_data_track(cue: &CueSheet) -> Result<&Track> {
    if let Some(t) = cue
        .tracks
        .iter()
        .find(|t| t.number == 2 && matches!(t.mode, TrackMode::Mode1_2352))
    {
        return Ok(t);
    }
    if let Some(t) = cue.data_track() {
        return Ok(t);
    }
    bail!("no MODE1/2352 data track found in cue");
}

/// Find a default `.cue` in the given directory. Picks the first `.cue`
/// in directory order — same heuristic as `info`/`extract-base`.
pub fn find_default_cue(dir: &Path) -> Result<PathBuf> {
    let entries = fs::read_dir(dir).with_context(|| format!("read dir: {}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "cue") {
            return Ok(path);
        }
    }
    bail!("no .cue file found in {}", dir.display());
}

#[cfg(test)]
#[path = "pipeline_tests.rs"]
mod tests;
