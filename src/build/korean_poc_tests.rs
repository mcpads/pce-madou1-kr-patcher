//! Unit tests for the Korean PoC patch builder. The TTF-loading path is
//! exercised by the CLI smoke test (under `tests/`) — these tests use
//! synthetic glyph bytes so they don't depend on a font file.

use super::*;

/// A 32-byte glyph filled with `0xAA` per row — easy to spot in a
/// dungeon dump and clearly distinct from the original `0xFF` padding.
fn dummy_glyph() -> [u8; 32] {
    [0xAA; 32]
}

fn dummy_sheet(count: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(count as usize * 32);
    for i in 0..count {
        out.extend([0xA0 | i; 32]);
    }
    out
}

/// Synthesize a dungeon image whose bank 0x0B (file 0x16000..0x17FFF)
/// has the right shape for the patcher: bytes [`0x16000..0x179C9`] are
/// random non-zero, the JSR-bios sequence sits at 0x169CA..=0x169CC,
/// and `0x17E00..0x17FFF` is `0xFF`-padded so `find_free_space` has
/// somewhere to land. Sized at 0x18000 so the bank fits exactly.
fn synth_dungeon_with_jsr_bios() -> Vec<u8> {
    let mut buf = vec![0u8; (BANK_0B_FILE_START + BANK_0B_SIZE) as usize];
    for (i, b) in buf.iter_mut().enumerate() {
        // Predictable non-zero filler so we can detect any unintended
        // overwrite outside the patches.
        *b = (i & 0x7F) as u8;
    }
    // Original `JSR $E060` at 0x169CA.
    buf[JSR_BIOS_FILE_OFFSET as usize] = 0x20;
    buf[JSR_BIOS_FILE_OFFSET as usize + 1] = 0x60;
    buf[JSR_BIOS_FILE_OFFSET as usize + 2] = 0xE0;
    // Free space — 0xFF run that comfortably holds 49 bytes.
    buf[0x17E00..0x18000].fill(0xFF);
    buf
}

#[test]
fn hook_asm_encoding_size_is_table_driven_len() {
    let bytes = encode_hook(0x7E52, 0xF0, 0x41, 2).unwrap();
    assert_eq!(
        bytes.len() as u32,
        HOOK_CODE_LEN,
        "expected table-driven hook size"
    );
}

#[test]
fn hook_asm_byte_layout() {
    // Reference prologue for hook_pc=0x7E52, trigger_lead=0xF0,
    // trail_base=0x41, glyph_count=2:
    //   LDA $F9; CMP #$F0; BNE use_bios
    //   LDA $F8; SEC; SBC #$41; BCC use_bios
    //   CMP #$02; BCS use_bios
    let bytes = encode_hook(0x7E52, 0xF0, 0x41, 2).unwrap();
    assert_eq!(
        &bytes[..17],
        &[
            0xA5, 0xF9, 0xC9, 0xF0, 0xD0, 0x4B, 0xA5, 0xF8, 0x38, 0xE9, 0x41, 0x90, 0x44, 0xC9,
            0x02, 0xB0, 0x40
        ],
        "hook prologue mismatch"
    );
}

#[test]
fn hook_jumps_to_bios_for_japanese_lead() {
    // The final 3 bytes forward to BIOS for non-Korean pairs.
    let bytes = encode_hook(0x7000, 0xF0, 0x41, 2).unwrap();
    assert_eq!(&bytes[HOOK_CODE_LEN as usize - 3..], &[0x4C, 0x60, 0xE0]);
}

