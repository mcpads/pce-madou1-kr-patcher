//! Fixed-region ending-credits replacement for `intro_21.bin`.
//!
//! The original credits reader already understands ASCII, carriage-return
//! line breaks, colour commands, and an end marker. Keeping the replacement
//! inside the original 904-byte slot avoids the English patch's relocated
//! loader and gives the build a small, exact expected-write contract.

use std::path::Path;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use super::asm_patch::BinaryPatch;

pub const CREDITS_FILE_OFFSET: u32 = 0x18000;
pub const CREDITS_CAPACITY: usize = 904;
pub const ORIGINAL_CREDITS_SHA256: &str =
    "c66a181cf2a24c6a95571049377a447f743afb0ccd078ce5fa18ed57fe0f2b83";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditsPatchResult {
    pub source_bytes: usize,
    pub capacity: usize,
}

/// Compile the source-controlled, line-oriented credits format.
///
/// - ordinary ASCII text: bytes followed by `0x0D`
/// - blank line: `0x0D`
/// - `@color XX`: `0x1B XX`
/// - `@end`: `0x1A`
/// - `# ...`: comment
pub fn compile_credits(source: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut ended = false;

    for (line_index, raw_line) in source.lines().enumerate() {
        let line_number = line_index + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.trim_start().starts_with('#') {
            continue;
        }
        if ended {
            if !line.trim().is_empty() {
                bail!("credits line {line_number}: content after @end");
            }
            continue;
        }
        if line == "@end" {
            out.push(0x1A);
            ended = true;
            continue;
        }
        if let Some(value) = line.strip_prefix("@color ") {
            if value.len() != 2 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                bail!("credits line {line_number}: @color expects exactly two hex digits");
            }
            let value = u8::from_str_radix(value, 16)
                .with_context(|| format!("credits line {line_number}: invalid colour"))?;
            out.extend_from_slice(&[0x1B, value]);
            continue;
        }
        if line.starts_with('@') {
            bail!("credits line {line_number}: unknown directive {line:?}");
        }
        if !line
            .bytes()
            .all(|byte| byte == b' ' || (0x21..=0x7E).contains(&byte))
        {
            bail!("credits line {line_number}: text must be printable ASCII");
        }
        out.extend_from_slice(line.as_bytes());
        out.push(0x0D);
    }

    if !ended {
        bail!("credits source is missing @end");
    }
    if out.len() > CREDITS_CAPACITY {
        bail!(
            "compiled credits are {} bytes; original slot capacity is {} bytes",
            out.len(),
            CREDITS_CAPACITY
        );
    }
    Ok(out)
}

pub fn plan_credits_patch(
    intro: &[u8],
    source_path: &Path,
) -> Result<(BinaryPatch, CreditsPatchResult)> {
    let start = CREDITS_FILE_OFFSET as usize;
    let end = start + CREDITS_CAPACITY;
    if intro.len() < end {
        bail!(
            "intro image is {} bytes; credits slot ends at {end:#x}",
            intro.len()
        );
    }
    let expected = intro[start..end].to_vec();
    let found_hash = hex_sha256(&expected);
    if found_hash != ORIGINAL_CREDITS_SHA256 {
        bail!(
            "unsupported original credits span: expected SHA-256 {ORIGINAL_CREDITS_SHA256}, found {found_hash}"
        );
    }

    let source = std::fs::read_to_string(source_path)
        .with_context(|| format!("read credits source: {}", source_path.display()))?;
    let compiled = compile_credits(&source)
        .with_context(|| format!("compile credits source: {}", source_path.display()))?;
    let source_bytes = compiled.len();
    let mut replacement = expected.clone();
    replacement[..source_bytes].copy_from_slice(&compiled);

    Ok((
        BinaryPatch::replace(
            "credits:romanized_original_staff",
            CREDITS_FILE_OFFSET,
            expected,
            replacement,
        ),
        CreditsPatchResult {
            source_bytes,
            capacity: CREDITS_CAPACITY,
        },
    ))
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
#[path = "credits_patch_tests.rs"]
mod tests;
