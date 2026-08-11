//! Region payload builder — the inverse of [`crate::script::dump`].
//!
//! Given a parsed (or hand-authored) [`Entry`] list and a slot table, this
//! module produces:
//! 1. a flat `payload_bytes` blob containing every entry's serialised
//!    tokens back-to-back with terminator (`op_end = 0x0A`) inserted as
//!    needed, and
//! 2. the parallel low-byte / high-byte pointer-table arrays that the
//!    dungeon-text interpreter dereferences via `pointer_base`.
//!
//! The token serialiser mirrors `parse::parse_entry` exactly:
//! - `Op { byte, params }` writes `byte` followed by raw `params` bytes
//!   (`op_arity` is enforced — params shorter than expected is a build
//!   error so we never silently drift the stream).
//! - `Text { value }` is encoded through [`encoding::encode_text`] using
//!   the supplied [`KoreanSlotTable`]. With `fallback_to_shift_jis = true`
//!   any character missing from the table is re-encoded via Shift-JIS,
//!   which preserves the original Japanese text when a region has not yet
//!   been translated.
//! - `UnknownByte { byte }` is passed through verbatim. `parse_entry`
//!   already round-trips this for the 0x33..=0x7F gap, so the build
//!   pipeline keeps parity.
//!
//! Pointer values mirror the dump: `ptr = pointer_base + offset_in_payload`,
//! with the low and high bytes split into two parallel `count`-byte
//! arrays.
//!
//! Sizes are checked against an explicit cap (defaulting to the spec's
//! per-region payload limit). When the cap is busted we surface
//! `BuildError::PayloadOverflow` with both the actual size and the limit.

use anyhow::Result;
use encoding_rs::SHIFT_JIS;

use super::encoding::{EncodeError, KoreanSlotTable, encode_text, encode_text_two_byte_aliases};
use super::engine_spec::TextEngineSpec;
use super::parse::{Entry, Token, TokenKind};
use super::region::{MAX_OP_BYTE, RegionMeta, op_arity, op_is_terminator};

/// Knobs that customise a single `build_region` call. The defaults are
/// "use the analysis-doc spec, an empty slot table, no SJIS fallback" —
/// callers building a real ROM will override the slot table at minimum.
#[derive(Debug, Clone)]
pub struct ScriptBuildOptions {
    pub spec: TextEngineSpec,
    pub slot_table: KoreanSlotTable,
    /// When `true`, characters missing from `slot_table` are re-encoded
    /// via Shift-JIS so untranslated Japanese in the source JSON survives
    /// a build cycle. When `false`, missing characters are a hard error
    /// — that's the mode `check-glyphs` runs in.
    pub fallback_to_shift_jis: bool,
    /// Emit every mapped glyph through its two-byte alias. This keeps the
    /// original literal dispatcher intact and is the production-safe mode.
    pub prefer_two_byte_slots: bool,
}

impl Default for ScriptBuildOptions {
    fn default() -> Self {
        ScriptBuildOptions {
            spec: TextEngineSpec::default(),
            slot_table: KoreanSlotTable::empty(),
            fallback_to_shift_jis: false,
            prefer_two_byte_slots: false,
        }
    }
}

/// Result of building one region.
#[derive(Debug, Clone)]
pub struct BuiltRegion {
    pub region_id: u8,
    /// Pointer-table bytes in wire order: `count` low-bytes followed by
    /// `count` high-bytes. Always `2 * region_meta.count` bytes long.
    pub pointer_table_bytes: Vec<u8>,
    /// Concatenated entry payloads, terminator-inclusive.
    pub payload_bytes: Vec<u8>,
    /// Same as `payload_bytes.len()`, kept as a convenience for callers
    /// that want to log the size without taking a vector length.
    pub size_bytes: u32,
}

