//! Text-patch stage of the build pipeline.
//!
//! Reads the 22 region translations from the configured stage folders,
//! re-serialises every entry's token stream via [`script::serialise_tokens`],
//! and lays the resulting bytes into a working copy of `dungeon_12B1.bin`
//! at each entry's *original* `ptr_value` offset. The pointer table for
//! every region is rewritten alongside the payload.
//!
//! The "place at original ptr_value" strategy (instead of packing entries
//! sequentially the way [`script::build_region`] does for fresh layouts)
//! is what makes the raw-JP round-trip byte-identical: the dungeon bytes
//! that the patch overwrites are exactly the bytes that come back out of
//! the SJIS decoder + re-encoder, and every gap between entries stays as
//! the original dungeon image had it.
//!
//! Region payloads are not laid out in isolation. Group 1 (file
//! `0x18000..=0x1BFFF`, 16 KiB) is shared by 21 of the 22 regions; group
//! 2 (`0x1C000..=0x21FFF`, 24 KiB) holds region 2 alone. Because every
//! region's `pointer_base` is `$8000`, the file offset for an entry is
//! `region.section_base + (ptr_value - 0x8000)` — and writes from one
//! region cannot collide with another region's payload as long as the
//! original ptr_values are preserved. If a translated entry no longer fits
//! before the next original pointer, the builder may relocate just that
//! entry into a same-group 0xFF free run and rewrite the owning pointer
//! table slot(s).
//!
//! Failure modes that aren't fatal in MVP — a region missing from every
//! stage folder, or a `BuildError` from `serialise_tokens` — are turned
//! into a structured `TextPatchResult` so the CLI can print a summary
//! without aborting the rest of the build.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use serde::Serialize;

use crate::disc::sector::USER_DATA_SIZE;
use crate::disc::tracked::TrackedDisc;
use crate::script::build::{ScriptBuildOptions, serialise_tokens};
use crate::script::inline::{inline_to_tokens, tokens_to_inline};
use crate::script::json::entries_from_json;
use crate::script::parse::Entry;
use crate::script::region::{REGIONS, RegionMeta};
use crate::script::translations::{
    LoadError, Stage, StageDirs, load_translation, validate_stage_entry_statuses,
};

use super::korean_font_placement::{
    COMPRESSED_FONT_GROUP1_RESERVE_START, COMPRESSED_FONT_GROUP2_RESERVE_START,
    COMPRESSED_FONT_TEXT_RESERVATIONS,
};

const TEXT_GROUP1_START: u32 = 0x18000;
const TEXT_GROUP1_END: u32 = 0x1C000;
const TEXT_GROUP2_START: u32 = 0x1C000;
const TEXT_GROUP2_END: u32 = 0x22000;
const TEXT_RELOCATION_FILL: u8 = 0xFF;
const TEXT_COMPACTION_PROTECTED_RANGES: &[ByteRange] = &[
    // Unreferenced text-like tail retained conservatively in case a caller
    // reaches it without going through a region pointer table.
    ByteRange {
        start: 0x1830B,
        end: 0x18318,
    },
    // Non-text lookup bytes embedded in group 1.
    ByteRange {
        start: 0x1AFB6,
        end: 0x1AFC6,
    },
    ByteRange {
        start: COMPRESSED_FONT_GROUP1_RESERVE_START,
        end: TEXT_GROUP1_END,
    },
    ByteRange {
        start: COMPRESSED_FONT_GROUP2_RESERVE_START,
        end: TEXT_GROUP2_END,
    },
];

