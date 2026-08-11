//! Baked-text graphics patch stage — encode the authored Korean surfaces
//! (`out/graphics/kr/*.png`) with the Rust encoders and inject them into a
//! MODE1/2352 Track 02 [`TrackedDisc`]. Shared by the `patch-graphics` command
//! and the `build-rom` pipeline. See `docs/16`.
//!
//! **Self-sourcing**: the palettes and the bayoen sprite base are read straight
//! from the disc being patched at catalogued iso offsets (found by unique
//! byte-search in the original Track 02), so the stage needs no external files
//! beyond the authored PNGs — no `madou1pcetools` dependency. Text/font patches
//! leave the palette regions intact (verified); bayoen's base is read before it
//! is overwritten.
//!
//! Catalogue offsets are **EN `.iso` (2048 user-data) offsets**; placement maps
//! `stream = iso + pregap*2048` and read-modify-writes the spanning sectors.
//! The caller owns disc load, EDC/ECC finalize and save.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::disc::tracked::TrackedDisc;
use crate::graphics::{
    Palette, PixelRect, RgbaImage, decode_dungeon_view, decode_linear, decode_tilemap,
    encode_dungeon_view, encode_linear, encode_sprites, encode_tilemap,
    encode_tilemap_allocating_edit, encode_tilemap_allocating_palette_index_edit,
    encode_tilemap_preserving, palette_lines_from_bytes, read_rgba_png,
};

use super::title_overlay::{TitleOverlayAsset, build_title_overlay_asset};
use super::title_subtitle::overlay_title_subtitle;

const USER_DATA_SIZE: usize = 2048;
const TITLE_MANIFEST_JSON: &str = include_str!("../../assets/graphics/title_logo/manifest.json");
const TITLE_MEDALLION_CENTERS: [(usize, usize); 4] = [(115, 82), (144, 82), (173, 82), (202, 82)];
const TITLE_MEDALLION_INK_LEFT: isize = -5;
const TITLE_MEDALLION_INK_RIGHT: isize = 7;
const TITLE_MEDALLION_INK_TOP: isize = -5;
const TITLE_MEDALLION_INK_BOTTOM: isize = 6;
const TITLE_MEDALLION_SOURCE_INK: [u8; 4] = [255, 145, 0, 255];
const TITLE_MEDALLION_PALETTE_LINE: usize = 5;
const TITLE_MEDALLION_OUTLINE_PALETTE_INDEX: u8 = 0x0E;
const TITLE_TILEMAP_WIDTH: usize = 64;

struct TitleMedallionIndexEdits {
    pixels: BTreeMap<(usize, usize), u8>,
    medallions: [usize; 4],
}

#[derive(Debug, Deserialize)]
struct TitleManifest {
    schema_version: u32,
    id: String,
    exact_text: String,
    pronunciation_medallions: [String; 4],
    roman_numeral: String,
    subtitle: String,
    source: TitleSourceManifest,
    master: TitleMasterManifest,
    editable_rectangle: ManifestRect,
    protected_rectangles: Vec<ManifestRect>,
    tile_allocation: TitleTileAllocation,
}

#[derive(Debug, Deserialize)]
struct TitleSourceManifest {
    map_bytes: usize,
    map_sha256: String,
    tile_bytes: usize,
    tile_sha256: String,
    palette_bytes: usize,
    palette_sha256: String,
    sprite_palette_bytes: usize,
    sprite_palette_sha256: String,
    surface_width: usize,
    surface_height: usize,
}

#[derive(Debug, Deserialize)]
struct TitleMasterManifest {
    file: String,
    sha256: String,
    width: usize,
    height: usize,
    resize: String,
}

#[derive(Debug, Deserialize)]
struct ManifestRect {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    role: String,
}

