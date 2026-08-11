//! [`TrackedDisc`]: a write-tracking wrapper over a MODE1/2352 BIN file.
//!
//! The full BIN is loaded into memory and any writes carry a human-readable
//! `label` describing which pipeline stage produced them (e.g. `"font"`,
//! `"region:0"`, `"loading_screen"`).  Two stages writing the same sector with
//! different labels triggers an immediate [`TrackError::Conflict`]; rewriting
//! with the *same* label is idempotent and silently allowed.
//!
//! This module covers tracking only — it does **not** recompute EDC/ECC.
//! Sync/header/EDC/ECC bytes are preserved as-is for `write_user_data`; a
//! separate EDC/ECC module will repair them in a later pass.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use thiserror::Error;

use super::sector::{SECTOR_SIZE, USER_DATA_OFFSET, USER_DATA_SIZE};

/// Inclusive sector LBA range `[start..=end]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SectorRange {
    pub start: u32,
    pub end: u32,
}

impl SectorRange {
    pub fn single(lba: u32) -> Self {
        Self {
            start: lba,
            end: lba,
        }
    }

    /// `SectorRange` 는 닫힌 구간 `[start, end]` 라 항상 길이 ≥ 1.
    /// `is_empty()` 는 의미상 항상 false 가 되어 오해를 부르므로 추가하지 않는다.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u32 {
        self.end - self.start + 1
    }

    pub fn contains(&self, lba: u32) -> bool {
        self.start <= lba && lba <= self.end
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TrackError {
    #[error("sector LBA {lba} already labeled '{prev}'; tried to write '{attempted}'")]
    Conflict {
        lba: u32,
        prev: String,
        attempted: String,
    },
    #[error("sector LBA {lba} out of range (have {count})")]
    OutOfRange { lba: u32, count: u32 },
    #[error("write data size {got} not aligned to sector user-data size 2048")]
    UnalignedSize { got: usize },
}

/// In-memory MODE1/2352 disc image with per-sector label tracking.
pub struct TrackedDisc {
    /// Whole BIN — `sector_count * 2352` bytes.
    raw: Vec<u8>,
    sector_count: u32,
    /// Per-label merged sector ranges, kept in sync on every write.
    label_sectors: BTreeMap<String, Vec<SectorRange>>,
    /// `lba → last write's label`.  Source of truth for conflict detection.
    sector_label: BTreeMap<u32, String>,
}

impl TrackedDisc {
    /// Load a BIN file from disk.  File length must be a multiple of 2352.
    pub fn from_path(path: &Path) -> Result<Self> {
        let raw = fs::read(path).with_context(|| format!("read: {}", path.display()))?;
        Self::from_bytes(raw).with_context(|| format!("parse: {}", path.display()))
    }

    /// Build from an already-loaded BIN buffer.
    pub fn from_bytes(raw: Vec<u8>) -> Result<Self> {
        if !raw.len().is_multiple_of(SECTOR_SIZE) {
            bail!(
                "BIN length {} is not a multiple of sector size {}",
                raw.len(),
                SECTOR_SIZE
            );
        }
        let sector_count = (raw.len() / SECTOR_SIZE) as u32;
        Ok(Self {
            raw,
            sector_count,
            label_sectors: BTreeMap::new(),
            sector_label: BTreeMap::new(),
        })
    }

    /// Construct an all-zero disc of `sector_count` MODE1/2352 sectors.
    /// Useful for unit tests; sync/header/EDC/ECC are *not* synthesized.
    pub fn empty(sector_count: u32) -> Self {
        Self {
            raw: vec![0u8; sector_count as usize * SECTOR_SIZE],
            sector_count,
            label_sectors: BTreeMap::new(),
            sector_label: BTreeMap::new(),
        }
    }

    pub fn sector_count(&self) -> u32 {
        self.sector_count
    }

    /// Borrow the complete MODE1/2352 image, including sector framing.
    pub fn as_bytes(&self) -> &[u8] {
        &self.raw
    }

    /// Borrow the entire 2352-byte sector at `lba`.
    pub fn raw_sector(&self, lba: u32) -> Result<&[u8; SECTOR_SIZE], TrackError> {
        if lba >= self.sector_count {
            return Err(TrackError::OutOfRange {
                lba,
                count: self.sector_count,
            });
        }
        let start = lba as usize * SECTOR_SIZE;
        let slice: &[u8; SECTOR_SIZE] = self.raw[start..start + SECTOR_SIZE]
            .try_into()
            .expect("slice length is SECTOR_SIZE");
        Ok(slice)
    }

    /// Return the 2048-byte user-data region of `lba` (no sync/header check).
    pub fn read_user_data(&self, lba: u32) -> Result<&[u8], TrackError> {
        if lba >= self.sector_count {
            return Err(TrackError::OutOfRange {
                lba,
                count: self.sector_count,
            });
        }
        let start = lba as usize * SECTOR_SIZE + USER_DATA_OFFSET;
        Ok(&self.raw[start..start + USER_DATA_SIZE])
    }

    /// Overwrite the user-data regions of consecutive sectors starting at
    /// `start_lba` with `data`.  `data.len()` must be a non-zero multiple of
    /// 2048.  Sync/header/EDC/ECC are left untouched (EDC/ECC will be invalid
    /// for written sectors until the EDC/ECC pass repairs them).
    ///
    /// Each touched sector is recorded with `label`.  If a sector was already
    /// written with a *different* label this returns [`TrackError::Conflict`]
    /// **before** mutating any bytes, so on conflict the disc is unchanged.
    pub fn write_user_data(
        &mut self,
        start_lba: u32,
        data: &[u8],
        label: &str,
    ) -> Result<(), TrackError> {
        if data.is_empty() || !data.len().is_multiple_of(USER_DATA_SIZE) {
            return Err(TrackError::UnalignedSize { got: data.len() });
        }
        let sectors = (data.len() / USER_DATA_SIZE) as u32;
        let end_lba = start_lba
            .checked_add(sectors)
            .filter(|&e| e <= self.sector_count)
            .ok_or(TrackError::OutOfRange {
                lba: start_lba.saturating_add(sectors).saturating_sub(1),
                count: self.sector_count,
            })?;
        // Conflict pre-check — fail fast without partial writes.
        for lba in start_lba..end_lba {
            if let Some(prev) = self.sector_label.get(&lba)
                && prev != label
            {
                return Err(TrackError::Conflict {
                    lba,
                    prev: prev.clone(),
                    attempted: label.to_string(),
                });
            }
        }

        // Apply data.
        for (i, lba) in (start_lba..end_lba).enumerate() {
            let dst_off = lba as usize * SECTOR_SIZE + USER_DATA_OFFSET;
            let src_off = i * USER_DATA_SIZE;
            self.raw[dst_off..dst_off + USER_DATA_SIZE]
                .copy_from_slice(&data[src_off..src_off + USER_DATA_SIZE]);
        }
        // Update tracking maps.
        for lba in start_lba..end_lba {
            self.record_sector(lba, label);
        }
        Ok(())
    }

    /// Replace all 2352 bytes of a single sector (sync + header + user +
    /// EDC + ECC + reserved).  Conflict rules match `write_user_data`.
    pub fn write_raw_sector(
        &mut self,
        lba: u32,
        raw: &[u8; SECTOR_SIZE],
        label: &str,
    ) -> Result<(), TrackError> {
        if lba >= self.sector_count {
            return Err(TrackError::OutOfRange {
                lba,
                count: self.sector_count,
            });
        }
        if let Some(prev) = self.sector_label.get(&lba)
            && prev != label
        {
            return Err(TrackError::Conflict {
                lba,
                prev: prev.clone(),
                attempted: label.to_string(),
            });
        }
        let dst_off = lba as usize * SECTOR_SIZE;
        self.raw[dst_off..dst_off + SECTOR_SIZE].copy_from_slice(raw);
        self.record_sector(lba, label);
        Ok(())
    }

    /// Per-label merged sector ranges, kept current after every write.
    pub fn changes(&self) -> &BTreeMap<String, Vec<SectorRange>> {
        &self.label_sectors
    }

    /// Total count of distinct sectors that have been written at least once.
    pub fn modified_sector_count(&self) -> u32 {
        self.sector_label.len() as u32
    }

    /// Re-compute EDC + ECC for every sector that has been written through
    /// [`Self::write_user_data`] or [`Self::write_raw_sector`]. Returns the
    /// number of sectors finalized.
    ///
    /// Sectors that were never written are left byte-identical so that an
    /// empty patch round-trips to the original BIN. Sync and header bytes
    /// are not modified — only `[2064..2352]` (EDC + reserved + ECC).
    pub fn finalize_changed_sectors(&mut self) -> u32 {
        use crate::disc::ecc::write_mode1_ecc;
        use crate::disc::edc::write_mode1_edc;

        let lbas: Vec<u32> = self.sector_label.keys().copied().collect();
        let count = lbas.len() as u32;
        for lba in lbas {
            let off = lba as usize * SECTOR_SIZE;
            let sector: &mut [u8; SECTOR_SIZE] = (&mut self.raw[off..off + SECTOR_SIZE])
                .try_into()
                .expect("slice length is SECTOR_SIZE");
            write_mode1_edc(sector);
            write_mode1_ecc(sector);
        }
        count
    }

    /// Persist the whole BIN buffer to disk.  No EDC/ECC recalculation.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).with_context(|| format!("mkdir: {}", parent.display()))?;
        }
        fs::write(path, &self.raw).with_context(|| format!("write: {}", path.display()))?;
        Ok(())
    }

    /// Build a JSON-serializable report of the tracking state.
    pub fn report(&self) -> TrackedDiscReport {
        let labels: Vec<LabelStat> = self
            .label_sectors
            .iter()
            .map(|(label, ranges)| LabelStat {
                label: label.clone(),
                sector_count: ranges.iter().map(|r| r.len()).sum(),
                ranges: ranges.clone(),
            })
            .collect();
        TrackedDiscReport {
            sector_count: self.sector_count,
            modified_sectors: self.modified_sector_count(),
            labels,
            // `write_user_data`/`write_raw_sector` reject conflicts up front,
            // so by construction this is always empty when reached through
            // the public API.
            overlaps: Vec::new(),
        }
    }

    /// Insert/update tracking for a single sector and re-merge that label's
    /// range vector.  Caller is responsible for having checked conflict.
    fn record_sector(&mut self, lba: u32, label: &str) {
        // Idempotent rewrite of the same label is a no-op for tracking.
        if let Some(prev) = self.sector_label.get(&lba) {
            debug_assert_eq!(
                prev, label,
                "conflict check should run before record_sector"
            );
            // Same label, sector already accounted for.
            return;
        }
        self.sector_label.insert(lba, label.to_string());
        let ranges = self.label_sectors.entry(label.to_string()).or_default();
        insert_into_ranges(ranges, lba);
    }
}