/// Inputs to [`apply_text_patch`].
#[derive(Debug)]
pub struct TextPatchOptions {
    /// On-disk locations of the five translation stage folders.
    pub stages: StageDirs,
    /// Stages to consider, in priority order. Empty means "all five"
    /// (matches `load_translation`'s default).
    pub include_stages: Vec<Stage>,
    /// Region IDs to include. `None` means "every region in [`REGIONS`]".
    pub only_regions: Option<Vec<u8>>,
    /// Region IDs to skip even if present in `only_regions`.
    pub except_regions: Vec<u8>,
    /// When a translation produces an `EncodeError::Unmapped`, fall back
    /// to Shift-JIS so untranslated Japanese still rebuilds.
    pub fallback_to_shift_jis: bool,
    /// Forwarded to `serialise_tokens`. The slot table is what enables
    /// Hangul-bearing translations to encode without falling back.
    pub script_opts: ScriptBuildOptions,
    /// Repack every selected entry into the two known text groups. Production
    /// enables this only when the font stage also reserves its compressed
    /// storage tails; raw-JP round trips keep original pointers byte-identical.
    pub compact_all_text: bool,
    /// Build-time entry overrides used by focused PoCs. These leave the
    /// translation tree untouched while forcing one reachable entry
    /// through the normal serializer and pointer-table rewrite.
    pub entry_overrides: Vec<TextEntryOverride>,
    /// When true, log each region's outcome to stdout.
    pub verbose: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEntryOverride {
    pub region_id: u8,
    pub entry_index: u32,
    pub ko: String,
}

impl Default for TextPatchOptions {
    fn default() -> Self {
        TextPatchOptions {
            stages: StageDirs::under(std::path::Path::new("assets/translations/scripts")),
            include_stages: Vec::new(),
            only_regions: None,
            except_regions: Vec::new(),
            fallback_to_shift_jis: true,
            script_opts: ScriptBuildOptions::default(),
            compact_all_text: false,
            entry_overrides: Vec::new(),
            verbose: false,
        }
    }
}

/// Per-region outcome. Surfaced through [`TextPatchResult`] so the CLI
/// can summarise builds even when some regions fall out.
#[derive(Debug, Clone, Serialize)]
pub struct RegionOutcome {
    pub region_id: u8,
    pub stage: Option<Stage>,
    pub source_path: Option<PathBuf>,
    pub status: RegionStatus,
    /// Total payload bytes written (sum across entries; 0 when skipped).
    pub payload_bytes_written: u32,
    /// Entries moved out of their original pointer gap into a same-group
    /// free run. These still count as `Built`.
    pub relocated_entries: u32,
}

#[derive(Debug, Clone, Serialize)]
pub enum RegionStatus {
    /// Region was rebuilt and written into the dungeon image.
    Built,
    /// Region was filtered out by `only_regions`/`except_regions`.
    Filtered,
    /// No stage folder had a translation for this region.
    MissingTranslation,
    /// `serialise_tokens` raised an error; bytes were not committed.
    BuildFailed { reason: String },
    /// The serialised payload would have collided with another entry's
    /// reserved region (i.e. extended past the next entry's `ptr_value`).
    PayloadOverflow {
        entry_index: u32,
        ptr_value: u16,
        wrote: u32,
        available: u32,
    },
    /// JSON failed to parse / convert into [`Entry`] objects.
    JsonInvalid { reason: String },
}

/// Aggregate of every region's outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TextRelocationRecord {
    pub region_id: u8,
    pub entry_order: u32,
    pub pointer_indexes: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub korean_text: Option<String>,
    pub built_text: String,
    pub original_ptr: u16,
    pub relocated_ptr: u16,
    pub original_file_offset: u32,
    pub relocated_file_offset: u32,
    pub serialized_bytes: u32,
    pub original_raw_bytes: u32,
    pub available_bytes: u32,
}

/// Aggregate of every region's outcome.
#[derive(Debug, Default, Clone, Serialize)]
pub struct TextPatchResult {
    pub outcomes: Vec<RegionOutcome>,
    pub relocations: Vec<TextRelocationRecord>,
}

impl TextPatchResult {
    pub fn regions_built(&self) -> u8 {
        self.outcomes
            .iter()
            .filter(|o| matches!(o.status, RegionStatus::Built))
            .count() as u8
    }
    pub fn regions_skipped(&self) -> u8 {
        self.outcomes
            .iter()
            .filter(|o| {
                matches!(
                    o.status,
                    RegionStatus::Filtered | RegionStatus::MissingTranslation
                )
            })
            .count() as u8
    }
    pub fn regions_failed(&self) -> Vec<u8> {
        self.outcomes
            .iter()
            .filter(|o| {
                matches!(
                    o.status,
                    RegionStatus::BuildFailed { .. }
                        | RegionStatus::PayloadOverflow { .. }
                        | RegionStatus::JsonInvalid { .. }
                )
            })
            .map(|o| o.region_id)
            .collect()
    }
    pub fn total_payload_bytes(&self) -> u32 {
        self.outcomes.iter().map(|o| o.payload_bytes_written).sum()
    }
    pub fn total_relocated_entries(&self) -> u32 {
        self.outcomes.iter().map(|o| o.relocated_entries).sum()
    }
}

struct PatchedRegion {
    outcome: RegionOutcome,
    relocations: Vec<TextRelocationRecord>,
}

