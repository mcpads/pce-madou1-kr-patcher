//! Per-entry overflow simulator.
//!
//! Walk the token stream of one entry as if it were running on the
//! dungeon text engine and flag any line that is too wide, any box that
//! grows past its line budget, and any op-code we cannot statically
//! reason about (these emit a soft `NeedsEmulatorCheck` advisory rather
//! than a hard violation).
//!
//! The model is deliberately loose. See `docs/08_text_engine_analysis.md`
//! §5 for the assumptions; values that we have not yet verified on real
//! hardware are flagged with `TODO_VERIFY` in `engine_spec.rs`.
//!
//! ## What's modelled
//!
//! - `op_leftbox / op_rightbox / op_centerbox` switch the active geometry
//!   and reset the cursor. (The original engine does *not* reset on a
//!   plain box-mode switch — the cursor for that box is whatever was
//!   last written to it. But `check-overflow` is meant to catch the
//!   *worst-case* footprint of a translated line, so we treat each box
//!   switch as a fresh page; if a translator legitimately depends on
//!   sticky cursor state, the resulting false positives are still
//!   actionable signal.)
//! - `op_br` advances to the next line; if that crosses `max_lines`, a soft
//!   `TooManyLines` advisory fires because original JP uses scrolling.
//! - `op_clear` and `op_clear_goto_line2` reset the cursor as documented
//!   in `docs/08` §2.
//! - `op_end` terminates the entry early.
//! - `Text` runs contribute one character per Unicode scalar.
//! - Inline insert ops (`enemy / item1 / item2 / item3 / spell / gold /
//!   player_gold / dungeon_floor_label / *_message / color`) are
//!   non-shared (per `sd.cpp:isSharedOp`) and inject a string at runtime.
//!   Known worst-case source-region widths advance `x_chars`; unresolved
//!   inserts record a `NeedsEmulatorCheck` advisory and advance no cells.
//! - Unknown bytes (0x33..=0x7F or anything above the spec's
//!   `op_byte_max`) emit `UnknownOpAt`.

use std::collections::BTreeMap;

use serde::Serialize;

use super::engine_spec::{BoxKind, TextEngineSpec};
use super::parse::{Region, Token, TokenKind};
use super::region::op_name;

/// One overflow finding for a single entry.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Violation {
    /// A single line on the active box exceeds its `max_chars_per_line`.
    LineTooWide {
        /// Active box at the moment of the violation.
        box_kind: BoxKind,
        /// 0-based line index inside the box.
        line: u16,
        /// Number of characters that the simulator placed on that line.
        char_count: u16,
        /// `max_chars_per_line` from the spec at the time.
        limit: u16,
    },
    /// The cursor advanced past `max_lines` for the active box. This remains
    /// an emulator-check advisory rather than a hard failure because several
    /// original JP entries deliberately scroll past the three visible rows.
    TooManyLines {
        box_kind: BoxKind,
        /// Lines actually emitted (i.e. the value of the line counter
        /// when the limit was breached).
        count: u16,
        limit: u16,
    },
    /// A byte that the simulator does not understand. Either an op above
    /// `op_byte_max` or a value in the unused 0x33..=0x7F gap.
    UnknownOpAt { offset: u32, byte: u8 },
    /// Soft advisory: the rule we'd use to give a definitive answer is one
    /// of the open `TODO_VERIFY` items in the engine spec.
    NeedsEmulatorCheck { reason: String },
}

/// Per-entry roll-up emitted by `check_region`.
#[derive(Debug, Clone, Serialize)]
pub struct EntryOverflow {
    pub entry_index: usize,
    pub ptr_value: u16,
    pub violations: Vec<Violation>,
}

/// Whole-region report.
#[derive(Debug, Clone, Serialize)]
pub struct OverflowReport {
    pub region_id: u8,
    pub region_label: String,
    pub entry_count: usize,
    pub entries: Vec<EntryOverflow>,
    /// Number of entries whose `violations` contain at least one hard
    /// violation (line width or unknown bytes).
    pub entries_with_violations: usize,
    /// Number of entries that are clean except for soft advisories (including
    /// `TooManyLines`, whose scroll behaviour is present in original JP).
    pub entries_needing_verify: usize,
}

/// Simulator state for one entry.
struct Sim<'a> {
    spec: &'a TextEngineSpec,
    /// Active box mode. May change mid-entry via `leftbox / rightbox /
    /// centerbox` ops.
    cur_box: BoxKind,
    /// 0-based line index within the active box.
    line: u16,
    /// Characters placed on the current line.
    x_chars: u16,
    /// Set when we've reported a `LineTooWide` for the current line so we
    /// don't spam one violation per character.
    line_too_wide_reported: bool,
    /// Same idea for `TooManyLines`.
    too_many_lines_reported: bool,
    /// Aggregated violations.
    out: Vec<Violation>,
}

