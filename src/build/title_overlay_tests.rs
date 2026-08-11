use super::*;

#[test]
fn direct_patches_use_actual_count_and_checked_bank3_space() {
    let asset = TitleOverlayAsset {
        patterns: vec![0; 3 * 128],
        layout: vec![3; 1 + 3 * 8],
        sprite_count: 3,
    };
    let patches = title_overlay_intro_patches(&asset);
    assert_eq!(patches.len(), 6);
    assert_eq!(patches[0].file_offset, 0x62C7);
    assert_eq!(patches[0].bytes, vec![0xA9, 3]);
    assert_eq!(patches[4].bytes, vec![0x7E, 0x6C]);
    assert_eq!(patches[5].file_offset, OVERLAY_LAYOUT_FILE_OFFSET);
    assert_eq!(patches[5].bytes, asset.layout);
}

#[test]
fn bounding_box_tracks_visible_cycling_pixels() {
    let mut indices = vec![0; TITLE_SUBTITLE_RECT.width * TITLE_SUBTITLE_RECT.height];
    indices[2 * TITLE_SUBTITLE_RECT.width + 7] = 9;
    indices[20 * TITLE_SUBTITLE_RECT.width + 211] = 15;
    assert_eq!(bounding_box(&indices), Some((7, 2, 211, 20)));
}
