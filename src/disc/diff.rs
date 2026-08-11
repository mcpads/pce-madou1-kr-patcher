//! Sector-by-sector diff between two MODE1/2352 BIN files.
//!
//! Compares the full 2352 bytes of every sector and classifies each
//! changed sector by which sub-region of the sector layout was touched
//! (sync / header / user / EDC / reserved / ECC). The optional
//! [`diff_with_catalog`] entry point also annotates each changed sector
//! with the [`crate::disc::catalog::BASE_FILES`] entry it falls in (after
//! pregap correction).
//!
//! Used by `cargo run -- rom-diff` to verify Korean-patch builds against
//! the original Track 02 BIN.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use super::catalog::BASE_FILES;
use super::sector::{ECC_OFFSET, EDC_OFFSET, HEADER_OFFSET, SECTOR_SIZE, USER_DATA_OFFSET};

/// Byte boundary `[2068..2076]` — eight reserved bytes between EDC and ECC.
const RESERVED_OFFSET: usize = EDC_OFFSET + 4;

/// Aggregated diff between two MODE1/2352 BIN files.
#[derive(Debug, Clone, Serialize)]
pub struct DiscDiff {
    pub a_path: PathBuf,
    pub b_path: PathBuf,
    pub a_size: u64,
    pub b_size: u64,
    pub a_sector_count: u32,
    pub b_sector_count: u32,
    /// Pregap (in sectors) used to translate file LBA → logical LBA when
    /// performing catalog look-ups. `0` for raw file-LBA reporting.
    pub pregap_sectors: u32,
    pub changed_sectors: Vec<SectorChange>,
    /// Sectors where bytes match across both files within the overlap.
    pub identical_sector_count: u32,
}

/// One sector that differs between A and B.
#[derive(Debug, Clone, Serialize)]
pub struct SectorChange {
    /// File LBA — sector index from the start of the BIN file.
    pub lba: u32,
    /// Which zone of the 2352-byte sector layout was touched.
    pub mismatch_zone: MismatchZone,
    /// How many of the 2352 bytes differ.
    pub byte_diff_count: u16,
    /// `BASE_FILES` entry the (logical) LBA falls in. `None` if outside
    /// the catalog or if the diff request did not request catalog lookup.
    pub base_label: Option<String>,
}

/// Which sub-region of a MODE1/2352 sector contains the byte differences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum MismatchZone {
    /// `[0..12]` — sync pattern. Should never change in a healthy patch.
    Sync,
    /// `[12..16]` — MSF header + mode byte.
    Header,
    /// `[16..2064]` — 2048 bytes of user data.
    UserData,
    /// `[2064..2068]` — 4-byte EDC (CRC-32).
    Edc,
    /// `[2068..2076]` — 8 reserved bytes.
    Reserved,
    /// `[2076..2352]` — 276-byte Reed-Solomon ECC P/Q parities.
    Ecc,
    /// Differences span more than one of the above zones.
    Multiple,
}

impl MismatchZone {
    pub fn as_str(self) -> &'static str {
        match self {
            MismatchZone::Sync => "sync",
            MismatchZone::Header => "header",
            MismatchZone::UserData => "user",
            MismatchZone::Edc => "edc",
            MismatchZone::Reserved => "reserved",
            MismatchZone::Ecc => "ecc",
            MismatchZone::Multiple => "multiple",
        }
    }
}

/// Compare two BIN files. `pregap_sectors = 0` treats file LBAs as logical.
///
/// The result reports raw file LBAs in [`SectorChange::lba`] and never
/// fills in [`SectorChange::base_label`].
pub fn diff_files(a_path: &Path, b_path: &Path, pregap_sectors: u32) -> Result<DiscDiff> {
    diff_inner(a_path, b_path, pregap_sectors, false)
}

/// Same as [`diff_files`] but also fills in [`SectorChange::base_label`]
/// from [`BASE_FILES`], using `pregap_sectors` to convert file LBA to the
/// game-relative logical LBA used by the catalog.
pub fn diff_with_catalog(a_path: &Path, b_path: &Path, pregap_sectors: u32) -> Result<DiscDiff> {
    diff_inner(a_path, b_path, pregap_sectors, true)
}

fn diff_inner(
    a_path: &Path,
    b_path: &Path,
    pregap_sectors: u32,
    with_catalog: bool,
) -> Result<DiscDiff> {
    let a = fs::read(a_path).with_context(|| format!("read: {}", a_path.display()))?;
    let b = fs::read(b_path).with_context(|| format!("read: {}", b_path.display()))?;
    diff_buffers(a_path, &a, b_path, &b, pregap_sectors, with_catalog)
}

