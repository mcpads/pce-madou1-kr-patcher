//! Font infrastructure for the Korean patch.
//!
//! For now this is a thin shim — the actual bitmap synthesis (TTF →
//! 1bpp/4bpp glyph atlas) lives in a future iteration. Today we only need
//! enough hooks to (a) re-export the slot-table types so callers don't
//! have to reach across modules, and (b) carry a tiny capacity / coverage
//! summary so `check-glyphs` can report "X of Y slots assigned".

pub mod korean_glyph;
pub mod korean_sheet;
pub mod slot_table;

pub use korean_glyph::{
    Glyph16, GlyphBitmap, GlyphRenderer, glyph_to_ascii, glyph_to_png, pack_bitmap, unpack_glyph,
};
pub use korean_sheet::{GLYPH16_BYTES, GlyphSheetChar, RenderedGlyphSheet, render_glyph_sheet};
pub use slot_table::{FontSheetMeta, KoreanSlotTable, Slot, SlotBytes};
