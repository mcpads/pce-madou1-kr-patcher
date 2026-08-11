use super::*;

/// All-zero input → every pixel is index 0.
#[test]
fn all_zero_tile_is_all_zero() {
    let raw = [0u8; 32];
    let tile = decode_bg_tile(&raw);
    assert_eq!(tile, [0u8; 64]);
}

/// All-`0xFF` input → every pixel is index 15 (all four planes = 1).
#[test]
fn all_ff_tile_is_all_fifteen() {
    let raw = [0xFFu8; 32];
    let tile = decode_bg_tile(&raw);
    assert_eq!(tile, [15u8; 64]);
}

/// Solid color 5 = planes 0 and 2 set, planes 1 and 3 clear.
/// → bytes 0..16 alternating $FF/$00 (plane0 set, plane1 clear),
///    bytes 16..32 alternating $FF/$00 (plane2 set, plane3 clear).
#[test]
fn solid_color_five() {
    let mut raw = [0u8; 32];
    for y in 0..8 {
        raw[2 * y] = 0xFF; // plane 0 = 1
        raw[2 * y + 1] = 0x00; // plane 1 = 0
        raw[16 + 2 * y] = 0xFF; // plane 2 = 1
        raw[16 + 2 * y + 1] = 0x00; // plane 3 = 0
    }
    let tile = decode_bg_tile(&raw);
    assert_eq!(tile, [5u8; 64]);
}

/// MSB-first bit ordering: byte $80 in plane 0 → leftmost pixel sets bit 0.
#[test]
fn left_pixel_is_msb() {
    let mut raw = [0u8; 32];
    raw[0] = 0x80; // line 0, plane 0: only bit 7 → x=0
    let tile = decode_bg_tile(&raw);
    assert_eq!(tile[0], 1, "leftmost pixel of line 0 should be color 1");
    // x 는 픽셀 좌표 의미 + 에러 메시지에 들어가므로 인덱스 그대로 사용.
    #[allow(clippy::needless_range_loop)]
    for x in 1..8 {
        assert_eq!(tile[x], 0, "pixel ({x}, 0) should be 0");
    }
}

/// Right-edge pixel (x=7) corresponds to bit 0 of the plane byte.
#[test]
fn right_pixel_is_lsb() {
    let mut raw = [0u8; 32];
    raw[16] = 0x01; // line 0, plane 2: only bit 0 → x=7
    let tile = decode_bg_tile(&raw);
    assert_eq!(
        tile[7], 4,
        "rightmost pixel of line 0 should be color 4 (plane2)"
    );
    // x 는 픽셀 좌표 의미를 가지므로 인덱스 그대로 사용.
    #[allow(clippy::needless_range_loop)]
    for x in 0..7 {
        assert_eq!(tile[x], 0);
    }
}

/// Verify each plane independently contributes its weight (1, 2, 4, 8).
#[test]
fn each_plane_independent_weights() {
    // Set only plane 0 across the first scanline.
    let mut raw = [0u8; 32];
    raw[0] = 0xFF;
    let tile = decode_bg_tile(&raw);
    assert_eq!(&tile[..8], &[1u8; 8]);

    // Plane 1 only.
    let mut raw = [0u8; 32];
    raw[1] = 0xFF;
    let tile = decode_bg_tile(&raw);
    assert_eq!(&tile[..8], &[2u8; 8]);

    // Plane 2 only.
    let mut raw = [0u8; 32];
    raw[16] = 0xFF;
    let tile = decode_bg_tile(&raw);
    assert_eq!(&tile[..8], &[4u8; 8]);

    // Plane 3 only.
    let mut raw = [0u8; 32];
    raw[17] = 0xFF;
    let tile = decode_bg_tile(&raw);
    assert_eq!(&tile[..8], &[8u8; 8]);
}

/// Each scanline maps to its correct row in the output.
#[test]
fn scanlines_map_to_rows() {
    let mut raw = [0u8; 32];
    // Light up plane 0 only on line 3.
    raw[2 * 3] = 0xFF;
    let tile = decode_bg_tile(&raw);
    for y in 0..8 {
        for x in 0..8 {
            let expected = if y == 3 { 1 } else { 0 };
            assert_eq!(tile[y * 8 + x], expected, "y={y} x={x}");
        }
    }
}

/// Decoding several tiles in a row is well-formed.
#[test]
fn decode_many_tiles() {
    let mut raw = vec![0u8; 64];
    raw[0] = 0xFF; // tile 0, line 0, plane 0 — colour 1 across the row
    raw[32 + 16] = 0xFF; // tile 1, line 0, plane 2 — colour 4 across the row

    let tiles = decode_bg_tiles(&raw);
    assert_eq!(tiles.len(), 2);
    assert_eq!(&tiles[0][..8], &[1u8; 8]);
    assert_eq!(&tiles[1][..8], &[4u8; 8]);
}
