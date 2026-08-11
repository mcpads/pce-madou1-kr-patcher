use super::*;
use crate::graphics::palette::{Palette, rgb_to_pce_native};
use crate::graphics::tile::{decode_bg_tile, encode_bg_tile};

#[test]
fn bg_tile_round_trips() {
    // A tile using all 16 indices in a deterministic pattern.
    let mut tile = [0u8; 64];
    for (i, p) in tile.iter_mut().enumerate() {
        *p = (i % 16) as u8;
    }
    let bytes = encode_bg_tile(&tile);
    assert_eq!(decode_bg_tile(&bytes), tile);
}

#[test]
fn quantize_round_trips_canonical_levels() {
    // The eight canonical VCE levels (c*255/7) must quantise back to 0..=7.
    for level in 0u16..8 {
        let c = (level * 255 / 7) as u8;
        // grey: r=g=b=c → native g<<6|r<<3|b with each == level
        let native = rgb_to_pce_native(c, c, c);
        assert_eq!(native, (level << 6) | (level << 3) | level);
    }
}

#[test]
fn match_index_exact_and_transparency() {
    // palette: 0 = black, 1 = pure blue level5 (native 0x005), 2 = white (0x1FF)
    let mut native = [0u16; 16];
    native[1] = 0x005;
    native[2] = 0x1FF;
    let mut colors = [(0u8, 0u8, 0u8); 16];
    colors[1] = (0, 0, 182);
    colors[2] = (255, 255, 255);
    let pal = Palette { colors, native };

    // transparent → 0 regardless of rgb
    assert_eq!(pal.match_index(255, 255, 255, 0, true), Some(0));
    // opaque blue (0,0,182) → level5 blue → index 1
    assert_eq!(pal.match_index(0, 0, 182, 255, true), Some(1));
    // opaque white → index 2
    assert_eq!(pal.match_index(255, 255, 255, 255, true), Some(2));
    // unmatched opaque colour → None
    assert_eq!(pal.match_index(255, 0, 0, 255, true), None);
}

#[test]
fn sprite_round_trips() {
    use crate::graphics::sprite::decode_sprite;
    let mut sprite = [0u8; 256];
    for (i, p) in sprite.iter_mut().enumerate() {
        *p = ((i * 7 + i / 16) % 16) as u8;
    }
    let bytes = encode_sprite(&sprite);
    assert_eq!(decode_sprite(&bytes), sprite);
}

#[test]
fn encode_tilemap_dedup_and_bat() {
    // one palette line: 0=black, 2=white
    let line = {
        let mut native = [0u16; 16];
        native[2] = 0x1FF;
        let mut colors = [(0u8, 0u8, 0u8); 16];
        colors[2] = (255, 255, 255);
        Palette { colors, native }
    };
    // 16x8 image = two 8x8 tiles: left all-white, right all-black.
    let mut data = vec![0u8; 16 * 8 * 4];
    for y in 0..8 {
        for x in 0..8 {
            let o = (y * 16 + x) * 4;
            data[o] = 255;
            data[o + 1] = 255;
            data[o + 2] = 255;
            data[o + 3] = 255;
        }
    }
    // right half stays (0,0,0,255) = black opaque → index 0
    for p in data.chunks_mut(4) {
        if p[3] == 0 {
            p[3] = 255;
        }
    }
    let img = RgbaImage {
        width: 16,
        height: 8,
        data,
    };
    let (map, tiles) = encode_tilemap(&img, &[line], 0x100, false, 0x800).unwrap();
    assert_eq!(map.len(), 2 * 2); // two cells, 2 bytes each
    assert_eq!(tiles.len(), 2 * 32); // two unique tiles
    // BAT entries little-endian (palette 0 << 12) | (index + 0x100)
    let e0 = u16::from_le_bytes([map[0], map[1]]);
    let e1 = u16::from_le_bytes([map[2], map[3]]);
    assert_eq!(e0 & 0x0FFF, 0x100); // first unique tile → index 0 + loadAddr
    assert_eq!(e1 & 0x0FFF, 0x101); // second unique tile
}

