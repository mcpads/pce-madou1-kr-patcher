//! `info` — print disc image summary and verify checksums.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::disc::cue::{CueSheet, TrackMode};
use crate::disc::identity::{
    TRACK02_CRC32, TRACK02_MD5, TRACK02_SHA256, TRACK02_SIZE, identify_file,
};

#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the .cue sheet. If omitted, the first .cue found in `roms/` is used.
    #[arg(long)]
    pub cue: Option<PathBuf>,
}

pub fn run(args: Args) -> Result<()> {
    let cue_path = match args.cue {
        Some(p) => p,
        None => find_default_cue(Path::new("roms"))?,
    };
    let cue = CueSheet::from_path(&cue_path)?;

    println!("cue: {}", cue_path.display());
    if let Some(catalog) = &cue.catalog {
        println!("catalog: {catalog}");
    }
    println!("tracks: {}", cue.tracks.len());

    for track in &cue.tracks {
        let mode = match track.mode {
            TrackMode::Audio => "AUDIO",
            TrackMode::Mode1_2352 => "MODE1/2352",
        };
        let bin_size = fs::metadata(&track.file).map(|m| m.len()).ok();
        let sectors = bin_size.map(|sz| sz / track.mode.sector_size() as u64);
        match (bin_size, sectors) {
            (Some(sz), Some(sec)) => println!(
                "  T{:02} {:<11} {} ({} bytes, {} sectors)",
                track.number,
                mode,
                track.file.file_name().unwrap_or_default().to_string_lossy(),
                sz,
                sec
            ),
            _ => println!(
                "  T{:02} {:<11} {} [missing]",
                track.number,
                mode,
                track.file.file_name().unwrap_or_default().to_string_lossy()
            ),
        }
    }

    let data_tracks: Vec<_> = cue
        .tracks
        .iter()
        .filter(|t| matches!(t.mode, TrackMode::Mode1_2352))
        .collect();
    if data_tracks.is_empty() {
        bail!("no MODE1/2352 data track in cue");
    }

    println!();
    println!("data tracks: {}", data_tracks.len());
    for data in &data_tracks {
        println!("  T{:02} ({})", data.number, data.file.display());
        let identity = identify_file(&data.file)?;
        println!("    crc32:  {:08X}", identity.crc32);
        println!("    md5:    {}", identity.md5);
        println!("    sha256: {}", identity.sha256);
        if data.number == 2 {
            println!(
                "    supported source: size {TRACK02_SIZE} crc32 {TRACK02_CRC32:08X} md5 {TRACK02_MD5} sha256 {TRACK02_SHA256} [{}]",
                if identity.matches_supported_track02() {
                    "match"
                } else {
                    "differ"
                }
            );
        }
    }

    Ok(())
}

fn find_default_cue(dir: &Path) -> Result<PathBuf> {
    let entries = fs::read_dir(dir).with_context(|| format!("read dir: {}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "cue") {
            return Ok(path);
        }
    }
    bail!("no .cue file found in {}", dir.display());
}
