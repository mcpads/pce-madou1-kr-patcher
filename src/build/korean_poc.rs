//! Korean PoC patch builder — table-driven "ex_getfnt" hook, the cheapest
//! incremental path from the 1-glyph display PoC toward a real Korean
//! font sheet (`docs/09 § 5`).
//!
//! Three artefacts go into `dungeon_12B1.bin`:
//!
//! 1. **JSR replacement** at file offset `0x169CA` (logical PC `$69CA`):
//!    the original `JSR $E060` (BIOS `ex_getfnt`) becomes
//!    `JSR <hook_pc>`. Three bytes total.
//! 2. **Hook function** placed in bank 0x0B free space (logical
//!    PC `$6000–$7FFF`). Synthesised via [`crate::pce::encode::encode_sequence`]
//!    so the byte layout matches whatever the disassembler would later
//!    produce.
//! 3. **Glyph sheet** — `N * 32` bytes of 16×16 1bpp glyphs produced by
//!    [`crate::font::korean_glyph::GlyphRenderer`]. Small PoCs lay it down
//!    immediately after the hook. The storage-expansion PoC keeps the hook in
//!    bank 0x0B but places the sheet in a scanned free run inside bank 0x10,
//!    temporarily mapping that page into MPR4 while copying a glyph.
//!
//! Hook semantics: when invoked it sees the BIOS calling convention from
//! `08 § 9` /`09 § 2.1` — `_AL=$F8` trail, `_AH=$F9` lead, `_BX=$FA-$FB`
//! destination buffer. It checks the chosen Korean lead byte and a
//! contiguous trail-byte window. If the pair is in that window, it derives
//! `glyph_index = trail - trail_base`, self-modifies the source operand of
//! a local `TII`, and copies the selected 32-byte glyph to `$67F1` (the
//! hard-coded destination the original game always sets, see
//! `disasm:$69C0..=$69C8`). Non-Korean pairs forward to the BIOS via
//! `JMP $E060`, which RTSes back to the original caller exactly as if the
//! hook had never run.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};

use crate::font::korean_glyph::GlyphRenderer;
use crate::pce::encode::encode_sequence;
use crate::pce::instruction::{AddrMode, FlowKind, Instruction, Operation};
use crate::script::encoding::{
    ONE_BYTE_SLOT_MAX, ONE_BYTE_SLOT_MIN, TWO_BYTE_LEAD_MAX, TWO_BYTE_LEAD_MIN, TWO_BYTE_TRAIL_MAX,
    TWO_BYTE_TRAIL_MIN,
};

use super::asm_patch::{BinaryPatch, find_free_space};

/// File offset of the `JSR $E060` instruction in `dungeon_12B1.bin`. The
/// 3 bytes at this offset are `20 60 E0` in the JP base
/// (`disasm:$69CA`).
pub const JSR_BIOS_FILE_OFFSET: u32 = 0x169CA;

/// Bank 0x0B is mapped at logical $6000 by the dungeon-text
/// interpreter, and lives at file offset 0x16000..=0x17FFF.
pub const BANK_0B_FILE_START: u32 = 0x16000;
pub const BANK_0B_LOGICAL_BASE: u16 = 0x6000;
pub const BANK_0B_SIZE: u32 = 0x2000;

/// `dungeon_12B1.bin` is loaded into CD RAM starting at physical page
/// `0x68`. File bank `N` is mapped by writing `0x68 + N` to an MPR.
pub const MEMORY_BASE_PAGE: u8 = 0x68;

/// Bank 0x10 is the first larger page the English patch also used for
/// text resources. In the unmodified JP base the whole page is not free,
/// so the patcher scans this window for an actual 0xFF/0x00 run.
pub const BANK_10_INDEX: u8 = 0x10;
pub const BANK_10_FILE_START: u32 = 0x20000;
pub const BANK_10_LOGICAL_BASE: u16 = 0x8000;
pub const BANK_10_SIZE: u32 = 0x2000;

/// MPR4 maps the CPU `$8000-$9FFF` logical window.
pub const MPR4_MASK: u8 = 0x10;
/// MPR5 maps the CPU `$A000-$BFFF` logical window. Production compressed-font
/// metadata is mapped here while the selected data block uses MPR4.
pub const MPR5_MASK: u8 = 0x20;

/// Hardware-fixed destination buffer that the dungeon-text expand loop
/// reads from after `ex_getfnt` returns. The original code sets this
/// directly at `disasm:$69C0..=$69C8` (`_BX = $67F1`).
pub const GLYPH_DEST_PTR: u16 = 0x67F1;

/// Total glyph data length: 16 rows × 2 bytes/row, the BIOS output
/// format that `disasm:$69CD` consumes.
pub const GLYPH_LEN: u16 = 0x0020;

/// Zero-page scratch used only on the Korean branch. These are the BIOS
/// `_CX` bytes; we save and restore them around the offset calculation.
pub const HOOK_TMP_LO: u8 = 0xFC;
pub const HOOK_TMP_HI: u8 = 0xFD;
pub const HOOK_TMP_COUNTER: u8 = 0xFE;

pub const FULL_LOOKUP_TABLE_HEADER_LEN: u16 = 3;
pub const FULL_LOOKUP_TABLE_RECORD_LEN: u8 = 7;
pub const FULL_LOOKUP_HOOK_CODE_LEN: u32 = 232;
pub const EXTERNAL_FONT_LOOKUP_HOOK_CODE_LEN: u32 = 312;
pub const ONE_BYTE_LITERAL_SHIM_CODE_LEN: u32 = 57;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalFontLoaderConfig {
    pub source_lba: u32,
    pub sector_count: u8,
    pub memory_base_page: u8,
    pub signature_addr: u16,
    pub signature: [u8; 2],
}

/// Original text dispatch checks `CMP #$80; BCS literal`. Lowering only the
/// immediate keeps the existing branch target but lets the unused gap
/// `0x33..=0x7F` enter the literal path.
pub const LITERAL_DETECT_CMP_FILE_OFFSET: u32 = 0x16890;

/// Original literal prep at `$690B` consumes two bytes. The shim keeps that
/// path for SJIS-style slots and adds a one-byte path that consumes only the
/// current byte.
pub const LITERAL_HANDLER_JMP_FILE_OFFSET: u32 = 0x1690B;

/// Where the generated 1bpp Korean glyph sheet is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlyphSheetPlacement {
    /// Store the glyph sheet immediately after the hook in bank 0x0B.
    #[default]
    InlineAfterHook,
    /// Store the glyph sheet in a scanned free run inside bank 0x10 and
    /// bank-switch MPR4 only for the glyph-copy `TII`.
    Bank10Mpr4,
}

/// Knobs for [`apply_korean_poc_patches`].
#[derive(Debug, Clone)]
pub struct KoreanPocOptions {
    /// Korean syllable to render and embed.
    pub korean_glyph_codepoint: char,
    /// Ordered glyph inventory for the table-driven hook. When empty,
    /// [`korean_glyph_codepoint`] is used as a one-glyph fallback for
    /// backwards-compatible callers.
    pub korean_glyphs: Vec<char>,
    /// TTF/OTF font with Korean coverage.
    pub font_path: PathBuf,
    /// SJIS-style lead byte that the hook recognises as Korean. Must
    /// be `>= 0xF0` for the hook's `CMP #$F0; BCC bios` test to behave
    /// (any byte less than `0xF0` is forwarded to BIOS unchanged).
    pub trigger_lead: u8,
    /// Trail byte that the patched region 14 entry will emit. Recorded
    /// in [`KoreanPocResult`] so the CLI can stamp the same byte into
    /// the JSON.
    pub trigger_trail: u8,
    /// Region whose entry-0 will be rewritten to the (trigger_lead,
    /// trigger_trail) pair. Carried for documentation; the patch
    /// itself only writes to dungeon bytes — the JSON edit is done by
    /// the caller.
    pub region_id: u8,
    /// Pointer entry within `region_id` that will trigger the hook.
    pub entry_index: u8,
    /// Where to place the hook + glyph in the dungeon image. When
    /// `None`, [`find_free_space`] scans bank 0x0B for a 0xFF run.
    pub hook_offset_in_dungeon: Option<u32>,
    /// Where to place the generated glyph sheet.
    pub glyph_sheet_placement: GlyphSheetPlacement,
    /// Override the rasterisation size (defaults to 16.0).
    pub glyph_size_px: f32,
    /// Override the on/off threshold (defaults to 128).
    pub glyph_threshold: u8,
    /// Vertical nudge on the rasterised glyph (defaults to 0).
    pub glyph_y_offset: i32,
}

