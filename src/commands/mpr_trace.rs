//! `mpr-trace` — recursive HuC6280 disassembly annotated with statically
//! inferred MPR / A register state.
//!
//! Reads a flat binary, decodes from one or more entry points (default:
//! `--pc`), runs [`crate::pce::mpr::analyze`] over the result, and emits
//! a PCEAS-style listing where each line carries the in-state at that
//! PC, e.g.
//!
//! ```text
//! 4000  A9 F8                 LDA #$F8        [a=F8]
//! 4002  53 02                 TAM #$02        [a=F8]
//! 4004  A9 01                 LDA #$01        [a=F8 mpr1=F8]
//! 4006  53 08                 TAM #$08        [a=01 mpr1=F8]
//! 4008  60                    RTS             [a=01 mpr1=F8 mpr3=01]
//! ```
//!
//! With `--show-physical`, each line also reports the 21-bit physical
//! byte address that the *current* MPR state would resolve `pc` to —
//! useful for confirming "this PC at this point really is in bank `$F8`
//! work RAM".

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::pce::display::{format_bytes, format_instruction};
use crate::pce::mpr::{MprState, analyze as analyze_mpr};
use crate::pce::recursive::disassemble as recursive_disasm;
use crate::util::parse_u16;

#[derive(Debug, Parser)]
pub struct Args {
    /// Input binary (e.g. `out/extracted/base/boot_11.bin`).
    #[arg(short = 'i', long)]
    pub input: PathBuf,

    /// Virtual program counter at byte 0 of the input. Accepts
    /// decimal, `0x...`, or `$...` hex.
    #[arg(long, value_parser = parse_u16)]
    pub pc: u16,

    /// Entry points for recursive sweep + dataflow (defaults to `--pc`
    /// if none given). Repeatable.
    #[arg(long = "entry", value_parser = parse_u16)]
    pub entries: Vec<u16>,

    /// Initial MPR state as eight comma-separated bytes (MPR0..MPR7).
    /// Each byte may use any [`parse_u16`]-style radix prefix. If
    /// omitted, every MPR starts unknown.
    #[arg(long = "initial-mpr")]
    pub initial_mpr: Option<String>,

    /// Width (in bytes) reserved for the raw-byte column. Defaults to
    /// 7 (the longest HuC6280 instruction).
    #[arg(long, default_value_t = 7)]
    pub byte_slot: usize,

    /// In addition to the MPR bank, print the resolved 21-bit physical
    /// byte address each line maps `pc` to.
    #[arg(long)]
    pub show_physical: bool,
}

pub fn run(args: Args) -> Result<()> {
    let data = fs::read(&args.input).with_context(|| format!("read: {}", args.input.display()))?;

    let entries: Vec<u16> = if args.entries.is_empty() {
        vec![args.pc]
    } else {
        args.entries.clone()
    };
    let initial = parse_initial_mpr(args.initial_mpr.as_deref())?;

    let result = recursive_disasm(&data, args.pc, entries.iter().copied());
    let states = analyze_mpr(initial, &result.instructions, &entries);

    println!(
        "; mpr-trace {} pc=${:04X} entries={} reachable={}",
        args.input.display(),
        args.pc,
        entries
            .iter()
            .map(|e| format!("${e:04X}"))
            .collect::<Vec<_>>()
            .join(","),
        result.instructions.len(),
    );
    println!("; initial: {}", format_state(&initial));

    for (&pc, inst) in &result.instructions {
        let raw_bytes = bytes_for(&data, args.pc, pc, inst.length);
        let bytes_col = format_bytes(&raw_bytes, args.byte_slot);
        let text = format_instruction(inst, pc);

        let annotation = match states.get(&pc) {
            Some(state) => {
                let mut s = format!("    [{}]", format_state(state));
                if args.show_physical {
                    if let Some(phys) = state.physical_byte(pc) {
                        s.push_str(&format!(" phys=${phys:06X}"));
                    } else {
                        s.push_str(" phys=?");
                    }
                }
                s
            }
            None => "    [unreachable]".to_string(),
        };

        println!("{pc:04X}  {bytes_col}  {text}{annotation}");
    }

    if !result.external_targets.is_empty() {
        println!();
        println!(
            "; external targets ({}): {}",
            result.external_targets.len(),
            result
                .external_targets
                .iter()
                .map(|t| format!("${t:04X}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !result.indirect_jumps.is_empty() {
        println!(
            "; indirect jumps ({}): {}",
            result.indirect_jumps.len(),
            result
                .indirect_jumps
                .iter()
                .map(|t| format!("${t:04X}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    Ok(())
}

fn parse_initial_mpr(spec: Option<&str>) -> Result<MprState> {
    let mut state = MprState::unknown();
    let raw = match spec {
        Some(s) => s,
        None => return Ok(state),
    };
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    if parts.len() != 8 {
        bail!(
            "--initial-mpr must have 8 comma-separated bytes, got {}",
            parts.len()
        );
    }
    for (i, p) in parts.iter().enumerate() {
        let v = parse_u16(p).map_err(anyhow::Error::msg)?;
        if v > 0xFF {
            bail!("--initial-mpr byte {i} out of range: {p}");
        }
        state.mpr[i] = Some(v as u8);
    }
    Ok(state)
}

fn format_state(s: &MprState) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(9);
    if let Some(a) = s.a {
        parts.push(format!("a={a:02X}"));
    }
    for (i, v) in s.mpr.iter().enumerate() {
        if let Some(v) = v {
            parts.push(format!("mpr{i}={v:02X}"));
        }
    }
    if parts.is_empty() {
        "unknown".to_string()
    } else {
        parts.join(" ")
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
