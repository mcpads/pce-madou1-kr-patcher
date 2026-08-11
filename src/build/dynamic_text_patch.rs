//! Fixed-width Korean replacements for text assembled by dungeon opcodes.
//!
//! Region 17 owns the visible Save/Load/Diary labels, but opcode `0x21`
//! appends the selected save slot's state and floor from four Shift-JIS
//! literals embedded in bank 0x0B. Opcode `0x18` shares the basement prefix
//! for the map message, and opcode `0x11` prefixes its numeric amount with the
//! embedded Shift-JIS `金`. These strings never pass through the region JSON
//! corpus, so the full-font build patches them explicitly.

use anyhow::{Result, anyhow, bail};

use crate::script::encoding::{KoreanSlotTable, two_byte_slot_for_glyph_id};

use super::asm_patch::BinaryPatch;

pub const DIARY_UNUSED_FILE_OFFSET: u32 = 0x1717B;
pub const DIARY_FLOOR_SUFFIX_FILE_OFFSET: u32 = 0x17181;
pub const DIARY_BASEMENT_PREFIX_FILE_OFFSET: u32 = 0x17183;
pub const MAP_BASEMENT_PREFIX_FILE_OFFSET: u32 = 0x17189;
pub const GOLD_PREFIX_FILE_OFFSET: u32 = 0x17097;

const DIARY_UNUSED_PADDING_FILE_OFFSET: u32 = 0x170EF;
const DIARY_BASEMENT_PADDING_FILE_OFFSET: u32 = 0x17107;
const DIARY_FLOOR_PADDING_FILE_OFFSET: u32 = 0x17122;
const DIARY_FLOOR_SUFFIX_COPY_FILE_OFFSET: u32 = 0x1713A;

const JP_DIARY_UNUSED: &[u8] = &[0x96, 0xA2, 0x8E, 0x67, 0x97, 0x70]; // 未使用
const JP_DIARY_FLOOR_SUFFIX: &[u8] = &[0x8A, 0x4B]; // 階
const JP_DIARY_BASEMENT_PREFIX: &[u8] = &[0x81, 0x40, 0x92, 0x6E, 0x89, 0xBA]; // 　地下
const JP_MAP_BASEMENT_PREFIX: &[u8] = &[0x03, 0x92, 0x6E, 0x89, 0xBA]; // {br}地下
const JP_GOLD_PREFIX: &[u8] = &[0x8B, 0xE0]; // 金

