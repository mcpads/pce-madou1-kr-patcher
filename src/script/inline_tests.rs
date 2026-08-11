//! Round-trip tests for inline notation (`tokens ↔ "赤{end}"`).

use super::*;
use crate::script::parse::{Token, TokenKind, pack_params};

fn t_text(s: &str) -> Token {
    Token {
        kind: TokenKind::Text {
            decoded: s.to_string(),
            raw_bytes: Vec::new(),
        },
        offset: 0,
    }
}

fn t_op(byte: u8, _name: &'static str, params: Vec<u8>) -> Token {
    let (buf, len) = pack_params(&params);
    Token {
        kind: TokenKind::Op {
            byte,
            params: buf,
            params_len: len,
        },
        offset: 0,
    }
}

fn t_unk(byte: u8) -> Token {
    Token {
        kind: TokenKind::UnknownByte { byte },
        offset: 0,
    }
}

#[test]
fn empty_stream() {
    assert_eq!(tokens_to_inline(&[]), "");
    assert_eq!(inline_to_tokens("").unwrap().len(), 0);
}

#[test]
fn pure_text() {
    let tokens = vec![t_text("赤いリンゴ")];
    let s = tokens_to_inline(&tokens);
    assert_eq!(s, "赤いリンゴ");
    let round = inline_to_tokens(&s).unwrap();
    assert_eq!(round.len(), 1);
    match &round[0].kind {
        TokenKind::Text { decoded, .. } => assert_eq!(decoded, "赤いリンゴ"),
        _ => panic!("expected text"),
    }
}

#[test]
fn op_no_params() {
    let tokens = vec![t_op(0x0A, "end", vec![])];
    assert_eq!(tokens_to_inline(&tokens), "{end}");
    let round = inline_to_tokens("{end}").unwrap();
    assert_eq!(round.len(), 1);
    match &round[0].kind {
        kind @ TokenKind::Op { byte, .. } => {
            assert_eq!(*byte, 0x0A);
            assert_eq!(crate::script::region::op_name(*byte), Some("end"));
            assert_eq!(kind.op_params(), Some(&[][..]));
        }
        _ => panic!("expected op"),
    }
}

#[test]
fn op_with_one_byte_param() {
    let tokens = vec![t_op(0x04, "delay", vec![0xF0])];
    assert_eq!(tokens_to_inline(&tokens), "{delay:F0}");
    let round = inline_to_tokens("{delay:F0}").unwrap();
    match &round[0].kind {
        kind @ TokenKind::Op { byte, .. } => {
            assert_eq!(*byte, 0x04);
            assert_eq!(kind.op_params(), Some(&[0xF0u8][..]));
        }
        _ => panic!("expected op"),
    }
}

#[test]
fn op_with_two_byte_param() {
    let tokens = vec![t_op(0x2C, "jump", vec![0x12, 0x34])];
    assert_eq!(tokens_to_inline(&tokens), "{jump:1234}");
    let round = inline_to_tokens("{jump:1234}").unwrap();
    match &round[0].kind {
        kind @ TokenKind::Op { byte, .. } => {
            assert_eq!(*byte, 0x2C);
            assert_eq!(kind.op_params(), Some(&[0x12u8, 0x34][..]));
        }
        _ => panic!("expected op"),
    }
}

#[test]
fn unknown_byte_marker() {
    let tokens = vec![t_unk(0x55)];
    assert_eq!(tokens_to_inline(&tokens), "{0x55}");
    let round = inline_to_tokens("{0x55}").unwrap();
    match &round[0].kind {
        TokenKind::UnknownByte { byte } => assert_eq!(*byte, 0x55),
        _ => panic!("expected unknown_byte"),
    }
}

#[test]
fn realistic_dialogue_round_trip() {
    // "赤いリンゴ{br}おいしい！{delay:1E}{end}"
    let original = vec![
        t_text("赤いリンゴ"),
        t_op(0x03, "br", vec![]),
        t_text("おいしい！"),
        t_op(0x04, "delay", vec![0x1E]),
        t_op(0x0A, "end", vec![]),
    ];
    let s = tokens_to_inline(&original);
    assert_eq!(s, "赤いリンゴ{br}おいしい！{delay:1E}{end}");
    let round = inline_to_tokens(&s).unwrap();
    assert_eq!(round.len(), original.len());
    for (a, b) in original.iter().zip(round.iter()) {
        match (&a.kind, &b.kind) {
            (TokenKind::Text { decoded: da, .. }, TokenKind::Text { decoded: db, .. }) => {
                assert_eq!(da, db)
            }
            (ka @ TokenKind::Op { byte: ba, .. }, kb @ TokenKind::Op { byte: bb, .. }) => {
                assert_eq!(ba, bb);
                assert_eq!(ka.op_params(), kb.op_params());
            }
            _ => panic!("kind mismatch"),
        }
    }
}