impl<'a> Sim<'a> {
    fn new(spec: &'a TextEngineSpec, initial_box: BoxKind) -> Self {
        Sim {
            spec,
            cur_box: initial_box,
            line: 0,
            x_chars: 0,
            line_too_wide_reported: false,
            too_many_lines_reported: false,
            out: Vec::new(),
        }
    }

    fn reset_cursor(&mut self) {
        self.line = 0;
        self.x_chars = 0;
        self.line_too_wide_reported = false;
        self.too_many_lines_reported = false;
    }

    fn box_limit_chars(&self) -> u16 {
        self.spec.box_spec(self.cur_box).max_chars_per_line
    }

    fn box_max_lines(&self) -> u16 {
        self.spec.box_spec(self.cur_box).max_lines
    }

    fn check_line_too_wide(&mut self) {
        let limit = self.box_limit_chars();
        if self.x_chars > limit && !self.line_too_wide_reported {
            self.out.push(Violation::LineTooWide {
                box_kind: self.cur_box,
                line: self.line,
                char_count: self.x_chars,
                limit,
            });
            self.line_too_wide_reported = true;
        }
    }

    fn check_too_many_lines(&mut self) {
        let limit = self.box_max_lines();
        if self.line >= limit && !self.too_many_lines_reported {
            self.out.push(Violation::TooManyLines {
                box_kind: self.cur_box,
                count: self.line + 1,
                limit,
            });
            self.too_many_lines_reported = true;
        }
    }

    fn advance_line(&mut self) {
        self.line = self.line.saturating_add(1);
        self.x_chars = 0;
        self.line_too_wide_reported = false;
        self.check_too_many_lines();
    }

    fn add_text(&mut self, decoded: &str) {
        // One Unicode scalar = one fixed-width cell. Half-width ASCII is
        // NOT used by the original Japanese build (docs/08 §4.1), so this
        // approximation is sound for JP-derived text. Korean text will
        // also be 1 cell per Hangul syllable under the fixed-width
        // assumption.
        self.add_cells(decoded.chars().count() as u16);
    }

    fn add_cells(&mut self, cells: u16) {
        self.x_chars = self.x_chars.saturating_add(cells);
        self.check_line_too_wide();
    }
}

/// Names of inline-insert ops whose runtime substitution width we cannot
/// determine statically. Mirrors `sd.cpp::isSharedOp` returning `false`.
fn is_inline_insert_op(name: &str) -> bool {
    matches!(
        name,
        "enemy"
            | "item1"
            | "item2"
            | "item3"
            | "spell"
            | "gold"
            | "player_gold"
            | "dungeon_floor_label"
            | "color"
            | "menu_label_message"
            | "enemy_toughness_message"
            | "player_damaged_message"
            | "player_hp_message"
            | "player_mp_message"
            | "enemy_damaged_message"
            | "enemy_hp_message"
            | "hp_recovery_message"
            | "mp_recovery_message"
            | "hpmp_recovery_message"
            | "megaphone_effect_message"
            | "colored_pencil_effect_message"
            | "item_description"
            | "spell_description"
            | "op21"
    )
}

/// Walk one entry's token stream and produce the violation list.
pub fn check_entry(
    tokens: &[Token],
    spec: &TextEngineSpec,
    initial_box: BoxKind,
) -> Vec<Violation> {
    check_entry_with_inline_widths(tokens, spec, initial_box, &BTreeMap::new())
}

