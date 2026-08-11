//! End-to-end tests for the `build-poc-korean` command (Korean glyph hook
//! PoC). Real-disc tests skip when `roms/*.cue` is absent so a
//! fresh checkout still passes `cargo test`.

use std::fs;
use std::path::{Path, PathBuf};

use pce_madou_1::commands::build_poc_korean::{Args, run};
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

fn stage_synth_disc(tmp: &Path) -> PathBuf {
    let roms = tmp.join("roms");
    fs::create_dir_all(&roms).unwrap();

    fs::write(roms.join("track01.bin"), vec![0x42u8; 2352 * 4]).unwrap();
    fs::write(roms.join("track02.bin"), synth_data_bin(8)).unwrap();
    fs::write(roms.join("track03.bin"), vec![0x77u8; 2352 * 2]).unwrap();

    let cue_text = r#"CATALOG 0000000000000
FILE "track01.bin" BINARY
  TRACK 01 AUDIO
    INDEX 01 00:00:00
FILE "track02.bin" BINARY
  TRACK 02 MODE1/2352
    INDEX 00 00:00:00
    INDEX 01 00:03:00
FILE "track03.bin" BINARY
  TRACK 03 AUDIO
    INDEX 01 00:00:00
"#;
    let cue_path = roms.join("test.cue");
    fs::write(&cue_path, cue_text).unwrap();
    cue_path
}

fn locate_real_cue() -> Option<PathBuf> {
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

fn locate_font() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("assets/fonts/MaplestoryBold.ttf"),
        PathBuf::from("../assets/fonts/MaplestoryBold.ttf"),
        PathBuf::from("../../assets/fonts/MaplestoryBold.ttf"),
        PathBuf::from("../../../assets/fonts/MaplestoryBold.ttf"),
    ];
    candidates.into_iter().find(|p| p.exists())
}

fn locate_translations() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("assets/translations/scripts"),
        PathBuf::from("../assets/translations/scripts"),
        PathBuf::from("../../assets/translations/scripts"),
        PathBuf::from("../../../assets/translations/scripts"),
    ];
    candidates.into_iter().find(|p| p.join("raw").is_dir())
}

fn default_args(cue: PathBuf, output_dir: PathBuf, font: PathBuf, translations: PathBuf) -> Args {
    Args {
        font,
        character: '한',
        glyphs: None,
        map_message_poc: false,
        map_message_ko: None,
        storage_expansion_poc: false,
        representative_dialogue_poc: false,
        representative_dialogue_ko: None,
        representative_dialogue_entry_index: 3,
        trigger_lead: 0xF0,
        trigger_trail: 0x41,
        region_id: 14,
        hook_offset: None,
        bank10_glyph_sheet: false,
        cue: Some(cue),
        output_dir,
        translations,
        glyph_size: 16.0,
        glyph_threshold: 128,
        glyph_y_offset: 0,
        no_edc: false,
        no_ecc: false,
        dry_run: false,
        verbose: false,
    }
}

#[test]
fn poc_full_korean_pipeline_dry_run() {
    // Dry-run must complete the entire pipeline (load disc, render
    // glyph, encode hook, run text-patch, apply PoC patches, finalize)
    // and report success without writing any output.
    let cue_path = match locate_real_cue() {
        Some(c) => c,
        None => {
            eprintln!("skip: no roms/*.cue found; cargo test runs without disc fixtures");
            return;
        }
    };
    let font = match locate_font() {
        Some(f) => f,
        None => {
            eprintln!("skip: assets/fonts/MaplestoryBold.ttf missing");
            return;
        }
    };
    let translations = match locate_translations() {
        Some(t) => t,
        None => {
            eprintln!("skip: assets/translations/scripts/raw missing");
            return;
        }
    };

    let tmp = tempfile::tempdir().unwrap();
    let output_dir = tmp.path().join("out/build");

    let mut args = default_args(cue_path, output_dir.clone(), font, translations);
    args.dry_run = true;

    run(args).expect("dry-run pipeline must succeed");

    assert!(
        !output_dir.join("madou1_kr_poc.bin").exists(),
        "dry-run must not write bin"
    );
    assert!(
        !output_dir.join("madou1_kr_poc.cue").exists(),
        "dry-run must not write cue"
    );
}

