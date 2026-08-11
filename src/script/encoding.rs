//! Korean codec + slot-table infrastructure for the dungeon text engine.
//!
//! The original Japanese build uses Shift-JIS (`docs/08` §2 / §4.1):
//! - `0x00..=0x32` = op-codes (with optional inline params),
//! - `0x33..=0x7F` = unused (legal SJIS-pair lead bytes start at 0x80),
//! - `0x80..=0xFF` = SJIS lead byte; the engine consumes one trailer byte
//!   regardless and looks the pair up in the System-Card KANJI font.
//!
//! For a Korean patch we reuse the same byte-stream interpretation but
//! repurpose two ranges as **glyph slots**:
//!
//! | byte range            | slot type | capacity              | notes                             |
//! |-----------------------|-----------|-----------------------|-----------------------------------|
//! | `0x33..=0x7F`         | one-byte  | 77 slots              | high-frequency Hangul / ASCII     |
//! | `0xF0..=0xFC` × `0x40..=0xFC` (excluding `0x7F`) | two-byte  | ~1500+ slots          | Hangul syllable bulk              |
//!
//! Both ranges are walled off from the op-code range (`0x00..=0x32`) so a
//! malformed slot table can never produce a byte that the interpreter would
//! mistake for an op-code. The two-byte form mirrors the SJIS lead+trail
//! shape so the existing `parse_entry` tokenizer can read patched payloads
//! without any wire-format change.
//!
//! The actual mapping (which Korean syllable lives at which slot) is
//! supplied by `assets/korean_slot_table.tsv`. This module provides only
//! the loader, the codec, and the validation guards. The TSV is allowed to
//! be empty during MVP — `encode_text` will then refuse every Hangul
//! character with `EncodeError::Unmapped`, which is exactly the "audit"
//! signal the `check-glyphs` command surfaces.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::region::MAX_OP_BYTE;

/// Lower bound of the one-byte glyph slot range. Anything below this is
/// treated as an op-code by the dungeon-text interpreter.
pub const ONE_BYTE_SLOT_MIN: u8 = MAX_OP_BYTE + 1; // 0x33
/// Upper bound (inclusive) of the one-byte glyph slot range. `0x80` and up
/// are reserved for the two-byte SJIS-style pairs.
pub const ONE_BYTE_SLOT_MAX: u8 = 0x7F;

/// Lower bound of the two-byte slot lead-byte range. Sits comfortably
/// inside the SJIS user-area so a future hybrid build can keep mixing real
/// SJIS pairs (e.g. for fallback Japanese passthrough) below this cut-off.
pub const TWO_BYTE_LEAD_MIN: u8 = 0xF0;
/// Upper bound (inclusive) of the two-byte slot lead-byte range.
pub const TWO_BYTE_LEAD_MAX: u8 = 0xFC;
/// Lower bound of the two-byte slot trailer-byte range.
pub const TWO_BYTE_TRAIL_MIN: u8 = 0x40;
/// Upper bound (inclusive) of the two-byte slot trailer-byte range. SJIS
/// reserves `0x7F` (DEL) — we skip it for the same reason.
pub const TWO_BYTE_TRAIL_MAX: u8 = 0xFC;

/// Convert a global glyph-sheet ID into the two-byte wire form understood by
/// the full Korean lookup hook.  This is also the alias used internally when
/// a canonical one-byte slot must be emitted in a fixed-width two-byte field.
///
/// The mapping is dense over `F0..=FC` × `40..=FC`, with `0x7F` skipped.  It
/// deliberately depends on `glyph_id`, not on a slot's canonical wire bytes:
/// one-byte slots and two-byte slots therefore resolve to the same glyph.
pub fn two_byte_slot_for_glyph_id(glyph_id: u16) -> Option<[u8; 2]> {
    let trails_per_lead = (TWO_BYTE_TRAIL_MAX - TWO_BYTE_TRAIL_MIN) as usize;
    let index = glyph_id as usize;
    let lead_index = index / trails_per_lead;
    let lead = TWO_BYTE_LEAD_MIN as usize + lead_index;
    if lead > TWO_BYTE_LEAD_MAX as usize {
        return None;
    }

    let trail_index = index % trails_per_lead;
    let mut trail = TWO_BYTE_TRAIL_MIN as usize + trail_index;
    if trail >= 0x7F {
        trail += 1;
    }
    if trail > TWO_BYTE_TRAIL_MAX as usize {
        return None;
    }
    Some([lead as u8, trail as u8])
}

