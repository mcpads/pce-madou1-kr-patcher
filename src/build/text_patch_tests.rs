//! Unit tests for the text-patch stage. Synthesises a tiny dungeon
//! image whose layout matches the real region 14 (5 entries, smallest
//! pointer table in the catalog) and validates round-trip / overflow /
//! filter behaviour without touching the on-disk roms.

use super::*;
use crate::disc::sector::USER_DATA_SIZE;
use crate::disc::tracked::TrackedDisc;
use crate::script::encoding::{KoreanSlotTable, Slot, SlotBytes};
use crate::script::region::region_meta;
use crate::script::translations::StageDirs;

/// Build a synthesized dungeon binary big enough to hold both pointer
/// tables (header page at 0x16000) and both payload groups (0x18000
/// group 1, 0x1C000 group 2). 0x32800 bytes = 101 sectors @ 2048 B,
/// which matches the real `dungeon_12B1.bin` exactly.
fn synth_dungeon() -> Vec<u8> {
    vec![0u8; 0x32800]
}

fn write_pointer(image: &mut [u8], meta_pointer_table_offset: u32, count: u16, idx: u16, ptr: u16) {
    let lo_off = meta_pointer_table_offset as usize;
    let hi_off = lo_off + count as usize;
    image[lo_off + idx as usize] = (ptr & 0xFF) as u8;
    image[hi_off + idx as usize] = ((ptr >> 8) & 0xFF) as u8;
}

/// Make a tiny disc that hosts one dungeon image at LBA 0. Bytes are
/// stamped via `from_bytes` so no tracking labels are recorded — the
/// later `write_user_data("text", ...)` call sees a fresh disc.
fn disc_with_dungeon(image: &[u8]) -> TrackedDisc {
    use crate::disc::sector::{MODE_BYTE, SECTOR_SIZE, SYNC_PATTERN, USER_DATA_OFFSET};
    let sectors = image.len() / USER_DATA_SIZE;
    let mut raw = vec![0u8; sectors * SECTOR_SIZE];
    for i in 0..sectors {
        let off = i * SECTOR_SIZE;
        raw[off..off + 12].copy_from_slice(&SYNC_PATTERN);
        raw[off + 15] = MODE_BYTE;
        let src_off = i * USER_DATA_SIZE;
        raw[off + USER_DATA_OFFSET..off + USER_DATA_OFFSET + USER_DATA_SIZE]
            .copy_from_slice(&image[src_off..src_off + USER_DATA_SIZE]);
    }
    TrackedDisc::from_bytes(raw).unwrap()
}

/// Stage a translation tree on disk with a single region populated from
/// the supplied JSON document.
fn stage_translation(tmp: &std::path::Path, region_id: u8, doc: &serde_json::Value) -> StageDirs {
    let stages = StageDirs::under(tmp);
    std::fs::create_dir_all(&stages.raw).unwrap();
    let body = serde_json::to_string_pretty(doc).unwrap();
    std::fs::write(
        stages.region_path(crate::script::translations::Stage::Raw, region_id),
        body,
    )
    .unwrap();
    stages
}

