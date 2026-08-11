//! Tests for `TextEngineSpec` defaults, dispatch, and round-trip.

use super::*;

#[test]
fn default_spec_matches_analysis_doc() {
    // Numbers below come from docs/08_text_engine_analysis.md §3.1 / §3.2.
    let spec = TextEngineSpec::default();
    assert_eq!(spec.leftbox.width_px, 144);
    assert_eq!(spec.leftbox.height_px, 48);
    assert_eq!(spec.leftbox.max_chars_per_line, 9);
    assert_eq!(spec.leftbox.max_lines, 3);
    assert_eq!(spec.leftbox.default_advance_px, 16);

    assert_eq!(spec.rightbox.width_px, 144);
    assert_eq!(spec.rightbox.height_px, 48);
    assert_eq!(spec.rightbox.max_chars_per_line, 9);
    assert_eq!(spec.rightbox.max_lines, 3);

    assert_eq!(spec.centerbox.width_px, 304);
    assert_eq!(spec.centerbox.max_chars_per_line, 19);
    assert_eq!(spec.centerbox.max_lines, 3);

    assert_eq!(spec.op_byte_max, 0x32);
    assert_eq!(spec.region_payload_limit_default_bytes, 0x4000);
    assert!(!spec.emit_emulator_check_advisories);
}

#[test]
fn json_roundtrip() {
    let spec = TextEngineSpec::default();
    let s = spec.to_json_string().unwrap();
    let parsed: TextEngineSpec = serde_json::from_str(&s).unwrap();
    assert_eq!(spec.leftbox, parsed.leftbox);
    assert_eq!(spec.rightbox, parsed.rightbox);
    assert_eq!(spec.centerbox, parsed.centerbox);
    assert_eq!(spec.op_byte_max, parsed.op_byte_max);
    assert_eq!(
        spec.region_payload_limit_default_bytes,
        parsed.region_payload_limit_default_bytes
    );
}

#[test]
fn box_kind_dispatch() {
    let spec = TextEngineSpec::default();
    assert_eq!(spec.box_spec(BoxKind::Left).width_px, 144);
    assert_eq!(spec.box_spec(BoxKind::Right).width_px, 144);
    assert_eq!(spec.box_spec(BoxKind::Center).width_px, 304);
}

#[test]
fn op_byte_max_default_is_0x32() {
    assert_eq!(TextEngineSpec::default().op_byte_max, 0x32);
}

#[test]
fn box_kind_name() {
    assert_eq!(BoxKind::Left.name(), "left");
    assert_eq!(BoxKind::Right.name(), "right");
    assert_eq!(BoxKind::Center.name(), "center");
}

#[test]
fn from_json_path_loads_default_dump() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spec.json");
    let body = TextEngineSpec::default().to_json_string().unwrap();
    std::fs::write(&path, body).unwrap();
    let parsed = TextEngineSpec::from_json_path(&path).unwrap();
    assert_eq!(parsed.leftbox, TextEngineSpec::default().leftbox);
}
