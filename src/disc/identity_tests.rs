use super::*;

#[test]
fn byte_identity_has_stable_checksums() {
    let identity = identify_bytes(b"Madou");
    assert_eq!(identity.size, 5);
    assert_eq!(identity.crc32, 0x680F_6AA4);
    assert_eq!(identity.md5, "a8a93b4123937daeff000221118fa314");
    assert_eq!(
        identity.sha256,
        "781630d6d003ce3ae598418b0225a6eb113a18db49198c16fd1be7de636be0d9"
    );
}

#[test]
fn unsupported_identity_is_rejected() {
    let identity = identify_bytes(b"not Track 02");
    let error = verify_supported_track02(&identity).unwrap_err().to_string();
    assert!(error.contains("unsupported Track 02 source"));
    assert!(error.contains("146E1E2B"));
}