/// Errors raised by [`build_region`].
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("region {region_id} entry {entry_index} token {token_index}: {source}")]
    Encode {
        region_id: u8,
        entry_index: u32,
        token_index: usize,
        #[source]
        source: EncodeError,
    },
    #[error(
        "region {region_id} entry {entry_index} token {token_index}: \
         op 0x{byte:02X} expected {expected} param byte(s), got {found}"
    )]
    OpArityMismatch {
        region_id: u8,
        entry_index: u32,
        token_index: usize,
        byte: u8,
        expected: u8,
        found: usize,
    },
    #[error(
        "region {region_id}: payload {actual} B exceeds {limit} B \
         (entry {entry_index} pushed it over)"
    )]
    PayloadOverflow {
        region_id: u8,
        actual: u32,
        limit: u32,
        entry_index: u32,
    },
    #[error(
        "region {region_id}: pointer-table count mismatch — expected \
         {expected} pointers, got {actual} entries"
    )]
    PointerCountMismatch {
        region_id: u8,
        expected: u16,
        actual: u32,
    },
    #[error(
        "region {region_id} entry {entry_index}: pointer 0x{ptr:04X} would \
         overflow u16 (offset {offset} from base 0x{base:04X})"
    )]
    PointerOverflow {
        region_id: u8,
        entry_index: u32,
        ptr: u32,
        offset: u32,
        base: u16,
    },
    #[error(
        "region {region_id} entry {entry_index}: pointer index {index} \
         is >= count {count}"
    )]
    PointerIndexOutOfRange {
        region_id: u8,
        entry_index: u32,
        index: u16,
        count: u16,
    },
}

/// Serialise one entry's tokens into a fresh byte vector. Inserts an
/// `op_end` terminator when the original token stream lacks one. Used
/// both internally by [`build_region`] and externally by the build
/// pipeline's text-patch stage, which lays each entry's bytes at its
/// original `ptr_value` (rather than packed sequentially) for byte-
/// identical round-trips with the original payload group.
pub fn serialise_tokens(
    region_id: u8,
    entry_index: u32,
    tokens: &[Token],
    opts: &ScriptBuildOptions,
) -> Result<Vec<u8>, BuildError> {
    let mut out = Vec::with_capacity(64);
    serialise_entry(
        region_id,
        entry_index,
        tokens,
        &opts.slot_table,
        opts.fallback_to_shift_jis,
        opts.prefer_two_byte_slots,
        &mut out,
    )?;
    Ok(out)
}

/// Internal helper: serialise one entry's tokens. Appends to `out` and
/// returns the byte length actually written. Inserts an `end` terminator
/// when the original token stream lacks one (which is how hand-authored
/// JSON files often look).
fn serialise_entry(
    region_id: u8,
    entry_index: u32,
    tokens: &[Token],
    table: &KoreanSlotTable,
    fallback_to_shift_jis: bool,
    prefer_two_byte_slots: bool,
    out: &mut Vec<u8>,
) -> Result<(), BuildError> {
    let mut last_was_terminator = false;
    for (token_index, token) in tokens.iter().enumerate() {
        match &token.kind {
            TokenKind::Op {
                byte,
                params,
                params_len,
            } => {
                let expected = op_arity(*byte);
                let live = &params[..*params_len as usize];
                if live.len() != expected as usize {
                    return Err(BuildError::OpArityMismatch {
                        region_id,
                        entry_index,
                        token_index,
                        byte: *byte,
                        expected,
                        found: live.len(),
                    });
                }
                out.push(*byte);
                out.extend_from_slice(live);
                last_was_terminator = op_is_terminator(*byte);
            }
            TokenKind::Text { decoded, raw_bytes } => {
                let bytes = if fallback_to_shift_jis && !raw_bytes.is_empty() {
                    raw_bytes.clone()
                } else {
                    let encoded = if prefer_two_byte_slots {
                        encode_text_two_byte_aliases(decoded, table)
                    } else {
                        encode_text(decoded, table)
                    };
                    match encoded {
                        Ok(bytes) => bytes,
                        Err(EncodeError::Unmapped { .. }) if fallback_to_shift_jis => {
                            // Re-encode the whole string through SJIS. We
                            // commit to SJIS for the entire string rather
                            // than mixing per-char to keep the wire format
                            // matching the original Japanese build.
                            let (encoded, _, had_unmappable) = SHIFT_JIS.encode(decoded);
                            if had_unmappable {
                                let missing = decoded
                                    .chars()
                                    .find(|c| table.slot_for_char(*c).is_none())
                                    .unwrap_or('\u{FFFD}');
                                return Err(BuildError::Encode {
                                    region_id,
                                    entry_index,
                                    token_index,
                                    source: EncodeError::Unmapped {
                                        ch: missing,
                                        cp: missing as u32,
                                    },
                                });
                            }
                            encoded.into_owned()
                        }
                        Err(e) => {
                            return Err(BuildError::Encode {
                                region_id,
                                entry_index,
                                token_index,
                                source: e,
                            });
                        }
                    }
                };
                // Final guard: no byte we just emitted may collide with
                // the op-code window. `encode_text` already enforces this
                // for the slot-table path; we re-check the SJIS-fallback
                // path here.
                for &b in &bytes {
                    if b <= MAX_OP_BYTE {
                        return Err(BuildError::Encode {
                            region_id,
                            entry_index,
                            token_index,
                            source: EncodeError::CollidesWithOpRange { byte: b },
                        });
                    }
                }
                out.extend_from_slice(&bytes);
                last_was_terminator = false;
            }
            TokenKind::UnknownByte { byte } => {
                out.push(*byte);
                last_was_terminator = false;
            }
        }
    }
    if !last_was_terminator {
        out.push(0x0A); // op_end
    }
    Ok(())
}

