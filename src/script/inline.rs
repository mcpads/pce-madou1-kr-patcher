//! Inline notation for the JSON `text` / `ko` fields.
//!
//! A region entry is a stream of `Token`s — text runs (Shift-JIS / Hangul),
//! op-codes with optional parameters, and the occasional unknown byte.
//! For the on-disk JSON we want a **single human-editable string** that a
//! translator can read and modify in any text editor, instead of forcing
//! them to fiddle with a `tokens[]` array.
//!
//! This module provides:
//! - [`tokens_to_inline`] — `[Token]` → `String` (e.g. `"赤{end}"`,
//!   `"はい{br}いいえ{end}"`, `"お待ち{delay:F0}{end}"`).
//! - [`inline_to_tokens`] — the reverse.
//!
//! Notation:
//! - **Text run**: literal characters, decoded UTF-8.
//! - **Op (no params)**: `{name}` (e.g. `{end}`, `{br}`, `{clear}`).
//! - **Op (with params)**: `{name:HH}` for one-byte param,
//!   `{name:HHHH}` for two-byte param. Hex is upper-case, no separator.
//!   Example: `{delay:F0}`, `{jump:1234}`.
//! - **Unknown byte**: `{0xHH}` (e.g. `{0x55}`). The `0x` prefix
//!   disambiguates from op names.
//! - **Op-name fallback**: an op byte that has no symbolic name uses
//!   `{op:HH}` (e.g. `{op:23}` for op_23 if the catalogue is silent).
//!
//! The notation deliberately mirrors `ss_madou::text::script` which uses
//! `{ctrl:FF02}` style markers — same idea, but we lean on the in-tree
//! op-name catalogue (`script::region::op_name`) for readability.

use std::fmt::Write;
use std::num::ParseIntError;

use thiserror::Error;

use super::parse::{Token, TokenKind, pack_params};
use super::region::{MAX_OP_BYTE, op_arity, op_name};

/// Errors produced by [`inline_to_tokens`] (and its helpers).
///
/// All variants are `Send + Sync + 'static` thanks to `thiserror`, so the
/// callers in `script::json` (which return `anyhow::Result`) can `?`
/// straight through via `anyhow::Error::from` and still get a useful
/// `Display` chain. Library consumers that want to branch on the kind of
/// failure can match on this enum instead.
#[derive(Debug, Error)]
pub enum InlineError {
    /// `{` opened but never closed before end-of-string.
    #[error("unterminated `{{` marker (saw `{{{seen}`)")]
    UnterminatedMarker { seen: String },

    /// Empty `{}` marker — likely a translator typo.
    #[error("empty `{{}}` marker")]
    EmptyMarker,

    /// `{0xHH}` — the `HH` was not a parseable hex byte.
    #[error("bad unknown byte `{marker}`: {source}")]
    BadUnknownByte {
        marker: String,
        #[source]
        source: ParseIntError,
    },

    /// `{op:HH}` form where the byte field failed to parse.
    #[error("bad op byte `{token}`: {source}")]
    BadOpByte {
        token: String,
        #[source]
        source: ParseIntError,
    },

    /// `{NAME}` — `NAME` is not in the op-code catalogue.
    #[error("unknown op name `{name}` in marker `{{{marker}}}`")]
    UnknownOp { name: String, marker: String },

    /// Op was supplied with the wrong number of param bytes. `name` is
    /// `Some` when the op was named (`{delay}` → `Some("delay")`), `None`
    /// when the raw `{op:HH}` form was used.
    #[error("op {} (0x{byte:02X}) expects {expected} param byte(s), got {actual}",
        match name { Some(n) => format!("`{n}`"), None => String::new() })]
    ArityMismatch {
        name: Option<String>,
        byte: u8,
        expected: usize,
        actual: usize,
    },

    /// Param hex string had an odd number of characters.
    #[error("op 0x{byte:02X} param hex `{hex}` has odd length")]
    OddParamHex { byte: u8, hex: String },

    /// Param hex string contained non-ASCII bytes (so `splitn`-style
    /// pair extraction would slice mid-codepoint).
    #[error("non-ASCII in param hex `{hex}`")]
    NonAsciiParamHex { hex: String },

    /// One pair of param hex digits failed to parse as a `u8`.
    #[error("bad param hex `{pair}`: {source}")]
    BadParamHex {
        pair: String,
        #[source]
        source: ParseIntError,
    },
}

/// Render a token stream as a human-readable inline string.
pub fn tokens_to_inline(tokens: &[Token]) -> String {
    let mut out = String::new();
    for t in tokens {
        match &t.kind {
            TokenKind::Text { decoded, .. } => {
                out.push_str(decoded);
            }
            TokenKind::Op {
                byte,
                params,
                params_len,
            } => {
                emit_op(
                    &mut out,
                    *byte,
                    op_name(*byte).unwrap_or("op"),
                    &params[..*params_len as usize],
                );
            }
            TokenKind::UnknownByte { byte } => {
                write!(out, "{{0x{byte:02X}}}").expect("write to String never fails");
            }
        }
    }
    out
}

fn emit_op(out: &mut String, byte: u8, name: &str, params: &[u8]) {
    // Prefer the symbolic name when the catalogue knows it AND it isn't
    // the generic "op" placeholder used by the parser when the byte was
    // out of range.
    let label: String = if name.is_empty() || name == "op" {
        format!("op:{byte:02X}")
    } else {
        name.to_string()
    };
    if params.is_empty() {
        write!(out, "{{{label}}}").expect("write to String never fails");
    } else {
        out.push('{');
        out.push_str(&label);
        out.push(':');
        for b in params {
            write!(out, "{b:02X}").expect("write to String never fails");
        }
        out.push('}');
    }
}

