//! `rom-diff` — compare two MODE1/2352 BIN files sector-by-sector.
//!
//! Used to verify that the Korean bundle's Track 02 only changes the sectors
//! we expect, and that the changes land inside the right base catalog file
//! (e.g. `dungeon_12B1.bin`).
//!
//! ```text
//! cargo run -- rom-diff -a roms/.../"Track 02".bin -b <bundle>/"<name> (Track 02).bin"
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};

use crate::disc::cue::CueSheet;
use crate::disc::diff::{DiscDiff, MismatchZone, SectorChange, diff_with_catalog};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Detail {
    /// Header counts only.
    Summary,
    /// Per-sector list (default).
    Detail,
    /// Per-sector list plus the first byte-level diff in each sector.
    Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FilterZone {
    All,
    User,
    Edc,
    Ecc,
}

#[derive(Debug, Parser)]
pub struct Args {
    /// "A" BIN file (typically the original Track 02).
    #[arg(short = 'a', long = "a")]
    pub a: PathBuf,

    /// "B" BIN file (typically the patched Korean build output).
    #[arg(short = 'b', long = "b")]
    pub b: PathBuf,

    /// Optional .cue sheet — if given, the pregap is computed automatically
    /// from the data track's INDEX 00 → INDEX 01 delta.
    #[arg(long)]
    pub cue: Option<PathBuf>,

    /// Pregap in sectors. `0` = treat file LBA as logical LBA. Ignored
    /// when `--cue` is supplied.
    #[arg(long, default_value_t = 0)]
    pub pregap: u32,

    /// Output format.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,

    /// Header counts only.
    #[arg(long, conflicts_with_all = ["detail", "bytes"])]
    pub summary: bool,

    /// Per-sector list (the default).
    #[arg(long, conflicts_with_all = ["summary", "bytes"])]
    pub detail: bool,

    /// Per-sector list plus first byte-level diff per sector.
    #[arg(long, conflicts_with_all = ["summary", "detail"])]
    pub bytes: bool,

    /// In detail/bytes mode, only show the first N changed sectors.
    #[arg(long)]
    pub limit: Option<u32>,

    /// Restrict the listing to changes that touch a given zone class.
    #[arg(long, value_enum, default_value_t = FilterZone::All)]
    pub filter_zone: FilterZone,

    /// Write the report to a file instead of stdout.
    #[arg(short = 'o', long)]
    pub output: Option<PathBuf>,
}

impl Args {
    fn detail_mode(&self) -> Detail {
        if self.summary {
            Detail::Summary
        } else if self.bytes {
            Detail::Bytes
        } else {
            // `--detail` is the default whether or not the flag was passed.
            Detail::Detail
        }
    }
}

pub fn run(args: Args) -> Result<()> {
    let pregap = if let Some(cue_path) = &args.cue {
        cue_pregap(cue_path)?
    } else {
        args.pregap
    };

    let diff = diff_with_catalog(&args.a, &args.b, pregap)
        .with_context(|| format!("diff {} vs {}", args.a.display(), args.b.display()))?;

    let rendered = match args.format {
        Format::Json => serde_json::to_string_pretty(&diff)?,
        Format::Text => render_text(&diff, &args)?,
    };

    if let Some(out) = &args.output {
        if let Some(parent) = out.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).with_context(|| format!("mkdir: {}", parent.display()))?;
        }
        fs::write(out, rendered.as_bytes()).with_context(|| format!("write: {}", out.display()))?;
        println!("wrote {}", out.display());
    } else {
        print!("{rendered}");
        if !rendered.ends_with('\n') {
            println!();
        }
    }
    Ok(())
}

/// Compute the pregap (in sectors) from the data track's `INDEX 00` and
/// `INDEX 01` entries. Falls back to 0 when only `INDEX 01` is present.
fn cue_pregap(cue_path: &Path) -> Result<u32> {
    let cue = CueSheet::from_path(cue_path)?;
    let data = cue
        .data_track()
        .context("cue has no MODE1/2352 data track")?;
    let i00 = data
        .indices
        .iter()
        .find(|i| i.number == 0)
        .map(|i| i.sector);
    let i01 = data
        .indices
        .iter()
        .find(|i| i.number == 1)
        .map(|i| i.sector);
    Ok(match (i00, i01) {
        (Some(a), Some(b)) => b.saturating_sub(a),
        _ => 0,
    })
}

