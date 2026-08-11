//! `dump-script` — read `dungeon_12B1.bin` and write per-region JSON files
//! mirroring the 22-region pointer-table layout used by the reference C++
//! tool `madou1pce_scriptdump`.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::script::dump::{chunk_file_name, region_to_json_chunks};
use crate::script::parse::parse_region;
use crate::script::region::{REGIONS, region_meta};

#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the dungeon sector binary (the file containing all 22 text
    /// regions; produced by `extract-base`).
    #[arg(
        short = 'i',
        long,
        default_value = "out/extracted/base/dungeon_12B1.bin"
    )]
    pub input: PathBuf,

    /// Output directory for `region_NN.json` files.
    #[arg(short = 'O', long, default_value = "out/scripts")]
    pub output_dir: PathBuf,

    /// Dump only these region IDs (repeatable). When omitted, all 22
    /// regions are dumped.
    #[arg(long = "only-region")]
    pub only_region: Vec<u8>,

    /// Maximum entries per JSON file. Larger regions are split into
    /// `region_NN_MM.json` chunks (1-based). `0` disables chunking
    /// (single file per region, original schema). Default mirrors the
    /// sibling convention (`ss_madou`, `ss-wakuwaku-puyo`).
    #[arg(long, default_value_t = 32)]
    pub max_entries: u32,

    /// Print per-entry counts to stdout.
    #[arg(short, long)]
    pub verbose: bool,
}

pub fn run(args: Args) -> Result<()> {
    let dungeon =
        fs::read(&args.input).with_context(|| format!("read: {}", args.input.display()))?;
    fs::create_dir_all(&args.output_dir)
        .with_context(|| format!("create dir: {}", args.output_dir.display()))?;

    let selected: Vec<u8> = if args.only_region.is_empty() {
        REGIONS.iter().map(|r| r.id).collect()
    } else {
        for id in &args.only_region {
            if region_meta(*id).is_none() {
                bail!("unknown region id: {id} (valid: 0..=21)");
            }
        }
        args.only_region.clone()
    };

    println!("input:  {} ({} B)", args.input.display(), dungeon.len());
    println!("output: {}", args.output_dir.display());
    println!("regions: {} of 22", selected.len());

    let mut total_entries = 0usize;
    let mut total_bytes = 0usize;
    let mut total_files = 0usize;
    let n_regions = selected.len();
    for id in selected {
        let meta = region_meta(id).expect("validated above");
        let region =
            parse_region(&dungeon, meta).with_context(|| format!("parsing region {id}"))?;
        let chunks = region_to_json_chunks(&region, args.max_entries);
        total_entries += region.entries.len();

        for chunk in &chunks {
            let json = serde_json::to_string_pretty(chunk)
                .with_context(|| format!("serialising region {id}"))?;
            let out_path = args.output_dir.join(chunk_file_name(id, chunk.chunk_index));
            fs::write(&out_path, &json)
                .with_context(|| format!("write: {}", out_path.display()))?;
            total_bytes += json.len();
            total_files += 1;

            if args.verbose {
                let chunk_label = match chunk.chunk_index {
                    None => String::from(""),
                    Some(i) => format!(" chunk {}/{}", i, chunk.chunk_total.unwrap_or(i)),
                };
                println!(
                    "  region {:2}{} ({:>3} entries) {:>40} -> {}",
                    id,
                    chunk_label,
                    chunk.entries.len(),
                    meta.label,
                    out_path.display()
                );
            }
        }
        if !args.verbose {
            let chunked = chunks.len() > 1;
            println!(
                "  region {:2}: {} entries{} -> {} file{}",
                id,
                region.entries.len(),
                if chunked {
                    format!(" ({} chunks @ ≤{})", chunks.len(), args.max_entries)
                } else {
                    String::new()
                },
                chunks.len(),
                if chunks.len() == 1 { "" } else { "s" },
            );
        }
    }

    println!();
    println!(
        "wrote {total_entries} unique entries across {n_regions} regions in {total_files} JSON files, {total_bytes} bytes total"
    );
    Ok(())
}