#[test]
fn korean_text_round_trip() {
    // 한글 번역 시 사용될 형태.
    let tokens = vec![
        t_text("빨간 사과"),
        t_op(0x03, "br", vec![]),
        t_text("맛있어!"),
        t_op(0x0A, "end", vec![]),
    ];
    let s = tokens_to_inline(&tokens);
    assert_eq!(s, "빨간 사과{br}맛있어!{end}");
    let round = inline_to_tokens(&s).unwrap();
    assert_eq!(round.len(), 4);
}

#[test]
fn op_by_raw_byte_for_silent_catalogue() {
    // op_2E 는 catalogue 에 'op2E' 로 등록되어 있음.
    let tokens = vec![t_op(0x2E, "op2E", vec![])];
    let s = tokens_to_inline(&tokens);
    assert_eq!(s, "{op2E}");
    let round = inline_to_tokens(&s).unwrap();
    match &round[0].kind {
        TokenKind::Op { byte, .. } => assert_eq!(*byte, 0x2E),
        _ => panic!("expected op"),
    }
}

#[test]
fn op_raw_byte_form() {
    // {op:HH} 형태로도 받아야 함 (catalogue 에 없는 op 대비).
    let round = inline_to_tokens("{op:0A}").unwrap();
    match &round[0].kind {
        TokenKind::Op { byte, .. } => assert_eq!(*byte, 0x0A),
        _ => panic!("expected op"),
    }
}

#[test]
fn op_raw_byte_form_with_params() {
    let round = inline_to_tokens("{op:04:F0}").unwrap();
    match &round[0].kind {
        kind @ TokenKind::Op { byte, .. } => {
            assert_eq!(*byte, 0x04);
            assert_eq!(kind.op_params(), Some(&[0xF0u8][..]));
        }
        _ => panic!("expected op"),
    }
}

#[test]
fn unterminated_brace_errors() {
    assert!(inline_to_tokens("{end").is_err());
    assert!(inline_to_tokens("hello{br").is_err());
}

#[test]
fn unknown_op_name_errors() {
    let err = inline_to_tokens("{nonexistent_op}").unwrap_err();
    assert!(err.to_string().contains("unknown op"));
}

#[test]
fn wrong_param_count_errors() {
    // delay needs 1 byte
    let err = inline_to_tokens("{delay}").unwrap_err();
    assert!(err.to_string().contains("expects"));

    // jump needs 2 bytes (4 hex digits)
    let err = inline_to_tokens("{jump:12}").unwrap_err();
    assert!(err.to_string().contains("expects"));
}

#[test]
fn odd_length_param_hex_errors() {
    let err = inline_to_tokens("{delay:F}").unwrap_err();
    assert!(err.to_string().contains("odd length"));
}

// ----- Domain-error variant matching ---------------------------------------
// These tests pin the *kind* of failure rather than just its `Display`
// string, so refactors that accidentally collapse two error paths get
// caught (e.g. someone re-routing `{}` through the same path as
// `{nonexistent}` would change the variant from `EmptyMarker` to
// `UnknownOp`).

#[test]
fn err_unterminated_marker_variant() {
    match inline_to_tokens("hello{br").unwrap_err() {
        InlineError::UnterminatedMarker { seen } => assert_eq!(seen, "br"),
        other => panic!("expected UnterminatedMarker, got {other:?}"),
    }
}

#[test]
fn err_empty_marker_variant() {
    match inline_to_tokens("{}").unwrap_err() {
        InlineError::EmptyMarker => {}
        other => panic!("expected EmptyMarker, got {other:?}"),
    }
}

#[test]
fn err_unknown_op_variant() {
    match inline_to_tokens("{nonexistent_op}").unwrap_err() {
        InlineError::UnknownOp { name, marker } => {
            assert_eq!(name, "nonexistent_op");
            assert_eq!(marker, "nonexistent_op");
        }
        other => panic!("expected UnknownOp, got {other:?}"),
    }
}

