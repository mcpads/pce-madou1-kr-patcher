//! Tokenizer + pointer-table unit tests using synthetic dungeon bytes.

use super::*;
use crate::script::region::{RegionMeta, op_name};

/// Build a synthetic dungeon big enough to cover offsets up to `len`,
/// initialised to 0xFF.
fn empty_dungeon(len: usize) -> Vec<u8> {
    vec![0xFF; len]
}

#[test]
fn tokenize_simple_op_then_text_then_end() {
    // [centerbox][clear] あ <end>
    // 0x82 0xA0 = 'あ' in Shift-JIS.
    let bytes: Vec<u8> = vec![0x02, 0x07, 0x82, 0xA0, 0x0A];
    let (tokens, raw, truncated) = parse_entry(&bytes, 0).unwrap();
    assert_eq!(raw, bytes);
    assert!(!truncated);
    assert_eq!(tokens.len(), 4);
    match &tokens[0].kind {
        TokenKind::Op {
            byte, params_len, ..
        } => {
            assert_eq!(*byte, 0x02);
            assert_eq!(op_name(*byte), Some("centerbox"));
            assert_eq!(*params_len, 0);
        }
        _ => panic!("token 0 should be Op"),
    }
    match &tokens[1].kind {
        TokenKind::Op { byte, .. } => assert_eq!(op_name(*byte), Some("clear")),
        _ => panic!(),
    }
    match &tokens[2].kind {
        TokenKind::Text { decoded, raw_bytes } => {
            assert_eq!(decoded, "あ");
            assert_eq!(raw_bytes, &vec![0x82, 0xA0]);
        }
        _ => panic!("token 2 should be Text"),
    }
    match &tokens[3].kind {
        TokenKind::Op { byte, .. } => {
            assert_eq!(*byte, 0x0A);
            assert_eq!(op_name(*byte), Some("end"));
        }
        _ => panic!("token 3 should be end"),
    }
}

#[test]
fn delay_consumes_one_param_byte() {
    // [delay] 0xF0 [end]
    let bytes: Vec<u8> = vec![0x04, 0xF0, 0x0A];
    let (tokens, _raw, _) = parse_entry(&bytes, 0).unwrap();
    assert_eq!(tokens.len(), 2);
    match &tokens[0].kind {
        kind @ TokenKind::Op { byte, .. } => {
            assert_eq!(*byte, 0x04);
            assert_eq!(op_name(*byte), Some("delay"));
            assert_eq!(kind.op_params(), Some(&[0xF0u8][..]));
        }
        _ => panic!(),
    }
}

#[test]
fn jump_consumes_two_param_bytes() {
    // [jump] 0x12 0x34 — jump's arity is 2 in the reference.
    // No `end` after — but jump itself isn't a terminator, so we add an end.
    let bytes: Vec<u8> = vec![0x2C, 0x12, 0x34, 0x0A];
    let (tokens, _raw, _) = parse_entry(&bytes, 0).unwrap();
    assert_eq!(tokens.len(), 2);
    match &tokens[0].kind {
        kind @ TokenKind::Op { byte, .. } => {
            assert_eq!(*byte, 0x2C);
            assert_eq!(op_name(*byte), Some("jump"));
            assert_eq!(kind.op_params(), Some(&[0x12u8, 0x34][..]));
        }
        _ => panic!(),
    }
}

#[test]
fn shift_jis_run_is_one_text_token() {
    // 'あれ……' = 82 A0 82 EA 81 63 81 63 in Shift-JIS, then [end].
    let bytes: Vec<u8> = vec![0x82, 0xA0, 0x82, 0xEA, 0x81, 0x63, 0x81, 0x63, 0x0A];
    let (tokens, _raw, _) = parse_entry(&bytes, 0).unwrap();
    assert_eq!(tokens.len(), 2, "one text token + end");
    match &tokens[0].kind {
        TokenKind::Text { decoded, raw_bytes } => {
            assert_eq!(decoded, "あれ……");
            assert_eq!(
                raw_bytes,
                &vec![0x82, 0xA0, 0x82, 0xEA, 0x81, 0x63, 0x81, 0x63]
            );
        }
        _ => panic!(),
    }
}

#[test]
fn truncated_input_without_end_is_flagged() {
    // SJIS run, no terminator.
    let bytes: Vec<u8> = vec![0x82, 0xA0];
    let (tokens, _, truncated) = parse_entry(&bytes, 0).unwrap();
    assert_eq!(tokens.len(), 1);
    assert!(truncated);
}

#[test]
fn unknown_byte_emits_marker_token() {
    // 0x40 is neither op (<=0x32) nor SJIS lead (>=0x80).
    let bytes: Vec<u8> = vec![0x40, 0x0A];
    let (tokens, _, _) = parse_entry(&bytes, 0).unwrap();
    assert_eq!(tokens.len(), 2);
    matches!(tokens[0].kind, TokenKind::UnknownByte { byte: 0x40 });
}

#[test]
fn pointer_table_groups_duplicate_pointers() {
    // Synthesise: region with section_base=0, pointer_base=0, count=4,
    // pointer_table at offset 0x10. low = [00 00 03 00], high = [00 00 00 00].
    // So pointers = [0x0000, 0x0000, 0x0003, 0x0000]. After grouping by
    // pointer value: 0x0000 -> [0,1,3], 0x0003 -> [2].
    let mut dungeon = empty_dungeon(0x40);
    // Pointer table at 0x10..0x18.
    dungeon[0x10..0x14].copy_from_slice(&[0x00, 0x00, 0x03, 0x00]);
    dungeon[0x14..0x18].copy_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    // Payloads at offset 0 and 3, both ending immediately.
    dungeon[0x00] = 0x0A; // [end]
    dungeon[0x03] = 0x0A;

    let meta = RegionMeta {
        id: 99,
        label: "synthetic",
        pointer_table_offset: 0x10,
        count: 4,
        section_base: 0x00,
        pointer_base: 0x00,
    };
    // Manually leak the meta via `Box::leak` so it has a 'static lifetime.
    let leaked: &'static RegionMeta = Box::leak(Box::new(meta));
    let region = parse_region(&dungeon, leaked).unwrap();
    assert_eq!(region.entries.len(), 2, "two unique pointer values");
    let e0 = &region.entries[0];
    assert_eq!(e0.ptr_value, 0x0000);
    assert_eq!(e0.indexes, vec![0, 1, 3]);
    assert_eq!(e0.absolute_offset, 0);
    let e1 = &region.entries[1];
    assert_eq!(e1.ptr_value, 0x0003);
    assert_eq!(e1.indexes, vec![2]);
    assert_eq!(e1.absolute_offset, 3);
}

#[test]
fn pointer_table_overrun_errors() {
    let dungeon = empty_dungeon(0x10);
    let meta = RegionMeta {
        id: 99,
        label: "synthetic",
        pointer_table_offset: 0x08,
        count: 16, // 16+16=32 bytes from 0x08 = past end
        section_base: 0x00,
        pointer_base: 0x00,
    };
    let leaked: &'static RegionMeta = Box::leak(Box::new(meta));
    assert!(parse_region(&dungeon, leaked).is_err());
}
