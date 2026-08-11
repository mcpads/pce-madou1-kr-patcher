//! Deterministic BPS patch generation and verified application.
//!
//! The generator emits SourceRead and TargetRead actions only. The decoder
//! accepts all four BPS action types so the verifier can also validate patches
//! produced by other conforming implementations.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

const BPS_MAGIC: &[u8; 4] = b"BPS1";

fn vli_encode(buf: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            buf.push(0x80 | byte);
            break;
        }
        buf.push(byte);
        value -= 1;
    }
}

fn vli_decode(data: &[u8]) -> Result<(u64, usize)> {
    let mut result = 0u64;
    let mut shift = 1u64;
    for (index, &byte) in data.iter().enumerate() {
        result = result
            .checked_add(
                u64::from(byte & 0x7F)
                    .checked_mul(shift)
                    .ok_or_else(|| anyhow::anyhow!("BPS VLI multiplication overflow"))?,
            )
            .ok_or_else(|| anyhow::anyhow!("BPS VLI addition overflow"))?;
        if byte & 0x80 != 0 {
            return Ok((result, index + 1));
        }
        shift = shift
            .checked_mul(128)
            .ok_or_else(|| anyhow::anyhow!("BPS VLI shift overflow"))?;
        result = result
            .checked_add(shift)
            .ok_or_else(|| anyhow::anyhow!("BPS VLI addition overflow"))?;
    }
    bail!("unexpected end of BPS VLI data")
}

#[derive(Debug)]
enum Action {
    SourceRead(usize),
    TargetRead(Vec<u8>),
}

fn generate_actions(source: &[u8], target: &[u8]) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut position = 0usize;

    while position < target.len() {
        if position < source.len() && source[position] == target[position] {
            let start = position;
            while position < target.len()
                && position < source.len()
                && source[position] == target[position]
            {
                position += 1;
            }
            actions.push(Action::SourceRead(position - start));
        } else {
            let start = position;
            while position < target.len()
                && (position >= source.len() || source[position] != target[position])
            {
                position += 1;
            }
            actions.push(Action::TargetRead(target[start..position].to_vec()));
        }
    }

    actions
}

fn encode_action(patch: &mut Vec<u8>, action: &Action) {
    match action {
        Action::SourceRead(length) => vli_encode(patch, (*length as u64 - 1) << 2),
        Action::TargetRead(bytes) => {
            vli_encode(patch, ((bytes.len() as u64 - 1) << 2) | 1);
            patch.extend_from_slice(bytes);
        }
    }
}

pub fn generate_bps(source: &[u8], target: &[u8]) -> Vec<u8> {
    let mut patch = Vec::new();
    patch.extend_from_slice(BPS_MAGIC);
    vli_encode(&mut patch, source.len() as u64);
    vli_encode(&mut patch, target.len() as u64);
    vli_encode(&mut patch, 0);

    for action in generate_actions(source, target) {
        encode_action(&mut patch, &action);
    }

    patch.extend_from_slice(&crc32fast::hash(source).to_le_bytes());
    patch.extend_from_slice(&crc32fast::hash(target).to_le_bytes());
    let patch_crc32 = crc32fast::hash(&patch);
    patch.extend_from_slice(&patch_crc32.to_le_bytes());
    patch
}

pub fn create_verified_bps(source: &[u8], target: &[u8]) -> Result<Vec<u8>> {
    let patch = generate_bps(source, target);
    let applied = apply_bps(source, &patch)?;
    ensure!(
        applied == target,
        "BPS self-check failed: applied output differs from target"
    );
    Ok(patch)
}

pub fn write_verified_bps(source: &[u8], target: &[u8], output: &Path) -> Result<usize> {
    let patch = create_verified_bps(source, target)?;
    write_patch(&patch, output)?;
    Ok(patch.len())
}

pub fn write_patch(patch: &[u8], output: &Path) -> Result<()> {
    if let Some(parent) = output.parent().filter(|path| !path.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create BPS output directory: {}", parent.display()))?;
    }
    std::fs::write(output, patch).with_context(|| format!("write BPS patch: {}", output.display()))
}

