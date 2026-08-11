//! Five-stage translation loader.
//!
//! Translations live as `region_NN.json` files under one of five sibling
//! directories (`raw/`, `in_progress/`, `needs_review/`, `needs_human_review/`,
//! `complete/`). The build pipeline picks the highest-quality stage that
//! has a copy of the requested region; ties go to the more polished
//! folder. Callers may restrict the search via an `include` filter so a
//! release build can opt out of incomplete drafts.
//!
//! The on-disk JSON schema is intentionally compatible with the dump
//! produced by [`crate::script::dump::region_to_json`] — the dumper writes
//! into `raw/`, the human translator copies the file forward, and the
//! builder reads whatever ended up at the highest-priority stage.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Logical translation stage. Order is significant — `Complete` is the
/// highest-quality state, `Raw` is the untouched dump.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Raw,
    InProgress,
    NeedsReview,
    NeedsHumanReview,
    Complete,
}

impl Stage {
    /// Folder name used on disk. Matches `assets/translations/scripts/<x>/`.
    pub fn dir_name(&self) -> &'static str {
        match self {
            Stage::Raw => "raw",
            Stage::InProgress => "in_progress",
            Stage::NeedsReview => "needs_review",
            Stage::NeedsHumanReview => "needs_human_review",
            Stage::Complete => "complete",
        }
    }

    /// Higher = more polished. The build pipeline prefers higher-priority
    /// stages when more than one folder has the same region.
    pub fn priority(&self) -> u8 {
        match self {
            Stage::Raw => 0,
            Stage::InProgress => 1,
            Stage::NeedsReview => 2,
            Stage::NeedsHumanReview => 3,
            Stage::Complete => 4,
        }
    }

    /// Every stage in priority order (Raw first, Complete last).
    pub fn all() -> [Stage; 5] {
        [
            Stage::Raw,
            Stage::InProgress,
            Stage::NeedsReview,
            Stage::NeedsHumanReview,
            Stage::Complete,
        ]
    }

    /// Parse a CLI-friendly stage name (`raw`, `in_progress`, …). Returns
    /// `None` for unknown labels so the CLI can render a clear error.
    pub fn from_name(s: &str) -> Option<Stage> {
        match s {
            "raw" => Some(Stage::Raw),
            "in_progress" => Some(Stage::InProgress),
            "needs_review" => Some(Stage::NeedsReview),
            "needs_human_review" => Some(Stage::NeedsHumanReview),
            "complete" => Some(Stage::Complete),
            _ => None,
        }
    }
}

/// On-disk locations of the five stage folders.
#[derive(Debug, Clone)]
pub struct StageDirs {
    pub raw: PathBuf,
    pub in_progress: PathBuf,
    pub needs_review: PathBuf,
    pub needs_human_review: PathBuf,
    pub complete: PathBuf,
}

impl StageDirs {
    /// Build the standard layout under `base` — i.e.
    /// `base/raw`, `base/in_progress`, … `base/complete`.
    pub fn under(base: &Path) -> Self {
        StageDirs {
            raw: base.join(Stage::Raw.dir_name()),
            in_progress: base.join(Stage::InProgress.dir_name()),
            needs_review: base.join(Stage::NeedsReview.dir_name()),
            needs_human_review: base.join(Stage::NeedsHumanReview.dir_name()),
            complete: base.join(Stage::Complete.dir_name()),
        }
    }

    /// Path to the stage folder for `stage`.
    pub fn dir_for(&self, stage: Stage) -> &Path {
        match stage {
            Stage::Raw => &self.raw,
            Stage::InProgress => &self.in_progress,
            Stage::NeedsReview => &self.needs_review,
            Stage::NeedsHumanReview => &self.needs_human_review,
            Stage::Complete => &self.complete,
        }
    }

    /// File path for a single-file `region_NN.json` under the given
    /// stage. Existence is **not** checked — callers do that as part of
    /// the resolver. For chunked regions (`region_NN_MM.json`), use
    /// [`Self::region_chunk_paths`].
    pub fn region_path(&self, stage: Stage, region_id: u8) -> PathBuf {
        self.dir_for(stage)
            .join(format!("region_{region_id:02}.json"))
    }