/// Lower-level entry point for tests — diff already-loaded buffers.
pub fn diff_buffers(
    a_path: &Path,
    a: &[u8],
    b_path: &Path,
    b: &[u8],
    pregap_sectors: u32,
    with_catalog: bool,
) -> Result<DiscDiff> {
    if !a.len().is_multiple_of(SECTOR_SIZE) {
        bail!(
            "{} length {} is not a multiple of sector size {}",
            a_path.display(),
            a.len(),
            SECTOR_SIZE
        );
    }
    if !b.len().is_multiple_of(SECTOR_SIZE) {
        bail!(
            "{} length {} is not a multiple of sector size {}",
            b_path.display(),
            b.len(),
            SECTOR_SIZE
        );
    }

    let a_sectors = (a.len() / SECTOR_SIZE) as u32;
    let b_sectors = (b.len() / SECTOR_SIZE) as u32;
    let overlap = a_sectors.min(b_sectors);

    let mut changed_sectors: Vec<SectorChange> = Vec::new();
    let mut identical_sector_count = 0u32;

    for lba in 0..overlap {
        let off = lba as usize * SECTOR_SIZE;
        let sa = &a[off..off + SECTOR_SIZE];
        let sb = &b[off..off + SECTOR_SIZE];
        if sa == sb {
            identical_sector_count += 1;
            continue;
        }
        let (zone, count) = classify_zone(sa, sb);
        let base_label = if with_catalog {
            base_label_for_logical_lba(lba.saturating_sub(pregap_sectors))
        } else {
            None
        };
        changed_sectors.push(SectorChange {
            lba,
            mismatch_zone: zone,
            byte_diff_count: count,
            base_label,
        });
    }

    // Sectors past the shorter file count as "changed" for reporting,
    // even though there is no byte-diff per se. We surface the size
    // mismatch via the top-level a_size / b_size fields and skip these
    // tail sectors from changed_sectors so per-sector zones stay clean.

    Ok(DiscDiff {
        a_path: a_path.to_path_buf(),
        b_path: b_path.to_path_buf(),
        a_size: a.len() as u64,
        b_size: b.len() as u64,
        a_sector_count: a_sectors,
        b_sector_count: b_sectors,
        pregap_sectors,
        changed_sectors,
        identical_sector_count,
    })
}

/// Look up `logical_lba` against `BASE_FILES`. Returns the matching
/// filename if the LBA lies within an entry's `[lba .. lba + sectors)`
/// half-open range.
pub fn base_label_for_logical_lba(logical_lba: u32) -> Option<String> {
    for entry in BASE_FILES {
        let start = entry.lba;
        let end = entry.lba.checked_add(entry.sectors)?;
        if logical_lba >= start && logical_lba < end {
            return Some(entry.name.to_string());
        }
    }
    None
}

/// Classify the byte differences between two 2352-byte sector buffers.
///
/// Returns `(zone, total_byte_diff_count)`. `byte_diff_count` is capped
/// at `u16::MAX` (sector size 2352 fits comfortably in `u16`).
fn classify_zone(a: &[u8], b: &[u8]) -> (MismatchZone, u16) {
    debug_assert_eq!(a.len(), SECTOR_SIZE);
    debug_assert_eq!(b.len(), SECTOR_SIZE);

    let mut zones_seen: u8 = 0;
    let mut last_zone = MismatchZone::Sync;
    let mut byte_diffs: u16 = 0;

    for i in 0..SECTOR_SIZE {
        if a[i] == b[i] {
            continue;
        }
        byte_diffs = byte_diffs.saturating_add(1);
        let zone = zone_of_byte(i);
        let bit = zone_bit(zone);
        if zones_seen & bit == 0 {
            zones_seen |= bit;
        }
        last_zone = zone;
    }

    let zone = if zones_seen.count_ones() <= 1 {
        // Either zero (shouldn't happen — caller checks `sa == sb`) or one
        // distinct zone touched.
        last_zone
    } else {
        MismatchZone::Multiple
    };
    (zone, byte_diffs)
}

fn zone_of_byte(off: usize) -> MismatchZone {
    if off < HEADER_OFFSET {
        MismatchZone::Sync
    } else if off < USER_DATA_OFFSET {
        MismatchZone::Header
    } else if off < EDC_OFFSET {
        MismatchZone::UserData
    } else if off < RESERVED_OFFSET {
        MismatchZone::Edc
    } else if off < ECC_OFFSET {
        MismatchZone::Reserved
    } else {
        MismatchZone::Ecc
    }
}

fn zone_bit(zone: MismatchZone) -> u8 {
    match zone {
        MismatchZone::Sync => 1 << 0,
        MismatchZone::Header => 1 << 1,
        MismatchZone::UserData => 1 << 2,
        MismatchZone::Edc => 1 << 3,
        MismatchZone::Reserved => 1 << 4,
        MismatchZone::Ecc => 1 << 5,
        // `Multiple` is the result of OR-ing several zones; never used
        // as an input to this map. Encode as 0 so it does not contribute
        // a new bit (safe because we never check zones_seen for it).
        MismatchZone::Multiple => 0,
    }
}

/// Convenience aggregate counts grouped by zone, useful for text summaries.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ZoneSummary {
    pub user_data_only: u32,
    pub edc_or_ecc_only: u32,
    pub sync_changed: u32,
    pub header_changed: u32,
    pub multiple: u32,
    pub other: u32,
}

impl DiscDiff {
    /// Group changed sectors by mismatch zone for summary printing.
    pub fn zone_summary(&self) -> ZoneSummary {
        let mut s = ZoneSummary::default();
        for c in &self.changed_sectors {
            match c.mismatch_zone {
                MismatchZone::UserData => s.user_data_only += 1,
                MismatchZone::Edc | MismatchZone::Ecc | MismatchZone::Reserved => {
                    s.edc_or_ecc_only += 1
                }
                MismatchZone::Sync => s.sync_changed += 1,
                MismatchZone::Header => s.header_changed += 1,
                MismatchZone::Multiple => s.multiple += 1,
            }
        }
        // `other` reserved for future zones; left at 0 today.
        let _ = &s.other;
        s
    }

    /// Group changed-sector counts by `base_label`. Sectors with `None`
    /// label are bucketed under `"<unmapped>"`.
    pub fn by_base_label(&self) -> Vec<(String, u32)> {
        use std::collections::BTreeMap;
        let mut buckets: BTreeMap<String, u32> = BTreeMap::new();
        for c in &self.changed_sectors {
            let key = c
                .base_label
                .clone()
                .unwrap_or_else(|| "<unmapped>".to_string());
            *buckets.entry(key).or_default() += 1;
        }
        buckets.into_iter().collect()
    }
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
