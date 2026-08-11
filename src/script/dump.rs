//! JSON serialisation of a parsed [`Region`].
//!
//! The schema mirrors the spec in the task description — addresses are
//! emitted as `0x` hex strings (so a human can grep), index lists are
//! preserved, and op-codes / text are tagged so a downstream translation
//! tool can decide which tokens to substitute.

use serde::Serialize;
use serde_json::Value;

use super::inline::tokens_to_inline;
use super::parse::{Entry, Region, Token, TokenKind};
use super::region::op_name;

/// Top-level JSON object emitted per region (or per chunk when
/// chunking is on — see [`region_to_json_chunks`]).
///
/// `chunk_index` / `chunk_total` are present only when the region was
/// split into multiple files (via `--max-entries`); they are skipped from
/// JSON output for non-chunked dumps to keep the schema unchanged for the
/// common case.
#[derive(Debug, Serialize)]
pub struct RegionJson {
    pub region_id: u8,
    pub label: &'static str,
    pub payload_base: String,
    pub pointer_table_offset: String,
    pub pointer_count: u16,
    pub pointer_base: String,
    /// 1-based chunk index (`Some(1)` for the first chunk). `None` when
    /// the region wasn't split.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunk_index: Option<u16>,
    /// Total number of chunks for this region. `None` when not split.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunk_total: Option<u16>,
    pub entries: Vec<EntryJson>,
}

#[derive(Debug, Serialize)]
pub struct EntryJson {
    pub index: u32,
    pub indexes: Vec<u16>,
    pub ptr_value: String,
    pub absolute_offset_in_payload: String,
    pub absolute_offset_in_dungeon: String,
    pub raw_bytes_hex: String,
    /// **Translator-facing**: JP source as a single inline string with
    /// op-codes rendered as `{end}`, `{br}`, `{delay:F0}`, etc. (see
    /// [`crate::script::inline`]). Mirrors sibling `ss_madou` /
    /// `ss-wakuwaku-puyo` schema — open the JSON, see one line per
    /// entry, edit `ko` next to it.
    pub text: String,
    /// **Translator input**: Korean translation, same inline notation as
    /// `text`. Default `""` means "untranslated" — the build pipeline
    /// will fall back to `text` (i.e. emit JP unchanged) for any entry
    /// whose `ko` is empty.
    #[serde(default)]
    pub ko: String,
    /// Workflow status. Free-form string mirroring sibling convention
    /// (`untranslated`, `in_progress`, `done`, `needs_human_review`).
    /// Build pipeline doesn't enforce this — it's a hint for humans /
    /// proofreaders.
    #[serde(default = "default_status")]
    pub status: String,
    /// Translator notes (proofreader memo). Free-form, never read by the
    /// builder.
    #[serde(default)]
    pub notes: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    pub tokens: Vec<TokenJson>,
}

fn default_status() -> String {
    "untranslated".to_string()
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TokenJson {
    Op {
        name: &'static str,
        byte: String,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        params: Vec<String>,
        offset: String,
    },
    Text {
        value: String,
        raw_bytes: String,
        offset: String,
    },
    UnknownByte {
        byte: String,
        offset: String,
    },
}

fn hex_byte(b: u8) -> String {
    format!("0x{b:02X}")
}

fn hex_u16(v: u16) -> String {
    format!("0x{v:04X}")
}

fn hex_u32(v: u32) -> String {
    format!("0x{v:X}")
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(&format!("{b:02X}"));
    }
    s
}

fn token_to_json(token: &Token) -> TokenJson {
    match &token.kind {
        TokenKind::Op {
            byte,
            params,
            params_len,
        } => TokenJson::Op {
            name: op_name(*byte).unwrap_or("op"),
            byte: hex_byte(*byte),
            params: params[..*params_len as usize]
                .iter()
                .map(|b| hex_byte(*b))
                .collect(),
            offset: hex_u32(token.offset),
        },
        TokenKind::Text { decoded, raw_bytes } => TokenJson::Text {
            value: decoded.clone(),
            raw_bytes: hex_bytes(raw_bytes),
            offset: hex_u32(token.offset),
        },
        TokenKind::UnknownByte { byte } => TokenJson::UnknownByte {
            byte: hex_byte(*byte),
            offset: hex_u32(token.offset),
        },
    }
}

