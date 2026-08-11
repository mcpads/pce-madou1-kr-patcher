//! Rust sprite encoder (spriteundmp_pce equivalent) — for byte-exact
//! verification against the reference C++ tool.
//!
//! Usage: cargo run --example gfx_encode_sprite -- <png> <num> <per_row> <pal> <out.bin>

use pce_madou_1::graphics::{Palette, encode_sprites, read_rgba_png};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 6 {
        eprintln!("usage: gfx_encode_sprite <png> <num> <per_row> <pal> <out.bin>");
        std::process::exit(2);
    }
    let img = read_rgba_png(&a[1]).expect("read png");
    let n: usize = a[2].parse().expect("num");
    let per_row: usize = a[3].parse().expect("per_row");
    let pal = Palette::from_pal_path(&a[4]).expect("palette");
    let out = encode_sprites(&img, n, per_row, &pal, true).expect("encode");
    std::fs::write(&a[5], &out).expect("write");
    println!("wrote {} ({} bytes)", a[5], out.len());
}
