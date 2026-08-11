use super::*;
use crate::build::korean_font_placement::{
    COMPRESSED_FONT_METADATA_OFFSET, COMPRESSED_FONT_METADATA_PAGE, COMPRESSED_FONT_METADATA_PC,
    CompressedFontPlan,
};
use crate::build::korean_poc::ONE_BYTE_LITERAL_SHIM_CODE_LEN;
use crate::script::encoding::ONE_BYTE_SLOT_MIN;

fn synthetic_compressed_font() -> CompressedFontPlan {
    CompressedFontPlan {
        glyph_count: 797,
        raw_bytes: 797 * 32,
        compressed_block_bytes: 0,
        metadata_offset: COMPRESSED_FONT_METADATA_OFFSET,
        metadata_pc: COMPRESSED_FONT_METADATA_PC,
        metadata_mpr_page: COMPRESSED_FONT_METADATA_PAGE,
        metadata_bytes_len: 0,
        stored_bytes: 0,
        blocks: Vec::new(),
        metadata_bytes: Vec::new(),
    }
}

fn synthetic_dungeon() -> Vec<u8> {
    let mut dungeon = vec![0x11; 0x22000];
    dungeon[JSR_BIOS_FILE_OFFSET as usize..JSR_BIOS_FILE_OFFSET as usize + 3]
        .copy_from_slice(&[0x20, 0x60, 0xE0]);
    dungeon[0x17E52..0x18000].fill(0xFF);
    dungeon
}

#[test]
fn full_lookup_hook_and_table_install_in_bank0b_free_run() {
    let mut dungeon = synthetic_dungeon();
    let compressed_font = synthetic_compressed_font();

    let InstalledLookupHook {
        hook_offset,
        hook_pc,
        literal_shim_offset,
        literal_shim_pc,
        hook_bytes,
        literal_shim_bytes,
    } = install_full_lookup_hook(&mut dungeon, &compressed_font, &[]).unwrap();

    assert_eq!(hook_offset, VERIFIED_HOOK_FILE_OFFSET);
    assert_eq!(hook_pc, 0x7E58);
    assert_eq!(literal_shim_offset, hook_offset + hook_bytes.len() as u32);
    assert_eq!(literal_shim_pc, hook_pc + hook_bytes.len() as u16);
    assert_eq!(
        literal_shim_bytes.len() as u32,
        ONE_BYTE_LITERAL_SHIM_CODE_LEN
    );
    assert!(hook_bytes.len() + literal_shim_bytes.len() <= 0x1A8);
    assert_eq!(
        &dungeon
            [literal_shim_offset as usize..literal_shim_offset as usize + literal_shim_bytes.len()],
        &literal_shim_bytes[..]
    );

    let jsr = &dungeon[JSR_BIOS_FILE_OFFSET as usize..JSR_BIOS_FILE_OFFSET as usize + 3];
    assert_eq!(jsr, &encode_jsr_replacement(hook_pc).unwrap());
    assert_eq!(
        &dungeon
            [LITERAL_DETECT_CMP_FILE_OFFSET as usize..LITERAL_DETECT_CMP_FILE_OFFSET as usize + 2],
        &[0xC9, ONE_BYTE_SLOT_MIN]
    );
    assert_eq!(
        &dungeon[LITERAL_HANDLER_JMP_FILE_OFFSET as usize
            ..LITERAL_HANDLER_JMP_FILE_OFFSET as usize + 3],
        &encode_literal_handler_jmp(literal_shim_pc)[..]
    );
}

#[test]
fn full_lookup_hook_install_reports_short_bank0b_run() {
    let mut dungeon = synthetic_dungeon();
    dungeon[VERIFIED_HOOK_FILE_OFFSET as usize + 100..VERIFIED_HOOK_FILE_END as usize].fill(0x00);

    let err =
        install_full_lookup_hook(&mut dungeon, &synthetic_compressed_font(), &[]).unwrap_err();

    assert!(err.to_string().contains("source mismatch"));
}
