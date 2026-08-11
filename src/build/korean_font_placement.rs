//! Place a full Korean glyph sheet into runtime-reachable free runs of
//! `dungeon_12B1.bin`.
//!
//! The full corpus sheet no longer fits the original one-bank PoC slot.
//! This planner assigns 32-byte glyph cells to 0xFF runs inside the loaded
//! dungeon block, without crossing 8KB MPR pages.  The resulting manifest is
//! the input a later full hook needs: glyph-id range -> MPR page + logical
//! source address.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use serde::Serialize;

use crate::font::GLYPH16_BYTES;

use super::korean_poc::MEMORY_BASE_PAGE;

pub const DUNGEON_BANK_SIZE: u32 = 0x2000;
pub const DEFAULT_FREE_FILL: u8 = 0xFF;
pub const DEFAULT_RESERVED_HOOK_BANK: u8 = 0x0B;
pub const RUNTIME_LOOKUP_HEADER_LEN: usize = 3;
pub const RUNTIME_LOOKUP_RECORD_LEN: usize = 7;

/// Production font storage is kept inside ranges whose runtime role has been
/// established statically. In particular, it must never use the System Card's
/// live CD work RAM pages: later scene loads legitimately reuse those pages.
pub const COMPRESSED_FONT_METADATA_OFFSET: u32 = 0x2D160;
pub const COMPRESSED_FONT_METADATA_PAGE: u8 = MEMORY_BASE_PAGE + 0x16;
pub const COMPRESSED_FONT_METADATA_PC: u16 = 0xB160;
pub const COMPRESSED_FONT_METADATA_END: u32 = 0x2D7F8;
pub const COMPRESSED_FONT_STORAGE_END: u32 = 0x2E000;
pub const COMPRESSED_FONT_GLYPHS_PER_BLOCK: usize = 16;
pub const COMPRESSED_FONT_BLOCK_TABLE_LEN: usize = 50;
pub const COMPRESSED_FONT_DICTIONARY_LEN: usize = 255;
pub const COMPRESSED_FONT_TREE_NODES: usize = 255;
pub const COMPRESSED_FONT_HEADER_LEN: usize = 8;
pub const COMPRESSED_FONT_GROUP1_RESERVE_START: u32 = 0x1B448;
pub const COMPRESSED_FONT_GROUP2_RESERVE_START: u32 = 0x1FCD8;

pub const COMPRESSED_FONT_HEADER_MAGIC: [u8; 4] = *b"KHF1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FontStorageRange {
    pub start: u32,
    pub end: u32,
}

/// Ranges shared with the compacted text groups. The text allocator excludes
/// these tails and clears them to 0xFF before the font stage writes blocks.
pub const COMPRESSED_FONT_TEXT_RESERVATIONS: &[FontStorageRange] = &[
    FontStorageRange {
        start: COMPRESSED_FONT_GROUP1_RESERVE_START,
        end: 0x1C000,
    },
    FontStorageRange {
        start: COMPRESSED_FONT_GROUP2_RESERVE_START,
        end: 0x22000,
    },
];