fn render_text(diff: &DiscDiff, args: &Args) -> Result<String> {
    use std::fmt::Write;
    let mut out = String::new();

    let same_size = diff.a_size == diff.b_size;
    writeln!(
        out,
        "rom-diff a={}  b={}",
        diff.a_path.display(),
        diff.b_path.display()
    )?;
    if same_size {
        writeln!(out, "  size:        {} bytes (same)", fmt_u64(diff.a_size))?;
    } else {
        writeln!(
            out,
            "  size:        {} → {} ({:+} bytes)",
            fmt_u64(diff.a_size),
            fmt_u64(diff.b_size),
            diff.b_size as i64 - diff.a_size as i64
        )?;
    }
    writeln!(
        out,
        "  sectors:     {} → {}",
        fmt_u32(diff.a_sector_count),
        fmt_u32(diff.b_sector_count)
    )?;
    let pregap_src = if args.cue.is_some() {
        "from cue"
    } else {
        "explicit"
    };
    writeln!(out, "  pregap:      {} ({pregap_src})", diff.pregap_sectors)?;

    let overlap = diff.a_sector_count.min(diff.b_sector_count);
    let pct = if overlap == 0 {
        0.0
    } else {
        diff.identical_sector_count as f64 * 100.0 / overlap as f64
    };
    writeln!(
        out,
        "  identical:   {} ({:.1}%)",
        fmt_u32(diff.identical_sector_count),
        pct
    )?;
    writeln!(
        out,
        "  changed:     {} sectors",
        fmt_u32(diff.changed_sectors.len() as u32)
    )?;

    let zs = diff.zone_summary();
    writeln!(
        out,
        "    user-data only:  {} sectors",
        fmt_u32(zs.user_data_only)
    )?;
    writeln!(
        out,
        "    edc/ecc only:    {} sectors  (sync/header preserved)",
        fmt_u32(zs.edc_or_ecc_only)
    )?;
    writeln!(out, "    multiple zones:  {} sectors", fmt_u32(zs.multiple))?;
    let sync_note = if zs.sync_changed == 0 {
        "  (good — never expected)"
    } else {
        "  ★ unexpected!"
    };
    writeln!(
        out,
        "    sync changed:    {} sectors{}",
        fmt_u32(zs.sync_changed),
        sync_note
    )?;
    let hdr_note = if zs.header_changed == 0 {
        ""
    } else {
        "  ★ unexpected!"
    };
    writeln!(
        out,
        "    header changed:  {} sectors{}",
        fmt_u32(zs.header_changed),
        hdr_note
    )?;

    // Per-base-file breakdown (catalog matches).
    let by_base = diff.by_base_label();
    if !by_base.is_empty() {
        writeln!(out)?;
        writeln!(out, "  by base file:")?;
        for (label, count) in &by_base {
            writeln!(out, "    {:<32} {} changed", label, fmt_u32(*count))?;
        }
    }

    let mode = args.detail_mode();
    if matches!(mode, Detail::Summary) {
        return Ok(out);
    }

    // Filtered detail listing.
    let filtered: Vec<&SectorChange> = diff
        .changed_sectors
        .iter()
        .filter(|c| matches_zone(c.mismatch_zone, args.filter_zone))
        .collect();

    let limit = args.limit.unwrap_or(u32::MAX) as usize;
    let shown = filtered.len().min(limit);
    if shown == 0 {
        return Ok(out);
    }

    writeln!(out)?;
    writeln!(out, "  changes (first {} of {}):", shown, filtered.len())?;
    for c in filtered.iter().take(shown) {
        let label = c
            .base_label
            .as_deref()
            .map(|s| format!("[base: {s}]"))
            .unwrap_or_else(|| "[unmapped]".to_string());
        writeln!(
            out,
            "    LBA 0x{:05X}  {:<8} {:>4} byte diff  {}",
            c.lba,
            c.mismatch_zone.as_str(),
            c.byte_diff_count,
            label
        )?;

        if matches!(mode, Detail::Bytes) {
            // Re-read the two sectors and print up to 8 byte diffs each.
            // (Files were already validated by diff_files; rereading here
            //  trades a little I/O for keeping the data flow simple.)
            let bytes_a = fs::read(&diff.a_path)?;
            let bytes_b = fs::read(&diff.b_path)?;
            let off = c.lba as usize * crate::disc::sector::SECTOR_SIZE;
            let sa = &bytes_a[off..off + crate::disc::sector::SECTOR_SIZE];
            let sb = &bytes_b[off..off + crate::disc::sector::SECTOR_SIZE];
            let mut shown_bytes = 0usize;
            for (i, (&x, &y)) in sa.iter().zip(sb.iter()).enumerate() {
                if x != y {
                    writeln!(out, "      +0x{i:04X}: {x:02X} → {y:02X}")?;
                    shown_bytes += 1;
                    if shown_bytes >= 8 {
                        break;
                    }
                }
            }
        }
    }
    if filtered.len() > shown {
        writeln!(
            out,
            "    ... ({} more matching sectors not shown)",
            filtered.len() - shown
        )?;
    }

    Ok(out)
}

fn matches_zone(zone: MismatchZone, filter: FilterZone) -> bool {
    match filter {
        FilterZone::All => true,
        FilterZone::User => matches!(zone, MismatchZone::UserData | MismatchZone::Multiple),
        FilterZone::Edc => matches!(zone, MismatchZone::Edc | MismatchZone::Multiple),
        FilterZone::Ecc => matches!(zone, MismatchZone::Ecc | MismatchZone::Multiple),
    }
}

fn fmt_u32(v: u32) -> String {
    fmt_with_commas(v as u64)
}

fn fmt_u64(v: u64) -> String {
    fmt_with_commas(v)
}

fn fmt_with_commas(v: u64) -> String {
    let s = v.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let n = bytes.len();
    for (i, b) in bytes.iter().enumerate() {
        let from_end = n - i;
        out.push(*b as char);
        if from_end > 1 && (from_end - 1).is_multiple_of(3) {
            out.push(',');
        }
    }
    out
}

#[allow(dead_code)]
fn ensure_exists(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("file not found: {}", path.display());
    }
    Ok(())
}