#[test]
fn roundtrip_region14_byte_identical() {
    // Region 14 ("Random colors for Colored Pencils item") has count=5.
    // Synthesize 5 distinct entries at chosen ptr_values inside group 1
    // (0x18000), verify that round-trip leaves the image untouched.
    let meta = region_meta(14).unwrap();
    let mut image = synth_dungeon();

    // Five entries, each 2 bytes: a one-byte text glyph (0x80 0x40 — a
    // legitimate SJIS lead+trail) followed by op_end (0x0A). They sit
    // at consecutive ptr values 0x8100, 0x8103, 0x8106, 0x8109, 0x810C.
    let entry_bytes = [0x82u8, 0xA0, 0x0A]; // 3 bytes — "あ" + op_end
    let starts: [u16; 5] = [0x8100, 0x8103, 0x8106, 0x8109, 0x810C];
    for (i, &ptr) in starts.iter().enumerate() {
        let off = (meta.section_base + (ptr as u32 - meta.pointer_base as u32)) as usize;
        image[off..off + entry_bytes.len()].copy_from_slice(&entry_bytes);
        write_pointer(
            &mut image,
            meta.pointer_table_offset,
            meta.count,
            i as u16,
            ptr,
        );
    }
    let snapshot = image.clone();

    // Build a JSON dump of those entries (raw stage).
    let entries_json: Vec<serde_json::Value> = starts
        .iter()
        .enumerate()
        .map(|(i, ptr)| {
            serde_json::json!({
                "index": i,
                "indexes": [i],
                "ptr_value": format!("0x{:04X}", ptr),
                "absolute_offset_in_payload": "0x0",
                "absolute_offset_in_dungeon": "0x0",
                "raw_bytes_hex": "82 A0 0A",
                "tokens": [
                    {"kind": "text", "value": "あ", "raw_bytes": "82 A0", "offset": "0x0"},
                    {"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x0"}
                ],
            })
        })
        .collect();
    let doc = serde_json::json!({
        "region_id": 14,
        "label": "Random colors for Colored Pencils item",
        "payload_base": "0x18000",
        "pointer_table_offset": format!("0x{:X}", meta.pointer_table_offset),
        "pointer_count": meta.count,
        "pointer_base": "0x8000",
        "entries": entries_json,
    });

    let tmp = tempfile::tempdir().unwrap();
    let stages = stage_translation(tmp.path(), 14, &doc);

    let mut disc = disc_with_dungeon(&image);
    let opts = TextPatchOptions {
        stages,
        include_stages: vec![crate::script::translations::Stage::Raw],
        only_regions: Some(vec![14]),
        except_regions: vec![],
        fallback_to_shift_jis: true,
        script_opts: crate::script::build::ScriptBuildOptions::default(),
        compact_all_text: false,
        entry_overrides: Vec::new(),
        verbose: false,
    };
    let result = apply_text_patch(&mut disc, 0, image.len() as u32, &opts).unwrap();
    assert_eq!(result.regions_built(), 1);
    assert_eq!(result.regions_failed(), Vec::<u8>::new());

    // The dungeon image embedded in the disc must be byte-identical
    // to what we wrote at fixture-build time.
    let mut rebuilt = Vec::with_capacity(snapshot.len());
    for lba in 0..(snapshot.len() / USER_DATA_SIZE) as u32 {
        rebuilt.extend_from_slice(disc.read_user_data(lba).unwrap());
    }
    assert_eq!(rebuilt, snapshot, "round-trip must match byte-for-byte");
}

#[test]
fn missing_region_yields_skip() {
    let meta = region_meta(14).unwrap();
    let image = synth_dungeon();
    let _ = meta;

    let tmp = tempfile::tempdir().unwrap();
    let stages = StageDirs::under(tmp.path());
    std::fs::create_dir_all(&stages.raw).unwrap();
    // Don't actually write any region_NN.json files.

    let mut disc = disc_with_dungeon(&image);
    let opts = TextPatchOptions {
        stages,
        include_stages: vec![crate::script::translations::Stage::Raw],
        only_regions: None,
        except_regions: vec![],
        fallback_to_shift_jis: true,
        script_opts: crate::script::build::ScriptBuildOptions::default(),
        compact_all_text: false,
        entry_overrides: Vec::new(),
        verbose: false,
    };
    let result = apply_text_patch(&mut disc, 0, image.len() as u32, &opts).unwrap();
    assert_eq!(result.regions_built(), 0);
    // 22 regions all missing — every one becomes "skipped".
    assert_eq!(result.regions_skipped(), 22);
}

#[test]
fn only_regions_filter_excludes_others() {
    let meta = region_meta(14).unwrap();
    let _ = meta;
    let image = synth_dungeon();

    let tmp = tempfile::tempdir().unwrap();
    let stages = StageDirs::under(tmp.path());
    std::fs::create_dir_all(&stages.raw).unwrap();

    let mut disc = disc_with_dungeon(&image);
    let opts = TextPatchOptions {
        stages,
        include_stages: vec![crate::script::translations::Stage::Raw],
        only_regions: Some(vec![14, 15]),
        except_regions: vec![],
        fallback_to_shift_jis: true,
        script_opts: crate::script::build::ScriptBuildOptions::default(),
        compact_all_text: false,
        entry_overrides: Vec::new(),
        verbose: false,
    };
    let result = apply_text_patch(&mut disc, 0, image.len() as u32, &opts).unwrap();
    // 20 regions filtered (not in only list), 2 missing (in only list
    // but no JSON on disk).
    assert_eq!(result.regions_built(), 0);
    assert_eq!(result.regions_skipped(), 22);
    let filtered = result
        .outcomes
        .iter()
        .filter(|o| matches!(o.status, RegionStatus::Filtered))
        .count();
    assert_eq!(filtered, 20);
}

