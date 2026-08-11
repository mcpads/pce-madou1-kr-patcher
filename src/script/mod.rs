//! Madou Monogatari I (PC-Engine CD) script handling.
//!
//! - [`region`] — 22-region catalog and `Region` data model.
//! - [`parse`] — pointer-table reader + op-code/Shift-JIS tokenizer.
//! - [`dump`]  — JSON serialisation of dumped regions.
//!
//! The 22 regions live inside `dungeon_12B1.bin` (sector 0x12B1, 0x34000 B).
//! Each region has a pointer table at `0x16000 + relative_offset`. Pointers
//! are 16-bit values where the low and high bytes are stored as separate
//! parallel arrays of length `count`. Pointer `P` resolves to file offset
//! `section_base + (P - pointer_base)`.
//!
//! Op-code semantics, parameter widths and the catalogue of region offsets
//! are mirrored from `madou1pcetools/madou1pce/src/madou1pce_scriptdump.cpp`.

pub mod build;
pub mod dump;
pub mod encoding;
pub mod engine_spec;
pub mod inline;
pub mod json;
pub mod overflow;
pub mod parse;
pub mod region;
pub mod translations;

pub use build::{BuildError, BuiltRegion, ScriptBuildOptions, build_region, serialise_tokens};
pub use encoding::{EncodeError, KoreanSlotTable, Slot, SlotBytes, SlotError, encode_text};
pub use engine_spec::{BoxKind, BoxSpec, TextEngineSpec};
pub use overflow::{
    EntryOverflow, OverflowReport, Violation, check_entry, check_region, is_hard_violation,
    make_report,
};
pub use parse::{Token, TokenKind, parse_entry, parse_region};
pub use region::{REGIONS, RegionMeta, ScriptOp, op_arity, op_name, region_meta};
pub use translations::{
    LoadError, RegionTranslation, Stage, StageDirs, load_translation, load_translations,
    validate_stage_entry_statuses,
};
