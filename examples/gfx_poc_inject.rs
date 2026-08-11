//! Graphics-track PoC: inject a reference-encoded baked-graphic `.bin` into a
//! finalized MODE1/2352 Track 02 disc at a deinterleaved user-data stream
//! offset, then recompute EDC/ECC for the touched sectors.
//!
//! This is a throwaway proof that the KR disc machinery can carry a localized
//! graphic; the production path will encode PNG→tiles in Rust and drive this
//! through the build pipeline instead of a standalone example.
//!
//! Usage:
//!   cargo run --example gfx_poc_inject -- <disc_in> <disc_out> <stream_off_hex> <patch_bin>
//!
//! `stream_off` is the offset in the *deinterleaved* user-data stream (i.e. the
//! EN `.iso` offset + pregap*2048); locate it by searching the deinterleaved
//! stream for the original bytes.

use pce_madou_1::disc::TrackedDisc;
use std::path::Path;

const USER_DATA_SIZE: usize = 2048;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!("usage: gfx_poc_inject <disc_in> <disc_out> <stream_off_hex> <patch_bin>");
        std::process::exit(2);
    }
    let disc_in = Path::new(&args[1]);
    let disc_out = Path::new(&args[2]);
    let stream_off =
        usize::from_str_radix(args[3].trim_start_matches("0x"), 16).expect("hex stream offset");
    let patch = std::fs::read(&args[4]).expect("read patch bin");

    let mut disc = TrackedDisc::from_path(disc_in).expect("load disc");

    let lba0 = (stream_off / USER_DATA_SIZE) as u32;
    let within = stream_off % USER_DATA_SIZE;
    let span = (within + patch.len()).div_ceil(USER_DATA_SIZE);

    // Read the existing user data of the touched sectors into one buffer.
    let mut buf: Vec<u8> = Vec::with_capacity(span * USER_DATA_SIZE);
    for i in 0..span as u32 {
        buf.extend_from_slice(disc.read_user_data(lba0 + i).expect("read user data"));
    }
    // Overlay the patch at its within-sector position.
    buf[within..within + patch.len()].copy_from_slice(&patch);

    disc.write_user_data(lba0, &buf, "gfx_poc")
        .expect("write user data");
    let finalized = disc.finalize_changed_sectors();
    disc.save_to(disc_out).expect("save disc");

    println!(
        "injected {} bytes at stream 0x{:X} (lba {}, within {}, span {} sectors); finalized {} sectors",
        patch.len(),
        stream_off,
        lba0,
        within,
        span,
        finalized
    );
    println!("wrote {}", disc_out.display());
}
