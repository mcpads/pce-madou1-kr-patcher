//! Disassemble the assembled subtitle ASM driver (hooks B + E) for review.
//!
//! Usage: cargo run --example subtitle_asm_dump

use pce_madou_1::build::subtitle_asm::build_driver;
use pce_madou_1::pce::disassemble;

fn main() {
    let d = build_driver().unwrap();

    println!("== hooks ==");
    for h in &d.hooks {
        println!(
            "  {:<18} file {:#06x} ({} bytes):",
            h.label,
            h.file_offset,
            h.bytes.len()
        );
        let logical = 0x4000u16.wrapping_add(h.file_offset as u16);
        for line in disassemble(&h.bytes, logical) {
            println!("      {}", line.render(3));
        }
    }

    println!(
        "\n== driver block @ file {:#06x} (logical $56F6), {} bytes ==",
        d.block.file_offset,
        d.block.bytes.len()
    );
    println!(
        "  globals: attrBuffer={:04X} numPatterns={:04X} basePattern={:04X} subtitlesOn={:04X} sceneId={:04X}",
        d.globals.attr_buffer,
        d.globals.num_patterns,
        d.globals.base_pattern,
        d.globals.subtitles_on,
        d.globals.scene_id
    );

    for (name, addr) in [
        ("generateSubtitleSat", d.routines.generate_sat),
        ("doSubtitlePaletteForce", d.routines.do_palette_force),
        (
            "forceSubtitlePaletteAtSceneStart",
            d.routines.force_palette_at_scene_start,
        ),
        ("copySubtitlePalette", d.routines.copy_subtitle_palette),
        ("extraOpsCheck (C dispatch)", d.routines.extra_ops_check),
        ("freeHighPrioritySlots", d.routines.free_high_priority_slots),
    ] {
        dump_routine(&d.block.bytes, 0x56F6, name, addr);
    }

    println!(
        "\n== loader block @ file {:#06x} (logical $7A00), {} bytes ==",
        d.loader_block.file_offset,
        d.loader_block.bytes.len()
    );
    for (name, addr) in [
        ("setUpSceneById", d.routines.set_up_scene_by_id),
        ("prepSubLoadArgs", d.routines.prep_sub_load_args),
        ("loadSubAttributes", d.routines.load_sub_attributes),
    ] {
        dump_routine(&d.loader_block.bytes, 0x7A00, name, addr);
    }
}

fn dump_routine(bytes: &[u8], base: u16, name: &str, addr: u16) {
    println!("\n  {name} @ ${addr:04X}:");
    let start = (addr - base) as usize;
    for line in disassemble(&bytes[start..], addr) {
        let text = line.render(3);
        println!("      {text}");
        if text.contains("RTS") || text.contains("JMP $") {
            break;
        }
    }
}
