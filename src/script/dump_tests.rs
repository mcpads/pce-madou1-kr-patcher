//! JSON dump round-trip and schema sanity tests.

use super::*;
use crate::script::parse::{Entry, Region, Token, TokenKind};
use crate::script::region::region_meta;

fn make_region() -> Region {
    let meta = region_meta(0).unwrap();
    let entries = vec![Entry {
        order: 0,
        indexes: vec![0, 1, 3],
        ptr_value: 0x8000,
        absolute_offset: 0x18000,
        raw: vec![0x02, 0x82, 0xA0, 0x0A],
        tokens: vec![
            Token {
                kind: TokenKind::Op {
                    byte: 0x02,
                    params: [0, 0],
                    params_len: 0,
                },
                offset: 0x18000,
            },
            Token {
                kind: TokenKind::Text {
                    decoded: "あ".to_string(),
                    raw_bytes: vec![0x82, 0xA0],
                },
                offset: 0x18001,
            },
            Token {
                kind: TokenKind::Op {
                    byte: 0x0A,
                    params: [0, 0],
                    params_len: 0,
                },
                offset: 0x18003,
            },
        ],
        truncated: false,
    }];
    Region { meta, entries }
}

#[test]
fn json_round_trip_via_value() {
    let region = make_region();
    let s = region_to_string(&region).unwrap();
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();

    assert_eq!(v["region_id"], 0);
    assert_eq!(v["label"], "General script region 0");
    assert_eq!(v["payload_base"], "0x18000");
    assert_eq!(v["pointer_table_offset"], "0x162E3");
    assert_eq!(v["pointer_count"], 189);
    assert_eq!(v["pointer_base"], "0x8000");

    let entries = v["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    let e = &entries[0];
    assert_eq!(e["index"], 0);
    assert_eq!(e["ptr_value"], "0x8000");
    assert_eq!(e["absolute_offset_in_payload"], "0x0");
    assert_eq!(e["absolute_offset_in_dungeon"], "0x18000");
    assert_eq!(e["indexes"][0], 0);
    assert_eq!(e["indexes"][2], 3);
    assert_eq!(e["raw_bytes_hex"], "02 82 A0 0A");

    let tokens = e["tokens"].as_array().unwrap();
    assert_eq!(tokens.len(), 3);
    assert_eq!(tokens[0]["kind"], "op");
    assert_eq!(tokens[0]["name"], "centerbox");
    assert_eq!(tokens[0]["byte"], "0x02");
    assert_eq!(tokens[1]["kind"], "text");
    assert_eq!(tokens[1]["value"], "あ");
    assert_eq!(tokens[1]["raw_bytes"], "82 A0");
    assert_eq!(tokens[2]["kind"], "op");
    assert_eq!(tokens[2]["name"], "end");
}

#[test]
fn truncated_field_omitted_when_false() {
    let region = make_region();
    let s = region_to_string(&region).unwrap();
    assert!(
        !s.contains("\"truncated\""),
        "truncated should be omitted when false"
    );
}

#[test]
fn truncated_field_present_when_true() {
    let mut region = make_region();
    region.entries[0].truncated = true;
    let s = region_to_string(&region).unwrap();
    assert!(s.contains("\"truncated\": true"));
}

#[test]
fn op_with_param_emits_params_array() {
    let mut region = make_region();
    region.entries[0].tokens[0] = Token {
        kind: TokenKind::Op {
            byte: 0x04,
            params: [0xF0, 0],
            params_len: 1,
        },
        offset: 0x18000,
    };
    let s = region_to_string(&region).unwrap();
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    assert_eq!(v["entries"][0]["tokens"][0]["params"][0], "0xF0");
}

// ---------------------------------------------------------------------------
// Chunking tests
// ---------------------------------------------------------------------------

/// Build a region with `n` minimal entries (one `end` op each, distinct
/// `order` so callers can verify ordering).
fn make_region_n(n: u32) -> Region {
    let meta = region_meta(0).unwrap();
    let entries = (0..n)
        .map(|i| Entry {
            order: i,
            indexes: vec![i as u16],
            ptr_value: 0x8000 + i as u16,
            absolute_offset: 0x18000 + i,
            raw: vec![0x0A],
            tokens: vec![Token {
                kind: TokenKind::Op {
                    byte: 0x0A,
                    params: [0, 0],
                    params_len: 0,
                },
                offset: 0x18000 + i,
            }],
            truncated: false,
        })
        .collect();
    Region { meta, entries }
}

#[test]
fn chunks_no_split_when_under_or_equal_to_max() {
    let region = make_region_n(32);
    let chunks = region_to_json_chunks(&region, 32);
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].chunk_index.is_none());
    assert!(chunks[0].chunk_total.is_none());
    assert_eq!(chunks[0].entries.len(), 32);

    // 5 entries with max=32 → still single chunk.
    let small = make_region_n(5);
    let chunks = region_to_json_chunks(&small, 32);
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].chunk_index.is_none());
}

#[test]
fn chunks_split_188_into_six_with_remainder() {
    // Mirrors region 0's actual entry count (188) → 6 chunks, last 28.
    let region = make_region_n(188);
    let chunks = region_to_json_chunks(&region, 32);
    assert_eq!(chunks.len(), 6);
    for (i, chunk) in chunks.iter().enumerate() {
        assert_eq!(chunk.chunk_index, Some((i + 1) as u16));
        assert_eq!(chunk.chunk_total, Some(6));
    }
    let sizes: Vec<usize> = chunks.iter().map(|c| c.entries.len()).collect();
    assert_eq!(sizes, vec![32, 32, 32, 32, 32, 28]);

    // Order preserved across chunks.
    let mut all_orders: Vec<u32> = Vec::new();
    for chunk in &chunks {
        for e in &chunk.entries {
            all_orders.push(e.index);
        }
    }
    assert_eq!(all_orders, (0..188).collect::<Vec<u32>>());
}

#[test]
fn chunks_max_zero_disables_chunking() {
    let region = make_region_n(100);
    let chunks = region_to_json_chunks(&region, 0);
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].chunk_index.is_none());
    assert_eq!(chunks[0].entries.len(), 100);
}

#[test]
fn chunk_file_name_format() {
    assert_eq!(chunk_file_name(0, None), "region_00.json");
    assert_eq!(chunk_file_name(7, None), "region_07.json");
    assert_eq!(chunk_file_name(0, Some(1)), "region_00_01.json");
    assert_eq!(chunk_file_name(21, Some(12)), "region_21_12.json");
}

#[test]
fn chunked_json_omits_chunk_fields_when_unset() {
    let region = make_region_n(5);
    let chunk = &region_to_json_chunks(&region, 32)[0];
    let s = serde_json::to_string(&chunk).unwrap();
    assert!(
        !s.contains("chunk_index"),
        "single chunk must not emit chunk_index"
    );
    assert!(!s.contains("chunk_total"));
}

#[test]
fn chunked_json_includes_chunk_fields_when_split() {
    let region = make_region_n(50);
    let chunks = region_to_json_chunks(&region, 32);
    assert_eq!(chunks.len(), 2);
    let s = serde_json::to_string(&chunks[0]).unwrap();
    assert!(s.contains("\"chunk_index\":1"));
    assert!(s.contains("\"chunk_total\":2"));
}
