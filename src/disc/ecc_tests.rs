use super::*;
use crate::disc::edc::{verify_mode1_edc, write_mode1_edc};
use crate::disc::sector::{
    ECC_OFFSET, EDC_OFFSET, HEADER_OFFSET, SECTOR_SIZE, SYNC_PATTERN, USER_DATA_OFFSET,
    USER_DATA_SIZE,
};
use std::path::PathBuf;

#[test]
fn ecc_zero_sector_is_known() {
    // ECC input is sector[12..2076] which is all zero for an all-zero
    // sector. Both P and Q parity are computed as XOR/GF-mul chains that
    // produce 0 for an all-zero input — i.e. an all-zero sector has
    // all-zero ECC.
    let sector = [0u8; SECTOR_SIZE];
    assert!(verify_mode1_ecc(&sector));
    assert!(sector[ECC_OFFSET..SECTOR_SIZE].iter().all(|&b| b == 0));
}

#[test]
fn write_then_verify_ecc() {
    let mut user = [0u8; USER_DATA_SIZE];
    for (i, b) in user.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(31).wrapping_add(7);
    }
    let sector = finalize_mode1_2352(&user, (0, 2, 0));
    assert!(verify_mode1_edc(&sector));
    assert!(verify_mode1_ecc(&sector));
}

#[test]
fn verify_fails_on_user_data_corruption() {
    let mut user = [0xA5u8; USER_DATA_SIZE];
    let mut sector = finalize_mode1_2352(&user, (0, 2, 1));
    assert!(verify_mode1_ecc(&sector));
    // Flip a user-data bit; ECC must reject it.
    sector[USER_DATA_OFFSET + 200] ^= 0x10;
    assert!(!verify_mode1_ecc(&sector));
    // Re-finalize from the (still untouched) `user` array → ECC valid again.
    user[0] ^= 0; // no-op, just makes intent clear
    let sector2 = finalize_mode1_2352(&user, (0, 2, 1));
    assert!(verify_mode1_ecc(&sector2));
}

#[test]
fn verify_fails_on_header_corruption() {
    let user = [0x33u8; USER_DATA_SIZE];
    let mut sector = finalize_mode1_2352(&user, (1, 23, 45));
    assert!(verify_mode1_ecc(&sector));
    // Flip the minute byte in the header
    sector[HEADER_OFFSET] ^= 0x01;
    assert!(!verify_mode1_ecc(&sector));
}

#[test]
fn gf256_multiplication_basic() {
    // α^0 = 1 by definition; gf_mul_alpha(1) = α = 2 in our representation
    // (polynomial x → bit pattern 0b10 = 2).
    assert_eq!(gf_mul_alpha(1), 2);
    // gf_mul_alpha(2) = α^2 = 4
    assert_eq!(gf_mul_alpha(2), 4);
    // gf_mul_alpha(0x80) = (0x80 << 1) XOR 0x11D & 0xFF = 0x1D
    assert_eq!(gf_mul_alpha(0x80), 0x1D);
    // 0 stays 0
    assert_eq!(gf_mul_alpha(0), 0);
}

#[test]
fn gf256_invertibility() {
    // α has order 255 in GF(2^8) under primitive polynomial 0x11D, so
    // α^255 = 1. Apply gf_mul_alpha 255 times starting from 1 — we should
    // come back to 1, and every intermediate value should be non-zero.
    let mut x: u8 = 1;
    let mut zeros = 0;
    for _ in 0..255 {
        x = gf_mul_alpha(x);
        if x == 0 {
            zeros += 1;
        }
    }
    assert_eq!(zeros, 0, "α^k should never be 0 for k=1..=255");
    assert_eq!(x, 1, "α^255 must equal 1 in GF(2^8)");
}

