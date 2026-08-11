use super::*;

#[test]
fn patch_tilemap_writes_only_requested_rectangle() {
    let mut base = vec![0xAA; MAP_BYTES];
    // Make every BAT word distinguishable enough to catch row-stride mistakes.
    for (i, b) in base.iter_mut().enumerate() {
        *b = (i & 0xFF) as u8;
    }
    let patch = vec![0xCC; 3 * 2 * 2]; // 3 tiles wide, 2 rows
    let out = patched_map(&base, &patch, 5, 7, 3).unwrap();
    for row in 0..2 {
        let at = ((7 + row) * 64 + 5) * 2;
        assert_eq!(&out[at..at + 6], &[0xCC; 6]);
    }
    let first = (7 * 64 + 5) * 2;
    assert_eq!(&out[..first], &base[..first]);
}

#[test]
fn patch_tilemap_rejects_bad_row_size() {
    let err = patched_map(&vec![0; MAP_BYTES], &[0; 5], 0, 0, 3).unwrap_err();
    assert!(err.to_string().contains("row-aligned"));
}

/// Development oracle only: the production build never reads the ignored
/// English-patch checkout, but this proves the native encoder reproduces its
/// five known-good support assets byte for byte.
#[test]
#[ignore = "requires extracted originals and the ignored reference checkout"]
fn native_support_encoder_matches_reference_outputs() {
    let preboss = std::fs::read("out/extracted/base/cutscene1_521.bin").unwrap();
    let ending = std::fs::read("out/extracted/base/cutscene2_921.bin").unwrap();
    let source = Path::new("madou1pcetools/madou1pce/rsrc/cut_patches");
    let oracle = Path::new("madou1pcetools/madou1pce/out");

    let mut palette0 = palette_lines_from_bytes(&preboss[0x1A001..0x1A201]).unwrap();
    let p0 = encode_support(source, "preboss_0", &mut palette0, &[3, 4], 0x7A0, 0x60).unwrap();
    let p1 = encode_support(source, "preboss_1", &mut palette0, &[5, 6, 7], 0x7A8, 0x58).unwrap();

    let mut palette2 = palette_lines_from_bytes(&preboss[0x5BE01..0x5C001]).unwrap();
    let p2 = encode_support(
        source,
        "preboss_2",
        &mut palette2,
        &[3, 4, 5, 6, 7],
        0x780,
        0x80,
    )
    .unwrap();
    let p3 = encode_support(
        source,
        "preboss_3",
        &mut palette2,
        &[8, 9, 10, 11, 12],
        0x100,
        0x100,
    )
    .unwrap();

    let mut ending_palette = palette_lines_from_bytes(&ending[0x31001..0x31201]).unwrap();
    let e0 = encode_support(
        source,
        "ending_0",
        &mut ending_palette,
        &[8, 9, 10, 11, 12],
        0x440,
        0xC0,
    )
    .unwrap();

    for (name, encoded) in [
        ("preboss_0", p0),
        ("preboss_1", p1),
        ("preboss_2", p2),
        ("preboss_3", p3),
        ("ending_0", e0),
    ] {
        assert_eq!(
            encoded.map,
            std::fs::read(oracle.join(format!("cut_patches/{name}.map"))).unwrap(),
            "{name}.map"
        );
        assert_eq!(
            encoded.tiles,
            std::fs::read(oracle.join(format!("cut_patches/{name}.bin"))).unwrap(),
            "{name}.bin"
        );
    }
    assert_eq!(
        palette_lines_to_bytes(&palette0).unwrap(),
        std::fs::read(oracle.join("pal/preboss_0.pal")).unwrap()
    );
    assert_eq!(
        palette_lines_to_bytes(&palette2).unwrap(),
        std::fs::read(oracle.join("pal/preboss_2.pal")).unwrap()
    );
    assert_eq!(
        palette_lines_to_bytes(&ending_palette).unwrap(),
        std::fs::read(oracle.join("pal/ending_0.pal")).unwrap()
    );
}
