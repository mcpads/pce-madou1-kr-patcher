use anyhow::Result;
use clap::{Parser, Subcommand};

use pce_madou_1::commands;

#[derive(Parser)]
#[command(
    name = "pce_madou_1",
    about = "Madou Monogatari I (PC-Engine CD) Korean patch toolchain",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create and apply-verify a deterministic BPS patch.
    Bps(commands::bps::Args),
    /// Print disc image summary and verify checksums.
    Info(commands::info::Args),
    /// Extract base sector binaries (boot/intro/dungeon/...) from Track 02.
    ExtractBase(commands::extract_base::Args),
    /// Linear HuC6280 disassembly of a binary file.
    Disasm(commands::disasm::Args),
    /// Build a function call graph from a flat binary (text or DOT output).
    Callgraph(commands::callgraph::Args),
    /// Dump the 22 text regions in dungeon_12B1.bin to per-region JSON.
    DumpScript(commands::dump_script::Args),
    /// Decode 4bpp BG tiles (or sprites) into a PNG sheet.
    FontDump(commands::font_dump::Args),
    /// Rasterise Korean syllable(s) from a TTF into PCE-compatible
    /// 16x16 1bpp glyph(s) (32 byte/glyph, BIOS `ex_getfnt` format).
    GenerateKoreanGlyph(commands::generate_korean_glyph::Args),
    /// Render a Korean slot-table TSV into a packed 16x16 1bpp glyph
    /// sheet plus a JSON manifest.
    BuildKoreanFont(commands::build_korean_font::Args),
    /// Embed a full Korean glyph sheet into runtime-reachable dungeon free
    /// runs and emit the placement manifest for the full hook.
    PlaceKoreanFont(commands::place_korean_font::Args),
    /// Recursive disassembly annotated with the statically inferred
    /// MPR / A-register state at every PC.
    MprTrace(commands::mpr_trace::Args),
    /// Build the complete Korean portable 32-track CUE/BIN bundle.
    BuildRom(Box<commands::build_rom::Args>),
    /// End-to-end Korean glyph PoC: render syllable inventory, embed a
    /// table-driven glyph sheet + hook in dungeon_12B1.bin bank 0x0B,
    /// rewrite `JSR $E060` at $69CA, and stamp trigger byte pairs into
    /// both the region 14 color message and the initial item name for a
    /// menu-reachable visual check.
    BuildPocKorean(commands::build_poc_korean::Args),
    /// Walk dumped (or translated) script JSON and report text-box
    /// overflow against the engine spec from `docs/08`.
    CheckOverflow(commands::check_overflow::Args),
    /// Audit which Korean syllables in the translation drafts still
    /// need a slot-table assignment.
    CheckGlyphs(commands::check_glyphs::Args),
    /// Diff two MODE1/2352 BIN files sector-by-sector and report which
    /// base catalog files were touched.
    RomDiff(commands::rom_diff::Args),
    /// Encode the authored Korean baked-text graphics (out/graphics/kr/*.png)
    /// with the Rust encoders and inject them into a Track 02 disc.
    PatchGraphics(commands::patch_graphics::Args),
    /// Decode the JP-original baked-text surfaces from the disc into PNGs
    /// (authoring inputs), so authoring doesn't depend on madou1pcetools.
    DumpGraphics(commands::dump_graphics::Args),
    /// Render all 82 caption TSV rows with the exact production Rust typesetter.
    RenderSubtitles(commands::render_subtitles::Args),
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Bps(args) => commands::bps::run(args),
        Command::Info(args) => commands::info::run(args),
        Command::ExtractBase(args) => commands::extract_base::run(args),
        Command::Disasm(args) => commands::disasm::run(args),
        Command::Callgraph(args) => commands::callgraph::run(args),
        Command::DumpScript(args) => commands::dump_script::run(args),
        Command::FontDump(args) => commands::font_dump::run(args),
        Command::GenerateKoreanGlyph(args) => commands::generate_korean_glyph::run(args),
        Command::BuildKoreanFont(args) => commands::build_korean_font::run(args),
        Command::PlaceKoreanFont(args) => commands::place_korean_font::run(args),
        Command::MprTrace(args) => commands::mpr_trace::run(args),
        Command::BuildRom(args) => commands::build_rom::run(*args),
        Command::BuildPocKorean(args) => commands::build_poc_korean::run(args),
        Command::CheckOverflow(args) => commands::check_overflow::run(args),
        Command::CheckGlyphs(args) => commands::check_glyphs::run(args),
        Command::RomDiff(args) => commands::rom_diff::run(args),
        Command::PatchGraphics(args) => commands::patch_graphics::run(args),
        Command::DumpGraphics(args) => commands::dump_graphics::run(args),
        Command::RenderSubtitles(args) => commands::render_subtitles::run(args),
    }
}
