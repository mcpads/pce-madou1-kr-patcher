//! Cutscene "cut-mod" timing layer (docs/17 hook F) — the script-side glue that
//! actually triggers captions at the right moments.
//!
//! The Japanese cutscene scripts are bytecode streams of `(bank<<8)|task` op
//! words plus operands, interpreted by the resident player. To show a caption
//! we *detour* the script at a chosen point: overwrite it with a
//! `cut_bra fragment` (4 bytes), and place a fragment elsewhere that runs the
//! subtitle ops (`setUpScene` / `loadSubs` / `showSubs(Delayed)` / `waitStd` /
//! `clearSubs(Delayed)`), reproduces the four displaced original script bytes as
//! "make-up work", then `cut_bra`s back to the original continuation.
//!
//! This module owns the **mechanism**: the op encoding, the fragment builder,
//! and the detour emitter. The **content** — which frame shows at which script
//! point, with what timing, and the displaced bytes per splice — is the caption
//! plan, filled at build time once the Korean captions are typeset/translated
//! (`docs/17` "데이터 의존"). Ops encode identically to the driver's dispatch
//! (`subtitle_asm`): the low byte is the task id, the high byte the bank / the
//! `$FF` new-op token.

use crate::build::asm_patch::BinaryPatch;

/// A cutscene script opcode as it appears in the bytecode stream. Each encodes
/// to a 2-byte little-endian op word `(bank<<8)|task` followed by its operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutOp {
    // --- new subtitle ops (bank token $FF) ---
    /// Wire the per-frame load tables for a scene (0=intro, 1=preboss, 2=ending).
    SetUpScene(u8),
    /// DMA one caption frame's patterns + attributes from the Arcade Card.
    LoadSubs(u8),
    /// Turn captions on immediately.
    ShowSubs,
    /// Turn captions off immediately.
    ClearSubs,
    /// Turn captions on after `frames` idle frames.
    ShowSubsDelayed(u8),
    /// Turn captions off after `frames` idle frames.
    ClearSubsDelayed(u8),
    /// Idle for `frames` (2-byte) frames, cancellable by button.
    WaitStd(u16),
    /// Idle for exactly one frame.
    Wait1FrameStd,
    // --- reused JP ops (bank 8) that fragments emit as make-up / setup ---
    /// Redirect script execution to `target`.
    Bra(u16),
    /// Set the SAT VRAM base address.
    SetSatAddr(u16),
    /// Enable sprite display.
    SpritesOn,
    /// Disable sprite display.
    SpritesOff,
    /// Start the original four-sprite ray effect below the first-play title.
    TitleRevealRaysStart,
    /// Stop the original title ray effect and release its four sprite slots.
    TitleRevealRaysStop,
    /// Zero-fill `size` bytes at `addr`.
    ZeroFill {
        addr: u16,
        size: u16,
    },
    /// Poll skip buttons (operand = handler/mask word, e.g. `$7310`).
    CheckButtons(u16),
    /// Set the scene timer to `frames` and idle until it expires.  The original
    /// opcode also carries the task bank byte used when it reschedules itself.
    SetTimerAndWait {
        frames: u16,
        task_bank: u8,
    },
    /// Fade the palette in / out.  Both original opcodes carry six bytes of
    /// palette/range parameters; keeping them typed prevents the following op
    /// word from being mistaken for fade operands.
    FadeIn([u8; 6]),
    FadeOut([u8; 6]),
    /// DMA `size` bytes from Arcade-Card 24-bit `src` to VRAM word address `dst`.
    AcToVram {
        src: u32,
        dst: u16,
        size: u16,
    },
    /// DMA `size` bytes from Arcade-Card 24-bit `src` to work-RAM `dst`.
    AcToBuf {
        src: u32,
        dst: u16,
        size: u16,
    },
    // --- new ops (bank token $FF) used by the graphics-repair choreography ---
    /// Arm a chunked AC->VRAM copy (`src`/`dst`/`size` per chunk).
    InitProgAcToVram {
        src: u32,
        dst: u16,
        size: u16,
    },
    /// Perform one chunk of the armed progressive AC->VRAM copy.
    DoProgAcToVram,
    /// A bytecode word whose handler is not part of the subtitle vocabulary,
    /// but which must be preserved as an intentional original-script op.
    RawWord(u16),
}

