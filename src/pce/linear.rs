//! Linear sweep disassembler.
//!
//! Walks a byte slice front-to-back, decoding each instruction in turn.
//! When the slice runs short of operand bytes (`DecodeError::Truncated`)
//! the offending byte is emitted as a `.db $xx` line and the sweep
//! continues at the next byte. This is the simplest possible strategy
//! and is intentionally permissive — it never fails on input.
//!
//! For control-flow-aware sweeps (which only follow reachable branches)
//! we will add a separate recursive disassembler later.

use super::decode::decode;
use super::display::{format_bytes, format_flow, format_instruction};
use super::instruction::Instruction;

/// One line in a linear listing.
#[derive(Debug, Clone)]
pub struct DisasmLine {
    /// Virtual program counter for this line (logical address of the first byte).
    pub pc: u16,
    /// Raw bytes consumed by this line (1..=7 for instructions, 1 for `.db`).
    pub bytes: Vec<u8>,
    pub kind: LineKind,
}

#[derive(Debug, Clone)]
pub enum LineKind {
    /// Successfully decoded instruction.
    Instruction(Instruction),
    /// Single byte we could not interpret as an instruction (truncation
    /// at end of buffer). Rendered as `.db $XX`.
    Bytes,
}

impl DisasmLine {
    /// Render `"PC  BB BB ...   MNEMONIC OPERANDS  ; flow"`.
    pub fn render(&self, byte_slot: usize) -> String {
        let bytes_col = format_bytes(&self.bytes, byte_slot);
        match &self.kind {
            LineKind::Instruction(inst) => {
                let text = format_instruction(inst, self.pc);
                let flow = format_flow(inst.flow)
                    .map(|s| format!("    ; {s}"))
                    .unwrap_or_default();
                format!("{:04X}  {bytes_col}  {text}{flow}", self.pc)
            }
            LineKind::Bytes => {
                let byte = self.bytes.first().copied().unwrap_or(0);
                format!("{:04X}  {bytes_col}  .db ${byte:02X}", self.pc)
            }
        }
    }
}

/// Disassemble `data` linearly, treating `data[0]` as virtual address `base_pc`.
///
/// Stops when no bytes remain. Truncated tail bytes are emitted as `.db`.
pub fn disassemble(data: &[u8], base_pc: u16) -> Vec<DisasmLine> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < data.len() {
        let pc = base_pc.wrapping_add(offset as u16);
        match decode(&data[offset..], pc) {
            Ok(inst) => {
                let len = inst.length as usize;
                let bytes = data[offset..offset + len].to_vec();
                out.push(DisasmLine {
                    pc,
                    bytes,
                    kind: LineKind::Instruction(inst),
                });
                offset += len;
            }
            Err(_) => {
                out.push(DisasmLine {
                    pc,
                    bytes: vec![data[offset]],
                    kind: LineKind::Bytes,
                });
                offset += 1;
            }
        }
    }
    out
}

/// Disassemble at most `max_instructions` instructions.
pub fn disassemble_n(data: &[u8], base_pc: u16, max_instructions: usize) -> Vec<DisasmLine> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < data.len() && out.len() < max_instructions {
        let pc = base_pc.wrapping_add(offset as u16);
        match decode(&data[offset..], pc) {
            Ok(inst) => {
                let len = inst.length as usize;
                let bytes = data[offset..offset + len].to_vec();
                out.push(DisasmLine {
                    pc,
                    bytes,
                    kind: LineKind::Instruction(inst),
                });
                offset += len;
            }
            Err(_) => {
                out.push(DisasmLine {
                    pc,
                    bytes: vec![data[offset]],
                    kind: LineKind::Bytes,
                });
                offset += 1;
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "linear_tests.rs"]
mod tests;