#[test]
#[ignore = "slow: ~30s — full disc finalize. Run with --ignored."]
fn poc_full_korean_pipeline_writes_dungeon_zone() {
    // Full build: assert that the rebuilt Track 02 differs from the
    // original ONLY inside the dungeon_12B1 LBA window. Other sectors
    // (boot, intro, cutscene, error) must stay byte-identical.
    let cue_path = match locate_real_cue() {
        Some(c) => c,
        None => {
            eprintln!("skip: no roms/*.cue found");
            return;
        }
    };
    let font = match locate_font() {
        Some(f) => f,
        None => {
            eprintln!("skip: MaplestoryBold.ttf missing");
            return;
        }
    };
    let translations = match locate_translations() {
        Some(t) => t,
        None => {
            eprintln!("skip: translations missing");
            return;
        }
    };

    let cue = CueSheet::from_path(&cue_path).unwrap();
    let track02 = cue
        .tracks
        .iter()
        .find(|t| t.number == 2)
        .expect("track 02 missing");
    let original = fs::read(&track02.file).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let output_dir = tmp.path().join("out/build");

    let args = default_args(cue_path.clone(), output_dir.clone(), font, translations);
    run(args).expect("full pipeline must succeed");

    let bin_path = output_dir.join("madou1_kr_poc.bin");
    let cue_out = output_dir.join("madou1_kr_poc.cue");
    assert!(bin_path.exists(), "bin must be written");
    assert!(cue_out.exists(), "cue must be written");

    let rebuilt = fs::read(&bin_path).unwrap();
    assert_eq!(original.len(), rebuilt.len(), "bin lengths must match");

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

    let mut diff_outside = 0usize;
    let mut diff_inside = 0usize;
    for (i, (&a, &b)) in original.iter().zip(rebuilt.iter()).enumerate() {
        if a == b {
            continue;
        }
        let lba = (i / SECTOR_SIZE) as u32;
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
    assert!(
        diff_inside > 0,
        "PoC must produce at least some byte changes inside dungeon"
    );
}

#[test]
fn poc_missing_font_returns_error() {
    // A non-existent font path must produce a clear error from the
    // glyph renderer (wrapped via `with_context("load font: ...")`).
    let cue_path = match locate_real_cue() {
        Some(c) => c,
        None => {
            // Use a synthesized disc — the failure happens inside the
            // text-patch stage before the font is loaded if dungeon
            // can't be read, so we still want real disc when possible.
            // Synth disc lets us validate the error path on CI.
            let tmp = tempfile::tempdir().unwrap();
            let cue_path = stage_synth_disc(tmp.path());
            let output_dir = tmp.path().join("out/build");
            let args = default_args(
                cue_path,
                output_dir,
                PathBuf::from("/nonexistent/font.ttf"),
                PathBuf::from("assets/translations/scripts"),
            );
            let err = run(args).expect_err("must fail (synth disc + missing font)");
            let msg = format!("{err:#}");
            assert!(!msg.is_empty(), "error message must not be empty");
            return;
        }
    };
    let translations =
        locate_translations().unwrap_or_else(|| PathBuf::from("assets/translations/scripts"));

    let tmp = tempfile::tempdir().unwrap();
    let output_dir = tmp.path().join("out/build");

    let args = default_args(
        cue_path,
        output_dir,
        PathBuf::from("/nonexistent/definitely_not_a_font.ttf"),
        translations,
    );
    let err = run(args).expect_err("missing font must produce an error");
    let msg = format!("{err:#}");
    assert!(
        msg.to_lowercase().contains("font")
            || msg.contains("nonexistent")
            || msg.contains("definitely_not_a_font"),
        "error must mention font path; got: {msg}"
    );
}
