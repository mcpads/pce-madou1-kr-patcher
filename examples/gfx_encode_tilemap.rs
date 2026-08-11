//! Rust tilemap encoder (tilemapper_pce equivalent) — byte-exact verification.
//!
//! Usage: cargo run --example gfx_encode_tilemap -- <png> <load_addr_hex> <transparency 0|1> <pal> <out.map> <out.bin>

use pce_madou_1::graphics::{encode_tilemap, read_palette_lines, read_rgba_png};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 7 {
        eprintln!(
            "usage: gfx_encode_tilemap <png> <load_addr_hex> <transparency 0|1> <pal> <out.map> <out.bin>"
        );
        std::process::exit(2);
    }
    let img = read_rgba_png(&a[1]).expect("read png");
    let load_addr = usize::from_str_radix(a[2].trim_start_matches("0x"), 16).expect("load_addr");
    let transparency = a[3] != "0";
    let lines = read_palette_lines(&a[4]).expect("palette");
    let (map, tiles) =
        encode_tilemap(&img, &lines, load_addr, transparency, 0xB00).expect("encode");
    std::fs::write(&a[5], &map).expect("write map");
    std::fs::write(&a[6], &tiles).expect("write bin");
    println!(
        "map {} ({}B) + bin {} ({}B)",
        a[5],
        map.len(),
        a[6],
        tiles.len()
    );
}
