//! `check-overflow` — sweep dumped (or translated) script JSON files,
//! simulate each entry against [`TextEngineSpec`], and report violations.
//!
//! Two input modes:
//!
//! 1. **Translation stages** (`-t/--translations`). Looks for
//!    `region_NN.json` files inside one or more of the staged folders
//!    (`raw/in_progress/needs_review/needs_human_review/complete`).
//!    Selected via `--include-stages`. Per the project workflow this is
//!    the canonical input.
//! 2. **Fallback** (no translation files found, or `--use-dump`). Parses
//!    `out/scripts/region_NN.json` if present, otherwise re-parses the
//!    dungeon binary directly via `parse_region`. This way the command
//!    always has *something* to do — useful while translations are still
//!    empty.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::script::engine_spec::{BoxKind, TextEngineSpec};
use crate::script::json::entries_from_json;
use crate::script::overflow::{
    EntryOverflow, OverflowReport, Violation, check_entry_with_inline_widths, is_hard_violation,
};
use crate::script::parse::{Token, parse_region};
use crate::script::region::{REGIONS, region_meta};
use crate::script::translations::{
    LoadError, RegionTranslation, Stage, StageDirs, load_translation,
};

/// One of the five workflow stages from the project guide.
const ALL_STAGES: &[&str] = &[
    "complete",
    "needs_human_review",
    "needs_review",
    "in_progress",
    "raw",
];

#[derive(Debug, Parser)]
pub struct Args {
    /// Root translation directory. Looks for
    /// `<dir>/<stage>/region_NN.json` files.
    #[arg(short = 't', long, default_value = "assets/translations/scripts")]
    pub translations: PathBuf,

    /// Comma-separated stage names, in priority order. The first stage
    /// that contains a JSON for a given region wins. Defaults to the
    /// canonical "complete falls back to drafts" pipeline.
    #[arg(
        long = "include-stages",
        value_delimiter = ',',
        default_value = "complete,needs_human_review,needs_review,in_progress,raw"
    )]
    pub include_stages: Vec<String>,

    /// Optional engine spec override (JSON document matching
    /// `TextEngineSpec`). When omitted, `TextEngineSpec::default()` is
    /// used.
    #[arg(long)]
    pub spec: Option<PathBuf>,

    /// Restrict to specific region IDs. Repeatable.
    #[arg(long)]
    pub only_region: Vec<u8>,

    /// Output format.
    #[arg(long, default_value = "text", value_parser = ["text", "json"])]
    pub format: String,

    /// Write the report to this path instead of stdout.
    #[arg(short = 'o', long)]
    pub output: Option<PathBuf>,

    /// Emit `NeedsEmulatorCheck` advisories for loose invariants. Off by
    /// default — they're noisy.
    #[arg(short, long)]
    pub verbose: bool,

    /// Skip translation lookup and read regions from the `out/scripts/`
    /// dump directory (or the dungeon binary) directly. Handy while
    /// translations are still empty.
    #[arg(long)]
    pub use_dump: bool,

    /// Path to the per-region JSON dump used as the fallback when no
    /// translation files are found.
    #[arg(long, default_value = "out/scripts")]
    pub dump_dir: PathBuf,

    /// Path to the dungeon binary used as the *final* fallback when
    /// neither translations nor `out/scripts` JSONs exist.
    #[arg(long, default_value = "out/extracted/base/dungeon_12B1.bin")]
    pub dungeon: PathBuf,
}

#[derive(Debug)]
struct LoadedRegion {
    region_id: u8,
    label: String,
    /// Source description like `"complete/region_07.json"` or
    /// `"<dump>/region_07.json"`. Surfaced in text output.
    source: String,
    entries: Vec<LoadedEntry>,
}

#[derive(Debug)]
struct LoadedEntry {
    ptr_value: u16,
    tokens: Vec<Token>,
}

/// Load and parse a region JSON via the shared
/// [`crate::script::json`] reader. `region_id` is pulled directly from
/// the document so the regions catalogue can supply the human-facing
/// label without re-parsing.
fn load_region(path: &Path, source: String) -> Result<LoadedRegion> {
    let body =
        fs::read_to_string(path).with_context(|| format!("read region json {}", path.display()))?;
    let doc: serde_json::Value = serde_json::from_str(&body)
        .with_context(|| format!("parse region json {}", path.display()))?;
    let region_id = doc
        .get("region_id")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| {
            anyhow::anyhow!("missing or non-integer `region_id` in {}", path.display())
        })? as u8;
    let entries =
        entries_from_json(&doc).with_context(|| format!("parse entries in {}", path.display()))?;
    let label = region_meta(region_id)
        .map(|m| m.label.to_string())
        .unwrap_or_else(|| format!("region {region_id}"));
    let loaded_entries = entries
        .into_iter()
        .map(|e| LoadedEntry {
            ptr_value: e.ptr_value,
            tokens: e.tokens,
        })
        .collect();
    Ok(LoadedRegion {
        region_id,
        label,
        source,
        entries: loaded_entries,
    })
}

