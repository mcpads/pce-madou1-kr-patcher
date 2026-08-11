//! `extract-base` — pull the 11 base sector binaries from Track 02.
//!
//! Output goes to `<output-dir>/<name>.bin` and is byte-for-byte equivalent
//! to `madou1pcetools/madou1pce/base/*.bin`. This makes the rest of our
//! pipeline self-sufficient — no external C build is required to obtain
//! the sector binaries that everything else (script dump, font dump, ASM
//! patches) depends on.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::disc::catalog::BASE_FILES;
use crate::disc::cue::{CueSheet, TrackMode};
use crate::disc::sector::BinReader;

#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the .cue sheet. If omitted, the first .cue under `roms/` is used.
    #[arg(long)]
    pub cue: Option<PathBuf>,

    /// Output directory for extracted .bin files.
    #[arg(short = 'O', long, default_value = "out/extracted/base")]
    pub output_dir: PathBuf,

    /// Only extract entries whose name contains this substring (repeatable).
    #[arg(long)]
    pub only: Vec<String>,
}

pub fn run(args: Args) -> Result<()> {
    let cue_path = match args.cue {
        Some(p) => p,
        None => find_default_cue(Path::new("roms"))?,
    };
    let cue = CueSheet::from_path(&cue_path)?;

    let data = cue
        .tracks
        .iter()
        .find(|t| t.number == 2 && matches!(t.mode, TrackMode::Mode1_2352))
        .context("track 02 is missing or not MODE1/2352")?;

    let pregap_sectors = pregap(data) as u64;
    let mut reader = BinReader::open(&data.file)?;
    fs::create_dir_all(&args.output_dir)
        .with_context(|| format!("create dir: {}", args.output_dir.display()))?;

    println!("source: {}", data.file.display());
    println!("pregap: {pregap_sectors} sectors");
    println!("output: {}", args.output_dir.display());

    let mut extracted = 0;
    let mut skipped = 0;
    for entry in BASE_FILES {
        if !args.only.is_empty() && !args.only.iter().any(|s| entry.name.contains(s)) {
            skipped += 1;
            continue;
        }
        let file_lba = pregap_sectors + entry.lba as u64;
        let bytes = reader
            .read_user_data(file_lba, entry.sectors as u64)
            .with_context(|| format!("reading {} from file LBA {}", entry.name, file_lba))?;

        let out_path = args.output_dir.join(entry.name);
        fs::write(&out_path, &bytes).with_context(|| format!("write: {}", out_path.display()))?;

        println!(
            "  {:30} LBA 0x{:04X} ({:5} sectors, {:>10} B) → {}",
            entry.name,
            entry.lba,
            entry.sectors,
            bytes.len(),
            out_path.display()
        );
        extracted += 1;
    }

    println!();
    println!(
        "extracted: {} files{}",
        extracted,
        if skipped > 0 {
            format!(" ({skipped} skipped by --only filter)")
        } else {
            String::new()
        }
    );
    Ok(())
}

/// Compute the pregap (in sectors) from cue indices: file_lba(INDEX 01) -
/// file_lba(INDEX 00). Defaults to 0 if INDEX 00 is absent.
fn pregap(track: &crate::disc::cue::Track) -> u32 {
    let i01 = track
        .indices
        .iter()
        .find(|i| i.number == 1)
        .map(|i| i.sector);
    let i00 = track
        .indices
        .iter()
        .find(|i| i.number == 0)
        .map(|i| i.sector);
    match (i00, i01) {
        (Some(a), Some(b)) => b.saturating_sub(a),
        _ => 0,
    }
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
