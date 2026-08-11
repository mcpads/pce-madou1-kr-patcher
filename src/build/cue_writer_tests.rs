use std::path::{Path, PathBuf};

use super::*;
use crate::disc::cue::CueSheet;

const REDUMP_CUE: &str = r#"CATALOG 0000000000000
FILE "Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 01).bin" BINARY
  TRACK 01 AUDIO
    INDEX 01 00:00:00
FILE "Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 02).bin" BINARY
  TRACK 02 MODE1/2352
    INDEX 00 00:00:00
    INDEX 01 00:03:00
FILE "Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 03).bin" BINARY
  TRACK 03 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:02:00
FILE "Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 32).bin" BINARY
  TRACK 32 MODE1/2352
    INDEX 01 00:00:00
"#;

#[test]
fn round_trip_preserves_track_metadata() {
    let original = CueSheet::parse(REDUMP_CUE, Path::new("/tmp/roms")).unwrap();
    let out = render_cue(
        &original,
        Path::new("/tmp/build/madou1_kr.bin"),
        Path::new("/tmp/build"),
    )
    .unwrap();

    let reparsed = CueSheet::parse(&out, Path::new("/tmp/build")).unwrap();
    assert_eq!(reparsed.tracks.len(), original.tracks.len());
    assert_eq!(reparsed.catalog, original.catalog);
    for (a, b) in reparsed.tracks.iter().zip(original.tracks.iter()) {
        assert_eq!(a.number, b.number);
        assert_eq!(a.mode, b.mode);
        // Indices preserved.
        assert_eq!(a.indices.len(), b.indices.len());
        for (ia, ib) in a.indices.iter().zip(b.indices.iter()) {
            assert_eq!(ia.number, ib.number);
            assert_eq!(ia.sector, ib.sector);
        }
    }
}

#[test]
fn track_02_swapped_to_new_bin() {
    let original = CueSheet::parse(REDUMP_CUE, Path::new("/tmp/roms")).unwrap();
    let out = render_cue(
        &original,
        Path::new("/tmp/build/madou1_kr.bin"),
        Path::new("/tmp/build"),
    )
    .unwrap();
    assert!(out.contains("FILE \"madou1_kr.bin\" BINARY"));
}

#[test]
fn other_tracks_use_relative_path_to_original_bins() {
    let original = CueSheet::parse(REDUMP_CUE, Path::new("/tmp/roms")).unwrap();
    let out = render_cue(
        &original,
        Path::new("/tmp/build/madou1_kr.bin"),
        Path::new("/tmp/build"),
    )
    .unwrap();
    // T01/T03/T32 should be reachable from the new cue dir as ../roms/...
    assert!(out.contains("../roms/Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 01).bin"));
    assert!(out.contains("../roms/Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 32).bin"));
}

#[test]
fn msf_format_matches_redump_examples() {
    let original = CueSheet::parse(REDUMP_CUE, Path::new("/tmp/roms")).unwrap();
    let out = render_cue(
        &original,
        Path::new("/tmp/build/madou1_kr.bin"),
        Path::new("/tmp/build"),
    )
    .unwrap();
    // T02 INDEX 01 sits at 00:03:00 (225 sectors).
    assert!(out.contains("INDEX 01 00:03:00"));
    // T03 INDEX 01 at 00:02:00 (150 sectors).
    assert!(out.contains("INDEX 01 00:02:00"));
}

#[test]
fn write_cue_round_trips_to_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_dir = tmp.path().join("build");
    let out_cue = cue_dir.join("madou1_kr.cue");
    let new_bin = cue_dir.join("madou1_kr.bin");

    let original = CueSheet::parse(REDUMP_CUE, Path::new("/tmp/roms")).unwrap();
    write_cue(&original, &new_bin, &out_cue).unwrap();

    let reparsed = CueSheet::from_path(&out_cue).unwrap();
    assert_eq!(reparsed.tracks.len(), original.tracks.len());
    let t02 = reparsed.tracks.iter().find(|t| t.number == 2).unwrap();
    assert_eq!(
        t02.file.file_name().unwrap().to_string_lossy(),
        "madou1_kr.bin"
    );
}

#[test]
fn portable_cue_renames_every_track_and_uses_no_parent_paths() {
    let original = CueSheet::parse(REDUMP_CUE, Path::new("/tmp/roms")).unwrap();
    let name = "Madou Monogatari I - Honoo no Sotsuenji (PC Engine CD) KR v0.1.0";
    let out = render_portable_cue(&original, name).unwrap();

    for track in [1, 2, 3, 32] {
        assert!(out.contains(&format!("FILE \"{name} (Track {track:02}).bin\" BINARY")));
    }
    assert!(!out.contains("../"));
    for line in out.lines().filter(|line| line.starts_with("FILE ")) {
        assert!(!line.contains('/'), "portable FILE contains a path: {line}");
        assert!(
            !line.contains('\\'),
            "portable FILE contains a path: {line}"
        );
    }

    let reparsed = CueSheet::parse(&out, Path::new("/tmp/device")).unwrap();
    assert_eq!(reparsed.tracks.len(), original.tracks.len());
    for (actual, expected) in reparsed.tracks.iter().zip(&original.tracks) {
        assert_eq!(actual.number, expected.number);
        assert_eq!(actual.mode, expected.mode);
        assert_eq!(actual.indices, expected.indices);
        assert_eq!(
            actual.file,
            Path::new("/tmp/device").join(track_file_name(name, actual.number))
        );
    }
}

#[test]
fn portable_output_name_rejects_paths_and_invalid_device_characters() {
    for invalid in [
        "", " release", "release ", ".", "..", "a/b", "a\\b", "a:b", "a\"b", "a?b", "a.",
    ] {
        assert!(
            validate_output_name(invalid).is_err(),
            "{invalid:?} unexpectedly passed"
        );
    }
    assert!(validate_output_name(&"a".repeat(241)).is_err());
    validate_output_name("마도물어 I KR v0.1.0").unwrap();
}

#[test]
fn pathdiff_handles_sibling_dirs() {
    let target = PathBuf::from("/a/b/c.bin");
    let base = PathBuf::from("/a/b");
    let rel = pathdiff_like(&target, &base).unwrap();
    assert_eq!(rel, PathBuf::from("c.bin"));

    let target = PathBuf::from("/a/x/c.bin");
    let base = PathBuf::from("/a/b");
    let rel = pathdiff_like(&target, &base).unwrap();
    assert_eq!(rel, PathBuf::from("../x/c.bin"));
}
