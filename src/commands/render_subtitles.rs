//! Render source-controlled subtitle TSVs with the production Rust typesetter.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;

use crate::build::subtitle_patch::CATALOG;
use crate::build::subtitle_typeset::{CaptionTypesetter, load_scene_captions};
use crate::graphics::{encode_sprite_block, spriteblock_scanline_peak};

#[derive(Debug, Parser)]
pub struct Args {
    /// Directory containing `intro.tsv`, `preboss.tsv`, and `ending.tsv`.
    #[arg(long, default_value = "assets/translations/subtitles")]
    pub translations: PathBuf,

    /// TTF/OTF used by the production subtitle stage.
    #[arg(short = 'f', long, default_value = "assets/fonts/MaplestoryBold.ttf")]
    pub font: PathBuf,

    /// Inspection-only PNG output. `build-rom` renders the same frames in memory.
    #[arg(short, long, default_value = "out/subtitles/kr")]
    pub output: PathBuf,
}

pub fn run(args: Args) -> Result<()> {
    let typesetter = CaptionTypesetter::from_ttf(&args.font)?;
    let mut total = 0usize;
    for scene in CATALOG {
        let captions = load_scene_captions(&args.translations, scene.name, scene.frame_count)?;
        let mut min_font_size = u8::MAX;
        let mut max_lines = 0usize;
        let mut max_peak = 0usize;
        for caption in captions {
            let rendered = typesetter.render(&caption.text).with_context(|| {
                format!(
                    "render subtitle {}/{}: {:?}",
                    scene.name, caption.frame, caption.text
                )
            })?;
            let block = encode_sprite_block(&rendered.image, 0, scene.frame_y_off(caption.frame));
            max_peak = max_peak.max(spriteblock_scanline_peak(&block)?);
            min_font_size = min_font_size.min(rendered.font_size_px);
            max_lines = max_lines.max(rendered.lines.len());
            rendered.image.save_png(
                args.output
                    .join(scene.name)
                    .join(format!("{:02}.png", caption.frame)),
            )?;
            total += 1;
        }
        println!(
            "{}: {} frame(s), min font {}px, max {} line(s), scanline peak {}/14",
            scene.name, scene.frame_count, min_font_size, max_lines, max_peak
        );
    }
    println!(
        "rendered {total} caption frame(s) to {}",
        args.output.display()
    );
    Ok(())
}
