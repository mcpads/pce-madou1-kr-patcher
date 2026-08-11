use super::*;
use crate::disc::sector::{SECTOR_SIZE, SYNC_PATTERN, USER_DATA_OFFSET, USER_DATA_SIZE};

fn make_sector(byte0: u8) -> [u8; SECTOR_SIZE] {
    let mut s = [0u8; SECTOR_SIZE];
    s[..12].copy_from_slice(&SYNC_PATTERN);
    s[15] = 0x01;
    s[USER_DATA_OFFSET] = byte0;
    s
}

fn user_block(byte0: u8) -> Vec<u8> {
    let mut v = vec![0u8; USER_DATA_SIZE];
    v[0] = byte0;
    v
}

#[test]
fn empty_disc_has_no_changes() {
    let d = TrackedDisc::empty(8);
    assert_eq!(d.sector_count(), 8);
    assert_eq!(d.modified_sector_count(), 0);
    assert!(d.changes().is_empty());
}

#[test]
fn write_user_data_basic() {
    let mut d = TrackedDisc::empty(4);
    d.write_user_data(2, &user_block(0x42), "loading").unwrap();
    let read = d.read_user_data(2).unwrap();
    assert_eq!(read[0], 0x42);
    assert_eq!(read.len(), USER_DATA_SIZE);
    assert_eq!(d.modified_sector_count(), 1);
}

#[test]
fn write_user_data_multiple_sectors() {
    let mut d = TrackedDisc::empty(8);
    let mut data = vec![0u8; USER_DATA_SIZE * 3];
    data[0] = 0xAA;
    data[USER_DATA_SIZE] = 0xBB;
    data[USER_DATA_SIZE * 2] = 0xCC;
    d.write_user_data(1, &data, "intro").unwrap();
    assert_eq!(d.read_user_data(1).unwrap()[0], 0xAA);
    assert_eq!(d.read_user_data(2).unwrap()[0], 0xBB);
    assert_eq!(d.read_user_data(3).unwrap()[0], 0xCC);
    assert_eq!(d.modified_sector_count(), 3);
    let intro = d.changes().get("intro").unwrap();
    assert_eq!(intro, &vec![SectorRange { start: 1, end: 3 }]);
}

#[test]
fn same_label_idempotent_overwrite() {
    let mut d = TrackedDisc::empty(4);
    d.write_user_data(1, &user_block(0x10), "loading").unwrap();
    // Same label, different bytes — must succeed and update bytes.
    d.write_user_data(1, &user_block(0x20), "loading").unwrap();
    assert_eq!(d.read_user_data(1).unwrap()[0], 0x20);
    assert_eq!(d.modified_sector_count(), 1);
    let loading = d.changes().get("loading").unwrap();
    assert_eq!(loading, &vec![SectorRange { start: 1, end: 1 }]);
}

#[test]
fn different_label_conflict() {
    let mut d = TrackedDisc::empty(4);
    d.write_user_data(2, &user_block(0x10), "intro").unwrap();
    let err = d
        .write_user_data(2, &user_block(0x20), "dungeon")
        .unwrap_err();
    assert_eq!(
        err,
        TrackError::Conflict {
            lba: 2,
            prev: "intro".to_string(),
            attempted: "dungeon".to_string(),
        }
    );
    // Bytes preserved (no partial write on conflict).
    assert_eq!(d.read_user_data(2).unwrap()[0], 0x10);
}

#[test]
fn unaligned_size_rejected() {
    let mut d = TrackedDisc::empty(4);
    let bad = vec![0u8; USER_DATA_SIZE + 7];
    let err = d.write_user_data(0, &bad, "x").unwrap_err();
    assert_eq!(
        err,
        TrackError::UnalignedSize {
            got: USER_DATA_SIZE + 7
        }
    );
    // Empty payload is also rejected as unaligned.
    let err = d.write_user_data(0, &[], "x").unwrap_err();
    assert_eq!(err, TrackError::UnalignedSize { got: 0 });
}

#[test]
fn out_of_range_rejected() {
    let mut d = TrackedDisc::empty(4);
    // Single sector at exactly sector_count is OOR.
    let err = d.write_user_data(4, &user_block(0), "x").unwrap_err();
    assert!(matches!(err, TrackError::OutOfRange { count: 4, .. }));
    // Multi-sector spanning past the end.
    let three = vec![0u8; USER_DATA_SIZE * 3];
    let err = d.write_user_data(2, &three, "x").unwrap_err();
    assert!(matches!(err, TrackError::OutOfRange { count: 4, .. }));
    assert!(d.read_user_data(99).is_err());
}

