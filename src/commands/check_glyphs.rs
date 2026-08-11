//! `check-glyphs` — audit which visible characters in the translation
//! drafts still need a `KoreanSlotTable` row.
//!
//! Reads every `region_NN.json` reachable through the five-stage
//! `StageDirs` resolver, resolves entries through the same JSON reader as
//! the build pipeline (`ko` first, then `text`, then legacy `tokens[]`),
//! and groups characters by whether `KoreanSlotTable::slot_for_char`
//! returns a slot. The output is a per-region tally plus an aggregate
//! "X unique chars still unassigned across N regions" footer that
//! downstream tooling (or a human translator) can consume.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::Serialize;
use serde_json::Value;

use crate::font::korean_glyph::GlyphRenderer;
use crate::script::encoding::{
    KoreanSlotTable, ONE_BYTE_SLOT_MAX, ONE_BYTE_SLOT_MIN, Slot, SlotBytes, TWO_BYTE_LEAD_MAX,
    TWO_BYTE_LEAD_MIN, TWO_BYTE_TRAIL_MAX, TWO_BYTE_TRAIL_MIN, two_byte_slot_for_glyph_id,
};
use crate::script::json::entries_from_json;
use crate::script::parse::TokenKind;
use crate::script::region::REGIONS;
use crate::script::translations::{Stage, StageDirs, load_translation};

#[derive(Debug, Parser)]
pub struct Args {
    /// Base directory containing the five stage folders. The default
    /// matches the project's standard layout
    /// (`assets/translations/scripts/<stage>/region_NN.json`).
    #[arg(short = 't', long, default_value = "assets/translations/scripts")]
    pub translations: PathBuf,

    /// Restrict the search to these stages (repeatable). Names must be
    /// `raw`, `in_progress`, `needs_review`, `needs_human_review`, or
    /// `complete`. Empty = include all stages with the standard
    /// "Complete > … > Raw" priority.
    #[arg(long = "include-stages", value_delimiter = ',')]
    pub include_stages: Vec<String>,

    /// Path to the slot-table TSV. Empty / missing files are accepted
    /// and just report "0 chars assigned".
    #[arg(long, default_value = "assets/korean_slot_table.tsv")]
    pub slot_table: PathBuf,

    /// Emit a proposed TSV slot table for every visible character seen
    /// in the selected translation corpus. The generated table uses the
    /// one-byte window for the highest-frequency glyphs, then falls back to
    /// the two-byte full-lookup range.
    #[arg(long = "emit-slot-table")]
    pub emit_slot_table: Option<PathBuf>,

    /// TTF/OTF used for the optional render-coverage check.
    #[arg(long, default_value = "assets/fonts/MaplestoryBold.ttf")]
    pub font: PathBuf,

    /// Optional fallback TTF/OTF used only for characters absent from
    /// `--font`.
    #[arg(long)]
    pub fallback_font: Option<PathBuf>,

    /// Render every visible corpus character through `--font` and report
    /// glyphs missing from the cmap or rasterising to an empty 16x16 bitmap.
    #[arg(long = "check-render")]
    pub check_render: bool,

    /// Only audit these region IDs (repeatable). Empty = all 22.
    #[arg(long = "only-region")]
    pub only_region: Vec<u8>,

    /// Output format. `text` is the human-friendly summary (default);
    /// `json` emits a machine-readable record per region.
    #[arg(long, default_value = "text")]
    pub format: String,

    /// Print every per-entry unmapped char as it's discovered.
    #[arg(short, long)]
    pub verbose: bool,
}

#[derive(Debug, Serialize)]
struct RegionReport {
    region_id: u8,
    label: &'static str,
    stage: Option<Stage>,
    entries: usize,
    unique_chars: usize,
    unassigned: Vec<String>,
}

#[derive(Debug, Serialize)]
struct OverallReport {
    slot_table_path: String,
    slot_table_size: usize,
    generated_slot_table_path: Option<String>,
    render_report: Option<RenderReport>,
    regions: Vec<RegionReport>,
    total_unique_chars_unassigned: usize,
}

