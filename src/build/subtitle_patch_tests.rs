use super::*;

/// Build a well-formed sprite block of `n` patterns (contents irrelevant here).
fn block(n: usize) -> Vec<u8> {
    let mut b = vec![n as u8];
    b.extend(std::iter::repeat_n(0u8, n * SPRITE_PATTERN_SIZE)); // patterns
    b.extend(std::iter::repeat_n(0u8, n * 2)); // attributes
    b
}

#[test]
fn catalog_regions_are_consecutive_2mb_blocks() {
    // region_sector = 0x121 + slot*0x400, each 2 MB.
    assert_eq!(CATALOG.len(), 3);
    for (slot, c) in CATALOG.iter().enumerate() {
        assert_eq!(c.region_sector, 0x121 + slot * 0x400);
        assert_eq!(c.region_sectors, 0x400);
        assert_eq!(c.region_capacity(), 2 * 1024 * 1024);
        assert!(
            c.base_len < c.region_capacity(),
            "{} base exceeds region",
            c.name
        );
    }
    assert_eq!(cutscene("preboss").unwrap().region_iso_off(), 0x521 * 0x800);
    assert!(cutscene("nope").is_none());

    // base extents byte-verified against JP Track 02 (pregap 225).
    assert_eq!(cutscene("intro").unwrap().base_len, 0x176000);
    assert_eq!(cutscene("preboss").unwrap().base_len, 0x09D000);
    assert_eq!(cutscene("ending").unwrap().base_len, 0x07E000);
    // frame counts match the EN caption inventory (16 + 56 + 10 = 82).
    let total: usize = CATALOG.iter().map(|c| c.frame_count).sum();
    assert_eq!(total, 82);
}

#[test]
fn intro_y_offset_only_for_frames_3_to_15() {
    let intro = cutscene("intro").unwrap();
    assert_eq!(intro.frame_y_off(0), 0);
    assert_eq!(intro.frame_y_off(2), 0);
    assert_eq!(intro.frame_y_off(3), -8);
    assert_eq!(intro.frame_y_off(15), -8);
    // preboss/ending never shift
    assert_eq!(cutscene("preboss").unwrap().frame_y_off(3), 0);
}

#[test]
fn offsets_follow_addcutscene_formula() {
    // base_len = 0x1000; two frames of 3 and 2 patterns.
    let base = 0x1000;
    let a = assemble_subtitles(base, 0x200000, &[block(3), block(2)]).unwrap();

    // frame 0: count byte at base; patterns at base+1; attrs at base+1+3*0x80.
    assert_eq!(a.frames[0].num_patterns, 3);
    assert_eq!(a.frames[0].patterns_offset, base + 1);
    assert_eq!(a.frames[0].attributes_offset, base + 1 + 3 * 0x80);
    assert_eq!(a.frames[0].patterns_size, 3 * 0x80);
    assert_eq!(a.frames[0].attributes_size, 3 * 2);

    // frame 1 starts after frame 0's full block (1 + 130*3 bytes).
    let f0_size = 1 + 130 * 3;
    assert_eq!(a.frames[1].patterns_offset, base + f0_size + 1);
    assert_eq!(a.frames[1].attributes_offset, base + f0_size + 1 + 2 * 0x80);

    // appended bytes = the two blocks concatenated.
    assert_eq!(a.appended.len(), (1 + 130 * 3) + (1 + 130 * 2));
}

#[test]
fn capacity_overflow_is_an_error() {
    // base fills almost the whole region; a frame tips it over.
    let cap = 0x1000;
    let err = assemble_subtitles(cap - 10, cap, &[block(1)]).unwrap_err();
    assert!(err.to_string().contains("exceeds region capacity"), "{err}");
}

#[test]
fn malformed_block_is_rejected() {
    // claims 2 patterns but is too short.
    let bad = vec![2u8, 0, 0, 0];
    let err = assemble_subtitles(0, 0x200000, &[bad]).unwrap_err();
    assert!(err.to_string().contains("block len"), "{err}");
}

#[test]
fn attribute_buffer_overflow_is_rejected() {
    let err = assemble_subtitles(0, 0x200000, &[block(33)]).unwrap_err();
    assert!(
        err.to_string().contains("32-pattern attribute buffer"),
        "{err}"
    );
}

#[test]
fn original_load_sectors_match_jp_specifiers() {
    // Byte-verified JP load-spec size words: intro 0x2EC, preboss 0x13A, ending 0x0FC.
    assert_eq!(cutscene("intro").unwrap().original_load_sectors(), 0x2EC);
    assert_eq!(cutscene("preboss").unwrap().original_load_sectors(), 0x13A);
    assert_eq!(cutscene("ending").unwrap().original_load_sectors(), 0x0FC);
    // Load specs live at the byte-verified offsets.
    assert_eq!(cutscene("intro").unwrap().load_base, "boot2_1121");
    assert_eq!(cutscene("intro").unwrap().load_spec_offset, 0x06);
    assert_eq!(cutscene("preboss").unwrap().load_spec_offset, 0x2FBE8);
    assert_eq!(cutscene("ending").unwrap().load_spec_offset, 0x2FC4C);
}

#[test]
fn load_size_patch_widens_size_word() {
    let intro = cutscene("intro").unwrap();
    // Append 3 sectors' worth of captions → size grows 0x2EC → 0x2EF.
    let patch = load_size_patch(intro, 3 * 0x800).unwrap();
    assert_eq!(patch.file_offset, (0x06 + 3) as u32); // size word after the 3-byte sector num
    assert_eq!(patch.expected(), Some(&[0xEC, 0x02][..]));
    assert_eq!(patch.bytes, vec![0xEF, 0x02]); // 0x2EF little-endian
    // A partial sector still rounds up to a whole sector.
    let patch2 = load_size_patch(intro, 1).unwrap();
    assert_eq!(patch2.bytes, vec![0xED, 0x02]); // 0x2EC + 1
}

#[test]
fn load_size_patch_rejects_region_overflow() {
    let intro = cutscene("intro").unwrap();
    // base is 0x2EC sectors; region is 0x400 → only 0x114 sectors free.
    let too_big = 0x200 * 0x800;
    assert!(
        load_size_patch(intro, too_big)
            .unwrap_err()
            .to_string()
            .contains("exceeds region")
    );
}

#[test]
fn empty_frame_list_assembles_to_nothing() {
    let a = assemble_subtitles(0x1000, 0x200000, &[]).unwrap();
    assert!(a.appended.is_empty());
    assert!(a.frames.is_empty());
}