#[test]
fn range_merging() {
    let mut d = TrackedDisc::empty(0x40);
    d.write_user_data(0x10, &user_block(0), "loading").unwrap();
    d.write_user_data(0x11, &user_block(0), "loading").unwrap();
    d.write_user_data(0x12, &user_block(0), "loading").unwrap();
    let ranges = d.changes().get("loading").unwrap();
    assert_eq!(
        ranges,
        &vec![SectorRange {
            start: 0x10,
            end: 0x12
        }]
    );

    // Insert non-adjacent same-label sector — separate range.
    d.write_user_data(0x05, &user_block(0), "loading").unwrap();
    let ranges = d.changes().get("loading").unwrap();
    assert_eq!(
        ranges,
        &vec![
            SectorRange {
                start: 0x05,
                end: 0x05
            },
            SectorRange {
                start: 0x10,
                end: 0x12
            },
        ]
    );

    // Bridge gap by writing 0x06..=0x0F with same label — all should merge.
    let bulk = vec![0u8; USER_DATA_SIZE * 0x0A];
    d.write_user_data(0x06, &bulk, "loading").unwrap();
    let ranges = d.changes().get("loading").unwrap();
    assert_eq!(
        ranges,
        &vec![SectorRange {
            start: 0x05,
            end: 0x12
        }]
    );
}

#[test]
fn range_non_adjacent() {
    let mut d = TrackedDisc::empty(32);
    d.write_user_data(0x02, &user_block(0), "intro").unwrap();
    d.write_user_data(0x10, &user_block(0), "intro").unwrap();
    d.write_user_data(0x20 - 1, &user_block(0), "intro")
        .unwrap();
    let ranges = d.changes().get("intro").unwrap();
    assert_eq!(
        ranges,
        &vec![
            SectorRange {
                start: 0x02,
                end: 0x02
            },
            SectorRange {
                start: 0x10,
                end: 0x10
            },
            SectorRange {
                start: 0x1F,
                end: 0x1F
            },
        ]
    );
}

#[test]
fn report_lists_labels_and_counts() {
    let mut d = TrackedDisc::empty(16);
    d.write_user_data(0, &user_block(0), "boot").unwrap();
    let two = vec![0u8; USER_DATA_SIZE * 2];
    d.write_user_data(4, &two, "intro").unwrap();
    d.write_user_data(8, &user_block(0), "boot").unwrap();

    let report = d.report();
    assert_eq!(report.sector_count, 16);
    assert_eq!(report.modified_sectors, 4);
    assert!(report.overlaps.is_empty());

    // Labels are reported in BTreeMap order ("boot" < "intro").
    assert_eq!(report.labels.len(), 2);
    let boot = &report.labels[0];
    assert_eq!(boot.label, "boot");
    assert_eq!(boot.sector_count, 2);
    assert_eq!(
        boot.ranges,
        vec![
            SectorRange { start: 0, end: 0 },
            SectorRange { start: 8, end: 8 },
        ]
    );
    let intro = &report.labels[1];
    assert_eq!(intro.label, "intro");
    assert_eq!(intro.sector_count, 2);
    assert_eq!(intro.ranges, vec![SectorRange { start: 4, end: 5 }]);
}

#[test]
fn save_then_load_roundtrip() {
    use tempfile::tempdir;

    // Build a synthesized disc: 4 sectors with valid sync.
    let mut buf = Vec::with_capacity(SECTOR_SIZE * 4);
    for i in 0..4u8 {
        buf.extend_from_slice(&make_sector(0x10 + i));
    }
    let mut d = TrackedDisc::from_bytes(buf).unwrap();
    d.write_user_data(2, &user_block(0xC0), "patched").unwrap();

    let dir = tempdir().unwrap();
    let path = dir.path().join("subdir").join("disc.bin");
    d.save_to(&path).unwrap();

    let loaded = TrackedDisc::from_path(&path).unwrap();
    assert_eq!(loaded.sector_count(), 4);
    assert_eq!(loaded.read_user_data(0).unwrap()[0], 0x10);
    assert_eq!(loaded.read_user_data(1).unwrap()[0], 0x11);
    // Sector 2 was patched; original first byte 0x12 replaced with 0xC0.
    assert_eq!(loaded.read_user_data(2).unwrap()[0], 0xC0);
    assert_eq!(loaded.read_user_data(3).unwrap()[0], 0x13);
    // Sync of sector 2 preserved (write_user_data only touches user region).
    assert_eq!(&loaded.raw_sector(2).unwrap()[..12], &SYNC_PATTERN);
}