#[test]
fn hook_copies_from_table_driven_glyph_sheet() {
    // The TII source operand initially points at hook_pc + HOOK_CODE_LEN
    // (= glyph sheet start). Earlier code self-modifies this operand by
    // adding `(trail - trail_base) * 32`.
    let hook_pc: u16 = 0x7000;
    let bytes = encode_hook(hook_pc, 0xF0, 0x41, 2).unwrap();
    let tii = 67usize;
    assert_eq!(bytes[tii], 0x73);
    let src_lo = bytes[tii + 1];
    let src_hi = bytes[tii + 2];
    let src = u16::from_le_bytes([src_lo, src_hi]);
    assert_eq!(src, hook_pc + HOOK_CODE_LEN as u16);
    let dst = u16::from_le_bytes([bytes[tii + 3], bytes[tii + 4]]);
    assert_eq!(dst, GLYPH_DEST_PTR);
    let len = u16::from_le_bytes([bytes[tii + 5], bytes[tii + 6]]);
    assert_eq!(len, GLYPH_LEN);
    assert_eq!(bytes[80], 0x60, "RTS terminates the Korean branch");
}

#[test]
fn banked_hook_switches_mpr4_for_glyph_sheet_only() {
    let hook_pc: u16 = 0x7E52;
    let glyph_pc: u16 = 0x9405;
    let bytes = encode_banked_hook(
        hook_pc,
        0xF0,
        0x41,
        60,
        glyph_pc,
        MPR4_MASK,
        MEMORY_BASE_PAGE + BANK_10_INDEX,
    )
    .unwrap();

    assert_eq!(bytes.len() as u32, BANKED_HOOK_CODE_LEN);
    assert_eq!(bytes[BANKED_TII_INSTR_OFFSET as usize], 0x73);
    let tii = BANKED_TII_INSTR_OFFSET as usize;
    let src = u16::from_le_bytes([bytes[tii + 1], bytes[tii + 2]]);
    assert_eq!(src, glyph_pc);
    let dst = u16::from_le_bytes([bytes[tii + 3], bytes[tii + 4]]);
    assert_eq!(dst, GLYPH_DEST_PTR);

    let switch = &bytes[TII_INSTR_OFFSET as usize..tii];
    assert_eq!(
        switch,
        &[
            0x43,
            MPR4_MASK,
            0x48,
            0xA9,
            MEMORY_BASE_PAGE + BANK_10_INDEX,
            0x53,
            MPR4_MASK
        ]
    );
    assert_eq!(
        &bytes[tii + 7..tii + 10],
        &[0x68, 0x53, MPR4_MASK],
        "MPR4 must be restored immediately after TII"
    );
}

#[test]
fn full_lookup_hook_fits_with_current_runtime_table() {
    let hook_pc: u16 = 0x7E52;
    let bytes = encode_full_lookup_hook(hook_pc, 0x7F30, 19).unwrap();

    assert_eq!(bytes.len() as u32, FULL_LOOKUP_HOOK_CODE_LEN);
    assert_eq!(
        bytes.len() + 136 + ONE_BYTE_LITERAL_SHIM_CODE_LEN as usize,
        425,
        "current hook, 136-byte lookup table, and one-byte shim must fit in the 430-byte bank 0x0B run"
    );
    assert_eq!(&bytes[bytes.len() - 3..], &[0x4C, 0x60, 0xE0]);
}

#[test]
fn external_font_hook_fits_verified_tail_and_calls_game_cd_loader() {
    let hook_pc = 0x7E58;
    let table_pc = hook_pc + EXTERNAL_FONT_LOOKUP_HOOK_CODE_LEN as u16;
    let bytes = encode_external_font_lookup_hook(
        hook_pc,
        table_pc,
        4,
        ExternalFontLoaderConfig {
            source_lba: 0x4367,
            sector_count: 16,
            memory_base_page: 0x83,
            signature_addr: 0x9FFE,
            signature: *b"KR",
        },
    )
    .unwrap();

    assert_eq!(bytes.len() as u32, EXTERNAL_FONT_LOOKUP_HOOK_CODE_LEN);
    assert!(
        bytes.len() + (3 + 4 * 7) + ONE_BYTE_LITERAL_SHIM_CODE_LEN as usize <= 0x1A8,
        "external hook, four-record lookup, and literal shim must fit 0x17E58..0x18000"
    );
    assert!(bytes.windows(3).any(|w| w == [0x20, 0xA4, 0x98]));
    assert!(bytes.windows(4).any(|w| w == [0xA9, 0x43, 0x85, 0xFD]));
    assert!(bytes.windows(4).any(|w| w == [0xA9, 0x67, 0x85, 0xFE]));
    assert!(bytes.windows(4).any(|w| w == [0xA9, 0x10, 0x85, 0xF8]));
    assert!(bytes.windows(4).any(|w| w == [0xA9, 0x83, 0x85, 0xFA]));
}

