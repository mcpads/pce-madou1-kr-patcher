use std::path::PathBuf;

use tempfile::TempDir;

use super::*;
use crate::disc::sector::{ECC_OFFSET, EDC_OFFSET, SECTOR_SIZE, SYNC_PATTERN, USER_DATA_OFFSET};

/// Build a buffer of `n` synthetic MODE1/2352 sectors with valid sync /
/// mode and a deterministic byte pattern in user data.
fn synthetic_disc(n: u32) -> Vec<u8> {
    let mut buf = vec![0u8; n as usize * SECTOR_SIZE];
    for lba in 0..n as usize {
        let off = lba * SECTOR_SIZE;
        buf[off..off + 12].copy_from_slice(&SYNC_PATTERN);
        // Header: leave MSF zeros; mode = 0x01.
        buf[off + 15] = 0x01;
        // Stamp the user-data region with a recognisable pattern.
        for i in 0..2048 {
            buf[off + USER_DATA_OFFSET + i] = ((lba + i) & 0xFF) as u8;
        }
    }
    buf
}

fn write_temp(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("write tmp bin");
    path
}

#[test]
fn identical_files_zero_changed() {
    let dir = TempDir::new().unwrap();
    let buf = synthetic_disc(8);
    let a = write_temp(&dir, "a.bin", &buf);
    let b = write_temp(&dir, "b.bin", &buf);

    let d = diff_files(&a, &b, 0).expect("diff");
    assert_eq!(d.changed_sectors.len(), 0);
    assert_eq!(d.identical_sector_count, 8);
    assert_eq!(d.a_sector_count, 8);
    assert_eq!(d.b_sector_count, 8);
}

#[test]
fn single_byte_diff_user_zone() {
    let dir = TempDir::new().unwrap();
    let mut buf_a = synthetic_disc(4);
    let mut buf_b = buf_a.clone();
    // Flip one byte in sector 2's user data.
    let off = 2 * SECTOR_SIZE + USER_DATA_OFFSET + 100;
    buf_b[off] ^= 0xAA;
    // Avoid clippy complaining about unused mut.
    buf_a[0] |= 0;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_files(&a, &b, 0).unwrap();

    assert_eq!(d.changed_sectors.len(), 1);
    let c = &d.changed_sectors[0];
    assert_eq!(c.lba, 2);
    assert_eq!(c.mismatch_zone, MismatchZone::UserData);
    assert_eq!(c.byte_diff_count, 1);
    assert_eq!(c.base_label, None); // diff_files does not fill catalog
    assert_eq!(d.identical_sector_count, 3);
}

#[test]
fn edc_only_change_zone() {
    let dir = TempDir::new().unwrap();
    let buf_a = synthetic_disc(2);
    let mut buf_b = buf_a.clone();
    // Flip a byte inside the 4-byte EDC region of sector 1.
    buf_b[SECTOR_SIZE + EDC_OFFSET + 1] ^= 0xFF;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_files(&a, &b, 0).unwrap();

    assert_eq!(d.changed_sectors.len(), 1);
    assert_eq!(d.changed_sectors[0].mismatch_zone, MismatchZone::Edc);
    assert_eq!(d.changed_sectors[0].byte_diff_count, 1);
}

#[test]
fn ecc_only_change_zone() {
    let dir = TempDir::new().unwrap();
    let buf_a = synthetic_disc(2);
    let mut buf_b = buf_a.clone();
    // Flip a byte deep inside the ECC region.
    buf_b[ECC_OFFSET + 100] ^= 0x5A;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_files(&a, &b, 0).unwrap();

    assert_eq!(d.changed_sectors.len(), 1);
    assert_eq!(d.changed_sectors[0].mismatch_zone, MismatchZone::Ecc);
}

#[test]
fn multiple_zones() {
    let dir = TempDir::new().unwrap();
    let buf_a = synthetic_disc(1);
    let mut buf_b = buf_a.clone();
    // Flip one user-data byte and one EDC byte in the same sector.
    buf_b[USER_DATA_OFFSET + 5] ^= 0x01;
    buf_b[EDC_OFFSET] ^= 0x80;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_files(&a, &b, 0).unwrap();

    assert_eq!(d.changed_sectors.len(), 1);
    assert_eq!(d.changed_sectors[0].mismatch_zone, MismatchZone::Multiple);
    assert_eq!(d.changed_sectors[0].byte_diff_count, 2);
}

#[test]
fn pregap_offset_applied() {
    // logical LBA 0x21 (= intro_21) sits at file LBA 0x21 + 225 = 0xF2 if
    // pregap = 225. Flip the user data at file LBA 0xF2 and verify the
    // catalog match.
    let dir = TempDir::new().unwrap();
    let pregap = 225u32;
    let logical = 0x21u32;
    let file_lba = pregap + logical;
    let total = file_lba + 1; // small synthetic disc large enough to reach it
    let buf_a = synthetic_disc(total);
    let mut buf_b = buf_a.clone();
    let off = file_lba as usize * SECTOR_SIZE + USER_DATA_OFFSET;
    buf_b[off] ^= 0x01;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_with_catalog(&a, &b, pregap).unwrap();

    assert_eq!(d.changed_sectors.len(), 1);
    let c = &d.changed_sectors[0];
    assert_eq!(c.lba, file_lba);
    assert_eq!(c.base_label.as_deref(), Some("intro_21.bin"));
}