#[test]
fn read_user_data_returns_user_region_only() {
    // Build a sector whose sync, header, and EDC areas have distinctive bytes
    // so we can verify `read_user_data` returns *only* bytes 16..2064.
    let mut sec = [0u8; SECTOR_SIZE];
    sec[..12].copy_from_slice(&SYNC_PATTERN);
    sec[12] = 0xAA; // header
    sec[13] = 0xBB;
    sec[14] = 0xCC;
    sec[15] = 0x01;
    for (i, b) in sec.iter_mut().enumerate().take(2064).skip(USER_DATA_OFFSET) {
        *b = ((i - USER_DATA_OFFSET) & 0xFF) as u8;
    }
    sec[2064] = 0xDE; // EDC
    sec[2065] = 0xAD;

    let mut buf = Vec::with_capacity(SECTOR_SIZE);
    buf.extend_from_slice(&sec);
    let d = TrackedDisc::from_bytes(buf).unwrap();
    let user = d.read_user_data(0).unwrap();
    assert_eq!(user.len(), USER_DATA_SIZE);
    // First user byte = 0 (the (16-16)&0xFF), second = 1, …
    assert_eq!(user[0], 0);
    assert_eq!(user[1], 1);
    assert_eq!(
        user[USER_DATA_SIZE - 1],
        ((USER_DATA_SIZE - 1) & 0xFF) as u8
    );
}

#[test]
fn write_raw_sector_replaces_all_2352() {
    let mut d = TrackedDisc::empty(2);
    let mut sec = [0xEEu8; SECTOR_SIZE];
    sec[..12].copy_from_slice(&SYNC_PATTERN);
    sec[15] = 0x01;
    d.write_raw_sector(1, &sec, "raw").unwrap();
    let stored = d.raw_sector(1).unwrap();
    assert_eq!(&stored[..12], &SYNC_PATTERN);
    assert_eq!(stored[15], 0x01);
    // EDC/ECC region (overwritten) — distinct from the all-zero default.
    assert_eq!(stored[2064], 0xEE);
    assert_eq!(stored[SECTOR_SIZE - 1], 0xEE);
    assert_eq!(d.modified_sector_count(), 1);
    assert_eq!(
        d.changes().get("raw").unwrap(),
        &vec![SectorRange { start: 1, end: 1 }]
    );

    // Conflict on raw sector with different label.
    let err = d.write_raw_sector(1, &sec, "different").unwrap_err();
    assert!(matches!(err, TrackError::Conflict { lba: 1, .. }));
    // Same label = idempotent.
    d.write_raw_sector(1, &sec, "raw").unwrap();
}

#[test]
fn from_bytes_rejects_unaligned_file() {
    let bad = vec![0u8; SECTOR_SIZE + 17];
    assert!(TrackedDisc::from_bytes(bad).is_err());
}

#[test]
fn finalize_changed_only_touches_written_sectors() {
    use crate::disc::ecc::verify_mode1_ecc;
    use crate::disc::edc::verify_mode1_edc;

    // Build a 4-sector disc where every sector starts as a valid
    // ECMA-130 MODE1 sync+header (no user data), but EDC/ECC are zero.
    let mut d = TrackedDisc::empty(4);
    for lba in 0..4u32 {
        let s = make_sector(0);
        d.write_raw_sector(lba, &s, "init").unwrap();
    }
    // Wipe the "init" label so finalize on a *fresh* write below counts
    // accurately. (For test purposes.)
    let mut d = TrackedDisc::from_bytes(d.raw).unwrap();
    assert_eq!(d.modified_sector_count(), 0);

    // Now patch sector 2's user data with a real label and finalize.
    d.write_user_data(2, &user_block(0xAB), "patch").unwrap();
    let n = d.finalize_changed_sectors();
    assert_eq!(n, 1);

    let s2 = d.raw_sector(2).unwrap();
    assert!(verify_mode1_edc(s2), "EDC should pass after finalize");
    assert!(verify_mode1_ecc(s2), "ECC should pass after finalize");

    // Untouched sector must still have zero EDC/ECC bytes (so verify
    // fails) — finalize should not have touched it.
    let s0 = d.raw_sector(0).unwrap();
    assert_eq!(&s0[2064..2352], &[0u8; 288]);
}

#[test]
fn finalize_returns_zero_when_no_writes() {
    let mut d = TrackedDisc::empty(2);
    assert_eq!(d.finalize_changed_sectors(), 0);
}

#[test]
fn finalize_is_idempotent() {
    let mut d = TrackedDisc::empty(2);
    let s = make_sector(0);
    d.write_raw_sector(0, &s, "x").unwrap();
    let first = d.finalize_changed_sectors();
    let snapshot = d.raw_sector(0).unwrap().to_vec();
    let second = d.finalize_changed_sectors();
    assert_eq!(first, second);
    assert_eq!(d.raw_sector(0).unwrap(), snapshot.as_slice());
}

#[test]
fn sector_range_helpers() {
    let r = SectorRange { start: 5, end: 9 };
    assert_eq!(r.len(), 5);
    assert!(r.contains(5));
    assert!(r.contains(9));
    assert!(!r.contains(4));
    assert!(!r.contains(10));
    let s = SectorRange::single(7);
    assert_eq!(s.start, 7);
    assert_eq!(s.end, 7);
    assert_eq!(s.len(), 1);
}