/// Build one region. The `entries` order is preserved verbatim — we do
/// not reorder by `Entry::order` or `Entry::indexes`. The pointer table
/// honours every entry's `indexes` field (an entry may be pointed to by
/// more than one slot in the table; that's why the dumper calls them
/// "shared pointers"). Indexes outside `[0, count)` raise
/// `BuildError::PointerIndexOutOfRange`.
pub fn build_region(
    region_meta: &RegionMeta,
    entries: &[Entry],
    opts: &ScriptBuildOptions,
) -> Result<BuiltRegion, BuildError> {
    // Per-region byte limit. The text-engine spec carries a default; the
    // builder lets the spec drive the cap so build-rom and check-overflow
    // see the same number.
    let limit = opts.spec.region_payload_limit_default_bytes;

    // 1. Serialise every entry's token stream to one buffer, recording
    //    the offset of each entry as we go.
    let mut payload = Vec::with_capacity(0x4000);
    let mut entry_offsets: Vec<u32> = Vec::with_capacity(entries.len());

    for (entry_index, entry) in entries.iter().enumerate() {
        let entry_index = entry_index as u32;
        let offset_before = payload.len() as u32;
        entry_offsets.push(offset_before);

        serialise_entry(
            region_meta.id,
            entry_index,
            &entry.tokens,
            &opts.slot_table,
            opts.fallback_to_shift_jis,
            opts.prefer_two_byte_slots,
            &mut payload,
        )?;

        let after = payload.len() as u32;
        if after > limit {
            return Err(BuildError::PayloadOverflow {
                region_id: region_meta.id,
                actual: after,
                limit,
                entry_index,
            });
        }
    }

    // 2. Build the pointer table. Every original `Entry::indexes` slot in
    //    the source dump points at this entry; we honour that mapping.
    //    Unfilled indexes default to 0x0000 — the same way the original
    //    builds scrub unused slots — and we error if a translation file
    //    uses an index >= count.
    let count = region_meta.count as usize;
    let mut ptr_lo: Vec<u8> = vec![0u8; count];
    let mut ptr_hi: Vec<u8> = vec![0u8; count];

    for (entry_index, (entry, &offset)) in entries.iter().zip(entry_offsets.iter()).enumerate() {
        let entry_index = entry_index as u32;
        let ptr_u32 = region_meta.pointer_base as u32 + offset;
        if ptr_u32 > 0xFFFF {
            return Err(BuildError::PointerOverflow {
                region_id: region_meta.id,
                entry_index,
                ptr: ptr_u32,
                offset,
                base: region_meta.pointer_base,
            });
        }
        let ptr = ptr_u32 as u16;
        for &idx in &entry.indexes {
            if (idx as usize) >= count {
                return Err(BuildError::PointerIndexOutOfRange {
                    region_id: region_meta.id,
                    entry_index,
                    index: idx,
                    count: region_meta.count,
                });
            }
            ptr_lo[idx as usize] = (ptr & 0xFF) as u8;
            ptr_hi[idx as usize] = ((ptr >> 8) & 0xFF) as u8;
        }
    }

    let mut pointer_table_bytes = Vec::with_capacity(count * 2);
    pointer_table_bytes.extend_from_slice(&ptr_lo);
    pointer_table_bytes.extend_from_slice(&ptr_hi);

    let size_bytes = payload.len() as u32;
    Ok(BuiltRegion {
        region_id: region_meta.id,
        pointer_table_bytes,
        payload_bytes: payload,
        size_bytes,
    })
}

#[cfg(test)]
#[path = "build_tests.rs"]
mod tests;