/// Apply the text patch in-place onto the dungeon binary, then write
/// the modified bytes back to `disc` via `write_user_data`.
///
/// `dungeon_lba` is the LBA on the data track's BIN file (i.e. it
/// already includes the cue's pregap). `dungeon_byte_size` must be a
/// multiple of `USER_DATA_SIZE`.
pub fn apply_text_patch(
    disc: &mut TrackedDisc,
    dungeon_lba: u32,
    dungeon_byte_size: u32,
    options: &TextPatchOptions,
) -> Result<TextPatchResult> {
    if !(dungeon_byte_size as usize).is_multiple_of(USER_DATA_SIZE) {
        return Err(anyhow!(
            "dungeon byte size {dungeon_byte_size} is not a multiple of {USER_DATA_SIZE}"
        ));
    }
    let sector_count = dungeon_byte_size / USER_DATA_SIZE as u32;

    // 1. Build an in-memory copy of the dungeon binary by concatenating
    //    user-data of every covered sector. Pointer tables and payload
    //    pages all live inside this 0x32800-byte window for Madou 1.
    let mut dungeon: Vec<u8> = Vec::with_capacity(dungeon_byte_size as usize);
    for i in 0..sector_count {
        let lba = dungeon_lba + i;
        let user = disc
            .read_user_data(lba)
            .map_err(|e| anyhow!("read dungeon LBA {lba}: {e}"))?;
        dungeon.extend_from_slice(user);
    }

    let mut result = TextPatchResult::default();
    let compact_all = options.compact_all_text
        && options.only_regions.is_none()
        && options.except_regions.is_empty();
    let mut relocator = RelocationAllocator::new(&dungeon, compact_all);
    if compact_all {
        relocator.clear_compaction_space(&mut dungeon);
    }

    for meta in REGIONS.iter() {
        let patched = patch_one_region(&mut dungeon, meta, options, &mut relocator)?;
        if options.verbose {
            log_outcome(&patched.outcome);
        }
        result.relocations.extend(patched.relocations);
        result.outcomes.push(patched.outcome);
    }
    relocator.retire_original_ranges(&mut dungeon);

    if compact_all {
        let failed = result.regions_failed();
        if !failed.is_empty() {
            bail!(
                "full text compaction aborted transactionally because region(s) {failed:?} failed"
            );
        }
    }

    // 2. Write the modified dungeon image back to the disc. We only
    //    write back if at least one region was successfully built —
    //    that way `--except-region <every>` is a true no-op and an
    //    empty translation tree leaves the disc untouched.
    if result.regions_built() > 0 {
        disc.write_user_data(dungeon_lba, &dungeon, "text")
            .map_err(|e| anyhow!("write dungeon back: {e}"))?;
    }

    Ok(result)
}

fn region_filtered(opts: &TextPatchOptions, id: u8) -> bool {
    if opts.except_regions.contains(&id) {
        return true;
    }
    if let Some(only) = &opts.only_regions
        && !only.contains(&id)
    {
        return true;
    }
    false
}

/// Outcome shape for the early `Filtered` / `MissingTranslation` exits
/// that fire before any translation file has been resolved.
fn outcome_no_translation(region_id: u8, status: RegionStatus) -> RegionOutcome {
    RegionOutcome {
        region_id,
        stage: None,
        source_path: None,
        status,
        payload_bytes_written: 0,
        relocated_entries: 0,
    }
}

/// Returns a closure that stamps `RegionOutcome`s for one region whose
/// translation has already been resolved. `source_path` is cloned exactly
/// once (into the closure capture); each call site only needs to supply
/// the `RegionStatus` + payload byte count.
fn outcome_builder(
    region_id: u8,
    stage: Stage,
    source_path: PathBuf,
) -> impl Fn(RegionStatus, u32, u32) -> RegionOutcome {
    move |status, payload_bytes_written, relocated_entries| RegionOutcome {
        region_id,
        stage: Some(stage),
        source_path: Some(source_path.clone()),
        status,
        payload_bytes_written,
        relocated_entries,
    }
}

/// Failure modes for the per-entry serialisation pass. Mirrors the two
/// `RegionStatus` variants the loop is allowed to produce and lets the
/// caller stay flat.
enum SerializeError {
    BuildFailed {
        reason: String,
    },
    PayloadOverflow {
        entry_index: u32,
        ptr_value: u16,
        wrote: u32,
        available: u32,
    },
}