#[derive(Debug, Serialize)]
struct RenderReport {
    font_path: String,
    fallback_font_path: Option<String>,
    total_chars: usize,
    nonempty_glyphs: usize,
    allowed_empty_glyphs: Vec<String>,
    empty_glyphs: Vec<String>,
}

pub fn run(args: Args) -> Result<()> {
    let stages = StageDirs::under(&args.translations);

    let include: Vec<Stage> = if args.include_stages.is_empty() {
        Vec::new()
    } else {
        let mut out = Vec::new();
        for s in &args.include_stages {
            match Stage::from_name(s) {
                Some(stage) => out.push(stage),
                None => bail!(
                    "unknown stage {s:?}; valid: raw, in_progress, \
                     needs_review, needs_human_review, complete"
                ),
            }
        }
        out
    };

    // The slot table is allowed to be absent (MVP state). Treat both
    // "file missing" and "file empty" as "empty table" so the audit can
    // run before any slots are assigned.
    let table = if args.slot_table.exists() {
        let body = fs::read_to_string(&args.slot_table)
            .with_context(|| format!("read slot table {}", args.slot_table.display()))?;
        if body.trim().is_empty() {
            KoreanSlotTable::empty()
        } else {
            KoreanSlotTable::from_tsv_str(&body)
                .with_context(|| format!("parse slot table {}", args.slot_table.display()))?
        }
    } else {
        KoreanSlotTable::empty()
    };

    let selected: Vec<u8> = if args.only_region.is_empty() {
        REGIONS.iter().map(|r| r.id).collect()
    } else {
        args.only_region.clone()
    };

    let mut reports = Vec::with_capacity(selected.len());
    let mut overall_unassigned: BTreeSet<char> = BTreeSet::new();
    let mut overall_counts: BTreeMap<char, usize> = BTreeMap::new();

    for id in selected {
        let meta = REGIONS.iter().find(|r| r.id == id);
        let (label, _meta) = match meta {
            Some(m) => (m.label, m),
            None => {
                bail!("unknown region id: {id} (valid: 0..=21)");
            }
        };

        let translation = match load_translation(&stages, id, &include) {
            Ok(t) => t,
            Err(_) => {
                reports.push(RegionReport {
                    region_id: id,
                    label,
                    stage: None,
                    entries: 0,
                    unique_chars: 0,
                    unassigned: Vec::new(),
                });
                continue;
            }
        };

        let (entries, unique, unassigned) = audit_document(&translation.document, &table)
            .with_context(|| {
                format!(
                    "audit glyphs for region {id:02} from {}",
                    translation.source_path.display()
                )
            })?;
        for c in &unassigned {
            overall_unassigned.insert(*c);
        }
        for (c, count) in collect_document_char_counts(&translation.document)? {
            *overall_counts.entry(c).or_insert(0) += count;
        }
        reports.push(RegionReport {
            region_id: id,
            label,
            stage: Some(translation.stage),
            entries,
            unique_chars: unique,
            unassigned: unassigned.iter().map(|c| c.to_string()).collect(),
        });
    }

    let corpus_chars = chars_by_frequency(&overall_counts);
    let generated_slot_table_path = if let Some(path) = &args.emit_slot_table {
        let generated = build_generated_slot_table(&corpus_chars)?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("mkdir parent of {}", path.display()))?;
        }
        fs::write(path, generated.to_tsv_string())
            .with_context(|| format!("write generated slot table {}", path.display()))?;
        Some(path.display().to_string())
    } else {
        None
    };

    let render_report = if args.check_render {
        Some(check_render_coverage(
            &corpus_chars,
            &args.font,
            args.fallback_font.as_deref(),
        )?)
    } else {
        None
    };

    if args.format == "json" {
        let overall = OverallReport {
            slot_table_path: args.slot_table.display().to_string(),
            slot_table_size: table.len(),
            generated_slot_table_path,
            render_report,
            regions: reports,
            total_unique_chars_unassigned: overall_unassigned.len(),
        };
        println!("{}", serde_json::to_string_pretty(&overall)?);
        return Ok(());
    }

    // Text output.
    println!(
        "slot table: {} chars assigned ({})",
        table.len(),
        if table.is_empty() {
            "placeholder"
        } else {
            "loaded"
        }
    );
    println!("translations base: {}", args.translations.display());
    if !args.include_stages.is_empty() {
        println!("include stages: {}", args.include_stages.join(", "));
    }
    println!();

    let mut total_chars_audited = 0usize;
    for r in &reports {
        match r.stage {
            Some(stage) => {
                println!(
                    "region {:02}: {} entries (stage = {})",
                    r.region_id,
                    r.entries,
                    stage.dir_name()
                );
                if r.unassigned.is_empty() {
                    println!("  all {} unique chars covered", r.unique_chars);
                } else {
                    let preview: String = r.unassigned.join(", ");
                    println!(
                        "  unassigned chars ({} unique): {}",
                        r.unassigned.len(),
                        preview
                    );
                }
                if args.verbose {
                    println!("  label: {}", r.label);
                }
                total_chars_audited += r.unique_chars;
            }
            None => {
                println!(
                    "region {:02}: (no translation found in any stage)",
                    r.region_id
                );
            }
        }
    }
    println!();
    println!(
        "total: {} regions audited, {} per-region unique chars seen, {} globally unmapped, {} in slot table",
        reports.iter().filter(|r| r.stage.is_some()).count(),
        total_chars_audited,
        overall_unassigned.len(),
        table.len()
    );
    if let Some(path) = &generated_slot_table_path {
        println!(
            "generated slot table: {} ({} corpus chars, one-byte prefix + two-byte slots)",
            path,
            corpus_chars.len()
        );
    }
    if let Some(report) = &render_report {
        if report.allowed_empty_glyphs.is_empty() {
            println!(
                "render coverage: {} / {} non-empty glyphs ({})",
                report.nonempty_glyphs, report.total_chars, report.font_path
            );
        } else {
            println!(
                "render coverage: {} / {} non-empty glyphs, {} intentional blank glyph(s) ({})",
                report.nonempty_glyphs,
                report.total_chars,
                report.allowed_empty_glyphs.len(),
                report.font_path
            );
        }
        if let Some(fallback) = &report.fallback_font_path {
            println!("render fallback: {fallback}");
        }
        if !report.empty_glyphs.is_empty() {
            println!(
                "unrenderable glyphs ({}): {}",
                report.empty_glyphs.len(),
                report.empty_glyphs.join(", ")
            );
        }
    }
    Ok(())
}