/// ROM byte sequence that one slot maps to.
///
/// Either a single byte in the `0x33..=0x7F` window, or a two-byte pair
/// modelled after the SJIS lead/trail layout. The discriminant is the
/// natural way callers want to inspect what's on the wire — `as_slice()`
/// hands out the raw bytes so encoders can `.extend_from_slice(...)` them
/// straight into a payload buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SlotBytes {
    OneByte(u8),
    TwoByte([u8; 2]),
}

impl SlotBytes {
    /// Borrow the wire bytes as a slice. The slice has length 1 or 2.
    pub fn as_slice(&self) -> &[u8] {
        match self {
            SlotBytes::OneByte(b) => std::slice::from_ref(b),
            SlotBytes::TwoByte(pair) => pair.as_slice(),
        }
    }

    /// Number of bytes this slot will emit. Always 1 or 2.
    /// `is_empty()` 는 의미상 존재할 수 없는 길이 0 케이스를 가정하므로 추가하지 않는다.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            SlotBytes::OneByte(_) => 1,
            SlotBytes::TwoByte(_) => 2,
        }
    }

    /// True if every byte of `bytes` falls inside the valid slot ranges.
    /// Used by [`KoreanSlotTable::insert`] to reject collisions with the
    /// op-code window before they reach an encoder.
    pub fn validate(&self) -> Result<(), SlotError> {
        match self {
            SlotBytes::OneByte(b) => {
                if (ONE_BYTE_SLOT_MIN..=ONE_BYTE_SLOT_MAX).contains(b) {
                    Ok(())
                } else if *b <= MAX_OP_BYTE {
                    Err(SlotError::CollidesWithOpRange { byte: *b })
                } else {
                    Err(SlotError::OneByteOutOfRange { byte: *b })
                }
            }
            SlotBytes::TwoByte([lead, trail]) => {
                if !(TWO_BYTE_LEAD_MIN..=TWO_BYTE_LEAD_MAX).contains(lead) {
                    if *lead <= MAX_OP_BYTE {
                        return Err(SlotError::CollidesWithOpRange { byte: *lead });
                    }
                    return Err(SlotError::TwoByteLeadOutOfRange { byte: *lead });
                }
                if !(TWO_BYTE_TRAIL_MIN..=TWO_BYTE_TRAIL_MAX).contains(trail) || *trail == 0x7F {
                    if *trail <= MAX_OP_BYTE {
                        return Err(SlotError::CollidesWithOpRange { byte: *trail });
                    }
                    return Err(SlotError::TwoByteTrailOutOfRange { byte: *trail });
                }
                Ok(())
            }
        }
    }
}

/// One mapping row in the slot table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    /// Stable index into the (future) font sheet. A glyph_id is reused by
    /// `font::slot_table::FontSheetMeta` to find the bitmap.
    pub glyph_id: u16,
    /// What ROM bytes encode this slot.
    pub bytes: SlotBytes,
    /// Unicode scalar this slot represents (e.g. `'가'`, `'a'`, `'!'`).
    pub codepoint: char,
    /// Optional human label for diagnostics. Defaults to the codepoint as
    /// a one-character string when omitted in the TSV.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub symbol: Option<String>,
}

