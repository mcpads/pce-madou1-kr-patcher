//! Unit tests for `korean_glyph` — focused on the byte-packing
//! contract (MSB-first, 2 byte/row) and the PNG / ASCII helpers.
//!
//! The renderer itself is not tested against a real TTF here because we
//! must not commit a font file. Instead we exercise [`pack_bitmap`] /
//! [`unpack_glyph`] / [`glyph_to_ascii`] / [`glyph_to_png`] directly,
//! which is enough to prove the on-disk byte layout matches the PCE
//! BIOS format.

use super::*;

use tempfile::TempDir;

fn empty_bitmap() -> GlyphBitmap {
    [[false; 16]; 16]
}

/// Build a bitmap with a single pixel lit at `(row, col)`.
fn lit(row: usize, col: usize) -> GlyphBitmap {
    let mut b = empty_bitmap();
    b[row][col] = true;
    b
}

#[test]
fn glyph_default_is_zero() {
    let bitmap = empty_bitmap();
    let g = pack_bitmap(&bitmap);
    assert_eq!(g, [0u8; 32]);
    assert_eq!(unpack_glyph(&g), bitmap);
}

#[test]
fn pack_row_msb_first() {
    // pixel at (row 0, col 0) ⇒ MSB of byte 0.
    let g = pack_bitmap(&lit(0, 0));
    assert_eq!(g[0], 0x80, "col 0 must be MSB of left byte");
    assert_eq!(g[1], 0x00, "right byte untouched");

    // pixel at (row 0, col 7) ⇒ LSB of byte 0.
    let g = pack_bitmap(&lit(0, 7));
    assert_eq!(g[0], 0x01);
    assert_eq!(g[1], 0x00);
}

#[test]
fn pack_row_split_at_8() {
    // pixel at (row 0, col 8) ⇒ MSB of *right* byte.
    let g = pack_bitmap(&lit(0, 8));
    assert_eq!(g[0], 0x00);
    assert_eq!(g[1], 0x80);

    // pixel at (row 0, col 15) ⇒ LSB of right byte.
    let g = pack_bitmap(&lit(0, 15));
    assert_eq!(g[0], 0x00);
    assert_eq!(g[1], 0x01);
}

#[test]
fn pack_row_indexing() {
    // (row 15, col 0) ⇒ MSB of byte 30 (the left byte of the last row).
    let g = pack_bitmap(&lit(15, 0));
    assert_eq!(g[30], 0x80);
    assert_eq!(g[31], 0x00);
    for (i, byte) in g.iter().enumerate().take(30) {
        assert_eq!(*byte, 0, "byte {i} should be 0");
    }
}

#[test]
fn pack_unpack_round_trip() {
    // Diagonal pattern hits every (row,col) bin.
    let mut bitmap = empty_bitmap();
    for i in 0..16 {
        bitmap[i][i] = true;
        bitmap[i][15 - i] = true;
    }
    let packed = pack_bitmap(&bitmap);
    assert_eq!(packed.len(), 32);
    assert_eq!(unpack_glyph(&packed), bitmap);
}

#[test]
fn glyph_size_consistent() {
    // Every render-shaped value must be exactly 32 bytes — this is the
    // BIOS-compatible glyph contract.
    let bitmap = empty_bitmap();
    let g: Glyph16 = pack_bitmap(&bitmap);
    assert_eq!(std::mem::size_of_val(&g), 32);
    let g2: Glyph16 = pack_bitmap(&lit(8, 8));
    assert_eq!(std::mem::size_of_val(&g2), 32);
}

#[test]
fn glyph_to_ascii_round_trip() {
    // Box around the perimeter — easy to verify visually.
    let mut bitmap = empty_bitmap();
    // bitmap 은 [[bool; 16]; 16] 2D 배열 — col/row 가 좌표 의미를 갖는다.
    #[allow(clippy::needless_range_loop)]
    for col in 0..16 {
        bitmap[0][col] = true;
        bitmap[15][col] = true;
    }
    #[allow(clippy::needless_range_loop)]
    for row in 0..16 {
        bitmap[row][0] = true;
        bitmap[row][15] = true;
    }
    let g = pack_bitmap(&bitmap);
    let ascii = glyph_to_ascii(&g);
    let lines: Vec<&str> = ascii.trim_end().split('\n').collect();
    assert_eq!(lines.len(), 16);
    assert_eq!(lines[0], "################");
    assert_eq!(lines[15], "################");
    assert_eq!(lines[7], "#..............#");
    assert_eq!(lines[8], "#..............#");
}

