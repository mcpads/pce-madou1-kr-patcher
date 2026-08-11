//! Generic binary patcher for `dungeon_12B1.bin` (and any other base-file
//! image) plus a free-space scanner.
//!
//! The Korean PoC needs to drop ~50 byte of ASM + glyph data into bank
//! 0x0B (logical $6000–$7FFF) of the dungeon image and overwrite the
//! `JSR $E060` at `$69CA` with a `JSR ourHook`. Both operations are
//! "write a byte slice at a known file offset", so they share one
//! [`BinaryPatch`] type and one [`apply_patches`] entry point.
//!
//! The scanner [`find_free_space`] looks for a contiguous run of a
//! single padding byte (typically 0x00 or 0xFF) inside a bank window.
//! Bank 0x0B in the JP base has a 430-byte run of `0xFF` at file offset
//! `0x17E52..=0x17FFF` (the same region the English patch
//! `unbackground`s), which is more than enough for the 49-byte hook.

use anyhow::{Result, anyhow};

/// One byte-slice patch to apply at a known file offset of a base
/// binary. The `label` is purely diagnostic — it shows up in conflict
/// errors when two patches collide on the same byte.
#[derive(Debug, Clone)]
pub struct BinaryPatch {
    pub label: String,
    pub file_offset: u32,
    pub bytes: Vec<u8>,
    expected: Option<Vec<u8>>,
}

impl BinaryPatch {
    /// Convenience constructor.
    pub fn new(label: impl Into<String>, file_offset: u32, bytes: Vec<u8>) -> Self {
        Self {
            label: label.into(),
            file_offset,
            bytes,
            expected: None,
        }
    }

    /// Construct an in-place replacement whose source bytes are part of the
    /// supported-revision contract.  [`apply_patches`] validates every such
    /// expectation against the immutable input before applying any write.
    pub fn replace(
        label: impl Into<String>,
        file_offset: u32,
        expected: Vec<u8>,
        bytes: Vec<u8>,
    ) -> Self {
        Self {
            label: label.into(),
            file_offset,
            bytes,
            expected: Some(expected),
        }
    }

    pub fn expected(&self) -> Option<&[u8]> {
        self.expected.as_deref()
    }

    /// Half-open file-offset range `[start, end)`.
    pub fn range(&self) -> (u32, u32) {
        (self.file_offset, self.file_offset + self.bytes.len() as u32)
    }
}

/// Apply every patch in `patches` to `base`, in input order. Two patches that
/// share at least one byte must agree on every overlapping byte AND share the
/// same `label`. Expected source bytes, bounds, and pairwise conflicts are all
/// checked before the first mutation, so any validation failure leaves `base`
/// unchanged.
///
/// Patches that fall fully or partly outside `base` are also rejected.
pub fn apply_patches(base: &mut [u8], patches: &[BinaryPatch]) -> Result<()> {
    // Pre-flight: every patch must fit in `base`.
    for p in patches {
        let (_s, e) = p.range();
        if (e as usize) > base.len() {
            return Err(anyhow!(
                "patch '{}' at file_offset 0x{:X} ({} bytes) runs past base ({} bytes)",
                p.label,
                p.file_offset,
                p.bytes.len(),
                base.len()
            ));
        }
        if p.bytes.is_empty() {
            return Err(anyhow!("patch '{}' has zero bytes", p.label));
        }
        if let Some(expected) = &p.expected {
            if expected.len() != p.bytes.len() {
                return Err(anyhow!(
                    "patch '{}' expected {} source bytes but writes {} bytes",
                    p.label,
                    expected.len(),
                    p.bytes.len()
                ));
            }
            let start = p.file_offset as usize;
            let found = &base[start..start + expected.len()];
            if found != expected {
                return Err(anyhow!(
                    "patch '{}' source mismatch at file_offset 0x{:X}: expected {}, found {}",
                    p.label,
                    p.file_offset,
                    bytes_hex(expected),
                    bytes_hex(found)
                ));
            }
        }
    }

    // Pairwise-conflict check. Patches that overlap must (a) share the
    // same label AND (b) agree byte-for-byte on the overlapping window.
    // Different labels overlapping is always a conflict.
    for (i, a) in patches.iter().enumerate() {
        let (a_s, a_e) = a.range();
        for b in &patches[i + 1..] {
            let (b_s, b_e) = b.range();
            let overlap_start = a_s.max(b_s);
            let overlap_end = a_e.min(b_e);
            if overlap_start < overlap_end {
                if a.label != b.label {
                    return Err(anyhow!(
                        "patch '{}' (0x{:X}..0x{:X}) collides with '{}' (0x{:X}..0x{:X})",
                        a.label,
                        a_s,
                        a_e,
                        b.label,
                        b_s,
                        b_e
                    ));
                }
                // Same label — bytes must agree on the overlap.
                let a_off = (overlap_start - a_s) as usize;
                let b_off = (overlap_start - b_s) as usize;
                let len = (overlap_end - overlap_start) as usize;
                if a.bytes[a_off..a_off + len] != b.bytes[b_off..b_off + len] {
                    return Err(anyhow!(
                        "patch '{}' overlaps itself with mismatched bytes at 0x{:X}",
                        a.label,
                        overlap_start
                    ));
                }
            }
        }
    }

    // Apply.
    for p in patches {
        let off = p.file_offset as usize;
        base[off..off + p.bytes.len()].copy_from_slice(&p.bytes);
    }
    Ok(())
}

fn bytes_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Search a `[bank_start, bank_start + bank_size)` window inside `base`
/// for the first contiguous run of `pad_byte` of length `>= min_bytes`.
/// Returns the file offset of the first byte of the run, or `None` if
/// no such run exists.
///
/// The window is clamped to `base` — if `bank_start + bank_size` runs
/// past `base.len()`, the scan stops at the end of `base`.
pub fn find_free_space(
    base: &[u8],
    bank_start: u32,
    bank_size: u32,
    min_bytes: u32,
    pad_byte: u8,
) -> Option<u32> {
    let start = bank_start as usize;
    let end = ((bank_start + bank_size) as usize).min(base.len());
    if start >= end {
        return None;
    }
    let mut run_start: Option<usize> = None;
    let mut i = start;
    while i < end {
        if base[i] == pad_byte {
            if run_start.is_none() {
                run_start = Some(i);
            }
            if let Some(rs) = run_start
                && (i - rs + 1) as u32 >= min_bytes
            {
                return Some(rs as u32);
            }
        } else {
            run_start = None;
        }
        i += 1;
    }
    None
}

#[cfg(test)]
#[path = "asm_patch_tests.rs"]
mod tests;