    /// All chunk files for a region under `stage`, sorted by chunk
    /// index. Returns an empty `Vec` when no chunks exist (caller falls
    /// back to single-file `region_path`). Uses fs::read_dir instead of a
    /// glob crate to keep dependencies minimal.
    pub fn region_chunk_paths(&self, stage: Stage, region_id: u8) -> std::io::Result<Vec<PathBuf>> {
        let dir = self.dir_for(stage);
        let prefix = format!("region_{region_id:02}_");
        let mut hits: Vec<(u32, PathBuf)> = Vec::new();
        let entries = match std::fs::read_dir(dir) {
            Ok(it) => it,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        for entry in entries.flatten() {
            let name = match entry.file_name().into_string() {
                Ok(s) => s,
                Err(_) => continue,
            };
            if !name.starts_with(&prefix) || !name.ends_with(".json") {
                continue;
            }
            // Extract the chunk index from "region_NN_MM.json" — the
            // bytes between the prefix and the trailing ".json".
            let mid = &name[prefix.len()..name.len() - ".json".len()];
            if let Ok(idx) = mid.parse::<u32>() {
                hits.push((idx, entry.path()));
            }
        }
        hits.sort_by_key(|(idx, _)| *idx);
        Ok(hits.into_iter().map(|(_, p)| p).collect())
    }
}

/// Loaded translation for a single region, with the stage it was sourced
/// from. The body is left as `serde_json::Value` so callers can inspect
/// any extra fields the human added; the builder will only consume the
/// `entries[].tokens` shape.
#[derive(Debug, Clone)]
pub struct RegionTranslation {
    pub region_id: u8,
    pub stage: Stage,
    pub source_path: PathBuf,
    pub document: Value,
}

/// Errors raised by the resolver. Distinct from `anyhow::Error` so the CLI
/// can present "missing region" differently from "JSON parse error".
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("region {region_id} not found in any of the requested stages")]
    MissingRegion { region_id: u8 },
    #[error("io error reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("malformed JSON at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    /// A chunked region's chunks disagree on a metadata field (e.g.
    /// `pointer_count`), or a chunk file has an unexpected structure
    /// (root not an object, missing required fields).
    #[error("chunk schema mismatch at {path}: {reason}")]
    Schema { path: PathBuf, reason: String },
}

