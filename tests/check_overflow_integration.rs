//! Integration tests for `cargo run -- check-overflow`
//! (`pce_madou_1::commands::check_overflow::run`).
//!
//! Coverage:
//! 1. Stage priority — `complete/` wins over `in_progress/` when both
//!    contain a region JSON.
//! 2. `--use-dump` bypasses the translation lookup even if a stage JSON
//!    is present.
//! 3. Text format renders region header, per-region summary, and the
//!    final aggregate `summary:` line.
//! 4. JSON format produces valid, array-shaped JSON parseable by serde.
//! 5. With no inputs at all, `run` prints the "no input data found"
//!    advisory instead of failing.

use std::fs;
use std::path::{Path, PathBuf};

use pce_madou_1::commands::check_overflow::{self, Args};
use serde_json::Value;
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Synthesize a minimal but schema-valid `region_NN.json` for the given
/// region id. The single entry uses the inline `text` form (`"{end}"`
/// after one Hangul char) so `script::json::entries_from_json` will
/// route through `inline_to_tokens`. Pointer/offset detail is fudged —
/// the overflow simulator only walks `tokens`.
fn synth_region_json(region_id: u8, text: &str) -> String {
    let body = serde_json::json!({
        "region_id": region_id,
        "label": format!("synthetic region {region_id}"),
        "payload_base": "0x16000",
        "pointer_table_offset": "0x16000",
        "pointer_count": 1,
        "pointer_base": "0x8000",
        "entries": [
            {
                "index": 0,
                "indexes": [0],
                "ptr_value": "0x8000",
                "absolute_offset_in_payload": "0x0",
                "absolute_offset_in_dungeon": "0x16000",
                "raw_bytes_hex": "0A",
                "text": text,
                "ko": "",
                "status": "untranslated",
                "notes": "",
                "truncated": false
            }
        ]
    });
    serde_json::to_string_pretty(&body).unwrap()
}

fn synth_region_chunk_json(
    region_id: u8,
    chunk_index: u8,
    chunk_total: u8,
    entry_index: u32,
    text: &str,
) -> String {
    let body = serde_json::json!({
        "region_id": region_id,
        "label": format!("synthetic region {region_id}"),
        "payload_base": "0x16000",
        "pointer_table_offset": "0x16000",
        "pointer_count": 2,
        "pointer_base": "0x8000",
        "chunk_index": chunk_index,
        "chunk_total": chunk_total,
        "entries": [
            {
                "index": entry_index,
                "indexes": [entry_index],
                "ptr_value": format!("0x{:04X}", 0x8000 + entry_index),
                "absolute_offset_in_payload": "0x0",
                "absolute_offset_in_dungeon": "0x16000",
                "raw_bytes_hex": "0A",
                "text": text,
                "ko": "",
                "status": "untranslated",
                "notes": "",
                "truncated": false
            }
        ]
    });
    serde_json::to_string_pretty(&body).unwrap()
}

/// Build a baseline `Args` struct that points every fallback path at a
/// non-existent location inside `temp`. Tests then override the fields
/// they actually care about.
fn baseline_args(temp: &Path) -> Args {
    Args {
        translations: temp.join("translations"),
        include_stages: vec![
            "complete".into(),
            "needs_human_review".into(),
            "needs_review".into(),
            "in_progress".into(),
            "raw".into(),
        ],
        spec: None,
        only_region: vec![14],
        format: "text".into(),
        output: Some(temp.join("report.txt")),
        verbose: false,
        use_dump: false,
        dump_dir: temp.join("nonexistent_dump"),
        dungeon: temp.join("nonexistent_dungeon.bin"),
    }
}

/// Place a region JSON under `<translations>/<stage>/region_NN.json`.
fn place_stage_region(translations: &Path, stage: &str, region_id: u8, body: &str) -> PathBuf {
    let dir = translations.join(stage);
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("region_{region_id:02}.json"));
    fs::write(&p, body).unwrap();
    p
}

fn place_stage_chunk(
    translations: &Path,
    stage: &str,
    region_id: u8,
    chunk_index: u8,
    body: &str,
) -> PathBuf {
    let dir = translations.join(stage);
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("region_{region_id:02}_{chunk_index:02}.json"));
    fs::write(&p, body).unwrap();
    p
}

// ---------------------------------------------------------------------------
// 1. Stage priority — `complete/` wins over `in_progress/`
// ---------------------------------------------------------------------------

#[test]
fn overflow_translation_stage_priority() {
    let temp = TempDir::new().unwrap();
    let translations = temp.path().join("translations");

    // Distinguish the two stages by the entry text — the rendered
    // report's `source:` label tells us which file was loaded.
    place_stage_region(
        &translations,
        "complete",
        14,
        &synth_region_json(14, "완성{end}"),
    );
    place_stage_region(
        &translations,
        "in_progress",
        14,
        &synth_region_json(14, "초안{end}"),
    );

    let mut args = baseline_args(temp.path());
    args.translations = translations;
    let report_path = args.output.clone().unwrap();
    check_overflow::run(args).unwrap();

    let body = fs::read_to_string(&report_path).unwrap();
    assert!(
        body.contains("source: complete/region_14.json"),
        "expected complete/ to win priority, got:\n{body}"
    );
    assert!(
        !body.contains("source: in_progress/region_14.json"),
        "in_progress/ should have been skipped:\n{body}"
    );
}