fn patch_one_region(
    dungeon: &mut [u8],
    meta: &RegionMeta,
    options: &TextPatchOptions,
    relocator: &mut RelocationAllocator,
) -> Result<PatchedRegion> {
    if region_filtered(options, meta.id) {
        return Ok(PatchedRegion {
            outcome: outcome_no_translation(meta.id, RegionStatus::Filtered),
            relocations: Vec::new(),
        });
    }

    // Resolve a translation file. Missing entries are an outcome, not a
    // hard error, so the CLI can still rebuild whatever did land.
    let translation = match load_translation(&options.stages, meta.id, &options.include_stages) {
        Ok(t) => t,
        Err(LoadError::MissingRegion { .. }) => {
            return Ok(PatchedRegion {
                outcome: outcome_no_translation(meta.id, RegionStatus::MissingTranslation),
                relocations: Vec::new(),
            });
        }
        Err(other) => return Err(anyhow!("load translation r{}: {}", meta.id, other)),
    };

    let make = outcome_builder(meta.id, translation.stage, translation.source_path.clone());
    let report_texts = entry_report_texts(&translation.document);

    if let Err(reason) = validate_stage_entry_statuses(translation.stage, &translation.document) {
        return Ok(PatchedRegion {
            outcome: make(
                RegionStatus::BuildFailed {
                    reason: format!("translation approval gate: {reason}"),
                },
                0,
                0,
            ),
            relocations: Vec::new(),
        });
    }

    let mut entries = match entries_from_json(&translation.document) {
        Ok(e) => e,
        Err(reason) => {
            return Ok(PatchedRegion {
                outcome: make(
                    RegionStatus::JsonInvalid {
                        reason: reason.to_string(),
                    },
                    0,
                    0,
                ),
                relocations: Vec::new(),
            });
        }
    };
    if let Err(reason) = apply_entry_overrides(meta.id, &mut entries, &options.entry_overrides) {
        return Ok(PatchedRegion {
            outcome: make(
                RegionStatus::BuildFailed {
                    reason: reason.to_string(),
                },
                0,
                0,
            ),
            relocations: Vec::new(),
        });
    }

    let payload_opts = build_payload_opts(options);
    let sorted_ptrs = collect_sorted_ptrs(&entries);

    // Relocation planning is transactional per region. A failed region must
    // not consume space or publish retired/live ranges that were never
    // written to the dungeon image.
    let mut region_relocator = relocator.clone();
    let serialize_result = match serialize_entries(
        meta,
        dungeon,
        &mut entries,
        &sorted_ptrs,
        &payload_opts,
        &mut region_relocator,
        &report_texts,
    ) {
        Ok(p) => p,
        Err(SerializeError::BuildFailed { reason }) => {
            return Ok(PatchedRegion {
                outcome: make(RegionStatus::BuildFailed { reason }, 0, 0),
                relocations: Vec::new(),
            });
        }
        Err(SerializeError::PayloadOverflow {
            entry_index,
            ptr_value,
            wrote,
            available,
        }) => {
            return Ok(PatchedRegion {
                outcome: make(
                    RegionStatus::PayloadOverflow {
                        entry_index,
                        ptr_value,
                        wrote,
                        available,
                    },
                    0,
                    0,
                ),
                relocations: Vec::new(),
            });
        }
    };

    let total_bytes: u32 = serialize_result
        .placements
        .iter()
        .map(|(_, b)| b.len() as u32)
        .fold(0u32, |a, b| a.saturating_add(b));

    if let Err(reason) = write_placements(dungeon, meta, &serialize_result.placements) {
        return Ok(PatchedRegion {
            outcome: make(RegionStatus::BuildFailed { reason }, 0, 0),
            relocations: Vec::new(),
        });
    }
    if let Err(reason) = rebuild_pointer_table(dungeon, meta, &entries) {
        return Ok(PatchedRegion {
            outcome: make(RegionStatus::BuildFailed { reason }, 0, 0),
            relocations: Vec::new(),
        });
    }
    *relocator = region_relocator;

    Ok(PatchedRegion {
        outcome: make(
            RegionStatus::Built,
            total_bytes,
            serialize_result.relocated_entries,
        ),
        relocations: serialize_result.relocations,
    })
}

fn apply_entry_overrides(
    region_id: u8,
    entries: &mut [Entry],
    overrides: &[TextEntryOverride],
) -> Result<()> {
    for override_ in overrides.iter().filter(|o| o.region_id == region_id) {
        let entry = entries
            .iter_mut()
            .find(|e| e.order == override_.entry_index)
            .ok_or_else(|| {
                anyhow!(
                    "override target r{} entry {} not found",
                    region_id,
                    override_.entry_index
                )
            })?;
        entry.tokens = inline_to_tokens(&override_.ko).map_err(|err| {
            anyhow!(
                "override r{} entry {} inline parse failed: {}",
                region_id,
                override_.entry_index,
                err
            )
        })?;
    }
    Ok(())
}