impl ManifestRect {
    fn pixel_rect(&self) -> PixelRect {
        PixelRect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

#[derive(Debug, Deserialize)]
struct TitleTileAllocation {
    start: usize,
    end_exclusive: usize,
    protected_start: usize,
    protected_end_exclusive: usize,
    protected_role: String,
}

/// EN mr-flea sprite definition (build.sh) — reused unchanged; KR pieces keep
/// the same canvas positions.
const MRFLEA_SPRITEDEF: [u8; 33] = [
    0x04, 0x81, 0x00, 0x56, 0x00, 0x08, 0x01, 0x86, 0x01, 0x81, 0x00, 0x76, 0x00, 0x12, 0x01, 0x86,
    0x00, 0xA9, 0x00, 0x66, 0x00, 0x16, 0x01, 0x86, 0x00, 0xC1, 0x00, 0x6C, 0x00, 0x1A, 0x01, 0x86,
    0x00,
];

/// How a surface's PNG becomes tile/sprite bytes.
enum Enc {
    /// Linear 4bpp BG tiles (grpundmp): `num` patterns, `per_row` per row.
    Linear { num: usize, per_row: usize },
    /// 512x512 → BAT tilemap + unique tiles (tilemapper).
    Tilemap {
        load_addr: usize,
        transparency: bool,
    },
    /// Fixed BAT/tile storage. The title compiler replaces its declared edit
    /// rectangle through a bounded tile allocator while preserving every
    /// manifest-protected pixel and tile; the no-op path remains available for
    /// byte-exact source round trips.
    FixedTilemap {
        load_addr: usize,
        map_len: usize,
        tile_len: usize,
    },
    /// Dungeon renderer's eight 16-pixel vertical strips (128x96 visible,
    /// 0x2000-byte slot block including protected padding tiles).
    DungeonView { tile_len: usize },
    /// Slice the wordmark into 32x32 blocks, sprite-encode each, and overlay
    /// into the JP sprite base read from `base_iso` at (block_offset, crop_idx).
    SpriteBlocks {
        base_iso: usize,
        base_len: usize,
        blocks: &'static [(usize, usize)],
    },
    /// Whole-sheet sprite encode (spriteundmp -n num).
    SpriteSheet { num: usize },
}

struct Surface {
    name: &'static str,
    /// Palette iso offset in the disc (byte-searched in the original Track 02).
    pal_iso: usize,
    enc: Enc,
    /// EN iso offsets the main bin is written to (multiple = duplicated copies).
    bin_offsets: &'static [usize],
    /// EN iso offsets for the BAT map (tilemap surfaces only).
    map_offsets: &'static [usize],
    /// Optional sprite-definition (bytes, offsets).
    spritedef: Option<(&'static [u8], &'static [usize])>,
}

/// Baked-text surfaces the EN patch localised; offsets from `docs/16`.
/// `dungeon_logo` is optional while the project keeps the original logo and
/// `dungeon_wall_inscription` is extraction-only. Every other patchable
/// catalogue asset, including the title master, is required.
const CATALOG: &[Surface] = &[
    Surface {
        name: "button_yesno",
        pal_iso: 0x9610E2, // dungeon_button_line
        enc: Enc::Linear {
            num: 24,
            per_row: 6,
        },
        bin_offsets: &[0x9EA600],
        map_offsets: &[],
        spritedef: None,
    },
    Surface {
        name: "button_onoff",
        pal_iso: 0x9610E2,
        enc: Enc::Linear {
            num: 24,
            per_row: 6,
        },
        bin_offsets: &[0x9EA900],
        map_offsets: &[],
        spritedef: None,
    },
    Surface {
        name: "loading",
        pal_iso: 0x890A77,
        // loadAddr 0x100 = game's VRAM tile base (JP map background entry 0x0100).
        enc: Enc::Tilemap {
            load_addr: 0x100,
            transparency: false,
        },
        // loading_1129 base: map@0x0 / bin@0x2000 → iso sector 0x1129 = 0x894800.
        bin_offsets: &[0x896800],
        map_offsets: &[0x894800],
        spritedef: None,
    },
    Surface {
        name: "error_accard",
        pal_iso: 0x9108E3,
        enc: Enc::Tilemap {
            load_addr: 0x100,
            transparency: false,
        },
        bin_offsets: &[0x926800],
        map_offsets: &[0x924800],
        spritedef: None,
    },
    Surface {
        name: "error_clearbak",
        pal_iso: 0x93488E,
        enc: Enc::Tilemap {
            load_addr: 0x100,
            transparency: false,
        },
        bin_offsets: &[0x94A800],
        map_offsets: &[0x948800],
        spritedef: None,
    },
    Surface {
        name: "error_clearfiles",
        pal_iso: 0x8EC88E,
        enc: Enc::Tilemap {
            load_addr: 0x100,
            transparency: false,
        },
        bin_offsets: &[0x902800],
        map_offsets: &[0x900800],
        spritedef: None,
    },
    Surface {
        name: "bayoen",
        pal_iso: 0x962E22, // dungeon_bayoen_line
        enc: Enc::SpriteBlocks {
            base_iso: 0x9F7400, // original JP bayoen (also the first target — read before write)
            base_len: 0x1000,
            blocks: &[(0x0, 0), (0x800, 1), (0x400, 2), (0xC00, 3)],
        },
        bin_offsets: &[0x9F7400, 0x11585A3],
        map_offsets: &[],
        spritedef: None,
    },
    Surface {
        name: "mrflea",
        pal_iso: 0x962A44, // dungeon_mrflea_line
        enc: Enc::SpriteSheet { num: 10 },
        bin_offsets: &[0xDD4E20, 0x1022400, 0x199E800],
        map_offsets: &[],
        spritedef: Some((&MRFLEA_SPRITEDEF, &[0x102460D, 0x19A74D0])),
    },
    // HUD brand logo (魔導物語 → 마도물어). Awaits hand pixel-art; catalogued so
    // dump-graphics can recover the JP original. patch-graphics skips it until a
    // KR PNG exists.
    Surface {
        name: "dungeon_logo",
        pal_iso: 0x9610C2, // dungeon_logo_line
        enc: Enc::Linear {
            num: 96,
            per_row: 16,
        },
        bin_offsets: &[0x9D8800, 0x10299A3],
        map_offsets: &[],
        spritedef: None,
    },
    // Main title background. Direct original Track 02 source:
    // map stream 0x101001, tiles 0x102001, palette 0x108801. Subtract the
    // 225-sector pregap to obtain these ISO coordinates.
    Surface {
        name: "title_logo",
        pal_iso: 0x98001,
        enc: Enc::FixedTilemap {
            load_addr: 0x100,
            map_len: 0x1000,
            tile_len: 0x6000,
        },
        bin_offsets: &[0x91801],
        map_offsets: &[0x90801],
        spritedef: None,
    },
    // Front-facing wall inscription. Runtime VRAM was used only to identify
    // the strip layout; the bytes below are read directly from Track 02.
    // stream 0xD1C800 -> ISO 0xCAC000; palette stream 0x9D1862 -> ISO 0x961062.
    Surface {
        name: "dungeon_wall_inscription",
        pal_iso: 0x961062,
        enc: Enc::DungeonView { tile_len: 0x2000 },
        bin_offsets: &[0xCAC000],
        map_offsets: &[],
        spritedef: None,
    },
];

fn patchable(surface: &Surface) -> bool {
    !matches!(surface.enc, Enc::DungeonView { .. })
}

fn title_manifest() -> Result<TitleManifest> {
    serde_json::from_str(TITLE_MANIFEST_JSON).context("parse embedded title graphics manifest")
}

fn authored_png_path(surface: &Surface, kr_dir: &Path) -> Result<PathBuf> {
    let filename = if matches!(surface.enc, Enc::FixedTilemap { .. }) {
        let manifest = title_manifest()?;
        let path = Path::new(&manifest.master.file);
        if path.is_absolute()
            || path
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            bail!("title master file must be a normalized relative path");
        }
        manifest.master.file
    } else {
        format!("{}.png", surface.name)
    };
    Ok(kr_dir.join(filename))
}

/// Inputs for the graphics patch stage.
pub struct GraphicsPatchOptions {
    /// Directory of authored KR PNGs (`scripts/build_kr_graphics.py` output).
    pub kr_dir: PathBuf,
    /// Restrict to these surface names (empty = all present).
    pub surfaces: Vec<String>,
    pub verbose: bool,
}

/// Outcome of the graphics patch stage.
pub struct GraphicsPatchResult {
    /// (surface.what, byte length, iso offset) applied.
    pub placements: Vec<(String, usize, usize)>,
    /// Surfaces with a matched PNG.
    pub applied: Vec<String>,
    /// Surfaces skipped because no PNG was found.
    pub skipped: Vec<String>,
    /// Runtime duplicate of the title subtitle, derived from the final BG
    /// title. The pipeline composes it into the cutscene-player owner stage.
    pub title_overlay: Option<TitleOverlayAsset>,
}

/// Encode every catalogued surface with a present PNG and inject it into `disc`
/// (does not finalize or save). `pregap` sectors precede the Track 02 data.
/// Palettes and sprite bases are sourced from `disc` itself.
pub fn apply_graphics_patch(
    disc: &mut TrackedDisc,
    pregap: u32,
    opts: &GraphicsPatchOptions,
) -> Result<GraphicsPatchResult> {
    let mut result = GraphicsPatchResult {
        placements: Vec::new(),
        applied: Vec::new(),
        skipped: Vec::new(),
        title_overlay: None,
    };
    let base = pregap as usize * USER_DATA_SIZE;

    for requested in &opts.surfaces {
        let surface = CATALOG
            .iter()
            .find(|surface| surface.name == requested)
            .ok_or_else(|| anyhow::anyhow!("unknown graphics surface {requested:?}"))?;
        if !patchable(surface) {
            bail!(
                "graphics surface {requested:?} is source-extraction only; reinsertion is not implemented"
            );
        }
    }

    for s in CATALOG {
        if !patchable(s) {
            continue;
        }
        if !opts.surfaces.is_empty() && !opts.surfaces.iter().any(|n| n == s.name) {
            continue;
        }
        let png = authored_png_path(s, &opts.kr_dir)?;
        if !png.exists() {
            let optional_original_logo = s.name == "dungeon_logo" && opts.surfaces.is_empty();
            if !optional_original_logo {
                bail!(
                    "missing required graphics asset {} (expected {})",
                    s.name,
                    png.display()
                );
            }
            result.skipped.push(s.name.to_string());
            continue;
        }

        // Source palette + optional sprite base from the disc (read before any
        // write — bayoen's base doubles as its first target).
        let palette_len = if s.name == "title_logo" { 1024 } else { 512 };
        let pal_bytes = read_disc_bytes(disc, base + s.pal_iso, palette_len)?;
        let base_bytes = match &s.enc {
            Enc::SpriteBlocks {
                base_iso, base_len, ..
            } => Some(read_disc_bytes(disc, base + base_iso, *base_len)?),
            _ => None,
        };
        let (fixed_map, fixed_tiles) = match &s.enc {
            Enc::FixedTilemap {
                map_len, tile_len, ..
            } => (
                Some(read_disc_bytes(disc, base + s.map_offsets[0], *map_len)?),
                Some(read_disc_bytes(disc, base + s.bin_offsets[0], *tile_len)?),
            ),
            _ => (None, None),
        };
        let (main_bytes, map_bytes) = encode_surface(
            s,
            &png,
            &pal_bytes,
            base_bytes.as_deref(),
            fixed_map.as_deref(),
            fixed_tiles.as_deref(),
        )
        .with_context(|| format!("encode {}", s.name))?;

        if s.name == "title_logo" {
            result.title_overlay = Some(
                build_title_overlay_asset(&map_bytes, &main_bytes, &pal_bytes, 0x100)
                    .context("derive title subtitle runtime overlay")?,
            );
        }

        if !map_bytes.is_empty() {
            for &off in s.map_offsets {
                inject(disc, base + off, &map_bytes)?;
                record(
                    &mut result,
                    opts,
                    format!("{}.map", s.name),
                    map_bytes.len(),
                    off,
                );
            }
        }
        for &off in s.bin_offsets {
            inject(disc, base + off, &main_bytes)?;
            record(
                &mut result,
                opts,
                format!("{}.bin", s.name),
                main_bytes.len(),
                off,
            );
        }
        if let Some((bytes, offs)) = s.spritedef {
            for &off in offs {
                inject(disc, base + off, bytes)?;
                record(
                    &mut result,
                    opts,
                    format!("{}.spritedef", s.name),
                    bytes.len(),
                    off,
                );
            }
        }
        result.applied.push(s.name.to_string());
    }

    Ok(result)
}

/// Decode the JP-original surfaces from `disc` to PNGs under `out_dir` — the
/// dump direction (grpdmp/grpunmap) so the authoring inputs (clean-plate,
/// text-positioning bboxes) come from the disc, not the madou1pcetools tree.
/// Linear, tilemap, fixed-title, and dungeon-view surfaces are dumped. Sprite
/// surfaces are not read by authoring.
/// Returns the written paths.
pub fn dump_originals(
    disc: &TrackedDisc,
    pregap: u32,
    out_dir: &Path,
    surfaces: &[String],
) -> Result<Vec<PathBuf>> {
    let base = pregap as usize * USER_DATA_SIZE;
    let mut written = Vec::new();
    for requested in surfaces {
        if !CATALOG.iter().any(|surface| surface.name == requested) {
            bail!("unknown graphics surface {requested:?}");
        }
    }
    for s in CATALOG {
        if !surfaces.is_empty() && !surfaces.iter().any(|n| n == s.name) {
            continue;
        }
        let pal_bytes = read_disc_bytes(disc, base + s.pal_iso, 512)?;
        let img = match &s.enc {
            Enc::Linear { num, per_row } => {
                let grp = read_disc_bytes(disc, base + s.bin_offsets[0], num * 32)?;
                let pal = Palette::from_pce_bytes(&pal_bytes[..32])?;
                decode_linear(&grp, *per_row, &pal)
            }
            Enc::Tilemap { load_addr, .. } => {
                let map = read_disc_bytes(disc, base + s.map_offsets[0], 8192)?;
                let mut max_tile = 0usize;
                for c in 0..map.len() / 2 {
                    let e = u16::from_le_bytes([map[c * 2], map[c * 2 + 1]]);
                    let ti = ((e & 0x0FFF) as usize).wrapping_sub(*load_addr);
                    if ti < 0x1000 {
                        max_tile = max_tile.max(ti);
                    }
                }
                let grp = read_disc_bytes(disc, base + s.bin_offsets[0], (max_tile + 1) * 32)?;
                let lines = palette_lines_from_bytes(&pal_bytes)?;
                decode_tilemap(&map, &grp, &lines, *load_addr)
            }
            Enc::FixedTilemap {
                load_addr,
                map_len,
                tile_len,
                ..
            } => {
                let map = read_disc_bytes(disc, base + s.map_offsets[0], *map_len)?;
                let grp = read_disc_bytes(disc, base + s.bin_offsets[0], *tile_len)?;
                let lines = palette_lines_from_bytes(&pal_bytes)?;
                let img = decode_tilemap(&map, &grp, &lines, *load_addr);
                let rebuilt = encode_tilemap_preserving(&img, &map, &grp, &lines, *load_addr)
                    .with_context(|| format!("no-op round trip {}", s.name))?;
                if rebuilt != grp {
                    bail!("no-op round trip {} changed source tile bytes", s.name);
                }
                img
            }
            Enc::DungeonView { tile_len } => {
                let grp = read_disc_bytes(disc, base + s.bin_offsets[0], *tile_len)?;
                let pal = Palette::from_pce_bytes(&pal_bytes[..32])?;
                let img = decode_dungeon_view(&grp, &pal)
                    .with_context(|| format!("decode {}", s.name))?;
                let rebuilt = encode_dungeon_view(&img, &pal, &grp)
                    .with_context(|| format!("no-op round trip {}", s.name))?;
                if rebuilt != grp {
                    bail!("no-op round trip {} changed source tile bytes", s.name);
                }
                img
            }
            _ => continue, // sprite surfaces are rendered fresh by the author
        };
        let path = out_dir.join(format!("{}.png", s.name));
        img.save_png(&path)?;
        written.push(path);
    }
    Ok(written)
}

fn record(
    result: &mut GraphicsPatchResult,
    opts: &GraphicsPatchOptions,
    what: String,
    len: usize,
    iso: usize,
) {
    if opts.verbose {
        println!("  {what:<24} {len} bytes @ iso 0x{iso:X}");
    }
    result.placements.push((what, len, iso));
}

fn encode_surface(
    s: &Surface,
    png: &std::path::Path,
    pal_bytes: &[u8],
    base_bytes: Option<&[u8]>,
    fixed_map: Option<&[u8]>,
    fixed_tiles: Option<&[u8]>,
) -> Result<(Vec<u8>, Vec<u8>)> {
    match &s.enc {
        Enc::Linear { num, per_row } => {
            let img = read_rgba_png(png)?;
            let pal = Palette::from_pce_bytes(&pal_bytes[..32])?;
            Ok((encode_linear(&img, *num, *per_row, &pal, true)?, Vec::new()))
        }
        Enc::SpriteSheet { num } => {
            let img = read_rgba_png(png)?;
            let pal = Palette::from_pce_bytes(&pal_bytes[..32])?;
            Ok((encode_sprites(&img, *num, *num, &pal, true)?, Vec::new()))
        }
        Enc::SpriteBlocks { blocks, .. } => {
            let img = read_rgba_png(png)?;
            let pal = Palette::from_pce_bytes(&pal_bytes[..32])?;
            let mut bin = base_bytes.context("sprite base bytes")?.to_vec();
            for &(block_off, crop_idx) in *blocks {
                let crop: RgbaImage = img.crop(crop_idx * 32, 0, 32, 32);
                let block = encode_sprites(&crop, 4, 2, &pal, true)?;
                if block_off + block.len() > bin.len() {
                    bail!(
                        "sprite block @0x{:X} overruns base ({} bytes)",
                        block_off,
                        bin.len()
                    );
                }
                bin[block_off..block_off + block.len()].copy_from_slice(&block);
            }
            Ok((bin, Vec::new()))
        }
        Enc::Tilemap {
            load_addr,
            transparency,
        } => {
            let img = read_rgba_png(png)?;
            let lines = palette_lines_from_bytes(pal_bytes)?;
            let (map, tiles) = encode_tilemap(&img, &lines, *load_addr, *transparency, 0xB00)?;
            Ok((tiles, map))
        }
        Enc::FixedTilemap { load_addr, .. } => {
            let map = fixed_map.context("fixed tilemap source map")?;
            let tiles = fixed_tiles.context("fixed tilemap source tiles")?;
            let manifest = validate_title_manifest(png, map, tiles, pal_bytes)?;
            let lines = palette_lines_from_bytes(pal_bytes)?;
            let original = decode_tilemap(map, tiles, &lines, *load_addr);
            let master = read_rgba_png(png)?;
            let editable = manifest.editable_rectangle.pixel_rect();
            let reduced = master.area_reduce_opaque(editable.width, editable.height)?;
            let mut target = original;
            target.replace_rect(editable, &reduced)?;
            overlay_title_subtitle(&mut target).context("typeset title subtitle")?;
            verify_protected_title_pixels(&target, map, tiles, &lines, *load_addr, &manifest)?;

            // The authored PNG's orange is palette index 0: it decodes as
            // orange on disk but becomes the black title background at
            // runtime. Recover each Hangul component from that source raster,
            // then force it to the duplicate high-half index used by the
            // title's animated outline. RGB matching cannot select that index
            // because palette indices 6 and E have the same on-disk colour.
            let (baseline_map, baseline_tiles) = encode_tilemap_allocating_edit(
                &target,
                map,
                tiles,
                &lines,
                *load_addr,
                editable,
                manifest.tile_allocation.start..manifest.tile_allocation.end_exclusive,
            )?;
            let baseline = decode_tilemap(&baseline_map, &baseline_tiles, &lines, *load_addr);
            let palette_index_edits =
                collect_title_medallion_index_edits(&baseline, &baseline_map)?;
            if palette_index_edits.medallions.contains(&0) {
                bail!(
                    "title medallion normalization found no mixed ink in one or more cells: {:?}",
                    palette_index_edits.medallions
                );
            }
            let (map, tiles) = encode_tilemap_allocating_palette_index_edit(
                &target,
                map,
                tiles,
                &lines,
                *load_addr,
                editable,
                manifest.tile_allocation.start..manifest.tile_allocation.end_exclusive,
                &palette_index_edits.pixels,
            )?;
            Ok((tiles, map))
        }
        Enc::DungeonView { .. } => {
            bail!("{} is source-extraction only", s.name)
        }
    }
}

fn collect_title_medallion_index_edits(
    encoded_baseline: &RgbaImage,
    map: &[u8],
) -> Result<TitleMedallionIndexEdits> {
    if !map.len().is_multiple_of(2) {
        bail!("title BAT map has odd length {}", map.len());
    }

    let mut changed = [0usize; 4];
    let mut edits = BTreeMap::new();
    for (cell, &(center_x, center_y)) in TITLE_MEDALLION_CENTERS.iter().enumerate() {
        let bounds = (
            center_x.checked_add_signed(TITLE_MEDALLION_INK_LEFT),
            center_x.checked_add_signed(TITLE_MEDALLION_INK_RIGHT),
            center_y.checked_add_signed(TITLE_MEDALLION_INK_TOP),
            center_y.checked_add_signed(TITLE_MEDALLION_INK_BOTTOM),
        );
        let (Some(x_start), Some(x_end), Some(y_start), Some(y_end)) = bounds else {
            bail!("title medallion cell {cell} underflows the title image");
        };
        if x_end >= encoded_baseline.width || y_end >= encoded_baseline.height {
            bail!("title medallion cell {cell} exceeds the title image");
        }

        let cell_width = x_end - x_start + 1;
        let cell_height = y_end - y_start + 1;
        let mut visited = vec![false; cell_width * cell_height];
        for y in y_start..=y_end {
            for x in x_start..=x_end {
                let local = (y - y_start) * cell_width + (x - x_start);
                if visited[local] || is_black_title_pixel(encoded_baseline.pixel(x, y)) {
                    continue;
                }

                let mut component = Vec::new();
                let mut queue = VecDeque::from([(x, y)]);
                let mut touches_source_ink = false;
                visited[local] = true;
                while let Some((pixel_x, pixel_y)) = queue.pop_front() {
                    component.push((pixel_x, pixel_y));
                    touches_source_ink |= encoded_baseline.pixel(pixel_x, pixel_y)
                        == tuple_from_rgba(TITLE_MEDALLION_SOURCE_INK);
                    for near_y in pixel_y.saturating_sub(1)..=(pixel_y + 1).min(y_end) {
                        for near_x in pixel_x.saturating_sub(1)..=(pixel_x + 1).min(x_end) {
                            if near_x < x_start || near_y < y_start {
                                continue;
                            }
                            let near_local = (near_y - y_start) * cell_width + (near_x - x_start);
                            if visited[near_local]
                                || is_black_title_pixel(encoded_baseline.pixel(near_x, near_y))
                            {
                                continue;
                            }
                            visited[near_local] = true;
                            queue.push_back((near_x, near_y));
                        }
                    }
                }

                if !touches_source_ink {
                    continue;
                }
                for (pixel_x, pixel_y) in component {
                    let map_offset = ((pixel_y / 8) * TITLE_TILEMAP_WIDTH + pixel_x / 8) * 2;
                    if map_offset + 2 > map.len() {
                        bail!("title medallion pixel ({pixel_x},{pixel_y}) exceeds the BAT map");
                    }
                    let entry = u16::from_le_bytes([map[map_offset], map[map_offset + 1]]);
                    let palette_line = usize::from(entry >> 12);
                    if palette_line != TITLE_MEDALLION_PALETTE_LINE {
                        bail!(
                            "title medallion pixel ({pixel_x},{pixel_y}) uses palette line {palette_line}, expected {TITLE_MEDALLION_PALETTE_LINE}"
                        );
                    }
                    edits.insert((pixel_x, pixel_y), TITLE_MEDALLION_OUTLINE_PALETTE_INDEX);
                    changed[cell] += 1;
                }
            }
        }
    }

    Ok(TitleMedallionIndexEdits {
        pixels: edits,
        medallions: changed,
    })
}

fn is_black_title_pixel(rgba: (u8, u8, u8, u8)) -> bool {
    rgba == (0, 0, 0, 255)
}

fn tuple_from_rgba(rgba: [u8; 4]) -> (u8, u8, u8, u8) {
    (rgba[0], rgba[1], rgba[2], rgba[3])
}

fn validate_title_manifest(
    master_path: &Path,
    map: &[u8],
    tiles: &[u8],
    palette: &[u8],
) -> Result<TitleManifest> {
    let manifest = title_manifest()?;
    if manifest.schema_version != 1
        || manifest.id != "PCE-MADOU1-TITLE"
        || manifest.exact_text != "魔導傳記"
        || manifest.pronunciation_medallions != ["마", "도", "전", "기"]
        || manifest.roman_numeral != "I"
        || manifest.subtitle != "불꽃의 꼬마 졸업생"
    {
        bail!("title manifest identity or exact visible text is not the approved contract");
    }
    if manifest.master.resize != "exact area reduction to 320x160" {
        bail!("title manifest uses an unsupported resize contract");
    }
    verify_bytes(
        "title BAT map",
        map,
        manifest.source.map_bytes,
        &manifest.source.map_sha256,
    )?;
    verify_bytes(
        "title BG tiles",
        tiles,
        manifest.source.tile_bytes,
        &manifest.source.tile_sha256,
    )?;
    if palette.len() != manifest.source.palette_bytes + manifest.source.sprite_palette_bytes {
        bail!(
            "title BG+sprite palette is {} bytes, expected {}",
            palette.len(),
            manifest.source.palette_bytes + manifest.source.sprite_palette_bytes
        );
    }
    verify_bytes(
        "title BG palette",
        &palette[..manifest.source.palette_bytes],
        manifest.source.palette_bytes,
        &manifest.source.palette_sha256,
    )?;
    verify_bytes(
        "title sprite palette",
        &palette[manifest.source.palette_bytes..],
        manifest.source.sprite_palette_bytes,
        &manifest.source.sprite_palette_sha256,
    )?;
    let master_bytes = std::fs::read(master_path)
        .with_context(|| format!("read title master {}", master_path.display()))?;
    verify_bytes(
        "title RGB master",
        &master_bytes,
        master_bytes.len(),
        &manifest.master.sha256,
    )?;
    let master = read_rgba_png(master_path)?;
    if (master.width, master.height) != (manifest.master.width, manifest.master.height) {
        bail!(
            "title master is {}x{}, expected {}x{}",
            master.width,
            master.height,
            manifest.master.width,
            manifest.master.height
        );
    }

    let surface = (
        manifest.source.surface_width,
        manifest.source.surface_height,
    );
    if surface != (512, 256) {
        bail!(
            "title manifest surface is {}x{}, expected 512x256",
            surface.0,
            surface.1
        );
    }
    let editable = manifest.editable_rectangle.pixel_rect();
    if editable
        != (PixelRect {
            x: 0,
            y: 0,
            width: 320,
            height: 160,
        })
        || manifest.editable_rectangle.role != "complete active title-art frame"
    {
        bail!("title manifest editable rectangle is not the complete 320x160 active frame");
    }
    validate_title_partition(&manifest)?;

    let tile_count = tiles.len() / 32;
    if manifest.tile_allocation.start != 0
        || manifest.tile_allocation.end_exclusive != 0x280
        || manifest.tile_allocation.protected_start != 0x280
        || manifest.tile_allocation.protected_end_exclusive != tile_count
        || manifest.tile_allocation.protected_role
            != "unreferenced non-zero dissolve or transition candidates"
    {
        bail!("title tile allocation does not preserve the verified 0x280..0x300 range");
    }
    Ok(manifest)
}

fn validate_title_partition(manifest: &TitleManifest) -> Result<()> {
    if manifest.protected_rectangles.len() != 2 {
        bail!("title manifest must declare exactly two protected rectangles");
    }
    let editable = manifest.editable_rectangle.pixel_rect();
    let width = manifest.source.surface_width;
    let height = manifest.source.surface_height;
    for y in 0..height {
        for x in 0..width {
            let protected = manifest
                .protected_rectangles
                .iter()
                .filter(|rect| rect.pixel_rect().contains(x, y))
                .count();
            let editable_count = usize::from(editable.contains(x, y));
            if protected + editable_count != 1 {
                bail!("title manifest does not partition pixel ({x},{y}) exactly once");
            }
        }
    }
    if manifest.protected_rectangles[0].role != "right non-display region"
        || manifest.protected_rectangles[1].role
            != "original copyright and lower non-display region"
    {
        bail!("title manifest protected-region roles drifted");
    }
    Ok(())
}

fn verify_protected_title_pixels(
    target: &RgbaImage,
    map: &[u8],
    tiles: &[u8],
    lines: &[Palette],
    load_addr: usize,
    manifest: &TitleManifest,
) -> Result<()> {
    let original = decode_tilemap(map, tiles, lines, load_addr);
    for rect in &manifest.protected_rectangles {
        let rect = rect.pixel_rect();
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                if target.pixel(x, y) != original.pixel(x, y) {
                    bail!("title compiler changed protected pixel ({x},{y})");
                }
            }
        }
    }
    Ok(())
}