#[test]
fn payload_overflow_caught() {
    // Place two entries at consecutive ptrs 1 byte apart and serialise
    // an entry that would need 3 bytes — the gap budget is 1.
    let meta = region_meta(14).unwrap();
    let image = synth_dungeon();

    let entries_json = serde_json::json!([
        {
            "index": 0,
            "indexes": [0],
            "ptr_value": "0x8100",
            "text": "あいう{end}",
            "ko": "あいう{end}",
            "raw_bytes_hex": "82 A0 82 A2 82 A4 0A",
            "tokens": [
                {"kind": "text", "value": "あいう", "raw_bytes": "", "offset": "0x0"},
                {"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x0"}
            ],
        },
        {
            "index": 1,
            "indexes": [1],
            "ptr_value": "0x8101",
            "tokens": [
                {"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x0"}
            ],
        }
    ]);
    let doc = serde_json::json!({
        "region_id": 14,
        "label": "x",
        "payload_base": "0x18000",
        "pointer_table_offset": format!("0x{:X}", meta.pointer_table_offset),
        "pointer_count": meta.count,
        "pointer_base": "0x8000",
        "entries": entries_json,
    });

    let tmp = tempfile::tempdir().unwrap();
    let stages = stage_translation(tmp.path(), 14, &doc);

    let mut disc = disc_with_dungeon(&image);
    let opts = TextPatchOptions {
        stages,
        include_stages: vec![crate::script::translations::Stage::Raw],
        only_regions: Some(vec![14]),
        except_regions: vec![],
        fallback_to_shift_jis: true,
        script_opts: crate::script::build::ScriptBuildOptions::default(),
        compact_all_text: false,
        entry_overrides: Vec::new(),
        verbose: false,
    };
    let result = apply_text_patch(&mut disc, 0, image.len() as u32, &opts).unwrap();
    let outcome = result.outcomes.iter().find(|o| o.region_id == 14).unwrap();
    assert!(matches!(
        outcome.status,
        RegionStatus::PayloadOverflow { .. }
    ));
}

#[test]
fn payload_overflow_relocates_to_same_group_free_run() {
    let meta = region_meta(14).unwrap();
    let mut image = synth_dungeon();
    image[0x1BA1C..0x1BA30].fill(0xFF);

    let entries_json = serde_json::json!([
        {
            "index": 0,
            "indexes": [0],
            "ptr_value": "0x8100",
            "text": "あいう{end}",
            "ko": "あいう{end}",
            "raw_bytes_hex": "82 A0 82 A2 82 A4 0A",
            "tokens": [
                {"kind": "text", "value": "あいう", "raw_bytes": "", "offset": "0x0"},
                {"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x0"}
            ],
        },
        {
            "index": 1,
            "indexes": [1],
            "ptr_value": "0x8101",
            "tokens": [
                {"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x0"}
            ],
        }
    ]);
    let doc = serde_json::json!({
        "region_id": 14,
        "label": "x",
        "payload_base": "0x18000",
        "pointer_table_offset": format!("0x{:X}", meta.pointer_table_offset),
        "pointer_count": meta.count,
        "pointer_base": "0x8000",
        "entries": entries_json,
    });

    let tmp = tempfile::tempdir().unwrap();
    let stages = stage_translation(tmp.path(), 14, &doc);

    let mut disc = disc_with_dungeon(&image);
    let opts = TextPatchOptions {
        stages,
        include_stages: vec![crate::script::translations::Stage::Raw],
        only_regions: Some(vec![14]),
        except_regions: vec![],
        fallback_to_shift_jis: true,
        script_opts: crate::script::build::ScriptBuildOptions::default(),
        compact_all_text: false,
        entry_overrides: Vec::new(),
        verbose: false,
    };
    let result = apply_text_patch(&mut disc, 0, image.len() as u32, &opts).unwrap();
    let outcome = result.outcomes.iter().find(|o| o.region_id == 14).unwrap();
    assert!(matches!(outcome.status, RegionStatus::Built));
    assert_eq!(outcome.relocated_entries, 1);
    assert_eq!(result.total_relocated_entries(), 1);
    assert_eq!(result.relocations.len(), 1);
    assert_eq!(
        result.relocations[0],
        TextRelocationRecord {
            region_id: 14,
            entry_order: 0,
            pointer_indexes: vec![0],
            source_text: Some("あいう{end}".to_string()),
            korean_text: Some("あいう{end}".to_string()),
            built_text: "あいう{end}".to_string(),
            original_ptr: 0x8100,
            relocated_ptr: 0xBA1C,
            original_file_offset: 0x18100,
            relocated_file_offset: 0x1BA1C,
            serialized_bytes: 7,
            original_raw_bytes: 7,
            available_bytes: 1,
        }
    );

    let mut rebuilt = Vec::with_capacity(image.len());
    for lba in 0..(image.len() / USER_DATA_SIZE) as u32 {
        rebuilt.extend_from_slice(disc.read_user_data(lba).unwrap());
    }
    let relocated_ptr = 0xBA1C_u16;
    let lo_off = meta.pointer_table_offset as usize;
    let hi_off = lo_off + meta.count as usize;
    assert_eq!(rebuilt[lo_off], (relocated_ptr & 0xFF) as u8);
    assert_eq!(rebuilt[hi_off], (relocated_ptr >> 8) as u8);

    let relocated_off = 0x1BA1C;
    assert_eq!(
        &rebuilt[relocated_off..relocated_off + 7],
        &[0x82, 0xA0, 0x82, 0xA2, 0x82, 0xA4, 0x0A]
    );
    assert_eq!(
        rebuilt[(meta.section_base + 0x100) as usize],
        0xFF,
        "the relocated entry's original non-live gap should be reclaimed"
    );
}