pub fn apply_bps(source: &[u8], patch: &[u8]) -> Result<Vec<u8>> {
    ensure!(patch.len() >= 19, "BPS patch too small");
    ensure!(&patch[..4] == BPS_MAGIC, "not a BPS patch");

    let patch_body = &patch[..patch.len() - 4];
    let stored_patch_crc32 = u32::from_le_bytes(patch[patch.len() - 4..].try_into()?);
    let actual_patch_crc32 = crc32fast::hash(patch_body);
    ensure!(
        stored_patch_crc32 == actual_patch_crc32,
        "BPS patch CRC mismatch: stored {stored_patch_crc32:08X}, actual {actual_patch_crc32:08X}"
    );

    let footer_start = patch.len() - 12;
    let mut position = 4usize;
    let (source_size, consumed) = vli_decode(&patch[position..footer_start])?;
    position += consumed;
    let (target_size, consumed) = vli_decode(&patch[position..footer_start])?;
    position += consumed;
    let (metadata_size, consumed) = vli_decode(&patch[position..footer_start])?;
    position += consumed;

    let metadata_size = usize::try_from(metadata_size).context("BPS metadata size overflow")?;
    position = position
        .checked_add(metadata_size)
        .filter(|&end| end <= footer_start)
        .ok_or_else(|| anyhow::anyhow!("BPS metadata exceeds patch body"))?;

    ensure!(
        source.len() as u64 == source_size,
        "BPS source size mismatch: expected {source_size}, actual {}",
        source.len()
    );
    let stored_source_crc32 = u32::from_le_bytes(patch[footer_start..footer_start + 4].try_into()?);
    let actual_source_crc32 = crc32fast::hash(source);
    ensure!(
        stored_source_crc32 == actual_source_crc32,
        "BPS source CRC mismatch: expected {stored_source_crc32:08X}, actual {actual_source_crc32:08X}"
    );

    let target_size = usize::try_from(target_size).context("BPS target size overflow")?;
    let mut target = vec![0u8; target_size];
    let mut output_offset = 0usize;
    let mut source_relative_offset = 0i64;
    let mut target_relative_offset = 0i64;

    while position < footer_start {
        let (action_data, consumed) = vli_decode(&patch[position..footer_start])?;
        position += consumed;
        let action = action_data & 3;
        let length =
            usize::try_from((action_data >> 2) + 1).context("BPS action length overflow")?;

        match action {
            0 => {
                let source_end = output_offset
                    .checked_add(length)
                    .filter(|&end| end <= source.len())
                    .ok_or_else(|| anyhow::anyhow!("BPS SourceRead exceeds source"))?;
                let target_end = output_offset
                    .checked_add(length)
                    .filter(|&end| end <= target.len())
                    .ok_or_else(|| anyhow::anyhow!("BPS SourceRead exceeds target"))?;
                target[output_offset..target_end]
                    .copy_from_slice(&source[output_offset..source_end]);
                output_offset = target_end;
            }
            1 => {
                let patch_end = position
                    .checked_add(length)
                    .filter(|&end| end <= footer_start)
                    .ok_or_else(|| anyhow::anyhow!("BPS TargetRead exceeds patch"))?;
                let target_end = output_offset
                    .checked_add(length)
                    .filter(|&end| end <= target.len())
                    .ok_or_else(|| anyhow::anyhow!("BPS TargetRead exceeds target"))?;
                target[output_offset..target_end].copy_from_slice(&patch[position..patch_end]);
                position = patch_end;
                output_offset = target_end;
            }
            2 => {
                let (offset_data, consumed) = vli_decode(&patch[position..footer_start])?;
                position += consumed;
                source_relative_offset =
                    update_relative_offset(source_relative_offset, offset_data)?;
                copy_relative(
                    source,
                    &mut target,
                    &mut output_offset,
                    &mut source_relative_offset,
                    length,
                    "SourceCopy",
                )?;
            }
            3 => {
                let (offset_data, consumed) = vli_decode(&patch[position..footer_start])?;
                position += consumed;
                target_relative_offset =
                    update_relative_offset(target_relative_offset, offset_data)?;
                for _ in 0..length {
                    ensure!(
                        target_relative_offset >= 0
                            && (target_relative_offset as usize) < output_offset,
                        "BPS TargetCopy exceeds produced target"
                    );
                    ensure!(
                        output_offset < target.len(),
                        "BPS TargetCopy exceeds target"
                    );
                    target[output_offset] = target[target_relative_offset as usize];
                    output_offset += 1;
                    target_relative_offset = target_relative_offset
                        .checked_add(1)
                        .ok_or_else(|| anyhow::anyhow!("BPS TargetCopy offset overflow"))?;
                }
            }
            _ => unreachable!(),
        }
    }

    ensure!(
        output_offset == target.len(),
        "BPS output size mismatch: wrote {output_offset}, expected {}",
        target.len()
    );
    let stored_target_crc32 =
        u32::from_le_bytes(patch[footer_start + 4..footer_start + 8].try_into()?);
    let actual_target_crc32 = crc32fast::hash(&target);
    ensure!(
        stored_target_crc32 == actual_target_crc32,
        "BPS target CRC mismatch: expected {stored_target_crc32:08X}, actual {actual_target_crc32:08X}"
    );
    Ok(target)
}

fn update_relative_offset(current: i64, encoded: u64) -> Result<i64> {
    let magnitude = i64::try_from(encoded >> 1).context("BPS relative offset overflow")?;
    if encoded & 1 == 0 {
        current
            .checked_add(magnitude)
            .ok_or_else(|| anyhow::anyhow!("BPS relative offset overflow"))
    } else {
        current
            .checked_sub(magnitude)
            .ok_or_else(|| anyhow::anyhow!("BPS relative offset overflow"))
    }
}

fn copy_relative(
    source: &[u8],
    target: &mut [u8],
    output_offset: &mut usize,
    relative_offset: &mut i64,
    length: usize,
    action_name: &str,
) -> Result<()> {
    for _ in 0..length {
        ensure!(
            *relative_offset >= 0 && (*relative_offset as usize) < source.len(),
            "BPS {action_name} exceeds source"
        );
        ensure!(
            *output_offset < target.len(),
            "BPS {action_name} exceeds target"
        );
        target[*output_offset] = source[*relative_offset as usize];
        *output_offset += 1;
        *relative_offset = relative_offset
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("BPS {action_name} offset overflow"))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "bps_tests.rs"]
mod tests;