#[test]
fn encode_linear_two_tiles() {
    // 16x8 image, two 8x8 tiles side by side, one per row (patterns_per_row=2).
    let pal = {
        let mut native = [0u16; 16];
        native[2] = 0x1FF; // white
        let mut colors = [(0u8, 0u8, 0u8); 16];
        colors[2] = (255, 255, 255);
        Palette { colors, native }
    };
    // left tile all white, right tile all transparent
    let mut data = vec![0u8; 16 * 8 * 4];
    for y in 0..8 {
        for x in 0..8 {
            let o = (y * 16 + x) * 4;
            data[o] = 255;
            data[o + 1] = 255;
            data[o + 2] = 255;
            data[o + 3] = 255;
        }
    }
    let img = RgbaImage {
        width: 16,
        height: 8,
        data,
    };
    let out = encode_linear(&img, 2, 2, &pal, true).unwrap();
    assert_eq!(out.len(), 64); // two 32-byte tiles
    // left tile decodes to all index-2, right tile all index-0
    let left = decode_bg_tile(&out[0..32].try_into().unwrap());
    let right = decode_bg_tile(&out[32..64].try_into().unwrap());
    assert!(left.iter().all(|&p| p == 2));
    assert!(right.iter().all(|&p| p == 0));
}

#[test]
fn dynamic_tilemap_allocates_lowest_free_colour_and_sets_bat_palette() {
    let mut lines = vec![Palette::grayscale(); 16];
    for line in &mut lines {
        line.native = [0; 16];
        line.colors = [(0, 0, 0); 16];
    }
    let mut data = vec![0u8; 8 * 8 * 4];
    // Transparent background with one opaque red pixel.
    data[0] = 255;
    data[3] = 255;
    let img = RgbaImage {
        width: 8,
        height: 8,
        data,
    };

    let (map, tiles) =
        encode_tilemap_with_free_palettes(&img, &mut lines, &[3], 0x7A0, true, 4).unwrap();
    assert_eq!(u16::from_le_bytes([map[0], map[1]]), 0x37A0);
    assert_eq!(tiles.len(), 32);
    assert_eq!(lines[3].native[1], rgb_to_pce_native(255, 0, 0));
    assert!(lines[3].native[2..].iter().all(|&word| word == 0));
}

#[test]
fn dynamic_tilemap_rejects_unaligned_images() {
    let img = RgbaImage {
        width: 7,
        height: 8,
        data: vec![0; 7 * 8 * 4],
    };
    let mut lines = vec![Palette::grayscale(); 16];
    let err = encode_tilemap_with_free_palettes(&img, &mut lines, &[0], 0, true, 16).unwrap_err();
    assert!(err.to_string().contains("8-pixel-aligned"));
}

#[test]
fn dungeon_view_round_trip_preserves_visible_and_padding_tiles() {
    let mut native = [0u16; 16];
    let mut colors = [(0u8, 0u8, 0u8); 16];
    for i in 0..16 {
        native[i] = i as u16;
        colors[i] = crate::graphics::pce_color_to_rgb(i as u16);
    }
    // Duplicate one colour deliberately: the preserving encoder must retain
    // whichever original index was used instead of collapsing to the first.
    native[9] = native[3];
    colors[9] = colors[3];
    let palette = Palette { colors, native };

    let mut source = vec![0u8; 256 * 32];
    for tile_index in 0..256 {
        let mut tile = [0u8; 64];
        for (pixel, value) in tile.iter_mut().enumerate() {
            *value = ((tile_index + pixel) % 16) as u8;
            if *value == 3 && (pixel + tile_index) % 2 == 0 {
                *value = 9;
            }
        }
        source[tile_index * 32..tile_index * 32 + 32].copy_from_slice(&encode_bg_tile(&tile));
    }

    let decoded = crate::graphics::decode_dungeon_view(&source, &palette).unwrap();
    let rebuilt = encode_dungeon_view(&decoded, &palette, &source).unwrap();
    assert_eq!(rebuilt, source);
}