/// Plan all fixed-width dynamic text replacements. Every Korean character is
/// emitted through the full lookup hook's two-byte glyph-ID alias, even when
/// its canonical script slot is one byte. That preserves each inline
/// literal's original byte length and visible-cell count. Separate patches
/// below reduce op21's leading padding by one cell to compensate for the
/// longer Korean diary label.
pub fn plan_dynamic_text_patches(table: &KoreanSlotTable) -> Result<Vec<BinaryPatch>> {
    let diary_unused = encode_two_byte_aliases("비었음", table)?;
    let diary_floor_suffix = encode_two_byte_aliases("층", table)?;
    let gold_prefix = encode_two_byte_aliases("금", table)?;

    let mut diary_basement_prefix = vec![0x81, 0x40]; // original full-width space
    diary_basement_prefix.extend(encode_two_byte_aliases("지하", table)?);

    let mut map_basement_prefix = vec![0x03]; // original {br} opcode
    map_basement_prefix.extend(encode_two_byte_aliases("지하", table)?);

    ensure_same_len("diary unused", JP_DIARY_UNUSED, &diary_unused)?;
    ensure_same_len(
        "diary floor suffix",
        JP_DIARY_FLOOR_SUFFIX,
        &diary_floor_suffix,
    )?;
    ensure_same_len(
        "diary basement prefix",
        JP_DIARY_BASEMENT_PREFIX,
        &diary_basement_prefix,
    )?;
    ensure_same_len(
        "map basement prefix",
        JP_MAP_BASEMENT_PREFIX,
        &map_basement_prefix,
    )?;
    ensure_same_len("gold prefix", JP_GOLD_PREFIX, &gold_prefix)?;

    Ok(vec![
        // Region 17 translates `絵日記N` (four cells) as `그림일기N`
        // (five cells). The original op21 prepends padding before every
        // dynamic slot value, so its final cell wraps to the next line in
        // Korean. Skip one full-width space in each branch and move the
        // hard-coded floor-suffix destination back by one cell. All three
        // branches then build an eight-byte/four-cell value at $71FC.
        BinaryPatch::replace(
            "dynamic_text:diary_unused_padding",
            DIARY_UNUSED_PADDING_FILE_OFFSET,
            vec![0x73, 0x77, 0x71, 0xFC, 0x71, 0x0A, 0x00, 0xA9, 0x0A],
            vec![0x73, 0x79, 0x71, 0xFC, 0x71, 0x08, 0x00, 0xA9, 0x08],
        ),
        BinaryPatch::replace(
            "dynamic_text:diary_basement_padding",
            DIARY_BASEMENT_PADDING_FILE_OFFSET,
            vec![0x73, 0x83, 0x71, 0xFC, 0x71, 0x06, 0x00, 0xA9, 0x06],
            vec![0x73, 0x85, 0x71, 0xFC, 0x71, 0x04, 0x00, 0xA9, 0x04],
        ),
        BinaryPatch::replace(
            "dynamic_text:diary_floor_padding",
            DIARY_FLOOR_PADDING_FILE_OFFSET,
            vec![0x73, 0x77, 0x71, 0xFC, 0x71, 0x04, 0x00, 0xA9, 0x04],
            vec![0x73, 0x79, 0x71, 0xFC, 0x71, 0x02, 0x00, 0xA9, 0x02],
        ),
        BinaryPatch::replace(
            "dynamic_text:diary_floor_suffix_position",
            DIARY_FLOOR_SUFFIX_COPY_FILE_OFFSET,
            vec![0x73, 0x81, 0x71, 0x04, 0x72, 0x02, 0x00],
            vec![0x73, 0x81, 0x71, 0x02, 0x72, 0x02, 0x00],
        ),
        BinaryPatch::replace(
            "dynamic_text:diary_unused",
            DIARY_UNUSED_FILE_OFFSET,
            JP_DIARY_UNUSED.to_vec(),
            diary_unused,
        ),
        BinaryPatch::replace(
            "dynamic_text:diary_floor_suffix",
            DIARY_FLOOR_SUFFIX_FILE_OFFSET,
            JP_DIARY_FLOOR_SUFFIX.to_vec(),
            diary_floor_suffix,
        ),
        BinaryPatch::replace(
            "dynamic_text:diary_basement_prefix",
            DIARY_BASEMENT_PREFIX_FILE_OFFSET,
            JP_DIARY_BASEMENT_PREFIX.to_vec(),
            diary_basement_prefix,
        ),
        BinaryPatch::replace(
            "dynamic_text:map_basement_prefix",
            MAP_BASEMENT_PREFIX_FILE_OFFSET,
            JP_MAP_BASEMENT_PREFIX.to_vec(),
            map_basement_prefix,
        ),
        BinaryPatch::replace(
            "dynamic_text:gold_prefix",
            GOLD_PREFIX_FILE_OFFSET,
            JP_GOLD_PREFIX.to_vec(),
            gold_prefix,
        ),
    ])
}

fn encode_two_byte_aliases(text: &str, table: &KoreanSlotTable) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.chars().count() * 2);
    for ch in text.chars() {
        let slot = table.slot_for_char(ch).ok_or_else(|| {
            anyhow!(
                "dynamic text character {ch:?} (U+{:04X}) is missing from the Korean slot table",
                ch as u32
            )
        })?;
        let alias = two_byte_slot_for_glyph_id(slot.glyph_id).ok_or_else(|| {
            anyhow!(
                "dynamic text glyph_id {} for {ch:?} has no two-byte alias",
                slot.glyph_id
            )
        })?;
        out.extend_from_slice(&alias);
    }
    Ok(out)
}

fn ensure_same_len(label: &str, expected: &[u8], replacement: &[u8]) -> Result<()> {
    if replacement.len() != expected.len() {
        bail!(
            "{label} replacement is {} bytes; fixed handler requires {} bytes",
            replacement.len(),
            expected.len()
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "dynamic_text_patch_tests.rs"]
mod tests;
