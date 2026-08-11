use std::fs;
use std::path::PathBuf;

use super::*;

use crate::disc::sector::SECTOR_SIZE;

/// Build a minimal valid MODE1/2352 BIN: sectors of zero user
/// data with valid sync + minimal headers. EDC/ECC are left zeroed since
/// this fixture is only consumed by `TrackedDisc` which doesn't validate
/// them.
fn synthesize_data_bin(sectors: u32) -> Vec<u8> {
    use crate::disc::sector::{MODE_BYTE, SYNC_PATTERN};
    let mut buf = vec![0u8; sectors as usize * SECTOR_SIZE];
    for i in 0..sectors as usize {
        let off = i * SECTOR_SIZE;
        buf[off..off + 12].copy_from_slice(&SYNC_PATTERN);
        // Header: BCD MM:SS:FF (just zero) + mode byte.
        buf[off + 15] = MODE_BYTE;
        // Vary user-data slightly so byte-identical isn't trivially-true.
        for j in 0..2048 {
            buf[off + 16 + j] = ((i + j) & 0xFF) as u8;
        }
    }
    buf
}

/// Stage a fake roms/ directory + cue inside `tmp` and return the cue path.
fn stage_fake_disc(tmp: &std::path::Path) -> PathBuf {
    let roms = tmp.join("roms");
    fs::create_dir_all(&roms).unwrap();

    let mut cue_text = String::from("CATALOG 0000000000000\n");
    for track in 1..=32u8 {
        let file_name = format!("track{track:02}.bin");
        let path = roms.join(&file_name);
        let is_data = track == 2 || track == 32;
        if is_data {
            fs::write(&path, synthesize_data_bin(230)).unwrap();
        } else {
            let sectors = if track == 3 { 152 } else { 2 };
            fs::write(&path, vec![track; 2352 * sectors]).unwrap();
        }
        cue_text.push_str(&format!(
            "FILE \"{file_name}\" BINARY\n  TRACK {track:02} {}\n",
            if is_data { "MODE1/2352" } else { "AUDIO" }
        ));
        if track == 2 || track == 32 {
            cue_text.push_str("    INDEX 00 00:00:00\n    INDEX 01 00:03:00\n");
        } else if track == 3 {
            cue_text.push_str("    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n");
        } else {
            cue_text.push_str("    INDEX 01 00:00:00\n");
        }
    }
    let cue_path = roms.join("test.cue");
    fs::write(&cue_path, cue_text).unwrap();
    cue_path
}

#[test]
fn empty_build_is_byte_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_fake_disc(tmp.path());
    let output_dir = tmp.path().join("out/build");

    let opts = BuildOptions {
        cue_path: cue_path.clone(),
        output_dir: output_dir.clone(),
        skip_text: true,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        no_edc: false,
        no_ecc: false,
        dry_run: false,
        verbose: false,
        ..Default::default()
    };
    let artifacts = build(&opts).unwrap();
    assert_eq!(artifacts.modified_sectors, 0);
    assert_eq!(artifacts.finalized_sectors, 0);

    let original = fs::read(tmp.path().join("roms/track02.bin")).unwrap();
    let rebuilt = fs::read(&artifacts.bin_path).unwrap();
    assert_eq!(rebuilt, original, "empty build must be byte-identical");
}

#[test]
fn build_writes_a_parseable_cue() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_fake_disc(tmp.path());
    let output_dir = tmp.path().join("out/build");

    // Skip text patch — fake disc doesn't have a real dungeon binary
    // and the synthesized translation tree is empty.
    let opts = BuildOptions {
        cue_path,
        output_dir: output_dir.clone(),
        skip_text: true,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        ..Default::default()
    };
    let artifacts = build(&opts).unwrap();

    let reparsed = CueSheet::from_path(&artifacts.cue_path).unwrap();
    assert_eq!(reparsed.tracks.len(), 32);
    assert_eq!(artifacts.track_paths.len(), 32);
    assert_eq!(artifacts.bundle_dir.parent(), Some(output_dir.as_path()));
    let t02 = reparsed.tracks.iter().find(|t| t.number == 2).unwrap();
    assert_eq!(
        t02.file.file_name().unwrap().to_string_lossy(),
        format!("{} (Track 02).bin", default_output_name())
    );
    let bundle = fs::canonicalize(&artifacts.bundle_dir).unwrap();
    for track in &reparsed.tracks {
        assert_eq!(
            fs::canonicalize(&track.file).unwrap().parent(),
            Some(bundle.as_path())
        );
        assert_eq!(
            track.file.file_name().unwrap().to_string_lossy(),
            cue_writer::track_file_name(&default_output_name(), track.number)
        );
    }
    let cue_text = fs::read_to_string(&artifacts.cue_path).unwrap();
    assert!(!cue_text.contains("../"));
}

