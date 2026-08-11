//! `dump-graphics` — decode the JP-original baked-text surfaces straight from
//! the disc (grpdmp/grpunmap direction) into PNGs, so the authoring inputs
//! (`scripts/build_kr_graphics.py`) come from the disc rather than the
//! madou1pcetools reference tree. See `docs/16`.
//!
//! Linear, tilemap, fixed-title, and dungeon-view source surfaces are dumped.
//! Sprite surfaces (bayoen/mrflea) are rendered fresh by the author.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;

use crate::build::dump_originals;
use crate::disc::tracked::TrackedDisc;

#[derive(Parser)]
pub struct Args {
    /// Source disc (original Track 02 BIN). By default the first `.cue`'s data
    /// track under `roms/` is used; pass the BIN directly to override.
    #[arg(long)]
    disc: Option<PathBuf>,
    /// Output directory for the decoded JP PNGs.
    #[arg(short = 'o', long, default_value = "out/extracted/graphics/jp")]
    out_dir: PathBuf,
    /// Track 02 pregap in sectors (INDEX 00→01). Redump build = 225.
    #[arg(long, default_value_t = 225)]
    pregap: u32,
    /// Only dump these surfaces (default: all linear/tilemap surfaces).
    #[arg(long, value_delimiter = ',')]
    surfaces: Vec<String>,
}

pub fn run(args: Args) -> Result<()> {
    let disc_path = match args.disc {
        Some(p) => p,
        None => {
            let cue = crate::build::find_default_cue(std::path::Path::new("roms"))?;
            let sheet = crate::disc::cue::CueSheet::from_path(&cue)
                .with_context(|| format!("read cue: {}", cue.display()))?;
            sheet
                .tracks
                .iter()
                .find(|t| matches!(t.mode, crate::disc::cue::TrackMode::Mode1_2352))
                .map(|t| t.file.clone())
                .context("no MODE1/2352 data track in cue")?
        }
    };

    let disc = TrackedDisc::from_path(&disc_path)
        .with_context(|| format!("load disc: {}", disc_path.display()))?;
    let written = dump_originals(&disc, args.pregap, &args.out_dir, &args.surfaces)?;

    for p in &written {
        println!("  {}", p.display());
    }
    println!(
        "dumped {} JP-original surface(s) → {}",
        written.len(),
        args.out_dir.display()
    );
    Ok(())
}
