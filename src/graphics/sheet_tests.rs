use super::*;

fn solid_tile(value: u8, w: usize, h: usize) -> Vec<u8> {
    vec![value; w * h]
}

#[test]
fn output_size_two_tiles_one_row() {
    let layout = SheetLayout::for_bg(4, 1);
    assert_eq!(layout.output_size(2), (4 * 8, 8));
}

#[test]
fn output_size_two_full_rows() {
    let layout = SheetLayout::for_bg(4, 1);
    assert_eq!(layout.output_size(8), (4 * 8, 2 * 8));
}

#[test]
fn output_size_partial_row_rounds_up() {
    let layout = SheetLayout::for_bg(4, 1);
    // 5 tiles → 2 rows even though row 2 has only 1 tile.
    assert_eq!(layout.output_size(5), (4 * 8, 2 * 8));
}

#[test]
fn scale_multiplies_dimensions() {
    let layout = SheetLayout::for_bg(2, 3);
    assert_eq!(layout.output_size(2), (2 * 8 * 3, 8 * 3));
}

#[test]
fn sprite_layout_uses_16px_tiles() {
    let layout = SheetLayout::for_sprite(4, 1);
    assert_eq!(layout.output_size(4), (4 * 16, 16));
}

/// 4 tiles laid out 2x2 with grayscale palette: each tile filled with index 1
/// (= RGB 16,16,16). Verify all pixels are RGBA(16,16,16,255).
#[test]
fn pack_rgba_solid_grayscale() {
    let layout = SheetLayout::for_bg(2, 1);
    let palette = Palette::grayscale();
    let tiles = vec![
        solid_tile(1, 8, 8),
        solid_tile(1, 8, 8),
        solid_tile(1, 8, 8),
        solid_tile(1, 8, 8),
    ];
    let buf = pack_rgba(&tiles, layout, &palette);
    assert_eq!(buf.len(), 16 * 16 * 4);
    for px in buf.chunks_exact(4) {
        assert_eq!(px, &[16, 16, 16, 255]);
    }
}

/// Verify tile placement: tile 0 = colour 1, tile 1 = colour 2, then tile 2
/// wraps to row 1 col 0. Sample one pixel from each tile.
#[test]
fn pack_rgba_tile_placement() {
    let layout = SheetLayout::for_bg(2, 1);
    let palette = Palette::grayscale();
    let tiles = vec![
        solid_tile(1, 8, 8),
        solid_tile(2, 8, 8),
        solid_tile(3, 8, 8),
    ];
    let buf = pack_rgba(&tiles, layout, &palette);

    let stride = 16 * 4;

    // Tile 0 at (0, 0): pixel (4, 4) → grayscale 1 = 16.
    let off = 4 * stride + 4 * 4;
    assert_eq!(&buf[off..off + 4], &[16, 16, 16, 255]);

    // Tile 1 at (8, 0): pixel (12, 4) → grayscale 2 = 32.
    let off = 4 * stride + 12 * 4;
    assert_eq!(&buf[off..off + 4], &[32, 32, 32, 255]);

    // Tile 2 at (0, 8): pixel (4, 12) → grayscale 3 = 48.
    let off = 12 * stride + 4 * 4;
    assert_eq!(&buf[off..off + 4], &[48, 48, 48, 255]);
}

/// Scale=2 doubles every pixel — sample pairs at the same coordinate group.
#[test]
fn pack_rgba_scale_two() {
    let layout = SheetLayout::for_bg(1, 2);
    let palette = Palette::grayscale();

    // Tile with a single colour-7 pixel at (0, 0), rest = 0.
    let mut tile = vec![0u8; 64];
    tile[0] = 7;
    let buf = pack_rgba(&[tile], layout, &palette);

    // Output is 16x16 (8 * 2 = 16 each).
    assert_eq!(buf.len(), 16 * 16 * 4);
    let stride = 16 * 4;
    let v = 7 * 16;
    // The 2x2 block at (0,0)..(1,1) should be colour 7, neighbours = 0.
    for y in 0..2 {
        for x in 0..2 {
            let off = y * stride + x * 4;
            assert_eq!(&buf[off..off + 4], &[v, v, v, 255], "({x},{y})");
        }
    }
    // Pixel (2, 0) is in the next 2x2 block → colour 0.
    let off = 2 * 4;
    assert_eq!(&buf[off..off + 4], &[0, 0, 0, 255]);
}

#[test]
fn render_sheet_writes_png() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("sheet.png");

    let layout = SheetLayout::for_bg(2, 1);
    let palette = Palette::grayscale();
    let tiles = vec![solid_tile(1, 8, 8), solid_tile(2, 8, 8)];

    let (w, h) = render_sheet(&tiles, layout, &palette, &out).unwrap();
    assert_eq!((w, h), (16, 8));

    let data = std::fs::read(&out).unwrap();
    assert!(data.len() > 8, "PNG too short");
    assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n");
}
