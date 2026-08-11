//! Serialize `.cue` files for development builds and portable disc bundles.
//!
//! The original `.cue` is always used as the metadata template:
//! - Track 02 (the data track we rebuild) points at the new BIN we just wrote.
//! - Development CUEs keep the original paths for unchanged tracks.
//! - Portable CUEs point every track at a consistently named BIN beside the
//!   CUE, so the whole directory can be moved without rewriting paths.
//!
//! The serializer mirrors the Redump-flavored layout the parser already
//! understands: one `FILE` per track, `INDEX 00`/`INDEX 01` in `MM:SS:FF`,
//! a single optional `CATALOG` line at the top.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::disc::cue::{CueSheet, TrackMode};

/// Write a new 32-track `.cue` based on `original`, swapping Track 02's
/// `FILE` to point at `new_track2_bin`.
///
/// `output_cue` must be the full path of the output `.cue` file. The
/// referenced BIN paths are expressed relative to `output_cue`'s parent
/// directory whenever possible (falls back to the absolute path when the
/// two are on different volumes or the relative form would escape into a
/// different drive prefix on Windows).
pub fn write_cue(original: &CueSheet, new_track2_bin: &Path, output_cue: &Path) -> Result<()> {
    let cue_dir = output_cue
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));

    if let Some(parent) = output_cue.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).with_context(|| format!("mkdir: {}", parent.display()))?;
    }

    let text = render_cue(original, new_track2_bin, &cue_dir)?;
    fs::write(output_cue, text).with_context(|| format!("write: {}", output_cue.display()))?;
    Ok(())
}

/// Write a self-contained CUE whose track files all live beside the CUE.
///
/// The caller owns writing the actual track files. Their required names are
/// returned by [`track_file_name`].
pub fn write_portable_cue(original: &CueSheet, output_name: &str, output_cue: &Path) -> Result<()> {
    if let Some(parent) = output_cue.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).with_context(|| format!("mkdir: {}", parent.display()))?;
    }

    let text = render_portable_cue(original, output_name)?;
    fs::write(output_cue, text).with_context(|| format!("write: {}", output_cue.display()))?;
    Ok(())
}

/// Pure rendering — does no I/O. Useful for tests and dry-runs.
pub fn render_cue(original: &CueSheet, new_track2_bin: &Path, cue_dir: &Path) -> Result<String> {
    render_with(original, |track| {
        let bin_path = if track.number == 2 {
            new_track2_bin.to_path_buf()
        } else {
            track.file.clone()
        };
        Ok(relativize(&bin_path, cue_dir))
    })
}

/// Render a portable CUE with one consistently named BIN per track.
pub fn render_portable_cue(original: &CueSheet, output_name: &str) -> Result<String> {
    validate_output_name(output_name)?;
    render_with(original, |track| {
        Ok(track_file_name(output_name, track.number))
    })
}

/// Filename of the portable CUE.
pub fn cue_file_name(output_name: &str) -> String {
    format!("{output_name}.cue")
}

/// Filename of one track in the portable disc bundle.
pub fn track_file_name(output_name: &str, track_number: u8) -> String {
    format!("{output_name} (Track {track_number:02}).bin")
}

