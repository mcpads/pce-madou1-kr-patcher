//! MODE1/2352 sector parsing and user-data extraction.
//!
//! On a CD-ROM, each MODE1 sector is 2352 bytes:
//! ```text
//! ┌─────────┬────────┬─────────────────┬─────┬──────────┬─────┐
//! │ Sync 12 │ Hdr 4  │ User data 2048  │ EDC4│ Reserved8│ ECC 276
//! └─────────┴────────┴─────────────────┴─────┴──────────┴─────┘
//!       0      12        16         2064 2068      2076   2352
//! ```

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result, bail};
use thiserror::Error;

pub const SECTOR_SIZE: usize = 2352;
pub const USER_DATA_SIZE: usize = 2048;
pub const SYNC_OFFSET: usize = 0;
pub const HEADER_OFFSET: usize = 12;
pub const USER_DATA_OFFSET: usize = 16;
pub const EDC_OFFSET: usize = 2064;
pub const ECC_OFFSET: usize = 2076;

pub const SYNC_PATTERN: [u8; 12] = [
    0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
];

pub const MODE_BYTE: u8 = 0x01;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SectorError {
    #[error("sector at file LBA {lba} has invalid sync")]
    BadSync { lba: u64 },
    #[error("sector at file LBA {lba} has unexpected mode byte: 0x{mode:02X}")]
    BadMode { lba: u64, mode: u8 },
    #[error("file is shorter than expected: needed {needed} bytes, got {actual}")]
    Truncated { needed: u64, actual: u64 },
}

/// One raw MODE1/2352 sector (the 2352 bytes as stored in a BIN file).
#[derive(Debug, Clone, Copy)]
pub struct RawSector<'a> {
    pub bytes: &'a [u8; SECTOR_SIZE],
}

/// Parsed MSF address from the sector header (in BCD, decoded to u8 values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Msf {
    pub minute: u8,
    pub second: u8,
    pub frame: u8,
}

impl Msf {
    /// Convert to absolute frame count (75 frames/sec). Subtract 150 to get LBA.
    pub fn to_frames(self) -> u32 {
        (self.minute as u32 * 60 + self.second as u32) * 75 + self.frame as u32
    }
}

impl<'a> RawSector<'a> {
    /// Validate sync + mode and return the user data slice.
    pub fn user_data(&self) -> Result<&'a [u8], SectorError> {
        if self.bytes[..12] != SYNC_PATTERN {
            return Err(SectorError::BadSync { lba: 0 });
        }
        let mode = self.bytes[15];
        if mode != MODE_BYTE {
            return Err(SectorError::BadMode { lba: 0, mode });
        }
        Ok(&self.bytes[USER_DATA_OFFSET..EDC_OFFSET])
    }

    /// Parsed MSF from header bytes 12, 13, 14 (BCD).
    pub fn msf(&self) -> Msf {
        Msf {
            minute: bcd_to_dec(self.bytes[12]),
            second: bcd_to_dec(self.bytes[13]),
            frame: bcd_to_dec(self.bytes[14]),
        }
    }

    pub fn mode(&self) -> u8 {
        self.bytes[15]
    }

    pub fn edc(&self) -> u32 {
        u32::from_le_bytes([
            self.bytes[EDC_OFFSET],
            self.bytes[EDC_OFFSET + 1],
            self.bytes[EDC_OFFSET + 2],
            self.bytes[EDC_OFFSET + 3],
        ])
    }
}

fn bcd_to_dec(byte: u8) -> u8 {
    (byte >> 4) * 10 + (byte & 0x0F)
}

/// A reader that lazily reads sectors from a BIN file at a given file LBA
/// (i.e. the sector index measured from the start of that BIN file).
pub struct BinReader {
    file: File,
    sector_count: u64,
}

impl BinReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let file = File::open(path).with_context(|| format!("open: {}", path.display()))?;
        let len = file.metadata()?.len();
        if len % SECTOR_SIZE as u64 != 0 {
            bail!(
                "file {} size {} is not a multiple of {}",
                path.display(),
                len,
                SECTOR_SIZE
            );
        }
        Ok(BinReader {
            file,
            sector_count: len / SECTOR_SIZE as u64,
        })
    }

    pub fn sector_count(&self) -> u64 {
        self.sector_count
    }

    /// Read `count` raw sectors starting at file LBA. Caller-provided buffer
    /// must hold `count * SECTOR_SIZE` bytes.
    pub fn read_raw(&mut self, file_lba: u64, count: u64, buf: &mut [u8]) -> Result<()> {
        let needed = count * SECTOR_SIZE as u64;
        let total = (file_lba + count) * SECTOR_SIZE as u64;
        if total > self.sector_count * SECTOR_SIZE as u64 {
            return Err(SectorError::Truncated {
                needed: total,
                actual: self.sector_count * SECTOR_SIZE as u64,
            }
            .into());
        }
        if (buf.len() as u64) < needed {
            bail!("buffer too small: have {}, need {}", buf.len(), needed);
        }
        self.file
            .seek(SeekFrom::Start(file_lba * SECTOR_SIZE as u64))?;
        self.file.read_exact(&mut buf[..needed as usize])?;
        Ok(())
    }

    /// Read `count` sectors and concatenate their user-data regions (2048 B each).
    /// Validates sync + mode on every sector; reports the first failing file LBA.
    pub fn read_user_data(&mut self, file_lba: u64, count: u64) -> Result<Vec<u8>> {
        let mut raw = vec![0u8; count as usize * SECTOR_SIZE];
        self.read_raw(file_lba, count, &mut raw)?;
        let mut user = Vec::with_capacity(count as usize * USER_DATA_SIZE);
        for i in 0..count as usize {
            let start = i * SECTOR_SIZE;
            let sector_bytes: &[u8; SECTOR_SIZE] = (&raw[start..start + SECTOR_SIZE])
                .try_into()
                .expect("slice length is SECTOR_SIZE");
            let sector = RawSector {
                bytes: sector_bytes,
            };
            let data = sector.user_data().map_err(|e| match e {
                SectorError::BadSync { .. } => SectorError::BadSync {
                    lba: file_lba + i as u64,
                },
                SectorError::BadMode { mode, .. } => SectorError::BadMode {
                    lba: file_lba + i as u64,
                    mode,
                },
                other => other,
            })?;
            user.extend_from_slice(data);
        }
        Ok(user)
    }
}

#[cfg(test)]
#[path = "sector_tests.rs"]
mod tests;