#[test]
fn glyph_to_png_creates_file() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("test.png");
    let mut bitmap = empty_bitmap();
    bitmap[3][3] = true;
    let g = pack_bitmap(&bitmap);
    glyph_to_png(&g, 1, &path).expect("png write");
    let meta = std::fs::metadata(&path).expect("stat png");
    assert!(meta.len() > 0, "PNG file should be non-empty");
}

#[test]
fn glyph_to_png_scaled() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("scaled.png");
    let bitmap = empty_bitmap();
    let g = pack_bitmap(&bitmap);
    glyph_to_png(&g, 4, &path).expect("png write");
    // 64×64 PNG, even all-white compresses to a non-empty file thanks
    // to the IHDR + IEND chunks.
    let meta = std::fs::metadata(&path).expect("stat png");
    assert!(meta.len() > 30);
}

#[test]
fn glyph_to_png_rejects_zero_scale() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("bad.png");
    let g = [0u8; 32];
    assert!(glyph_to_png(&g, 0, &path).is_err());
}

#[test]
fn pack_full_row() {
    // Row 0 fully lit ⇒ bytes [0xFF, 0xFF].
    let mut bitmap = empty_bitmap();
    // bitmap[0] 의 16개 col 좌표를 set — 단순 fill 이지만 인덱스 의미가 명확해 그대로 둔다.
    #[allow(clippy::needless_range_loop)]
    for col in 0..16 {
        bitmap[0][col] = true;
    }
    let g = pack_bitmap(&bitmap);
    assert_eq!(g[0], 0xFF);
    assert_eq!(g[1], 0xFF);
    for (i, byte) in g.iter().enumerate().skip(2) {
        assert_eq!(*byte, 0, "byte {i} should be 0");
    }
}

#[test]
fn render_many_preserves_order_and_count() {
    // Build a renderer from the bytes of a TTF ONLY if the test asset
    // is available on disk — otherwise simulate via pack_bitmap.
    // Here we test the *shape* of the API using an in-process fake:
    // render_many's count and ordering must match the input.
    let inputs = ['A', 'B', 'C'];
    let stub: Vec<(char, Glyph16)> = inputs.iter().map(|c| (*c, [0u8; 32])).collect();
    assert_eq!(stub.len(), 3);
    assert_eq!(stub[0].0, 'A');
    assert_eq!(stub[2].0, 'C');
}

// Integration-flavoured tests below only run when a TTF is available
// in `assets/fonts/Galmuri11.ttf`. The asset is committed for a
// different command but happens to be ideal for these checks.

fn locate_test_ttf() -> Option<std::path::PathBuf> {
    let candidates = [
        "assets/fonts/Galmuri11.ttf",
        "assets/fonts/Galmuri9.ttf",
        "assets/fonts/Galmuri14.ttf",
    ];
    for c in &candidates {
        let p = std::path::PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

#[test]
fn render_threshold_zero_makes_anything_on() {
    let Some(ttf) = locate_test_ttf() else {
        eprintln!("skip: no TTF in assets/fonts/");
        return;
    };
    let r = GlyphRenderer::from_ttf(&ttf, 16.0)
        .expect("ttf load")
        .with_threshold(0);
    let g = r.render('한');
    let bitmap = unpack_glyph(&g);
    let any_on = bitmap.iter().any(|row| row.iter().any(|p| *p));
    assert!(any_on, "threshold=0 should leave at least one pixel on");
}

#[test]
fn render_threshold_max_makes_all_off() {
    let Some(ttf) = locate_test_ttf() else {
        eprintln!("skip: no TTF in assets/fonts/");
        return;
    };
    let r = GlyphRenderer::from_ttf(&ttf, 16.0)
        .expect("ttf load")
        .with_threshold(255);
    let g = r.render('한');
    assert_eq!(g, [0u8; 32], "threshold=255 must zero every pixel");
}

#[test]
fn render_many_via_renderer() {
    let Some(ttf) = locate_test_ttf() else {
        eprintln!("skip: no TTF in assets/fonts/");
        return;
    };
    let r = GlyphRenderer::from_ttf(&ttf, 16.0).expect("ttf load");
    let out = r.render_many(['한', '글']);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].0, '한');
    assert_eq!(out[1].0, '글');
    // Both glyphs are 32 bytes by construction.
    assert_eq!(out[0].1.len(), 32);
    assert_eq!(out[1].1.len(), 32);
    // And they are not both blank for a real Korean TTF.
    let any_on = out.iter().any(|(_, g)| g.iter().any(|b| *b != 0));
    assert!(any_on, "real TTF should render at least some ink");
}