fn build_payload_opts(options: &TextPatchOptions) -> ScriptBuildOptions {
    let mut payload_opts = ScriptBuildOptions {
        spec: options.script_opts.spec.clone(),
        slot_table: options.script_opts.slot_table.clone(),
        fallback_to_shift_jis: options.fallback_to_shift_jis,
        prefer_two_byte_slots: options.script_opts.prefer_two_byte_slots,
    };
    // Per-entry serialisation doesn't itself enforce the spec budget —
    // the per-region `region_payload_limit_default_bytes` is a soft cap
    // we re-validate at the entry level below. Keep it here so the
    // builder still emits the same payload-overflow error if it ever
    // wires it back in.
    payload_opts.spec.region_payload_limit_default_bytes = payload_opts
        .spec
        .region_payload_limit_default_bytes
        .max(0x8000);
    payload_opts
}

fn collect_sorted_ptrs(entries: &[Entry]) -> Vec<u16> {
    let mut sorted: Vec<u16> = entries.iter().map(|e| e.ptr_value).collect();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
}

#[derive(Debug, Clone, Default)]
struct EntryReportText {
    source_text: Option<String>,
    korean_text: Option<String>,
}

fn entry_report_texts(doc: &serde_json::Value) -> BTreeMap<u32, EntryReportText> {
    let mut out = BTreeMap::new();
    let Some(entries) = doc.get("entries").and_then(serde_json::Value::as_array) else {
        return out;
    };
    for entry in entries {
        let Some(order) = entry
            .get("index")
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
        else {
            continue;
        };
        let source_text = nonempty_json_string(entry, "text");
        let korean_text = nonempty_json_string(entry, "ko");
        if source_text.is_some() || korean_text.is_some() {
            out.insert(
                order,
                EntryReportText {
                    source_text,
                    korean_text,
                },
            );
        }
    }
    out
}