#[test]
fn retired_ranges_preserve_live_overlaps() {
    let retired = ByteRange { start: 10, end: 20 };
    let live = [
        ByteRange { start: 8, end: 12 },
        ByteRange { start: 15, end: 17 },
        ByteRange { start: 19, end: 22 },
    ];
    assert_eq!(
        subtract_live_ranges(retired, &live),
        vec![
            ByteRange { start: 12, end: 15 },
            ByteRange { start: 17, end: 19 }
        ]
    );
}

#[test]
fn entry_override_serializes_hangul_slot_bytes() {
    let meta = region_meta(14).unwrap();
    let image = synth_dungeon();

    let entries_json = serde_json::json!([
        {
            "index": 0,
            "indexes": [0],
            "ptr_value": "0x8100",
            "text": "あ{end}",
            "ko": "",
            "tokens": [
                {"kind": "text", "value": "あ", "raw_bytes": "82 A0", "offset": "0x0"},
                {"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x0"}
            ],
        },
        {
            "index": 1,
            "indexes": [1],
            "ptr_value": "0x8104",
            "text": "{end}",
            "ko": "",
            "tokens": [
                {"kind": "op", "name": "end", "byte": "0x0A", "offset": "0x0"}
            ],
        }
    ]);
    let doc = serde_json::json!({
        "region_id": 14,
        "label": "x",
        "payload_base": "0x18000",
        "pointer_table_offset": format!("0x{:X}", meta.pointer_table_offset),
        "pointer_count": meta.count,
        "pointer_base": "0x8000",
        "entries": entries_json,
    });

    let tmp = tempfile::tempdir().unwrap();
    let stages = stage_translation(tmp.path(), 14, &doc);
    let mut table = KoreanSlotTable::empty();
    table
        .insert(Slot {
            glyph_id: 0,
            bytes: SlotBytes::TwoByte([0xF0, 0x40]),
            codepoint: '가',
            symbol: None,
        })
        .unwrap();

    let mut disc = disc_with_dungeon(&image);
    let opts = TextPatchOptions {
        stages,
        include_stages: vec![crate::script::translations::Stage::Raw],
        only_regions: Some(vec![14]),
        except_regions: vec![],
        fallback_to_shift_jis: true,
        script_opts: crate::script::build::ScriptBuildOptions {
            slot_table: table,
            ..crate::script::build::ScriptBuildOptions::default()
        },
        compact_all_text: false,
        entry_overrides: vec![TextEntryOverride {
            region_id: 14,
            entry_index: 0,
            ko: "가{end}".to_string(),
        }],
        verbose: false,
    };
    let result = apply_text_patch(&mut disc, 0, image.len() as u32, &opts).unwrap();
    assert_eq!(result.regions_built(), 1);

    let mut rebuilt = Vec::with_capacity(image.len());
    for lba in 0..(image.len() / USER_DATA_SIZE) as u32 {
        rebuilt.extend_from_slice(disc.read_user_data(lba).unwrap());
    }
    let entry_off = (meta.section_base + (0x8100u32 - meta.pointer_base as u32)) as usize;
    assert_eq!(&rebuilt[entry_off..entry_off + 3], &[0xF0, 0x40, 0x0A]);
}
