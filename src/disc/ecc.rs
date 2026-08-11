//! ECMA-130 Error Correction Code (ECC) for MODE1/2352 sectors.
//!
//! Reed-Solomon Product Code over GF(2^8) with primitive polynomial
//! `x^8 + x^4 + x^3 + x^2 + 1` (= `0x11D`). For MODE1, the ECC payload is
//! split into two parity blocks:
//!
//! - **P-parity** (172 bytes): RS(26,24) over `sector[12..2076]`, viewed as
//!   86 columns × 24 rows. Each column produces 2 parity bytes; the 172
//!   bytes go to `sector[2076..2248]`.
//! - **Q-parity** (104 bytes): RS(45,43) over `sector[12..2248]` (header +
//!   user + EDC + reserved + P-parity), viewed as 52 columns × 43 rows.
//!   Each column produces 2 parity bytes; the 104 bytes go to
//!   `sector[2248..2352]`.
//!
//! The header bytes (sector[12..16]) are part of the ECC input — we do NOT
//! zero them prior to computation. This matches verified Yellow Book MODE1
//! behaviour observed against real disc dumps.
//!
//! The diagonal interleave indices used in [`ecc_compute_block`] follow the
//! ECMA-130 Annex A mapping:
//!
//! | block | major | minor | major_mult | minor_inc |
//! |-------|------:|------:|-----------:|----------:|
//! | P     |    86 |    24 |          2 |        86 |
//! | Q     |    52 |    43 |         86 |        88 |

use crate::disc::edc::write_mode1_edc;
use crate::disc::sector::{
    ECC_OFFSET, EDC_OFFSET, HEADER_OFFSET, MODE_BYTE, SECTOR_SIZE, SYNC_PATTERN, USER_DATA_OFFSET,
    USER_DATA_SIZE,
};

const ECC_P_LEN: usize = 172;
const ECC_Q_LEN: usize = 104;
const ECC_P_OFFSET: usize = ECC_OFFSET; // 2076
const ECC_Q_OFFSET: usize = ECC_OFFSET + ECC_P_LEN; // 2248

const ECC_INPUT_START: usize = HEADER_OFFSET; // 12
const ECC_P_INPUT_END: usize = ECC_OFFSET; // 2076
const ECC_Q_INPUT_END: usize = ECC_OFFSET + ECC_P_LEN; // 2248

/// GF(2^8) primitive polynomial used by ECMA-130: x^8 + x^4 + x^3 + x^2 + 1.
const GF_PRIMITIVE: u32 = 0x11D;

/// Forward LUT: `f[a] = a · α` in GF(2^8).
/// Backward LUT: `b[c] = a` such that `a XOR (a · α) = c`, i.e. solves
/// `a · (1 + α) = c` — used as a final inverse step in the RS encoder.
fn gf_luts() -> &'static ([u8; 256], [u8; 256]) {
    use std::sync::OnceLock;
    static LUTS: OnceLock<([u8; 256], [u8; 256])> = OnceLock::new();
    LUTS.get_or_init(|| {
        let mut f = [0u8; 256];
        let mut b = [0u8; 256];
        for i in 0u32..256 {
            let high_bit = i & 0x80 != 0;
            let j = ((i << 1) ^ if high_bit { GF_PRIMITIVE } else { 0 }) & 0xFF;
            f[i as usize] = j as u8;
            b[(i ^ j) as usize] = i as u8;
        }
        (f, b)
    })
}

/// Multiply `a` by `α` in GF(2^8). Useful for unit tests; not used in the
/// hot path which goes through the LUT directly.
pub fn gf_mul_alpha(a: u8) -> u8 {
    gf_luts().0[a as usize]
}

/// Compute one P or Q parity block from `src`.
///
/// `src.len()` is `major_count * minor_count` for the block (1064 for P,
/// 2236 for Q). The diagonal interleave is identical to the ECMA-130
/// Annex A description and matches Neill Corlett's `ecc_computeblock`.
fn ecc_compute_block(
    src: &[u8],
    major_count: usize,
    minor_count: usize,
    major_mult: usize,
    minor_inc: usize,
    dest: &mut [u8],
) {
    debug_assert_eq!(dest.len(), major_count * 2);
    let (fwd, bwd) = gf_luts();
    let size = major_count * minor_count;
    for major in 0..major_count {
        let mut index = (major >> 1) * major_mult + (major & 1);
        let mut ecc_a: u8 = 0;
        let mut ecc_b: u8 = 0;
        for _ in 0..minor_count {
            let temp = src[index];
            index += minor_inc;
            if index >= size {
                index -= size;
            }
            ecc_a ^= temp;
            ecc_b ^= temp;
            ecc_a = fwd[ecc_a as usize];
        }
        ecc_a = bwd[(fwd[ecc_a as usize] ^ ecc_b) as usize];
        dest[major] = ecc_a;
        dest[major + major_count] = ecc_a ^ ecc_b;
    }
}

