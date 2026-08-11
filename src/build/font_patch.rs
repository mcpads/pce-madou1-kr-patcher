//! Full Korean font patch stage for `build-rom`.
//!
//! This stage is the non-PoC path: it renders the configured slot table into
//! a 16x16 1bpp glyph sheet, row-compresses it into verified dungeon ranges,
//! installs a direct decoder `ex_getfnt` hook, and writes every change through
//! `TrackedDisc` so EDC/ECC finalization sees the touched sectors.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use crc32fast::Hasher;

use crate::disc::sector::USER_DATA_SIZE;
use crate::disc::tracked::TrackedDisc;
use crate::font::{GlyphRenderer, render_glyph_sheet};
use crate::script::encoding::KoreanSlotTable;

use super::asm_patch::{BinaryPatch, apply_patches};
use super::dynamic_text_patch::plan_dynamic_text_patches;
use super::korean_font_placement::{
    CompressedFontPlan, apply_compressed_font_plan, plan_compressed_font,
};
use super::korean_poc::{
    BANK_0B_LOGICAL_BASE, JSR_BIOS_FILE_OFFSET, LITERAL_DETECT_CMP_FILE_OFFSET,
    LITERAL_HANDLER_JMP_FILE_OFFSET, encode_compressed_font_lookup_hook, encode_jsr_replacement,
    encode_literal_detection_cmp, encode_literal_handler_jmp, encode_one_byte_literal_shim,
};

pub const DUNGEON_STAGE_LABEL: &str = "text";
pub const FONT_STORAGE_STAGE_LABEL: &str = "font";
pub const VERIFIED_HOOK_FILE_OFFSET: u32 = 0x17E58;
pub const VERIFIED_HOOK_FILE_END: u32 = 0x18000;

#[derive(Debug, Clone)]
pub struct FontPatchOptions {
    pub slot_table_path: PathBuf,
    pub font_path: PathBuf,
    pub fallback_font_path: Option<PathBuf>,
    pub glyph_size_px: f32,
    pub glyph_threshold: u8,
    pub glyph_y_offset: i32,
    pub verbose: bool,
}

