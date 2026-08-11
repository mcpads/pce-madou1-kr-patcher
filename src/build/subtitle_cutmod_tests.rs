use super::*;

#[test]
fn new_ops_encode_task_low_token_high() {
    // (bank<<8)|task, little-endian → task byte first, then $FF token / bank 8.
    assert_eq!(CutOp::ShowSubs.encode(), vec![0x00, 0xFF]);
    assert_eq!(CutOp::ClearSubs.encode(), vec![0x01, 0xFF]);
    assert_eq!(CutOp::SetUpScene(0).encode(), vec![0x02, 0xFF, 0x00]);
    assert_eq!(CutOp::LoadSubs(0x05).encode(), vec![0x03, 0xFF, 0x05]);
    assert_eq!(CutOp::ShowSubsDelayed(22).encode(), vec![0x06, 0xFF, 22]);
    assert_eq!(CutOp::ClearSubsDelayed(10).encode(), vec![0x08, 0xFF, 10]);
    assert_eq!(CutOp::WaitStd(299).encode(), vec![0x0A, 0xFF, 0x2B, 0x01]); // 299 = $012B
    assert_eq!(CutOp::Wait1FrameStd.encode(), vec![0x0B, 0xFF]);
}

#[test]
fn jp_ops_reuse_bank8() {
    assert_eq!(CutOp::Bra(0x720B).encode(), vec![0x1C, 0x08, 0x0B, 0x72]);
    assert_eq!(
        CutOp::SetSatAddr(0x7700).encode(),
        vec![0x26, 0x08, 0x00, 0x77]
    );
    assert_eq!(CutOp::SpritesOn.encode(), vec![0x23, 0x08]);
    assert_eq!(
        CutOp::ZeroFill {
            addr: 0x2BC5,
            size: 0x0200
        }
        .encode(),
        vec![0x18, 0x08, 0xC5, 0x2B, 0x00, 0x02]
    );
}

#[test]
fn graphics_repair_ops_encode() {
    assert_eq!(CutOp::SpritesOff.encode(), vec![0x22, 0x08]);
    assert_eq!(CutOp::SpritesOn.encode(), vec![0x23, 0x08]);
    assert_eq!(
        CutOp::CheckButtons(0x7310).encode(),
        vec![0x0D, 0x08, 0x10, 0x73]
    );
    assert_eq!(
        CutOp::SetTimerAndWait {
            frames: 900,
            task_bank: 0x08,
        }
        .encode(),
        vec![0x0B, 0x08, 0x84, 0x03, 0x08]
    ); // 900=$0384
    assert_eq!(
        CutOp::FadeIn([0x08, 0xFF, 0xFF, 0xFF, 0xFF, 0x01]).encode(),
        vec![0x0F, 0x08, 0x08, 0xFF, 0xFF, 0xFF, 0xFF, 0x01]
    );
    assert_eq!(CutOp::DoProgAcToVram.encode(), vec![0x05, 0xFF]);
    assert_eq!(CutOp::RawWord(0x040B).encode(), vec![0x0B, 0x04]);
    assert_eq!(CutOp::TitleRevealRaysStart.encode(), vec![0x0E, 0x04]);
    assert_eq!(CutOp::TitleRevealRaysStop.encode(), vec![0x0F, 0x04]);
    // AC->VRAM: op + 24-bit src (lo,mid,hi) + dst + size, all little-endian.
    assert_eq!(
        CutOp::AcToVram {
            src: 0x143001,
            dst: 0x6200,
            size: 0x0C00
        }
        .encode(),
        vec![0x05, 0x08, 0x01, 0x30, 0x14, 0x00, 0x62, 0x00, 0x0C]
    );
    assert_eq!(
        CutOp::InitProgAcToVram {
            src: 0x146C01,
            dst: 0x0800,
            size: 0x0800
        }
        .encode(),
        vec![0x04, 0xFF, 0x01, 0x6C, 0x14, 0x00, 0x08, 0x00, 0x08]
    );
}

