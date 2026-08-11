//! `callgraph` — build a function call graph from a flat binary.
//!
//! Runs the recursive disassembler from one or more entry points,
//! builds a cross-reference index, derives a function-level call
//! graph, and emits either a text summary or a Graphviz DOT digraph.
//!
//! Examples:
//!   cargo run -- callgraph -i out/extracted/base/boot_11.bin --pc 0x4000
//!   cargo run -- callgraph -i out/extracted/base/boot_11.bin --pc 0x4000 \
//!       --format dot -o /tmp/cg.dot
//!   cargo run -- callgraph -i ... --pc 0x4000 --root 0x4123 --depth 2

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};

use crate::pce::callgraph::{build as build_callgraph, render_dot, render_text};
use crate::pce::recursive::disassemble as recursive_disasm;
use crate::pce::xref::build as build_xrefs;
use crate::util::{parse_u16, parse_usize};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Format {
    Text,
    Dot,
}

#[derive(Debug, Parser)]
pub struct Args {
    /// Input binary (flat sector dump, e.g. out/extracted/base/boot_11.bin).
    #[arg(short = 'i', long)]
    pub input: PathBuf,

    /// Virtual program counter at byte 0 of the input.
    #[arg(long, value_parser = parse_u16)]
    pub pc: u16,

    /// Recursive sweep entry point(s). Repeatable. Defaults to `--pc`.
    #[arg(long = "entry", value_parser = parse_u16)]
    pub entries: Vec<u16>,

    /// Render only functions reachable from this entry (callee BFS).
    #[arg(long, value_parser = parse_u16)]
    pub root: Option<u16>,

    /// BFS depth limit when `--root` is given. 0 = root only.
    #[arg(long, value_parser = parse_usize)]
    pub depth: Option<usize>,

    /// Output format.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,

    /// Output file. If omitted, writes to stdout.
    #[arg(short = 'o', long)]
    pub output: Option<PathBuf>,
}

pub fn run(args: Args) -> Result<()> {
    let data = fs::read(&args.input).with_context(|| format!("read: {}", args.input.display()))?;

    let entries: Vec<u16> = if args.entries.is_empty() {
        vec![args.pc]
    } else {
        args.entries.clone()
    };

    let result = recursive_disasm(&data, args.pc, entries.iter().copied());
    let db = build_xrefs(&result.instructions);
    let graph = build_callgraph(&result, &db);

    let included: Option<BTreeSet<u16>> = match args.root {
        Some(root) => {
            if !graph.functions.contains_key(&root) {
                bail!(
                    "--root ${:04X} is not a discovered function (entries: {})",
                    root,
                    graph
                        .functions
                        .keys()
                        .map(|pc| format!("${pc:04X}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            Some(graph.reachable_from(root, args.depth))
        }
        None => None,
    };

    let rendered = match args.format {
        Format::Text => render_text(&graph, &result.instructions, included.as_ref()),
        Format::Dot => render_dot(&graph, &result.instructions, included.as_ref()),
    };

    match &args.output {
        Some(path) => {
            fs::write(path, rendered).with_context(|| format!("write: {}", path.display()))?
        }
        None => print!("{rendered}"),
    }
    Ok(())
}