#[test]
fn dry_run_creates_no_files() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_fake_disc(tmp.path());
    let output_dir = tmp.path().join("out/build");

    let opts = BuildOptions {
        cue_path,
        output_dir: output_dir.clone(),
        dry_run: true,
        skip_text: true,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        ..Default::default()
    };
    let artifacts = build(&opts).unwrap();
    assert!(!artifacts.bin_path.exists());
    assert!(!artifacts.cue_path.exists());
    assert!(!artifacts.bundle_dir.exists());
}

#[test]
fn missing_unchanged_track_rejects_portable_bundle_before_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_fake_disc(tmp.path());
    fs::remove_file(tmp.path().join("roms/track31.bin")).unwrap();
    let output_dir = tmp.path().join("out/build");

    let opts = BuildOptions {
        cue_path,
        output_dir: output_dir.clone(),
        skip_text: true,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        ..Default::default()
    };
    let error = match build(&opts) {
        Ok(_) => panic!("portable build unexpectedly accepted a missing track"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains("Track 31"));
    assert!(!output_dir.exists());
}

#[test]
fn rebuilding_replaces_the_previous_bundle_without_stale_files() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_fake_disc(tmp.path());
    let opts = BuildOptions {
        cue_path,
        output_dir: tmp.path().join("out/build"),
        skip_text: true,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        ..Default::default()
    };

    let first = build(&opts).unwrap();
    fs::write(first.bundle_dir.join("stale.bin"), b"stale").unwrap();
    let second = build(&opts).unwrap();

    assert!(!second.bundle_dir.join("stale.bin").exists());
    assert_eq!(second.track_paths.len(), 32);
    assert!(second.track_paths.iter().all(|path| path.is_file()));
}

#[test]
fn track2_only_is_an_explicit_nonportable_diagnostic_bundle() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_fake_disc(tmp.path());
    let opts = BuildOptions {
        cue_path,
        output_dir: tmp.path().join("out/build"),
        track2_only: true,
        skip_text: true,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        ..Default::default()
    };

    let artifacts = build(&opts).unwrap();
    assert_eq!(artifacts.track_paths, vec![artifacts.bin_path.clone()]);
    let bundle_files = fs::read_dir(&artifacts.bundle_dir).unwrap().count();
    assert_eq!(bundle_files, 2, "diagnostic bundle should contain BIN+CUE");

    let cue = CueSheet::from_path(&artifacts.cue_path).unwrap();
    assert_eq!(cue.tracks.len(), 32);
    assert_eq!(
        fs::canonicalize(&cue.tracks[0].file).unwrap(),
        fs::canonicalize(tmp.path().join("roms/track01.bin")).unwrap()
    );
    assert_eq!(
        fs::canonicalize(&cue.tracks[1].file).unwrap(),
        fs::canonicalize(&artifacts.bin_path).unwrap()
    );
}

#[test]
fn bps_release_output_rejects_an_unknown_source_dump() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_fake_disc(tmp.path());
    let bps_path = tmp.path().join("release/madou1.bps");

    let opts = BuildOptions {
        cue_path,
        output_dir: tmp.path().join("out/build"),
        bps_output: Some(bps_path.clone()),
        skip_text: true,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        ..Default::default()
    };
    let error = match build(&opts) {
        Ok(_) => panic!("unknown source unexpectedly produced a BPS release artifact"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("unsupported Track 02 source"));
    assert!(!bps_path.exists());
    assert!(!opts.output_dir.exists());
}

#[test]
fn pick_data_track_prefers_t02() {
    use crate::disc::cue::{CueSheet, TrackMode};
    let cue_text = r#"FILE "a.bin" BINARY
  TRACK 02 MODE1/2352
    INDEX 01 00:00:00
FILE "b.bin" BINARY
  TRACK 32 MODE1/2352
    INDEX 01 00:00:00
"#;
    let cue = CueSheet::parse(cue_text, std::path::Path::new(".")).unwrap();
    let t = pick_data_track(&cue).unwrap();
    assert_eq!(t.number, 2);
    assert_eq!(t.mode, TrackMode::Mode1_2352);
}

#[test]
fn production_text_gate_reports_partial_regions() {
    let result = TextPatchResult {
        outcomes: vec![super::super::text_patch::RegionOutcome {
            region_id: 3,
            stage: None,
            source_path: None,
            status: RegionStatus::BuildFailed {
                reason: "missing glyph".to_string(),
            },
            payload_bytes_written: 0,
            relocated_entries: 0,
        }],
        relocations: Vec::new(),
    };

    assert_eq!(
        text_patch_blockers(&result),
        vec!["region 3: missing glyph"]
    );
}
