//! Pointer-table reader and op-code/Shift-JIS tokenizer for one region.
//!
//! The wire format is:
//!
//! - **Pointer table**: at `region.pointer_table_offset`, two parallel
//!   `count`-byte arrays — first the low bytes, then the high bytes.
//!   Pointer `i` = `low[i] | (high[i] << 8)`.
//! - **Entry payload**: a stream starting at the resolved file offset.
//!   Each byte is either an op-code (0x00..=0x32) or a Shift-JIS lead
//!   byte (>=0x80). Some op-codes are followed by 1 or 2 inline parameter
//!   bytes (see `op_arity`). The terminator is byte 0x0A (`end`).
//!
//! NOTE: Bytes in 0x33..=0x7F (excluding the SJIS lead range) are not
//! expected; if encountered they are still emitted as a token of kind
//! `unknown_byte` so callers can detect unfamiliar data without panicking.

use anyhow::{Context, Result, bail};
use encoding_rs::SHIFT_JIS;

use super::region::{MAX_OP_BYTE, REGIONS, RegionMeta, op_arity, op_is_terminator};

/// One token inside an entry's payload.
///
/// `raw` bytes used to live on this struct, but for `Op` / `UnknownByte`
/// they were trivially recoverable from the kind itself (`[byte]` or
/// `[byte] + params[..len]`), so the only truly load-bearing case was
/// `Text` — where Shift-JIS → UTF-8 decoding is lossy and the original
/// byte run has to be retained for byte-identical round-trips. The raw
/// SJIS byte run now lives inside [`TokenKind::Text::raw_bytes`]
/// (Carmack-style: keep the data next to the variant that actually needs
/// it instead of paying a `Vec<u8>` per token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    /// File offset of the first raw byte.
    pub offset: u32,
}

/// Kind of a token.
#[derive(Debug, Clone, Eq)]
pub enum TokenKind {
    /// An op-code byte plus its inline parameter bytes (if any). The
    /// symbolic name is recoverable on demand via
    /// [`crate::script::region::op_name`] — no need to cache it inline.
    ///
    /// `params` is an inline 2-byte buffer with `params_len` valid bytes
    /// (0/1/2 — see `op_arity`). Avoids a per-token heap allocation given
    /// every op carries at most two payload bytes.
    Op {
        byte: u8,
        params: [u8; 2],
        params_len: u8,
    },
    /// A run of Shift-JIS bytes decoded to UTF-8. Decoded with
    /// `encoding_rs::SHIFT_JIS` (which is functionally Windows-31J / CP932,
    /// the same superset the reference tool's `sjis.tbl` represents).
    /// `raw_bytes` keeps the original SJIS run so the dumper can emit a
    /// byte-perfect `raw_bytes` field even when the decoder substituted a
    /// fallback character — synthetic paths (`inline::inline_to_tokens`,
    /// `json::token_from_json`) leave it empty when no source bytes exist.
    Text { decoded: String, raw_bytes: Vec<u8> },
    /// A byte the parser doesn't recognise. Should never appear in clean
    /// game data — emitted instead of panicking so the dumper can flag it.
    UnknownByte { byte: u8 },
}

impl TokenKind {
    /// View the active op parameter bytes as a slice (length 0/1/2). Returns
    /// `None` for non-op kinds. Equivalent to the old `params: Vec<u8>` slice
    /// before the inline-array refactor.
    pub fn op_params(&self) -> Option<&[u8]> {
        match self {
            TokenKind::Op {
                params, params_len, ..
            } => Some(&params[..*params_len as usize]),
            _ => None,
        }
    }
}