#[test]
fn err_arity_mismatch_named_variant() {
    // {delay} omits the required 1-byte param.
    match inline_to_tokens("{delay}").unwrap_err() {
        InlineError::ArityMismatch {
            name,
            byte,
            expected,
            actual,
        } => {
            assert_eq!(name.as_deref(), Some("delay"));
            assert_eq!(byte, 0x04);
            assert_eq!(expected, 1);
            assert_eq!(actual, 0);
        }
        other => panic!("expected ArityMismatch, got {other:?}"),
    }
}

#[test]
fn err_arity_mismatch_raw_variant() {
    // {op:04} (delay) without the required 1-byte param — `name`
    // should be `None` because the raw form was used.
    match inline_to_tokens("{op:04}").unwrap_err() {
        InlineError::ArityMismatch {
            name,
            byte,
            expected,
            actual,
        } => {
            assert!(name.is_none(), "raw {{op:HH}} form must yield name=None");
            assert_eq!(byte, 0x04);
            assert_eq!(expected, 1);
            assert_eq!(actual, 0);
        }
        other => panic!("expected ArityMismatch, got {other:?}"),
    }
}

#[test]
fn err_odd_param_hex_variant() {
    match inline_to_tokens("{delay:F}").unwrap_err() {
        InlineError::OddParamHex { byte, hex } => {
            assert_eq!(byte, 0x04);
            assert_eq!(hex, "F");
        }
        other => panic!("expected OddParamHex, got {other:?}"),
    }
}

#[test]
fn all_22_region_dump_round_trips() {
    // 자동 검증: raw dump 의 모든 entry 의 tokens 가 inline → parse →
    // tokens 으로 round-trip 되는지. dump 파일이 없으면 skip.
    use serde_json::Value;
    use std::fs;
    use std::path::PathBuf;

    let raw_dir = PathBuf::from("assets/translations/scripts/raw");
    if !raw_dir.exists() {
        return;
    }
    let mut total_entries = 0usize;
    let entries_iter = match fs::read_dir(&raw_dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries_iter.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let body = fs::read_to_string(&path).unwrap();
        let doc: Value = serde_json::from_str(&body).unwrap();
        let arr = match doc.get("entries").and_then(Value::as_array) {
            Some(a) => a,
            None => continue,
        };
        for ent in arr {
            let tok_arr = match ent.get("tokens").and_then(Value::as_array) {
                Some(a) => a,
                None => continue,
            };
            // Reconstruct minimal tokens (only kind matters for inline).
            let mut tokens = Vec::new();
            for t in tok_arr {
                let kind = t.get("kind").and_then(Value::as_str).unwrap();
                match kind {
                    "text" => tokens.push(t_text(t.get("value").and_then(Value::as_str).unwrap())),
                    "op" => {
                        let byte_s = t.get("byte").and_then(Value::as_str).unwrap();
                        let byte =
                            u8::from_str_radix(byte_s.strip_prefix("0x").unwrap_or(byte_s), 16)
                                .unwrap();
                        let name = crate::script::region::op_name(byte).unwrap_or("op");
                        let mut params = Vec::new();
                        if let Some(arr) = t.get("params").and_then(Value::as_array) {
                            for p in arr {
                                let s = p.as_str().unwrap();
                                let b = u8::from_str_radix(s.strip_prefix("0x").unwrap_or(s), 16)
                                    .unwrap();
                                params.push(b);
                            }
                        }
                        tokens.push(t_op(byte, name, params));
                    }
                    "unknown_byte" => {
                        let byte_s = t.get("byte").and_then(Value::as_str).unwrap();
                        let byte =
                            u8::from_str_radix(byte_s.strip_prefix("0x").unwrap_or(byte_s), 16)
                                .unwrap();
                        tokens.push(t_unk(byte));
                    }
                    _ => {}
                }
            }
            let s = tokens_to_inline(&tokens);
            let round = inline_to_tokens(&s)
                .unwrap_or_else(|e| panic!("round-trip failed for {path:?}: {e}\nstring: {s}"));
            assert_eq!(
                round.len(),
                tokens.len(),
                "token count mismatch in {path:?}: {s}"
            );
            total_entries += 1;
        }
    }
    assert!(total_entries > 0, "no entries found in raw/ to round-trip");
}
