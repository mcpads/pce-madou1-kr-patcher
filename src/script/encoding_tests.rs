//! Tests for `KoreanSlotTable`, `SlotBytes`, and `encode_text`.

use super::*;

#[test]
fn slot_bytes_one_byte_in_range() {
    let s = SlotBytes::OneByte(0x33);
    assert_eq!(s.len(), 1);
    assert_eq!(s.as_slice(), &[0x33]);
    s.validate()
        .expect("0x33 is the lower edge of the one-byte slot range");

    let top = SlotBytes::OneByte(0x7F);
    top.validate().expect("0x7F is the upper edge");

    SlotBytes::OneByte(0x30)
        .validate()
        .expect_err("0x30 is inside the op-code range");
    SlotBytes::OneByte(0x80)
        .validate()
        .expect_err("0x80 belongs to the two-byte lead range");
}

#[test]
fn slot_bytes_two_byte_pair() {
    let s = SlotBytes::TwoByte([0xF0, 0x40]);
    assert_eq!(s.len(), 2);
    assert_eq!(s.as_slice(), &[0xF0, 0x40]);
    s.validate().expect("F0 / 40 are at the legal edges");

    SlotBytes::TwoByte([0xF0, 0x7F])
        .validate()
        .expect_err("0x7F is reserved (DEL) in trail");
    SlotBytes::TwoByte([0xEF, 0x40])
        .validate()
        .expect_err("0xEF is below the two-byte lead window");
    SlotBytes::TwoByte([0x07, 0x40])
        .validate()
        .expect_err("0x07 collides with op_clear");
}

#[test]
fn glyph_id_two_byte_alias_skips_reserved_trail_and_crosses_leads() {
    assert_eq!(two_byte_slot_for_glyph_id(0), Some([0xF0, 0x40]));
    assert_eq!(two_byte_slot_for_glyph_id(62), Some([0xF0, 0x7E]));
    assert_eq!(two_byte_slot_for_glyph_id(63), Some([0xF0, 0x80]));
    assert_eq!(two_byte_slot_for_glyph_id(187), Some([0xF0, 0xFC]));
    assert_eq!(two_byte_slot_for_glyph_id(188), Some([0xF1, 0x40]));
    assert_eq!(two_byte_slot_for_glyph_id(2443), Some([0xFC, 0xFC]));
    assert_eq!(two_byte_slot_for_glyph_id(2444), None);
}

#[test]
fn encode_unmapped_returns_error() {
    let table = KoreanSlotTable::empty();
    let err = encode_text("가", &table).unwrap_err();
    match err {
        EncodeError::Unmapped { ch, cp } => {
            assert_eq!(ch, '가');
            assert_eq!(cp, 0xAC00);
        }
        other => panic!("expected Unmapped, got {other:?}"),
    }
}

#[test]
fn encode_op_byte_collision_returns_error() {
    // Construct a table by hand that smuggles an op-code byte past the
    // public `insert()` validator (we reach into the by_codepoint map
    // directly). `encode_text` must still refuse it.
    let mut table = KoreanSlotTable::empty();
    let bad_slot = Slot {
        glyph_id: 0,
        bytes: SlotBytes::OneByte(0x07), // op_clear
        codepoint: '?',
        symbol: None,
    };
    table.by_codepoint.insert('?', bad_slot.clone());
    table.by_glyph_id.insert(0, bad_slot.clone());
    table.by_bytes.insert(vec![0x07], bad_slot);

    let err = encode_text("?", &table).unwrap_err();
    assert_eq!(err, EncodeError::CollidesWithOpRange { byte: 0x07 });
}

#[test]
fn tsv_round_trip() {
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::OneByte(0x33),
            codepoint: '!',
            symbol: Some("excl".to_string()),
        })
        .unwrap();
    table
        .insert(Slot {
            glyph_id: 1,
            bytes: SlotBytes::TwoByte([0xF0, 0x40]),
            codepoint: '가',
            symbol: None,
        })
        .unwrap();

    let tsv = table.to_tsv_string();
    let reloaded = KoreanSlotTable::from_tsv_str(&tsv).unwrap();
    assert_eq!(reloaded.len(), 2);
    let s = reloaded.slot_for_char('가').unwrap();
    assert_eq!(s.glyph_id, 1);
    assert_eq!(s.bytes, SlotBytes::TwoByte([0xF0, 0x40]));
    let s2 = reloaded.slot_for_char('!').unwrap();
    assert_eq!(s2.glyph_id, 0);
    assert_eq!(s2.bytes, SlotBytes::OneByte(0x33));
    assert_eq!(s2.symbol.as_deref(), Some("excl"));
}

#[test]
fn tsv_skips_blank_lines_and_comments() {
    let body = "\
# header
\t\t\t
33\t33\tU+0021\texcl
# another comment

01\tF040\t가\t
";
    let table = KoreanSlotTable::from_tsv_str(body).unwrap();
    assert_eq!(table.len(), 2);
    assert!(table.slot_for_char('!').is_some());
    assert!(table.slot_for_char('가').is_some());
}

#[test]
fn encode_known_string_concatenates_bytes() {
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::OneByte(0x41), // 'A' codepoint reused as the slot byte
            codepoint: 'A',
            symbol: None,
        })
        .unwrap();
    table
        .insert(Slot {
            glyph_id: 1,
            bytes: SlotBytes::TwoByte([0xF0, 0x41]),
            codepoint: '가',
            symbol: None,
        })
        .unwrap();

    let bytes = encode_text("A가A", &table).unwrap();
    assert_eq!(bytes, vec![0x41, 0xF0, 0x41, 0x41]);
}

#[test]
fn collect_unassigned_dedupes_and_orders() {
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::OneByte(0x41),
            codepoint: 'A',
            symbol: None,
        })
        .unwrap();
    let chars = collect_unassigned("가나A가다", &table);
    // dedup + first-seen order
    assert_eq!(chars, vec!['가', '나', '다']);
}

#[test]
fn duplicate_codepoint_rejected() {
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::OneByte(0x33),
            codepoint: '가',
            symbol: None,
        })
        .unwrap();
    let err = table
        .insert(Slot {
            glyph_id: 1,
            bytes: SlotBytes::OneByte(0x34),
            codepoint: '가',
            symbol: None,
        })
        .unwrap_err();
    assert!(matches!(err, SlotError::DuplicateCodepoint { .. }));
}