/// Errors raised by the slot-table loader / inserter.
#[derive(Debug, thiserror::Error)]
pub enum SlotError {
    #[error("byte 0x{byte:02X} collides with op-code range (0x00..=0x32)")]
    CollidesWithOpRange { byte: u8 },
    #[error(
        "one-byte slot 0x{byte:02X} is outside the legal range \
         (0x{min:02X}..=0x{max:02X})",
        min = ONE_BYTE_SLOT_MIN,
        max = ONE_BYTE_SLOT_MAX
    )]
    OneByteOutOfRange { byte: u8 },
    #[error(
        "two-byte lead 0x{byte:02X} is outside the legal range \
         (0x{min:02X}..=0x{max:02X})",
        min = TWO_BYTE_LEAD_MIN,
        max = TWO_BYTE_LEAD_MAX
    )]
    TwoByteLeadOutOfRange { byte: u8 },
    #[error(
        "two-byte trail 0x{byte:02X} is outside the legal range \
         (0x{min:02X}..=0x{max:02X}, excluding 0x7F)",
        min = TWO_BYTE_TRAIL_MIN,
        max = TWO_BYTE_TRAIL_MAX
    )]
    TwoByteTrailOutOfRange { byte: u8 },
    #[error(
        "duplicate codepoint U+{cp:04X} ({ch:?}) in slot table; previously \
         mapped to glyph_id {existing}"
    )]
    DuplicateCodepoint { ch: char, cp: u32, existing: u16 },
    #[error(
        "duplicate glyph_id {glyph_id} in slot table; previously assigned \
         to U+{existing_cp:04X}"
    )]
    DuplicateGlyphId { glyph_id: u16, existing_cp: u32 },
    #[error(
        "duplicate ROM bytes {bytes:?} in slot table; previously assigned \
         to U+{existing_cp:04X}"
    )]
    DuplicateBytes { bytes: Vec<u8>, existing_cp: u32 },
}

/// Collection of [`Slot`]s indexed for codec lookups. Construct via
/// [`KoreanSlotTable::empty`], [`KoreanSlotTable::from_tsv_str`], or
/// [`KoreanSlotTable::from_tsv_path`].
#[derive(Debug, Default, Clone)]
pub struct KoreanSlotTable {
    by_codepoint: HashMap<char, Slot>,
    by_glyph_id: BTreeMap<u16, Slot>,
    by_bytes: HashMap<Vec<u8>, Slot>,
}

impl KoreanSlotTable {
    /// Empty table — every char will encode as `EncodeError::Unmapped`.
    /// Useful both for tests and for the MVP "no slots assigned yet" state.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Insert a row, validating the byte ranges and rejecting dupes.
    pub fn insert(&mut self, slot: Slot) -> Result<(), SlotError> {
        slot.bytes.validate()?;
        if let Some(prev) = self.by_codepoint.get(&slot.codepoint) {
            return Err(SlotError::DuplicateCodepoint {
                ch: slot.codepoint,
                cp: slot.codepoint as u32,
                existing: prev.glyph_id,
            });
        }
        if let Some(prev) = self.by_glyph_id.get(&slot.glyph_id) {
            return Err(SlotError::DuplicateGlyphId {
                glyph_id: slot.glyph_id,
                existing_cp: prev.codepoint as u32,
            });
        }
        let bytes_key = slot.bytes.as_slice().to_vec();
        if let Some(prev) = self.by_bytes.get(&bytes_key) {
            return Err(SlotError::DuplicateBytes {
                bytes: bytes_key,
                existing_cp: prev.codepoint as u32,
            });
        }
        self.by_codepoint.insert(slot.codepoint, slot.clone());
        self.by_glyph_id.insert(slot.glyph_id, slot.clone());
        self.by_bytes.insert(bytes_key, slot);
        Ok(())
    }

    /// Load a TSV from disk. Convenience wrapper around `from_tsv_str`.
    pub fn from_tsv_path(path: &Path) -> Result<Self> {
        let body = std::fs::read_to_string(path)
            .with_context(|| format!("read slot table {}", path.display()))?;
        Self::from_tsv_str(&body).with_context(|| format!("parse slot table {}", path.display()))
    }

