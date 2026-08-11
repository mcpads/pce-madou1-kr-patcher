use super::*;

#[test]
fn full_graphics_stage_fails_when_a_required_png_is_missing() {
    let temp = tempfile::tempdir().unwrap();
    let mut disc = TrackedDisc::empty(1);
    let options = GraphicsPatchOptions {
        kr_dir: temp.path().to_path_buf(),
        surfaces: Vec::new(),
        verbose: false,
    };

    let error = match apply_graphics_patch(&mut disc, 0, &options) {
        Err(error) => error,
        Ok(_) => panic!("missing required PNG must fail"),
    };
    assert!(
        error
            .to_string()
            .contains("missing required graphics asset button_yesno")
    );
    assert_eq!(disc.modified_sector_count(), 0);
}

#[test]
fn selected_unknown_surface_fails_before_disc_access() {
    let mut disc = TrackedDisc::empty(1);
    let options = GraphicsPatchOptions {
        kr_dir: PathBuf::new(),
        surfaces: vec!["not-a-surface".to_string()],
        verbose: false,
    };

    let error = match apply_graphics_patch(&mut disc, 0, &options) {
        Err(error) => error,
        Ok(_) => panic!("unknown surface must fail"),
    };
    assert!(error.to_string().contains("unknown graphics surface"));
    assert_eq!(disc.modified_sector_count(), 0);
}

#[test]
fn selected_dungeon_source_only_surface_fails_before_disc_access() {
    let mut disc = TrackedDisc::empty(1);
    let options = GraphicsPatchOptions {
        kr_dir: PathBuf::new(),
        surfaces: vec!["dungeon_wall_inscription".to_string()],
        verbose: false,
    };

    let error = match apply_graphics_patch(&mut disc, 0, &options) {
        Err(error) => error,
        Ok(_) => panic!("source-only surface must not enter the patch path"),
    };
    assert!(error.to_string().contains("source-extraction only"));
    assert_eq!(disc.modified_sector_count(), 0);
}

#[test]
fn title_medallion_uses_outline_palette_index_without_growing_ink() {
    let mut baseline = RgbaImage {
        width: 320,
        height: 160,
        data: vec![0; 320 * 160 * 4],
    };
    for pixel in baseline.data.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    let mut map = vec![0u8; 64 * 32 * 2];
    for entry in map.chunks_exact_mut(2) {
        entry.copy_from_slice(&0x5100u16.to_le_bytes());
    }
    let mut expected = Vec::new();
    for &(x, y) in &TITLE_MEDALLION_CENTERS {
        set_test_pixel(&mut baseline, x, y, TITLE_MEDALLION_SOURCE_INK);
        expected.push((x, y));

        // This neutral pixel is connected to orange ink and therefore belongs
        // to the glyph component.
        set_test_pixel(&mut baseline, x + 1, y, [145, 145, 182, 255]);
        expected.push((x + 1, y));

        // A disconnected neutral title ornament is not Hangul ink.
        set_test_pixel(&mut baseline, x + 5, y + 5, [145, 145, 182, 255]);
    }
    let right_edge = (
        TITLE_MEDALLION_CENTERS[0].0 + 7,
        TITLE_MEDALLION_CENTERS[0].1,
    );
    set_test_pixel(
        &mut baseline,
        right_edge.0,
        right_edge.1,
        TITLE_MEDALLION_SOURCE_INK,
    );
    expected.push(right_edge);
    let outside = (
        TITLE_MEDALLION_CENTERS[0].0 + 8,
        TITLE_MEDALLION_CENTERS[0].1,
    );
    set_test_pixel(
        &mut baseline,
        outside.0,
        outside.1,
        TITLE_MEDALLION_SOURCE_INK,
    );

    let edits = collect_title_medallion_index_edits(&baseline, &map).unwrap();
    assert_eq!(edits.medallions, [3, 2, 2, 2]);
    assert_eq!(edits.pixels.len(), expected.len());
    for &(x, y) in &expected {
        assert_eq!(
            edits.pixels.get(&(x, y)),
            Some(&TITLE_MEDALLION_OUTLINE_PALETTE_INDEX)
        );
    }
    assert!(!edits.pixels.contains_key(&outside));
}

fn set_test_pixel(image: &mut RgbaImage, x: usize, y: usize, rgba: [u8; 4]) {
    let offset = (y * image.width + x) * 4;
    image.data[offset..offset + 4].copy_from_slice(&rgba);
}
