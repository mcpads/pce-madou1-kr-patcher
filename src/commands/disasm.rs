//! `disasm` — HuC6280 disassembly (linear or recursive).
//!
//! Reads a flat binary (e.g. `out/extracted/base/boot_11.bin`) and prints
//! a PCEAS-style listing to stdout.
//!
//! Two modes:
//!
//! - **linear** (default): walks every byte front-to-back, falling back
//!   to `.db $XX` on truncation. Predictable but conflates code with
//!   embedded data tables.
//! - **recursive** (`-r` / `--recursive`): starts from one or more
//!   entry points and only follows static control flow. Skips
//!   interleaved data and produces an XRef summary.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::pce::display::{format_bytes, format_flow, format_instruction};
use crate::pce::linear::disassemble as linear_disasm;
use crate::pce::recursive::{RecursiveResult, disassemble as recursive_disasm};
use crate::pce::xref::{XRefDb, XRefKind, build as build_xrefs};
use crate::util::{parse_u16, parse_usize};

#[derive(Debug, Parser)]
pub struct Args {
    /// Input binary (raw user-data sectors concatenated).
    #[arg(short = 'i', long)]
    pub input: PathBuf,

    /// Virtual program counter at byte 0 of the input (after `--skip`).
    /// Accepts decimal or `0x`-prefixed hex.
    #[arg(long, default_value = "0xE000", value_parser = parse_u16)]
    pub pc: u16,

    /// Skip this many bytes from the start of the input before disassembling.
    /// Accepts decimal or `0x`-prefixed hex.
    #[arg(long, default_value = "0", value_parser = parse_usize)]
    pub skip: usize,

    /// Disassemble at most this many bytes (default: to end of input).
    /// Accepts decimal or `0x`-prefixed hex.
    #[arg(long, value_parser = parse_usize)]
    pub len: Option<usize>,

    /// Width (in bytes) reserved for the raw-byte column. Defaults to the
    /// longest HuC6280 instruction (7 bytes — block transfers).
    #[arg(long, default_value_t = 7)]
    pub byte_slot: usize,

    /// Use the recursive (control-flow-following) disassembler.
    #[arg(short = 'r', long)]
    pub recursive: bool,

    /// Entry point(s) for recursive sweep. Defaults to `--pc` if none
    /// given. Repeatable; accepts decimal or `0x`/`$`-prefixed hex.
    #[arg(long = "entry", value_parser = parse_u16)]
    pub entries: Vec<u16>,

    /// In recursive mode, also annotate each instruction with its
    /// outgoing data references.
    #[arg(long)]
    pub show_xrefs: bool,
}

pub fn run(args: Args) -> Result<()> {
    let data = fs::read(&args.input).with_context(|| format!("read: {}", args.input.display()))?;
    if args.skip > data.len() {
        bail!("--skip {} exceeds input length {}", args.skip, data.len());
    }
    let tail = &data[args.skip..];
    let slice = match args.len {
        Some(n) if n < tail.len() => &tail[..n],
        _ => tail,
    };

    println!(
        "; disasm {} skip={} len={} pc=${:04X} mode={}",
        args.input.display(),
        args.skip,
        slice.len(),
        args.pc,
        if args.recursive {
            "recursive"
        } else {
            "linear"
        }
    );

    if args.recursive {
        run_recursive(slice, args)
    } else {
        run_linear(slice, args)
    }
}

fn run_linear(slice: &[u8], args: Args) -> Result<()> {
    for line in linear_disasm(slice, args.pc) {
        println!("{}", line.render(args.byte_slot));
    }
    Ok(())
}

fn run_recursive(slice: &[u8], args: Args) -> Result<()> {
    let entries: Vec<u16> = if args.entries.is_empty() {
        vec![args.pc]
    } else {
        args.entries.clone()
    };
    let result = recursive_disasm(slice, args.pc, entries);
    let db = build_xrefs(&result.instructions);

    print_recursive_listing(
        &result,
        &db,
        slice,
        args.pc,
        args.byte_slot,
        args.show_xrefs,
    );
    print_xref_summary(&result, &db);
    Ok(())
}

