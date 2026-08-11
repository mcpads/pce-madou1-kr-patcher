//! CD disc parsing and manipulation.
//!
//! - [`cue`] — `.cue` sheet parser for BIN/CUE images.
//! - [`sector`] — MODE1/2352 sector validation and user-data extraction.
//! - [`catalog`] — known sector binaries on the Madou Monogatari I data track.
//! - [`tracked`] — in-memory MODE1/2352 BIN with per-sector label tracking
//!   and conflict detection for the build-rom pipeline.
//! - [`edc`] — ECMA-130 Error Detection Code (CRC-32) for MODE1 sectors.
//! - [`ecc`] — ECMA-130 Error Correction Code (Reed-Solomon Product Code).
//! - [`diff`] — sector-by-sector diff between two MODE1/2352 BIN files.

pub mod catalog;
pub mod cue;
pub mod diff;
pub mod ecc;
pub mod edc;
pub mod identity;
pub mod sector;
pub mod tracked;

pub use diff::{DiscDiff, MismatchZone, SectorChange, diff_files, diff_with_catalog};
pub use tracked::{LabelStat, Overlap, SectorRange, TrackError, TrackedDisc, TrackedDiscReport};
