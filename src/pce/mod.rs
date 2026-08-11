//! HuC6280 CPU model.
//!
//! - [`instruction`] — ISA data model (Operation, AddrMode, Instruction, FlowKind).
//! - [`decode`] — opcode bytes → [`Instruction`].
//! - [`encode`] — [`Instruction`] → opcode bytes (inverse of [`decode`]).
//! - [`display`] — `Instruction` → PCEAS-style text.
//! - [`mpr`] — static interpreter for the MPR bank + accumulator.

pub mod assembler;
pub mod callgraph;
pub mod decode;
pub mod display;
pub mod encode;
pub mod instruction;
pub mod linear;
pub mod mpr;
pub mod recursive;
pub mod xref;

pub use assembler::{Asm, AsmError, Assembled};
pub use callgraph::{
    CallGraph, Function, build as build_callgraph, render_dot as render_callgraph_dot,
    render_text as render_callgraph_text,
};
pub use decode::{DecodeError, decode};
pub use display::{format_bytes, format_flow, format_instruction, format_mode, format_op};
pub use encode::{EncodeError, encode, encode_instruction_with_validation, encode_sequence};
pub use instruction::{AddrMode, FlowKind, Instruction, Operation};
pub use linear::{DisasmLine, LineKind, disassemble, disassemble_n};
pub use mpr::{MprState, analyze as analyze_mpr, apply as apply_mpr};
pub use recursive::RecursiveResult;
pub use xref::{XRef, XRefDb, XRefKind, build as build_xrefs};