fn load_region_document(doc: &serde_json::Value, source: String) -> Result<LoadedRegion> {
    let region_id = doc
        .get("region_id")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| anyhow::anyhow!("missing or non-integer `region_id` in {source}"))?
        as u8;
    let entries = entries_from_json(doc).with_context(|| format!("parse entries in {source}"))?;
    let label = region_meta(region_id)
        .map(|m| m.label.to_string())
        .unwrap_or_else(|| format!("region {region_id}"));
    let loaded_entries = entries
        .into_iter()
        .map(|e| LoadedEntry {
            ptr_value: e.ptr_value,
            tokens: e.tokens,
        })
        .collect();
    Ok(LoadedRegion {
        region_id,
        label,
        source,
        entries: loaded_entries,
    })
}

fn source_label(translations: &Path, translation: &RegionTranslation) -> String {
    let path = translation
        .source_path
        .strip_prefix(translations)
        .unwrap_or(&translation.source_path);
    path.display().to_string()
}

fn parse_stage_filter(stages: &[String]) -> Result<Vec<Stage>> {
    let mut out = Vec::new();
    for s in stages {
        let name = s.trim();
        if name.is_empty() {
            continue;
        }
        let Some(stage) = Stage::from_name(name) else {
            bail!("unknown stage {name:?}; valid: {}", ALL_STAGES.join(", "));
        };
        out.push(stage);
    }
    Ok(out)
}

/// Loose union: pick the first available source for each region, in
/// priority order — translation stages → out/scripts → re-parse dungeon.
fn collect_regions(args: &Args) -> Result<Vec<LoadedRegion>> {
    let stages = parse_stage_filter(&args.include_stages)?;
    let stage_dirs = StageDirs::under(&args.translations);

    let mut out: Vec<LoadedRegion> = Vec::new();

    for meta in REGIONS.iter() {
        // 1. translation stages
        if !args.use_dump {
            match load_translation(&stage_dirs, meta.id, &stages) {
                Ok(translation) => {
                    let label = source_label(&args.translations, &translation);
                    out.push(load_region_document(&translation.document, label)?);
                    continue;
                }
                Err(LoadError::MissingRegion { .. }) => {}
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("load translation for region {:02}", meta.id));
                }
            }
        }

        // 2. dump directory
        let dump_path = args.dump_dir.join(format!("region_{:02}.json", meta.id));
        if dump_path.is_file() {
            out.push(load_region(
                &dump_path,
                format!("<dump>/region_{:02}.json", meta.id),
            )?);
            continue;
        }

        // 3. re-parse dungeon
        if args.dungeon.is_file() {
            let dungeon = fs::read(&args.dungeon)
                .with_context(|| format!("read dungeon {}", args.dungeon.display()))?;
            let region = parse_region(&dungeon, meta)?;
            let entries = region
                .entries
                .iter()
                .map(|e| LoadedEntry {
                    ptr_value: e.ptr_value,
                    tokens: e.tokens.clone(),
                })
                .collect();
            out.push(LoadedRegion {
                region_id: meta.id,
                label: meta.label.to_string(),
                source: "<reparsed dungeon>".to_string(),
                entries,
            });
            continue;
        }
    }

    Ok(out)
}

fn max_text_cells(entries: &[LoadedEntry]) -> u16 {
    entries
        .iter()
        .map(|entry| {
            entry
                .tokens
                .iter()
                .filter_map(|token| match &token.kind {
                    crate::script::parse::TokenKind::Text { decoded, .. } => {
                        Some(decoded.chars().count() as u16)
                    }
                    _ => None,
                })
                .fold(0u16, u16::saturating_add)
        })
        .max()
        .unwrap_or(0)
}

fn inline_widths_from_regions(regions: &[LoadedRegion]) -> BTreeMap<String, u16> {
    // These source regions contain single-line labels/messages. Multi-line
    // dynamic scripts (descriptions and status messages) need a richer cursor
    // model and deliberately remain emulator advisories for now.
    const SOURCES: &[(&str, u8)] = &[
        ("enemy", 18),
        ("item1", 15),
        ("item2", 15),
        ("item3", 15),
        ("spell", 16),
        ("color", 14),
        ("enemy_toughness_message", 4),
    ];

    SOURCES
        .iter()
        .filter_map(|(name, region_id)| {
            regions
                .iter()
                .find(|region| region.region_id == *region_id)
                .map(|region| ((*name).to_string(), max_text_cells(&region.entries)))
        })
        .collect()
}

