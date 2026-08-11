use super::{
    COMPRESSED_FONT_BLOCK_TABLE_LEN, COMPRESSED_FONT_HEADER_MAGIC, COMPRESSED_FONT_METADATA_END,
    COMPRESSED_FONT_METADATA_OFFSET, COMPRESSED_FONT_TEXT_RESERVATIONS, DEFAULT_FREE_FILL,
    DEFAULT_RESERVED_HOOK_BANK, DUNGEON_RUNTIME_RESERVED_RANGES, apply_compressed_font_plan,
    apply_glyph_sheet_placement, build_runtime_lookup_table, plan_compressed_font,
    plan_glyph_sheet_placement,
};
use crate::font::GLYPH16_BYTES;

#[test]
fn planner_skips_reserved_hook_bank_and_splits_across_pages() {
    let mut dungeon = vec![0x11; 0x4000];
    dungeon[0x0100..0x0100 + GLYPH16_BYTES * 2].fill(DEFAULT_FREE_FILL);
    dungeon[0x2000 + 0x20..0x2000 + 0x20 + GLYPH16_BYTES * 3].fill(DEFAULT_FREE_FILL);
    let sheet = vec![0xA5; GLYPH16_BYTES * 3];

    let plan = plan_glyph_sheet_placement(&dungeon, sheet.len(), DEFAULT_FREE_FILL, Some(0x00))
        .expect("placement should fit in bank 1 after reserving bank 0");

    assert_eq!(plan.total_glyphs, 3);
    assert_eq!(plan.chunks.len(), 1);
    assert_eq!(plan.chunks[0].glyph_id_start, 0);
    assert_eq!(plan.chunks[0].glyph_count, 3);
    assert_eq!(plan.chunks[0].bank_index, 1);
    assert_eq!(plan.chunks[0].mpr_page, 0x69);
    assert_eq!(plan.chunks[0].logical_addr, 0x8020);
}

#[test]
fn apply_copies_each_glyph_range_to_its_chunk() {
    let mut dungeon = vec![0xFF; 0x4000];
    let sheet = (0..GLYPH16_BYTES * 4)
        .map(|i| (i & 0xFF) as u8)
        .collect::<Vec<_>>();
    let plan = plan_glyph_sheet_placement(&dungeon, sheet.len(), 0xFF, Some(0x00)).unwrap();

    apply_glyph_sheet_placement(&mut dungeon, &sheet, &plan).unwrap();

    let chunk = &plan.chunks[0];
    let dst = chunk.file_offset as usize;
    assert_eq!(&dungeon[dst..dst + GLYPH16_BYTES * 4], sheet.as_slice());
}

#[test]
fn planner_reports_shortfall() {
    let dungeon = vec![0xFF; GLYPH16_BYTES * 2];
    let sheet = vec![0x00; GLYPH16_BYTES * 3];

    let err = plan_glyph_sheet_placement(
        &dungeon,
        sheet.len(),
        DEFAULT_FREE_FILL,
        Some(DEFAULT_RESERVED_HOOK_BANK),
    )
    .unwrap_err();

    assert!(err.to_string().contains("not enough"));
}

#[test]
fn runtime_lookup_table_is_compact_and_little_endian() {
    let mut dungeon = vec![0x11; 0x4000];
    dungeon[0x0100..0x0100 + GLYPH16_BYTES].fill(DEFAULT_FREE_FILL);
    dungeon[0x2000 + 0x20..0x2000 + 0x20 + GLYPH16_BYTES * 2].fill(DEFAULT_FREE_FILL);
    let sheet = vec![0x00; GLYPH16_BYTES * 3];
    let plan = plan_glyph_sheet_placement(&dungeon, sheet.len(), DEFAULT_FREE_FILL, None).unwrap();

    let table = build_runtime_lookup_table(&plan).unwrap();

    assert_eq!(table.record_count, 2);
    assert_eq!(table.total_glyphs, 3);
    assert_eq!(table.byte_len, 3 + 2 * 7);
    assert_eq!(
        table.bytes,
        vec![
            0x02, // record count
            0x03, 0x00, // total glyphs
            0x00, 0x00, // record 0 start
            0x02, 0x00, // record 0 end
            0x69, // record 0 MPR page
            0x20, 0x80, // record 0 logical address
            0x02, 0x00, // record 1 start
            0x03, 0x00, // record 1 end
            0x68, // record 1 MPR page
            0x00, 0x81, // record 1 logical address
        ]
    );
}