const COMPRESSED_FONT_BLOCK_RANGES: &[FontStorageRange] = &[
    FontStorageRange {
        start: 0x13C00,
        end: 0x14000,
    },
    FontStorageRange {
        start: COMPRESSED_FONT_GROUP1_RESERVE_START,
        end: 0x1C000,
    },
    FontStorageRange {
        start: COMPRESSED_FONT_GROUP2_RESERVE_START,
        end: 0x20000,
    },
    FontStorageRange {
        start: 0x20000,
        end: 0x22000,
    },
    FontStorageRange {
        start: COMPRESSED_FONT_METADATA_END,
        end: COMPRESSED_FONT_STORAGE_END,
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompressedFontBlockPlacement {
    pub block_index: u8,
    pub glyph_id_start: u16,
    pub glyph_count: u8,
    pub file_offset: u32,
    pub byte_len: u16,
    pub mpr_page: u8,
    pub logical_addr: u16,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompressedFontPlan {
    pub glyph_count: u16,
    pub raw_bytes: usize,
    pub compressed_block_bytes: usize,
    pub metadata_offset: u32,
    pub metadata_pc: u16,
    pub metadata_mpr_page: u8,
    pub metadata_bytes_len: usize,
    pub stored_bytes: usize,
    pub blocks: Vec<CompressedFontBlockPlacement>,
    #[serde(skip)]
    pub metadata_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ReservedFileRange {
    pub file_offset_start: u32,
    pub file_offset_end_exclusive: u32,
    pub reason: &'static str,
}

impl ReservedFileRange {
    fn contains(self, file_offset: usize) -> bool {
        let file_offset = file_offset as u32;
        self.file_offset_start <= file_offset && file_offset < self.file_offset_end_exclusive
    }
}

/// Ranges that are filled with `0xFF` on disc but are live dungeon data.
///
/// These bytes must not be treated as generic font storage. The Light spell
/// maps dungeon bank 9 at MPR4 and reads the word at `$9BD0` as an empty-list
/// sentinel. Replacing `FF FF` with the first glyph bytes makes the spell
/// follow a bogus entry and leaves the field event queue idle forever. The
/// English patch independently marks only `$9C00..=$9FFF` as free in this
/// bank, so preserve the complete prefix through that verified boundary.
pub const DUNGEON_RUNTIME_RESERVED_RANGES: &[ReservedFileRange] = &[ReservedFileRange {
    file_offset_start: 0x13BD0,
    file_offset_end_exclusive: 0x13C00,
    reason: "bank 9 live prefix through verified free boundary; includes Light sentinel at $9BD0",
}];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GlyphPlacementChunk {
    pub glyph_id_start: u16,
    pub glyph_count: u16,
    pub file_offset: u32,
    pub byte_len: u32,
    pub bank_index: u8,
    pub mpr_page: u8,
    pub logical_addr: u16,
    pub source_run_len: u32,
}

impl GlyphPlacementChunk {
    pub fn glyph_id_end_exclusive(&self) -> u16 {
        self.glyph_id_start + self.glyph_count
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GlyphPlacementPlan {
    pub fill_byte: String,
    pub glyph_bytes: usize,
    pub total_glyphs: u16,
    pub required_bytes: u32,
    pub placed_bytes: u32,
    pub reserved_hook_bank: Option<u8>,
    pub reserved_file_ranges: Vec<ReservedFileRange>,
    pub chunks: Vec<GlyphPlacementChunk>,
}

impl GlyphPlacementPlan {
    pub fn placed_glyphs(&self) -> u16 {
        self.chunks.iter().map(|chunk| chunk.glyph_count).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeLookupRecord {
    pub glyph_id_start: u16,
    pub glyph_id_end_exclusive: u16,
    pub mpr_page: u8,
    pub logical_addr: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeLookupTable {
    pub record_bytes: usize,
    pub record_count: u8,
    pub total_glyphs: u16,
    pub byte_len: usize,
    pub records: Vec<RuntimeLookupRecord>,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FreeRun {
    file_offset: u32,
    len: u32,
    bank_index: u8,
    offset_in_bank: u32,
}

pub fn plan_glyph_sheet_placement(
    dungeon: &[u8],
    glyph_sheet_len: usize,
    fill_byte: u8,
    reserved_hook_bank: Option<u8>,
) -> Result<GlyphPlacementPlan> {
    if glyph_sheet_len == 0 {
        bail!("glyph sheet is empty");
    }
    if !glyph_sheet_len.is_multiple_of(GLYPH16_BYTES) {
        bail!("glyph sheet size {glyph_sheet_len} is not aligned to {GLYPH16_BYTES}-byte glyphs");
    }
    let total_glyphs: u16 = (glyph_sheet_len / GLYPH16_BYTES)
        .try_into()
        .map_err(|_| anyhow::anyhow!("glyph sheet has too many glyphs: {glyph_sheet_len} bytes"))?;

    let runs = find_free_runs(dungeon, fill_byte, reserved_hook_bank);
    let mut chunks = Vec::new();
    let mut next_glyph = 0u16;
    for run in runs {
        if next_glyph == total_glyphs {
            break;
        }
        let capacity = (run.len as usize / GLYPH16_BYTES) as u16;
        if capacity == 0 {
            continue;
        }
        let take = capacity.min(total_glyphs - next_glyph);
        chunks.push(GlyphPlacementChunk {
            glyph_id_start: next_glyph,
            glyph_count: take,
            file_offset: run.file_offset,
            byte_len: take as u32 * GLYPH16_BYTES as u32,
            bank_index: run.bank_index,
            mpr_page: MEMORY_BASE_PAGE + run.bank_index,
            logical_addr: 0x8000 + run.offset_in_bank as u16,
            source_run_len: run.len,
        });
        next_glyph += take;
    }

    if next_glyph != total_glyphs {
        let capacity: u16 = chunks.iter().map(|chunk| chunk.glyph_count).sum();
        bail!(
            "not enough 0x{fill_byte:02X} free glyph slots in dungeon: need {total_glyphs}, found {capacity}"
        );
    }

    Ok(GlyphPlacementPlan {
        fill_byte: format!("0x{fill_byte:02X}"),
        glyph_bytes: GLYPH16_BYTES,
        total_glyphs,
        required_bytes: glyph_sheet_len as u32,
        placed_bytes: chunks.iter().map(|chunk| chunk.byte_len).sum(),
        reserved_hook_bank,
        reserved_file_ranges: DUNGEON_RUNTIME_RESERVED_RANGES.to_vec(),
        chunks,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HuffmanChild {
    Leaf(u8),
    Node(u8),
}

#[derive(Debug, Clone, Copy)]
struct HuffmanNode {
    left: HuffmanChild,
    right: HuffmanChild,
}

#[derive(Debug, Clone, Copy)]
struct HuffmanQueueEntry {
    frequency: u64,
    min_symbol: u8,
    serial: u16,
    child: HuffmanChild,
}

#[derive(Debug)]
struct HuffmanEncoding {
    dictionary: [u16; COMPRESSED_FONT_DICTIONARY_LEN],
    nodes: Vec<HuffmanNode>,
    codes: Vec<Vec<bool>>,
}

#[derive(Debug, Default)]
struct BitWriter {
    bytes: Vec<u8>,
    current: u8,
    bits: u8,
}

impl BitWriter {
    fn bit(&mut self, bit: bool) {
        self.current = (self.current << 1) | u8::from(bit);
        self.bits += 1;
        if self.bits == 8 {
            self.bytes.push(self.current);
            self.current = 0;
            self.bits = 0;
        }
    }

    fn flush(&mut self) {
        if self.bits != 0 {
            self.current <<= 8 - self.bits;
            self.bytes.push(self.current);
            self.current = 0;
            self.bits = 0;
        }
    }
}

/// Compress the exact 16x16 glyph sheet into independently addressable
/// 16-glyph blocks and place those blocks only in verified dungeon ranges.
///
/// Rows use a 255-entry dictionary plus an escape symbol. Escaped rows are
/// byte-aligned, which keeps the HuC6280 decoder small enough for the verified
/// bank-0B hook range while preserving the rendered bitmap byte-for-byte.
pub fn plan_compressed_font(glyph_sheet: &[u8]) -> Result<CompressedFontPlan> {
    if glyph_sheet.is_empty() {
        bail!("glyph sheet is empty");
    }
    if !glyph_sheet.len().is_multiple_of(GLYPH16_BYTES) {
        bail!(
            "glyph sheet size {} is not aligned to {GLYPH16_BYTES}-byte glyphs",
            glyph_sheet.len()
        );
    }
    let glyph_count: u16 = (glyph_sheet.len() / GLYPH16_BYTES)
        .try_into()
        .map_err(|_| {
            anyhow!(
                "glyph sheet has too many glyphs: {} bytes",
                glyph_sheet.len()
            )
        })?;
    let huffman = build_huffman_encoding(glyph_sheet)?;
    let dictionary_index = huffman
        .dictionary
        .iter()
        .copied()
        .enumerate()
        .map(|(index, row)| (row, index as u8))
        .collect::<BTreeMap<_, _>>();

    let mut encoded_blocks = Vec::new();
    for block_start in (0..glyph_count as usize).step_by(COMPRESSED_FONT_GLYPHS_PER_BLOCK) {
        let glyphs_in_block =
            (glyph_count as usize - block_start).min(COMPRESSED_FONT_GLYPHS_PER_BLOCK);
        let mut block = Vec::new();
        for glyph_index in block_start..block_start + glyphs_in_block {
            let glyph =
                &glyph_sheet[glyph_index * GLYPH16_BYTES..(glyph_index + 1) * GLYPH16_BYTES];
            let mut writer = BitWriter::default();
            for row in glyph.chunks_exact(2) {
                let value = u16::from_le_bytes([row[0], row[1]]);
                let symbol = dictionary_index.get(&value).copied().unwrap_or(0xFF);
                for bit in &huffman.codes[symbol as usize] {
                    writer.bit(*bit);
                }
                if symbol == 0xFF {
                    writer.flush();
                    writer.bytes.extend_from_slice(row);
                }
            }
            writer.flush();
            let payload_len: u8 = writer.bytes.len().try_into().map_err(|_| {
                anyhow!("compressed glyph {glyph_index} exceeds one-byte record length")
            })?;
            block.push(payload_len);
            block.extend_from_slice(&writer.bytes);
        }
        encoded_blocks.push((block_start as u16, glyphs_in_block as u8, block));
    }

    let block_count: u8 = encoded_blocks
        .len()
        .try_into()
        .map_err(|_| anyhow!("too many compressed font blocks: {}", encoded_blocks.len()))?;
    if block_count as usize > COMPRESSED_FONT_BLOCK_TABLE_LEN {
        bail!(
            "compressed font needs {block_count} blocks but metadata holds {COMPRESSED_FONT_BLOCK_TABLE_LEN}"
        );
    }
    let metadata_len = COMPRESSED_FONT_HEADER_LEN
        + COMPRESSED_FONT_TREE_NODES * 4
        + COMPRESSED_FONT_DICTIONARY_LEN * 2
        + COMPRESSED_FONT_BLOCK_TABLE_LEN * 3;
    if COMPRESSED_FONT_METADATA_OFFSET + metadata_len as u32 != COMPRESSED_FONT_METADATA_END {
        bail!(
            "compressed font metadata layout drifted: expected end 0x{COMPRESSED_FONT_METADATA_END:X}, got 0x{:X}",
            COMPRESSED_FONT_METADATA_OFFSET + metadata_len as u32
        );
    }

    let mut remaining = COMPRESSED_FONT_BLOCK_RANGES.to_vec();
    let mut placements: Vec<Option<CompressedFontBlockPlacement>> =
        vec![None; encoded_blocks.len()];
    let mut order = (0..encoded_blocks.len()).collect::<Vec<_>>();
    order.sort_unstable_by_key(|index| (std::cmp::Reverse(encoded_blocks[*index].2.len()), *index));
    for block_index in order {
        let (glyph_id_start, glyphs_in_block, bytes) = &encoded_blocks[block_index];
        let len = bytes.len() as u32;
        let range_index = remaining
            .iter()
            .enumerate()
            .filter(|(_, range)| range.end - range.start >= len)
            .min_by_key(|(_, range)| (range.end - range.start, range.start))
            .map(|(index, _)| index)
            .ok_or_else(|| {
                let available: u32 = remaining.iter().map(|range| range.end - range.start).sum();
                anyhow!(
                    "compressed font block {block_index} needs {len} bytes; only {available} fragmented bytes remain"
                )
            })?;
        let file_offset = remaining[range_index].start;
        remaining[range_index].start += len;
        let bank_index = file_offset / DUNGEON_BANK_SIZE;
        let offset_in_bank = file_offset % DUNGEON_BANK_SIZE;
        if offset_in_bank + len > DUNGEON_BANK_SIZE {
            bail!("compressed font block {block_index} crosses an MPR page");
        }
        placements[block_index] = Some(CompressedFontBlockPlacement {
            block_index: block_index as u8,
            glyph_id_start: *glyph_id_start,
            glyph_count: *glyphs_in_block,
            file_offset,
            byte_len: len as u16,
            mpr_page: MEMORY_BASE_PAGE + bank_index as u8,
            logical_addr: 0x8000 + offset_in_bank as u16,
            bytes: bytes.clone(),
        });
    }
    let blocks = placements
        .into_iter()
        .enumerate()
        .map(|(index, placement)| {
            placement.ok_or_else(|| anyhow!("compressed font block {index} was not placed"))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut metadata = Vec::with_capacity(metadata_len);
    metadata.extend_from_slice(&COMPRESSED_FONT_HEADER_MAGIC);
    metadata.extend_from_slice(&glyph_count.to_le_bytes());
    metadata.push(block_count);
    metadata.push((huffman.nodes.len() - 1) as u8);
    metadata.extend(huffman.nodes.iter().map(|node| encode_child(node.left)[0]));
    metadata.extend(huffman.nodes.iter().map(|node| encode_child(node.left)[1]));
    metadata.extend(huffman.nodes.iter().map(|node| encode_child(node.right)[0]));
    metadata.extend(huffman.nodes.iter().map(|node| encode_child(node.right)[1]));
    metadata.extend(huffman.dictionary.iter().map(|row| row.to_le_bytes()[0]));
    metadata.extend(huffman.dictionary.iter().map(|row| row.to_le_bytes()[1]));
    for block in &blocks {
        metadata.push(block.mpr_page);
        metadata.extend_from_slice(&block.logical_addr.to_le_bytes());
    }
    metadata.resize(metadata_len, 0);
    if metadata.len() != metadata_len {
        bail!(
            "compressed font metadata has {} bytes, expected {metadata_len}",
            metadata.len()
        );
    }

    let compressed_block_bytes = blocks.iter().map(|block| block.bytes.len()).sum();
    let plan = CompressedFontPlan {
        glyph_count,
        raw_bytes: glyph_sheet.len(),
        compressed_block_bytes,
        metadata_offset: COMPRESSED_FONT_METADATA_OFFSET,
        metadata_pc: COMPRESSED_FONT_METADATA_PC,
        metadata_mpr_page: COMPRESSED_FONT_METADATA_PAGE,
        metadata_bytes_len: metadata.len(),
        stored_bytes: metadata.len() + compressed_block_bytes,
        blocks,
        metadata_bytes: metadata,
    };
    verify_compressed_font_roundtrip(glyph_sheet, &plan)?;
    Ok(plan)
}

pub fn apply_compressed_font_plan(dungeon: &mut [u8], plan: &CompressedFontPlan) -> Result<()> {
    write_font_storage(
        dungeon,
        plan.metadata_offset,
        &plan.metadata_bytes,
        "compressed font metadata",
    )?;
    for block in &plan.blocks {
        write_font_storage(
            dungeon,
            block.file_offset,
            &block.bytes,
            &format!("compressed font block {}", block.block_index),
        )?;
    }
    Ok(())
}

fn write_font_storage(dungeon: &mut [u8], offset: u32, bytes: &[u8], label: &str) -> Result<()> {
    let start = offset as usize;
    let end = start + bytes.len();
    if end > dungeon.len() {
        bail!(
            "{label} at 0x{offset:X} runs past dungeon size {}",
            dungeon.len()
        );
    }
    if let Some((relative, value)) = dungeon[start..end]
        .iter()
        .copied()
        .enumerate()
        .find(|(_, byte)| *byte != DEFAULT_FREE_FILL)
    {
        bail!(
            "{label} destination mismatch at 0x{:X}: expected 0xFF, found 0x{value:02X}",
            offset + relative as u32
        );
    }
    dungeon[start..end].copy_from_slice(bytes);
    Ok(())
}

fn build_huffman_encoding(glyph_sheet: &[u8]) -> Result<HuffmanEncoding> {
    let mut row_counts = BTreeMap::<u16, u64>::new();
    for row in glyph_sheet.chunks_exact(2) {
        *row_counts
            .entry(u16::from_le_bytes([row[0], row[1]]))
            .or_default() += 1;
    }
    let mut ranked = row_counts.into_iter().collect::<Vec<_>>();
    ranked.sort_unstable_by_key(|(row, count)| (std::cmp::Reverse(*count), *row));
    let mut dictionary = [0u16; COMPRESSED_FONT_DICTIONARY_LEN];
    for (slot, (row, _)) in dictionary.iter_mut().zip(ranked.iter()) {
        *slot = *row;
    }
    let dictionary_index = dictionary
        .iter()
        .copied()
        .enumerate()
        .map(|(index, row)| (row, index as u8))
        .collect::<BTreeMap<_, _>>();
    let mut frequencies = [0u64; 256];
    for row in glyph_sheet.chunks_exact(2) {
        let value = u16::from_le_bytes([row[0], row[1]]);
        let symbol = dictionary_index.get(&value).copied().unwrap_or(0xFF);
        frequencies[symbol as usize] += 1;
    }
    // Keeping all 256 leaves makes the metadata layout fixed and the runtime
    // child encoding trivial. Unused leaves have negligible weight.
    for frequency in &mut frequencies {
        *frequency = (*frequency).max(1);
    }

    let mut queue = frequencies
        .iter()
        .copied()
        .enumerate()
        .map(|(symbol, frequency)| HuffmanQueueEntry {
            frequency,
            min_symbol: symbol as u8,
            serial: symbol as u16,
            child: HuffmanChild::Leaf(symbol as u8),
        })
        .collect::<Vec<_>>();
    let mut nodes = Vec::with_capacity(COMPRESSED_FONT_TREE_NODES);
    while queue.len() > 1 {
        queue.sort_unstable_by_key(|entry| (entry.frequency, entry.min_symbol, entry.serial));
        let left = queue.remove(0);
        let right = queue.remove(0);
        let node_index: u8 = nodes
            .len()
            .try_into()
            .map_err(|_| anyhow!("Huffman tree has too many internal nodes"))?;
        nodes.push(HuffmanNode {
            left: left.child,
            right: right.child,
        });
        queue.push(HuffmanQueueEntry {
            frequency: left.frequency + right.frequency,
            min_symbol: left.min_symbol.min(right.min_symbol),
            serial: 256 + node_index as u16,
            child: HuffmanChild::Node(node_index),
        });
    }
    if nodes.len() != COMPRESSED_FONT_TREE_NODES {
        bail!(
            "Huffman tree has {} internal nodes, expected {COMPRESSED_FONT_TREE_NODES}",
            nodes.len()
        );
    }
    let mut codes = vec![Vec::new(); 256];
    assign_huffman_codes(&nodes, queue[0].child, &mut Vec::new(), &mut codes);
    Ok(HuffmanEncoding {
        dictionary,
        nodes,
        codes,
    })
}

fn assign_huffman_codes(
    nodes: &[HuffmanNode],
    child: HuffmanChild,
    prefix: &mut Vec<bool>,
    codes: &mut [Vec<bool>],
) {
    match child {
        HuffmanChild::Leaf(symbol) => codes[symbol as usize] = prefix.clone(),
        HuffmanChild::Node(index) => {
            prefix.push(false);
            assign_huffman_codes(nodes, nodes[index as usize].left, prefix, codes);
            prefix.pop();
            prefix.push(true);
            assign_huffman_codes(nodes, nodes[index as usize].right, prefix, codes);
            prefix.pop();
        }
    }
}

fn encode_child(child: HuffmanChild) -> [u8; 2] {
    match child {
        HuffmanChild::Leaf(symbol) => [symbol, 0x80],
        HuffmanChild::Node(index) => [index, 0x00],
    }
}

fn verify_compressed_font_roundtrip(glyph_sheet: &[u8], plan: &CompressedFontPlan) -> Result<()> {
    let metadata = &plan.metadata_bytes;
    let root = metadata[7];
    let left_lo = COMPRESSED_FONT_HEADER_LEN;
    let left_hi = left_lo + COMPRESSED_FONT_TREE_NODES;
    let right_lo = left_hi + COMPRESSED_FONT_TREE_NODES;
    let right_hi = right_lo + COMPRESSED_FONT_TREE_NODES;
    let dict_lo = right_hi + COMPRESSED_FONT_TREE_NODES;
    let dict_hi = dict_lo + COMPRESSED_FONT_DICTIONARY_LEN;
    for block in &plan.blocks {
        let mut cursor = 0usize;
        for glyph_in_block in 0..block.glyph_count as usize {
            let payload_len = block.bytes[cursor] as usize;
            cursor += 1;
            let payload = &block.bytes[cursor..cursor + payload_len];
            cursor += payload_len;
            let mut byte_index = 0usize;
            let mut bit_mask = 0u8;
            let mut bit_byte = 0u8;
            let mut decoded = Vec::with_capacity(GLYPH16_BYTES);
            for _ in 0..16 {
                let mut node = root as usize;
                let symbol = loop {
                    if bit_mask == 0 {
                        bit_byte = *payload
                            .get(byte_index)
                            .ok_or_else(|| anyhow!("compressed glyph bitstream ended early"))?;
                        byte_index += 1;
                        bit_mask = 0x80;
                    }
                    let right = bit_byte & bit_mask != 0;
                    bit_mask >>= 1;
                    let (lo_base, hi_base) = if right {
                        (right_lo, right_hi)
                    } else {
                        (left_lo, left_hi)
                    };
                    let lo = metadata[lo_base + node];
                    let hi = metadata[hi_base + node];
                    if hi & 0x80 != 0 {
                        break lo;
                    }
                    node = lo as usize;
                };
                if symbol == 0xFF {
                    bit_mask = 0;
                    let row = payload
                        .get(byte_index..byte_index + 2)
                        .ok_or_else(|| anyhow!("compressed escaped row ended early"))?;
                    decoded.extend_from_slice(row);
                    byte_index += 2;
                } else {
                    decoded.push(metadata[dict_lo + symbol as usize]);
                    decoded.push(metadata[dict_hi + symbol as usize]);
                }
            }
            let glyph_index = block.glyph_id_start as usize + glyph_in_block;
            let expected =
                &glyph_sheet[glyph_index * GLYPH16_BYTES..(glyph_index + 1) * GLYPH16_BYTES];
            if decoded != expected {
                bail!("compressed font round-trip mismatch at glyph {glyph_index}");
            }
        }
        if cursor != block.bytes.len() {
            bail!(
                "compressed font block {} has {} unconsumed byte(s)",
                block.block_index,
                block.bytes.len() - cursor
            );
        }
    }
    Ok(())
}

pub fn apply_glyph_sheet_placement(
    dungeon: &mut [u8],
    glyph_sheet: &[u8],
    plan: &GlyphPlacementPlan,
) -> Result<()> {
    if glyph_sheet.len() != plan.required_bytes as usize {
        bail!(
            "glyph sheet size {} does not match placement plan size {}",
            glyph_sheet.len(),
            plan.required_bytes
        );
    }
    for chunk in &plan.chunks {
        let src_start = chunk.glyph_id_start as usize * GLYPH16_BYTES;
        let src_end = src_start + chunk.byte_len as usize;
        let dst_start = chunk.file_offset as usize;
        let dst_end = dst_start + chunk.byte_len as usize;
        if dst_end > dungeon.len() {
            bail!(
                "placement chunk at 0x{:X} ({} bytes) runs past dungeon size {}",
                chunk.file_offset,
                chunk.byte_len,
                dungeon.len()
            );
        }
        dungeon[dst_start..dst_end].copy_from_slice(&glyph_sheet[src_start..src_end]);
    }
    Ok(())
}

pub fn build_runtime_lookup_table(plan: &GlyphPlacementPlan) -> Result<RuntimeLookupTable> {
    if plan.chunks.is_empty() {
        bail!("placement plan has no chunks");
    }
    let record_count: u8 = plan
        .chunks
        .len()
        .try_into()
        .map_err(|_| anyhow::anyhow!("too many placement chunks: {}", plan.chunks.len()))?;

    let mut expected_start = 0u16;
    let mut records = Vec::with_capacity(plan.chunks.len());
    for chunk in &plan.chunks {
        if chunk.glyph_id_start != expected_start {
            bail!(
                "placement chunks must be contiguous: expected glyph_id_start {}, got {}",
                expected_start,
                chunk.glyph_id_start
            );
        }
        let end = chunk.glyph_id_end_exclusive();
        records.push(RuntimeLookupRecord {
            glyph_id_start: chunk.glyph_id_start,
            glyph_id_end_exclusive: end,
            mpr_page: chunk.mpr_page,
            logical_addr: chunk.logical_addr,
        });
        expected_start = end;
    }
    if expected_start != plan.total_glyphs {
        bail!(
            "placement chunks cover {} glyphs but plan requires {}",
            expected_start,
            plan.total_glyphs
        );
    }

    let mut bytes =
        Vec::with_capacity(RUNTIME_LOOKUP_HEADER_LEN + records.len() * RUNTIME_LOOKUP_RECORD_LEN);
    bytes.push(record_count);
    bytes.extend_from_slice(&plan.total_glyphs.to_le_bytes());
    for record in &records {
        bytes.extend_from_slice(&record.glyph_id_start.to_le_bytes());
        bytes.extend_from_slice(&record.glyph_id_end_exclusive.to_le_bytes());
        bytes.push(record.mpr_page);
        bytes.extend_from_slice(&record.logical_addr.to_le_bytes());
    }

    Ok(RuntimeLookupTable {
        record_bytes: RUNTIME_LOOKUP_RECORD_LEN,
        record_count,
        total_glyphs: plan.total_glyphs,
        byte_len: bytes.len(),
        records,
        bytes,
    })
}

fn find_free_runs(dungeon: &[u8], fill_byte: u8, reserved_hook_bank: Option<u8>) -> Vec<FreeRun> {
    let mut out = Vec::new();
    let mut bank_start = 0usize;
    while bank_start < dungeon.len() {
        let bank_index = (bank_start / DUNGEON_BANK_SIZE as usize) as u8;
        let bank_end = (bank_start + DUNGEON_BANK_SIZE as usize).min(dungeon.len());
        if Some(bank_index) == reserved_hook_bank {
            bank_start += DUNGEON_BANK_SIZE as usize;
            continue;
        }

        let mut i = bank_start;
        while i < bank_end {
            if dungeon[i] == fill_byte && !is_runtime_reserved(i) {
                let run_start = i;
                i += 1;
                while i < bank_end && dungeon[i] == fill_byte && !is_runtime_reserved(i) {
                    i += 1;
                }
                // Glyphs are fixed 32-byte cells. Keep the unaligned prefix at
                // every live-data/padding boundary intact instead of treating
                // the first 0xFF byte as proven free space. This also matches
                // the English patch's verified $2D160 boundary: the raw run
                // begins three sentinel bytes earlier at $2D15D.
                let aligned_start = run_start.next_multiple_of(GLYPH16_BYTES);
                let len = i.saturating_sub(aligned_start);
                if len >= GLYPH16_BYTES {
                    out.push(FreeRun {
                        file_offset: aligned_start as u32,
                        len: len as u32,
                        bank_index,
                        offset_in_bank: (aligned_start - bank_start) as u32,
                    });
                }
            } else {
                i += 1;
            }
        }

        bank_start += DUNGEON_BANK_SIZE as usize;
    }
    out.sort_by(|a, b| {
        b.len
            .cmp(&a.len)
            .then_with(|| a.file_offset.cmp(&b.file_offset))
    });
    out
}

fn is_runtime_reserved(file_offset: usize) -> bool {
    DUNGEON_RUNTIME_RESERVED_RANGES
        .iter()
        .any(|range| range.contains(file_offset))
}

#[cfg(test)]
#[path = "korean_font_placement_tests.rs"]
mod tests;
