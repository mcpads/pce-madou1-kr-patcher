//! `bps` — create a deterministic, apply-verified BPS patch.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;

#[derive(Debug, Parser)]
pub struct Args {
    /// Exact source file expected by the patch.
    #[arg(long)]
    pub source: PathBuf,

    /// Desired patched target file.
    #[arg(long)]
    pub target: PathBuf,

    /// BPS patch to write.
    #[arg(short, long)]
    pub output: PathBuf,
}

pub fn run(args: Args) -> Result<()> {
    let source = fs::read(&args.source)
        .with_context(|| format!("read BPS source: {}", args.source.display()))?;
    let target = fs::read(&args.target)
        .with_context(|| format!("read BPS target: {}", args.target.display()))?;

    let patch_bytes = crate::bps::write_verified_bps(&source, &target, &args.output)?;
    println!("bps: {}", args.output.display());
    println!("  patch bytes:     {patch_bytes}");
    println!("  source CRC32:    {:08X}", crc32fast::hash(&source));
    println!("  target CRC32:    {:08X}", crc32fast::hash(&target));
    println!("  apply round-trip: PASS");
    Ok(())
}
