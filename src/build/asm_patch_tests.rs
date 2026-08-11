//! Unit tests for the generic binary patcher and free-space scanner.

use super::*;

#[test]
fn single_patch_overwrites() {
    let mut base = vec![0u8; 16];
    let patches = vec![BinaryPatch::new("a", 4, vec![0x11, 0x22, 0x33])];
    apply_patches(&mut base, &patches).unwrap();
    assert_eq!(&base[..8], &[0, 0, 0, 0, 0x11, 0x22, 0x33, 0]);
}

#[test]
fn non_overlapping_patches_apply_in_order() {
    let mut base = vec![0u8; 16];
    let patches = vec![
        BinaryPatch::new("a", 0, vec![0xAA]),
        BinaryPatch::new("b", 4, vec![0xBB, 0xBB]),
        BinaryPatch::new("c", 10, vec![0xCC, 0xCC, 0xCC]),
    ];
    apply_patches(&mut base, &patches).unwrap();
    assert_eq!(base[0], 0xAA);
    assert_eq!(&base[4..6], &[0xBB, 0xBB]);
    assert_eq!(&base[10..13], &[0xCC, 0xCC, 0xCC]);
}

#[test]
fn overlapping_same_label_idempotent() {
    let mut base = vec![0u8; 16];
    let patches = vec![
        BinaryPatch::new("hook", 4, vec![0x11, 0x22, 0x33, 0x44]),
        // Same label, same bytes on overlap → ok.
        BinaryPatch::new("hook", 6, vec![0x33, 0x44, 0x55, 0x66]),
    ];
    apply_patches(&mut base, &patches).unwrap();
    assert_eq!(&base[4..10], &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
}

#[test]
fn overlapping_different_labels_errors() {
    let mut base = vec![0u8; 16];
    let patches = vec![
        BinaryPatch::new("a", 4, vec![0x11, 0x22, 0x33, 0x44]),
        BinaryPatch::new("b", 6, vec![0x55, 0x66]),
    ];
    let err = apply_patches(&mut base, &patches).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("collides"), "unexpected error: {msg}");
}

#[test]
fn patch_past_end_errors() {
    let mut base = vec![0u8; 4];
    let patches = vec![BinaryPatch::new("a", 2, vec![0x11, 0x22, 0x33])];
    let err = apply_patches(&mut base, &patches).unwrap_err();
    assert!(err.to_string().contains("runs past base"));
}

#[test]
fn expected_replacement_validates_source_before_write() {
    let mut base = vec![0xAA, 0x10, 0x20, 0x30, 0xBB];
    let patch = BinaryPatch::replace("literal", 1, vec![0x10, 0x20, 0x30], vec![1, 2, 3]);
    apply_patches(&mut base, &[patch]).unwrap();
    assert_eq!(base, vec![0xAA, 1, 2, 3, 0xBB]);
}

#[test]
fn expected_source_mismatch_is_atomic() {
    let original = vec![0x10, 0x20, 0x30, 0x40];
    let mut base = original.clone();
    let patches = vec![
        BinaryPatch::new("earlier", 0, vec![0xAA]),
        BinaryPatch::replace("literal", 2, vec![0xFF, 0x40], vec![0xBB, 0xCC]),
    ];
    let err = apply_patches(&mut base, &patches).unwrap_err();
    assert!(err.to_string().contains("source mismatch"));
    assert_eq!(base, original, "preflight failure must not partially write");
}

#[test]
fn expected_replacement_requires_equal_lengths() {
    let mut base = vec![0u8; 4];
    let patch = BinaryPatch::replace("literal", 0, vec![0, 0], vec![1]);
    let err = apply_patches(&mut base, &[patch]).unwrap_err();
    assert!(err.to_string().contains("expected 2 source bytes"));
}

#[test]
fn find_free_space_finds_zero_run() {
    let mut base = vec![0u8; 0x100];
    // Plant a 50-byte 0x00 run starting at 0x40 inside an otherwise
    // 0xAA-stained region.
    base.fill(0xAA);
    base[0x40..0x40 + 50].fill(0x00);
    let off = find_free_space(&base, 0x00, 0x100, 32, 0x00).unwrap();
    assert_eq!(off, 0x40);
}

#[test]
fn find_free_space_returns_none_when_no_run() {
    let mut base = vec![0xAAu8; 0x100];
    // 31-byte run is shorter than min_bytes=32.
    base[0x40..0x40 + 31].fill(0x00);
    assert!(find_free_space(&base, 0x00, 0x100, 32, 0x00).is_none());
}

#[test]
fn find_free_space_picks_first_eligible() {
    let mut base = vec![0xAAu8; 0x100];
    // Two runs: 50 bytes of 0xFF at 0x10 and 100 bytes at 0x80.
    base[0x10..0x10 + 50].fill(0xFF);
    base[0x80..0x80 + 100].fill(0xFF);
    let off = find_free_space(&base, 0x00, 0x100, 32, 0xFF).unwrap();
    assert_eq!(off, 0x10);
}
