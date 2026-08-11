use super::*;
use crate::script::encoding::{KoreanSlotTable, Slot, SlotBytes, TWO_BYTE_LEAD_MIN};

fn locate_test_ttf() -> Option<std::path::PathBuf> {
    let candidates = [
        "assets/fonts/MaplestoryBold.ttf",
        "assets/fonts/Galmuri11.ttf",
        "assets/fonts/Galmuri9.ttf",
    ];
    for c in &candidates {
        let p = std::path::PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

#[test]
fn render_glyph_sheet_preserves_glyph_id_offsets_and_gaps() {
    let Some(ttf) = locate_test_ttf() else {
        eprintln!("skip: no TTF in assets/fonts/");
        return;
    };
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::TwoByte([TWO_BYTE_LEAD_MIN, 0x40]),
            codepoint: '한',
            symbol: None,
        })
        .unwrap();
    table
        .insert(Slot {
            glyph_id: 2,
            bytes: SlotBytes::TwoByte([TWO_BYTE_LEAD_MIN, 0x42]),
            codepoint: '글',
            symbol: None,
        })
        .unwrap();

    let renderer = GlyphRenderer::from_ttf(&ttf, 16.0).unwrap();
    let sheet = render_glyph_sheet(&table, &renderer).unwrap();

    assert_eq!(sheet.assigned_slots, 2);
    assert_eq!(sheet.total_slots, 3);
    assert_eq!(sheet.byte_len(), 3 * GLYPH16_BYTES);
    assert_eq!(sheet.gap_glyph_ids, vec![1]);
    assert!(sheet.bytes[0..GLYPH16_BYTES].iter().any(|b| *b != 0));
    assert!(
        sheet.bytes[GLYPH16_BYTES..GLYPH16_BYTES * 2]
            .iter()
            .all(|b| *b == 0)
    );
    assert!(
        sheet.bytes[GLYPH16_BYTES * 2..GLYPH16_BYTES * 3]
            .iter()
            .any(|b| *b != 0)
    );
    assert!(sheet.empty_glyphs.is_empty());
}

#[test]
fn render_glyph_sheet_allows_empty_whitespace_slot() {
    let Some(ttf) = locate_test_ttf() else {
        eprintln!("skip: no TTF in assets/fonts/");
        return;
    };
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::TwoByte([TWO_BYTE_LEAD_MIN, 0x40]),
            codepoint: ' ',
            symbol: Some("SPACE".to_string()),
        })
        .unwrap();

    let renderer = GlyphRenderer::from_ttf(&ttf, 16.0).unwrap();
    let sheet = render_glyph_sheet(&table, &renderer).unwrap();

    assert_eq!(sheet.assigned_slots, 1);
    assert_eq!(sheet.byte_len(), GLYPH16_BYTES);
    assert!(sheet.bytes.iter().all(|b| *b == 0));
    assert!(sheet.empty_glyphs.is_empty());
}

#[test]
fn render_glyph_sheet_rejects_visible_notdef_and_accepts_fallback() {
    let primary = std::path::Path::new("assets/fonts/neodgm.ttf");
    let fallback = std::path::Path::new("assets/fonts/MaplestoryBold.ttf");
    if !primary.exists() || !fallback.exists() {
        eprintln!("skip: project fonts unavailable");
        return;
    }

    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::TwoByte([TWO_BYTE_LEAD_MIN, 0x40]),
            codepoint: '℃',
            symbol: None,
        })
        .unwrap();

    let primary_only = GlyphRenderer::from_ttf(primary, 16.0).unwrap();
    let missing = render_glyph_sheet(&table, &primary_only).unwrap();
    assert_eq!(missing.empty_glyphs.len(), 1);
    assert_eq!(missing.empty_glyphs[0].symbol, "℃");

    let renderer = GlyphRenderer::from_ttf(primary, 16.0)
        .unwrap()
        .with_fallback_ttf(fallback)
        .unwrap();
    let covered = render_glyph_sheet(&table, &renderer).unwrap();
    assert!(covered.empty_glyphs.is_empty());
    assert!(covered.bytes.iter().any(|byte| *byte != 0));
}