fn nonempty_json_string(entry: &serde_json::Value, key: &str) -> Option<String> {
    let s = entry.get(key).and_then(serde_json::Value::as_str)?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

struct SerializeResult {
    placements: Vec<(u16, Vec<u8>)>,
    relocated_entries: u32,
    relocations: Vec<TextRelocationRecord>,
}

fn serialize_entries(
    meta: &RegionMeta,
    dungeon: &[u8],
    entries: &mut [Entry],
    sorted_ptrs: &[u16],
    payload_opts: &ScriptBuildOptions,
    relocator: &mut RelocationAllocator,
    report_texts: &BTreeMap<u32, EntryReportText>,
) -> std::result::Result<SerializeResult, SerializeError> {
    let mut placements: Vec<(u16, Vec<u8>)> = Vec::with_capacity(entries.len());
    let mut relocated_entries = 0u32;
    let mut relocations = Vec::new();

    for (entry_index, entry) in entries.iter_mut().enumerate() {
        let serialized = serialise_tokens(meta.id, entry_index as u32, &entry.tokens, payload_opts)
            .map_err(|err| SerializeError::BuildFailed {
                reason: err.to_string(),
            })?;

        // Gap budget: bytes available before the next-larger ptr (or
        // the end of the dungeon image, for the last entry). Entries
        // whose serialised tail falls past `next_ptr` are accepted iff
        // the bytes they want to write *match* what is already in the
        // dungeon image at that offset — that's the "shared sub-script
        // tail" pattern that the original Japanese build relies on
        // (e.g. region 2 entry 54 / 55 share their last ten bytes).
        let original_ptr = entry.ptr_value;
        let next_ptr_opt = sorted_ptrs.iter().find(|p| **p > original_ptr).copied();
        let available: u32 = match next_ptr_opt {
            Some(next) => (next as u32).saturating_sub(original_ptr as u32),
            None => {
                let entry_file_off = resolve_entry_offset(meta, original_ptr);
                (dungeon.len() as u32).saturating_sub(entry_file_off)
            }
        };

        if relocator.compact_all {
            let relocated_ptr = relocator.allocate(meta, serialized.len() as u32).ok_or(
                SerializeError::PayloadOverflow {
                    entry_index: entry_index as u32,
                    ptr_value: original_ptr,
                    wrote: serialized.len() as u32,
                    available,
                },
            )?;
            relocations.push(TextRelocationRecord {
                region_id: meta.id,
                entry_order: entry.order,
                pointer_indexes: entry.indexes.clone(),
                source_text: report_texts
                    .get(&entry.order)
                    .and_then(|text| text.source_text.clone()),
                korean_text: report_texts
                    .get(&entry.order)
                    .and_then(|text| text.korean_text.clone()),
                built_text: tokens_to_inline(&entry.tokens),
                original_ptr,
                relocated_ptr,
                original_file_offset: resolve_entry_offset(meta, original_ptr),
                relocated_file_offset: resolve_entry_offset(meta, relocated_ptr),
                serialized_bytes: serialized.len() as u32,
                original_raw_bytes: entry.raw.len() as u32,
                available_bytes: available,
            });
            entry.ptr_value = relocated_ptr;
            relocated_entries += 1;
            let start = resolve_entry_offset(meta, relocated_ptr);
            let len = serialized.len() as u32;
            placements.push((relocated_ptr, serialized));
            relocator.record_live_range(ByteRange {
                start,
                end: start + len,
            });
            continue;
        }

        if serialized.len() as u32 > available
            && !tail_matches(dungeon, meta, original_ptr, &serialized, available)
        {
            relocator.release_original(meta, original_ptr, entry.raw.len() as u32, available);
            if let Some(relocated_ptr) = relocator.allocate(meta, serialized.len() as u32) {
                relocations.push(TextRelocationRecord {
                    region_id: meta.id,
                    entry_order: entry.order,
                    pointer_indexes: entry.indexes.clone(),
                    source_text: report_texts
                        .get(&entry.order)
                        .and_then(|text| text.source_text.clone()),
                    korean_text: report_texts
                        .get(&entry.order)
                        .and_then(|text| text.korean_text.clone()),
                    built_text: tokens_to_inline(&entry.tokens),
                    original_ptr,
                    relocated_ptr,
                    original_file_offset: resolve_entry_offset(meta, original_ptr),
                    relocated_file_offset: resolve_entry_offset(meta, relocated_ptr),
                    serialized_bytes: serialized.len() as u32,
                    original_raw_bytes: entry.raw.len() as u32,
                    available_bytes: available,
                });
                entry.ptr_value = relocated_ptr;
                relocated_entries += 1;
                placements.push((relocated_ptr, serialized));
                relocator.record_live_range(ByteRange {
                    start: resolve_entry_offset(meta, relocated_ptr),
                    end: resolve_entry_offset(meta, relocated_ptr)
                        + placements.last().expect("just pushed").1.len() as u32,
                });
                continue;
            } else {
                return Err(SerializeError::PayloadOverflow {
                    entry_index: entry_index as u32,
                    ptr_value: original_ptr,
                    wrote: serialized.len() as u32,
                    available,
                });
            }
        }

        placements.push((original_ptr, serialized));
        relocator.record_live_range(ByteRange {
            start: resolve_entry_offset(meta, original_ptr),
            end: resolve_entry_offset(meta, original_ptr)
                + placements.last().expect("just pushed").1.len() as u32,
        });
    }

    Ok(SerializeResult {
        placements,
        relocated_entries,
        relocations,
    })
}

/// Tail-overlap escape hatch. Compare every byte beyond the gap with
/// what the dungeon image already has at the same offset; if they
/// match, this is just a shared tail and the write is idempotent.
fn tail_matches(
    dungeon: &[u8],
    meta: &RegionMeta,
    ptr_value: u16,
    serialized: &[u8],
    available: u32,
) -> bool {
    let entry_file_off = resolve_entry_offset(meta, ptr_value) as usize;
    let tail_start = available as usize;
    let tail_end = serialized.len();
    let dungeon_end = entry_file_off + tail_end;
    dungeon_end <= dungeon.len()
        && dungeon[entry_file_off + tail_start..dungeon_end] == serialized[tail_start..tail_end]
}

fn write_placements(
    dungeon: &mut [u8],
    meta: &RegionMeta,
    placements: &[(u16, Vec<u8>)],
) -> std::result::Result<(), String> {
    for (ptr, bytes) in placements {
        let off = resolve_entry_offset(meta, *ptr) as usize;
        if off + bytes.len() > dungeon.len() {
            return Err(format!(
                "ptr 0x{ptr:04X} → file offset 0x{off:X} + {} > dungeon {}",
                bytes.len(),
                dungeon.len()
            ));
        }
        dungeon[off..off + bytes.len()].copy_from_slice(bytes);
    }
    Ok(())
}

/// Rebuild the pointer table for this region. low byte array first,
/// then high byte array. Indexes that aren't covered by any entry are
/// kept as-is (unchanged from the original). This matches the dump's
/// invariant where every legal index points at exactly one entry.
fn rebuild_pointer_table(
    dungeon: &mut [u8],
    meta: &RegionMeta,
    entries: &[Entry],
) -> std::result::Result<(), String> {
    let count = meta.count as usize;
    let lo_off = meta.pointer_table_offset as usize;
    let hi_off = lo_off + count;
    if hi_off + count > dungeon.len() {
        return Err(format!(
            "pointer table runs past dungeon ({} B)",
            dungeon.len()
        ));
    }
    for entry in entries {
        let lo = (entry.ptr_value & 0xFF) as u8;
        let hi = ((entry.ptr_value >> 8) & 0xFF) as u8;
        for &idx in &entry.indexes {
            let idx = idx as usize;
            if idx >= count {
                return Err(format!("pointer index {idx} out of range (count {count})"));
            }
            dungeon[lo_off + idx] = lo;
            dungeon[hi_off + idx] = hi;
        }
    }
    Ok(())
}

fn log_outcome(o: &RegionOutcome) {
    let stage_label = o.stage.map(|s| s.dir_name()).unwrap_or("-");
    let region_id = o.region_id;
    match &o.status {
        RegionStatus::Built if o.relocated_entries > 0 => println!(
            "  region {region_id:>2} [{stage_label}] built {} B ({} relocated)",
            o.payload_bytes_written, o.relocated_entries
        ),
        RegionStatus::Built => {
            println!(
                "  region {region_id:>2} [{stage_label}] built {} B",
                o.payload_bytes_written
            )
        }
        RegionStatus::Filtered => println!("  region {region_id:>2} filtered"),
        RegionStatus::MissingTranslation => {
            println!("  region {region_id:>2} missing translation")
        }
        RegionStatus::BuildFailed { reason } => {
            println!("  region {region_id:>2} BUILD FAILED: {reason}")
        }
        RegionStatus::PayloadOverflow {
            entry_index,
            ptr_value,
            wrote,
            available,
        } => println!(
            "  region {region_id:>2} OVERFLOW entry {entry_index} @ 0x{ptr_value:04X}: wrote {wrote} B / {available} available"
        ),
        RegionStatus::JsonInvalid { reason } => {
            println!("  region {region_id:>2} JSON INVALID: {reason}")
        }
    }
}

/// Resolve an entry pointer to a file offset inside the dungeon binary.
/// Mirrors [`crate::script::region::RegionMeta::resolve`] but returns a
/// `u32` clipped at zero so callers can index into the dungeon buffer
/// without doing the i64-dance themselves. Pointer values below
/// `pointer_base` (which the original game emits for sub-script tails
/// inside region 21 / region 0) resolve to offsets that sit before
/// `section_base` — that's intentional and matches the dump output.
fn resolve_entry_offset(meta: &RegionMeta, ptr: u16) -> u32 {
    let v: i64 = ptr as i64 - meta.pointer_base as i64 + meta.section_base as i64;
    if v < 0 { 0 } else { v as u32 }
}

#[derive(Debug, Clone, Copy)]
struct RelocationRun {
    start: u32,
    end: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ByteRange {
    start: u32,
    end: u32,
}

#[derive(Debug, Default, Clone)]
struct RelocationAllocator {
    runs: Vec<RelocationRun>,
    retired_ranges: Vec<ByteRange>,
    live_ranges: Vec<ByteRange>,
    compact_all: bool,
}

impl RelocationAllocator {
    fn new(dungeon: &[u8], compact_all: bool) -> Self {
        let runs = if compact_all {
            compaction_runs()
        } else {
            let mut runs = Vec::new();
            for (start, end) in [
                (TEXT_GROUP1_START, TEXT_GROUP1_END),
                (TEXT_GROUP2_START, TEXT_GROUP2_END),
            ] {
                runs.extend(scan_free_runs(dungeon, start, end, TEXT_RELOCATION_FILL));
            }
            runs
        };
        Self {
            runs,
            retired_ranges: Vec::new(),
            live_ranges: Vec::new(),
            compact_all,
        }
    }

    fn clear_compaction_space(&self, dungeon: &mut [u8]) {
        for run in compaction_runs() {
            dungeon[run.start as usize..run.end as usize].fill(TEXT_RELOCATION_FILL);
        }
        for range in COMPRESSED_FONT_TEXT_RESERVATIONS {
            dungeon[range.start as usize..range.end as usize].fill(TEXT_RELOCATION_FILL);
        }
    }

    fn allocate(&mut self, meta: &RegionMeta, len: u32) -> Option<u16> {
        if len == 0 {
            return None;
        }
        let (group_start, group_end) = relocation_group_range(meta)?;
        let idx = self
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run)| {
                run.start >= group_start
                    && run.end <= group_end
                    && run.end.saturating_sub(run.start) >= len
            })
            .min_by_key(|(_, run)| run.end.saturating_sub(run.start))
            .map(|(idx, _)| idx)?;
        let off = self.runs[idx].start;
        self.runs[idx].start += len;
        if self.runs[idx].start == self.runs[idx].end {
            self.runs.remove(idx);
        }
        file_offset_to_ptr(meta, off)
    }

    fn release_original(&mut self, meta: &RegionMeta, ptr: u16, raw_len: u32, available: u32) {
        let len = raw_len.min(available);
        if len == 0 {
            return;
        }
        let start = resolve_entry_offset(meta, ptr);
        let end = start.saturating_add(len);
        if let Some((group_start, group_end)) = relocation_group_range(meta)
            && start >= group_start
            && end <= group_end
        {
            let retired = ByteRange { start, end };
            self.retired_ranges.push(retired);
            for free in subtract_live_ranges(retired, &self.live_ranges) {
                self.runs.push(RelocationRun {
                    start: free.start,
                    end: free.end,
                });
            }
            merge_relocation_runs(&mut self.runs);
        }
    }

    fn record_live_range(&mut self, range: ByteRange) {
        self.live_ranges.push(range);
        self.runs = self
            .runs
            .iter()
            .flat_map(|run| {
                subtract_live_ranges(
                    ByteRange {
                        start: run.start,
                        end: run.end,
                    },
                    &[range],
                )
            })
            .map(|free| RelocationRun {
                start: free.start,
                end: free.end,
            })
            .collect();
    }

    fn retire_original_ranges(&self, dungeon: &mut [u8]) {
        for retired in &self.retired_ranges {
            for free in subtract_live_ranges(*retired, &self.live_ranges) {
                let start = free.start as usize;
                let end = free.end as usize;
                if end <= dungeon.len() {
                    dungeon[start..end].fill(TEXT_RELOCATION_FILL);
                }
            }
        }
    }
}