/// Walk one entry while accounting for known worst-case widths of runtime
/// inline substitutions.
///
/// The map keys use the stable names returned by [`op_name`] (for example
/// `enemy` and `enemy_toughness_message`). Missing keys retain the old loose
/// behaviour: no cells are advanced and verbose mode emits an emulator-check
/// advisory. This lets the CLI harden substitutions whose source regions are
/// known without pretending that numeric or otherwise unbounded inserts are
/// statically measurable.
pub fn check_entry_with_inline_widths(
    tokens: &[Token],
    spec: &TextEngineSpec,
    initial_box: BoxKind,
    inline_widths: &BTreeMap<String, u16>,
) -> Vec<Violation> {
    let mut sim = Sim::new(spec, initial_box);
    let advisory_active = spec.emit_emulator_check_advisories;
    let mut advised_max_lines = false;
    let mut advised_inline_insert = false;
    let mut advised_unknown_op_arg = false;

    for tok in tokens {
        match &tok.kind {
            TokenKind::Op { byte, .. } => match *byte {
                0x00 => {
                    sim.cur_box = BoxKind::Left;
                    sim.reset_cursor();
                }
                0x01 => {
                    sim.cur_box = BoxKind::Right;
                    sim.reset_cursor();
                }
                0x02 => {
                    sim.cur_box = BoxKind::Center;
                    sim.reset_cursor();
                }
                0x03 => {
                    // br
                    sim.advance_line();
                }
                0x07 => {
                    // clear
                    sim.reset_cursor();
                }
                0x08 => {
                    // clear_goto_line2
                    sim.line = 1;
                    sim.x_chars = 0;
                    sim.line_too_wide_reported = false;
                    sim.too_many_lines_reported = false;
                }
                0x06 => {
                    // op06 / clear_and_close — treat like a clear that
                    // also closes the box. For overflow purposes the
                    // cursor reset is what matters.
                    sim.reset_cursor();
                }
                0x0A => {
                    // end
                    break;
                }
                0x04 | 0x05 | 0x09 | 0x2D => {
                    // delay / wait / yesno_prompt / wait_for_voice — none
                    // of these add ink to the page, so the cursor is
                    // unaffected.
                }
                0x2C => {
                    // jump — leaves text-flow control to a different
                    // pointer in the same region. Static simulation does
                    // not follow the jump.
                    if advisory_active && !advised_max_lines {
                        sim.out.push(Violation::NeedsEmulatorCheck {
                            reason: "op_jump (0x2C) in entry — destination not followed; \
                                 verify per-entry box footprint includes jumped-into payload"
                                .to_string(),
                        });
                        advised_max_lines = true;
                    }
                }
                _ => {
                    let name = op_name(*byte).unwrap_or("op");
                    if is_inline_insert_op(name) {
                        if let Some(width) = inline_widths.get(name) {
                            sim.add_cells(*width);
                        } else if advisory_active && !advised_inline_insert {
                            sim.out.push(Violation::NeedsEmulatorCheck {
                                reason: format!(
                                    "inline-insert op `{name}` (0x{byte:02X}) — runtime \
                                     substitution width unknown statically"
                                ),
                            });
                            advised_inline_insert = true;
                        }
                    } else if advisory_active && !advised_unknown_op_arg {
                        // op23/op24/op25..op2B/op2E/op2F/op30/op31/op32 —
                        // recognised by the parser but with unknown runtime
                        // semantics.
                        sim.out.push(Violation::NeedsEmulatorCheck {
                            reason: format!(
                                "op `{name}` (0x{byte:02X}) has unknown side-effects — \
                                 see docs/08 §9 (op_25..op_2B / op_30 / op_32 etc.)"
                            ),
                        });
                        advised_unknown_op_arg = true;
                    }
                }
            },
            TokenKind::Text { decoded, .. } => {
                sim.add_text(decoded);
            }
            TokenKind::UnknownByte { byte } => {
                sim.out.push(Violation::UnknownOpAt {
                    offset: tok.offset,
                    byte: *byte,
                });
            }
        }
    }

    if advisory_active {
        // The box-line limit itself is one of the open verification items
        // (docs/08 §9 priority H). Tag it once per entry so the verbose
        // report makes the loose-spec status obvious.
        sim.out.push(Violation::NeedsEmulatorCheck {
            reason: format!(
                "max_lines={} hardcoded for {} box — verify on emulator",
                spec.box_spec(initial_box).max_lines,
                initial_box.name()
            ),
        });
    }

    sim.out
}

/// Whether a `Violation` is "hard" (meaning the entry breaks a known
/// invariant) versus an emulator-check advisory.
pub fn is_hard_violation(v: &Violation) -> bool {
    !matches!(
        v,
        Violation::TooManyLines { .. } | Violation::NeedsEmulatorCheck { .. }
    )
}

/// Run `check_entry` over every entry of a region.
///
/// `initial_box` is the assumed starting mode for entries whose payload
/// does not begin with a `leftbox / rightbox / centerbox` op. Default is
/// `BoxKind::Left` because the engine's reset-state for `boxXArray /
/// boxYArray` boots into index 0 (`d.s:881`).
pub fn check_region(
    region: &Region,
    spec: &TextEngineSpec,
    initial_box: BoxKind,
) -> Vec<EntryOverflow> {
    region
        .entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let violations = check_entry(&entry.tokens, spec, initial_box);
            EntryOverflow {
                entry_index: idx,
                ptr_value: entry.ptr_value,
                violations,
            }
        })
        .collect()
}

/// Produce a `OverflowReport` from a `check_region` result and its
/// `Region` source. Counts both kinds of finding so the CLI can render a
/// summary line without a second pass.
pub fn make_report(region: &Region, entry_overflows: Vec<EntryOverflow>) -> OverflowReport {
    let mut entries_with_violations = 0usize;
    let mut entries_needing_verify = 0usize;
    for eo in &entry_overflows {
        let any_hard = eo.violations.iter().any(is_hard_violation);
        let any_soft = eo.violations.iter().any(|v| !is_hard_violation(v));
        if any_hard {
            entries_with_violations += 1;
        } else if any_soft {
            entries_needing_verify += 1;
        }
    }

    OverflowReport {
        region_id: region.meta.id,
        region_label: region.meta.label.to_string(),
        entry_count: region.entries.len(),
        entries: entry_overflows,
        entries_with_violations,
        entries_needing_verify,
    }
}

#[cfg(test)]
#[path = "overflow_tests.rs"]
mod tests;