fn build_report_for(
    region: &LoadedRegion,
    spec: &TextEngineSpec,
    inline_widths: &BTreeMap<String, u16>,
) -> OverflowReport {
    let mut entries_with_violations = 0usize;
    let mut entries_needing_verify = 0usize;
    let mut entries: Vec<EntryOverflow> = Vec::with_capacity(region.entries.len());
    for (idx, entry) in region.entries.iter().enumerate() {
        let violations =
            check_entry_with_inline_widths(&entry.tokens, spec, BoxKind::Left, inline_widths);
        let any_hard = violations.iter().any(is_hard_violation);
        let any_soft = violations.iter().any(|v| !is_hard_violation(v));
        if any_hard {
            entries_with_violations += 1;
        } else if any_soft {
            entries_needing_verify += 1;
        }
        entries.push(EntryOverflow {
            entry_index: idx,
            ptr_value: entry.ptr_value,
            violations,
        });
    }
    OverflowReport {
        region_id: region.region_id,
        region_label: region.label.clone(),
        entry_count: region.entries.len(),
        entries,
        entries_with_violations,
        entries_needing_verify,
    }
}

fn render_text_report(reports: &[(LoadedRegion, OverflowReport)]) -> String {
    let mut s = String::new();
    let mut total_entries = 0usize;
    let mut total_with_violations = 0usize;
    let mut total_need_verify = 0usize;
    for (region, report) in reports {
        s.push_str(&format!(
            "region {:02} ({}, source: {}): {} entries\n",
            report.region_id, report.region_label, region.source, report.entry_count
        ));
        for eo in &report.entries {
            if eo.violations.is_empty() {
                continue;
            }
            s.push_str(&format!(
                "  entry {} (ptr ${:04X}):\n",
                eo.entry_index, eo.ptr_value
            ));
            for v in &eo.violations {
                match v {
                    Violation::LineTooWide {
                        box_kind,
                        line,
                        char_count,
                        limit,
                    } => s.push_str(&format!(
                        "    [{}] line {} too wide: {} chars > {} limit\n",
                        box_kind.name(),
                        line,
                        char_count,
                        limit
                    )),
                    Violation::TooManyLines {
                        box_kind,
                        count,
                        limit,
                    } => s.push_str(&format!(
                        "    [{}] too many lines: {} > {} limit\n",
                        box_kind.name(),
                        count,
                        limit
                    )),
                    Violation::UnknownOpAt { offset, byte } => s.push_str(&format!(
                        "    unknown op byte 0x{byte:02X} at offset 0x{offset:X}\n"
                    )),
                    Violation::NeedsEmulatorCheck { reason } => {
                        s.push_str(&format!("    needs emulator check: {reason}\n"))
                    }
                }
            }
        }
        s.push_str(&format!(
            "  -> {} hard violations, {} need-verify\n",
            report.entries_with_violations, report.entries_needing_verify
        ));
        total_entries += report.entry_count;
        total_with_violations += report.entries_with_violations;
        total_need_verify += report.entries_needing_verify;
    }
    s.push('\n');
    s.push_str(&format!(
        "summary: {} entries across {} region(s), {} with violations, {} need-verify\n",
        total_entries,
        reports.len(),
        total_with_violations,
        total_need_verify
    ));
    s
}

pub fn run(args: Args) -> Result<()> {
    let mut spec = if let Some(p) = &args.spec {
        TextEngineSpec::from_json_path(p)?
    } else {
        TextEngineSpec::default()
    };
    spec.emit_emulator_check_advisories = args.verbose;

    let regions = collect_regions(&args)?;

    if regions.is_empty() {
        let msg = format!(
            "no input data found.\n  - looked under: {}\n  - dump dir:    {}\n  - dungeon:     {}\n\
             run `cargo run -- dump-script` first, or place region_NN.json files \
             under one of the translation stage folders.",
            args.translations.display(),
            args.dump_dir.display(),
            args.dungeon.display()
        );
        if let Some(p) = &args.output {
            fs::write(p, &msg).with_context(|| format!("write {}", p.display()))?;
        } else {
            println!("{msg}");
        }
        return Ok(());
    }

    let inline_widths = inline_widths_from_regions(&regions);
    let only: BTreeSet<u8> = args.only_region.iter().copied().collect();

    // Build reports keyed by region order.
    let pairs: Vec<(LoadedRegion, OverflowReport)> = regions
        .into_iter()
        .filter(|region| only.is_empty() || only.contains(&region.region_id))
        .map(|r| {
            let rep = build_report_for(&r, &spec, &inline_widths);
            (r, rep)
        })
        .collect();

    let payload = match args.format.as_str() {
        "text" => render_text_report(&pairs),
        "json" => {
            let only_reports: Vec<&OverflowReport> = pairs.iter().map(|(_, r)| r).collect();
            serde_json::to_string_pretty(&only_reports)?
        }
        other => bail!("unknown format {other:?}; expected text or json"),
    };

    if let Some(p) = &args.output {
        if let Some(parent) = p.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).with_context(|| format!("mkdir {}", parent.display()))?;
        }
        fs::write(p, &payload).with_context(|| format!("write {}", p.display()))?;
        println!("wrote {} ({} B)", p.display(), payload.len());
    } else {
        print!("{payload}");
    }

    Ok(())
}
