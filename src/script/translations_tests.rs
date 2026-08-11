//! Tests for the five-stage translation loader.

use super::*;
use std::fs;
use tempfile::TempDir;

/// Helper: create the five stage folders under a fresh temp dir.
fn make_stages() -> (TempDir, StageDirs) {
    let dir = TempDir::new().unwrap();
    let stages = StageDirs::under(dir.path());
    for s in Stage::all() {
        fs::create_dir_all(stages.dir_for(s)).unwrap();
    }
    (dir, stages)
}

fn write_region(stages: &StageDirs, stage: Stage, region_id: u8, marker: &str) {
    let body = serde_json::json!({
        "region_id": region_id,
        "marker": marker,
        "entries": [],
    });
    let path = stages.region_path(stage, region_id);
    fs::write(&path, serde_json::to_string_pretty(&body).unwrap()).unwrap();
}

#[test]
fn stage_priority_complete_over_raw() {
    let (_tmp, stages) = make_stages();
    write_region(&stages, Stage::Raw, 0, "raw");
    write_region(&stages, Stage::Complete, 0, "complete");

    let t = load_translation(&stages, 0, &[]).unwrap();
    assert_eq!(t.stage, Stage::Complete);
    assert_eq!(t.document["marker"], "complete");
}

#[test]
fn stage_priority_walks_descending() {
    let (_tmp, stages) = make_stages();
    write_region(&stages, Stage::Raw, 5, "raw");
    write_region(&stages, Stage::InProgress, 5, "in_progress");
    write_region(&stages, Stage::NeedsReview, 5, "needs_review");

    let t = load_translation(&stages, 5, &[]).unwrap();
    assert_eq!(t.stage, Stage::NeedsReview);
}

#[test]
fn include_filter_excludes_higher_priorities() {
    let (_tmp, stages) = make_stages();
    write_region(&stages, Stage::Raw, 1, "raw");
    write_region(&stages, Stage::Complete, 1, "complete");

    // Only allow `raw` — complete should be ignored even though it exists.
    let t = load_translation(&stages, 1, &[Stage::Raw]).unwrap();
    assert_eq!(t.stage, Stage::Raw);
    assert_eq!(t.document["marker"], "raw");
}

#[test]
fn stage_dirs_under_basedir() {
    let base = std::path::PathBuf::from("/tmp/pce_madou_1_translations");
    let stages = StageDirs::under(&base);
    assert_eq!(stages.raw, base.join("raw"));
    assert_eq!(stages.in_progress, base.join("in_progress"));
    assert_eq!(stages.needs_review, base.join("needs_review"));
    assert_eq!(stages.needs_human_review, base.join("needs_human_review"));
    assert_eq!(stages.complete, base.join("complete"));
    assert_eq!(
        stages.region_path(Stage::Complete, 7),
        base.join("complete").join("region_07.json")
    );
}

#[test]
fn missing_region_returns_specific_error() {
    let (_tmp, stages) = make_stages();
    let err = load_translation(&stages, 0, &[]).unwrap_err();
    match err {
        LoadError::MissingRegion { region_id } => assert_eq!(region_id, 0),
        other => panic!("expected MissingRegion, got {other:?}"),
    }
}

#[test]
fn malformed_json_surfaces_distinct_error() {
    let (_tmp, stages) = make_stages();
    let path = stages.region_path(Stage::Raw, 4);
    fs::write(&path, "{ not really json").unwrap();
    let err = load_translation(&stages, 4, &[]).unwrap_err();
    match err {
        LoadError::Json { path: p, .. } => assert_eq!(p, path),
        other => panic!("expected Json error, got {other:?}"),
    }
}

#[test]
fn stage_from_name_round_trip() {
    for s in Stage::all() {
        assert_eq!(Stage::from_name(s.dir_name()), Some(s));
    }
    assert_eq!(Stage::from_name("not_a_stage"), None);
}

#[test]
fn complete_stage_requires_every_entry_to_be_approved() {
    let document = serde_json::json!({
        "entries": [
            { "index": 0, "status": "complete" },
            { "index": 1, "status": "needs_review" },
        ]
    });

    let err = validate_stage_entry_statuses(Stage::Complete, &document).unwrap_err();
    assert!(err.to_string().contains("entry 1"));
    assert!(err.to_string().contains("needs_review"));
}

#[test]
fn complete_stage_rejects_missing_entry_status() {
    let document = serde_json::json!({ "entries": [{ "index": 7 }] });
    let err = validate_stage_entry_statuses(Stage::Complete, &document).unwrap_err();
    assert!(err.to_string().contains("<missing>"));
}

#[test]
fn complete_stage_accepts_fully_approved_entries() {
    let document = serde_json::json!({
        "entries": [
            { "index": 0, "status": "complete" },
            { "index": 1, "status": "complete" },
        ]
    });
    validate_stage_entry_statuses(Stage::Complete, &document).unwrap();
}

#[test]
fn preview_stage_allows_mixed_entry_statuses() {
    let document = serde_json::json!({
        "entries": [
            { "index": 0, "status": "needs_review" },
            { "index": 1, "status": "needs_human_review" },
        ]
    });
    validate_stage_entry_statuses(Stage::NeedsReview, &document).unwrap();
}

// ---------------------------------------------------------------------------
// Chunked region tests
// ---------------------------------------------------------------------------

