//! End-to-end test for `build-rom`: empty build must produce a Track 02
//! BIN that is byte-identical to the input. The test runs against a tiny
//! synthesized BIN/CUE so it works without `roms/` on disk.

use std::fs;
use std::path::{Path, PathBuf};

use pce_madou_1::build::{self, BuildOptions};
use pce_madou_1::disc::cue::CueSheet;
use pce_madou_1::disc::sector::SECTOR_SIZE;

fn synth_data_bin(sectors: u32) -> Vec<u8> {
    use pce_madou_1::disc::sector::{MODE_BYTE, SYNC_PATTERN};
    let mut buf = vec![0u8; sectors as usize * SECTOR_SIZE];
    for i in 0..sectors as usize {
        let off = i * SECTOR_SIZE;
        buf[off..off + 12].copy_from_slice(&SYNC_PATTERN);
        buf[off + 15] = MODE_BYTE;
        for j in 0..2048 {
            buf[off + 16 + j] = ((i * 7 + j) & 0xFF) as u8;
        }
    }
    buf
}

fn stage_disc(tmp: &Path) -> PathBuf {
    let roms = tmp.join("roms");
    fs::create_dir_all(&roms).unwrap();

    let mut cue_text = String::from("CATALOG 0000000000000\n");
    for track in 1..=32u8 {
        let file_name = format!("track{track:02}.bin");
        let path = roms.join(&file_name);
        let is_data = track == 2 || track == 32;
        if is_data {
            fs::write(&path, synth_data_bin(230)).unwrap();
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
fn empty_build_byte_identical() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_disc(tmp.path());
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
    let artifacts = build::build(&opts).unwrap();

    let original = fs::read(tmp.path().join("roms/track02.bin")).unwrap();
    let rebuilt = fs::read(&artifacts.bin_path).unwrap();
    assert_eq!(original, rebuilt, "empty build must be byte-identical");
    assert_eq!(artifacts.modified_sectors, 0);
    assert_eq!(artifacts.finalized_sectors, 0);
}

#[test]
fn cue_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_disc(tmp.path());
    let output_dir = tmp.path().join("out/build");

    let opts = BuildOptions {
        cue_path: cue_path.clone(),
        output_dir,
        skip_text: true,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        ..Default::default()
    };
    let artifacts = build::build(&opts).unwrap();

    let original = CueSheet::from_path(&cue_path).unwrap();
    let reparsed = CueSheet::from_path(&artifacts.cue_path).unwrap();

    assert_eq!(reparsed.tracks.len(), original.tracks.len());
    assert_eq!(artifacts.track_paths.len(), 32);
    assert_eq!(reparsed.catalog, original.catalog);
    for (a, b) in reparsed.tracks.iter().zip(original.tracks.iter()) {
        assert_eq!(a.number, b.number, "track number mismatch");
        assert_eq!(a.mode, b.mode, "track {} mode", a.number);
        assert_eq!(
            a.indices.len(),
            b.indices.len(),
            "track {} indices count",
            a.number
        );
        for (ia, ib) in a.indices.iter().zip(b.indices.iter()) {
            assert_eq!(ia.number, ib.number);
            assert_eq!(ia.sector, ib.sector);
        }
        assert_eq!(
            a.file.file_name().unwrap().to_string_lossy(),
            pce_madou_1::build::cue_writer::track_file_name(
                &build::default_output_name(),
                a.number
            )
        );
        if a.number != 2 {
            assert_eq!(
                fs::read(&a.file).unwrap(),
                fs::read(&b.file).unwrap(),
                "unchanged Track {:02} must be copied byte-identically",
                a.number
            );
        }
    }
    let bundle = fs::canonicalize(&artifacts.bundle_dir).unwrap();
    assert!(reparsed.tracks.iter().all(|track| {
        fs::canonicalize(&track.file).unwrap().parent() == Some(bundle.as_path())
    }));
    assert!(
        !fs::read_to_string(&artifacts.cue_path)
            .unwrap()
            .contains("../")
    );
}

/// Locate the parent project's `roms/` directory so integration tests
/// can opt into the real-disc round-trip without copying gigabytes of
/// rom data into the worktree. Returns `None` when neither the
/// worktree's own `roms/` nor a sibling-of-worktree `roms/` exists,
/// which is the default state on CI / fresh checkouts.
fn locate_real_cue() -> Option<PathBuf> {
    // Order: worktree-local `roms/`, then climb up looking for a sibling
    // (e.g. `.claude/worktrees/agent-X/`'s grandparent contains the cue).
    let candidates = [
        PathBuf::from("roms"),
        PathBuf::from("../roms"),
        PathBuf::from("../../roms"),
        PathBuf::from("../../../roms"),
        PathBuf::from("../../../../roms"),
    ];
    for dir in &candidates {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "cue") {
                    return Some(path);
                }
            }
        }
    }
    None
}