#[test]
fn finalize_mode1_full_sector() {
    let mut user = [0u8; USER_DATA_SIZE];
    for (i, b) in user.iter_mut().enumerate() {
        *b = (i ^ 0x5A) as u8;
    }
    let sector = finalize_mode1_2352(&user, (3, 55, 21));
    // Sync bytes must match canonical pattern.
    assert_eq!(&sector[..12], &SYNC_PATTERN);
    // Header MSF in BCD: 03 55 21 01
    assert_eq!(sector[HEADER_OFFSET], 0x03);
    assert_eq!(sector[HEADER_OFFSET + 1], 0x55);
    assert_eq!(sector[HEADER_OFFSET + 2], 0x21);
    assert_eq!(sector[HEADER_OFFSET + 3], 0x01);
    // User data faithfully copied
    assert_eq!(&sector[USER_DATA_OFFSET..EDC_OFFSET], &user);
    // Reserved 8 bytes are zero
    assert!(sector[EDC_OFFSET + 4..ECC_OFFSET].iter().all(|&b| b == 0));
    // EDC + ECC verify
    assert!(verify_mode1_edc(&sector));
    assert!(verify_mode1_ecc(&sector));
}

#[test]
fn lba_to_msf_basic() {
    // LBA 0 → frames 150 → 00:02:00
    assert_eq!(lba_to_msf(0), (0, 2, 0));
    // LBA 75 → frames 225 → 00:03:00
    assert_eq!(lba_to_msf(75), (0, 3, 0));
    // LBA 17496 → frames 17646 → 03:55:21
    assert_eq!(lba_to_msf(17496), (3, 55, 21));
    // LBA 4499 → frames 4649 = 1*4500 + 149 → 01:01:74
    assert_eq!(lba_to_msf(4499), (1, 1, 74));
}

#[test]
fn write_mode1_ecc_matches_finalize() {
    // write_mode1_ecc on a sector whose user data + header + EDC are
    // already populated must produce identical bytes to finalize_mode1_2352
    // for the same inputs.
    let mut user = [0u8; USER_DATA_SIZE];
    for (i, b) in user.iter_mut().enumerate() {
        *b = (i as u8) ^ 0xC3;
    }
    let expected = finalize_mode1_2352(&user, (0, 2, 16));
    let mut sector = [0u8; SECTOR_SIZE];
    sector[..12].copy_from_slice(&SYNC_PATTERN);
    sector[HEADER_OFFSET] = 0x00;
    sector[HEADER_OFFSET + 1] = 0x02;
    sector[HEADER_OFFSET + 2] = 0x16; // BCD for 16
    sector[HEADER_OFFSET + 3] = 0x01;
    sector[USER_DATA_OFFSET..EDC_OFFSET].copy_from_slice(&user);
    write_mode1_edc(&mut sector);
    write_mode1_ecc(&mut sector);
    assert_eq!(sector, expected);
}

/// Real-disc smoke test: take an arbitrary MODE1 sector from the JP master
/// BIN under `roms/` and require that both EDC and ECC verify against our
/// implementation. If `roms/` isn't checked out (gitignored), the test is
/// skipped via `eprintln!` rather than failing — CI without the ROM will
/// still pass the rest of the suite.
#[test]
fn roundtrip_real_disc_sector() {
    // The worktree is two levels under the project root (`.claude/worktrees/<name>`),
    // so reach back up to find roms/.
    let candidates = [PathBuf::from("roms"), PathBuf::from("../../../roms")];
    let roms_dir = candidates.iter().find(|p| p.is_dir());
    let Some(roms_dir) = roms_dir else {
        eprintln!("[skip] roms/ not present — skipping real-disc roundtrip test");
        return;
    };
    let track2 = roms_dir.join("Madou Monogatari I - Honoo no Sotsuenji (Japan) (Track 02).bin");
    if !track2.is_file() {
        eprintln!("[skip] {} missing", track2.display());
        return;
    }

    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};

    // File LBA 75 is the first sector with a real header on the data track
    // (the first 75 sectors are pre-gap zeros).
    let mut f = File::open(&track2).expect("open track 02");
    f.seek(SeekFrom::Start(75 * SECTOR_SIZE as u64)).unwrap();
    let mut buf = [0u8; SECTOR_SIZE];
    f.read_exact(&mut buf).unwrap();

    // Sanity: this is a MODE1 sector with a proper sync pattern.
    assert_eq!(&buf[..12], &SYNC_PATTERN);
    assert_eq!(buf[15], 0x01);

    assert!(verify_mode1_edc(&buf), "real disc EDC failed");
    assert!(verify_mode1_ecc(&buf), "real disc ECC failed");
}
