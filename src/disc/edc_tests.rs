use super::*;
use crate::disc::sector::{EDC_OFFSET, SECTOR_SIZE, USER_DATA_OFFSET};

#[test]
fn edc_zero_input_is_zero() {
    assert_eq!(compute_edc(&[]), 0);
}

#[test]
fn edc_known_vector() {
    // Computed by an independent reference implementation (Python port of
    // the same CRC-32 with reflected polynomial 0x8001801B / non-reflected
    // 0xD8018001) over `b"123456789"`. The CD-ROM EDC variant differs from
    // the standard CRC-32 polynomial, hence this is not the well-known
    // 0xCBF43926 value.
    let edc = compute_edc(b"123456789");
    assert_eq!(edc, 0x6EC2_EDC4);
}

#[test]
fn compute_edc_is_deterministic() {
    let data = b"PC-Engine CD MODE1/2352 sector EDC test vector.";
    let a = compute_edc(data);
    let b = compute_edc(data);
    assert_eq!(a, b);
    // Should be non-trivial
    assert_ne!(a, 0);
}

#[test]
fn verify_mode1_edc_passes_after_write() {
    let mut sector = [0u8; SECTOR_SIZE];
    // Sync + header so the layout is realistic, although verify_mode1_edc
    // doesn't care about sync/mode validity.
    sector[..12].copy_from_slice(&[
        0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
    ]);
    sector[12..16].copy_from_slice(&[0x00, 0x02, 0x00, 0x01]);
    for (i, b) in sector[USER_DATA_OFFSET..EDC_OFFSET].iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(7).wrapping_add(0x42);
    }
    write_mode1_edc(&mut sector);
    assert!(verify_mode1_edc(&sector));
}

#[test]
fn verify_mode1_edc_fails_on_corruption() {
    let mut sector = [0u8; SECTOR_SIZE];
    sector[..12].copy_from_slice(&[
        0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
    ]);
    sector[12..16].copy_from_slice(&[0x00, 0x02, 0x10, 0x01]);
    sector[USER_DATA_OFFSET..EDC_OFFSET].fill(0xA5);
    write_mode1_edc(&mut sector);
    assert!(verify_mode1_edc(&sector));
    // Flip one user-data bit
    sector[1024] ^= 0x01;
    assert!(!verify_mode1_edc(&sector));
}
