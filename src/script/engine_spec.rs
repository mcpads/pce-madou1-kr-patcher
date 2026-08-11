//! Geometry + behaviour spec for the dungeon text engine.
//!
//! This is a **loose** model of the engine; values that we have not yet
//! verified on real hardware / emulator are flagged with `TODO_VERIFY` in
//! both code comments and (when the spec is loaded from disk) the on-disk
//! schema. Defaults reflect the static-analysis conclusions of
//! `docs/08_text_engine_analysis.md`.
//!
//! The intent is that `check-overflow` (and any later overflow-aware
//! linters) consume a `TextEngineSpec` value and emit two-tier diagnostics:
//! - hard `Violation`s when a translated entry definitely breaks a known
//!   invariant (e.g. line count exceeds the original-engine limit), and
//! - soft `NeedsEmulatorCheck` advisories when the rule itself is one of
//!   the `TODO_VERIFY` items above.
//!
//! The struct is `serde::Serialize + Deserialize` so a future revision can
//! load overrides from a TOML / JSON file without touching the call sites.
//! Today only the default + an optional JSON spec file are supported.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Geometry of a single text-box mode.
///
/// All sizes are quoted in **pixels** for box dimensions (the original
/// engine fixes these in `dungeon.s:805-813`) and **characters** for line
/// budgets. Per-line character count assumes a fixed-width 16x16 cell for
/// CJK; ASCII / half-width forms are not used by the original Japanese
/// build (see `docs/08` §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxSpec {
    /// Box width in screen pixels. From `dungeon.s:805-813` /
    /// `madou1_notes:210-211`. 144 for left/right, 304 for center.
    pub width_px: u16,
    /// Box height in screen pixels. 48 for every box.
    pub height_px: u16,
    /// Number of CJK cells (16-px wide) that fit on one line. Default
    /// reflects fixed-width assumption in `docs/08` §5.3.
    /// TODO_VERIFY: switch to pixel-based once a variable-width Korean
    /// composition engine is in place.
    pub max_chars_per_line: u16,
    /// Maximum number of lines per box. Original Japanese build = 3
    /// (`docs/08` §3.2, `dungeon.s` `cmp #03` patches at `$08F0/$0959/$0D2B`).
    /// English patch raised this to 4. The Korean patch policy is not yet
    /// finalised, so we default to the original value.
    /// TODO_VERIFY: confirm against Mednafen capture / decide patch policy.
    pub max_lines: u16,
    /// Default advance, in pixels, of one cell. 16 px assumes CJK fixed
    /// width.
    /// TODO_VERIFY: ASCII (half-width) advance and any per-glyph width
    /// table are not yet modelled — the engine treats every byte run as a
    /// uniform-advance stream for now.
    pub default_advance_px: u16,
}

impl BoxSpec {
    /// Original-engine `leftbox` (small msg box on the left).
    pub const LEFT_DEFAULT: BoxSpec = BoxSpec {
        width_px: 144,
        height_px: 48,
        max_chars_per_line: 9,
        max_lines: 3,
        default_advance_px: 16,
    };
    /// Original-engine `rightbox`. Geometry identical to `leftbox`; only
    /// the on-screen position differs.
    pub const RIGHT_DEFAULT: BoxSpec = BoxSpec {
        width_px: 144,
        height_px: 48,
        max_chars_per_line: 9,
        max_lines: 3,
        default_advance_px: 16,
    };
    /// Original-engine `centerbox` (wide one).
    pub const CENTER_DEFAULT: BoxSpec = BoxSpec {
        width_px: 304,
        height_px: 48,
        max_chars_per_line: 19,
        max_lines: 3,
        default_advance_px: 16,
    };
}

/// Which box mode an entry is rendering into. Used both as the simulator
/// state and as the optional `initial_box` parameter to `check_entry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxKind {
    Left,
    Right,
    Center,
}

impl BoxKind {
    pub fn name(&self) -> &'static str {
        match self {
            BoxKind::Left => "left",
            BoxKind::Right => "right",
            BoxKind::Center => "center",
        }
    }
}

/// Top-level engine spec. `Default::default()` returns the analysis-doc
/// numbers from `docs/08_text_engine_analysis.md`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextEngineSpec {
    pub leftbox: BoxSpec,
    pub rightbox: BoxSpec,
    pub centerbox: BoxSpec,
    /// Highest valid op-code byte. Bytes strictly above this are either
    /// SJIS lead-bytes (>=0x80) or, in the gap 0x33..=0x7F, illegal in the
    /// original Japanese build (`docs/08` §2.2, `region.rs:312`).
    /// TODO_VERIFY: confirm op_25..op_2B / op_30 / op_32 are actually used
    /// per region; the static C++ tool merely reserves them.
    pub op_byte_max: u8,
    /// Default per-region payload-byte budget. The dungeon binary keeps two
    /// region-payload pages (`docs/08` §7.1):
    /// - text group 1 (16 KiB at file 0x18000) holds 21 regions,
    /// - text group 2 (24 KiB at file 0x1C000) holds region 2 alone.
    ///
    /// We default to the **smaller** of the two so violations are flagged
    /// conservatively.
    ///
    /// TODO_VERIFY: per-region exact byte budget once we measure how much
    /// each region's payload actually owns inside its shared page.
    pub region_payload_limit_default_bytes: u32,
    /// When true, `check-overflow` should emit `NeedsEmulatorCheck`
    /// advisories alongside hard violations. The CLI flips this on under
    /// `--verbose`.
    #[serde(default)]
    pub emit_emulator_check_advisories: bool,
}

impl Default for TextEngineSpec {
    fn default() -> Self {
        TextEngineSpec {
            leftbox: BoxSpec::LEFT_DEFAULT,
            rightbox: BoxSpec::RIGHT_DEFAULT,
            centerbox: BoxSpec::CENTER_DEFAULT,
            op_byte_max: 0x32,
            // 16 KiB == text group 1 size. Group 2 holds region 2 alone
            // and has 24 KiB; callers that know they are operating on
            // region 2 can override on a per-call basis.
            region_payload_limit_default_bytes: 0x4000,
            emit_emulator_check_advisories: false,
        }
    }
}

impl TextEngineSpec {
    /// Look up the geometry for a given box mode.
    pub fn box_spec(&self, kind: BoxKind) -> &BoxSpec {
        match kind {
            BoxKind::Left => &self.leftbox,
            BoxKind::Right => &self.rightbox,
            BoxKind::Center => &self.centerbox,
        }
    }

    /// Load a spec from a JSON file at `path`. Used by the CLI's
    /// `--spec <path>` flag. The file may be either a complete
    /// `TextEngineSpec` document or — in the future — a partial override
    /// merged onto the default; the partial-merge codepath is not yet
    /// wired up, so today the document must be complete.
    pub fn from_json_path(path: &Path) -> Result<Self> {
        let body = std::fs::read_to_string(path)
            .with_context(|| format!("read engine spec {}", path.display()))?;
        let spec: TextEngineSpec = serde_json::from_str(&body)
            .with_context(|| format!("parse engine spec {}", path.display()))?;
        Ok(spec)
    }

    /// Serialize the current spec to a pretty-printed JSON string. Useful
    /// for the CLI's `--dump-default-spec` flag and for round-trip tests.
    pub fn to_json_string(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

#[cfg(test)]
#[path = "engine_spec_tests.rs"]
mod tests;
