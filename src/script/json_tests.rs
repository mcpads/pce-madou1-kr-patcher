use super::*;
use serde_json::json;

#[test]
fn entry_from_json_roundtrips_with_text_field() {
    let v = json!({
        "index": 0,
        "indexes": [0],
        "ptr_value": "0x8123",
        "absolute_offset_in_dungeon": "0x18123",
        "text": "{end}",
    });
    let entry = entry_from_json(&v).expect("entry parses");
    assert_eq!(entry.order, 0);
    assert_eq!(entry.indexes, vec![0]);
    assert_eq!(entry.ptr_value, 0x8123);
    assert_eq!(entry.absolute_offset, 0x18123);
    assert_eq!(entry.tokens.len(), 1);
    match &entry.tokens[0].kind {
        TokenKind::Op { byte, .. } => assert_eq!(*byte, 0x0A),
        other => panic!("expected end op, got {other:?}"),
    }
}

#[test]
fn entry_from_json_prefers_ko_over_text() {
    // `ko` non-empty → use it. `text` is JP fallback.
    let v = json!({
        "index": 1,
        "indexes": [1, 2],
        "ptr_value": "0x8200",
        "ko": "안녕{end}",
        "text": "こんにちは{end}",
    });
    let entry = entry_from_json(&v).expect("entry parses");
    let text_decoded: Vec<&str> = entry
        .tokens
        .iter()
        .filter_map(|t| match &t.kind {
            TokenKind::Text { decoded, .. } => Some(decoded.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text_decoded, vec!["안녕"]);
}

#[test]
fn entry_from_json_falls_back_to_legacy_tokens() {
    // No `ko`/`text` — use the legacy `tokens[]` array form.
    let v = json!({
        "index": 7,
        "indexes": [7],
        "ptr_value": "0x9000",
        "tokens": [
            {
                "kind": "text",
                "value": "ABC",
                "raw_bytes": "41 42 43",
                "offset": "0x18000",
            },
            {
                "kind": "op",
                "name": "end",
                "byte": "0x0A",
                "offset": "0x18003",
            },
        ],
    });
    let entry = entry_from_json(&v).expect("entry parses");
    assert_eq!(entry.tokens.len(), 2);
    // raw_bytes for Text now lives inside the variant; `Token::raw` is
    // gone (Op / UnknownByte are trivially recoverable from `kind`).
    match &entry.tokens[0].kind {
        TokenKind::Text { decoded, raw_bytes } => {
            assert_eq!(decoded, "ABC");
            assert_eq!(raw_bytes, &vec![0x41, 0x42, 0x43]);
        }
        other => panic!("expected text token, got {other:?}"),
    }
    match &entry.tokens[1].kind {
        TokenKind::Op { byte, .. } => assert_eq!(*byte, 0x0A),
        other => panic!("expected op end, got {other:?}"),
    }
}

#[test]
fn entry_from_json_uses_tokens_before_text_when_ko_is_empty() {
    let v = json!({
        "index": 8,
        "indexes": [8],
        "ptr_value": "0x9002",
        "text": "SHOULD_NOT_USE{end}",
        "ko": "",
        "tokens": [
            {
                "kind": "text",
                "value": "あ",
                "raw_bytes": "82 A0",
                "offset": "0x18000",
            },
            {
                "kind": "op",
                "name": "end",
                "byte": "0x0A",
                "offset": "0x18002",
            },
        ],
    });
    let entry = entry_from_json(&v).expect("entry parses");
    match &entry.tokens[0].kind {
        TokenKind::Text { decoded, raw_bytes } => {
            assert_eq!(decoded, "あ");
            assert_eq!(raw_bytes, &vec![0x82, 0xA0]);
        }
        other => panic!("expected text token, got {other:?}"),
    }
}

#[test]
fn entry_from_json_rejects_missing_index() {
    let v = json!({
        "indexes": [0],
        "ptr_value": "0x8000",
        "text": "{end}",
    });
    let err = entry_from_json(&v).unwrap_err();
    assert!(
        err.to_string().contains("index"),
        "error should mention `index`, got: {err}"
    );
}

#[test]
fn entry_from_json_rejects_malformed_raw_bytes_hex() {
    let v = json!({
        "index": 0,
        "indexes": [0],
        "ptr_value": "0x8000",
        "raw_bytes_hex": "82 ZZ 0A",
        "text": "{end}",
    });
    let err = entry_from_json(&v).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("raw_bytes_hex"),
        "error should mention raw_bytes_hex, got: {msg}"
    );
}

#[test]
fn parse_hex_u8_accepts_0x_and_naked() {
    assert_eq!(parse_hex_u8("0x0A").unwrap(), 0x0A);
    assert_eq!(parse_hex_u8("0X0a").unwrap(), 0x0A);
    assert_eq!(parse_hex_u8(" 0A ").unwrap(), 0x0A);
    assert_eq!(parse_hex_u8("0a").unwrap(), 0x0A);
    assert!(parse_hex_u8("10").unwrap() == 0x10); // hex, NOT decimal
    assert!(parse_hex_u8("0xZZ").is_err());
}