#[test]
fn base_label_lookup_dungeon() {
    // Logical LBA 0x12B5 falls inside dungeon_12B1.bin (lba 0x12B1, 101 sectors).
    // Use pregap = 0 so file LBA == logical LBA.
    let dir = TempDir::new().unwrap();
    let lba = 0x12B5u32;
    let buf_a = synthetic_disc(lba + 1);
    let mut buf_b = buf_a.clone();
    let off = lba as usize * SECTOR_SIZE + USER_DATA_OFFSET + 7;
    buf_b[off] ^= 0xFF;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_with_catalog(&a, &b, 0).unwrap();

    assert_eq!(d.changed_sectors.len(), 1);
    assert_eq!(
        d.changed_sectors[0].base_label.as_deref(),
        Some("dungeon_12B1.bin")
    );
}

#[test]
fn base_label_none_for_unmapped() {
    // LBA 0x500 is in cutscene1_521 only at 0x521+; 0x500 falls in
    // cutscene0_121 (0x121 + 0x2EC = 0x40D).  Use 0x800 instead, which
    // sits in the audio gap between cutscene2_921 (ends 0xA1D) and
    // boot2_1121 (0x1121).
    let dir = TempDir::new().unwrap();
    let lba = 0x800u32;
    let buf_a = synthetic_disc(lba + 1);
    let mut buf_b = buf_a.clone();
    let off = lba as usize * SECTOR_SIZE + USER_DATA_OFFSET;
    buf_b[off] ^= 0x42;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_with_catalog(&a, &b, 0).unwrap();

    assert_eq!(d.changed_sectors.len(), 1);
    assert_eq!(d.changed_sectors[0].base_label, None);
}

#[test]
fn size_difference_handled() {
    // A is 4 sectors, B is 6 sectors. Overlap is 4. Modify sector 1 of B.
    let dir = TempDir::new().unwrap();
    let buf_a = synthetic_disc(4);
    let mut buf_b = synthetic_disc(6);
    buf_b[SECTOR_SIZE + USER_DATA_OFFSET] ^= 0x10;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_files(&a, &b, 0).unwrap();

    assert_eq!(d.a_size, 4 * SECTOR_SIZE as u64);
    assert_eq!(d.b_size, 6 * SECTOR_SIZE as u64);
    assert_eq!(d.a_sector_count, 4);
    assert_eq!(d.b_sector_count, 6);
    // Only the overlap region is examined for byte diffs.
    assert_eq!(d.changed_sectors.len(), 1);
    assert_eq!(d.changed_sectors[0].lba, 1);
}

#[test]
fn truncated_input_returns_error() {
    let dir = TempDir::new().unwrap();
    // Build a buffer whose length is not a multiple of 2352.
    let bad = vec![0u8; SECTOR_SIZE + 100];
    let good = synthetic_disc(2);
    let a = write_temp(&dir, "a.bin", &bad);
    let b = write_temp(&dir, "b.bin", &good);
    let err = diff_files(&a, &b, 0).unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("not a multiple of sector size"),
        "unexpected error: {msg}"
    );
}

#[test]
fn zone_summary_counts_by_zone() {
    let dir = TempDir::new().unwrap();
    let buf_a = synthetic_disc(4);
    let mut buf_b = buf_a.clone();
    // Sector 0: user only — `0 * SECTOR_SIZE` 를 의도적으로 남겨 이어지는 sector 1/2/3 줄과 자리 정렬한다.
    #[allow(clippy::erasing_op)]
    {
        buf_b[0 * SECTOR_SIZE + USER_DATA_OFFSET] ^= 0x01;
    }
    // Sector 1: edc only
    buf_b[SECTOR_SIZE + EDC_OFFSET] ^= 0x01;
    // Sector 2: ecc only
    buf_b[2 * SECTOR_SIZE + ECC_OFFSET + 50] ^= 0x01;
    // Sector 3: user + ecc → multiple
    buf_b[3 * SECTOR_SIZE + USER_DATA_OFFSET] ^= 0x01;
    buf_b[3 * SECTOR_SIZE + ECC_OFFSET + 50] ^= 0x01;

    let a = write_temp(&dir, "a.bin", &buf_a);
    let b = write_temp(&dir, "b.bin", &buf_b);
    let d = diff_files(&a, &b, 0).unwrap();
    let s = d.zone_summary();
    assert_eq!(s.user_data_only, 1);
    // edc + ecc bucket counts both sector 1 and sector 2.
    assert_eq!(s.edc_or_ecc_only, 2);
    assert_eq!(s.multiple, 1);
    assert_eq!(s.sync_changed, 0);
    assert_eq!(s.header_changed, 0);
}
