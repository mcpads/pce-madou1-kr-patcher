use super::*;
use crate::build::subtitle_support::AssetSpan;

fn span(offset: u32, size: u16) -> AssetSpan {
    AssetSpan { offset, size }
}

fn assets() -> ReferenceSupportLayout {
    ReferenceSupportLayout {
        preboss_patch0_grp: span(0x0B0000, 0x0400),
        preboss_patch1_grp: span(0x0B0400, 0x0400),
        preboss_patch1_map: span(0x0B0800, 0x1000),
        preboss_patch2_grp: span(0x0B1800, 0x1000),
        preboss_patch2_map: span(0x0B2800, 0x1000),
        preboss_patch3_grp: span(0x0B3800, 0x1C00),
        preboss_patch3_map: span(0x0B5400, 0x1000),
        ending_patch0_grp: span(0x090000, 0x0A60),
        ending_patch0_map: span(0x090A60, 0x1000),
    }
}

fn sprite_layout_base() -> Vec<u8> {
    let mut base = vec![0u8; 0x12000];
    base[PREBOSS_PATTERN_LIMIT_FILE_OFFSET as usize
        ..PREBOSS_PATTERN_LIMIT_FILE_OFFSET as usize + 2]
        .copy_from_slice(&[0x00, 0x20]);
    base[PREBOSS_OVERLAY_MAX_FILE_OFFSET as usize..PREBOSS_OVERLAY_MAX_FILE_OFFSET as usize + 2]
        .copy_from_slice(&[0xA9, 0x2D]);
    for (offset, count) in [
        (PREBOSS_OVERLAY_STATE1_FILE_OFFSET, 44usize),
        (PREBOSS_OVERLAY_STATE2_FILE_OFFSET, 45usize),
        (PREBOSS_OVERLAY_STATE3_FILE_OFFSET, 45usize),
    ] {
        let start = offset as usize;
        base[start] = count as u8;
        for index in 0..count {
            let entry = start + 1 + index * SPRITE_LAYOUT_ENTRY_BYTES;
            base[entry..entry + SPRITE_LAYOUT_ENTRY_BYTES].fill(index as u8);
        }
    }
    base
}

#[test]
fn full_plan_covers_all_caption_frame_ids() {
    let p = plans(&assets(), None);
    for (scene, expected) in [(0, 16u8), (1, 56), (2, 10)] {
        let mut seen = vec![false; expected as usize];
        let mut active_scene = 0u8;
        for m in &p {
            for op in &m.cutmod.cues {
                match *op {
                    CutOp::SetUpScene(s) => active_scene = s,
                    CutOp::LoadSubs(f) if active_scene == scene && f < expected => {
                        seen[f as usize] = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(seen.iter().all(|v| *v), "scene {scene}: {seen:?}");
    }
}

#[test]
fn full_plan_fits_declared_free_runs() {
    // Current driver ends below this boundary; using the real end in the
    // integration path only gives the allocator more precise diagnostics.
    let built = build_full_cutmods(0x19F7, &assets(), None, &sprite_layout_base()).unwrap();
    assert_eq!(built.cutmod_count, 33);
    assert!(
        built
            .patches
            .iter()
            .all(|patch| patch.label != "title-overlay-stop-original-rays")
    );
    assert!(0x19F7 + built.bank0_fragment_bytes as u32 <= BANK0_FREE_END);
    assert!(BANK8_FREE_START + built.bank8_fragment_bytes as u32 <= BANK8_FREE_END);
}

#[test]
fn detours_have_unique_splice_offsets() {
    let p = plans(&assets(), None);
    let mut offsets: Vec<u32> = p.iter().map(|m| m.cutmod.splice_file_offset).collect();
    let original = offsets.len();
    offsets.sort_unstable();
    offsets.dedup();
    assert_eq!(offsets.len(), original);
}

#[test]
fn title_overlay_adds_both_deterministic_entry_paths() {
    let overlay = TitleOverlayScript {
        source_offset: 0x176123,
        pattern_bytes: 0x0F00,
    };
    let p = plans(&assets(), Some(overlay));
    assert_eq!(p.len(), 35);
    assert_eq!(p[0].cutmod.splice_file_offset, 0x1116A);
    assert_eq!(p[1].cutmod.splice_file_offset, 0x1099C);
    let built =
        build_full_cutmods(0x19F7, &assets(), Some(overlay), &sprite_layout_base()).unwrap();
    assert_eq!(built.cutmod_count, 35);
    assert!(
        built
            .patches
            .iter()
            .any(|patch| patch.label == "title-overlay-stop-original-rays")
    );
    let overlay_only = build_title_overlay_cutmods(overlay).unwrap();
    assert_eq!(overlay_only.cutmod_count, 2);
    assert_eq!(overlay_only.patches.len(), 5);
    let cleanup = overlay_only
        .patches
        .iter()
        .find(|patch| patch.label == "title-overlay-stop-original-rays")
        .unwrap();
    assert_eq!(cleanup.file_offset, 0x11199);
    assert_eq!(cleanup.expected(), Some(&[0x0E, 0x04][..]));
    assert_eq!(cleanup.bytes, vec![0x0F, 0x04]);
}

#[test]
fn preboss_overlay_records_compact_the_reference_selection() {
    let base = sprite_layout_base();
    let built = build_full_cutmods(0x19F7, &assets(), None, &base).unwrap();
    for (label, offset, original_count, retained) in [
        (
            "preboss-overlay-state1",
            PREBOSS_OVERLAY_STATE1_FILE_OFFSET,
            44usize,
            PREBOSS_OVERLAY_STATE1_RETAINED.as_slice(),
        ),
        (
            "preboss-overlay-state2",
            PREBOSS_OVERLAY_STATE2_FILE_OFFSET,
            45usize,
            PREBOSS_OVERLAY_STATE23_RETAINED.as_slice(),
        ),
        (
            "preboss-overlay-state3",
            PREBOSS_OVERLAY_STATE3_FILE_OFFSET,
            45usize,
            PREBOSS_OVERLAY_STATE23_RETAINED.as_slice(),
        ),
    ] {
        let patch = built
            .patches
            .iter()
            .find(|patch| patch.label == label)
            .unwrap();
        let record_len = 1 + original_count * SPRITE_LAYOUT_ENTRY_BYTES;
        let start = offset as usize;
        assert_eq!(patch.expected(), Some(&base[start..start + record_len]));
        assert_eq!(patch.bytes[0] as usize, retained.len());
        let actual: Vec<usize> = patch.bytes[1..1 + retained.len() * SPRITE_LAYOUT_ENTRY_BYTES]
            .chunks_exact(SPRITE_LAYOUT_ENTRY_BYTES)
            .map(|entry| entry[0] as usize)
            .collect();
        assert_eq!(actual, retained);
        let compacted_len = 1 + retained.len() * SPRITE_LAYOUT_ENTRY_BYTES;
        assert_eq!(
            &patch.bytes[compacted_len..],
            &base[start + compacted_len..start + record_len]
        );
    }
}

#[test]
fn preboss_overlay_records_reject_an_unexpected_source_count() {
    let mut base = sprite_layout_base();
    base[PREBOSS_OVERLAY_STATE2_FILE_OFFSET as usize] = 44;
    let error = build_full_cutmods(0x19F7, &assets(), None, &base)
        .unwrap_err()
        .to_string();
    assert!(error.contains("preboss-overlay-state2"));
    assert!(error.contains("expected 45 JP sprite entries"));
}
