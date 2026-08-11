use super::*;
use crate::graphics::encode::RgbaImage;

/// Build an `w×h` RGBA image, painting `(x,y)` opaque grayscale via `f` — `None`
/// leaves the pixel transparent.
fn make_img(w: usize, h: usize, f: impl Fn(usize, usize) -> Option<u8>) -> RgbaImage {
    let mut data = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            if let Some(v) = f(x, y) {
                let o = (y * w + x) * 4;
                data[o] = v;
                data[o + 1] = v;
                data[o + 2] = v;
                data[o + 3] = 0xFF;
            }
        }
    }
    RgbaImage {
        width: w,
        height: h,
        data,
    }
}

#[test]
fn fully_transparent_yields_empty_block() {
    let img = make_img(256, 32, |_, _| None);
    let block = encode_sprite_block(&img, 0, 0);
    assert_eq!(block, vec![0u8]); // just a zero count
    assert!(decode_sprite_block(&block).unwrap().is_empty());
}

#[test]
fn single_cell_size_and_position() {
    // One opaque white pixel at (20, 5): bbox is 1×1 → one 16×16 pattern whose
    // origin is the bbox corner (20, 5).
    let img = make_img(256, 32, |x, y| (x == 20 && y == 5).then_some(0xFF));
    let block = encode_sprite_block(&img, 0, 0);
    // 1 count byte + 1×128 pattern + 1×2 attrs
    assert_eq!(block.len(), 1 + 128 + 2);
    assert_eq!(block[0], 1);
    let pats = decode_sprite_block(&block).unwrap();
    assert_eq!(pats.len(), 1);
    assert_eq!(pats[0].x, 20);
    assert_eq!(pats[0].y, 5 + SUBTITLE_Y_BASE as u8); // fixed +64 on y
    // white (0xFF) → luminance high nibble 0xF at the pattern-local pixel (0,0)
    assert_eq!(pats[0].indices[0], 0x0F);
}

#[test]
fn offsets_shift_stored_positions() {
    let img = make_img(256, 32, |x, y| (x == 40 && y == 10).then_some(0xFF));
    let block = encode_sprite_block(&img, 3, -8);
    let pats = decode_sprite_block(&block).unwrap();
    assert_eq!(pats[0].x, (40i32 + 3) as u8);
    assert_eq!(pats[0].y, (10i32 - 8 + 64) as u8);
}

#[test]
fn empty_interior_cells_are_skipped() {
    // Two opaque pixels 32 px apart on the same row: bbox spans 3 cells wide
    // (cols 0,1,2) but the middle cell is empty and must be dropped.
    let img = make_img(256, 32, |x, y| {
        ((x == 0 || x == 32) && y == 0).then_some(0xFF)
    });
    let block = encode_sprite_block(&img, 0, 0);
    let pats = decode_sprite_block(&block).unwrap();
    assert_eq!(pats.len(), 2);
    assert_eq!(pats[0].x, 0);
    assert_eq!(pats[1].x, 32);
}

#[test]
fn luminance_quantises_to_high_nibble() {
    // grayscale values map to their high nibble; 0x80 → 8, 0x1F → 1, 0xFF → 15.
    for (lum, idx) in [(0x00u8, 0u8), (0x1F, 1), (0x80, 8), (0xF0, 15), (0xFF, 15)] {
        // a non-zero-alpha pixel is required to keep the cell (lum 0 with alpha
        // still counts as present), so pair it with a white anchor pixel.
        let img = make_img(16, 16, |x, y| {
            if x == 0 && y == 0 {
                Some(lum)
            } else if x == 1 && y == 0 {
                Some(0xFF)
            } else {
                None
            }
        });
        let pats = decode_sprite_block(&encode_sprite_block(&img, 0, 0)).unwrap();
        assert_eq!(pats[0].indices[0], idx, "lum {lum:#04x}");
    }
}

#[test]
fn round_trips_multi_cell_indices() {
    // A patch covering two horizontal cells with a deterministic ramp.
    let img = make_img(32, 16, |x, _| Some(((x * 8) & 0xF0) as u8 | 0x0F));
    let block = encode_sprite_block(&img, 0, 0);
    let pats = decode_sprite_block(&block).unwrap();
    assert_eq!(pats.len(), 2);
    // re-encode the decoded indices and confirm byte identity of the block.
    let mut rebuilt = Vec::new();
    rebuilt.push(pats.len() as u8);
    for p in &pats {
        rebuilt.extend_from_slice(&crate::graphics::encode::encode_sprite(&p.indices));
    }
    for p in &pats {
        rebuilt.push(p.x);
        rebuilt.push(p.y);
    }
    assert_eq!(rebuilt, block);
}

#[test]
fn scanline_peak_counts_only_overlapping_rows() {
    let img = make_img(48, 32, |x, y| {
        (x < 16 || (y < 16 && x >= 32)).then_some(0xFF)
    });
    let block = encode_sprite_block(&img, 0, 0);
    assert_eq!(block[0], 3);
    assert_eq!(spriteblock_scanline_peak(&block).unwrap(), 2);
}