#[test]
fn overflow_loads_chunked_stage_region() {
    let temp = TempDir::new().unwrap();
    let translations = temp.path().join("translations");
    place_stage_chunk(
        &translations,
        "needs_review",
        0,
        1,
        &synth_region_chunk_json(0, 1, 2, 0, "첫째{end}"),
    );
    place_stage_chunk(
        &translations,
        "needs_review",
        0,
        2,
        &synth_region_chunk_json(0, 2, 2, 1, "둘째{end}"),
    );

    let mut args = baseline_args(temp.path());
    args.translations = translations;
    args.only_region = vec![0];
    let report_path = args.output.clone().unwrap();
    check_overflow::run(args).unwrap();

    let body = fs::read_to_string(&report_path).unwrap();
    assert!(
        body.contains("source: needs_review/region_00_01.json"),
        "expected first chunk source label, got:\n{body}"
    );
    assert!(
        body.contains("2 entries"),
        "expected merged chunks to expose two entries, got:\n{body}"
    );
    assert!(
        !body.contains("<reparsed dungeon>"),
        "chunked stage input should not fall back to dungeon reparse:\n{body}"
    );
}

// ---------------------------------------------------------------------------
// 2. `--use-dump` skips translation stages
// ---------------------------------------------------------------------------

#[test]
fn overflow_use_dump_skips_stages() {
    let temp = TempDir::new().unwrap();
    let translations = temp.path().join("translations");
    let dump_dir = temp.path().join("scripts_dump");
    fs::create_dir_all(&dump_dir).unwrap();

    // Stage JSON exists but should be ignored under `--use-dump`.
    place_stage_region(
        &translations,
        "complete",
        14,
        &synth_region_json(14, "완성{end}"),
    );
    fs::write(
        dump_dir.join("region_14.json"),
        synth_region_json(14, "덤프{end}"),
    )
    .unwrap();

    let mut args = baseline_args(temp.path());
    args.translations = translations;
    args.dump_dir = dump_dir;
    args.use_dump = true;
    let report_path = args.output.clone().unwrap();
    check_overflow::run(args).unwrap();

    let body = fs::read_to_string(&report_path).unwrap();
    assert!(
        body.contains("source: <dump>/region_14.json"),
        "--use-dump should pull from dump_dir, got:\n{body}"
    );
    assert!(
        !body.contains("source: complete/region_14.json"),
        "stage should have been bypassed:\n{body}"
    );
}

// ---------------------------------------------------------------------------
// 3. Text format output sanity
// ---------------------------------------------------------------------------

#[test]
fn overflow_text_format_output() {
    let temp = TempDir::new().unwrap();
    let translations = temp.path().join("translations");
    place_stage_region(
        &translations,
        "complete",
        14,
        &synth_region_json(14, "테스트{end}"),
    );

    let mut args = baseline_args(temp.path());
    args.translations = translations;
    args.format = "text".into();
    let report_path = args.output.clone().unwrap();
    check_overflow::run(args).unwrap();

    let body = fs::read_to_string(&report_path).unwrap();
    // Region header line in `render_text_report` always emits
    // "region NN (label, source: ...)".
    assert!(
        body.contains("region 14"),
        "expected region 14 header, got:\n{body}"
    );
    assert!(
        body.contains("entries"),
        "expected entries count line, got:\n{body}"
    );
    // Final aggregate line.
    assert!(
        body.contains("summary:"),
        "expected aggregate summary, got:\n{body}"
    );
}

// ---------------------------------------------------------------------------
// 4. JSON format output sanity
// ---------------------------------------------------------------------------

#[test]
fn overflow_json_format_output() {
    let temp = TempDir::new().unwrap();
    let translations = temp.path().join("translations");
    place_stage_region(
        &translations,
        "complete",
        14,
        &synth_region_json(14, "테스트{end}"),
    );

    let mut args = baseline_args(temp.path());
    args.translations = translations;
    args.format = "json".into();
    args.output = Some(temp.path().join("report.json"));
    let report_path = args.output.clone().unwrap();
    check_overflow::run(args).unwrap();

    let body = fs::read_to_string(&report_path).unwrap();
    let v: Value =
        serde_json::from_str(&body).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{body}"));
    let arr = v.as_array().expect("root must be array");
    assert_eq!(arr.len(), 1, "expected exactly one region report");
    let report = &arr[0];
    assert_eq!(
        report.get("region_id").and_then(Value::as_u64),
        Some(14),
        "region_id mismatch in {report}"
    );
    assert!(
        report.get("entries").and_then(Value::as_array).is_some(),
        "entries[] missing in {report}"
    );
}

// ---------------------------------------------------------------------------
// 5. No inputs available — emit advisory instead of erroring out
// ---------------------------------------------------------------------------

#[test]
fn overflow_no_input_returns_message() {
    let temp = TempDir::new().unwrap();
    // Don't create any of: translations/, dump dir, dungeon.bin.
    let args = baseline_args(temp.path());
    let report_path = args.output.clone().unwrap();
    check_overflow::run(args).unwrap();

    let body = fs::read_to_string(&report_path).unwrap();
    assert!(
        body.contains("no input data found"),
        "expected friendly advisory, got:\n{body}"
    );
}