// PartialEq is implemented manually so two `Op` tokens with the same
// `params_len` compare equal regardless of trailing bytes outside the live
// window (e.g. `params=[5,0], len=0` must equal `params=[0,0], len=0`).
impl PartialEq for TokenKind {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                TokenKind::Op {
                    byte: ba,
                    params: pa,
                    params_len: la,
                },
                TokenKind::Op {
                    byte: bb,
                    params: pb,
                    params_len: lb,
                },
            ) => ba == bb && la == lb && pa[..*la as usize] == pb[..*lb as usize],
            (
                TokenKind::Text {
                    decoded: a,
                    raw_bytes: ra,
                },
                TokenKind::Text {
                    decoded: b,
                    raw_bytes: rb,
                },
            ) => a == b && ra == rb,
            (TokenKind::UnknownByte { byte: a }, TokenKind::UnknownByte { byte: b }) => a == b,
            _ => false,
        }
    }
}

/// Pack a 0/1/2-byte parameter slice into the inline `[u8; 2]` buffer used
/// by `TokenKind::Op`, returning the buffer and the live length. Trailing
/// bytes outside the live window are zero-filled — manual `PartialEq`
/// ignores them.
pub(crate) fn pack_params(src: &[u8]) -> ([u8; 2], u8) {
    let mut buf = [0u8; 2];
    let n = src.len().min(2);
    buf[..n].copy_from_slice(&src[..n]);
    (buf, n as u8)
}

/// One pointer-table entry: pointer value, the indexes that share it, the
/// resolved file offset, and the stream of tokens reachable from it.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Order in which this *unique* pointer was first encountered (ordered
    /// by ascending pointer value, matching `std::map<int, ...>` iteration
    /// in the reference tool).
    pub order: u32,
    /// Indexes in the pointer table that all share this pointer value.
    pub indexes: Vec<u16>,
    /// Raw 16-bit pointer.
    pub ptr_value: u16,
    /// Resolved file offset.
    pub absolute_offset: u32,
    /// Raw bytes consumed by this entry, terminator inclusive.
    pub raw: Vec<u8>,
    /// Decoded tokens.
    pub tokens: Vec<Token>,
    /// True if parsing stopped because the input was exhausted before hitting
    /// the `end` terminator.
    pub truncated: bool,
}

/// Whole-region parse result.
#[derive(Debug, Clone)]
pub struct Region {
    pub meta: &'static RegionMeta,
    pub entries: Vec<Entry>,
}

/// Read `count` low/high bytes from `dungeon` starting at `offset` into a
/// vector of `(index, pointer_value)` pairs.
fn read_pointer_table(dungeon: &[u8], offset: u32, count: u16) -> Result<Vec<(u16, u16)>> {
    let off = offset as usize;
    let lo_end = off
        .checked_add(count as usize)
        .context("pointer table offset overflow")?;
    let hi_end = lo_end
        .checked_add(count as usize)
        .context("pointer table size overflow")?;
    if hi_end > dungeon.len() {
        bail!(
            "pointer table at {:#X}+{} runs past dungeon ({} B)",
            offset,
            count as usize * 2,
            dungeon.len()
        );
    }
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let lo = dungeon[off + i];
        let hi = dungeon[lo_end + i];
        out.push((i as u16, (lo as u16) | ((hi as u16) << 8)));
    }
    Ok(out)
}

