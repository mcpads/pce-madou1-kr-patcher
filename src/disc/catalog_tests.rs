use super::*;

#[test]
fn catalog_has_eleven_entries() {
    assert_eq!(BASE_FILES.len(), 11);
}

#[test]
fn catalog_sizes_match_known_byte_counts() {
    // Cross-check a few entries against madou1pcetools/base sizes.
    let by_name: std::collections::HashMap<_, _> = BASE_FILES.iter().map(|b| (b.name, b)).collect();
    assert_eq!(by_name["boot_11.bin"].size(), 4096);
    assert_eq!(by_name["boot2_1121.bin"].size(), 6144);
    assert_eq!(by_name["intro_21.bin"].size(), 100352);
    assert_eq!(by_name["loading_1129.bin"].size(), 98304);
    assert_eq!(by_name["dungeon_12B1.bin"].size(), 206848);
    assert_eq!(by_name["cutscene0_121.bin"].size(), 1_531_904);
    assert_eq!(by_name["cutscene1_521.bin"].size(), 643_072);
    assert_eq!(by_name["cutscene2_921.bin"].size(), 516_096);
    assert_eq!(by_name["error_accard_1221.bin"].size(), 2048);
}

#[test]
fn lbas_match_filename_hex_suffix() {
    // Files whose names encode the LBA as hex must agree with the catalog.
    let by_name: std::collections::HashMap<_, _> = BASE_FILES.iter().map(|b| (b.name, b)).collect();
    assert_eq!(by_name["boot_11.bin"].lba, 0x11);
    assert_eq!(by_name["boot2_1121.bin"].lba, 0x1121);
    assert_eq!(by_name["intro_21.bin"].lba, 0x21);
    assert_eq!(by_name["dungeon_12B1.bin"].lba, 0x12B1);
    assert_eq!(by_name["loading_1129.bin"].lba, 0x1129);
    assert_eq!(by_name["cutscene0_121.bin"].lba, 0x121);
    assert_eq!(by_name["cutscene1_521.bin"].lba, 0x521);
    assert_eq!(by_name["cutscene2_921.bin"].lba, 0x921);
    assert_eq!(by_name["error_accard_1221.bin"].lba, 0x1221);
    assert_eq!(by_name["error_clearbak_1269.bin"].lba, 0x1269);
    assert_eq!(by_name["error_clearfiles_12D9.bin"].lba, 0x12D9);
}

/// `error_clearfiles_12D9` falls inside `dungeon_12B1`'s 101-sector footprint
/// at file offset 0x14000. madou1pcetools keeps both as separate `base/` files
/// (the EN patch writes dungeon first, then error_clearfiles on top of that
/// region). Encode this known overlap explicitly so future catalog edits
/// don't hide a regression.
#[test]
fn known_overlap_only_inside_dungeon() {
    let dungeon = BASE_FILES
        .iter()
        .find(|b| b.name == "dungeon_12B1.bin")
        .unwrap();
    let dungeon_end = dungeon.lba + dungeon.sectors;

    for entry in BASE_FILES {
        if entry.name == "dungeon_12B1.bin" {
            continue;
        }
        let starts_in = entry.lba >= dungeon.lba && entry.lba < dungeon_end;
        let ends_in =
            entry.lba + entry.sectors > dungeon.lba && entry.lba + entry.sectors <= dungeon_end;
        let overlap = starts_in || ends_in;
        if overlap {
            // Only error_clearfiles_12D9 is allowed to overlap dungeon_12B1.
            assert_eq!(
                entry.name,
                "error_clearfiles_12D9.bin",
                "unexpected overlap: {} ({}..{}) overlaps dungeon ({}..{})",
                entry.name,
                entry.lba,
                entry.lba + entry.sectors,
                dungeon.lba,
                dungeon_end,
            );
        }
    }

    // And cross-check non-dungeon entries don't overlap each other.
    let mut others: Vec<_> = BASE_FILES
        .iter()
        .filter(|b| b.name != "dungeon_12B1.bin")
        .collect();
    others.sort_by_key(|b| b.lba);
    for w in others.windows(2) {
        let a = w[0];
        let b = w[1];
        assert!(
            a.lba + a.sectors <= b.lba,
            "overlap: {} vs {}",
            a.name,
            b.name,
        );
    }
}