impl Default for KoreanPocOptions {
    fn default() -> Self {
        Self {
            korean_glyph_codepoint: '한',
            korean_glyphs: Vec::new(),
            font_path: PathBuf::new(),
            trigger_lead: 0xF0,
            trigger_trail: 0x41,
            region_id: 14,
            entry_index: 0,
            hook_offset_in_dungeon: None,
            glyph_sheet_placement: GlyphSheetPlacement::InlineAfterHook,
            glyph_size_px: 16.0,
            glyph_threshold: 128,
            glyph_y_offset: 0,
        }
    }
}

/// What [`apply_korean_poc_patches`] resolved and applied. Used by the
/// CLI to print a hex-dump of the hook ASM and report the chosen free
/// space.
#[derive(Debug, Clone)]
pub struct KoreanPocResult {
    /// File offset where the hook function body starts.
    pub hook_offset: u32,
    /// Logical PC of the hook entry point (i.e. what the rewritten
    /// `JSR ...` at `0x169CA` should target). Always `0x6000 +
    /// (hook_offset - 0x16000)`.
    pub hook_pc: u16,
    /// File offset where the embedded glyph sheet starts.
    pub glyph_offset: u32,
    /// Logical CPU address used as the base source of the glyph sheet.
    pub glyph_pc: u16,
    /// Placement strategy used for the sheet.
    pub glyph_sheet_placement: GlyphSheetPlacement,
    /// MPR page written before glyph copy when the sheet is external.
    pub glyph_mpr_page: Option<u8>,
    /// File offset whose three bytes were rewritten from `20 60 E0`
    /// (`JSR $E060`) to `20 lo hi` (`JSR <hook_pc>`).
    pub jsr_replacement_offset: u32,
    /// Patches actually applied, in order. Useful for logging /
    /// debugging.
    pub patches_applied: Vec<BinaryPatch>,
    /// First 32-byte 1bpp rasterised glyph. Kept for log/inspection
    /// convenience and compatibility with the original 1-glyph PoC.
    pub glyph_bytes: [u8; 32],
    /// Full glyph sheet bytes (`glyph_count * 32`) laid at `glyph_offset`.
    pub glyph_sheet_bytes: Vec<u8>,
    /// Number of glyphs in the generated sheet.
    pub glyph_count: u8,
    /// Table-driven hook ASM (the bytes laid at `hook_offset`).
    pub hook_bytes: Vec<u8>,
}

/// Total inline table-driven hook code size. Asserted in tests.
pub const HOOK_CODE_LEN: u32 = 84;
/// Hook size when the glyph sheet lives in bank 0x10 and MPR4 is saved,
/// switched, and restored around the `TII`.
pub const BANKED_HOOK_CODE_LEN: u32 = 94;

const HOOK_CODE_LEN_U16: u16 = HOOK_CODE_LEN as u16;
const TII_INSTR_OFFSET: u16 = 67;
const BANKED_TII_INSTR_OFFSET: u16 = TII_INSTR_OFFSET + 7;
const TII_SRC_OPERAND_OFFSET: u16 = TII_INSTR_OFFSET + 1;
const BANKED_TII_SRC_OPERAND_OFFSET: u16 = BANKED_TII_INSTR_OFFSET + 1;

#[derive(Debug, Clone, Copy)]
struct BankSwitch {
    mpr_mask: u8,
    mpr_page: u8,
}

#[derive(Debug, Clone, Copy)]
struct HookGlyphSource {
    glyph_sheet_pc: u16,
    bank_switch: Option<BankSwitch>,
}

#[derive(Debug, Clone, Copy)]
enum RawHookFixupKind {
    Rel8,
    Abs16 { addend: u16 },
}

#[derive(Debug, Clone, Copy)]
struct RawHookFixup {
    operand_offset: usize,
    label: &'static str,
    kind: RawHookFixupKind,
}

#[derive(Debug, Default)]
struct RawHookAsm {
    bytes: Vec<u8>,
    labels: BTreeMap<&'static str, usize>,
    fixups: Vec<RawHookFixup>,
}

impl RawHookAsm {
    fn label(&mut self, label: &'static str) -> Result<()> {
        let old = self.labels.insert(label, self.bytes.len());
        if old.is_some() {
            return Err(anyhow!("duplicate hook label: {label}"));
        }
        Ok(())
    }

    fn op(&mut self, opcode: u8) {
        self.bytes.push(opcode);
    }

    fn op_imm(&mut self, opcode: u8, imm: u8) {
        self.bytes.extend([opcode, imm]);
    }

    fn op_zp(&mut self, opcode: u8, addr: u8) {
        self.bytes.extend([opcode, addr]);
    }

    fn op_abs(&mut self, opcode: u8, addr: u16) {
        self.bytes.push(opcode);
        self.word(addr);
    }

    fn op_absx(&mut self, opcode: u8, addr: u16) {
        self.op_abs(opcode, addr);
    }

    fn op_abs_label(&mut self, opcode: u8, label: &'static str, addend: u16) {
        self.bytes.push(opcode);
        let operand_offset = self.bytes.len();
        self.word(0);
        self.fixups.push(RawHookFixup {
            operand_offset,
            label,
            kind: RawHookFixupKind::Abs16 { addend },
        });
    }

    fn jmp_label(&mut self, label: &'static str) {
        self.op_abs_label(0x4C, label, 0);
    }

    fn branch(&mut self, opcode: u8, label: &'static str) {
        self.bytes.push(opcode);
        let operand_offset = self.bytes.len();
        self.bytes.push(0);
        self.fixups.push(RawHookFixup {
            operand_offset,
            label,
            kind: RawHookFixupKind::Rel8,
        });
    }