/// Resolve a region to its highest-priority on-disk translation.
///
/// `include` filters which stages are considered (an empty slice falls
/// back to **all** five so the call site is ergonomic for "include
/// everything"). The resolver inspects `Complete` → … → `Raw` (i.e.
/// descending priority) and returns the first match.
pub fn load_translation(
    stages: &StageDirs,
    region_id: u8,
    include: &[Stage],
) -> Result<RegionTranslation, LoadError> {
    let allowed: Vec<Stage> = if include.is_empty() {
        Stage::all().to_vec()
    } else {
        include.to_vec()
    };
    // Priority-descending so Complete is examined first.
    let mut sorted = allowed;
    sorted.sort_by_key(|s| std::cmp::Reverse(s.priority()));

    for stage in sorted {
        // Try single-file `region_NN.json` first.
        let path = stages.region_path(stage, region_id);
        match std::fs::read_to_string(&path) {
            Ok(body) => {
                let document: Value = serde_json::from_str(&body).map_err(|e| LoadError::Json {
                    path: path.clone(),
                    source: e,
                })?;
                return Ok(RegionTranslation {
                    region_id,
                    stage,
                    source_path: path,
                    document,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Fall through to chunk discovery.
            }
            Err(e) => {
                return Err(LoadError::Io { path, source: e });
            }
        }

        // No single file → look for `region_NN_MM.json` chunks.
        let chunk_paths =
            stages
                .region_chunk_paths(stage, region_id)
                .map_err(|e| LoadError::Io {
                    path: stages.dir_for(stage).to_path_buf(),
                    source: e,
                })?;
        if chunk_paths.is_empty() {
            continue;
        }
        let document = load_and_merge_chunks(&chunk_paths)?;
        return Ok(RegionTranslation {
            region_id,
            stage,
            // Report the first chunk's path as the source — best we can
            // do for a multi-file region. Callers that need every chunk
            // path can re-run `region_chunk_paths`.
            source_path: chunk_paths.into_iter().next().unwrap(),
            document,
        });
    }
    Err(LoadError::MissingRegion { region_id })
}

/// Read every chunk file in `paths` (assumed sorted by `chunk_index`)
/// and merge their `entries` arrays into a single combined region
/// document. The merged document drops `chunk_index` / `chunk_total` and
/// uses the metadata from the first chunk; metadata mismatches between
/// chunks raise a `LoadError::Json` against the offending chunk path.
fn load_and_merge_chunks(paths: &[PathBuf]) -> Result<Value, LoadError> {
    use serde_json::{Map, json};

    let mut merged_entries: Vec<Value> = Vec::new();
    let mut combined_meta: Option<Map<String, Value>> = None;

    // Fields that must agree across every chunk for the merge to be
    // semantically valid (we deliberately don't include `entries`).
    const SHARED_FIELDS: &[&str] = &[
        "region_id",
        "label",
        "payload_base",
        "pointer_table_offset",
        "pointer_count",
        "pointer_base",
    ];

    for path in paths {
        let body = std::fs::read_to_string(path).map_err(|e| LoadError::Io {
            path: path.clone(),
            source: e,
        })?;
        let v: Value = serde_json::from_str(&body).map_err(|e| LoadError::Json {
            path: path.clone(),
            source: e,
        })?;
        let obj = v.as_object().ok_or_else(|| LoadError::Schema {
            path: path.clone(),
            reason: "chunk root must be a JSON object".to_string(),
        })?;

        // First chunk seeds the metadata; later chunks must match.
        if combined_meta.is_none() {
            let mut m = Map::new();
            for &k in SHARED_FIELDS {
                if let Some(val) = obj.get(k) {
                    m.insert(k.to_string(), val.clone());
                }
            }
            combined_meta = Some(m);
        } else if let Some(first) = combined_meta.as_ref() {
            for &k in SHARED_FIELDS {
                let a = first.get(k);
                let b = obj.get(k);
                if a != b {
                    return Err(LoadError::Schema {
                        path: path.clone(),
                        reason: format!("chunk metadata for `{k}` disagrees with first chunk"),
                    });
                }
            }
        }

        if let Some(arr) = obj.get("entries").and_then(Value::as_array) {
            merged_entries.extend(arr.iter().cloned());
        }
    }

    let mut root = combined_meta.unwrap_or_default();
    root.insert("entries".to_string(), json!(merged_entries));
    Ok(Value::Object(root))
}

/// Convenience: load every region the caller is interested in. Missing
/// regions are returned as `Err(LoadError::MissingRegion)` for that single
/// region — callers may either propagate or skip them.
pub fn load_translations<I>(
    stages: &StageDirs,
    region_ids: I,
    include: &[Stage],
) -> Result<Vec<RegionTranslation>>
where
    I: IntoIterator<Item = u8>,
{
    let mut out = Vec::new();
    for id in region_ids {
        let t = load_translation(stages, id, include)
            .with_context(|| format!("loading translation for region {id}"))?;
        out.push(t);
    }
    Ok(out)
}

/// Enforce the per-entry approval contract for a selected stage.
///
/// Preview stages intentionally accept mixed entry statuses so reviewers can
/// build work in progress. A file promoted to `complete/`, however, may only
/// contain entries explicitly marked `complete`; a missing status is not an
/// approval.
pub fn validate_stage_entry_statuses(stage: Stage, document: &Value) -> Result<()> {
    if stage != Stage::Complete {
        return Ok(());
    }

    let entries = document
        .get("entries")
        .and_then(Value::as_array)
        .context("complete translation document is missing an entries array")?;

    for (position, entry) in entries.iter().enumerate() {
        let index = entry
            .get("index")
            .and_then(Value::as_u64)
            .map(|value| value.to_string())
            .unwrap_or_else(|| format!("position {position}"));
        let status = entry.get("status").and_then(Value::as_str);
        if status != Some("complete") {
            bail!(
                "complete translation entry {index} has status {:?}; expected \"complete\"",
                status.unwrap_or("<missing>")
            );
        }
    }

    Ok(())
}

#[cfg(test)]
#[path = "translations_tests.rs"]
mod tests;