/// Helper: write one chunk file. `total` may be `None` for the
/// single-chunk fast path (no `_NN` suffix).
fn write_chunk(
    stages: &StageDirs,
    stage: Stage,
    region_id: u8,
    chunk: Option<u16>,
    total: Option<u16>,
    entry_indexes: &[u32],
) {
    let entries: Vec<_> = entry_indexes
        .iter()
        .map(|&i| serde_json::json!({ "index": i }))
        .collect();
    let mut body = serde_json::json!({
        "region_id": region_id,
        "label": "fixture",
        "payload_base": "0x18000",
        "pointer_table_offset": "0x16000",
        "pointer_count": 5,
        "pointer_base": "0x8000",
        "entries": entries,
    });
    if let (Some(idx), Some(tot)) = (chunk, total) {
        body["chunk_index"] = serde_json::json!(idx);
        body["chunk_total"] = serde_json::json!(tot);
    }
    let name = match chunk {
        None => format!("region_{region_id:02}.json"),
        Some(idx) => format!("region_{region_id:02}_{idx:02}.json"),
    };
    let path = stages.dir_for(stage).join(name);
    fs::write(&path, serde_json::to_string_pretty(&body).unwrap()).unwrap();
}

#[test]
fn chunk_paths_returns_sorted_by_index() {
    let (_tmp, stages) = make_stages();
    write_chunk(&stages, Stage::Raw, 7, Some(3), Some(3), &[64, 65]);
    write_chunk(&stages, Stage::Raw, 7, Some(1), Some(3), &[0, 1]);
    write_chunk(&stages, Stage::Raw, 7, Some(2), Some(3), &[32, 33]);

    let paths = stages.region_chunk_paths(Stage::Raw, 7).unwrap();
    assert_eq!(paths.len(), 3);
    assert!(paths[0].to_string_lossy().ends_with("region_07_01.json"));
    assert!(paths[1].to_string_lossy().ends_with("region_07_02.json"));
    assert!(paths[2].to_string_lossy().ends_with("region_07_03.json"));
}

#[test]
fn chunk_paths_ignores_unrelated_files() {
    let (_tmp, stages) = make_stages();
    write_chunk(&stages, Stage::Raw, 3, Some(1), Some(2), &[0]);
    // Decoys: different region, single-file form, garbage.
    write_chunk(&stages, Stage::Raw, 4, Some(1), Some(1), &[0]);
    fs::write(stages.dir_for(Stage::Raw).join("region_03.json"), "{}").unwrap();
    fs::write(stages.dir_for(Stage::Raw).join("notes.md"), "not json").unwrap();
    fs::write(stages.dir_for(Stage::Raw).join("region_03_xx.json"), "{}").unwrap();

    let paths = stages.region_chunk_paths(Stage::Raw, 3).unwrap();
    assert_eq!(paths.len(), 1);
    assert!(paths[0].to_string_lossy().ends_with("region_03_01.json"));
}

#[test]
fn load_translation_merges_chunks_in_order() {
    let (_tmp, stages) = make_stages();
    // Three chunks for region 9, written out of order.
    write_chunk(&stages, Stage::Raw, 9, Some(2), Some(3), &[32, 33]);
    write_chunk(&stages, Stage::Raw, 9, Some(1), Some(3), &[0, 1]);
    write_chunk(&stages, Stage::Raw, 9, Some(3), Some(3), &[64]);

    let t = load_translation(&stages, 9, &[]).unwrap();
    let entries = t.document["entries"].as_array().unwrap();
    let indexes: Vec<u64> = entries
        .iter()
        .map(|e| e["index"].as_u64().unwrap())
        .collect();
    assert_eq!(indexes, vec![0, 1, 32, 33, 64]);
    // Merged document drops chunk metadata.
    assert!(t.document.get("chunk_index").is_none());
    assert!(t.document.get("chunk_total").is_none());
    // Shared metadata propagated from chunks.
    assert_eq!(t.document["region_id"], 9);
    assert_eq!(t.document["pointer_count"], 5);
}

#[test]
fn single_file_takes_precedence_over_chunks_in_same_stage() {
    let (_tmp, stages) = make_stages();
    // Both forms in the same stage — single-file wins (matches the
    // resolver's "single first, chunks as fallback" policy).
    write_region(&stages, Stage::Raw, 2, "single");
    write_chunk(&stages, Stage::Raw, 2, Some(1), Some(1), &[100]);

    let t = load_translation(&stages, 2, &[]).unwrap();
    assert_eq!(t.document["marker"], "single");
}

#[test]
fn chunk_metadata_mismatch_raises_schema_error() {
    let (_tmp, stages) = make_stages();
    write_chunk(&stages, Stage::Raw, 6, Some(1), Some(2), &[0]);
    // Second chunk disagrees on pointer_count.
    let body = serde_json::json!({
        "region_id": 6,
        "label": "fixture",
        "payload_base": "0x18000",
        "pointer_table_offset": "0x16000",
        "pointer_count": 99, // mismatched on purpose
        "pointer_base": "0x8000",
        "chunk_index": 2,
        "chunk_total": 2,
        "entries": [{ "index": 32 }],
    });
    fs::write(
        stages.dir_for(Stage::Raw).join("region_06_02.json"),
        serde_json::to_string_pretty(&body).unwrap(),
    )
    .unwrap();

    let err = load_translation(&stages, 6, &[]).unwrap_err();
    match err {
        LoadError::Schema { reason, .. } => {
            assert!(reason.contains("pointer_count"));
        }
        other => panic!("expected Schema error, got {other:?}"),
    }
}

#[test]
fn higher_priority_stage_with_chunks_beats_lower_with_single_file() {
    let (_tmp, stages) = make_stages();
    write_region(&stages, Stage::Raw, 11, "raw_single");
    write_chunk(&stages, Stage::Complete, 11, Some(1), Some(2), &[0, 1]);
    write_chunk(&stages, Stage::Complete, 11, Some(2), Some(2), &[2]);

    let t = load_translation(&stages, 11, &[]).unwrap();
    assert_eq!(t.stage, Stage::Complete);
    assert_eq!(t.document["entries"].as_array().unwrap().len(), 3);
}