fn verify_bytes(
    what: &str,
    bytes: &[u8],
    expected_len: usize,
    expected_sha256: &str,
) -> Result<()> {
    if bytes.len() != expected_len {
        bail!("{what} is {} bytes, expected {expected_len}", bytes.len());
    }
    let actual = format!("{:x}", Sha256::digest(bytes));
    if actual != expected_sha256 {
        bail!("{what} SHA-256 is {actual}, expected {expected_sha256}");
    }
    Ok(())
}

/// Read `len` bytes of user data from the disc starting at deinterleaved stream
/// offset `stream_off`, spanning sectors as needed.
fn read_disc_bytes(disc: &TrackedDisc, stream_off: usize, len: usize) -> Result<Vec<u8>> {
    let lba0 = (stream_off / USER_DATA_SIZE) as u32;
    let within = stream_off % USER_DATA_SIZE;
    let span = (within + len).div_ceil(USER_DATA_SIZE);
    let mut buf = Vec::with_capacity(span * USER_DATA_SIZE);
    for i in 0..span as u32 {
        buf.extend_from_slice(disc.read_user_data(lba0 + i)?);
    }
    Ok(buf[within..within + len].to_vec())
}

/// Read-modify-write `bytes` into the disc user-data at deinterleaved stream
/// offset `stream_off`, spanning as many sectors as needed (label "graphics").
fn inject(disc: &mut TrackedDisc, stream_off: usize, bytes: &[u8]) -> Result<()> {
    let lba0 = (stream_off / USER_DATA_SIZE) as u32;
    let within = stream_off % USER_DATA_SIZE;
    let span = (within + bytes.len()).div_ceil(USER_DATA_SIZE);
    let mut buf: Vec<u8> = Vec::with_capacity(span * USER_DATA_SIZE);
    for i in 0..span as u32 {
        buf.extend_from_slice(disc.read_user_data(lba0 + i)?);
    }
    buf[within..within + bytes.len()].copy_from_slice(bytes);
    disc.write_user_data(lba0, &buf, "graphics")?;
    Ok(())
}

#[cfg(test)]
#[path = "graphics_patch_tests.rs"]
mod tests;