#[test]
fn compressed_font_hook_returns_bios_style_glyph_index_and_fits_tail() {
    let bytes = encode_compressed_font_lookup_hook(0x7E58, 0xB160, 0x7E, 797).unwrap();

    assert_eq!(
        bytes.len() + ONE_BYTE_LITERAL_SHIM_CODE_LEN as usize,
        0x1A8,
        "compressed hook and literal shim must exactly fit 0x17E58..0x18000"
    );
    assert!(
        bytes
            .windows(6)
            .any(|w| w == [0xA5, 0xFC, 0x48, 0xA5, 0xFD, 0x48]),
        "successful decode path must save the computed glyph id"
    );
    assert!(
        bytes
            .windows(6)
            .any(|w| w == [0x68, 0x85, 0xF9, 0x68, 0x85, 0xF8]),
        "successful decode path must return the glyph id through BIOS F8/F9"
    );
}

#[test]
fn full_lookup_hook_uses_two_byte_slot_bounds() {
    let bytes = encode_full_lookup_hook(0x7000, 0x7100, 2).unwrap();

    assert_eq!(
        &bytes[..24],
        &[
            0xA5, 0xF9, // LDA lead
            0xC9, 0xF0, // CMP #F0
            0x90, 0x14, // BCC direct_bios
            0xC9, 0xFD, // CMP #FD
            0xB0, 0x10, // BCS direct_bios
            0xA5, 0xF8, // LDA trail
            0xC9, 0x40, // CMP #40
            0x90, 0x0A, // BCC direct_bios
            0xC9, 0x7F, // CMP #7F
            0xF0, 0x06, // BEQ direct_bios
            0xC9, 0xFD, // CMP #FD
            0xB0, 0x02, // BCS direct_bios
        ]
    );
    assert_eq!(&bytes[26..29], &[0x4C, 0x60, 0xE0]);
}

#[test]
fn full_lookup_hook_self_modifies_mpr_and_tii_source() {
    let hook_pc: u16 = 0x7200;
    let table_pc: u16 = 0x72E0;
    let bytes = encode_full_lookup_hook(hook_pc, table_pc, 17).unwrap();

    let tma = bytes
        .windows(2)
        .position(|w| w == [0x43, MPR4_MASK])
        .expect("TMA #MPR4");
    assert_eq!(bytes[tma + 2], 0x48, "old MPR4 is pushed");

    let tam_before_tii = bytes[tma + 5..]
        .windows(2)
        .position(|w| w == [0x53, MPR4_MASK])
        .expect("TAM #MPR4 before TII")
        + tma
        + 5;
    let mpr_lda = tam_before_tii - 2;
    assert_eq!(bytes[mpr_lda], 0xA9, "MPR page is loaded immediate");

    let tii = tam_before_tii + 2;
    assert_eq!(bytes[tii], 0x73);
    let tii_src_operand_pc = hook_pc + tii as u16 + 1;
    let tii_src = u16::from_le_bytes([bytes[tii + 1], bytes[tii + 2]]);
    assert_eq!(tii_src, 0x0000, "runtime hook patches this operand");
    let tii_dst = u16::from_le_bytes([bytes[tii + 3], bytes[tii + 4]]);
    let tii_len = u16::from_le_bytes([bytes[tii + 5], bytes[tii + 6]]);
    assert_eq!(tii_dst, GLYPH_DEST_PTR);
    assert_eq!(tii_len, GLYPH_LEN);

    assert!(
        bytes
            .windows(3)
            .any(|w| { w[0] == 0x8D && u16::from_le_bytes([w[1], w[2]]) == tii_src_operand_pc }),
        "hook must store computed source low byte into the TII operand"
    );
    assert!(
        bytes.windows(3).any(|w| {
            w[0] == 0x8D && u16::from_le_bytes([w[1], w[2]]) == tii_src_operand_pc + 1
        }),
        "hook must store computed source high byte into the TII operand"
    );
    assert_eq!(&bytes[tii + 7..tii + 10], &[0x68, 0x53, MPR4_MASK]);
}

