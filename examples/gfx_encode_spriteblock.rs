//! Rust subtitle sprite-block encoder (`spriteblockmaker` equivalent) — for
//! byte-exact verification against the reference C++ tool.
//!
//! Usage: cargo run --example gfx_encode_spriteblock -- <png> <out.bin> [x_off] [y_off]

use pce_madou_1::graphics::{encode_sprite_block, read_rgba_png};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 || a.len() > 5 {
        eprintln!("usage: gfx_encode_spriteblock <png> <out.bin> [x_off] [y_off]");
        std::process::exit(2);
    }
    let img = read_rgba_png(&a[1]).expect("read png");
    let x_off: i32 = a.get(3).map(|s| s.parse().expect("x_off")).unwrap_or(0);
    let y_off: i32 = a.get(4).map(|s| s.parse().expect("y_off")).unwrap_or(0);
    let out = encode_sprite_block(&img, x_off, y_off);
    std::fs::write(&a[2], &out).expect("write");
    println!("wrote {} ({} bytes, {} patterns)", a[2], out.len(), out[0]);
}