/// Walk a region JSON document and tally visible text characters that are
/// not yet covered by `table`.
/// This deliberately uses the shared JSON reader so `ko` overrides source
/// `text`, matching `build-rom`.
fn audit_document(
    document: &Value,
    table: &KoreanSlotTable,
) -> anyhow::Result<(usize, usize, Vec<char>)> {
    let entries = entries_from_json(document)?;
    let mut chars: BTreeSet<char> = BTreeSet::new();
    let mut unassigned: BTreeSet<char> = BTreeSet::new();
    let entry_count = entries.len();
    for entry in entries {
        for tok in &entry.tokens {
            if let TokenKind::Text { decoded, .. } = &tok.kind {
                for c in decoded.chars() {
                    if c.is_ascii_control() {
                        continue;
                    }
                    chars.insert(c);
                    if table.slot_for_char(c).is_none() {
                        unassigned.insert(c);
                    }
                }
            }
        }
    }
    let mut un: Vec<char> = unassigned.into_iter().collect();
    un.sort();
    Ok((entry_count, chars.len(), un))
}

fn collect_document_char_counts(document: &Value) -> anyhow::Result<BTreeMap<char, usize>> {
    let entries = entries_from_json(document)?;
    let mut counts: BTreeMap<char, usize> = BTreeMap::new();
    for entry in entries {
        for tok in &entry.tokens {
            if let TokenKind::Text { decoded, .. } = &tok.kind {
                for c in decoded.chars() {
                    if c.is_ascii_control() {
                        continue;
                    }
                    *counts.entry(c).or_insert(0) += 1;
                }
            }
        }
    }
    Ok(counts)
}