/// Insert `lba` into a sorted, non-overlapping vector of inclusive ranges,
/// merging with adjacent ranges where possible.
fn insert_into_ranges(ranges: &mut Vec<SectorRange>, lba: u32) {
    // Binary search by `start`.  The candidate range is the one whose `start`
    // is `<= lba`; ranges that start after `lba` are checked for adjacency too.
    let pos = ranges.partition_point(|r| r.start <= lba);
    // `pos` is the first index whose `start > lba` (or ranges.len()).
    // The range *before* it is the only one that could already contain `lba`.
    if pos > 0 {
        let prev = &ranges[pos - 1];
        if prev.contains(lba) {
            return; // already covered (shouldn't happen via record_sector but cheap to guard)
        }
    }

    // Try to extend the range immediately to the left (if its end + 1 == lba).
    let extend_left = pos > 0 && ranges[pos - 1].end + 1 == lba;
    // Try to extend the range immediately to the right (if its start == lba + 1).
    let extend_right = pos < ranges.len() && ranges[pos].start == lba + 1;

    match (extend_left, extend_right) {
        (true, true) => {
            // Merge prev and next.
            let new_end = ranges[pos].end;
            ranges[pos - 1].end = new_end;
            ranges.remove(pos);
        }
        (true, false) => {
            ranges[pos - 1].end = lba;
        }
        (false, true) => {
            ranges[pos].start = lba;
        }
        (false, false) => {
            ranges.insert(pos, SectorRange::single(lba));
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackedDiscReport {
    pub sector_count: u32,
    pub modified_sectors: u32,
    pub labels: Vec<LabelStat>,
    /// Same-sector writes with mismatched labels.  Empty by construction —
    /// the public `write_*` API rejects these up front.
    pub overlaps: Vec<Overlap>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelStat {
    pub label: String,
    pub sector_count: u32,
    pub ranges: Vec<SectorRange>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Overlap {
    pub lba: u32,
    pub labels: Vec<String>,
}

#[cfg(test)]
#[path = "tracked_tests.rs"]
mod tests;
