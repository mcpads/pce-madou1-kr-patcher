//! Minimal in-house HuC6280 assembler — label-driven two-pass over
//! [`Instruction`] items, emitting bytes via [`super::encode::encode`].
//!
//! The Korean-patch ASM hooks (font track, and the cutscene subtitle driver in
//! `docs/17`) are authored in Rust with no external assembler (wla-dx et al.) so
//! the build stays reproducible. Existing code hand-computed every absolute
//! branch/jump target, which does not scale to the ~hundreds-of-instructions
//! subtitle driver; this module resolves symbolic labels instead.
//!
//! Two passes: pass 1 assigns each label its PC (from a fixed `base` origin and
//! each item's byte size); pass 2 substitutes resolved addresses into
//! label-referencing operands and encodes. [`encode`] derives the opcode from
//! `(op, mode)`, so callers never supply raw opcode bytes.
//!
//! Scope is deliberately "just enough": concrete instructions via [`Asm::insn`],
//! label operands via [`Asm::abs`]/[`Asm::branch`]/etc., and `.db`/`.dw`. The
//! output carries the label map so a caller can wire a hook `JSR` elsewhere to a
//! routine assembled here (e.g. the `$50AA` SAT hook → `generateSubtitleSat`).

use std::collections::HashMap;

use thiserror::Error;

