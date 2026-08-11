use super::*;

fn make_sector(msf: (u8, u8, u8), mode: u8, user_data_first_byte: u8) -> [u8; SECTOR_SIZE] {
    let mut s = [0u8; SECTOR_SIZE];
    s[..12].copy_from_slice(&SYNC_PATTERN);
    s[12] = dec_to_bcd(msf.0);
    s[13] = dec_to_bcd(msf.1);
    s[14] = dec_to_bcd(msf.2);
    s[15] = mode;
    s[USER_DATA_OFFSET] = user_data_first_byte;
    s
}

fn dec_to_bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

#[test]
fn user_data_extracted_from_valid_sector() {
    let bytes = make_sector((0, 0, 0), 0x01, 0x42);
    let s = RawSector { bytes: &bytes };
    let user = s.user_data().unwrap();
    assert_eq!(user.len(), USER_DATA_SIZE);
    assert_eq!(user[0], 0x42);
}

#[test]
fn rejects_bad_sync() {
    let mut bytes = make_sector((0, 0, 0), 0x01, 0);
    bytes[3] = 0xAA;
    let s = RawSector { bytes: &bytes };
    assert_eq!(s.user_data(), Err(SectorError::BadSync { lba: 0 }));
}

#[test]
fn rejects_unsupported_mode() {
    let bytes = make_sector((0, 0, 0), 0x02, 0);
    let s = RawSector { bytes: &bytes };
    assert!(matches!(
        s.user_data(),
        Err(SectorError::BadMode { mode: 0x02, .. })
    ));
}

#[test]
fn parses_msf_bcd() {
    let bytes = make_sector((3, 29, 21), 0x01, 0);
    let s = RawSector { bytes: &bytes };
    assert_eq!(
        s.msf(),
        Msf {
            minute: 3,
            second: 29,
            frame: 21,
        }
    );
    // 3:29:21 → (3*60 + 29) * 75 + 21 = 15696 frames
    assert_eq!(s.msf().to_frames(), 15696);
}

#[test]
fn bcd_to_dec_roundtrip() {
    for v in 0..=99 {
        assert_eq!(bcd_to_dec(dec_to_bcd(v)), v);
    }
}

#[test]
fn read_raw_against_in_memory_image() {
    use std::io::Write;
    use tempfile::NamedTempFile;

    let mut tf = NamedTempFile::new().unwrap();
    let s0 = make_sector((0, 2, 0), 0x01, 0xA1);
    let s1 = make_sector((0, 2, 1), 0x01, 0xB2);
    tf.write_all(&s0).unwrap();
    tf.write_all(&s1).unwrap();
    tf.flush().unwrap();
    let mut reader = BinReader::open(tf.path()).unwrap();
    assert_eq!(reader.sector_count(), 2);

    let user = reader.read_user_data(0, 2).unwrap();
    assert_eq!(user.len(), USER_DATA_SIZE * 2);
    assert_eq!(user[0], 0xA1);
    assert_eq!(user[USER_DATA_SIZE], 0xB2);
}

#[test]
fn read_raw_truncated_errors() {
    use std::io::Write;
    use tempfile::NamedTempFile;

    let mut tf = NamedTempFile::new().unwrap();
    tf.write_all(&make_sector((0, 0, 0), 0x01, 0)).unwrap();
    tf.flush().unwrap();
    let mut reader = BinReader::open(tf.path()).unwrap();
    let err = reader.read_user_data(0, 5).unwrap_err();
    let downcast = err.downcast::<SectorError>().unwrap();
    assert!(matches!(downcast, SectorError::Truncated { .. }));
}
