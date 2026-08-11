//! Build a packed 16x16 1bpp Korean glyph sheet from a slot table.
//!
//! The slot table is the single source of truth for `glyph_id`, so the
//! sheet layout is deterministic: glyph `N` starts at `N * 32`.

use anyhow::{Result, bail};
use serde::Serialize;

use super::korean_glyph::GlyphRenderer;
use crate::script::encoding::{KoreanSlotTable, Slot};

/// Bytes per 16x16 1bpp glyph in the BIOS-compatible `ex_getfnt` format.
pub const GLYPH16_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GlyphSheetChar {
    pub glyph_id: u16,
    pub codepoint: String,
    pub symbol: String,
}

impl GlyphSheetChar {
    fn from_slot(slot: &Slot) -> Self {
        Self {
            glyph_id: slot.glyph_id,
            codepoint: format!("U+{:04X}", slot.codepoint as u32),
            symbol: slot
                .symbol
                .clone()
                .unwrap_or_else(|| slot.codepoint.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedGlyphSheet {
    /// Packed sheet bytes. Slot `N` occupies `N * 32 .. N * 32 + 32`.
    pub bytes: Vec<u8>,
    /// Number of slot-table rows rendered into the sheet.
    pub assigned_slots: usize,
    /// Physical slots covered by the sheet. This is `max(glyph_id) + 1`,
    /// so gaps are represented by zeroed 32-byte cells.
    pub total_slots: usize,
    /// Slot-table rows with no real cmap glyph in the configured font chain,
    /// or whose rasterisation produced an all-zero glyph.
    pub empty_glyphs: Vec<GlyphSheetChar>,
    /// Missing glyph IDs between 0 and max(glyph_id).
    pub gap_glyph_ids: Vec<u16>,
}

impl RenderedGlyphSheet {
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }
}

pub fn render_glyph_sheet(
    table: &KoreanSlotTable,
    renderer: &GlyphRenderer,
) -> Result<RenderedGlyphSheet> {
    let Some(max_glyph_id) = table.iter().map(|slot| slot.glyph_id).max() else {
        bail!("slot table is empty; cannot build a Korean glyph sheet");
    };
    let total_slots = max_glyph_id as usize + 1;
    let mut bytes = vec![0u8; total_slots * GLYPH16_BYTES];
    let gap_glyph_ids = (0..=max_glyph_id)
        .filter(|glyph_id| table.slot_for_glyph(*glyph_id).is_none())
        .collect();

    let mut empty_glyphs = Vec::new();
    for slot in table.iter() {
        let glyph = renderer.render(slot.codepoint);
        if (!renderer.has_glyph(slot.codepoint) || glyph.iter().all(|b| *b == 0))
            && !slot.codepoint.is_whitespace()
        {
            empty_glyphs.push(GlyphSheetChar::from_slot(slot));
        }
        let start = slot.glyph_id as usize * GLYPH16_BYTES;
        bytes[start..start + GLYPH16_BYTES].copy_from_slice(&glyph);
    }

    Ok(RenderedGlyphSheet {
        bytes,
        assigned_slots: table.len(),
        total_slots,
        empty_glyphs,
        gap_glyph_ids,
    })
}

#[cfg(test)]
#[path = "korean_sheet_tests.rs"]
mod tests;