#[test]
fn planner_preserves_light_spell_empty_list_sentinel() {
    const LIGHT_SENTINEL_START: usize = 0x13BD0;
    const VERIFIED_FREE_START: usize = 0x13C00;
    const SOURCE_RUN_LEN: usize = 1_072;
    const GLYPH_COUNT: usize = 32;

    let mut dungeon = vec![0x11; LIGHT_SENTINEL_START + SOURCE_RUN_LEN];
    dungeon[LIGHT_SENTINEL_START..].fill(DEFAULT_FREE_FILL);
    let sheet = vec![0xA5; GLYPH16_BYTES * GLYPH_COUNT];

    let plan = plan_glyph_sheet_placement(
        &dungeon,
        sheet.len(),
        DEFAULT_FREE_FILL,
        Some(DEFAULT_RESERVED_HOOK_BANK),
    )
    .expect("the verified free tail still has room for 32 glyphs");

    assert_eq!(plan.reserved_file_ranges, DUNGEON_RUNTIME_RESERVED_RANGES);
    assert_eq!(plan.chunks.len(), 1);
    assert_eq!(plan.chunks[0].file_offset, VERIFIED_FREE_START as u32);

    apply_glyph_sheet_placement(&mut dungeon, &sheet, &plan).unwrap();
    assert_eq!(
        &dungeon[LIGHT_SENTINEL_START..VERIFIED_FREE_START],
        vec![0xFF; VERIFIED_FREE_START - LIGHT_SENTINEL_START]
    );
}

#[test]
fn planner_preserves_unaligned_prefix_at_free_run_boundary() {
    const RUN_START: usize = 0x115D;
    const ALIGNED_START: usize = 0x1160;

    let mut dungeon = vec![0x11; 0x2000];
    dungeon[RUN_START..].fill(DEFAULT_FREE_FILL);
    let sheet = vec![0xA5; GLYPH16_BYTES];

    let plan = plan_glyph_sheet_placement(&dungeon, sheet.len(), DEFAULT_FREE_FILL, None).unwrap();
    assert_eq!(plan.chunks[0].file_offset, ALIGNED_START as u32);

    apply_glyph_sheet_placement(&mut dungeon, &sheet, &plan).unwrap();
    assert_eq!(
        &dungeon[RUN_START..ALIGNED_START],
        vec![0xFF; ALIGNED_START - RUN_START]
    );
}

#[test]
fn compressed_plan_round_trips_and_stays_in_verified_ranges() {
    let glyph_count = 797usize;
    let mut sheet = Vec::with_capacity(glyph_count * GLYPH16_BYTES);
    for glyph in 0..glyph_count {
        for row in 0..16usize {
            let value = ((glyph * 17 + row * 31) % 127) as u16;
            sheet.extend_from_slice(&value.to_le_bytes());
        }
    }

    let plan = plan_compressed_font(&sheet).unwrap();

    assert_eq!(plan.glyph_count, glyph_count as u16);
    assert_eq!(plan.blocks.len(), COMPRESSED_FONT_BLOCK_TABLE_LEN);
    assert_eq!(plan.metadata_offset, COMPRESSED_FONT_METADATA_OFFSET);
    assert_eq!(
        plan.metadata_offset + plan.metadata_bytes_len as u32,
        COMPRESSED_FONT_METADATA_END
    );
    assert_eq!(&plan.metadata_bytes[..4], &COMPRESSED_FONT_HEADER_MAGIC);
    for block in &plan.blocks {
        let start = block.file_offset;
        let end = start + block.byte_len as u32;
        assert_eq!(start / 0x2000, (end - 1) / 0x2000);
        assert!(
            super::COMPRESSED_FONT_BLOCK_RANGES
                .iter()
                .any(|range| start >= range.start && end <= range.end)
        );
    }
}

#[test]
fn compressed_plan_only_writes_precleared_storage() {
    let sheet = vec![0xA5; 32 * GLYPH16_BYTES];
    let plan = plan_compressed_font(&sheet).unwrap();
    let mut dungeon = vec![0xFF; 0x32800];

    apply_compressed_font_plan(&mut dungeon, &plan).unwrap();
    assert_eq!(
        &dungeon[COMPRESSED_FONT_METADATA_OFFSET as usize
            ..COMPRESSED_FONT_METADATA_OFFSET as usize + 4],
        &COMPRESSED_FONT_HEADER_MAGIC
    );

    let first = &plan.blocks[0];
    dungeon[first.file_offset as usize] ^= 0xFF;
    let err = apply_compressed_font_plan(&mut dungeon, &plan).unwrap_err();
    assert!(err.to_string().contains("destination mismatch"));
    assert_eq!(COMPRESSED_FONT_TEXT_RESERVATIONS.len(), 2);
}