impl CutOp {
    /// The 2-byte op word `(bank<<8)|task`, low byte (task) first.
    fn word(self) -> u16 {
        const NEW: u16 = 0xFF00; // new-op bank token
        const B8: u16 = 0x0800; // JP bank 8
        match self {
            CutOp::ShowSubs => NEW, // task $00

            CutOp::ClearSubs => NEW | 0x01,
            CutOp::SetUpScene(_) => NEW | 0x02,
            CutOp::LoadSubs(_) => NEW | 0x03,
            CutOp::ShowSubsDelayed(_) => NEW | 0x06,
            CutOp::ClearSubsDelayed(_) => NEW | 0x08,
            CutOp::WaitStd(_) => NEW | 0x0A,
            CutOp::Wait1FrameStd => NEW | 0x0B,
            CutOp::InitProgAcToVram { .. } => NEW | 0x04,
            CutOp::DoProgAcToVram => NEW | 0x05,
            CutOp::AcToBuf { .. } => B8 | 0x04,
            CutOp::AcToVram { .. } => B8 | 0x05,
            CutOp::CheckButtons(_) => B8 | 0x0D,
            CutOp::SetTimerAndWait { .. } => B8 | 0x0B,
            CutOp::FadeIn(_) => B8 | 0x0F,
            CutOp::FadeOut(_) => B8 | 0x10,
            CutOp::ZeroFill { .. } => B8 | 0x18,
            CutOp::Bra(_) => B8 | 0x1C,
            CutOp::SpritesOff => B8 | 0x22,
            CutOp::SpritesOn => B8 | 0x23,
            CutOp::SetSatAddr(_) => B8 | 0x26,
            CutOp::TitleRevealRaysStart => 0x040E,
            CutOp::TitleRevealRaysStop => 0x040F,
            CutOp::RawWord(word) => word,
        }
    }

    /// Encode the op word + operands into the script byte stream.
    pub fn encode(self) -> Vec<u8> {
        let mut out = self.word().to_le_bytes().to_vec();
        match self {
            CutOp::SetUpScene(v)
            | CutOp::LoadSubs(v)
            | CutOp::ShowSubsDelayed(v)
            | CutOp::ClearSubsDelayed(v) => out.push(v),
            CutOp::WaitStd(v) | CutOp::Bra(v) | CutOp::SetSatAddr(v) | CutOp::CheckButtons(v) => {
                out.extend_from_slice(&v.to_le_bytes())
            }
            CutOp::SetTimerAndWait { frames, task_bank } => {
                out.extend_from_slice(&frames.to_le_bytes());
                out.push(task_bank);
            }
            CutOp::FadeIn(args) | CutOp::FadeOut(args) => out.extend_from_slice(&args),
            CutOp::ZeroFill { addr, size } => {
                out.extend_from_slice(&addr.to_le_bytes());
                out.extend_from_slice(&size.to_le_bytes());
            }
            CutOp::AcToVram { src, dst, size }
            | CutOp::AcToBuf { src, dst, size }
            | CutOp::InitProgAcToVram { src, dst, size } => {
                out.extend_from_slice(&src.to_le_bytes()[..3]); // 24-bit AC address
                out.extend_from_slice(&dst.to_le_bytes());
                out.extend_from_slice(&size.to_le_bytes());
            }
            CutOp::ShowSubs
            | CutOp::ClearSubs
            | CutOp::Wait1FrameStd
            | CutOp::SpritesOn
            | CutOp::SpritesOff
            | CutOp::TitleRevealRaysStart
            | CutOp::TitleRevealRaysStop
            | CutOp::DoProgAcToVram
            | CutOp::RawWord(_) => {}
        }
        out
    }
}

/// The bytecode length of a `cut_bra` detour (op word + 2-byte target). A splice
/// overwrites exactly this many original script bytes, which the fragment then
/// reproduces as make-up work.
pub const DETOUR_LEN: usize = 4;

/// One cut-mod: where to splice, and the fragment that runs there.
#[derive(Debug, Clone)]
pub struct Cutmod {
    /// File offset of the detour (`cut_bra fragment`, [`DETOUR_LEN`] bytes).
    pub splice_file_offset: u32,
    /// The subtitle / graphics ops to run at this point.
    pub cues: Vec<CutOp>,
    /// The original script bytes displaced at the splice, reproduced verbatim.
    /// At least [`DETOUR_LEN`] bytes — the whole original op(s) the 4-byte detour
    /// overlaps (e.g. a 6-byte `cut_zeroFill`), not just the 4 it overwrites.
    pub makeup: Vec<u8>,
    /// Script address to `cut_bra` back to (= splice runtime addr + makeup len).
    pub return_addr: u16,
}

/// Assemble a cut-mod's fragment bytes: the cues, then the displaced original
/// bytes (make-up), then a `cut_bra` back to `return_addr`.
pub fn fragment_bytes(m: &Cutmod) -> Vec<u8> {
    let mut out = Vec::new();
    for op in &m.cues {
        out.extend(op.encode());
    }
    out.extend_from_slice(&m.makeup);
    out.extend(CutOp::Bra(m.return_addr).encode());
    out
}

/// Emit the two patches for a cut-mod: the 4-byte detour (`cut_bra fragment`) at
/// the splice site, and the fragment bytes at `fragment_file_offset` (whose
/// script address is `fragment_addr`).
pub fn build_cutmod(m: &Cutmod, fragment_addr: u16, fragment_file_offset: u32) -> [BinaryPatch; 2] {
    let detour = CutOp::Bra(fragment_addr).encode();
    debug_assert_eq!(detour.len(), DETOUR_LEN);
    [
        BinaryPatch::new("cutmod-detour", m.splice_file_offset, detour),
        BinaryPatch::new("cutmod-fragment", fragment_file_offset, fragment_bytes(m)),
    ]
}

#[cfg(test)]
#[path = "subtitle_cutmod_tests.rs"]
mod tests;
