//! Catalog and op-code metadata sanity tests.

use super::*;

#[test]
fn catalog_has_22_regions() {
    assert_eq!(REGIONS.len(), 22);
    for (idx, region) in REGIONS.iter().enumerate() {
        assert_eq!(region.id as usize, idx, "regions must be ordered by id");
    }
}

#[test]
fn pointer_table_offsets_are_inside_header_page() {
    // The header page is 0x16000..0x18000 (8 KiB). Region 21 lives outside
    // that page (its low/high arrays land at file offset 0x1AFB6+8 = 0x1AFBE,
    // i.e. a payload page) — that is intentional in the reference tool too.
    for region in REGIONS.iter().filter(|r| r.id <= 17) {
        assert!(
            region.pointer_table_offset >= SCRIPT_PAGE_BASE_OFFSET
                && region.pointer_table_offset < SCRIPT_PAGE_BASE_OFFSET + REGION_PAGE_SIZE,
            "region {} pointer table {:#X} outside header page",
            region.id,
            region.pointer_table_offset
        );
    }
}

#[test]
fn region0_matches_reference_call() {
    // readPointerTable(ifs, scriptPageBaseOffset + 0x2E3, 189);
    let r = region_meta(0).unwrap();
    assert_eq!(r.pointer_table_offset, SCRIPT_PAGE_BASE_OFFSET + 0x2E3);
    assert_eq!(r.count, 189);
    assert_eq!(r.section_base, 0x18000);
    assert_eq!(r.pointer_base, 0x8000);
}

#[test]
fn region2_uses_alt_section_base() {
    // RegionInfo region2Info(2, 0x1C000, 0x8000); — only region with the
    // 0x1C000 payload page in the reference.
    let r = region_meta(2).unwrap();
    assert_eq!(r.section_base, 0x1C000);
}

#[test]
fn region21_uses_late_pointer_table() {
    let r = region_meta(21).unwrap();
    // 0x16000 + 0x4FB6 = 0x1AFB6.
    assert_eq!(r.pointer_table_offset, 0x1AFB6);
    assert_eq!(r.count, 8);
}

#[test]
fn resolve_subtracts_pointer_base_and_adds_section_base() {
    let r = region_meta(0).unwrap();
    // Pointer 0x8000 -> file offset 0x18000.
    assert_eq!(r.resolve(0x8000), 0x18000);
    // Pointer 0x9234 -> 0x18000 + 0x1234.
    assert_eq!(r.resolve(0x9234), 0x18000 + 0x1234);
    // Region 2 has section_base 0x1C000.
    let r2 = region_meta(2).unwrap();
    assert_eq!(r2.resolve(0x8001), 0x1C001);
}

#[test]
fn op_arity_matches_reference() {
    // From C++ numOpParamWords: delay/25..2B/30/32 = 1, jump/31 = 2.
    assert_eq!(op_arity(0x04), 1, "delay");
    for b in 0x25..=0x2B {
        assert_eq!(op_arity(b), 1, "op {b:#X}");
    }
    assert_eq!(op_arity(0x30), 1);
    assert_eq!(op_arity(0x32), 1);
    assert_eq!(op_arity(0x2C), 2, "jump");
    assert_eq!(op_arity(0x31), 2);
    // Spot check: zero-arity ops.
    for b in [0x00, 0x03, 0x07, 0x0A, 0x18, 0x1D, 0x22] {
        assert_eq!(op_arity(b), 0, "op {b:#X} should be zero-arity");
    }
}

#[test]
fn op_name_round_trip() {
    assert_eq!(op_name(0x00), Some("leftbox"));
    assert_eq!(op_name(0x03), Some("br"));
    assert_eq!(op_name(0x0A), Some("end"));
    assert_eq!(op_name(0x1D), Some("color"));
    assert_eq!(op_name(0x32), Some("op32"));
    // Out-of-range values are not opcodes.
    assert_eq!(op_name(0x33), None);
    assert_eq!(op_name(0x80), None);
    assert_eq!(op_name(0xFF), None);
}

#[test]
fn op_is_terminator_only_end() {
    assert!(op_is_terminator(0x0A));
    for b in 0u8..=0x32 {
        if b != 0x0A {
            assert!(!op_is_terminator(b), "op {b:#X} should not terminate");
        }
    }
}

#[test]
fn max_op_byte_is_0x32() {
    assert_eq!(MAX_OP_BYTE, 0x32);
    assert!(op_name(MAX_OP_BYTE).is_some());
    assert!(op_name(MAX_OP_BYTE + 1).is_none());
}
