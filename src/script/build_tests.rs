//! Tests for `build_region` — the inverse of `dump`.

use super::*;
use crate::script::encoding::{Slot, SlotBytes};
use crate::script::parse::{Entry, Token, TokenKind, pack_params, parse_entry};
use crate::script::region::region_meta;

/// Convenience: a token whose `raw`/`offset` fields are zeroed because
/// the build path never reads them — only the `kind` matters.
fn op(byte: u8, _name: &'static str, params: Vec<u8>) -> Token {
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

fn text(s: &str) -> Token {
    Token {
        kind: TokenKind::Text {
            decoded: s.to_string(),
            raw_bytes: Vec::new(),
        },
        offset: 0,
    }
}

#[test]
fn build_region_pointer_table_layout() {
    let meta = region_meta(0).unwrap();
    let entries = vec![
        Entry {
            order: 0,
            indexes: vec![0],
            ptr_value: 0,
            absolute_offset: 0,
            raw: Vec::new(),
            tokens: vec![op(0x07, "clear", vec![]), op(0x0A, "end", vec![])],
            truncated: false,
        },
        Entry {
            order: 1,
            indexes: vec![1, 2],
            ptr_value: 0,
            absolute_offset: 0,
            raw: Vec::new(),
            tokens: vec![op(0x03, "br", vec![]), op(0x0A, "end", vec![])],
            truncated: false,
        },
        Entry {
            order: 2,
            indexes: vec![3],
            ptr_value: 0,
            absolute_offset: 0,
            raw: Vec::new(),
            tokens: vec![op(0x04, "delay", vec![0xF0]), op(0x0A, "end", vec![])],
            truncated: false,
        },
    ];
    let built = build_region(meta, &entries, &ScriptBuildOptions::default()).unwrap();

    // entry 0: bytes 0x07, 0x0A → offsets 0..2
    // entry 1: bytes 0x03, 0x0A → offsets 2..4
    // entry 2: bytes 0x04, 0xF0, 0x0A → offsets 4..7
    assert_eq!(
        built.payload_bytes,
        vec![0x07, 0x0A, 0x03, 0x0A, 0x04, 0xF0, 0x0A]
    );

    // count = 189 for region 0; first three indexes set, rest left zero.
    assert_eq!(built.pointer_table_bytes.len(), 189 * 2);
    let lo = &built.pointer_table_bytes[..189];
    let hi = &built.pointer_table_bytes[189..];

    // entry 0 → ptr base 0x8000 + offset 0 = 0x8000
    assert_eq!(lo[0], 0x00);
    assert_eq!(hi[0], 0x80);
    // entry 1 → 0x8000 + 2 = 0x8002, indexes [1, 2]
    assert_eq!(lo[1], 0x02);
    assert_eq!(hi[1], 0x80);
    assert_eq!(lo[2], 0x02);
    assert_eq!(hi[2], 0x80);
    // entry 2 → 0x8000 + 4 = 0x8004, index 3
    assert_eq!(lo[3], 0x04);
    assert_eq!(hi[3], 0x80);
    // index 4 was never assigned: stays 0
    assert_eq!(lo[4], 0x00);
    assert_eq!(hi[4], 0x00);
}

#[test]
fn build_region_appends_terminator() {
    let meta = region_meta(0).unwrap();
    // No `end` op in the source token list — builder must add one.
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![op(0x07, "clear", vec![])],
        truncated: false,
    }];
    let built = build_region(meta, &entries, &ScriptBuildOptions::default()).unwrap();
    assert_eq!(built.payload_bytes, vec![0x07, 0x0A]);
}

#[test]
fn payload_overflow_emits_error() {
    let meta = region_meta(0).unwrap();
    let mut opts = ScriptBuildOptions::default();
    opts.spec.region_payload_limit_default_bytes = 4;

    // 3-byte entry + 3-byte entry = 6 B, busts the 4 B cap on the second
    // one.
    let entries = vec![
        Entry {
            order: 0,
            indexes: vec![0],
            ptr_value: 0,
            absolute_offset: 0,
            raw: Vec::new(),
            tokens: vec![op(0x04, "delay", vec![0xF0]), op(0x0A, "end", vec![])],
            truncated: false,
        },
        Entry {
            order: 1,
            indexes: vec![1],
            ptr_value: 0,
            absolute_offset: 0,
            raw: Vec::new(),
            tokens: vec![op(0x04, "delay", vec![0xE4]), op(0x0A, "end", vec![])],
            truncated: false,
        },
    ];
    let err = build_region(meta, &entries, &opts).unwrap_err();
    match err {
        BuildError::PayloadOverflow {
            region_id,
            actual,
            limit,
            entry_index,
        } => {
            assert_eq!(region_id, 0);
            assert_eq!(actual, 6);
            assert_eq!(limit, 4);
            assert_eq!(entry_index, 1);
        }
        other => panic!("expected PayloadOverflow, got {other:?}"),
    }
}

#[test]
fn op_arity_preserved() {
    // Round-trip: build a delay-bearing entry and re-parse.
    let meta = region_meta(0).unwrap();
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![
            op(0x07, "clear", vec![]),
            op(0x04, "delay", vec![0xF0]),
            op(0x0A, "end", vec![]),
        ],
        truncated: false,
    }];
    let built = build_region(meta, &entries, &ScriptBuildOptions::default()).unwrap();
    assert_eq!(built.payload_bytes, vec![0x07, 0x04, 0xF0, 0x0A]);

    let (tokens, raw, truncated) = parse_entry(&built.payload_bytes, 0).unwrap();
    assert!(!truncated);
    assert_eq!(raw, built.payload_bytes);
    assert_eq!(tokens.len(), 3);
    let kind = &tokens[1].kind;
    if let TokenKind::Op { byte, .. } = kind {
        assert_eq!(*byte, 0x04);
        assert_eq!(kind.op_params(), Some(&[0xF0u8][..]));
    } else {
        panic!("expected an Op token at index 1");
    }
}