fn compaction_runs() -> Vec<RelocationRun> {
    let mut free = vec![
        ByteRange {
            start: TEXT_GROUP1_START,
            end: TEXT_GROUP1_END,
        },
        ByteRange {
            start: TEXT_GROUP2_START,
            end: TEXT_GROUP2_END,
        },
    ];
    for protected in TEXT_COMPACTION_PROTECTED_RANGES {
        free = free
            .into_iter()
            .flat_map(|range| subtract_live_ranges(range, &[*protected]))
            .collect();
    }
    free.into_iter()
        .map(|range| RelocationRun {
            start: range.start,
            end: range.end,
        })
        .collect()
}

fn merge_relocation_runs(runs: &mut Vec<RelocationRun>) {
    runs.sort_unstable_by_key(|run| run.start);
    let mut merged: Vec<RelocationRun> = Vec::with_capacity(runs.len());
    for run in runs.drain(..) {
        if let Some(last) = merged.last_mut()
            && run.start <= last.end
        {
            last.end = last.end.max(run.end);
            continue;
        }
        merged.push(run);
    }
    *runs = merged;
}

fn relocation_group_range(meta: &RegionMeta) -> Option<(u32, u32)> {
    match meta.section_base {
        TEXT_GROUP1_START => Some((TEXT_GROUP1_START, TEXT_GROUP1_END)),
        TEXT_GROUP2_START => Some((TEXT_GROUP2_START, TEXT_GROUP2_END)),
        _ => None,
    }
}

