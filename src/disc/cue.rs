//! Minimal `.cue` sheet parser for PCE-CD BIN/CUE images.
//!
//! Supports the subset Redump produces:
//!
//! - One `FILE "<name>" BINARY` per track.
//! - Track types `AUDIO` and `MODE1/2352`.
//! - `INDEX 00` and `INDEX 01` in `MM:SS:FF` form.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueSheet {
    pub catalog: Option<String>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub number: u8,
    pub mode: TrackMode,
    pub file: PathBuf,
    pub indices: Vec<Index>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackMode {
    Audio,
    Mode1_2352,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Index {
    pub number: u8,
    /// Sectors from the start of the track's BIN file.
    pub sector: u32,
}

#[derive(Debug, Error)]
pub enum CueError {
    #[error("unsupported track mode: {0}")]
    UnsupportedMode(String),
    #[error("invalid INDEX timestamp: {0}")]
    InvalidTimestamp(String),
    #[error("expected directive arguments: {line}")]
    BadDirective { line: String },
}

impl TrackMode {
    /// Bytes per sector on disc.
    pub fn sector_size(self) -> u32 {
        match self {
            TrackMode::Audio => 2352,
            TrackMode::Mode1_2352 => 2352,
        }
    }

    /// User-data bytes per sector (excluding sync/header/EDC/ECC).
    pub fn user_data_size(self) -> u32 {
        match self {
            TrackMode::Audio => 2352,
            TrackMode::Mode1_2352 => 2048,
        }
    }
}

impl CueSheet {
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text =
            fs::read_to_string(path).with_context(|| format!("read .cue: {}", path.display()))?;
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        Self::parse(&text, base)
    }

    pub fn parse(text: &str, base: &Path) -> Result<Self> {
        let mut catalog = None;
        let mut tracks: Vec<Track> = Vec::new();
        let mut current_file: Option<PathBuf> = None;

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with("REM") {
                continue;
            }

            let (directive, rest) = split_first_word(line);
            match directive {
                "CATALOG" => {
                    catalog = Some(rest.trim().to_string());
                }
                "FILE" => {
                    let name = parse_quoted(rest).ok_or_else(|| CueError::BadDirective {
                        line: line.to_string(),
                    })?;
                    current_file = Some(base.join(name));
                }
                "TRACK" => {
                    let mut parts = rest.split_whitespace();
                    let number: u8 =
                        parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| {
                            CueError::BadDirective {
                                line: line.to_string(),
                            }
                        })?;
                    let mode_str = parts.next().ok_or_else(|| CueError::BadDirective {
                        line: line.to_string(),
                    })?;
                    let mode = match mode_str {
                        "AUDIO" => TrackMode::Audio,
                        "MODE1/2352" => TrackMode::Mode1_2352,
                        other => bail!(CueError::UnsupportedMode(other.to_string())),
                    };
                    let file = current_file.clone().ok_or_else(|| CueError::BadDirective {
                        line: "TRACK without preceding FILE".to_string(),
                    })?;
                    tracks.push(Track {
                        number,
                        mode,
                        file,
                        indices: Vec::new(),
                    });
                }
                "INDEX" => {
                    let mut parts = rest.split_whitespace();
                    let number: u8 =
                        parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| {
                            CueError::BadDirective {
                                line: line.to_string(),
                            }
                        })?;
                    let timestamp = parts.next().ok_or_else(|| CueError::BadDirective {
                        line: line.to_string(),
                    })?;
                    let sector = parse_msf(timestamp)?;
                    let track = tracks.last_mut().ok_or_else(|| CueError::BadDirective {
                        line: "INDEX without preceding TRACK".to_string(),
                    })?;
                    track.indices.push(Index { number, sector });
                }
                "PREGAP" | "POSTGAP" | "ISRC" | "PERFORMER" | "TITLE" | "FLAGS" => {
                    // Ignored — unsupported but not fatal for our subset.
                }
                _ => {
                    // Unknown directive — silently ignore. Redump cues are well-behaved.
                }
            }
        }

        Ok(CueSheet { catalog, tracks })
    }

    pub fn data_track(&self) -> Option<&Track> {
        self.tracks
            .iter()
            .find(|t| matches!(t.mode, TrackMode::Mode1_2352))
    }
}

fn split_first_word(line: &str) -> (&str, &str) {
    match line.find(char::is_whitespace) {
        Some(idx) => (&line[..idx], line[idx..].trim_start()),
        None => (line, ""),
    }
}

fn parse_quoted(s: &str) -> Option<&str> {
    let s = s.trim_start();
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let end = s[1..].find('"')?;
    Some(&s[1..=end])
}

/// Parse `MM:SS:FF` (frames @ 75 fps) into absolute sector count.
fn parse_msf(s: &str) -> Result<u32> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 3 {
        bail!(CueError::InvalidTimestamp(s.to_string()));
    }
    let m: u32 = parts[0]
        .parse()
        .map_err(|_| CueError::InvalidTimestamp(s.to_string()))?;
    let sec: u32 = parts[1]
        .parse()
        .map_err(|_| CueError::InvalidTimestamp(s.to_string()))?;
    let f: u32 = parts[2]
        .parse()
        .map_err(|_| CueError::InvalidTimestamp(s.to_string()))?;
    Ok((m * 60 + sec) * 75 + f)
}

#[cfg(test)]
#[path = "cue_tests.rs"]
mod tests;