use super::encode::{EncodeError, encode};
use super::instruction::{AddrMode, FlowKind, Instruction, Operation};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AsmError {
    #[error("duplicate label '{0}'")]
    DuplicateLabel(String),
    #[error("undefined label '{0}'")]
    UndefinedLabel(String),
    #[error("branch to '{label}' from PC ${pc:04X} out of range (displacement {disp})")]
    BranchOutOfRange { label: String, pc: u16, disp: i32 },
    #[error(transparent)]
    Encode(#[from] EncodeError),
}

/// How a resolved label address is placed into an instruction operand.
#[derive(Debug, Clone, Copy)]
enum LabelMode {
    Absolute,
    AbsoluteX,
    AbsoluteY,
    Indirect,
    Relative,
}

enum Item {
    Label(String),
    Insn(Operation, AddrMode),
    LabelInsn(Operation, LabelMode, String),
    /// `op $label+offset` (absolute or absolute,X) — self-modifying stores that
    /// target an operand byte of a labelled instruction (`sta srcCmd+1`) and
    /// indexed reads of a 2-byte table's high byte (`lda table+1,X`).
    LabelOffInsn(Operation, LabelMode, String, i32),
    Db(Vec<u8>),
    Dw(u16),
    DwLabel(String),
    /// Block transfer (`TII`/`TDD`/…) with a label source and constant
    /// destination + length.
    BlockFromLabel(Operation, String, u16, u16),
}

/// Byte length of a concrete instruction (BRK encodes to 2 despite Implied).
fn insn_len(op: Operation, mode: &AddrMode) -> u16 {
    if matches!(op, Operation::Brk) {
        2
    } else {
        mode.operand_bytes() as u16 + 1
    }
}

/// A label-driven HuC6280 assembler with a fixed origin.
pub struct Asm {
    base: u16,
    items: Vec<Item>,
}

/// Assembled output: the byte stream and the resolved label → address map.
#[derive(Debug)]
pub struct Assembled {
    pub base: u16,
    pub bytes: Vec<u8>,
    pub labels: HashMap<String, u16>,
}

impl Asm {
    /// Start assembling at CPU origin `base` (the address the emitted bytes will
    /// run at once placed in memory).
    pub fn new(base: u16) -> Self {
        Self {
            base,
            items: Vec::new(),
        }
    }

    /// Define a label at the current position.
    pub fn label(&mut self, name: impl Into<String>) -> &mut Self {
        self.items.push(Item::Label(name.into()));
        self
    }

    /// Emit an instruction with a fully-concrete operand.
    pub fn insn(&mut self, op: Operation, mode: AddrMode) -> &mut Self {
        self.items.push(Item::Insn(op, mode));
        self
    }

    /// Emit `op $label` (absolute). Works for `JMP`/`JSR`/`LDA $abs`/etc.
    pub fn abs(&mut self, op: Operation, label: impl Into<String>) -> &mut Self {
        self.items
            .push(Item::LabelInsn(op, LabelMode::Absolute, label.into()));
        self
    }

    /// Emit `op $label+offset` (absolute). Used by self-modifying code to store
    /// into the operand byte(s) of a labelled instruction — e.g.
    /// `sta srcCmd+1` writes the low byte of `srcCmd`'s absolute operand.
    pub fn abs_off(&mut self, op: Operation, label: impl Into<String>, offset: i32) -> &mut Self {
        self.items.push(Item::LabelOffInsn(
            op,
            LabelMode::Absolute,
            label.into(),
            offset,
        ));
        self
    }

    /// Emit `op $label+offset,X` — an indexed read of a table entry at a fixed
    /// byte offset (e.g. `lda jumpTable+1,X` for the high byte of a 2-byte cell).
    pub fn abs_x_off(&mut self, op: Operation, label: impl Into<String>, offset: i32) -> &mut Self {
        self.items.push(Item::LabelOffInsn(
            op,
            LabelMode::AbsoluteX,
            label.into(),
            offset,
        ));
        self
    }

    /// Emit `op $label,X`.
    pub fn abs_x(&mut self, op: Operation, label: impl Into<String>) -> &mut Self {
        self.items
            .push(Item::LabelInsn(op, LabelMode::AbsoluteX, label.into()));
        self
    }

    /// Emit `op $label,Y`.
    pub fn abs_y(&mut self, op: Operation, label: impl Into<String>) -> &mut Self {
        self.items
            .push(Item::LabelInsn(op, LabelMode::AbsoluteY, label.into()));
        self
    }

    /// Emit `op ($label)` (indirect — `JMP` only).
    pub fn indirect(&mut self, op: Operation, label: impl Into<String>) -> &mut Self {
        self.items
            .push(Item::LabelInsn(op, LabelMode::Indirect, label.into()));
        self
    }

    /// Emit a relative branch (`BNE`/`BEQ`/`BRA`/…) to `label`.
    pub fn branch(&mut self, op: Operation, label: impl Into<String>) -> &mut Self {
        self.items
            .push(Item::LabelInsn(op, LabelMode::Relative, label.into()));
        self
    }

    /// Emit raw bytes (`.db`).
    pub fn db(&mut self, bytes: impl Into<Vec<u8>>) -> &mut Self {
        self.items.push(Item::Db(bytes.into()));
        self
    }

    /// Emit a literal little-endian word (`.dw`).
    pub fn dw(&mut self, word: u16) -> &mut Self {
        self.items.push(Item::Dw(word));
        self
    }

    /// Emit a label's address as a little-endian word (`.dw label`).
    pub fn dw_label(&mut self, label: impl Into<String>) -> &mut Self {
        self.items.push(Item::DwLabel(label.into()));
        self
    }

    /// Emit a block transfer (`TII`/`TDD`/…) whose *source* is a label, with a
    /// constant destination and length. The subtitle palette-force routines copy
    /// a grayscale ramp from a free-block label into palette RAM this way, and
    /// the source (the ramp's free-block address) is only known after layout.
    pub fn block_from_label(
        &mut self,
        op: Operation,
        src: impl Into<String>,
        dst: u16,
        len: u16,
    ) -> &mut Self {
        self.items
            .push(Item::BlockFromLabel(op, src.into(), dst, len));
        self
    }

    /// Byte size of an emitting item (labels are zero-width).
    fn item_size(item: &Item) -> u16 {
        match item {
            Item::Label(_) => 0,
            Item::Insn(op, mode) => insn_len(*op, mode),
            Item::LabelInsn(_, LabelMode::Relative, _) => 2,
            Item::LabelInsn(..) => 3,
            Item::LabelOffInsn(..) => 3,
            Item::Db(b) => b.len() as u16,
            Item::Dw(_) | Item::DwLabel(_) => 2,
            Item::BlockFromLabel(..) => 7,
        }
    }

    /// Resolve labels and encode. Errors on duplicate/undefined labels, an
    /// out-of-range branch, or an invalid `(op, mode)` pair.
    pub fn assemble(&self) -> Result<Assembled, AsmError> {
        // Pass 1: assign each label its PC.
        let mut labels: HashMap<String, u16> = HashMap::new();
        let mut pc = self.base;
        for item in &self.items {
            if let Item::Label(name) = item {
                if labels.insert(name.clone(), pc).is_some() {
                    return Err(AsmError::DuplicateLabel(name.clone()));
                }
            } else {
                pc = pc.wrapping_add(Self::item_size(item));
            }
        }

        // Pass 2: encode, substituting resolved addresses.
        let mut out = Vec::new();
        let mut pc = self.base;
        for item in &self.items {
            match item {
                Item::Label(_) => {}
                Item::Insn(op, mode) => {
                    let len = insn_len(*op, mode);
                    out.extend(encode(&mk(*op, *mode, len), pc)?);
                    pc = pc.wrapping_add(len);
                }
                Item::LabelInsn(op, lmode, name) => {
                    let target = *labels
                        .get(name)
                        .ok_or_else(|| AsmError::UndefinedLabel(name.clone()))?;
                    let (mode, len) = match lmode {
                        LabelMode::Relative => {
                            let next = pc.wrapping_add(2);
                            let disp = target as i32 - next as i32;
                            if !(-128..=127).contains(&disp) {
                                return Err(AsmError::BranchOutOfRange {
                                    label: name.clone(),
                                    pc,
                                    disp,
                                });
                            }
                            (AddrMode::Relative { offset: disp as i8 }, 2u16)
                        }
                        LabelMode::Absolute => (AddrMode::Absolute { addr: target }, 3),
                        LabelMode::AbsoluteX => (AddrMode::AbsoluteX { addr: target }, 3),
                        LabelMode::AbsoluteY => (AddrMode::AbsoluteY { addr: target }, 3),
                        LabelMode::Indirect => (AddrMode::Indirect { addr: target }, 3),
                    };
                    out.extend(encode(&mk(*op, mode, len), pc)?);
                    pc = pc.wrapping_add(len);
                }
                Item::LabelOffInsn(op, lmode, name, offset) => {
                    let base = *labels
                        .get(name)
                        .ok_or_else(|| AsmError::UndefinedLabel(name.clone()))?;
                    let addr = (base as i32 + offset) as u16;
                    let mode = match lmode {
                        LabelMode::AbsoluteX => AddrMode::AbsoluteX { addr },
                        _ => AddrMode::Absolute { addr },
                    };
                    out.extend(encode(&mk(*op, mode, 3), pc)?);
                    pc = pc.wrapping_add(3);
                }
                Item::Db(b) => {
                    out.extend_from_slice(b);
                    pc = pc.wrapping_add(b.len() as u16);
                }
                Item::Dw(w) => {
                    out.push(*w as u8);
                    out.push((*w >> 8) as u8);
                    pc = pc.wrapping_add(2);
                }
                Item::DwLabel(name) => {
                    let target = *labels
                        .get(name)
                        .ok_or_else(|| AsmError::UndefinedLabel(name.clone()))?;
                    out.push(target as u8);
                    out.push((target >> 8) as u8);
                    pc = pc.wrapping_add(2);
                }
                Item::BlockFromLabel(op, name, dst, len) => {
                    let src = *labels
                        .get(name)
                        .ok_or_else(|| AsmError::UndefinedLabel(name.clone()))?;
                    let mode = AddrMode::BlockTransfer {
                        src,
                        dst: *dst,
                        len: *len,
                    };
                    out.extend(encode(&mk(*op, mode, 7), pc)?);
                    pc = pc.wrapping_add(7);
                }
            }
        }

        Ok(Assembled {
            base: self.base,
            bytes: out,
            labels,
        })
    }
}

/// Build an [`Instruction`] for the encoder. `opcode` is derived by `encode`
/// from `(op, mode)`, and `flow` is unused there, so both carry placeholders.
fn mk(op: Operation, mode: AddrMode, length: u16) -> Instruction {
    Instruction {
        opcode: 0,
        op,
        mode,
        length: length as u8,
        flow: FlowKind::Sequential,
    }
}

#[cfg(test)]
#[path = "assembler_tests.rs"]
mod tests;