    /// Parse a TSV body. Format:
    ///
    /// ```text
    /// # comment lines start with '#'
    /// glyph_id<TAB>bytes_hex<TAB>codepoint<TAB>symbol
    /// ```
    ///
    /// `glyph_id` is a base-10 `u16`. `bytes_hex` is a 2 or 4 hex-digit
    /// string ("33" or "F040") with no separator. `codepoint` is either a
    /// `U+XXXX` form or a single-character literal. `symbol` is an
    /// optional free-text label (omit the column or leave it empty to
    /// default to the codepoint character itself).
    pub fn from_tsv_str(s: &str) -> Result<Self> {
        let mut table = KoreanSlotTable::empty();
        for (lineno, raw_line) in s.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut cols = line.split('\t');
            let glyph_id_s = cols
                .next()
                .with_context(|| format!("line {}: missing glyph_id column", lineno + 1))?
                .trim();
            let bytes_s = cols
                .next()
                .with_context(|| format!("line {}: missing bytes column", lineno + 1))?
                .trim();
            let cp_s = cols
                .next()
                .with_context(|| format!("line {}: missing codepoint column", lineno + 1))?
                .trim();
            let symbol_s = cols.next().map(str::trim).unwrap_or("");

            let glyph_id: u16 = glyph_id_s.parse().with_context(|| {
                format!("line {}: invalid glyph_id {:?}", lineno + 1, glyph_id_s)
            })?;
            let bytes = parse_bytes_hex(bytes_s)
                .with_context(|| format!("line {}: invalid bytes {:?}", lineno + 1, bytes_s))?;
            let codepoint = parse_codepoint(cp_s)
                .with_context(|| format!("line {}: invalid codepoint {:?}", lineno + 1, cp_s))?;
            let symbol = if symbol_s.is_empty() {
                None
            } else {
                Some(symbol_s.to_string())
            };

            table.insert(Slot {
                glyph_id,
                bytes,
                codepoint,
                symbol,
            })?;
        }
        Ok(table)
    }

    /// Lookup by Unicode scalar.
    pub fn slot_for_char(&self, c: char) -> Option<&Slot> {
        self.by_codepoint.get(&c)
    }

    /// Lookup by glyph_id (font-sheet index).
    pub fn slot_for_glyph(&self, glyph_id: u16) -> Option<&Slot> {
        self.by_glyph_id.get(&glyph_id)
    }

    /// Number of slots currently registered.
    pub fn len(&self) -> usize {
        self.by_codepoint.len()
    }

    /// True if no slots are registered.
    pub fn is_empty(&self) -> bool {
        self.by_codepoint.is_empty()
    }

    /// Iterate slots in glyph-id order. The ordering matches the (future)
    /// font sheet layout so callers can join them with a bitmap atlas.
    pub fn iter(&self) -> impl Iterator<Item = &Slot> {
        self.by_glyph_id.values()
    }

    /// Serialize back to TSV. Sorted by glyph_id for deterministic diffs.
    pub fn to_tsv_string(&self) -> String {
        let mut out = String::new();
        out.push_str("# glyph_id\tbytes_hex\tcodepoint\tsymbol\n");
        for slot in self.by_glyph_id.values() {
            let bytes_hex: String = slot
                .bytes
                .as_slice()
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect();
            let cp_str = format!("U+{:04X}", slot.codepoint as u32);
            let symbol = slot.symbol.as_deref().unwrap_or(""); // empty column = default-to-codepoint
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                slot.glyph_id, bytes_hex, cp_str, symbol
            ));
        }
        out
    }
}

fn parse_bytes_hex(s: &str) -> Result<SlotBytes> {
    let cleaned: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let cleaned = cleaned.trim_start_matches("0x").trim_start_matches("0X");
    match cleaned.len() {
        2 => {
            let b = u8::from_str_radix(cleaned, 16).with_context(|| format!("not hex: {s:?}"))?;
            Ok(SlotBytes::OneByte(b))
        }
        4 => {
            let lead =
                u8::from_str_radix(&cleaned[..2], 16).with_context(|| format!("not hex: {s:?}"))?;
            let trail =
                u8::from_str_radix(&cleaned[2..], 16).with_context(|| format!("not hex: {s:?}"))?;
            Ok(SlotBytes::TwoByte([lead, trail]))
        }
        n => anyhow::bail!("expected 2 or 4 hex digits for slot bytes, got {n} ({s:?})"),
    }
}

