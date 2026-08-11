//! Single source-of-truth reader for the region JSON files written by
//! [`crate::script::dump`].
//!
//! Two earlier copies of this code existed (`build::text_patch` and
//! `commands::check_overflow`) and they were drifting against
//! `dump::EntryJson`/`RegionJson`/`TokenJson` — adding a field to the
//! writer didn't propagate to either reader. Everything that walks a
//! dumped region JSON should funnel through here so the schema only has
//! to be tracked in one place.
//!
//! Schema fields (mirrored from `dump.rs` — keep in sync if dump grows):
//!
//! - region: `region_id`, `label`, `payload_base`, `pointer_table_offset`,
//!   `pointer_count`, `pointer_base`, optional `chunk_index/_total`,
//!   `entries[]`.
//! - entry: `index`, `indexes`, `ptr_value`, `absolute_offset_in_payload`,
//!   `absolute_offset_in_dungeon`, `raw_bytes_hex`, `text`, `ko`,
//!   `status`, `notes`, `tokens[]`, `truncated`.
//! - token (`kind` discriminator): `op { name, byte, params?, offset }`,
//!   `text { value, raw_bytes, offset }`, `unknown_byte { byte, offset }`.
//!
//! Only the fields the build pipeline actually consumes are read here —
//! the rest (`label`, `notes`, `status`, …) are deliberately ignored so
//! translators can stash extra metadata without breaking the build.

use anyhow::{Context, Result, anyhow};
use serde_json::Value;

use crate::script::inline::inline_to_tokens;
use crate::script::parse::{Entry, Token, TokenKind, pack_params};
use crate::script::region::op_arity;

// ---------------------------------------------------------------------------
// Hex parsers. These intentionally accept *only* hex (with optional `0x`
// prefix); decimal is rejected. Distinct from `crate::util::parse_u16/u32`
// which is a CLI-options parser that accepts both decimal and `$`-prefix.
// ---------------------------------------------------------------------------

pub fn parse_hex_u8(s: &str) -> Result<u8> {
    let s = s.trim();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u8::from_str_radix(s, 16).map_err(|e| anyhow!("not a hex byte: {s} ({e})"))
}

pub fn parse_hex_u16(s: &str) -> Result<u16> {
    let s = s.trim();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u16::from_str_radix(s, 16).map_err(|e| anyhow!("not a hex u16: {s} ({e})"))
}

pub fn parse_hex_u32(s: &str) -> Result<u32> {
    let s = s.trim();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u32::from_str_radix(s, 16).map_err(|e| anyhow!("not a hex u32: {s} ({e})"))
}

/// Whitespace-separated hex byte run, e.g. `"0A 1B 2C"`.
/// Matches the format `dump::TokenJson::Text::raw_bytes` writes.
pub fn parse_hex_byte_run(s: &str) -> Result<Vec<u8>> {
    s.split_ascii_whitespace()
        .map(|p| u8::from_str_radix(p, 16).map_err(|e| anyhow!("parse {p:?}: {e}")))
        .collect()
}

// ---------------------------------------------------------------------------
// Region / entry / token readers.
// ---------------------------------------------------------------------------

pub fn entries_from_json(doc: &Value) -> Result<Vec<Entry>> {
    let arr = doc
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing or non-array `entries` field"))?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, e) in arr.iter().enumerate() {
        out.push(entry_from_json(e).with_context(|| format!("entry index {i}"))?);
    }
    Ok(out)
}