/// Verify the P+Q parity blocks of a MODE1 sector.
///
/// EDC is **not** checked here — call [`crate::disc::edc::verify_mode1_edc`]
/// for that.
pub fn verify_mode1_ecc(sector: &[u8; SECTOR_SIZE]) -> bool {
    // P-parity covers header + user + EDC + 8 reserved.
    let mut p = [0u8; ECC_P_LEN];
    ecc_compute_block(
        &sector[ECC_INPUT_START..ECC_P_INPUT_END],
        86,
        24,
        2,
        86,
        &mut p,
    );
    if p[..] != sector[ECC_P_OFFSET..ECC_P_OFFSET + ECC_P_LEN] {
        return false;
    }
    // Q-parity input includes the freshly-stored P-parity.
    let mut q = [0u8; ECC_Q_LEN];
    ecc_compute_block(
        &sector[ECC_INPUT_START..ECC_Q_INPUT_END],
        52,
        43,
        86,
        88,
        &mut q,
    );
    q[..] == sector[ECC_Q_OFFSET..ECC_Q_OFFSET + ECC_Q_LEN]
}

/// Recompute and write the P+Q parity blocks of a MODE1 sector.
///
/// The EDC field at `sector[2064..2068]` and the 8 reserved bytes at
/// `sector[2068..2076]` must already be set (reserved must be zero per the
/// MODE1 spec) — this function does **not** touch them. Use
/// [`finalize_mode1_2352`] to build a complete sector from raw user data.
pub fn write_mode1_ecc(sector: &mut [u8; SECTOR_SIZE]) {
    // Compute P first into local buffer, then write it in.
    let mut p = [0u8; ECC_P_LEN];
    ecc_compute_block(
        &sector[ECC_INPUT_START..ECC_P_INPUT_END],
        86,
        24,
        2,
        86,
        &mut p,
    );
    sector[ECC_P_OFFSET..ECC_P_OFFSET + ECC_P_LEN].copy_from_slice(&p);

    let mut q = [0u8; ECC_Q_LEN];
    ecc_compute_block(
        &sector[ECC_INPUT_START..ECC_Q_INPUT_END],
        52,
        43,
        86,
        88,
        &mut q,
    );
    sector[ECC_Q_OFFSET..ECC_Q_OFFSET + ECC_Q_LEN].copy_from_slice(&q);
}

/// Convert decoded MSF triplet into a single BCD byte each.
fn dec_to_bcd(v: u8) -> u8 {
    debug_assert!(v < 100);
    ((v / 10) << 4) | (v % 10)
}

/// Convert a BCD byte back to a decoded value (0..=99).
pub fn bcd_to_dec(v: u8) -> u8 {
    (v >> 4) * 10 + (v & 0x0F)
}

/// Convert a disc-relative LBA into an MSF triplet.
///
/// Standard CD-ROM convention: `frames = LBA + 150`, `M = frames / 4500`,
/// `S = (frames / 75) % 60`, `F = frames % 75`. Each component is returned
/// in **decoded** form (0..=99); call [`dec_to_bcd`] if the BCD form is
/// needed (it is, for storage in the sector header — that's done inside
/// [`finalize_mode1_2352`]).
pub fn lba_to_msf(lba: u32) -> (u8, u8, u8) {
    let frames = lba + 150;
    let minute = frames / (60 * 75);
    let second = (frames / 75) % 60;
    let frame = frames % 75;
    (minute as u8, second as u8, frame as u8)
}

/// Build a complete 2352-byte MODE1 sector from `user_data` and the
/// (decoded) MSF address.
///
/// Layout produced:
/// - sync (12)
/// - header MSF in BCD + mode byte 0x01 (4)
/// - user data (2048)
/// - EDC over the first 2064 bytes (4)
/// - reserved zero (8)
/// - ECC P+Q (276)
pub fn finalize_mode1_2352(
    user_data: &[u8; USER_DATA_SIZE],
    msf: (u8, u8, u8),
) -> [u8; SECTOR_SIZE] {
    let mut sector = [0u8; SECTOR_SIZE];
    sector[..HEADER_OFFSET].copy_from_slice(&SYNC_PATTERN);
    sector[HEADER_OFFSET] = dec_to_bcd(msf.0);
    sector[HEADER_OFFSET + 1] = dec_to_bcd(msf.1);
    sector[HEADER_OFFSET + 2] = dec_to_bcd(msf.2);
    sector[HEADER_OFFSET + 3] = MODE_BYTE;
    sector[USER_DATA_OFFSET..EDC_OFFSET].copy_from_slice(user_data);
    // sector[EDC_OFFSET+4..ECC_OFFSET] (the 8 reserved bytes) is already 0
    // from the [0u8; 2352] init — leave it.
    write_mode1_edc(&mut sector);
    write_mode1_ecc(&mut sector);
    sector
}

#[cfg(test)]
#[path = "ecc_tests.rs"]
mod tests;
