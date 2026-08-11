use std::path::Path;

use super::*;
use crate::build::asm_patch::apply_patches;
use crate::script::encoding::two_byte_slot_for_glyph_id;

fn project_table() -> KoreanSlotTable {
    KoreanSlotTable::from_tsv_path(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/korean_slot_table.tsv"),
    )
    .unwrap()
}

fn alias_bytes(table: &KoreanSlotTable, text: &str) -> Vec<u8> {
    text.chars()
        .flat_map(|ch| {
            let slot = table.slot_for_char(ch).unwrap();
            two_byte_slot_for_glyph_id(slot.glyph_id).unwrap()
        })
        .collect()
}

#[test]
fn dynamic_save_and_floor_literals_keep_original_byte_budgets() {
    let table = project_table();
    let patches = plan_dynamic_text_patches(&table).unwrap();
    assert_eq!(patches.len(), 9);

    let by_offset = |offset| {
        patches
            .iter()
            .find(|patch| patch.file_offset == offset)
            .unwrap()
    };
    assert_eq!(
        by_offset(DIARY_UNUSED_FILE_OFFSET).bytes,
        alias_bytes(&table, "비었음")
    );
    assert_eq!(
        by_offset(DIARY_FLOOR_SUFFIX_FILE_OFFSET).bytes,
        alias_bytes(&table, "층")
    );

    let mut diary_basement = vec![0x81, 0x40];
    diary_basement.extend(alias_bytes(&table, "지하"));
    assert_eq!(
        by_offset(DIARY_BASEMENT_PREFIX_FILE_OFFSET).bytes,
        diary_basement
    );

    let mut map_basement = vec![0x03];
    map_basement.extend(alias_bytes(&table, "지하"));
    assert_eq!(
        by_offset(MAP_BASEMENT_PREFIX_FILE_OFFSET).bytes,
        map_basement
    );
    assert_eq!(
        by_offset(GOLD_PREFIX_FILE_OFFSET).bytes,
        alias_bytes(&table, "금")
    );
    assert!(patches.iter().all(|patch| {
        patch
            .expected()
            .is_some_and(|expected| expected.len() == patch.bytes.len())
    }));
}

#[test]
fn diary_padding_compensates_for_the_extra_korean_label_cell() {
    let patches = plan_dynamic_text_patches(&project_table()).unwrap();
    let by_offset = |offset| {
        patches
            .iter()
            .find(|patch| patch.file_offset == offset)
            .unwrap()
    };

    assert_eq!(
        by_offset(DIARY_UNUSED_PADDING_FILE_OFFSET).bytes,
        vec![0x73, 0x79, 0x71, 0xFC, 0x71, 0x08, 0x00, 0xA9, 0x08]
    );
    assert_eq!(
        by_offset(DIARY_BASEMENT_PADDING_FILE_OFFSET).bytes,
        vec![0x73, 0x85, 0x71, 0xFC, 0x71, 0x04, 0x00, 0xA9, 0x04]
    );
    assert_eq!(
        by_offset(DIARY_FLOOR_PADDING_FILE_OFFSET).bytes,
        vec![0x73, 0x79, 0x71, 0xFC, 0x71, 0x02, 0x00, 0xA9, 0x02]
    );
    assert_eq!(
        by_offset(DIARY_FLOOR_SUFFIX_COPY_FILE_OFFSET).bytes,
        vec![0x73, 0x81, 0x71, 0x02, 0x72, 0x02, 0x00]
    );
}

#[test]
fn dynamic_text_plan_applies_only_to_expected_japanese_sources() {
    let patches = plan_dynamic_text_patches(&project_table()).unwrap();
    let mut dungeon = vec![0u8; 0x17200];
    for patch in &patches {
        let expected = patch.expected().unwrap();
        let start = patch.file_offset as usize;
        dungeon[start..start + expected.len()].copy_from_slice(expected);
    }

    apply_patches(&mut dungeon, &patches).unwrap();
    for patch in &patches {
        let start = patch.file_offset as usize;
        assert_eq!(&dungeon[start..start + patch.bytes.len()], &patch.bytes);
    }
}

#[test]
fn dynamic_text_plan_fails_closed_when_glyphs_are_missing() {
    let err = plan_dynamic_text_patches(&KoreanSlotTable::empty()).unwrap_err();
    assert!(
        err.to_string()
            .contains("missing from the Korean slot table")
    );
}
