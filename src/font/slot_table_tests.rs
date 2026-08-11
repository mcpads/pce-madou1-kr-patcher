//! Tests for the font-side wrapper around the slot table.

use super::*;

#[test]
fn empty_table_has_zero_slots() {
    let table = KoreanSlotTable::empty();
    let meta = FontSheetMeta::from_table_and_capacity(&table, 1024);
    assert_eq!(meta.total_slots, 1024);
    assert_eq!(meta.assigned_slots, 0);
    assert_eq!(meta.unassigned_slots(), 1024);
    assert!(!meta.is_full());
}

#[test]
fn font_meta_capacity_vs_assigned() {
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::OneByte(0x33),
            codepoint: '!',
            symbol: None,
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
    let meta = FontSheetMeta::from_table_and_capacity(&table, 8);
    assert_eq!(meta.total_slots, 8);
    assert_eq!(meta.assigned_slots, 2);
    assert_eq!(meta.unassigned_slots(), 6);
    assert!(!meta.is_full());

    // capacity smaller than the table's row count → caps at capacity.
    let tight = FontSheetMeta::from_table_and_capacity(&table, 1);
    assert_eq!(tight.total_slots, 1);
    assert_eq!(tight.assigned_slots, 1);
    assert!(tight.is_full());
}

#[test]
fn lookup_by_codepoint_and_glyph_id() {
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 42,
            bytes: SlotBytes::TwoByte([0xF1, 0x55]),
            codepoint: '나',
            symbol: Some("na".to_string()),
        })
        .unwrap();
    let by_cp = table.slot_for_char('나').unwrap();
    let by_id = table.slot_for_glyph(42).unwrap();
    assert_eq!(by_cp, by_id);
    assert_eq!(by_cp.symbol.as_deref(), Some("na"));
    assert!(table.slot_for_char('?').is_none());
    assert!(table.slot_for_glyph(0).is_none());
}