    fn word(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn restore_scratch_and_x(&mut self) {
        for zp in [HOOK_TMP_COUNTER, HOOK_TMP_HI, HOOK_TMP_LO] {
            self.op(0x68); // PLA
            self.op_zp(0x85, zp);
        }
        self.op(0xFA); // PLX
    }

    fn finish(mut self, base_pc: u16) -> Result<Vec<u8>> {
        for fixup in self.fixups {
            let target_offset = *self
                .labels
                .get(fixup.label)
                .ok_or_else(|| anyhow!("unknown hook label: {}", fixup.label))?;
            match fixup.kind {
                RawHookFixupKind::Rel8 => {
                    let next = fixup.operand_offset + 1;
                    let delta = target_offset as isize - next as isize;
                    if !(-128..=127).contains(&delta) {
                        return Err(anyhow!(
                            "branch to {} is out of range: {delta}",
                            fixup.label
                        ));
                    }
                    self.bytes[fixup.operand_offset] = delta as i8 as u8;
                }
                RawHookFixupKind::Abs16 { addend } => {
                    let target_pc = base_pc
                        .checked_add(target_offset as u16)
                        .and_then(|pc| pc.checked_add(addend))
                        .ok_or_else(|| {
                            anyhow!(
                                "absolute fixup to {} overflows from base 0x{base_pc:04X}",
                                fixup.label
                            )
                        })?;
                    let [lo, hi] = target_pc.to_le_bytes();
                    self.bytes[fixup.operand_offset] = lo;
                    self.bytes[fixup.operand_offset + 1] = hi;
                }
            }
        }
        Ok(self.bytes)
    }
}

/// Compose the hook function as a HuC6280 instruction sequence and
/// return its encoded bytes. `hook_pc` is the logical PC where the
/// hook starts (so internal `TII` can reference the embedded glyph sheet).
///
/// Layout (offsets in bytes from `hook_pc`):
///
/// ```text
/// 0x00  LDA $F9                 ; A5 F9
/// 0x02  CMP #lead
/// 0x04  BNE use_bios
/// 0x06  LDA $F8
/// 0x08  SEC
/// 0x09  SBC #trail_base
/// 0x0B  BCC use_bios
/// 0x0D  CMP #glyph_count
/// 0x0F  BCS use_bios
///       save $FC/$FD, recompute index, multiply by 32
///       patch the source operand of the local TII
/// 0x43  TII glyph_sheet,$67F1,$0020
///       restore $FC/$FD; RTS
/// 0x51  use_bios:
///       JMP $E060
/// 0x54  glyph_sheet: (glyph_count * 32 bytes)
/// ```
pub fn encode_hook(
    hook_pc: u16,
    trigger_lead: u8,
    trail_base: u8,
    glyph_count: u8,
) -> Result<Vec<u8>> {
    encode_hook_with_source(
        hook_pc,
        trigger_lead,
        trail_base,
        glyph_count,
        HookGlyphSource {
            glyph_sheet_pc: hook_pc + HOOK_CODE_LEN_U16,
            bank_switch: None,
        },
    )
}

pub fn encode_banked_hook(
    hook_pc: u16,
    trigger_lead: u8,
    trail_base: u8,
    glyph_count: u8,
    glyph_sheet_pc: u16,
    mpr_mask: u8,
    mpr_page: u8,
) -> Result<Vec<u8>> {
    encode_hook_with_source(
        hook_pc,
        trigger_lead,
        trail_base,
        glyph_count,
        HookGlyphSource {
            glyph_sheet_pc,
            bank_switch: Some(BankSwitch { mpr_mask, mpr_page }),
        },
    )
}

/// Compose the full Korean fetch hook used after glyphs have been split
/// across multiple loaded-dungeon chunks.
///
/// Runtime table format must match `build_runtime_lookup_table`:
///
/// ```text
/// u8  record_count
/// u16 total_glyphs
/// repeated record_count times:
///   u16 glyph_id_start
///   u16 glyph_id_end_exclusive
///   u8  mpr_page
///   u16 logical_addr
/// ```
///
/// The hook accepts the generated two-byte slot range:
/// `F0..=FC` × `40..=FC`, excluding trail `7F`. The byte pair is converted to
/// `glyph_id = (lead - F0) * 188 + trail_rank`, then the runtime table is
/// searched for the placement chunk containing that glyph. The one-byte
/// script slots are translated by [`encode_one_byte_literal_shim`] into the
/// equivalent `F0 xx` pairs before reaching this hook.
pub fn encode_full_lookup_hook(hook_pc: u16, table_pc: u16, record_count: u8) -> Result<Vec<u8>> {
    let bytes = encode_full_lookup_hook_inner(hook_pc, table_pc, record_count, None)?;
    if bytes.len() as u32 != FULL_LOOKUP_HOOK_CODE_LEN {
        return Err(anyhow!(
            "full lookup hook size drifted: expected {} bytes, got {}",
            FULL_LOOKUP_HOOK_CODE_LEN,
            bytes.len()
        ));
    }
    Ok(bytes)
}

pub fn encode_external_font_lookup_hook(
    hook_pc: u16,
    table_pc: u16,
    record_count: u8,
    loader: ExternalFontLoaderConfig,
) -> Result<Vec<u8>> {
    if loader.source_lba > 0x1F_FFFF {
        return Err(anyhow!(
            "font source LBA 0x{:X} exceeds READ(6) 21-bit range",
            loader.source_lba
        ));
    }
    if loader.sector_count == 0 {
        return Err(anyhow!("font sector count must be at least 1"));
    }
    let bytes = encode_full_lookup_hook_inner(hook_pc, table_pc, record_count, Some(loader))?;
    if bytes.len() as u32 != EXTERNAL_FONT_LOOKUP_HOOK_CODE_LEN {
        return Err(anyhow!(
            "external font lookup hook size drifted: expected {} bytes, got {}",
            EXTERNAL_FONT_LOOKUP_HOOK_CODE_LEN,
            bytes.len()
        ));
    }
    Ok(bytes)
}

/// Compose the production lookup hook for the row-Huffman font image.
///
/// The metadata layout is fixed by `korean_font_placement`:
/// an 8-byte header, four 255-byte child arrays, two 255-byte row-dictionary
/// arrays, then three bytes per 16-glyph block (`mpr_page`, `addr_lo`,
/// `addr_hi`). The hook expands one glyph directly into `$67F1`; it never
/// copies the sheet into live CD work RAM.
pub fn encode_compressed_font_lookup_hook(
    hook_pc: u16,
    metadata_pc: u16,
    metadata_mpr_page: u8,
    total_glyphs: u16,
) -> Result<Vec<u8>> {
    if total_glyphs == 0 {
        return Err(anyhow!("compressed font must contain at least one glyph"));
    }
    const HEADER_LEN: u16 = 8;
    const TABLE_LEN: u16 = 255;
    let left_lo = metadata_pc + HEADER_LEN;
    let left_hi = left_lo + TABLE_LEN;
    let right_lo = left_hi + TABLE_LEN;
    let right_hi = right_lo + TABLE_LEN;
    let dict_lo = right_hi + TABLE_LEN;
    let dict_hi = dict_lo + TABLE_LEN;
    let block_table = dict_hi + TABLE_LEN;
    let [total_lo, total_hi] = total_glyphs.to_le_bytes();

    let mut asm = RawHookAsm::default();

    // Reject non-Korean pairs before touching caller state.
    asm.op_zp(0xA5, 0xF9); // LDA lead
    asm.op_imm(0xC9, TWO_BYTE_LEAD_MIN);
    asm.branch(0x90, "compressed_direct_bios");
    asm.op_imm(0xC9, TWO_BYTE_LEAD_MAX.wrapping_add(1));
    asm.branch(0xB0, "compressed_direct_bios");
    asm.op_zp(0xA5, 0xF8); // LDA trail
    asm.op_imm(0xC9, TWO_BYTE_TRAIL_MIN);
    asm.branch(0x90, "compressed_direct_bios");
    asm.op_imm(0xC9, 0x7F);
    asm.branch(0xF0, "compressed_direct_bios");
    asm.op_imm(0xC9, TWO_BYTE_TRAIL_MAX.wrapping_add(1));
    asm.branch(0x90, "compressed_save");
    asm.label("compressed_direct_bios")?;
    asm.op_abs(0x4C, 0xE060);

    asm.label("compressed_save")?;
    asm.op(0xDA); // PHX
    asm.op(0x5A); // PHY
    // Preserve BX/CX (FA..FE), which the surrounding interpreter may reuse.
    for zp in 0xFA..=0xFE {
        asm.op_zp(0xA5, zp);
        asm.op(0x48);
    }

    // glyph_id = (lead - F0) * 188 + trail_rank.
    asm.op_zp(0xA5, 0xF8);
    asm.op(0x38);
    asm.op_imm(0xE9, TWO_BYTE_TRAIL_MIN);
    asm.op_imm(0xC9, 0x40);
    asm.branch(0x90, "compressed_trail_ready");
    asm.op_imm(0xE9, 0x01);
    asm.label("compressed_trail_ready")?;
    asm.op_zp(0x85, 0xFC);
    asm.op_zp(0x64, 0xFD);
    asm.op_zp(0xA5, 0xF9);
    asm.op(0x38);
    asm.op_imm(0xE9, TWO_BYTE_LEAD_MIN);
    asm.op_zp(0x85, 0xFE);
    asm.branch(0xF0, "compressed_id_ready");
    asm.label("compressed_lead_loop")?;
    asm.op(0x18);
    asm.op_zp(0xA5, 0xFC);
    asm.op_imm(0x69, 188);
    asm.op_zp(0x85, 0xFC);
    asm.op_zp(0xA5, 0xFD);
    asm.op_imm(0x69, 0x00);
    asm.op_zp(0x85, 0xFD);
    asm.op_zp(0xC6, 0xFE);
    asm.branch(0xD0, "compressed_lead_loop");
    asm.label("compressed_id_ready")?;

    asm.op_zp(0xA5, 0xFD);
    asm.op_imm(0xC9, total_hi);
    asm.branch(0x90, "compressed_id_in_range");
    asm.branch(0xD0, "compressed_restore_bios_jump");
    asm.op_zp(0xA5, 0xFC);
    asm.op_imm(0xC9, total_lo);
    asm.branch(0x90, "compressed_id_in_range");
    asm.label("compressed_restore_bios_jump")?;
    asm.jmp_label("compressed_restore_bios");

    asm.label("compressed_id_in_range")?;
    // ex_getfnt converts its SJIS input in F8/F9 into a 16-bit glyph index
    // and leaves that index behind on success. Preserve the already-computed
    // Korean glyph id across the bit-buffer decode so the replacement keeps
    // the same postcondition instead of leaking the raw two-byte code.
    for zp in [0xFC, 0xFD] {
        asm.op_zp(0xA5, zp);
        asm.op(0x48);
    }
    asm.op_zp(0xA5, 0xFC);
    asm.op_imm(0x29, 0x0F);
    asm.op_zp(0x85, 0xFB); // glyph within block
    for _ in 0..4 {
        asm.op_zp(0x46, 0xFD);
        asm.op_zp(0x66, 0xFC);
    }
    asm.op_zp(0xA6, 0xFC); // LDX block index

    // Metadata stays in MPR5 until the glyph is fully decoded.
    asm.op_imm(0x43, MPR5_MASK);
    asm.op(0x48);
    asm.op_imm(0xA9, metadata_mpr_page);
    asm.op_imm(0x53, MPR5_MASK);
    asm.op_abs(0xAD, metadata_pc + 7); // root node
    asm.op_zp(0x85, 0xFE);

    // X *= 3, then fetch the selected block descriptor.
    asm.op_zp(0x86, 0xFA);
    asm.op(0x8A);
    asm.op(0x0A); // block count keeps bit 7 clear, so ASL also clears carry
    asm.op_zp(0x65, 0xFA);
    asm.op(0xAA);
    asm.op_absx(0xBD, block_table);
    asm.op_zp(0x85, 0xFA);
    asm.op_absx(0xBD, block_table + 1);
    asm.op_zp(0x85, 0xFC);
    asm.op_absx(0xBD, block_table + 2);
    asm.op_zp(0x85, 0xFD);
    asm.op_imm(0x43, MPR4_MASK);
    asm.op(0x48);
    asm.op_zp(0xA5, 0xFA);
    asm.op_imm(0x53, MPR4_MASK);

    // Skip length-prefixed records preceding this glyph in its block.
    asm.op_zp(0xA5, 0xFB);
    asm.branch(0xF0, "compressed_record_ready");
    asm.label("compressed_skip_record")?;
    asm.op_zp(0xB2, 0xFC); // LDA ($FC)
    asm.op(0x38); // include the length byte itself in the pointer advance
    asm.op_zp(0x65, 0xFC);
    asm.op_zp(0x85, 0xFC);
    asm.branch(0x90, "compressed_skip_no_carry");
    asm.op_zp(0xE6, 0xFD);
    asm.label("compressed_skip_no_carry")?;
    asm.op_zp(0xC6, 0xFB);
    asm.branch(0xD0, "compressed_skip_record");
    asm.label("compressed_record_ready")?;
    asm.op_abs_label(0x20, "compressed_inc_ptr", 0); // skip record length
    asm.op_imm(0xA0, 0x00); // destination byte index
    asm.op_imm(0xA9, 16);
    asm.op_zp(0x85, 0xFA); // rows remaining
    asm.op_zp(0x64, 0xF9); // no buffered bits
    asm.op_zp(0xA6, 0xFE); // root node

    asm.label("compressed_decode_symbol")?;
    asm.op_abs_label(0x20, "compressed_read_bit", 0);
    asm.branch(0xB0, "compressed_right_child");
    asm.op_absx(0xBD, left_hi);
    asm.branch(0x30, "compressed_left_leaf");
    asm.op_absx(0xBD, left_lo);
    asm.op(0xAA);
    asm.branch(0x80, "compressed_decode_symbol");
    asm.label("compressed_left_leaf")?;
    asm.op_absx(0xBD, left_lo);
    asm.branch(0x80, "compressed_emit_symbol");

    asm.label("compressed_right_child")?;
    asm.op_absx(0xBD, right_hi);
    asm.branch(0x30, "compressed_right_leaf");
    asm.op_absx(0xBD, right_lo);
    asm.op(0xAA);
    asm.branch(0x80, "compressed_decode_symbol");
    asm.label("compressed_right_leaf")?;
    asm.op_absx(0xBD, right_lo);

    asm.label("compressed_emit_symbol")?;
    asm.op_imm(0xC9, 0xFF);
    asm.branch(0xF0, "compressed_emit_escape");
    asm.op(0xAA);
    asm.op_absx(0xBD, dict_lo);
    asm.op_abs(0x99, GLYPH_DEST_PTR);
    asm.op(0xC8);
    asm.op_absx(0xBD, dict_hi);
    asm.op_abs(0x99, GLYPH_DEST_PTR);
    asm.op(0xC8);
    asm.branch(0x80, "compressed_row_done");

    asm.label("compressed_emit_escape")?;
    asm.op_zp(0x64, 0xF9); // discard pad bits before raw row
    for _ in 0..2 {
        asm.op_zp(0xB2, 0xFC);
        asm.op_abs(0x99, GLYPH_DEST_PTR);
        asm.op(0xC8);
        asm.op_abs_label(0x20, "compressed_inc_ptr", 0);
    }

    asm.label("compressed_row_done")?;
    asm.op_zp(0xC6, 0xFA);
    asm.branch(0xF0, "compressed_decode_done");
    asm.op_zp(0xA6, 0xFE);
    asm.jmp_label("compressed_decode_symbol");

    asm.label("compressed_decode_done")?;
    asm.op(0x68);
    asm.op_imm(0x53, MPR4_MASK);
    asm.op(0x68);
    asm.op_imm(0x53, MPR5_MASK);
    for zp in [0xF9, 0xF8] {
        asm.op(0x68);
        asm.op_zp(0x85, zp);
    }
    for zp in (0xFA..=0xFE).rev() {
        asm.op(0x68);
        asm.op_zp(0x85, zp);
    }
    asm.op(0x7A); // PLY
    asm.op(0xFA); // PLX
    asm.op(0x60);

    asm.label("compressed_restore_bios")?;
    for zp in (0xFA..=0xFE).rev() {
        asm.op(0x68);
        asm.op_zp(0x85, zp);
    }
    asm.op(0x7A);
    asm.op(0xFA);
    asm.op_abs(0x4C, 0xE060);

    asm.label("compressed_read_bit")?;
    asm.op_zp(0xA5, 0xF9);
    asm.branch(0xD0, "compressed_have_bits");
    asm.op_zp(0xB2, 0xFC);
    asm.op_abs_label(0x20, "compressed_inc_ptr", 0);
    asm.op_zp(0x85, 0xF8);
    asm.op_imm(0xA9, 8);
    asm.op_zp(0x85, 0xF9);
    asm.label("compressed_have_bits")?;
    asm.op_zp(0x06, 0xF8); // carry = next MSB
    asm.op_zp(0xC6, 0xF9);
    asm.op(0x60);

    asm.label("compressed_inc_ptr")?;
    asm.op_zp(0xE6, 0xFC);
    asm.branch(0xD0, "compressed_inc_ptr_done");
    asm.op_zp(0xE6, 0xFD);
    asm.label("compressed_inc_ptr_done")?;
    asm.op(0x60);

    asm.finish(hook_pc)
}

fn encode_full_lookup_hook_inner(
    hook_pc: u16,
    table_pc: u16,
    record_count: u8,
    external_loader: Option<ExternalFontLoaderConfig>,
) -> Result<Vec<u8>> {
    if record_count == 0 {
        return Err(anyhow!("record_count must be at least 1"));
    }
    let record_span = record_count
        .checked_mul(FULL_LOOKUP_TABLE_RECORD_LEN)
        .ok_or_else(|| anyhow!("too many runtime lookup records: {record_count}"))?;
    let records_pc = table_pc
        .checked_add(FULL_LOOKUP_TABLE_HEADER_LEN)
        .ok_or_else(|| anyhow!("lookup table PC overflows: 0x{table_pc:04X}"))?;
    let total_lo_pc = table_pc
        .checked_add(1)
        .ok_or_else(|| anyhow!("lookup table total_lo PC overflows: 0x{table_pc:04X}"))?;
    let total_hi_pc = table_pc
        .checked_add(2)
        .ok_or_else(|| anyhow!("lookup table total_hi PC overflows: 0x{table_pc:04X}"))?;

    let mut asm = RawHookAsm::default();

    // Fast reject before touching stack or scratch.
    asm.op_zp(0xA5, 0xF9); // LDA lead
    asm.op_imm(0xC9, TWO_BYTE_LEAD_MIN);
    asm.branch(0x90, "direct_bios"); // BCC
    asm.op_imm(0xC9, TWO_BYTE_LEAD_MAX.wrapping_add(1));
    asm.branch(0xB0, "direct_bios"); // BCS
    asm.op_zp(0xA5, 0xF8); // LDA trail
    asm.op_imm(0xC9, TWO_BYTE_TRAIL_MIN);
    asm.branch(0x90, "direct_bios"); // BCC
    asm.op_imm(0xC9, 0x7F);
    asm.branch(0xF0, "direct_bios"); // BEQ
    asm.op_imm(0xC9, TWO_BYTE_TRAIL_MAX.wrapping_add(1));
    asm.branch(0xB0, "direct_bios"); // BCS
    asm.branch(0x80, "save_start"); // BRA
    asm.label("direct_bios")?;
    asm.op_abs(0x4C, 0xE060); // JMP BIOS ex_getfnt

    asm.label("save_start")?;
    asm.op(0xDA); // PHX
    for zp in [HOOK_TMP_LO, HOOK_TMP_HI, HOOK_TMP_COUNTER] {
        asm.op_zp(0xA5, zp); // LDA zp
        asm.op(0x48); // PHA
    }

    // trail_rank = trail - 0x40, with 0x7F skipped.
    asm.op_zp(0xA5, 0xF8);
    asm.op(0x38); // SEC
    asm.op_imm(0xE9, TWO_BYTE_TRAIL_MIN);
    asm.op_imm(0xC9, 0x40);
    asm.branch(0x90, "trail_rank_ready"); // BCC
    asm.op(0x38); // SEC
    asm.op_imm(0xE9, 0x01);
    asm.label("trail_rank_ready")?;
    asm.op_zp(0x85, HOOK_TMP_LO);
    asm.op_zp(0x64, HOOK_TMP_HI);

    // Add 188 for each lead above F0.
    asm.op_zp(0xA5, 0xF9);
    asm.op(0x38);
    asm.op_imm(0xE9, TWO_BYTE_LEAD_MIN);
    asm.op_zp(0x85, HOOK_TMP_COUNTER);
    asm.branch(0xF0, "lead_mul_done"); // BEQ
    asm.label("lead_mul_loop")?;
    asm.op(0x18); // CLC
    asm.op_zp(0xA5, HOOK_TMP_LO);
    asm.op_imm(0x69, 188);
    asm.op_zp(0x85, HOOK_TMP_LO);
    asm.op_zp(0xA5, HOOK_TMP_HI);
    asm.op_imm(0x69, 0x00);
    asm.op_zp(0x85, HOOK_TMP_HI);
    asm.op_zp(0xC6, HOOK_TMP_COUNTER); // DEC
    asm.branch(0xD0, "lead_mul_loop"); // BNE
    asm.label("lead_mul_done")?;

    // Reject ids outside the current glyph sheet.
    asm.op_zp(0xA5, HOOK_TMP_HI);
    asm.op_abs(0xCD, total_hi_pc);
    asm.branch(0x90, "glyph_id_in_range"); // BCC
    asm.branch(0xF0, "compare_total_lo"); // BEQ
    asm.jmp_label("restore_bios");
    asm.label("compare_total_lo")?;
    asm.op_zp(0xA5, HOOK_TMP_LO);
    asm.op_abs(0xCD, total_lo_pc);
    asm.branch(0x90, "glyph_id_in_range"); // BCC
    asm.jmp_label("restore_bios");

    asm.label("glyph_id_in_range")?;
    asm.op_imm(0xA2, 0x00); // LDX #record offset

    asm.label("search_record")?;
    asm.op_zp(0xA5, HOOK_TMP_HI);
    asm.op_absx(0xDD, records_pc + 3); // CMP record.end_hi,X
    asm.branch(0x90, "record_found"); // BCC
    asm.branch(0xD0, "next_record"); // BNE
    asm.op_zp(0xA5, HOOK_TMP_LO);
    asm.op_absx(0xDD, records_pc + 2); // CMP record.end_lo,X
    asm.branch(0x90, "record_found"); // BCC
    asm.label("next_record")?;
    asm.op(0x8A); // TXA
    asm.op(0x18); // CLC
    asm.op_imm(0x69, FULL_LOOKUP_TABLE_RECORD_LEN);
    asm.op(0xAA); // TAX
    asm.op_imm(0xE0, record_span); // CPX #record_span
    asm.branch(0x90, "search_record"); // BCC
    asm.jmp_label("restore_bios");

    asm.label("record_found")?;
    asm.op_zp(0xA5, HOOK_TMP_LO);
    asm.op(0x38);
    asm.op_absx(0xFD, records_pc); // SBC record.start_lo,X
    asm.op_zp(0x85, HOOK_TMP_LO);
    asm.op_zp(0xA5, HOOK_TMP_HI);
    asm.op_absx(0xFD, records_pc + 1); // SBC record.start_hi,X
    asm.op_zp(0x85, HOOK_TMP_HI);
    for _ in 0..5 {
        asm.op_zp(0x06, HOOK_TMP_LO);
        asm.op_zp(0x26, HOOK_TMP_HI);
    }

    asm.op_absx(0xBD, records_pc + 5); // LDA record.logical_lo,X
    asm.op(0x18);
    asm.op_zp(0x65, HOOK_TMP_LO);
    asm.op_abs_label(0x8D, "tii_src", 0); // STA TII source low
    asm.op_absx(0xBD, records_pc + 6); // LDA record.logical_hi,X
    asm.op_zp(0x65, HOOK_TMP_HI);
    asm.op_abs_label(0x8D, "tii_src", 1); // STA TII source high
    asm.op_absx(0xBD, records_pc + 4); // LDA record.mpr_page,X
    asm.op_abs_label(0x8D, "mpr_page_imm", 0); // STA immediate operand

    asm.op_imm(0x43, MPR4_MASK); // TMA #MPR4
    asm.op(0x48); // PHA
    asm.op(0xA9); // LDA #page, self-modified above
    asm.label("mpr_page_imm")?;
    asm.op(0x00);
    asm.op_imm(0x53, MPR4_MASK); // TAM #MPR4

    if let Some(loader) = external_loader {
        for (index, expected) in loader.signature.into_iter().enumerate() {
            asm.op_abs(0xAD, loader.signature_addr + index as u16); // LDA signature byte
            asm.op_imm(0xC9, expected); // CMP #expected
            asm.branch(0xD0, "reload_external_font"); // BNE
        }
        asm.branch(0x80, "copy_glyph"); // BRA

        asm.label("reload_external_font")?;
        asm.op(0x5A); // PHY
        for zp in [0xF8, 0xF9, 0xFA, 0xFB, 0xFF] {
            asm.op_zp(0xA5, zp); // LDA zp
            asm.op(0x48); // PHA
        }

        // The game's own CD loader is in dungeon bank 3 at logical $98A4.
        asm.op_imm(0xA9, MEMORY_BASE_PAGE + 3);
        asm.op_imm(0x53, MPR4_MASK);
        for (zp, value) in [
            (0xFC, ((loader.source_lba >> 16) & 0x1F) as u8),
            (0xFD, ((loader.source_lba >> 8) & 0xFF) as u8),
            (0xFE, (loader.source_lba & 0xFF) as u8),
            (0xF8, loader.sector_count),
            (0xFA, loader.memory_base_page),
        ] {
            asm.op_imm(0xA9, value);
            asm.op_zp(0x85, zp);
        }
        asm.op_abs(0x20, 0x98A4); // JSR readFromCdToExpRam

        for zp in [0xFF, 0xFB, 0xFA, 0xF9, 0xF8] {
            asm.op(0x68); // PLA
            asm.op_zp(0x85, zp); // STA zp
        }
        asm.op(0x7A); // PLY
        asm.op_abs_label(0xAD, "mpr_page_imm", 0); // reload selected font page
        asm.op_imm(0x53, MPR4_MASK);
        asm.label("copy_glyph")?;
    }

    asm.op(0x73); // TII src,$67F1,$0020
    asm.label("tii_src")?;
    asm.word(0x0000);
    asm.word(GLYPH_DEST_PTR);
    asm.word(GLYPH_LEN);
    asm.op(0x68); // PLA
    asm.op_imm(0x53, MPR4_MASK); // TAM #MPR4

    asm.label("restore_rts")?;
    asm.restore_scratch_and_x();
    asm.op(0x60); // RTS

    asm.label("restore_bios")?;
    asm.restore_scratch_and_x();
    asm.op_abs(0x4C, 0xE060);

    asm.finish(hook_pc)
}

pub fn encode_literal_detection_cmp() -> Vec<u8> {
    vec![0xC9, ONE_BYTE_SLOT_MIN]
}

pub fn encode_literal_handler_jmp(shim_pc: u16) -> Vec<u8> {
    let mut bytes = vec![0x4C];
    bytes.extend_from_slice(&shim_pc.to_le_bytes());
    bytes
}

/// Compose the literal-prep shim used by the full font patch.
///
/// Entry matches the original `$690B` path: `X` is the box index and `Y` is the
/// raw script byte fetched at `$688D`. Bytes `>= 0x80` are forwarded through the
/// original two-byte SJIS path. Bytes in the newly enabled `0x33..=0x7F`
/// window are converted to the same `F0 40..` glyph-id space used by the full
/// lookup hook, then only advance the script pointer by one byte.
pub fn encode_one_byte_literal_shim(shim_pc: u16) -> Result<Vec<u8>> {
    let mut asm = RawHookAsm::default();

    asm.op_imm(0xC0, 0x80); // CPY #$80
    asm.branch(0xB0, "two_byte_literal"); // BCS

    asm.label("one_byte_literal")?;
    asm.op(0xDA); // PHX
    asm.op(0x98); // TYA
    asm.op(0x38); // SEC
    asm.op_imm(0xE9, ONE_BYTE_SLOT_MIN); // glyph_id = raw - 0x33
    asm.op(0x18); // CLC
    asm.op_imm(0x69, TWO_BYTE_TRAIL_MIN); // trail = glyph_id + 0x40
    asm.op_imm(0xC9, 0x7F);
    asm.branch(0x90, "one_byte_trail_ready"); // BCC
    asm.op(0x18); // CLC
    asm.op_imm(0x69, 0x01); // skip trail 0x7F
    asm.label("one_byte_trail_ready")?;
    asm.op_imm(0xA2, TWO_BYTE_LEAD_MIN); // LDX #$F0
    asm.op_abs(0x20, 0x69AB); // JSR original glyph fetch wrapper
    asm.op(0xFA); // PLX
    asm.op_imm(0xA9, 0x01);
    asm.op_absx(0x9D, 0x30D7);
    asm.op_abs(0x20, 0x72E1); // increment script pointer once
    asm.op_abs(0x4C, 0x691D); // rejoin original post-literal task setup

    asm.label("two_byte_literal")?;
    asm.op(0xDA); // PHX
    asm.op(0x02); // SXY: X = lead, Y = box index
    asm.op_imm(0xA0, 0x01);
    asm.op_zp(0xB1, 0x22);
    asm.op_abs(0x20, 0x69AB);
    asm.op(0xFA); // PLX
    asm.op_imm(0xA9, 0x01);
    asm.op_absx(0x9D, 0x30D7);
    asm.op_abs(0x20, 0x72DB); // increment script pointer twice
    asm.op_abs(0x4C, 0x691D);

    let bytes = asm.finish(shim_pc)?;
    if bytes.len() as u32 != ONE_BYTE_LITERAL_SHIM_CODE_LEN {
        return Err(anyhow!(
            "one-byte literal shim size drifted: expected {} bytes, got {}",
            ONE_BYTE_LITERAL_SHIM_CODE_LEN,
            bytes.len()
        ));
    }
    debug_assert_eq!(ONE_BYTE_SLOT_MAX - ONE_BYTE_SLOT_MIN + 1, 77);
    Ok(bytes)
}

fn encode_hook_with_source(
    hook_pc: u16,
    trigger_lead: u8,
    trail_base: u8,
    glyph_count: u8,
    glyph_source: HookGlyphSource,
) -> Result<Vec<u8>> {
    if glyph_count == 0 {
        return Err(anyhow!("glyph_count must be at least 1"));
    }
    let hook_code_len = if glyph_source.bank_switch.is_some() {
        BANKED_HOOK_CODE_LEN as u16
    } else {
        HOOK_CODE_LEN_U16
    };
    let tii_instr_offset = if glyph_source.bank_switch.is_some() {
        BANKED_TII_INSTR_OFFSET
    } else {
        TII_INSTR_OFFSET
    };
    let tii_src_operand_offset = if glyph_source.bank_switch.is_some() {
        BANKED_TII_SRC_OPERAND_OFFSET
    } else {
        TII_SRC_OPERAND_OFFSET
    };
    let tii_src_operand_pc = hook_pc + tii_src_operand_offset;
    let use_bios_offset = hook_code_len - 3;
    let use_bios_pc = hook_pc + use_bios_offset;

    fn rel(from_offset: u16, target_offset: u16) -> i8 {
        let next = from_offset + 2;
        let delta = target_offset as i16 - next as i16;
        debug_assert!((-128..=127).contains(&delta));
        delta as i8
    }

    fn inst(opcode: u8, op: Operation, mode: AddrMode, length: u8, flow: FlowKind) -> Instruction {
        Instruction {
            opcode,
            op,
            mode,
            length,
            flow,
        }
    }

    let mut insts = vec![
        // LDA $F9 (zero-page load of the SJIS lead byte).
        Instruction {
            opcode: 0xA5,
            op: Operation::Lda,
            mode: AddrMode::ZeroPage { addr: 0xF9 },
            length: 2,
            flow: FlowKind::Sequential,
        },
        inst(
            0xC9,
            Operation::Cmp,
            AddrMode::Immediate { imm: trigger_lead },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0xD0,
            Operation::Bne,
            AddrMode::Relative {
                offset: rel(0x04, use_bios_offset),
            },
            2,
            FlowKind::BranchConditional {
                target: use_bios_pc,
            },
        ),
        inst(
            0xA5,
            Operation::Lda,
            AddrMode::ZeroPage { addr: 0xF8 },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x38,
            Operation::Sec,
            AddrMode::Implied,
            1,
            FlowKind::Sequential,
        ),
        inst(
            0xE9,
            Operation::Sbc,
            AddrMode::Immediate { imm: trail_base },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x90,
            Operation::Bcc,
            AddrMode::Relative {
                offset: rel(0x0B, use_bios_offset),
            },
            2,
            FlowKind::BranchConditional {
                target: use_bios_pc,
            },
        ),
        inst(
            0xC9,
            Operation::Cmp,
            AddrMode::Immediate { imm: glyph_count },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0xB0,
            Operation::Bcs,
            AddrMode::Relative {
                offset: rel(0x0F, use_bios_offset),
            },
            2,
            FlowKind::BranchConditional {
                target: use_bios_pc,
            },
        ),
        // Preserve BIOS _CX scratch bytes before using them for the 16-bit
        // glyph offset.
        inst(
            0xA5,
            Operation::Lda,
            AddrMode::ZeroPage { addr: HOOK_TMP_LO },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x48,
            Operation::Pha,
            AddrMode::Implied,
            1,
            FlowKind::Sequential,
        ),
        inst(
            0xA5,
            Operation::Lda,
            AddrMode::ZeroPage { addr: HOOK_TMP_HI },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x48,
            Operation::Pha,
            AddrMode::Implied,
            1,
            FlowKind::Sequential,
        ),
        // Recompute glyph_index = trail - trail_base after saving scratch.
        inst(
            0xA5,
            Operation::Lda,
            AddrMode::ZeroPage { addr: 0xF8 },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x38,
            Operation::Sec,
            AddrMode::Implied,
            1,
            FlowKind::Sequential,
        ),
        inst(
            0xE9,
            Operation::Sbc,
            AddrMode::Immediate { imm: trail_base },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x85,
            Operation::Sta,
            AddrMode::ZeroPage { addr: HOOK_TMP_LO },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x64,
            Operation::Stz,
            AddrMode::ZeroPage { addr: HOOK_TMP_HI },
            2,
            FlowKind::Sequential,
        ),
    ];

    // 16-bit left shift by 5: glyph_index * 32.
    for _ in 0..5 {
        insts.push(inst(
            0x06,
            Operation::Asl,
            AddrMode::ZeroPage { addr: HOOK_TMP_LO },
            2,
            FlowKind::Sequential,
        ));
        insts.push(inst(
            0x26,
            Operation::Rol,
            AddrMode::ZeroPage { addr: HOOK_TMP_HI },
            2,
            FlowKind::Sequential,
        ));
    }

    insts.extend([
        inst(
            0xA9,
            Operation::Lda,
            AddrMode::Immediate {
                imm: (glyph_source.glyph_sheet_pc & 0xFF) as u8,
            },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x18,
            Operation::Clc,
            AddrMode::Implied,
            1,
            FlowKind::Sequential,
        ),
        inst(
            0x65,
            Operation::Adc,
            AddrMode::ZeroPage { addr: HOOK_TMP_LO },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x8D,
            Operation::Sta,
            AddrMode::Absolute {
                addr: tii_src_operand_pc,
            },
            3,
            FlowKind::Sequential,
        ),
        inst(
            0xA9,
            Operation::Lda,
            AddrMode::Immediate {
                imm: ((glyph_source.glyph_sheet_pc >> 8) & 0xFF) as u8,
            },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x65,
            Operation::Adc,
            AddrMode::ZeroPage { addr: HOOK_TMP_HI },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x8D,
            Operation::Sta,
            AddrMode::Absolute {
                addr: tii_src_operand_pc + 1,
            },
            3,
            FlowKind::Sequential,
        ),
    ]);

    if let Some(bank_switch) = glyph_source.bank_switch {
        insts.extend([
            // Preserve and switch MPR4 (`$8000-$9FFF`) only around the glyph
            // source read. The text engine's page mapping must be restored
            // before returning to the caller.
            inst(
                0x43,
                Operation::Tma,
                AddrMode::Immediate {
                    imm: bank_switch.mpr_mask,
                },
                2,
                FlowKind::Sequential,
            ),
            inst(
                0x48,
                Operation::Pha,
                AddrMode::Implied,
                1,
                FlowKind::Sequential,
            ),
            inst(
                0xA9,
                Operation::Lda,
                AddrMode::Immediate {
                    imm: bank_switch.mpr_page,
                },
                2,
                FlowKind::Sequential,
            ),
            inst(
                0x53,
                Operation::Tam,
                AddrMode::Immediate {
                    imm: bank_switch.mpr_mask,
                },
                2,
                FlowKind::Sequential,
            ),
        ]);
    }

    insts.extend([
        // TII source is initialised to the glyph sheet base and self-modified
        // for every Korean glyph fetch.
        inst(
            0x73,
            Operation::Tii,
            AddrMode::BlockTransfer {
                src: glyph_source.glyph_sheet_pc,
                dst: GLYPH_DEST_PTR,
                len: GLYPH_LEN,
            },
            7,
            FlowKind::Sequential,
        ),
    ]);

    if let Some(bank_switch) = glyph_source.bank_switch {
        insts.extend([
            inst(
                0x68,
                Operation::Pla,
                AddrMode::Implied,
                1,
                FlowKind::Sequential,
            ),
            inst(
                0x53,
                Operation::Tam,
                AddrMode::Immediate {
                    imm: bank_switch.mpr_mask,
                },
                2,
                FlowKind::Sequential,
            ),
        ]);
    }

    insts.extend([
        inst(
            0x68,
            Operation::Pla,
            AddrMode::Implied,
            1,
            FlowKind::Sequential,
        ),
        inst(
            0x85,
            Operation::Sta,
            AddrMode::ZeroPage { addr: HOOK_TMP_HI },
            2,
            FlowKind::Sequential,
        ),
        inst(
            0x68,
            Operation::Pla,
            AddrMode::Implied,
            1,
            FlowKind::Sequential,
        ),
        inst(
            0x85,
            Operation::Sta,
            AddrMode::ZeroPage { addr: HOOK_TMP_LO },
            2,
            FlowKind::Sequential,
        ),
        inst(0x60, Operation::Rts, AddrMode::Implied, 1, FlowKind::Return),
        // JMP $E060 (forward to BIOS for non-Korean SJIS).
        inst(
            0x4C,
            Operation::Jmp,
            AddrMode::Absolute { addr: 0xE060 },
            3,
            FlowKind::Branch { target: 0xE060 },
        ),
    ]);

    let bytes = encode_sequence(&insts, hook_pc).map_err(|e| anyhow!("encode hook: {e}"))?;
    debug_assert_eq!(bytes.len() as u16, hook_code_len);
    debug_assert_eq!(bytes[tii_instr_offset as usize], 0x73);
    Ok(bytes)
}

/// Compose the 3-byte `JSR <hook_pc>` instruction that replaces the
/// `JSR $E060` at file offset `0x169CA`.
pub fn encode_jsr_replacement(hook_pc: u16) -> Result<Vec<u8>> {
    let insts = [Instruction {
        opcode: 0x20,
        op: Operation::Jsr,
        mode: AddrMode::Absolute { addr: hook_pc },
        length: 3,
        flow: FlowKind::Call { target: hook_pc },
    }];
    encode_sequence(&insts, 0x69CA).map_err(|e| anyhow!("encode JSR replacement: {e}"))
}

/// Apply the three Korean-PoC patches to a working copy of the dungeon
/// binary. Mutates `dungeon` in place AND returns the resolved offsets
/// so the caller can log / verify them.
///
/// `dungeon` must be the full `dungeon_12B1.bin` (file offsets, not
/// disc LBAs). Smaller buffers are rejected.
// `&mut Vec<u8>` 시그니처는 CLI / 테스트와 묶인 외부 API. cosmetic clippy 정리 대상에서 제외.
#[allow(clippy::ptr_arg)]
pub fn apply_korean_poc_patches(
    dungeon: &mut Vec<u8>,
    options: &KoreanPocOptions,
) -> Result<KoreanPocResult> {
    if dungeon.len() < (BANK_0B_FILE_START + BANK_0B_SIZE) as usize {
        return Err(anyhow!(
            "dungeon image too small ({} bytes); expected at least 0x{:X}",
            dungeon.len(),
            BANK_0B_FILE_START + BANK_0B_SIZE
        ));
    }
    if options.trigger_lead < 0xF0 {
        return Err(anyhow!(
            "trigger_lead 0x{:02X} must be >= 0xF0 so the hook's BCC \
             still forwards real Japanese SJIS to BIOS",
            options.trigger_lead
        ));
    }

    let glyphs = selected_glyphs(options);
    if glyphs.is_empty() {
        return Err(anyhow!("at least one Korean glyph is required"));
    }
    if glyphs.len() > u8::MAX as usize {
        return Err(anyhow!(
            "too many glyphs for one PoC hook: {}",
            glyphs.len()
        ));
    }
    validate_trail_window(options.trigger_trail, glyphs.len() as u8)?;

    // 1. Pick free-space slots for the hook and glyph sheet.
    let sheet_len = glyphs.len() as u32 * GLYPH_LEN as u32;
    let layout = resolve_patch_layout(dungeon, options, sheet_len)?;

    // 2. Encode the hook ASM and the JSR replacement.
    let hook_bytes = match layout.glyph_sheet_placement {
        GlyphSheetPlacement::InlineAfterHook => encode_hook(
            layout.hook_pc,
            options.trigger_lead,
            options.trigger_trail,
            glyphs.len() as u8,
        )?,
        GlyphSheetPlacement::Bank10Mpr4 => encode_banked_hook(
            layout.hook_pc,
            options.trigger_lead,
            options.trigger_trail,
            glyphs.len() as u8,
            layout.glyph_pc,
            MPR4_MASK,
            layout.glyph_mpr_page.expect("banked layout has MPR page"),
        )?,
    };
    let jsr_bytes = encode_jsr_replacement(layout.hook_pc)?;

    // 3. Render the glyph sheet.
    let renderer = GlyphRenderer::from_ttf(&options.font_path, options.glyph_size_px)
        .with_context(|| format!("load font: {}", options.font_path.display()))?
        .with_threshold(options.glyph_threshold)
        .with_y_offset(options.glyph_y_offset);
    let rendered = renderer.render_many(glyphs.iter().copied());
    let mut glyph_sheet_bytes = Vec::with_capacity(sheet_len as usize);
    for (_, glyph) in &rendered {
        glyph_sheet_bytes.extend_from_slice(glyph);
    }

    apply_korean_poc_patches_with_glyph_sheet(
        dungeon,
        layout,
        &hook_bytes,
        &jsr_bytes,
        &glyph_sheet_bytes,
        glyphs.len() as u8,
    )
}

#[derive(Debug, Clone, Copy)]
struct PatchLayout {
    hook_offset: u32,
    hook_pc: u16,
    glyph_offset: u32,
    glyph_pc: u16,
    glyph_sheet_placement: GlyphSheetPlacement,
    glyph_mpr_page: Option<u8>,
}

fn resolve_patch_layout(
    dungeon: &[u8],
    options: &KoreanPocOptions,
    sheet_len: u32,
) -> Result<PatchLayout> {
    let hook_len = match options.glyph_sheet_placement {
        GlyphSheetPlacement::InlineAfterHook => HOOK_CODE_LEN,
        GlyphSheetPlacement::Bank10Mpr4 => BANKED_HOOK_CODE_LEN,
    };
    let hook_payload_len = match options.glyph_sheet_placement {
        GlyphSheetPlacement::InlineAfterHook => hook_len + sheet_len,
        GlyphSheetPlacement::Bank10Mpr4 => hook_len,
    };
    let hook_offset = match options.hook_offset_in_dungeon {
        Some(off) => {
            if off < BANK_0B_FILE_START
                || off + hook_payload_len > BANK_0B_FILE_START + BANK_0B_SIZE
            {
                return Err(anyhow!(
                    "explicit hook_offset 0x{:X} doesn't fit in bank 0x0B \
                     (0x{:X}..0x{:X})",
                    off,
                    BANK_0B_FILE_START,
                    BANK_0B_FILE_START + BANK_0B_SIZE
                ));
            }
            off
        }
        None => find_free_space(
            dungeon,
            BANK_0B_FILE_START,
            BANK_0B_SIZE,
            hook_payload_len,
            0xFF,
        )
        .or_else(|| {
            find_free_space(
                dungeon,
                BANK_0B_FILE_START,
                BANK_0B_SIZE,
                hook_payload_len,
                0x00,
            )
        })
        .ok_or_else(|| {
            anyhow!(
                "no contiguous {hook_payload_len}-byte free run (0x00 or 0xFF) found in bank 0x0B"
            )
        })?,
    };
    let hook_pc = BANK_0B_LOGICAL_BASE + (hook_offset - BANK_0B_FILE_START) as u16;

    let (glyph_offset, glyph_pc, glyph_mpr_page) = match options.glyph_sheet_placement {
        GlyphSheetPlacement::InlineAfterHook => {
            let glyph_offset = hook_offset + hook_len;
            let glyph_pc = hook_pc + hook_len as u16;
            (glyph_offset, glyph_pc, None)
        }
        GlyphSheetPlacement::Bank10Mpr4 => {
            if dungeon.len() < (BANK_10_FILE_START + BANK_10_SIZE) as usize {
                return Err(anyhow!(
                    "dungeon image too small ({} bytes); expected bank 0x10 through 0x{:X}",
                    dungeon.len(),
                    BANK_10_FILE_START + BANK_10_SIZE
                ));
            }
            let glyph_offset = find_free_space(
                dungeon,
                BANK_10_FILE_START,
                BANK_10_SIZE,
                sheet_len,
                0xFF,
            )
            .or_else(|| find_free_space(dungeon, BANK_10_FILE_START, BANK_10_SIZE, sheet_len, 0x00))
            .ok_or_else(|| {
                anyhow!("no contiguous {sheet_len}-byte free run (0x00 or 0xFF) found in bank 0x10")
            })?;
            let glyph_pc = BANK_10_LOGICAL_BASE + (glyph_offset - BANK_10_FILE_START) as u16;
            let glyph_mpr_page = MEMORY_BASE_PAGE + BANK_10_INDEX;
            (glyph_offset, glyph_pc, Some(glyph_mpr_page))
        }
    };

    Ok(PatchLayout {
        hook_offset,
        hook_pc,
        glyph_offset,
        glyph_pc,
        glyph_sheet_placement: options.glyph_sheet_placement,
        glyph_mpr_page,
    })
}

fn selected_glyphs(options: &KoreanPocOptions) -> Vec<char> {
    let source: Vec<char> = if options.korean_glyphs.is_empty() {
        vec![options.korean_glyph_codepoint]
    } else {
        options.korean_glyphs.clone()
    };
    let mut seen = std::collections::BTreeSet::new();
    source.into_iter().filter(|ch| seen.insert(*ch)).collect()
}

fn validate_trail_window(trail_base: u8, glyph_count: u8) -> Result<()> {
    if !(0x40..=0xFC).contains(&trail_base) || trail_base == 0x7F {
        return Err(anyhow!(
            "trigger_trail 0x{trail_base:02X} must be in 0x40..=0xFC excluding 0x7F"
        ));
    }
    let end = trail_base as u16 + glyph_count as u16 - 1;
    if end > 0xFC {
        return Err(anyhow!(
            "trigger trail window 0x{trail_base:02X}..=0x{end:02X} exceeds 0xFC"
        ));
    }
    if (trail_base as u16) <= 0x7F && end >= 0x7F {
        return Err(anyhow!(
            "trigger trail window 0x{trail_base:02X}..=0x{end:02X} crosses reserved 0x7F"
        ));
    }
    Ok(())
}

/// Lower-level patcher that takes a pre-rendered glyph and pre-encoded
/// ASM. Used by the TTF wrapper above and by unit tests that don't want
/// to depend on font files.
#[allow(dead_code)]
pub(crate) fn apply_korean_poc_patches_with_glyph(
    dungeon: &mut [u8],
    hook_offset: u32,
    glyph_offset: u32,
    hook_pc: u16,
    hook_bytes: &[u8],
    jsr_bytes: &[u8],
    glyph_bytes: &[u8; 32],
) -> Result<KoreanPocResult> {
    apply_korean_poc_patches_with_glyph_sheet(
        dungeon,
        PatchLayout {
            hook_offset,
            glyph_offset,
            hook_pc,
            glyph_pc: glyph_offset_to_pc(glyph_offset),
            glyph_sheet_placement: GlyphSheetPlacement::InlineAfterHook,
            glyph_mpr_page: None,
        },
        hook_bytes,
        jsr_bytes,
        glyph_bytes,
        1,
    )
}

/// Lower-level patcher that takes a pre-rendered glyph sheet and
/// pre-encoded ASM. Used by unit tests and the TTF wrapper.
fn apply_korean_poc_patches_with_glyph_sheet(
    dungeon: &mut [u8],
    layout: PatchLayout,
    hook_bytes: &[u8],
    jsr_bytes: &[u8],
    glyph_sheet_bytes: &[u8],
    glyph_count: u8,
) -> Result<KoreanPocResult> {
    let PatchLayout {
        hook_offset,
        glyph_offset,
        hook_pc,
        glyph_pc,
        glyph_sheet_placement,
        glyph_mpr_page,
    } = layout;
    if glyph_count == 0 {
        return Err(anyhow!("glyph_count must be at least 1"));
    }
    let expected_len = glyph_count as usize * GLYPH_LEN as usize;
    if glyph_sheet_bytes.len() != expected_len {
        return Err(anyhow!(
            "glyph sheet length {} does not match glyph_count {} (expected {})",
            glyph_sheet_bytes.len(),
            glyph_count,
            expected_len
        ));
    }
    let mut first_glyph = [0u8; 32];
    first_glyph.copy_from_slice(&glyph_sheet_bytes[..32]);

    let patches = vec![
        BinaryPatch::new(
            format!("korean_poc:hook@{hook_pc:04X}"),
            hook_offset,
            hook_bytes.to_vec(),
        ),
        BinaryPatch::new(
            format!("korean_poc:glyph_sheet@{glyph_pc:04X}"),
            glyph_offset,
            glyph_sheet_bytes.to_vec(),
        ),
        BinaryPatch::new(
            "korean_poc:jsr_replacement@69CA".to_string(),
            JSR_BIOS_FILE_OFFSET,
            jsr_bytes.to_vec(),
        ),
    ];
    super::asm_patch::apply_patches(dungeon, &patches)?;

    Ok(KoreanPocResult {
        hook_offset,
        hook_pc,
        glyph_offset,
        glyph_pc,
        glyph_sheet_placement,
        glyph_mpr_page,
        jsr_replacement_offset: JSR_BIOS_FILE_OFFSET,
        patches_applied: patches,
        glyph_bytes: first_glyph,
        glyph_sheet_bytes: glyph_sheet_bytes.to_vec(),
        glyph_count,
        hook_bytes: hook_bytes.to_vec(),
    })
}

fn glyph_offset_to_pc(glyph_offset: u32) -> u16 {
    if (BANK_0B_FILE_START..BANK_0B_FILE_START + BANK_0B_SIZE).contains(&glyph_offset) {
        BANK_0B_LOGICAL_BASE + (glyph_offset - BANK_0B_FILE_START) as u16
    } else if (BANK_10_FILE_START..BANK_10_FILE_START + BANK_10_SIZE).contains(&glyph_offset) {
        BANK_10_LOGICAL_BASE + (glyph_offset - BANK_10_FILE_START) as u16
    } else {
        glyph_offset as u16
    }
}

#[cfg(test)]
#[path = "korean_poc_tests.rs"]
mod tests;