#[test]
fn op_arity_mismatch_rejected() {
    let meta = region_meta(0).unwrap();
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![op(0x04, "delay", vec![]), op(0x0A, "end", vec![])],
        truncated: false,
    }];
    let err = build_region(meta, &entries, &ScriptBuildOptions::default()).unwrap_err();
    assert!(matches!(err, BuildError::OpArityMismatch { .. }));
}

#[test]
fn text_encoded_via_slot_table() {
    let meta = region_meta(15).unwrap();
    let mut opts = ScriptBuildOptions::default();
    opts.slot_table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::TwoByte([0xF0, 0x40]),
            codepoint: '가',
            symbol: None,
        })
        .unwrap();
    opts.slot_table
        .insert(Slot {
            glyph_id: 1,
            bytes: SlotBytes::OneByte(0x33),
            codepoint: '!',
            symbol: None,
        })
        .unwrap();
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![text("가!"), op(0x0A, "end", vec![])],
        truncated: false,
    }];
    let built = build_region(meta, &entries, &opts).unwrap();
    assert_eq!(built.payload_bytes, vec![0xF0, 0x40, 0x33, 0x0A]);
}

#[test]
fn unmapped_text_without_fallback_errors() {
    let meta = region_meta(15).unwrap();
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![text("가"), op(0x0A, "end", vec![])],
        truncated: false,
    }];
    let err = build_region(meta, &entries, &ScriptBuildOptions::default()).unwrap_err();
    match err {
        BuildError::Encode {
            source: EncodeError::Unmapped { ch, .. },
            ..
        } => assert_eq!(ch, '가'),
        other => panic!("expected Encode/Unmapped, got {other:?}"),
    }
}

#[test]
fn shift_jis_fallback_round_trips_japanese() {
    // No slot table, but fallback enabled: original Japanese should
    // survive a build cycle unchanged.
    let meta = region_meta(15).unwrap();
    let opts = ScriptBuildOptions {
        fallback_to_shift_jis: true,
        ..ScriptBuildOptions::default()
    };
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![text("らっきょ"), op(0x0A, "end", vec![])],
        truncated: false,
    }];
    let built = build_region(meta, &entries, &opts).unwrap();
    // `らっきょ` in Shift-JIS = 82 E7 82 C1 82 AB 82 E5
    assert_eq!(
        built.payload_bytes,
        vec![0x82, 0xE7, 0x82, 0xC1, 0x82, 0xAB, 0x82, 0xE5, 0x0A]
    );
}

#[test]
fn raw_bytes_preserved_even_when_slot_table_has_mapping() {
    let meta = region_meta(15).unwrap();
    let mut opts = ScriptBuildOptions {
        fallback_to_shift_jis: true,
        ..ScriptBuildOptions::default()
    };
    opts.slot_table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::TwoByte([0xF0, 0x40]),
            codepoint: 'あ',
            symbol: None,
        })
        .unwrap();
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![
            Token {
                kind: TokenKind::Text {
                    decoded: "あ".to_string(),
                    raw_bytes: vec![0x82, 0xA0],
                },
                offset: 0,
            },
            op(0x0A, "end", vec![]),
        ],
        truncated: false,
    }];
    let built = build_region(meta, &entries, &opts).unwrap();
    assert_eq!(built.payload_bytes, vec![0x82, 0xA0, 0x0A]);
}

#[test]
fn fallback_reports_actual_missing_slot_in_mixed_text() {
    let meta = region_meta(15).unwrap();
    let mut opts = ScriptBuildOptions {
        fallback_to_shift_jis: true,
        ..ScriptBuildOptions::default()
    };
    opts.slot_table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::TwoByte([0xF0, 0x40]),
            codepoint: '가',
            symbol: None,
        })
        .unwrap();
    opts.slot_table
        .insert(Slot {
            glyph_id: 1,
            bytes: SlotBytes::TwoByte([0xF0, 0x41]),
            codepoint: '나',
            symbol: None,
        })
        .unwrap();
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![text("가 나"), op(0x0A, "end", vec![])],
        truncated: false,
    }];

    let err = build_region(meta, &entries, &opts).unwrap_err();
    match err {
        BuildError::Encode {
            source: EncodeError::Unmapped { ch, cp },
            ..
        } => {
            assert_eq!(ch, ' ');
            assert_eq!(cp, 0x20);
        }
        other => panic!("expected Encode/Unmapped for ASCII space, got {other:?}"),
    }
}

#[test]
fn pointer_index_out_of_range_rejected() {
    let meta = region_meta(15).unwrap(); // count = 68
    let entries = vec![Entry {
        order: 0,
        indexes: vec![999],
        ptr_value: 0,
        absolute_offset: 0,
        raw: Vec::new(),
        tokens: vec![op(0x0A, "end", vec![])],
        truncated: false,
    }];
    let err = build_region(meta, &entries, &ScriptBuildOptions::default()).unwrap_err();
    assert!(matches!(err, BuildError::PointerIndexOutOfRange { .. }));
}