#[test]
fn fixed_tilemap_round_trip_preserves_duplicate_palette_indices() {
    let mut native = [0u16; 16];
    let mut colors = [(0u8, 0u8, 0u8); 16];
    native[2] = 0x1ff;
    native[7] = 0x1ff;
    colors[2] = (255, 255, 255);
    colors[7] = (255, 255, 255);
    let palette = Palette { colors, native };

    let mut tile = [0u8; 64];
    for (i, pixel) in tile.iter_mut().enumerate() {
        *pixel = if i % 2 == 0 { 2 } else { 7 };
    }
    let original_tiles = encode_bg_tile(&tile).to_vec();
    let mut map = vec![0u8; 64 * 2];
    for cell in 0..64 {
        map[cell * 2..cell * 2 + 2].copy_from_slice(&0x0100u16.to_le_bytes());
    }
    let decoded = crate::graphics::decode_tilemap(&map, &original_tiles, &[palette], 0x100);
    let rebuilt =
        encode_tilemap_preserving(&decoded, &map, &original_tiles, &[palette], 0x100).unwrap();
    assert_eq!(rebuilt, original_tiles);
}

#[test]
fn fixed_tilemap_palette_index_edit_selects_a_runtime_distinct_duplicate() {
    let mut native = [0u16; 16];
    let mut colors = [(0u8, 0u8, 0u8); 16];
    native[2] = 0x1ff;
    native[14] = 0x1ff;
    colors[2] = (255, 255, 255);
    colors[14] = (255, 255, 255);
    let palette = Palette { colors, native };

    let original_pattern = encode_bg_tile(&[2u8; 64]);
    let mut original_tiles = original_pattern.to_vec();
    original_tiles.extend_from_slice(&[0u8; BG_TILE_BYTES]);
    let mut map = vec![0u8; 64 * 2];
    for entry in map.chunks_exact_mut(2) {
        entry.copy_from_slice(&0x0100u16.to_le_bytes());
    }
    let image = crate::graphics::decode_tilemap(&map, &original_tiles, &[palette], 0x100);
    let edits = BTreeMap::from([((0usize, 0usize), 14u8)]);

    let (edited_map, edited_tiles) = encode_tilemap_allocating_palette_index_edit(
        &image,
        &map,
        &original_tiles,
        &[palette],
        0x100,
        PixelRect {
            x: 0,
            y: 0,
            width: 8,
            height: 8,
        },
        0..2,
        &edits,
    )
    .unwrap();

    assert_eq!(u16::from_le_bytes([edited_map[0], edited_map[1]]), 0x0101);
    assert_eq!(u16::from_le_bytes([edited_map[2], edited_map[3]]), 0x0100);
    let edited_pattern = decode_bg_tile(edited_tiles[32..64].try_into().unwrap());
    assert_eq!(edited_pattern[0], 14);
    assert!(edited_pattern[1..].iter().all(|&index| index == 2));
}

#[test]
fn exact_area_reduction_preserves_flat_opaque_colour() {
    let source = RgbaImage {
        width: 7,
        height: 5,
        data: [10u8, 20, 30, 255].repeat(7 * 5),
    };
    let reduced = source.area_reduce_opaque(3, 2).unwrap();
    assert_eq!(reduced.width, 3);
    assert_eq!(reduced.height, 2);
    assert_eq!(reduced.data, [10u8, 20, 30, 255].repeat(3 * 2));
}

#[test]
fn replacing_active_frame_preserves_every_pixel_outside_it() {
    let mut source = RgbaImage {
        width: 8,
        height: 6,
        data: [1u8, 2, 3, 255].repeat(8 * 6),
    };
    let original = source.clone();
    let rect = PixelRect {
        x: 0,
        y: 0,
        width: 5,
        height: 4,
    };
    let replacement = RgbaImage {
        width: 5,
        height: 4,
        data: [9u8, 8, 7, 255].repeat(5 * 4),
    };
    source.replace_rect(rect, &replacement).unwrap();

    for y in 0..source.height {
        for x in 0..source.width {
            if !rect.contains(x, y) {
                assert_eq!(source.pixel(x, y), original.pixel(x, y));
            }
        }
    }
}
