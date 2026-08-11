//! Cutscene subtitle Arcade-Card blob assembly + disc catalogue.
//!
//! The Japanese cutscenes are voice-only. Each cutscene reserves a 2 MB
//! (`0x400`-sector) Arcade Card region on the disc; only the head holds the
//! original cutscene data, leaving room to append caption sprite blocks. We
//! append Korean [`crate::graphics::encode_sprite_block`] frames after the
//! untouched base data and record each frame's byte offsets within the blob for
//! the in-house display driver to consume.
//!
//! Layout mirrors the reference `discprep addCutscene` (a dev-time oracle only —
//! the shipped pipeline has no external-tool dependency, per create-kr-patch
//! reproducibility). Because the base data is left in place, injection only
//! rewrites the appended tail, keeping the changed-sector count minimal.
//!
//! Catalogue values are **iso (2048 user-data) sectors**; `region_sector =
//! 0x121 + slot*0x400`, `base_len` are the reference cutscene-data extents.

use anyhow::{Result, bail};

use crate::build::asm_patch::BinaryPatch;
use crate::disc::tracked::TrackedDisc;

/// User-data sector size.
const SECTOR: usize = 0x800;
/// One 16×16 sprite pattern (4bpp).
const SPRITE_PATTERN_SIZE: usize = 0x80;

/// A cutscene's subtitle region on the disc.
pub struct Cutscene {
    pub name: &'static str,
    /// First user-data sector of the 2 MB Arcade Card region (iso sector).
    pub region_sector: usize,
    /// Region capacity in sectors (2 MB = `0x400`).
    pub region_sectors: usize,
    /// Length of the original cutscene data; caption blocks append after it.
    pub base_len: usize,
    /// Number of caption frames.
    pub frame_count: usize,
    /// Base file whose Arcade-Card load specifier points at this region.
    pub load_base: &'static str,
    /// File offset of the 5-byte load specifier `{sectorLo,Mid,Hi, sizeLo,Hi}`
    /// in `load_base` (the size word sits at `+3`). Byte-verified against the
    /// JP base files.
    pub load_spec_offset: usize,
}

/// The three subtitled cutscenes. `region_sector = 0x121 + slot*0x400`;
/// `base_len` are the original cutscene-data extents, byte-verified against the
/// JP Track 02 (with pregap 225) so the base is self-sourced from the disc.
pub const CATALOG: &[Cutscene] = &[
    Cutscene {
        name: "intro",
        region_sector: 0x121,
        region_sectors: 0x400,
        base_len: 0x176000,
        frame_count: 16,
        load_base: "boot2_1121",
        load_spec_offset: 0x06, // boot2 $A006
    },
    Cutscene {
        name: "preboss",
        region_sector: 0x521,
        region_sectors: 0x400,
        base_len: 0x09D000,
        frame_count: 56,
        load_base: "dungeon_12B1",
        load_spec_offset: 0x2FBE8, // dungeon bank $17 slot 3 $7BE8
    },
    Cutscene {
        name: "ending",
        region_sector: 0x921,
        region_sectors: 0x400,
        base_len: 0x07E000,
        frame_count: 10,
        load_base: "dungeon_12B1",
        load_spec_offset: 0x2FC4C, // dungeon bank $17 slot 3 $7C4C
    },
];

impl Cutscene {
    /// The intro cutscene renders frames 03–15 eight pixels higher (the
    /// reference passes `spriteblockmaker -y -8` for those frames).
    pub fn frame_y_off(&self, frame: usize) -> i32 {
        if self.name == "intro" && (3..=15).contains(&frame) {
            -8
        } else {
            0
        }
    }

    /// Byte offset of the region within the Track 02 iso user-data.
    pub fn region_iso_off(&self) -> usize {
        self.region_sector * SECTOR
    }

    /// Region capacity in bytes.
    pub fn region_capacity(&self) -> usize {
        self.region_sectors * SECTOR
    }

    /// The original Arcade-Card load size in sectors (`base_len` is aligned).
    pub fn original_load_sectors(&self) -> u16 {
        (self.base_len / SECTOR) as u16
    }
}