#[test]
fn raw_jp_round_trip_byte_identical() {
    // Real-disc round-trip: reads the original Track 02, runs the full
    // text patch with the raw-stage Japanese JSON dumps, and asserts
    // that every byte of the rebuilt BIN matches the input.
    let cue_path = match locate_real_cue() {
        Some(c) => c,
        None => {
            eprintln!("skip: no roms/*.cue found; cargo test runs without disc fixtures");
            return;
        }
    };
    // The translation tree is in the worktree itself.
    let translations_dir = PathBuf::from("assets/translations/scripts");
    if !translations_dir.join("raw").is_dir() {
        eprintln!("skip: assets/translations/scripts/raw/ missing");
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let output_dir = tmp.path().join("out/build");

    let opts = BuildOptions {
        cue_path: cue_path.clone(),
        output_dir,
        track2_only: true,
        skip_text: false,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        translations_dir: translations_dir.clone(),
        include_stages: vec![pce_madou_1::script::translations::Stage::Raw],
        ..Default::default()
    };
    let artifacts = build::build(&opts).unwrap();

    let text = artifacts
        .text_patch
        .as_ref()
        .expect("text patch ran but reported no result");
    assert_eq!(text.regions_built(), 22);
    assert!(text.regions_failed().is_empty());

    // Compare original Track 02 vs rebuilt — must be bit-identical.
    let cue = CueSheet::from_path(&cue_path).unwrap();
    let track02 = cue
        .tracks
        .iter()
        .find(|t| t.number == 2)
        .expect("track 02 missing");
    let original = fs::read(&track02.file).unwrap();
    let rebuilt = fs::read(&artifacts.bin_path).unwrap();
    assert_eq!(original.len(), rebuilt.len(), "bin lengths must match");
    assert!(
        original == rebuilt,
        "raw JP round-trip must be byte-identical (track 02)"
    );
}

#[test]
fn raw_jp_diff_only_in_dungeon_area() {
    // Same setup as `raw_jp_round_trip_byte_identical`, but explicitly
    // looks at every byte of the rebuilt BIN and asserts that the only
    // sectors flagged as "modified" are the 101 sectors that hold
    // `dungeon_12B1.bin` (LBA 0x12B1..=0x1315 inside Track 02). Other
    // sectors (boot, intro, cutscene, error) must stay byte-identical
    // to the original.
    let cue_path = match locate_real_cue() {
        Some(c) => c,
        None => {
            eprintln!("skip: no roms/*.cue found");
            return;
        }
    };
    let translations_dir = PathBuf::from("assets/translations/scripts");
    if !translations_dir.join("raw").is_dir() {
        eprintln!("skip: assets/translations/scripts/raw/ missing");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let output_dir = tmp.path().join("out/build");

    let opts = BuildOptions {
        cue_path: cue_path.clone(),
        output_dir,
        track2_only: true,
        skip_text: false,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        translations_dir,
        include_stages: vec![pce_madou_1::script::translations::Stage::Raw],
        ..Default::default()
    };
    let artifacts = build::build(&opts).unwrap();

    let cue = CueSheet::from_path(&cue_path).unwrap();
    let track02 = cue
        .tracks
        .iter()
        .find(|t| t.number == 2)
        .expect("track 02 missing");
    let original = fs::read(&track02.file).unwrap();
    let rebuilt = fs::read(&artifacts.bin_path).unwrap();
    assert_eq!(original.len(), rebuilt.len());

    // Compute pregap so the LBA window matches the on-disk layout.
    let i01 = track02
        .indices
        .iter()
        .find(|i| i.number == 1)
        .map(|i| i.sector);
    let i00 = track02
        .indices
        .iter()
        .find(|i| i.number == 0)
        .map(|i| i.sector);
    let pregap = match (i00, i01) {
        (Some(a), Some(b)) => b.saturating_sub(a),
        _ => 0,
    };
    let dungeon_lba = pregap + 0x12B1;
    let dungeon_end_lba = dungeon_lba + 101;

    // Walk every byte. Anything outside the dungeon LBA window must
    // match. Inside, in raw-JP mode, the bytes must also match — the
    // round-trip target — but we keep it as a separate assertion so a
    // Korean-translation regression that breaks the second clause is
    // easy to recognise.
    let mut diff_inside = 0usize;
    let mut diff_outside = 0usize;
    for (i, (&a, &b)) in original.iter().zip(rebuilt.iter()).enumerate() {
        if a == b {
            continue;
        }
        let lba = (i / 2352) as u32;
        if (dungeon_lba..dungeon_end_lba).contains(&lba) {
            diff_inside += 1;
        } else {
            diff_outside += 1;
        }
    }
    assert_eq!(
        diff_outside, 0,
        "non-dungeon sectors must be untouched (got {diff_outside} differing bytes)"
    );
    assert_eq!(
        diff_inside, 0,
        "raw-JP round-trip must match inside dungeon too (got {diff_inside} bytes)"
    );
}

#[test]
fn raw_jp_only_region_filter() {
    // `--only-region 14` (5 entries, smallest region) should still
    // succeed and produce a strictly smaller modified-sector footprint
    // than the full build. The exact byte count varies per release of
    // the catalog; we only assert the modified-sectors invariant here.
    let cue_path = match locate_real_cue() {
        Some(c) => c,
        None => {
            eprintln!("skip: no roms/*.cue found");
            return;
        }
    };
    let translations_dir = PathBuf::from("assets/translations/scripts");
    if !translations_dir.join("raw").is_dir() {
        eprintln!("skip: assets/translations/scripts/raw/ missing");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let output_dir = tmp.path().join("out/build");

    let opts = BuildOptions {
        cue_path,
        output_dir,
        track2_only: true,
        skip_text: false,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        translations_dir,
        include_stages: vec![pce_madou_1::script::translations::Stage::Raw],
        only_regions: Some(vec![14]),
        ..Default::default()
    };
    let artifacts = build::build(&opts).unwrap();
    let text = artifacts.text_patch.expect("text patch did not run");
    assert_eq!(text.regions_built(), 1);
    // 21 filtered + 0 missing = 21 skipped
    assert_eq!(text.regions_skipped(), 21);
    // Region 14 is tiny so the rewrite still touches the whole 101-
    // sector dungeon block (the in-memory image is written back as a
    // single chunk for any non-zero patch). That matches the build
    // pipeline contract — the test mostly exists to guard against
    // accidental regressions of the `only_regions` filter.
    assert_eq!(artifacts.modified_sectors, 101);
}

#[test]
#[ignore = "PoC fixture replaced by general translation workflow (2026-04-28). \
            region_14 in_progress/ now contains regular Korean draft, not the \
            same-length SJIS-swap PoC artifact. Re-enable once the slot table \
            is populated and the build pipeline can re-encode Hangul into the \
            game's text encoding."]
fn poc_region_14_swap_changes_one_sector_only() {
    // PoC scenario: `assets/translations/scripts/in_progress/region_14.json`
    // swaps five SJIS color names with same-length replacements. With both
    // `in_progress` and `raw` stages on, the build should produce a Track 02
    // that differs from the original at exactly one sector (the region 14
    // payload sector, plus its EDC/ECC).
    //
    // Skips when `roms/` or the PoC fixture is absent (CI without the
    // upstream BIN).
    let cue_path = match locate_real_cue() {
        Some(c) => c,
        None => {
            eprintln!("skip: no roms/*.cue found");
            return;
        }
    };
    let translations_dir = PathBuf::from("assets/translations/scripts");
    let poc_path = translations_dir.join("in_progress/region_14.json");
    if !poc_path.exists() {
        eprintln!("skip: PoC region_14 fixture missing");
        return;
    }

    let cue = CueSheet::from_path(&cue_path).unwrap();
    let original_track2 = cue
        .tracks
        .iter()
        .find(|t| t.number == 2)
        .expect("track 02")
        .file
        .clone();

    let tmp = tempfile::tempdir().unwrap();
    let output_dir = tmp.path().join("out/build");

    let opts = BuildOptions {
        cue_path,
        output_dir: output_dir.clone(),
        track2_only: true,
        skip_text: false,
        skip_font: true,
        skip_graphics: true,
        skip_subtitles: true,
        skip_credits: true,
        translations_dir,
        include_stages: vec![
            pce_madou_1::script::translations::Stage::InProgress,
            pce_madou_1::script::translations::Stage::Raw,
        ],
        only_regions: Some(vec![14]),
        ..Default::default()
    };
    let artifacts = build::build(&opts).unwrap();

    // rom-diff vs the original Track 02. Only one sector should differ.
    let diff = pce_madou_1::disc::diff::diff_with_catalog(
        &original_track2,
        &artifacts.bin_path,
        225, // standard 3-second pre-gap for Track 02
    )
    .unwrap();
    assert_eq!(
        diff.changed_sectors.len(),
        1,
        "PoC must touch exactly one sector, got {}",
        diff.changed_sectors.len()
    );
    let change = &diff.changed_sectors[0];
    assert_eq!(
        change.base_label.as_deref(),
        Some("dungeon_12B1.bin"),
        "the changed sector must live inside dungeon_12B1.bin"
    );
}

#[test]
fn dry_run_creates_no_files() {
    let tmp = tempfile::tempdir().unwrap();
    let cue_path = stage_disc(tmp.path());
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
    let artifacts = build::build(&opts).unwrap();
    assert!(!artifacts.bin_path.exists());
    assert!(!artifacts.cue_path.exists());
    // Output dir should not contain anything build-related (it may not even exist).
    if output_dir.exists() {
        let n = fs::read_dir(&output_dir).map(|d| d.count()).unwrap_or(0);
        assert_eq!(n, 0);
    }
}
