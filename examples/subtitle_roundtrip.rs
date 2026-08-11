//! Verify a directory of Korean caption strips round-trips through the
//! sprite-block encoder: read PNG -> encode_sprite_block -> render_sprite_block
//! -> PNG. Prints per-frame pattern count + block size (what the AC blob / D
//! scene tables will carry) and writes the reconstructed strips for visual diff.
//!
//! Usage: cargo run --example subtitle_roundtrip -- <in_dir> <out_dir>

use std::fs;
use std::path::Path;

use pce_madou_1::graphics::{
    decode_sprite_block, encode_sprite_block, read_rgba_png, render_sprite_block,
};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 3 {
        eprintln!("usage: subtitle_roundtrip <in_dir> <out_dir>");
        std::process::exit(2);
    }
    let (indir, outdir) = (Path::new(&a[1]), Path::new(&a[2]));
    fs::create_dir_all(outdir).unwrap();

    let mut pngs: Vec<_> = fs::read_dir(indir)
        .expect("in_dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "png"))
        .collect();
    pngs.sort();

    let mut total = 0usize;
    for p in &pngs {
        let img = read_rgba_png(p).expect("read png");
        let block = encode_sprite_block(&img, 0, 0);
        let n = block[0];
        let patterns = decode_sprite_block(&block).expect("decode");
        assert_eq!(patterns.len(), n as usize, "count byte vs decoded patterns");
        let recon = render_sprite_block(&block, 256, 32, 0, 0).expect("render");
        let name = p.file_name().unwrap().to_string_lossy();
        recon.save_png(outdir.join(&*name)).expect("save");
        println!("  {name}: {n} patterns, {} bytes", block.len());
        total += block.len();
    }
    println!("{} strips, {} total block bytes", pngs.len(), total);
}