fn entry_to_json(entry: &Entry, payload_base: u32) -> EntryJson {
    EntryJson {
        index: entry.order,
        indexes: entry.indexes.clone(),
        ptr_value: hex_u16(entry.ptr_value),
        absolute_offset_in_payload: hex_u32(entry.absolute_offset.saturating_sub(payload_base)),
        absolute_offset_in_dungeon: hex_u32(entry.absolute_offset),
        raw_bytes_hex: hex_bytes(&entry.raw),
        text: tokens_to_inline(&entry.tokens),
        ko: String::new(),
        status: default_status(),
        notes: String::new(),
        truncated: entry.truncated,
        tokens: entry.tokens.iter().map(token_to_json).collect(),
    }
}

/// Convert a parsed region to its JSON object form (single chunk).
pub fn region_to_json(region: &Region) -> RegionJson {
    RegionJson {
        region_id: region.meta.id,
        label: region.meta.label,
        payload_base: hex_u32(region.meta.section_base),
        pointer_table_offset: hex_u32(region.meta.pointer_table_offset),
        pointer_count: region.meta.count,
        pointer_base: hex_u16(region.meta.pointer_base),
        chunk_index: None,
        chunk_total: None,
        entries: region
            .entries
            .iter()
            .map(|e| entry_to_json(e, region.meta.section_base))
            .collect(),
    }
}

/// Convert a parsed region to a pretty-printed JSON string (single chunk).
pub fn region_to_string(region: &Region) -> serde_json::Result<String> {
    let v: Value = serde_json::to_value(region_to_json(region))?;
    serde_json::to_string_pretty(&v)
}

/// Split a parsed region into chunks of at most `max_entries` and return
/// one [`RegionJson`] per chunk.
///
/// - `max_entries == 0` is treated as "no chunking" — returns a single
///   chunk containing every entry, with `chunk_index`/`chunk_total` set
///   to `None` (matches [`region_to_json`] exactly).
/// - When `region.entries.len() <= max_entries`, also returns a single
///   chunk with `chunk_index`/`chunk_total = None` so the on-disk schema
///   stays unchanged for small regions (sibling convention from
///   `ss_madou::commands::text::write_script_dump`).
/// - Otherwise produces `ceil(len / max_entries)` chunks; each gets
///   `chunk_index = 1..=N` and `chunk_total = N`.
pub fn region_to_json_chunks(region: &Region, max_entries: u32) -> Vec<RegionJson> {
    let n = region.entries.len();
    if max_entries == 0 || n <= max_entries as usize {
        return vec![region_to_json(region)];
    }

    let chunk_size = max_entries as usize;
    let total = n.div_ceil(chunk_size) as u16;
    let mut out = Vec::with_capacity(total as usize);
    for (i, slice) in region.entries.chunks(chunk_size).enumerate() {
        out.push(RegionJson {
            region_id: region.meta.id,
            label: region.meta.label,
            payload_base: hex_u32(region.meta.section_base),
            pointer_table_offset: hex_u32(region.meta.pointer_table_offset),
            pointer_count: region.meta.count,
            pointer_base: hex_u16(region.meta.pointer_base),
            chunk_index: Some((i + 1) as u16),
            chunk_total: Some(total),
            entries: slice
                .iter()
                .map(|e| entry_to_json(e, region.meta.section_base))
                .collect(),
        });
    }
    out
}

/// File name for a region chunk. Mirrors the sibling
/// (`ss_madou`/`ss-wakuwaku-puyo`) convention: single-chunk regions use
/// `region_NN.json`, multi-chunk regions use `region_NN_MM.json`
/// (1-based, zero-padded chunk index).
pub fn chunk_file_name(region_id: u8, chunk_index: Option<u16>) -> String {
    match chunk_index {
        None => format!("region_{region_id:02}.json"),
        Some(idx) => format!("region_{region_id:02}_{idx:02}.json"),
    }
}

#[cfg(test)]
#[path = "dump_tests.rs"]
mod tests;
