use super::*;

#[test]
fn black_is_zero() {
    assert_eq!(pce_color_to_rgb(0), (0, 0, 0));
}

#[test]
fn white_is_max_each_channel() {
    // All three channels = 0b111.
    let word = 0b111_111_111;
    assert_eq!(pce_color_to_rgb(word), (255, 255, 255));
}

/// Pure green = G channel only (bits 6..=8 set, rest clear).
#[test]
fn pure_green() {
    let word = 0b111_000_000;
    assert_eq!(pce_color_to_rgb(word), (0, 255, 0));
}

/// Pure red = R channel only (bits 3..=5 set).
#[test]
fn pure_red() {
    let word = 0b000_111_000;
    assert_eq!(pce_color_to_rgb(word), (255, 0, 0));
}

/// Pure blue = B channel only (bits 0..=2 set).
#[test]
fn pure_blue() {
    let word = 0b000_000_111;
    assert_eq!(pce_color_to_rgb(word), (0, 0, 255));
}

/// Mid-channel values map predictably (3 → ~109 = 3*255/7).
#[test]
fn midrange_channel() {
    let word = 0b000_011_000; // R = 3
    let (r, g, b) = pce_color_to_rgb(word);
    assert_eq!(r, 109);
    assert_eq!(g, 0);
    assert_eq!(b, 0);
}

#[test]
fn grayscale_palette_steps() {
    let pal = Palette::grayscale();
    assert_eq!(pal.rgb(0), (0, 0, 0));
    assert_eq!(pal.rgb(1), (16, 16, 16));
    assert_eq!(pal.rgb(15), (240, 240, 240));
}

#[test]
fn from_pce_bytes_roundtrip() {
    // 16 colours: i'th colour has B = i & 7, R = 0, G = 0.
    let mut bytes = [0u8; 32];
    for i in 0..16 {
        let word = (i as u16) & 0b111;
        bytes[i * 2] = word as u8;
        bytes[i * 2 + 1] = (word >> 8) as u8;
    }
    let pal = Palette::from_pce_bytes(&bytes).unwrap();
    for i in 0..16 {
        let b = (i & 7) * 255 / 7;
        assert_eq!(pal.rgb(i as u8), (0, 0, b as u8), "colour {i}");
    }
}

#[test]
fn from_pce_bytes_rejects_wrong_size() {
    assert!(Palette::from_pce_bytes(&[0u8; 16]).is_err());
    assert!(Palette::from_pce_bytes(&[0u8; 31]).is_err());
    assert!(Palette::from_pce_bytes(&[0u8; 33]).is_err());
}

/// Index out of range saturates rather than panicking.
#[test]
fn rgb_clamps_index() {
    let pal = Palette::grayscale();
    assert_eq!(pal.rgb(15), pal.rgb(99));
}
