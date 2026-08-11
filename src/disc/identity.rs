//! Supported source-disc identity checks for release patch generation.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

pub const TRACK02_SIZE: u64 = 41_150_592;
pub const TRACK02_CRC32: u32 = 0x146E_1E2B;
pub const TRACK02_MD5: &str = "a0819940f217c31439b56393d2c15df5";
pub const TRACK02_SHA256: &str = "6cd2603393679e8a236940853d52db45d689952d88bda3445da9aefe63b38564";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIdentity {
    pub size: u64,
    pub crc32: u32,
    pub md5: String,
    pub sha256: String,
}

impl FileIdentity {
    pub fn matches_supported_track02(&self) -> bool {
        self.size == TRACK02_SIZE
            && self.crc32 == TRACK02_CRC32
            && self.md5.eq_ignore_ascii_case(TRACK02_MD5)
            && self.sha256.eq_ignore_ascii_case(TRACK02_SHA256)
    }
}

pub fn identify_bytes(bytes: &[u8]) -> FileIdentity {
    let md5 = md5::compute(bytes);
    let sha256 = Sha256::digest(bytes);
    FileIdentity {
        size: bytes.len() as u64,
        crc32: crc32fast::hash(bytes),
        md5: format!("{md5:x}"),
        sha256: format!("{sha256:x}"),
    }
}

pub fn identify_file(path: &Path) -> Result<FileIdentity> {
    let file = File::open(path).with_context(|| format!("open: {}", path.display()))?;
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut crc32 = crc32fast::Hasher::new();
    let mut md5 = md5::Context::new();
    let mut sha256 = Sha256::new();
    let mut size = 0u64;
    let mut buf = vec![0u8; 1 << 20];

    loop {
        let read = reader.read(&mut buf)?;
        if read == 0 {
            break;
        }
        let chunk = &buf[..read];
        size += read as u64;
        crc32.update(chunk);
        md5.consume(chunk);
        sha256.update(chunk);
    }

    Ok(FileIdentity {
        size,
        crc32: crc32.finalize(),
        md5: format!("{:x}", md5.finalize()),
        sha256: format!("{:x}", sha256.finalize()),
    })
}

pub fn verify_supported_track02(identity: &FileIdentity) -> Result<()> {
    ensure!(
        identity.matches_supported_track02(),
        "unsupported Track 02 source; BPS release patches require exactly:\n  size: {}\n  CRC32: {:08X}\n  MD5: {}\n  SHA-256: {}\nactual:\n  size: {}\n  CRC32: {:08X}\n  MD5: {}\n  SHA-256: {}",
        TRACK02_SIZE,
        TRACK02_CRC32,
        TRACK02_MD5,
        TRACK02_SHA256,
        identity.size,
        identity.crc32,
        identity.md5,
        identity.sha256,
    );
    Ok(())
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
