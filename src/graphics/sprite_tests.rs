use super::*;

#[test]
fn all_zero_sprite() {
    let raw = [0u8; SPRITE_BYTES];
    assert_eq!(decode_sprite(&raw), [0u8; 256]);
}

#[test]
fn all_ff_sprite_is_color_15() {
    let raw = [0xFFu8; SPRITE_BYTES];
    assert_eq!(decode_sprite(&raw), [15u8; 256]);
}

/// Plane 0 entirely set across all 16 lines → every pixel = 1.
#[test]
fn plane_zero_only() {
    let mut raw = [0u8; SPRITE_BYTES];
    for byte in raw.iter_mut().take(32) {
        *byte = 0xFF;
    }
    assert_eq!(decode_sprite(&raw), [1u8; 256]);
}

/// Plane 3 entirely set → every pixel = 8.
#[test]
fn plane_three_only() {
    let mut raw = [0u8; SPRITE_BYTES];
    for byte in raw[96..128].iter_mut() {
        *byte = 0xFF;
    }
    assert_eq!(decode_sprite(&raw), [8u8; 256]);
}

/// Left/right halves are stored as a u16 little-endian word per line:
/// byte at offset `2*y + 1` (the *high* byte) covers pixels 0..=7 (left,
/// MSB = x=0); byte at offset `2*y` (the *low* byte) covers pixels
/// 8..=15 (right, MSB = x=8). Reference: `PceSpritePattern.cpp`.
///
/// Asymmetric pattern catches future left↔right swaps:
///  - raw[0] (right half) = 0xC0 → bits 7,6 set → x=8, x=9
///  - raw[1] (left half)  = 0x40 → bit 6 set    → x=1
#[test]
fn left_right_split() {
    let mut raw = [0u8; SPRITE_BYTES];
    raw[0] = 0xC0;
    raw[1] = 0x40;
    let out = decode_sprite(&raw);
    let line0: Vec<u8> = (0..16).map(|x| out[x]).collect();
    let expected: Vec<u8> = vec![0, 1, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0];
    assert_eq!(line0, expected, "line 0 mismatch (left/right swap?)");
}

/// `0x8001` MSB+LSB pair: leftmost (x=0) and rightmost (x=15) set.
#[test]
fn extreme_corners() {
    let mut raw = [0u8; SPRITE_BYTES];
    // u16 LE word with bit 15 (x=0) and bit 0 (x=15) set:
    //   high byte = 0x80, low byte = 0x01
    raw[0] = 0x01; // low  byte → right half MSB-shifted, x=15
    raw[1] = 0x80; // high byte → left  half MSB,         x=0
    let out = decode_sprite(&raw);
    assert_eq!(out[0], 1, "leftmost pixel should be color 1");
    // x 는 픽셀 좌표 의미 + 에러 메시지에 들어가므로 인덱스 그대로 사용.
    #[allow(clippy::needless_range_loop)]
    for x in 1..15 {
        assert_eq!(out[x], 0, "({x},0) should be 0");
    }
    assert_eq!(out[15], 1, "rightmost pixel should be color 1");
}
