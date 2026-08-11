//! Font-sheet view over [`crate::script::encoding::KoreanSlotTable`].
//!
//! The same TSV file drives both the encoder and the eventual font-sheet
//! atlas, so the slot types live in `script::encoding` and we just
//! re-export them here. The only new concept this module adds is
//! [`FontSheetMeta`] — a coverage summary that pairs the table with a
//! declared sheet capacity (e.g. "the atlas has 2048 reserved slots; the
//! TSV covers 1230 of them").

pub use crate::script::encoding::{KoreanSlotTable, Slot, SlotBytes};

/// Capacity vs. coverage summary for the (future) Korean font sheet.
///
/// `total_slots` is the number of empty + filled cells the atlas is
/// physically able to host; `assigned_slots` is how many of those cells
/// the slot-table TSV currently maps a Korean syllable into. The
/// difference is the headroom available for new translations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontSheetMeta {
    pub total_slots: u16,
    pub assigned_slots: u16,
}

impl FontSheetMeta {
    /// Build a meta record from a slot table and a sheet capacity. If the
    /// table has more rows than `capacity`, `assigned_slots` is capped to
    /// `capacity` (the atlas would have to grow to host the surplus).
    pub fn from_table_and_capacity(table: &KoreanSlotTable, capacity: u16) -> Self {
        let assigned = (table.len() as u16).min(capacity);
        FontSheetMeta {
            total_slots: capacity,
            assigned_slots: assigned,
        }
    }

    /// `true` when every reserved slot has a syllable assignment.
    pub fn is_full(&self) -> bool {
        self.total_slots > 0 && self.assigned_slots >= self.total_slots
    }

    /// Slots still available for assignment (saturating subtraction).
    pub fn unassigned_slots(&self) -> u16 {
        self.total_slots.saturating_sub(self.assigned_slots)
    }
}

#[cfg(test)]
#[path = "slot_table_tests.rs"]
mod tests;