fn chars_by_frequency(counts: &BTreeMap<char, usize>) -> Vec<char> {
    let mut chars: Vec<(char, usize)> = counts.iter().map(|(c, n)| (*c, *n)).collect();
    chars.sort_by(|(left_ch, left_count), (right_ch, right_count)| {
        right_count
            .cmp(left_count)
            .then_with(|| left_ch.cmp(right_ch))
    });
    chars.into_iter().map(|(c, _)| c).collect()
}

fn build_generated_slot_table(chars: &[char]) -> Result<KoreanSlotTable> {
    let mut table = KoreanSlotTable::empty();
    for (idx, ch) in chars.iter().enumerate() {
        let glyph_id = idx
            .try_into()
            .with_context(|| format!("glyph_id overflow at corpus index {idx}"))?;
        table.insert(Slot {
            glyph_id,
            bytes: generated_slot_bytes_for_index(idx)?,
            codepoint: *ch,
            symbol: Some(slot_symbol(*ch)),
        })?;
    }
    Ok(table)
}

fn slot_symbol(ch: char) -> String {
    match ch {
        ' ' => "SPACE".to_string(),
        '\u{3000}' => "IDEOGRAPHIC SPACE".to_string(),
        _ => ch.to_string(),
    }
}

fn generated_slot_bytes_for_index(idx: usize) -> Result<SlotBytes> {
    if idx < one_byte_capacity() {
        return Ok(SlotBytes::OneByte(ONE_BYTE_SLOT_MIN + idx as u8));
    }
    Ok(SlotBytes::TwoByte(two_byte_slot_for_index(idx)?))
}

fn two_byte_slot_for_index(idx: usize) -> Result<[u8; 2]> {
    let glyph_id: u16 = idx
        .try_into()
        .with_context(|| format!("glyph_id overflow at corpus index {idx}"))?;
    two_byte_slot_for_glyph_id(glyph_id).ok_or_else(|| {
        anyhow::anyhow!(
            "corpus needs more than {} two-byte Korean slots",
            two_byte_capacity()
        )
    })
}

fn two_byte_trail_count() -> usize {
    (TWO_BYTE_TRAIL_MIN..=TWO_BYTE_TRAIL_MAX)
        .filter(|trail| *trail != 0x7F)
        .count()
}

fn two_byte_capacity() -> usize {
    ((TWO_BYTE_LEAD_MAX - TWO_BYTE_LEAD_MIN + 1) as usize) * two_byte_trail_count()
}

fn one_byte_capacity() -> usize {
    (ONE_BYTE_SLOT_MAX - ONE_BYTE_SLOT_MIN + 1) as usize
}

fn check_render_coverage(
    chars: &[char],
    font_path: &Path,
    fallback_font_path: Option<&Path>,
) -> Result<RenderReport> {
    let mut renderer = GlyphRenderer::from_ttf(font_path, 16.0)
        .with_context(|| format!("load render-coverage font {}", font_path.display()))?;
    if let Some(path) = fallback_font_path {
        renderer = renderer
            .with_fallback_ttf(path)
            .with_context(|| format!("load render-coverage fallback font {}", path.display()))?;
    }
    let mut nonempty_glyphs = 0usize;
    let mut allowed_empty_glyphs = Vec::new();
    let mut empty_glyphs = Vec::new();
    for ch in chars {
        let glyph = renderer.render(*ch);
        if !renderer.has_glyph(*ch) || glyph.iter().all(|b| *b == 0) {
            if ch.is_whitespace() {
                allowed_empty_glyphs.push(slot_symbol(*ch));
            } else {
                empty_glyphs.push(ch.to_string());
            }
        } else {
            nonempty_glyphs += 1;
        }
    }
    Ok(RenderReport {
        font_path: font_path.display().to_string(),
        fallback_font_path: fallback_font_path.map(|path| path.display().to_string()),
        total_chars: chars.len(),
        nonempty_glyphs,
        allowed_empty_glyphs,
        empty_glyphs,
    })
}

#[cfg(test)]
#[path = "check_glyphs_tests.rs"]
mod tests;