#[test]
fn full_lookup_hook_rejects_empty_table() {
    let err = encode_full_lookup_hook(0x7000, 0x7100, 0).unwrap_err();
    assert!(err.to_string().contains("record_count"));
}

#[test]
fn one_byte_literal_shim_converts_gap_bytes_and_preserves_two_byte_path() {
    let bytes = encode_one_byte_literal_shim(0x7F0C).unwrap();

    assert_eq!(bytes.len() as u32, ONE_BYTE_LITERAL_SHIM_CODE_LEN);
    assert_eq!(&bytes[..4], &[0xC0, 0x80, 0xB0, 0x20]);
    assert!(
        bytes.windows(2).any(|w| w == [0xA2, TWO_BYTE_LEAD_MIN]),
        "one-byte path must synthesize lead F0 before calling the glyph hook"
    );
    assert!(
        bytes.windows(3).any(|w| w == [0x20, 0xE1, 0x72]),
        "one-byte path must increment the script pointer once"
    );
    assert!(
        bytes.windows(3).any(|w| w == [0x20, 0xDB, 0x72]),
        "two-byte path must keep the original two-byte pointer increment"
    );
    assert_eq!(
        bytes
            .windows(3)
            .filter(|w| *w == [0x20, 0xAB, 0x69])
            .count(),
        2,
        "both literal paths must call the original glyph wrapper"
    );
    assert_eq!(
        bytes
            .windows(3)
            .filter(|w| *w == [0x4C, 0x1D, 0x69])
            .count(),
        2,
        "both literal paths must rejoin after the original literal prep"
    );
}

#[test]
fn bank10_layout_scans_actual_free_run() {
    let mut dungeon = synth_dungeon_with_jsr_bios();
    dungeon.resize((BANK_10_FILE_START + BANK_10_SIZE) as usize, 0x11);
    dungeon[0x21405..0x22000].fill(0xFF);
    let opts = KoreanPocOptions {
        glyph_sheet_placement: GlyphSheetPlacement::Bank10Mpr4,
        font_path: PathBuf::from("/dev/null"),
        ..KoreanPocOptions::default()
    };

    let layout = resolve_patch_layout(&dungeon, &opts, 60 * GLYPH_LEN as u32).unwrap();

    assert_eq!(layout.glyph_offset, 0x21405);
    assert_eq!(layout.glyph_pc, 0x9405);
    assert_eq!(
        layout.glyph_mpr_page,
        Some(MEMORY_BASE_PAGE + BANK_10_INDEX)
    );
    assert_eq!(
        layout.glyph_sheet_placement,
        GlyphSheetPlacement::Bank10Mpr4
    );
}

#[test]
fn apply_patches_modifies_jsr_at_169ca() {
    let mut dungeon = synth_dungeon_with_jsr_bios();
    let hook_offset = 0x17E00;
    let glyph_offset = hook_offset + HOOK_CODE_LEN;
    let hook_pc = BANK_0B_LOGICAL_BASE + (hook_offset - BANK_0B_FILE_START) as u16;
    let hook_bytes = encode_hook(hook_pc, 0xF0, 0x41, 1).unwrap();
    let jsr_bytes = encode_jsr_replacement(hook_pc).unwrap();
    let glyph = dummy_glyph();

    let result = apply_korean_poc_patches_with_glyph(
        &mut dungeon,
        hook_offset,
        glyph_offset,
        hook_pc,
        &hook_bytes,
        &jsr_bytes,
        &glyph,
    )
    .unwrap();

    // JSR replacement must be JSR <hook_pc>.
    let off = JSR_BIOS_FILE_OFFSET as usize;
    assert_eq!(dungeon[off], 0x20);
    assert_eq!(dungeon[off + 1], (hook_pc & 0xFF) as u8);
    assert_eq!(dungeon[off + 2], ((hook_pc >> 8) & 0xFF) as u8);
    assert_eq!(result.jsr_replacement_offset, JSR_BIOS_FILE_OFFSET);
    assert_eq!(result.hook_pc, hook_pc);
}