fn file_offset_to_ptr(meta: &RegionMeta, file_offset: u32) -> Option<u16> {
    let offset_in_group = file_offset as i64 - meta.section_base as i64;
    let ptr = meta.pointer_base as i64 + offset_in_group;
    if !(0..=0xFFFF).contains(&ptr) {
        return None;
    }
    Some(ptr as u16)
}

fn scan_free_runs(dungeon: &[u8], start: u32, end: u32, fill: u8) -> Vec<RelocationRun> {
    let mut out = Vec::new();
    let mut i = start as usize;
    let end = (end as usize).min(dungeon.len());
    while i < end {
        if dungeon[i] == fill {
            let run_start = i;
            i += 1;
            while i < end && dungeon[i] == fill {
                i += 1;
            }
            out.push(RelocationRun {
                start: run_start as u32,
                end: i as u32,
            });
        } else {
            i += 1;
        }
    }
    out
}

fn subtract_live_ranges(range: ByteRange, live_ranges: &[ByteRange]) -> Vec<ByteRange> {
    let mut remaining = vec![range];
    for live in live_ranges {
        let mut next = Vec::new();
        for r in remaining {
            let overlap_start = r.start.max(live.start);
            let overlap_end = r.end.min(live.end);
            if overlap_start >= overlap_end {
                next.push(r);
                continue;
            }
            if r.start < overlap_start {
                next.push(ByteRange {
                    start: r.start,
                    end: overlap_start,
                });
            }
            if overlap_end < r.end {
                next.push(ByteRange {
                    start: overlap_end,
                    end: r.end,
                });
            }
        }
        remaining = next;
        if remaining.is_empty() {
            break;
        }
    }
    remaining
}

#[cfg(test)]
#[path = "text_patch_tests.rs"]
mod tests;