/// Reject names that cannot be represented safely in a quoted CUE `FILE`
/// directive or on common FAT/exFAT device media.
pub fn validate_output_name(output_name: &str) -> Result<()> {
    if output_name.is_empty() {
        anyhow::bail!("output name must not be empty");
    }
    if output_name.trim() != output_name {
        anyhow::bail!("output name must not start or end with whitespace");
    }
    if output_name == "." || output_name == ".." {
        anyhow::bail!("output name must be a filename, not {output_name:?}");
    }
    if output_name.ends_with('.') {
        anyhow::bail!("output name must not end with a period");
    }
    if let Some(ch) = output_name.chars().find(|ch| {
        ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        anyhow::bail!("output name contains unsupported character {ch:?}");
    }
    let longest_name = track_file_name(output_name, 32);
    if longest_name.len() > 255 {
        anyhow::bail!(
            "output name is too long for a portable filename ({} bytes with track suffix, max 255)",
            longest_name.len()
        );
    }
    Ok(())
}

fn render_with<F>(original: &CueSheet, mut file_name: F) -> Result<String>
where
    F: FnMut(&crate::disc::cue::Track) -> Result<String>,
{
    let mut out = String::new();
    if let Some(catalog) = &original.catalog {
        out.push_str("CATALOG ");
        out.push_str(catalog);
        out.push('\n');
    }
    for track in &original.tracks {
        let display = file_name(track)?;
        out.push_str(&format!("FILE \"{display}\" BINARY\n"));

        let mode_str = match track.mode {
            TrackMode::Audio => "AUDIO",
            TrackMode::Mode1_2352 => "MODE1/2352",
        };
        out.push_str(&format!("  TRACK {:02} {}\n", track.number, mode_str));
        for idx in &track.indices {
            out.push_str(&format!(
                "    INDEX {:02} {}\n",
                idx.number,
                format_msf(idx.sector)
            ));
        }
    }
    Ok(out)
}

/// Convert an LBA (sectors @ 75 fps) to `MM:SS:FF`.
fn format_msf(sector: u32) -> String {
    let f = sector % 75;
    let total_seconds = sector / 75;
    let s = total_seconds % 60;
    let m = total_seconds / 60;
    format!("{m:02}:{s:02}:{f:02}")
}

/// Best-effort relative path of `target` from `base`. Falls back to the
/// path's own string representation when relativization fails.
fn relativize(target: &Path, base: &Path) -> String {
    // Canonicalize where we can — that lets `..` walks land on the same
    // canonical form. If either side fails to canonicalize (file may not
    // exist yet for the new BIN), we attempt a manual prefix-based walk.
    let target_abs = target.to_path_buf();
    let base_abs = base.to_path_buf();

    if let Some(rel) = pathdiff_like(&target_abs, &base_abs) {
        return path_to_string(&rel);
    }
    path_to_string(&target_abs)
}

/// Manual two-component diff — splits both paths into components, drops
/// the common prefix, then prepends one `..` per remaining base segment.
/// Returns `None` if the absolute roots differ (e.g. different drive).
fn pathdiff_like(target: &Path, base: &Path) -> Option<PathBuf> {
    use std::path::Component;

    let t_abs = absolutize(target);
    let b_abs = absolutize(base);

    let mut t_comps = t_abs.components().peekable();
    let mut b_comps = b_abs.components().peekable();

    // Both must start with the same root.
    match (t_comps.peek(), b_comps.peek()) {
        (Some(Component::RootDir), Some(Component::RootDir)) => {
            t_comps.next();
            b_comps.next();
        }
        (Some(Component::Prefix(a)), Some(Component::Prefix(b))) if a == b => {
            t_comps.next();
            b_comps.next();
            // Then the root.
            if let (Some(Component::RootDir), Some(Component::RootDir)) =
                (t_comps.peek(), b_comps.peek())
            {
                t_comps.next();
                b_comps.next();
            }
        }
        _ => return None,
    }

    // Skip common prefix.
    loop {
        match (t_comps.peek(), b_comps.peek()) {
            (Some(a), Some(b)) if a == b => {
                t_comps.next();
                b_comps.next();
            }
            _ => break,
        }
    }

    let mut rel = PathBuf::new();
    for _ in b_comps {
        rel.push("..");
    }
    for c in t_comps {
        rel.push(c.as_os_str());
    }
    if rel.as_os_str().is_empty() {
        rel.push(".");
    }
    Some(rel)
}

/// Make a path absolute by joining with the current dir if relative; this
/// avoids a hard `canonicalize` call (which would fail for not-yet-created
/// outputs).
fn absolutize(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn path_to_string(p: &Path) -> String {
    // Always render with forward slashes — `.cue` files are widely
    // tooled on case-insensitive systems and tools are happy to consume
    // `/` even on Windows. Avoids surprising `\` escapes too.
    let s = p.to_string_lossy().to_string();
    s.replace('\\', "/")
}

#[cfg(test)]
#[path = "cue_writer_tests.rs"]
mod tests;