#[test]
fn glyph_data_embedded_correctly() {
    let mut dungeon = synth_dungeon_with_jsr_bios();
    let hook_offset = 0x17E00;
    let glyph_offset = hook_offset + HOOK_CODE_LEN;
    let hook_pc = BANK_0B_LOGICAL_BASE + (hook_offset - BANK_0B_FILE_START) as u16;
    let hook_bytes = encode_hook(hook_pc, 0xF0, 0x41, 1).unwrap();
    let jsr_bytes = encode_jsr_replacement(hook_pc).unwrap();
    let glyph = dummy_glyph();

    apply_korean_poc_patches_with_glyph(
        &mut dungeon,
        hook_offset,
        glyph_offset,
        hook_pc,
        &hook_bytes,
        &jsr_bytes,
        &glyph,
    )
    .unwrap();

    let go = glyph_offset as usize;
    assert_eq!(&dungeon[go..go + 32], &glyph[..]);
    // Hook code immediately precedes glyph.
    assert_eq!(&dungeon[hook_offset as usize..go], &hook_bytes[..]);
}

#[test]
fn glyph_sheet_embeds_multiple_glyphs() {
    let mut dungeon = synth_dungeon_with_jsr_bios();
    let hook_offset = 0x17E00;
    let glyph_offset = hook_offset + HOOK_CODE_LEN;
    let hook_pc = BANK_0B_LOGICAL_BASE + (hook_offset - BANK_0B_FILE_START) as u16;
    let hook_bytes = encode_hook(hook_pc, 0xF0, 0x41, 2).unwrap();
    let jsr_bytes = encode_jsr_replacement(hook_pc).unwrap();
    let sheet = dummy_sheet(2);

    let result = apply_korean_poc_patches_with_glyph_sheet(
        &mut dungeon,
        PatchLayout {
            hook_offset,
            glyph_offset,
            hook_pc,
            glyph_pc: hook_pc + HOOK_CODE_LEN as u16,
            glyph_sheet_placement: GlyphSheetPlacement::InlineAfterHook,
            glyph_mpr_page: None,
        },
        &hook_bytes,
        &jsr_bytes,
        &sheet,
        2,
    )
    .unwrap();

    let go = glyph_offset as usize;
    assert_eq!(&dungeon[go..go + 64], &sheet[..]);
    assert_eq!(result.glyph_count, 2);
    assert_eq!(result.glyph_sheet_bytes, sheet);
    assert_eq!(result.glyph_bytes, [0xA0; 32]);
}

#[test]
fn rejects_trigger_lead_below_f0() {
    let mut dungeon = synth_dungeon_with_jsr_bios();
    let opts = KoreanPocOptions {
        trigger_lead: 0xEF,
        font_path: PathBuf::from("/dev/null"), // never reached
        ..KoreanPocOptions::default()
    };
    let err = apply_korean_poc_patches(&mut dungeon, &opts).unwrap_err();
    assert!(err.to_string().contains("must be >= 0xF0"));
}

#[test]
fn rejects_undersized_dungeon() {
    let mut tiny = vec![0u8; 0x100];
    let opts = KoreanPocOptions {
        font_path: PathBuf::from("/dev/null"),
        ..KoreanPocOptions::default()
    };
    let err = apply_korean_poc_patches(&mut tiny, &opts).unwrap_err();
    assert!(err.to_string().contains("dungeon image too small"));
}