pub fn entry_from_json(v: &Value) -> Result<Entry> {
    let order = v
        .get("index")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("entry missing `index`"))? as u32;
    let indexes: Vec<u16> = v
        .get("indexes")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("entry missing `indexes`"))?
        .iter()
        .map(|x| {
            x.as_u64()
                .ok_or_else(|| anyhow!("`indexes` element is not an integer"))
                .map(|n| n as u16)
        })
        .collect::<Result<Vec<u16>>>()?;
    let ptr_value_str = v
        .get("ptr_value")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("entry missing `ptr_value`"))?;
    let ptr_value =
        parse_hex_u16(ptr_value_str).with_context(|| format!("ptr_value {ptr_value_str:?}"))?;
    let abs_off_str = v
        .get("absolute_offset_in_dungeon")
        .and_then(Value::as_str)
        .unwrap_or("0x0");
    let absolute_offset = parse_hex_u32(abs_off_str).unwrap_or(0);

    // Token resolution priority:
    //   1. `ko` (translator filled-in Korean inline string) — preferred
    //      when non-empty.
    //   2. `tokens[]` — preferred for untranslated source because text
    //      tokens carry `raw_bytes`, preserving lossy SJIS byte runs and
    //      keeping raw JP round-trips byte-identical even after a Korean
    //      slot table exists.
    //   3. `text` (JP source as inline string) — fallback for old/manual
    //      JSON files that do not carry tokens.
    //
    // The first two paths go through `inline_to_tokens`; the third
    // through `token_from_json`.
    let ko = v.get("ko").and_then(Value::as_str).unwrap_or("").trim();
    let text = v.get("text").and_then(Value::as_str).unwrap_or("").trim();

    let tokens: Vec<Token> = if !ko.is_empty() {
        inline_to_tokens(ko)
            .with_context(|| format!("parsing `ko` inline string for index {order}"))?
    } else if let Some(token_arr) = v.get("tokens").and_then(Value::as_array) {
        token_arr
            .iter()
            .enumerate()
            .map(|(i, t)| token_from_json(t).with_context(|| format!("token index {i}")))
            .collect::<Result<Vec<Token>>>()?
    } else if !text.is_empty() {
        inline_to_tokens(text)
            .with_context(|| format!("parsing `text` inline string for index {order}"))?
    } else {
        return Err(anyhow!(
            "entry index {order} has no `ko`, `text`, or `tokens` to build from"
        ));
    };

    let raw = v
        .get("raw_bytes_hex")
        .and_then(Value::as_str)
        .map(parse_hex_byte_run)
        .transpose()
        .with_context(|| format!("raw_bytes_hex for index {order}"))?
        .unwrap_or_default();

    Ok(Entry {
        order,
        indexes,
        ptr_value,
        absolute_offset,
        raw,
        tokens,
        truncated: v.get("truncated").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub fn token_from_json(v: &Value) -> Result<Token> {
    let kind = v
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("token missing `kind`"))?;
    let offset = v
        .get("offset")
        .and_then(Value::as_str)
        .and_then(|s| parse_hex_u32(s).ok())
        .unwrap_or(0);
    let token_kind = match kind {
        "op" => {
            let byte_str = v
                .get("byte")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("op token missing `byte`"))?;
            let byte = parse_hex_u8(byte_str).with_context(|| format!("op `byte` {byte_str:?}"))?;
            let mut params: Vec<u8> = Vec::new();
            if let Some(arr) = v.get("params").and_then(Value::as_array) {
                for p in arr {
                    let s = p
                        .as_str()
                        .ok_or_else(|| anyhow!("op `params` element not string"))?;
                    params.push(parse_hex_u8(s).with_context(|| format!("param {s:?}"))?);
                }
            }
            // Self-heal omitted params for op codes whose arity is
            // non-zero — the dump only emits a `params` array when the
            // op took inline bytes, so legitimate `delay`/`jump` tokens
            // always have one. A missing `params` on a positive-arity
            // op is therefore a hard error.
            let expected_arity = op_arity(byte);
            if params.len() != expected_arity as usize {
                return Err(anyhow!(
                    "op 0x{:02X} expected {} params, got {}",
                    byte,
                    expected_arity,
                    params.len()
                ));
            }
            let (params_buf, params_len) = pack_params(&params);
            TokenKind::Op {
                byte,
                params: params_buf,
                params_len,
            }
        }
        "text" => {
            let value = v
                .get("value")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("text token missing `value`"))?;
            // Preserve raw_bytes when the JSON has it so a dump → load →
            // dump round-trip stays byte-identical even though SJIS →
            // UTF-8 decoding is lossy.
            let raw_bytes = v
                .get("raw_bytes")
                .and_then(Value::as_str)
                .and_then(|s| parse_hex_byte_run(s).ok())
                .unwrap_or_default();
            TokenKind::Text {
                decoded: value.to_string(),
                raw_bytes,
            }
        }
        "unknown_byte" => {
            let byte_str = v
                .get("byte")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("unknown_byte token missing `byte`"))?;
            let byte = parse_hex_u8(byte_str)
                .with_context(|| format!("unknown_byte `byte` {byte_str:?}"))?;
            TokenKind::UnknownByte { byte }
        }
        other => return Err(anyhow!("unknown token kind {other:?}")),
    };
    Ok(Token {
        kind: token_kind,
        offset,
    })
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
