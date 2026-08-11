//! End-to-end smoke test for the `check-glyphs` CLI.

use super::*;
use std::fs;
use tempfile::TempDir;

fn entry(index: u32, text: &str, ko: &str, token_value: &str) -> serde_json::Value {
    serde_json::json!({
        "index": index,
        "indexes": [index],
        "ptr_value": format!("0x{:04X}", 0x8000 + index),
        "absolute_offset_in_payload": "0x0",
        "absolute_offset_in_dungeon": "0x16000",
        "raw_bytes_hex": "",
        "text": text,
        "ko": ko,
        "status": "untranslated",
        "notes": "",
        "truncated": false,
        "tokens": [
            {"kind": "text", "value": token_value, "raw_bytes": "", "offset": "0x0"}
        ]
    })
}

#[test]
fn runs_against_dummy_translation_dir_with_empty_slot_table() {
    let tmp = TempDir::new().unwrap();
    let translations_dir = tmp.path().join("scripts");
    let raw_dir = translations_dir.join("raw");
    fs::create_dir_all(&raw_dir).unwrap();

    // Region 00 dummy with one entry containing two text tokens.
    let body = serde_json::json!({
        "region_id": 0,
        "label": "General script region 0",
        "entries": [
            {
                "index": 0,
                "indexes": [0],
                "ptr_value": "0x8000",
                "absolute_offset_in_payload": "0x0",
                "absolute_offset_in_dungeon": "0x16000",
                "raw_bytes_hex": "",
                "text": "",
                "ko": "",
                "status": "untranslated",
                "notes": "",
                "truncated": false,
                "tokens": [
                    {"kind": "op", "name": "centerbox", "byte": "0x02", "offset": "0x0"},
                    {"kind": "text", "value": "안녕하세요", "raw_bytes": "", "offset": "0x1"},
                    {"kind": "op", "name": "br", "byte": "0x03", "offset": "0x6"},
                    {"kind": "text", "value": "가", "raw_bytes": "", "offset": "0x7"},
                    {"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x9"}
                ]
            }
        ]
    });
    fs::write(
        raw_dir.join("region_00.json"),
        serde_json::to_string_pretty(&body).unwrap(),
    )
    .unwrap();

    // No slot table file at all → loader should treat it as empty.
    let args = Args {
        translations: translations_dir,
        include_stages: vec![],
        slot_table: tmp.path().join("does_not_exist.tsv"),
        emit_slot_table: None,
        font: "assets/fonts/MaplestoryBold.ttf".into(),
        fallback_font: None,
        check_render: false,
        only_region: vec![0],
        format: "json".to_string(),
        verbose: false,
    };
    // run() prints to stdout; here we just verify it doesn't error.
    run(args).unwrap();
}

#[test]
fn render_coverage_rejects_notdef_and_accepts_a_real_fallback() {
    let primary = Path::new("assets/fonts/neodgm.ttf");
    let fallback = Path::new("assets/fonts/MaplestoryBold.ttf");
    if !primary.exists() || !fallback.exists() {
        eprintln!("skip: project fonts unavailable");
        return;
    }

    let primary_only = check_render_coverage(&['℃'], primary, None).unwrap();
    assert_eq!(primary_only.empty_glyphs, vec!["℃"]);

    let with_fallback = check_render_coverage(&['℃'], primary, Some(fallback)).unwrap();
    assert!(with_fallback.empty_glyphs.is_empty());
    assert_eq!(with_fallback.nonempty_glyphs, 1);
}

#[test]
fn audit_document_counts_unique_unassigned() {
    let table = KoreanSlotTable::empty();
    let body = serde_json::json!({
        "entries": [
            entry(0, "", "", "가나"),
            entry(1, "", "", "가다")
        ]
    });
    let (entries, unique, unassigned) = audit_document(&body, &table).unwrap();
    assert_eq!(entries, 2);
    assert_eq!(unique, 3);
    assert_eq!(unassigned, vec!['가', '나', '다']);
}

#[test]
fn audit_document_counts_space_but_skips_ascii_control() {
    let table = KoreanSlotTable::empty();
    let body = serde_json::json!({
        "entries": [
            entry(0, "", "", " 가\t나")
        ]
    });
    let (_, unique, unassigned) = audit_document(&body, &table).unwrap();
    assert_eq!(unique, 3);
    assert_eq!(unassigned, vec![' ', '가', '나']);
}

#[test]
fn generated_slot_table_uses_one_byte_prefix_then_global_two_byte_ids() {
    let chars: Vec<char> = (0..78)
        .map(|idx| char::from_u32(0xAC00 + idx).unwrap())
        .collect();
    let table = build_generated_slot_table(&chars).unwrap();
    assert_eq!(table.len(), 78);
    assert_eq!(
        table.slot_for_char(chars[0]).unwrap().bytes,
        SlotBytes::OneByte(ONE_BYTE_SLOT_MIN)
    );
    assert_eq!(
        table.slot_for_char(chars[76]).unwrap().bytes,
        SlotBytes::OneByte(ONE_BYTE_SLOT_MAX)
    );
    assert_eq!(
        table.slot_for_char(chars[77]).unwrap().bytes,
        SlotBytes::TwoByte(two_byte_slot_for_index(77).unwrap())
    );
}

#[test]
fn generated_slot_table_labels_ascii_space() {
    let table = build_generated_slot_table(&[' ']).unwrap();
    let tsv = table.to_tsv_string();
    assert!(tsv.contains("U+0020\tSPACE"));
}

#[test]
fn audit_document_uses_ko_before_source_tokens() {
    let table = KoreanSlotTable::empty();
    let body = serde_json::json!({
        "entries": [
            entry(0, "赤{end}", "가나{end}", "赤")
        ]
    });
    let (_, unique, unassigned) = audit_document(&body, &table).unwrap();
    assert_eq!(unique, 2);
    assert_eq!(unassigned, vec!['가', '나']);
}