#[test]
fn intro_splice0_reproduces_the_reference_fragment() {
    // Intro cut-mod 0 (reference intro.s cutmod_00_0 @ script $71F6, file 0x111F6):
    // setUpScene 0 / loadSubs 0 / setSatAddr $7700 / spritesOn / showSubsDelayed 22,
    // then reproduce the displaced original `cut_zeroFill $2BC5 $0200` (6 bytes,
    // verified in the JP base) and bra back to $71F6+6 = $71FC.
    let m = Cutmod {
        splice_file_offset: 0x111F6,
        cues: vec![
            CutOp::SetUpScene(0),
            CutOp::LoadSubs(0),
            CutOp::SetSatAddr(0x7700),
            CutOp::SpritesOn,
            CutOp::ShowSubsDelayed(22),
        ],
        makeup: CutOp::ZeroFill {
            addr: 0x2BC5,
            size: 0x0200,
        }
        .encode(),
        return_addr: 0x71FC,
    };
    // Displaced original matches the bytes dumped from intro_21.bin @ 0x111F6.
    assert_eq!(m.makeup, vec![0x18, 0x08, 0xC5, 0x2B, 0x00, 0x02]);

    let frag = fragment_bytes(&m);
    let mut expect = Vec::new();
    for op in &m.cues {
        expect.extend(op.encode());
    }
    expect.extend_from_slice(&[0x18, 0x08, 0xC5, 0x2B, 0x00, 0x02]); // make-up
    expect.extend(CutOp::Bra(0x71FC).encode());
    assert_eq!(frag, expect);
    assert_eq!(&frag[..3], &[0x02, 0xFF, 0x00]); // starts with cut_setUpScene 0
    assert_eq!(&frag[frag.len() - 4..], &[0x1C, 0x08, 0xFC, 0x71]); // ends bra $71FC

    let [detour, _] = build_cutmod(&m, 0x7CB4, 0x11CB4);
    assert_eq!(detour.file_offset, 0x111F6);
    assert_eq!(detour.bytes, vec![0x1C, 0x08, 0xB4, 0x7C]); // cut_bra $7CB4
}

#[test]
fn detour_is_four_bytes_of_cut_bra() {
    // A detour overwrites exactly DETOUR_LEN bytes with `cut_bra fragment`.
    let detour = CutOp::Bra(0x1CB4).encode();
    assert_eq!(detour.len(), DETOUR_LEN);
    assert_eq!(detour, vec![0x1C, 0x08, 0xB4, 0x1C]);
}

#[test]
fn fragment_runs_cues_then_makeup_then_returns() {
    // Model the intro line-00 fragment: setUpScene/loadSubs/showSubsDelayed,
    // the displaced `cut_setSatAddr $7700 / cut_spritesOn` as make-up, then bra.
    let m = Cutmod {
        splice_file_offset: 0x111F6, // bank 8 org $11F6
        cues: vec![
            CutOp::SetUpScene(0),
            CutOp::LoadSubs(0),
            CutOp::ShowSubsDelayed(22),
        ],
        makeup: vec![0x26, 0x08, 0x00, 0x77], // cut_setSatAddr $7700 (displaced original)
        return_addr: 0x71FC,
    };
    let frag = fragment_bytes(&m);
    let mut expect = Vec::new();
    expect.extend(CutOp::SetUpScene(0).encode());
    expect.extend(CutOp::LoadSubs(0).encode());
    expect.extend(CutOp::ShowSubsDelayed(22).encode());
    expect.extend_from_slice(&[0x26, 0x08, 0x00, 0x77]);
    expect.extend(CutOp::Bra(0x71FC).encode());
    assert_eq!(frag, expect);
    // Ends in a bra back to the original script.
    assert_eq!(&frag[frag.len() - 4..], &[0x1C, 0x08, 0xFC, 0x71]);
}

#[test]
fn build_cutmod_emits_detour_and_fragment() {
    let m = Cutmod {
        splice_file_offset: 0x111F6,
        cues: vec![CutOp::ShowSubs],
        makeup: vec![0x00, 0x00, 0x00, 0x00],
        return_addr: 0x71FC,
    };
    let [detour, fragment] = build_cutmod(&m, 0x1CB4, 0x11CB4);
    // Detour: at the splice, `cut_bra fragment`.
    assert_eq!(detour.file_offset, 0x111F6);
    assert_eq!(detour.bytes, vec![0x1C, 0x08, 0xB4, 0x1C]);
    // Fragment: at its file offset, the cues + make-up + return bra.
    assert_eq!(fragment.file_offset, 0x11CB4);
    assert_eq!(fragment.bytes, fragment_bytes(&m));
}
