//! `patch-graphics` — encode the authored Korean baked-text surfaces (from
//! `out/graphics/kr/*.png`) with the Rust encoders and inject them into a
//! MODE1/2352 Track 02 disc, recomputing EDC/ECC for touched sectors.
//!
//! Thin wrapper over [`crate::build::apply_graphics_patch`] for patching a
//! standalone (already built) disc; `build-rom --with-graphics` applies the
//! same stage inline. See `docs/16`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::build::cue_writer;
use crate::build::{GraphicsPatchOptions, apply_graphics_patch, default_output_name};
use crate::disc::tracked::TrackedDisc;

#[derive(Parser)]
pub struct Args {
    /// Input Track 02 BIN (MODE1/2352). Defaults to Track 02 in the current
    /// versioned portable bundle.
    #[arg(long)]
    disc: Option<PathBuf>,
    /// Output patched BIN. Defaults to `out/build/madou1_kr_gfx.bin`.
    #[arg(long, default_value = "out/build/madou1_kr_gfx.bin")]
    out: PathBuf,
    /// Directory of authored KR PNGs (from `scripts/build_kr_graphics.py`).
    #[arg(long, default_value = "out/graphics/kr")]
    kr_dir: PathBuf,
    /// Track 02 pregap in sectors (INDEX 00→01). Redump KR build = 225.
    #[arg(long, default_value_t = 225)]
    pregap: u32,
    /// Only patch these surfaces (default: all authored ones present).
    #[arg(long, value_delimiter = ',')]
    surfaces: Vec<String>,
}

pub fn run(args: Args) -> Result<()> {
    let disc_path = args.disc.unwrap_or_else(|| {
        let output_name = default_output_name();
        PathBuf::from("out/build")
            .join(&output_name)
            .join(cue_writer::track_file_name(&output_name, 2))
    });
    let mut disc = TrackedDisc::from_path(&disc_path)
        .with_context(|| format!("load disc: {}", disc_path.display()))?;

    let opts = GraphicsPatchOptions {
        kr_dir: args.kr_dir.clone(),
        surfaces: args.surfaces,
        verbose: true,
    };
    let res = apply_graphics_patch(&mut disc, args.pregap, &opts)?;

    if res.placements.is_empty() {
        bail!(
            "no surfaces to patch (no PNGs found under {})",
            args.kr_dir.display()
        );
    }

    let finalized = disc.finalize_changed_sectors();
    disc.save_to(&args.out)
        .with_context(|| format!("save: {}", args.out.display()))?;

    if !res.skipped.is_empty() {
        println!("skipped (no PNG): {}", res.skipped.join(", "));
    }
    println!(
        "patched {} surface(s), {} placement(s); finalized {} sectors → {}",
        res.applied.len(),
        res.placements.len(),
        finalized,
        args.out.display()
    );
    Ok(())
}
