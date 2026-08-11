//! Build pipeline — produces a versioned, portable 32-track CUE/BIN bundle.
//!
//! - [`pipeline`] orchestrates loading the data track into a
//!   `TrackedDisc`, applying (currently stubbed) text/font patches,
//!   finalizing EDC/ECC, and writing the result.
//! - [`cue_writer`] serializes either the portable production CUE or an
//!   explicit Track-02-only development CUE.

pub mod asm_patch;
pub mod credits_patch;
pub mod cue_writer;
pub mod cutscene_pipeline;
pub mod dynamic_text_patch;
pub mod font_patch;
pub mod graphics_patch;
pub mod korean_font_placement;
pub mod korean_poc;
pub mod pipeline;
pub mod subtitle_asm;
pub mod subtitle_cutmod;
pub mod subtitle_patch;
pub mod subtitle_plan;
pub mod subtitle_support;
pub mod subtitle_typeset;
pub mod text_patch;
pub mod title_overlay;
pub mod title_subtitle;

pub use graphics_patch::{
    GraphicsPatchOptions, GraphicsPatchResult, apply_graphics_patch, dump_originals,
};
pub use pipeline::{
    BpsArtifact, BuildArtifacts, BuildOptions, build, default_output_name, find_default_cue,
};
pub use text_patch::{
    RegionOutcome, RegionStatus, TextEntryOverride, TextPatchOptions, TextPatchResult,
    TextRelocationRecord, apply_text_patch,
};