/// Widen the cutscene's Arcade-Card load specifier so `base_len + appended_len`
/// bytes are loaded into AC RAM (the base data stays in place; captions were
/// appended after it). Returns a [`BinaryPatch`] overwriting the 2-byte size
/// word at `load_spec_offset + 3` in `load_base`. Errors if the widened size
/// would exceed the 2 MB region.
pub fn load_size_patch(cutscene: &Cutscene, appended_len: usize) -> Result<BinaryPatch> {
    let new_sectors = cutscene.base_len / SECTOR + appended_len.div_ceil(SECTOR);
    if new_sectors > cutscene.region_sectors {
        bail!(
            "{}: widened load size {new_sectors} sectors exceeds region capacity {} sectors",
            cutscene.name,
            cutscene.region_sectors
        );
    }
    let size = u16::try_from(new_sectors).expect("<= 0x400 fits in u16");
    Ok(BinaryPatch::replace(
        format!("subtitle-load-size:{}", cutscene.name),
        (cutscene.load_spec_offset + 3) as u32,
        cutscene.original_load_sectors().to_le_bytes().to_vec(),
        size.to_le_bytes().to_vec(),
    ))
}

/// Look up a cutscene by name.
pub fn cutscene(name: &str) -> Option<&'static Cutscene> {
    CATALOG.iter().find(|c| c.name == name)
}

/// Per-frame byte offsets within the cutscene blob (relative to region start).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameOffsets {
    pub num_patterns: u8,
    /// Offset of the 128-byte pattern data.
    pub patterns_offset: usize,
    /// Offset of the `(x, y)` attribute pairs.
    pub attributes_offset: usize,
    pub patterns_size: usize,
    pub attributes_size: usize,
}

/// The appended caption bytes plus each frame's offset table.
#[derive(Debug)]
pub struct AssembledSubtitles {
    /// Bytes to write at `region_start + base_len` (the concatenated blocks).
    pub appended: Vec<u8>,
    /// Per-frame offsets, absolute within the blob (i.e. from region start).
    pub frames: Vec<FrameOffsets>,
}

/// Assemble encoded frame blocks into the appended blob + offset table, starting
/// the append at `base_len`. Each block must be a well-formed sprite block
/// (`[count][count×128B][count×2B]`). Errors if the blob would exceed
/// `capacity`.
pub fn assemble_subtitles(
    base_len: usize,
    capacity: usize,
    frame_blocks: &[Vec<u8>],
) -> Result<AssembledSubtitles> {
    let mut appended = Vec::new();
    let mut frames = Vec::with_capacity(frame_blocks.len());
    let mut pos = base_len; // running absolute offset within the blob
    for (i, block) in frame_blocks.iter().enumerate() {
        if block.is_empty() {
            bail!("frame {i}: empty block (missing count byte)");
        }
        let n = block[0] as usize;
        if n > 32 {
            bail!("frame {i}: {n} patterns exceed the 32-pattern attribute buffer");
        }
        let expected = 1 + n * (SPRITE_PATTERN_SIZE + 2);
        if block.len() != expected {
            bail!(
                "frame {i}: block len {} != expected {expected} for {n} patterns",
                block.len()
            );
        }
        frames.push(FrameOffsets {
            num_patterns: n as u8,
            patterns_offset: pos + 1,
            attributes_offset: pos + 1 + n * SPRITE_PATTERN_SIZE,
            patterns_size: n * SPRITE_PATTERN_SIZE,
            attributes_size: n * 2,
        });
        appended.extend_from_slice(block);
        pos += block.len();
    }
    if pos > capacity {
        bail!("cutscene blob {pos:#x} bytes exceeds region capacity {capacity:#x}");
    }
    Ok(AssembledSubtitles { appended, frames })
}

/// Write the appended caption bytes into the disc at the cutscene region's
/// `base_len` offset (leaving the base data untouched). `pregap` sectors precede
/// the Track 02 data; the caller owns EDC/ECC finalize and save.
pub fn inject_subtitles(
    disc: &mut TrackedDisc,
    pregap: u32,
    cutscene: &Cutscene,
    appended: &[u8],
) -> Result<()> {
    let stream_off = (pregap as usize * SECTOR) + cutscene.region_iso_off() + cutscene.base_len;
    let lba0 = (stream_off / SECTOR) as u32;
    let within = stream_off % SECTOR;
    let span = (within + appended.len()).div_ceil(SECTOR);
    let mut buf: Vec<u8> = Vec::with_capacity(span * SECTOR);
    for i in 0..span as u32 {
        buf.extend_from_slice(disc.read_user_data(lba0 + i)?);
    }
    buf[within..within + appended.len()].copy_from_slice(appended);
    disc.write_user_data(lba0, &buf, "subtitles")?;
    Ok(())
}

#[cfg(test)]
#[path = "subtitle_patch_tests.rs"]
mod tests;