fn print_recursive_listing(
    result: &RecursiveResult,
    db: &XRefDb,
    slice: &[u8],
    base_pc: u16,
    byte_slot: usize,
    show_xrefs: bool,
) {
    let mut last_pc_end: Option<u32> = None;
    for (&pc, inst) in &result.instructions {
        if let Some(prev_end) = last_pc_end
            && prev_end != pc as u32
        {
            println!(";   ... gap ${prev_end:04X}..${pc:04X} ...");
        }

        // Header for function entries (anything reachable via Call).
        let is_call_target = db.xrefs_to(pc).iter().any(|x| x.kind == XRefKind::Call);
        if is_call_target {
            let callers: Vec<_> = db
                .xrefs_to(pc)
                .iter()
                .filter(|x| x.kind == XRefKind::Call)
                .map(|x| format!("${:04X}", x.from))
                .collect();
            println!();
            println!("; entry ${:04X}  callers: {}", pc, callers.join(", "));
        } else if result.entry_points.contains(&pc) && last_pc_end.is_some() {
            println!();
            println!("; entry ${pc:04X}");
        }

        let raw_bytes = bytes_for(slice, base_pc, pc, inst.length);
        let bytes_col = format_bytes(&raw_bytes, byte_slot);
        let text = format_instruction(inst, pc);
        let flow = format_flow(inst.flow)
            .map(|s| format!("    ; {s}"))
            .unwrap_or_default();
        println!("{pc:04X}  {bytes_col}  {text}{flow}");

        if show_xrefs {
            for x in db.xrefs_from(pc) {
                if !matches!(
                    x.kind,
                    XRefKind::Branch | XRefKind::BranchConditional | XRefKind::Call
                ) {
                    println!("           ; → ${:04X}  ({:?})", x.to, x.kind);
                }
            }
        }

        last_pc_end = Some(pc as u32 + inst.length as u32);
    }
}

fn bytes_for(slice: &[u8], base_pc: u16, pc: u16, length: u8) -> Vec<u8> {
    let off = pc.wrapping_sub(base_pc) as usize;
    let end = off + length as usize;
    if end <= slice.len() {
        slice[off..end].to_vec()
    } else {
        slice.get(off..).map(|s| s.to_vec()).unwrap_or_default()
    }
}

fn print_xref_summary(result: &RecursiveResult, db: &XRefDb) {
    println!();
    println!(
        "; reachable: {} instructions, covered {} bytes",
        result.instructions.len(),
        result.covered_bytes().len()
    );

    if !result.external_targets.is_empty() {
        println!("; external targets ({}):", result.external_targets.len());
        for t in &result.external_targets {
            let kinds: BTreeSet<_> = db.xrefs_to(*t).iter().map(|x| x.kind).collect();
            println!(
                ";   ${:04X}  {:?}",
                t,
                kinds.into_iter().collect::<Vec<_>>()
            );
        }
    }
    if !result.indirect_jumps.is_empty() {
        println!("; indirect jumps ({}):", result.indirect_jumps.len());
        for pc in &result.indirect_jumps {
            println!(";   at ${pc:04X}");
        }
    }
    if !result.truncations.is_empty() {
        println!("; truncated decodes ({}):", result.truncations.len());
        for pc in &result.truncations {
            println!(";   at ${pc:04X}");
        }
    }

    // Hotspot summary: addresses with the most incoming xrefs.
    let mut hotspots: Vec<(u16, usize)> = db
        .code_targets()
        .iter()
        .chain(db.data_targets().iter())
        .map(|&addr| (addr, db.xrefs_to(addr).len()))
        .collect();
    hotspots.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    if !hotspots.is_empty() {
        println!("; xref hotspots (top 10):");
        for (addr, count) in hotspots.iter().take(10) {
            let kinds: BTreeSet<_> = db.xrefs_to(*addr).iter().map(|x| x.kind).collect();
            println!(
                ";   ${:04X}  ×{count}  {:?}",
                addr,
                kinds.into_iter().collect::<Vec<_>>()
            );
        }
    }
}