/// Inverse of [`tokens_to_inline`]. Returns a `Vec<Token>` whose
/// `offset` field is left as a zero default — the consumer
/// (`script::build::serialise_tokens`) only uses `kind`. Synthesised
/// `Text` tokens carry an empty `raw_bytes` because the source bytes were
/// never present (the inline string is the only ground truth here);
/// callers that need the SJIS run can re-encode via the build pipeline.
///
/// Errors out on malformed `{...}` markers (mismatched brace, unknown op
/// name, wrong number of param hex digits for the op's arity).
pub fn inline_to_tokens(s: &str) -> Result<Vec<Token>, InlineError> {
    let mut out = Vec::new();
    let mut text_buf = String::new();
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '{' {
            // Flush the pending text run.
            if !text_buf.is_empty() {
                out.push(Token {
                    kind: TokenKind::Text {
                        decoded: std::mem::take(&mut text_buf),
                        raw_bytes: Vec::new(),
                    },
                    offset: 0,
                });
            }
            // Read until '}'.
            let mut marker = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '}' {
                    closed = true;
                    break;
                }
                marker.push(inner);
            }
            if !closed {
                return Err(InlineError::UnterminatedMarker { seen: marker });
            }
            out.push(parse_marker(&marker)?);
        } else {
            text_buf.push(c);
        }
    }
    if !text_buf.is_empty() {
        out.push(Token {
            kind: TokenKind::Text {
                decoded: text_buf,
                raw_bytes: Vec::new(),
            },
            offset: 0,
        });
    }
    Ok(out)
}

fn parse_marker(marker: &str) -> Result<Token, InlineError> {
    // Three forms:
    //   {NAME}              -> op by symbolic name, no params
    //   {NAME:HEX}          -> op by symbolic name, params (1 or 2 byte)
    //   {0xHH}              -> unknown byte
    //   {op:HH}             -> op by raw byte (no symbolic name available)
    //   {op:HH:HEX}         -> op by raw byte + params
    let marker = marker.trim();
    if marker.is_empty() {
        return Err(InlineError::EmptyMarker);
    }

    // Unknown byte: {0xHH}
    if let Some(rest) = marker
        .strip_prefix("0x")
        .or_else(|| marker.strip_prefix("0X"))
    {
        let byte = u8::from_str_radix(rest, 16).map_err(|source| InlineError::BadUnknownByte {
            marker: marker.to_string(),
            source,
        })?;
        return Ok(Token {
            kind: TokenKind::UnknownByte { byte },
            offset: 0,
        });
    }

    // {op:HH} or {op:HH:HEX}
    if let Some(rest) = marker.strip_prefix("op:") {
        let mut parts = rest.splitn(2, ':');
        // `splitn(2, _)` always yields at least one element, so this
        // `unwrap_or` is just to satisfy the type checker — `byte_s`
        // may be empty, in which case `from_str_radix` will fail with
        // a clean `BadOpByte`.
        let byte_s = parts.next().unwrap_or("");
        let byte = u8::from_str_radix(byte_s, 16).map_err(|source| InlineError::BadOpByte {
            token: byte_s.to_string(),
            source,
        })?;
        let params = match parts.next() {
            Some(hex) => parse_param_hex(hex, byte)?,
            None => Vec::new(),
        };
        let arity = op_arity(byte) as usize;
        if params.len() != arity {
            return Err(InlineError::ArityMismatch {
                name: None,
                byte,
                expected: arity,
                actual: params.len(),
            });
        }
        let (params_buf, params_len) = pack_params(&params);
        return Ok(Token {
            kind: TokenKind::Op {
                byte,
                params: params_buf,
                params_len,
            },
            offset: 0,
        });
    }

    // {NAME} or {NAME:HEX}
    let mut parts = marker.splitn(2, ':');
    let name = parts.next().unwrap();
    let params_hex = parts.next();

    let byte = lookup_op_byte_by_name(name).ok_or_else(|| InlineError::UnknownOp {
        name: name.to_string(),
        marker: marker.to_string(),
    })?;
    let params = match params_hex {
        Some(hex) => parse_param_hex(hex, byte)?,
        None => Vec::new(),
    };
    let arity = op_arity(byte) as usize;
    if params.len() != arity {
        return Err(InlineError::ArityMismatch {
            name: Some(name.to_string()),
            byte,
            expected: arity,
            actual: params.len(),
        });
    }
    let (params_buf, params_len) = pack_params(&params);
    Ok(Token {
        kind: TokenKind::Op {
            byte,
            params: params_buf,
            params_len,
        },
        offset: 0,
    })
}

fn parse_param_hex(hex: &str, op_byte: u8) -> Result<Vec<u8>, InlineError> {
    if !hex.len().is_multiple_of(2) {
        return Err(InlineError::OddParamHex {
            byte: op_byte,
            hex: hex.to_string(),
        });
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let pair =
            std::str::from_utf8(&bytes[i..i + 2]).map_err(|_| InlineError::NonAsciiParamHex {
                hex: hex.to_string(),
            })?;
        let b = u8::from_str_radix(pair, 16).map_err(|source| InlineError::BadParamHex {
            pair: pair.to_string(),
            source,
        })?;
        out.push(b);
        i += 2;
    }
    Ok(out)
}

/// Reverse lookup `op_name` — sweeps 0..=MAX_OP_BYTE and finds the byte
/// whose canonical name matches. Cheap (51 iterations) and avoids an
/// extra static map, so we keep both directions of the catalogue in one
/// place (`region::op_name`).
fn lookup_op_byte_by_name(name: &str) -> Option<u8> {
    (0..=MAX_OP_BYTE).find(|&byte| op_name(byte) == Some(name))
}

#[cfg(test)]
#[path = "inline_tests.rs"]
mod tests;
