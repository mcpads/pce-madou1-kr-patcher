use super::*;

#[test]
fn vli_roundtrips_values() {
    for value in [0, 1, 127, 128, 255, 256, 1_000, 65_535, 0x10_0000] {
        let mut encoded = Vec::new();
        vli_encode(&mut encoded, value);
        let (decoded, consumed) = vli_decode(&encoded).unwrap();
        assert_eq!(decoded, value);
        assert_eq!(consumed, encoded.len());
    }
    assert!(vli_decode(&[0x7F; 20]).is_err());
}

#[test]
fn bps_roundtrips_changed_size() {
    let source = b"Hello, World!";
    let target = b"Hello, Madou I Korean patch!";
    let patch = create_verified_bps(source, target).unwrap();
    assert_eq!(&patch[..4], BPS_MAGIC);
    assert_eq!(apply_bps(source, &patch).unwrap(), target);
}

#[test]
fn bps_roundtrips_identical_empty_and_scattered_inputs() {
    let empty_patch = create_verified_bps(&[], &[]).unwrap();
    assert_eq!(apply_bps(&[], &empty_patch).unwrap(), Vec::<u8>::new());

    let mut source = vec![0xFF; 0x1_0000];
    for index in (0..source.len()).step_by(0x100) {
        source[index] = (index >> 8) as u8;
    }
    let identical = create_verified_bps(&source, &source).unwrap();
    assert_eq!(apply_bps(&source, &identical).unwrap(), source);

    let mut target = source.clone();
    for index in 0..16 {
        target[index * 0x1000 + 0x42] = 0xAA;
    }
    let patch = create_verified_bps(&source, &target).unwrap();
    assert_eq!(apply_bps(&source, &patch).unwrap(), target);
    assert!(patch.len() < source.len() / 10);
}

#[test]
fn bps_rejects_wrong_source_and_corrupt_patch() {
    let patch = generate_bps(b"source", b"target");
    assert!(apply_bps(b"wrong!", &patch).is_err());

    let mut corrupt = patch;
    corrupt[5] ^= 0x01;
    assert!(apply_bps(b"source", &corrupt).is_err());
}

#[test]
fn bps_rejects_truncated_patch() {
    let mut patch = generate_bps(b"source", b"target");
    patch.truncate(patch.len() - 13);
    assert!(apply_bps(b"source", &patch).is_err());
}