/// Tokenize one entry starting at `start` in `dungeon`. Stops after consuming
/// an `end` (0x0A) op-code or when the input runs out.
pub fn parse_entry(dungeon: &[u8], start: u32) -> Result<(Vec<Token>, Vec<u8>, bool)> {
    let mut tokens = Vec::new();
    let mut raw = Vec::new();
    let mut cursor = start as usize;
    let mut text_buf: Vec<u8> = Vec::new();
    let mut text_start: u32 = 0;
    let mut truncated = false;

    let flush_text = |text_buf: &mut Vec<u8>, text_start: u32, tokens: &mut Vec<Token>| {
        if text_buf.is_empty() {
            return;
        }
        let (decoded, _, _had_errors) = SHIFT_JIS.decode(text_buf);
        tokens.push(Token {
            kind: TokenKind::Text {
                decoded: decoded.into_owned(),
                raw_bytes: std::mem::take(text_buf),
            },
            offset: text_start,
        });
    };

    while cursor < dungeon.len() {
        let b = dungeon[cursor];

        if b <= MAX_OP_BYTE {
            // Flush any pending SJIS run before emitting the op token.
            flush_text(&mut text_buf, text_start, &mut tokens);

            let op_byte = b;
            let op_off = cursor as u32;
            let arity = op_arity(op_byte) as usize;
            let needed = 1 + arity;
            if cursor + needed > dungeon.len() {
                // Not enough bytes for op + params: bail with truncation.
                let avail = (dungeon.len() - cursor).min(needed);
                let chunk = dungeon[cursor..cursor + avail].to_vec();
                raw.extend_from_slice(&chunk);
                let (params_buf, params_len) = pack_params(&chunk[1..]);
                tokens.push(Token {
                    kind: TokenKind::Op {
                        byte: op_byte,
                        params: params_buf,
                        params_len,
                    },
                    offset: op_off,
                });
                cursor += avail;
                truncated = true;
                break;
            }
            let (params_buf, params_len) = pack_params(&dungeon[cursor + 1..cursor + needed]);
            raw.extend_from_slice(&dungeon[cursor..cursor + needed]);
            tokens.push(Token {
                kind: TokenKind::Op {
                    byte: op_byte,
                    params: params_buf,
                    params_len,
                },
                offset: op_off,
            });
            cursor += needed;

            if op_is_terminator(op_byte) {
                return Ok((tokens, raw, false));
            }
        } else if b >= 0x80 {
            // SJIS lead byte. Reference reads two bytes blindly.
            if text_buf.is_empty() {
                text_start = cursor as u32;
            }
            if cursor + 2 > dungeon.len() {
                // Truncated trailing lead byte.
                text_buf.push(b);
                raw.push(b);
                cursor += 1;
                flush_text(&mut text_buf, text_start, &mut tokens);
                truncated = true;
                break;
            }
            text_buf.push(b);
            text_buf.push(dungeon[cursor + 1]);
            raw.push(b);
            raw.push(dungeon[cursor + 1]);
            cursor += 2;
        } else {
            // 0x33..=0x7F — neither a known op nor an SJIS lead byte. Emit
            // an unknown-byte token and keep going so the dumper can show
            // exactly where the anomaly is.
            flush_text(&mut text_buf, text_start, &mut tokens);
            tokens.push(Token {
                kind: TokenKind::UnknownByte { byte: b },
                offset: cursor as u32,
            });
            raw.push(b);
            cursor += 1;
        }
    }

    // Flush any tail text run if we exited because of EOF.
    flush_text(&mut text_buf, text_start, &mut tokens);
    if cursor >= dungeon.len() && !raw.is_empty() {
        truncated = true;
    }
    Ok((tokens, raw, truncated))
}

/// Parse one region into its entries.
pub fn parse_region(dungeon: &[u8], meta: &'static RegionMeta) -> Result<Region> {
    let table = read_pointer_table(dungeon, meta.pointer_table_offset, meta.count)?;

    // Group indexes by pointer value, then iterate in ascending pointer
    // order — same as the reference's `std::map<int, vector<int>>`.
    let mut grouped: Vec<(u16, Vec<u16>)> = Vec::new();
    for (idx, ptr) in table {
        match grouped.binary_search_by_key(&ptr, |(p, _)| *p) {
            Ok(pos) => grouped[pos].1.push(idx),
            Err(pos) => grouped.insert(pos, (ptr, vec![idx])),
        }
    }

    let mut entries = Vec::with_capacity(grouped.len());
    for (order, (ptr, indexes)) in grouped.into_iter().enumerate() {
        let abs = meta.resolve(ptr);
        let (tokens, raw, truncated) = parse_entry(dungeon, abs)?;
        entries.push(Entry {
            order: order as u32,
            indexes,
            ptr_value: ptr,
            absolute_offset: abs,
            raw,
            tokens,
            truncated,
        });
    }

    Ok(Region { meta, entries })
}

/// Convenience: parse all 22 regions from one in-memory dungeon binary.
pub fn parse_all(dungeon: &[u8]) -> Result<Vec<Region>> {
    REGIONS.iter().map(|r| parse_region(dungeon, r)).collect()
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