impl Default for FontPatchOptions {
    fn default() -> Self {
        Self {
            slot_table_path: PathBuf::from("assets/korean_slot_table.tsv"),
            font_path: PathBuf::from("assets/fonts/MaplestoryBold.ttf"),
            fallback_font_path: None,
            glyph_size_px: 16.0,
            glyph_threshold: 128,
            glyph_y_offset: 0,
            verbose: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FontPatchResult {
    pub slot_table_path: PathBuf,
    pub font_path: PathBuf,
    pub fallback_font_path: Option<PathBuf>,
    pub glyph_count: u16,
    pub glyph_sheet_bytes: usize,
    pub glyph_sheet_crc32: String,
    pub compressed_font: CompressedFontPlan,
    pub hook_offset: u32,
    pub hook_pc: u16,
    pub hook_bytes: usize,
    pub literal_shim_offset: u32,
    pub literal_shim_pc: u16,
    pub literal_shim_bytes: usize,
    pub dynamic_text_patches: usize,
}

pub fn load_slot_table(path: &Path) -> Result<KoreanSlotTable> {
    KoreanSlotTable::from_tsv_path(path)
}

pub fn apply_font_patch(
    disc: &mut TrackedDisc,
    dungeon_lba: u32,
    dungeon_byte_size: u32,
    options: &FontPatchOptions,
) -> Result<FontPatchResult> {
    if !(dungeon_byte_size as usize).is_multiple_of(USER_DATA_SIZE) {
        bail!("dungeon byte size {dungeon_byte_size} is not a multiple of {USER_DATA_SIZE}");
    }
    let sector_count = dungeon_byte_size / USER_DATA_SIZE as u32;

    let mut dungeon: Vec<u8> = Vec::with_capacity(dungeon_byte_size as usize);
    for i in 0..sector_count {
        let lba = dungeon_lba + i;
        let user = disc
            .read_user_data(lba)
            .map_err(|e| anyhow!("read dungeon LBA {lba}: {e}"))?;
        dungeon.extend_from_slice(user);
    }

    let slot_table = load_slot_table(&options.slot_table_path)
        .with_context(|| format!("load slot table {}", options.slot_table_path.display()))?;
    if slot_table.is_empty() {
        bail!(
            "slot table {} has no rows; generate/populate it before --with-font",
            options.slot_table_path.display()
        );
    }

    let mut renderer = GlyphRenderer::from_ttf(&options.font_path, options.glyph_size_px)
        .with_context(|| format!("load font {}", options.font_path.display()))?
        .with_threshold(options.glyph_threshold)
        .with_y_offset(options.glyph_y_offset);
    if let Some(fallback_path) = &options.fallback_font_path {
        renderer = renderer
            .with_fallback_ttf(fallback_path)
            .with_context(|| format!("load fallback font {}", fallback_path.display()))?;
    }
    let sheet = render_glyph_sheet(&slot_table, &renderer)?;
    if !sheet.empty_glyphs.is_empty() {
        let preview = sheet
            .empty_glyphs
            .iter()
            .take(16)
            .map(|g| format!("{}({})", g.symbol, g.codepoint))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "font chain could not render {} glyph(s): {}",
            sheet.empty_glyphs.len(),
            preview
        );
    }

    let compressed_font = plan_compressed_font(&sheet.bytes)?;
    let dynamic_text_patches = plan_dynamic_text_patches(&slot_table)?;
    let InstalledLookupHook {
        hook_offset,
        hook_pc,
        hook_bytes,
        literal_shim_offset,
        literal_shim_pc,
        literal_shim_bytes,
    } = install_full_lookup_hook(&mut dungeon, &compressed_font, &dynamic_text_patches)?;
    apply_compressed_font_plan(&mut dungeon, &compressed_font)?;

    disc.write_user_data(dungeon_lba, &dungeon, DUNGEON_STAGE_LABEL)
        .map_err(|e| anyhow!("write font-patched dungeon: {e}"))?;

    if options.verbose {
        println!(
            "font patch: {} glyph(s), {} raw bytes -> {} stored bytes in verified dungeon ranges",
            compressed_font.glyph_count,
            sheet.bytes.len(),
            compressed_font.stored_bytes
        );
        println!(
            "font hook: PC=0x{hook_pc:04X} file_off=0x{hook_offset:05X} ({} bytes)",
            hook_bytes.len()
        );
        println!("literal dispatch: compact one-byte slots plus two-byte aliases");
        println!(
            "dynamic save/floor text: {} fixed-width literal patch(es)",
            dynamic_text_patches.len()
        );
    }

    Ok(FontPatchResult {
        slot_table_path: options.slot_table_path.clone(),
        font_path: options.font_path.clone(),
        fallback_font_path: options.fallback_font_path.clone(),
        glyph_count: compressed_font.glyph_count,
        glyph_sheet_bytes: sheet.bytes.len(),
        glyph_sheet_crc32: format!("0x{:08X}", crc32(&sheet.bytes)),
        compressed_font,
        hook_offset,
        hook_pc,
        hook_bytes: hook_bytes.len(),
        literal_shim_offset,
        literal_shim_pc,
        literal_shim_bytes: literal_shim_bytes.len(),
        dynamic_text_patches: dynamic_text_patches.len(),
    })
}

#[derive(Debug)]
struct InstalledLookupHook {
    hook_offset: u32,
    hook_pc: u16,
    hook_bytes: Vec<u8>,
    literal_shim_offset: u32,
    literal_shim_pc: u16,
    literal_shim_bytes: Vec<u8>,
}

fn install_full_lookup_hook(
    dungeon: &mut [u8],
    compressed_font: &CompressedFontPlan,
    extra_patches: &[BinaryPatch],
) -> Result<InstalledLookupHook> {
    let hook_offset = VERIFIED_HOOK_FILE_OFFSET;
    let hook_pc = BANK_0B_LOGICAL_BASE + (hook_offset - 0x16000) as u16;
    let hook_bytes = encode_compressed_font_lookup_hook(
        hook_pc,
        compressed_font.metadata_pc,
        compressed_font.metadata_mpr_page,
        compressed_font.glyph_count,
    )?;
    let literal_shim_offset = hook_offset + hook_bytes.len() as u32;
    let literal_shim_pc = hook_pc + hook_bytes.len() as u16;
    let literal_shim_bytes = encode_one_byte_literal_shim(literal_shim_pc)?;
    let payload_len = hook_bytes.len() as u32 + literal_shim_bytes.len() as u32;
    let verified_capacity = VERIFIED_HOOK_FILE_END - VERIFIED_HOOK_FILE_OFFSET;
    if payload_len > verified_capacity {
        bail!(
            "font hook payload is {payload_len} bytes but verified bank 0x0B range holds {verified_capacity}"
        );
    }
    let jsr_bytes = encode_jsr_replacement(hook_pc)?;

    let mut patches = vec![
        BinaryPatch::replace(
            format!("korean_font:full_lookup_hook@{hook_pc:04X}"),
            hook_offset,
            vec![0xFF; hook_bytes.len()],
            hook_bytes.clone(),
        ),
        BinaryPatch::replace(
            format!("korean_font:literal_shim@{literal_shim_pc:04X}"),
            literal_shim_offset,
            vec![0xFF; literal_shim_bytes.len()],
            literal_shim_bytes.clone(),
        ),
        BinaryPatch::new(
            "korean_font:jsr_replacement@69CA",
            JSR_BIOS_FILE_OFFSET,
            jsr_bytes,
        ),
        BinaryPatch::new(
            "korean_font:literal_detection@6890",
            LITERAL_DETECT_CMP_FILE_OFFSET,
            encode_literal_detection_cmp(),
        ),
        BinaryPatch::new(
            "korean_font:literal_handler@690B",
            LITERAL_HANDLER_JMP_FILE_OFFSET,
            encode_literal_handler_jmp(literal_shim_pc),
        ),
    ];
    patches.extend(extra_patches.iter().cloned());
    apply_patches(dungeon, &patches)?;

    Ok(InstalledLookupHook {
        hook_offset,
        hook_pc,
        hook_bytes,
        literal_shim_offset,
        literal_shim_pc,
        literal_shim_bytes,
    })
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(bytes);
    hasher.finalize()
}

#[cfg(test)]
#[path = "font_patch_tests.rs"]
mod tests;