fn parse_codepoint(s: &str) -> Result<char> {
    if let Some(rest) = s.strip_prefix("U+").or_else(|| s.strip_prefix("u+")) {
        let v =
            u32::from_str_radix(rest, 16).with_context(|| format!("not a U+ codepoint: {s:?}"))?;
        char::from_u32(v).with_context(|| format!("invalid codepoint U+{v:04X}"))
    } else {
        let mut chars = s.chars();
        let c = chars
            .next()
            .with_context(|| format!("empty codepoint cell: {s:?}"))?;
        if chars.next().is_some() {
            anyhow::bail!(
                "codepoint cell {s:?} contains more than one character; \
                 use the U+XXXX form for clarity"
            );
        }
        Ok(c)
    }
}

/// Errors raised by [`encode_text`].
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EncodeError {
    #[error("character {ch:?} (U+{cp:04X}) has no slot in the Korean table")]
    Unmapped { ch: char, cp: u32 },
    #[error("encoded byte 0x{byte:02X} collides with op-code range (0x00..=0x32)")]
    CollidesWithOpRange { byte: u8 },
    #[error("glyph_id {glyph_id} for {ch:?} has no two-byte alias")]
    TwoByteAliasUnavailable { ch: char, glyph_id: u16 },
}

/// Encode a translated string into the dungeon-text byte stream.
///
/// Every character is looked up in `table`. Missing characters return
/// `EncodeError::Unmapped` immediately; this is the signal `check-glyphs`
/// uses to surface "syllables that still need a slot assignment". A final
/// guard re-validates each byte to make sure no slot snuck a value into
/// the op-code range — the `KoreanSlotTable::insert` call would normally
/// catch that, but the cost of re-checking is negligible and protects
/// future callers that build slots ad hoc.
pub fn encode_text(text: &str, table: &KoreanSlotTable) -> Result<Vec<u8>, EncodeError> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for ch in text.chars() {
        let slot = table
            .slot_for_char(ch)
            .ok_or(EncodeError::Unmapped { ch, cp: ch as u32 })?;
        for &b in slot.bytes.as_slice() {
            if b <= MAX_OP_BYTE {
                return Err(EncodeError::CollidesWithOpRange { byte: b });
            }
            out.push(b);
        }
    }
    Ok(out)
}

/// Encode every translated character through the engine's original
/// two-byte literal path, including glyphs whose compact canonical slot is
/// one byte. Production builds use this mode so the original `$690B`
/// handler remains byte-for-byte intact; the one-byte redirect is retained
/// only as a diagnostic PoC.
pub fn encode_text_two_byte_aliases(
    text: &str,
    table: &KoreanSlotTable,
) -> Result<Vec<u8>, EncodeError> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for ch in text.chars() {
        let slot = table
            .slot_for_char(ch)
            .ok_or(EncodeError::Unmapped { ch, cp: ch as u32 })?;
        let pair = two_byte_slot_for_glyph_id(slot.glyph_id).ok_or(
            EncodeError::TwoByteAliasUnavailable {
                ch,
                glyph_id: slot.glyph_id,
            },
        )?;
        out.extend_from_slice(&pair);
    }
    Ok(out)
}

/// Collect every Hangul syllable / ASCII character in `text` that is **not**
/// resolvable through `table`. Order-preserving but de-duplicated. Used by
/// `check-glyphs` to print "unassigned syllables: 가, 안, 녕, ...".
pub fn collect_unassigned(text: &str, table: &KoreanSlotTable) -> Vec<char> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for ch in text.chars() {
        if table.slot_for_char(ch).is_none() && seen.insert(ch) {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
#[path = "encoding_tests.rs"]
mod tests;
