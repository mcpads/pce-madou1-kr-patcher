//! PC-Engine VDC (HuC6270) graphics decoders.
//!
//! - [`tile`] — 8x8 4bpp BG tile decode (32 bytes/tile, bit-plane interleaved).
//! - [`sprite`] — 16x16 4bpp sprite decode (128 bytes/sprite).
//! - [`palette`] — 9-bit BRG VCE palette parsing and grayscale fallback.
//! - [`sheet`] — render N decoded tiles into a single RGBA PNG sheet.
//! - [`encode`] — PNG → tile bytes (inverse of the decoders; grpundmp-compatible).

pub mod decode;
pub mod encode;
pub mod palette;
pub mod sheet;
pub mod sprite;
pub mod spriteblock;
pub mod tile;

pub use decode::{decode_dungeon_view, decode_linear, decode_tilemap};
pub use encode::{
    PixelRect, RgbaImage, encode_dungeon_view, encode_linear, encode_sprite, encode_sprites,
    encode_tilemap, encode_tilemap_allocating_edit, encode_tilemap_allocating_palette_index_edit,
    encode_tilemap_preserving, encode_tilemap_preserving_edit, encode_tilemap_with_free_palettes,
    palette_lines_from_bytes, palette_lines_to_bytes, read_palette_lines, read_rgba_png,
};
pub use palette::{Palette, pce_color_to_rgb};
pub use sheet::{SheetLayout, render_sheet};
pub use sprite::decode_sprite;
pub use spriteblock::{
    BlockPattern, decode_sprite_block, encode_sprite_block, render_sprite_block,
    spriteblock_scanline_peak,
};
pub use tile::{decode_bg_tile, encode_bg_tile};
