//! ECMA-130 Error Detection Code (EDC) for MODE1/2352 sectors.
//!
//! EDC is a CRC-32 with polynomial `0x8001801B` (reflected representation;
//! equivalent to the non-reflected `0xD8018001` used during table construction).
//! For MODE1 the input is the first 2064 bytes of the sector (sync + header +
//! user data); the 32-bit result is stored little-endian at sector offsets
//! `2064..2068`.

use crate::disc::sector::{EDC_OFFSET, SECTOR_SIZE};

const EDC_POLY: u32 = 0xD8018001;

/// Build the EDC byte-LUT lazily once at first call (256 entries).
///
/// The polynomial is reflected so we shift right; the table stores the
/// running CRC contribution of each input byte.
fn edc_lut() -> &'static [u32; 256] {
    use std::sync::OnceLock;
    static LUT: OnceLock<[u32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut edc = i as u32;
            for _ in 0..8 {
                edc = if edc & 1 != 0 {
                    (edc >> 1) ^ EDC_POLY
                } else {
                    edc >> 1
                };
            }
            *slot = edc;
        }
        t
    })
}

/// ECMA-130 EDC over `bytes`.
///
/// CRC-32 with reflected polynomial `0x8001801B`. The empty input yields 0.
pub fn compute_edc(bytes: &[u8]) -> u32 {
    let lut = edc_lut();
    let mut edc: u32 = 0;
    for &byte in bytes {
        edc = (edc >> 8) ^ lut[((edc ^ byte as u32) & 0xFF) as usize];
    }
    edc
}

/// Verify that the EDC stored in a MODE1 sector matches the computed value.
///
/// The check covers `sector[0..2064]` (sync + header + user data) and
/// compares against the LE u32 stored at `sector[2064..2068]`.
pub fn verify_mode1_edc(sector: &[u8; SECTOR_SIZE]) -> bool {
    let computed = compute_edc(&sector[..EDC_OFFSET]);
    let stored = u32::from_le_bytes([
        sector[EDC_OFFSET],
        sector[EDC_OFFSET + 1],
        sector[EDC_OFFSET + 2],
        sector[EDC_OFFSET + 3],
    ]);
    computed == stored
}

/// Recompute the EDC over `sector[0..2064]` and write it as LE u32 to
/// `sector[2064..2068]`.
pub fn write_mode1_edc(sector: &mut [u8; SECTOR_SIZE]) {
    let edc = compute_edc(&sector[..EDC_OFFSET]);
    sector[EDC_OFFSET..EDC_OFFSET + 4].copy_from_slice(&edc.to_le_bytes());
}

#[cfg(test)]
#[path = "edc_tests.rs"]
mod tests;
