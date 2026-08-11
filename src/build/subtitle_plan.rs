//! Full 82-frame subtitle cue plan transcribed from the reference cutscene
//! choreography into typed [`CutOp`] values.
//!
//! The plan is deliberately separate from the bytecode mechanism.  It owns the
//! scene timing, graphics-repair DMAs, splice coordinates, and fragment-space
//! placement, while `subtitle_cutmod` owns encoding.

use anyhow::{Result, bail};

use super::asm_patch::BinaryPatch;
use super::subtitle_cutmod::{CutOp, Cutmod, build_cutmod, fragment_bytes};
use super::subtitle_support::ReferenceSupportLayout;
use super::title_overlay::TitleOverlayScript;

const BANK0_FREE_END: u32 = 0x2000;
const BANK8_FREE_START: u32 = 0x11CB4;
const BANK8_FREE_END: u32 = 0x12000;
const TITLE_REVEAL_RAYS_MAIN_FILE_OFFSET: u32 = 0x11199;
const PREBOSS_PATTERN_LIMIT_FILE_OFFSET: u32 = 0x11456;
const PREBOSS_OVERLAY_MAX_FILE_OFFSET: u32 = 0x0E6B5;
const PREBOSS_OVERLAY_STATE1_FILE_OFFSET: u32 = 0x0E826;
const PREBOSS_OVERLAY_STATE2_FILE_OFFSET: u32 = 0x0E987;
const PREBOSS_OVERLAY_STATE3_FILE_OFFSET: u32 = 0x0EAF0;
const SPRITE_LAYOUT_ENTRY_BYTES: usize = 8;

// The reference patch removes 18 entries from the middle of each list, then
// compacts the retained entries. These are zero-based indices in the JP record.
const PREBOSS_OVERLAY_STATE1_RETAINED: [usize; 26] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 24, 40, 41, 42, 43,
];
const PREBOSS_OVERLAY_STATE23_RETAINED: [usize; 27] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 25, 41, 42, 43,
    44,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FragmentSpace {
    Bank0Slot2,
    Bank8Slot3,
}

#[derive(Debug, Clone)]
struct PlannedCutmod {
    name: &'static str,
    space: FragmentSpace,
    cutmod: Cutmod,
}

#[derive(Debug)]
pub struct FullCutmodBuild {
    pub patches: Vec<BinaryPatch>,
    pub bank0_fragment_bytes: usize,
    pub bank8_fragment_bytes: usize,
    pub cutmod_count: usize,
}

fn check(ops: &mut Vec<CutOp>, addr: u16) {
    ops.push(CutOp::CheckButtons(addr));
}

fn load_show(ops: &mut Vec<CutOp>, frame: u8) {
    ops.push(CutOp::LoadSubs(frame));
    ops.push(CutOp::ShowSubs);
}

fn clear_one(ops: &mut Vec<CutOp>) {
    ops.push(CutOp::ClearSubs);
    ops.push(CutOp::Wait1FrameStd);
}

fn progressive(
    ops: &mut Vec<CutOp>,
    src: u32,
    dst: u16,
    size: u16,
    repeats: usize,
    button_check: bool,
) {
    ops.push(CutOp::InitProgAcToVram { src, dst, size });
    for _ in 0..repeats {
        if button_check {
            check(ops, 0x7310);
        }
        ops.push(CutOp::DoProgAcToVram);
        ops.push(CutOp::Wait1FrameStd);
    }
}

fn plan(
    name: &'static str,
    space: FragmentSpace,
    splice: u32,
    cues: Vec<CutOp>,
    makeup: Vec<u8>,
    return_addr: u16,
) -> PlannedCutmod {
    PlannedCutmod {
        name,
        space,
        cutmod: Cutmod {
            splice_file_offset: splice,
            cues,
            makeup,
            return_addr,
        },
    }
}

fn intro_plans(out: &mut Vec<PlannedCutmod>) {
    use CutOp::*;

    out.push(plan(
        "intro-00-start",
        FragmentSpace::Bank8Slot3,
        0x111F6,
        vec![
            SetUpScene(0),
            LoadSubs(0),
            SetSatAddr(0x7700),
            SpritesOn,
            ShowSubsDelayed(22),
        ],
        ZeroFill {
            addr: 0x2BC5,
            size: 0x0200,
        }
        .encode(),
        0x71FC,
    ));

    out.push(plan(
        "intro-00-02",
        FragmentSpace::Bank8Slot3,
        0x11206,
        vec![
            WaitStd(299),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(1),
            ShowSubs,
            WaitStd(405),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(2),
            ShowSubs,
            WaitStd(193),
            ClearSubsDelayed(10),
            Wait1FrameStd,
        ],
        vec![],
        0x720B,
    ));

    let mut ops = vec![Wait1FrameStd];
    check(&mut ops, 0x7310);
    load_show(&mut ops, 3);
    ops.extend([
        SetSatAddr(0x0800),
        SpritesOn,
        WaitStd(249),
        ClearSubs,
        Wait1FrameStd,
    ]);
    check(&mut ops, 0x7310);
    ops.push(SpritesOff);
    ops.push(AcToVram {
        src: 0x143001,
        dst: 0x6200,
        size: 0x0C00,
    });
    ops.push(WaitStd(44));
    load_show(&mut ops, 4);
    check(&mut ops, 0x7310);
    ops.extend([
        SetSatAddr(0x1600),
        SpritesOn,
        WaitStd(88),
        ClearSubs,
        SpritesOff,
    ]);
    progressive(&mut ops, 0x146C01, 0x0800, 0x0800, 10, true);
    check(&mut ops, 0x7310);
    load_show(&mut ops, 5);
    check(&mut ops, 0x7310);
    ops.extend([
        SetSatAddr(0x1700),
        SpritesOn,
        WaitStd(188),
        ClearSubs,
        Wait1FrameStd,
        SpritesOff,
    ]);
    check(&mut ops, 0x7310);
    ops.push(AcToVram {
        src: 0x14A001,
        dst: 0x2200,
        size: 0x0C00,
    });
    ops.push(Wait1FrameStd);
    check(&mut ops, 0x7310);
    ops.push(AcToVram {
        src: 0x148A01,
        dst: 0x1700,
        size: 0x0200,
    });
    ops.push(Wait1FrameStd);
    check(&mut ops, 0x7310);
    ops.push(WaitStd(45));
    progressive(&mut ops, 0x14BC01, 0x3000, 0x0800, 2, true);
    progressive(&mut ops, 0x14E401, 0x4400, 0x0800, 2, true);
    load_show(&mut ops, 6);
    check(&mut ops, 0x7310);
    ops.extend([
        SetSatAddr(0x3800),
        SpritesOn,
        WaitStd(153),
        ClearSubs,
        Wait1FrameStd,
        SpritesOff,
    ]);
    progressive(&mut ops, 0x14C401, 0x3400, 0x0800, 4, true);
    progressive(&mut ops, 0x14EC01, 0x4800, 0x0800, 4, true);
    load_show(&mut ops, 7);
    check(&mut ops, 0x7310);
    ops.extend([
        SetSatAddr(0x4F00),
        SpritesOn,
        WaitStd(200),
        ClearSubs,
        Wait1FrameStd,
        SpritesOff,
    ]);
    progressive(&mut ops, 0x14EC01, 0x4800, 0x0800, 4, true);
    ops.push(WaitStd(97));
    progressive(&mut ops, 0x150C01, 0x5800, 0x0800, 10, false);
    load_show(&mut ops, 8);
    check(&mut ops, 0x7310);
    ops.extend([
        SetSatAddr(0x6700),
        SpritesOn,
        WaitStd(218),
        ClearSubs,
        Wait1FrameStd,
        SpritesOff,
    ]);
    progressive(&mut ops, 0x153C01, 0x7000, 0x0800, 2, true);
    ops.push(WaitStd(65));
    load_show(&mut ops, 9);
    ops.extend([SetSatAddr(0x0800), SpritesOn, WaitStd(77)]);
    check(&mut ops, 0x7310);
    ops.push(AcToVram {
        src: 0x155E01,
        dst: 0x1000,
        size: 0x2000,
    });
    ops.extend([RawWord(0x0318), WaitStd(150), ClearSubs, WaitStd(80)]);
    load_show(&mut ops, 10);
    ops.extend([WaitStd(230), ClearSubs]);
    check(&mut ops, 0x7310);
    out.push(plan(
        "intro-03-10",
        FragmentSpace::Bank0Slot2,
        0x11253,
        ops,
        vec![],
        0x726E,
    ));

    let fade = [0x08, 0xFF, 0xFF, 0xFF, 0xFF, 0x01];
    let mut ops = vec![LoadSubs(11), ShowSubs, Wait1FrameStd];
    check(&mut ops, 0x7310);
    ops.extend([
        FadeIn(fade),
        WaitStd(7),
        ClearSubs,
        Wait1FrameStd,
        LoadSubs(12),
        ShowSubs,
        WaitStd(75),
        ClearSubs,
        Wait1FrameStd,
        LoadSubs(13),
        ShowSubs,
        WaitStd(50),
        ClearSubs,
        Wait1FrameStd,
    ]);
    check(&mut ops, 0x7310);
    out.push(plan(
        "intro-11-13",
        FragmentSpace::Bank0Slot2,
        0x112AC,
        ops,
        vec![],
        0x72B9,
    ));

    let mut ops = vec![WaitStd(0)];
    check(&mut ops, 0x7310);
    ops.extend([LoadSubs(14), ShowSubs, ClearSubsDelayed(45)]);
    check(&mut ops, 0x7310);
    ops.extend([
        FadeIn(fade),
        WaitStd(25),
        LoadSubs(15),
        ShowSubs,
        WaitStd(127),
        ClearSubs,
        Wait1FrameStd,
        WaitStd(351),
    ]);
    check(&mut ops, 0x7310);
    out.push(plan(
        "intro-14-15",
        FragmentSpace::Bank0Slot2,
        0x112F5,
        ops,
        vec![],
        0x7302,
    ));
}

fn preboss_plans(out: &mut Vec<PlannedCutmod>, a: &ReferenceSupportLayout) {
    use CutOp::*;

    // The reference timing source defined frames 00/12/15 but never loaded
    // them.  Fill those three holes inside already budgeted waits so the KR
    // build actually covers all 56 authored preboss frames.
    let mut ops = vec![
        SetUpScene(1),
        LoadSubs(0),
        ShowSubs,
        WaitStd(276),
        ClearSubs,
    ];
    check(&mut ops, 0x790C);
    load_show(&mut ops, 1);
    ops.extend([SetSatAddr(0x0800), SpritesOn, WaitStd(307)]);
    clear_one(&mut ops);
    load_show(&mut ops, 2);
    ops.push(WaitStd(374));
    clear_one(&mut ops);
    load_show(&mut ops, 3);
    ops.extend([WaitStd(242), ClearSubs, WaitStd(59)]);
    out.push(plan(
        "preboss-01-03",
        FragmentSpace::Bank8Slot3,
        0x113A2,
        ops,
        vec![],
        0x73A7,
    ));

    out.push(plan(
        "preboss-04-06",
        FragmentSpace::Bank8Slot3,
        0x113EC,
        vec![
            WaitStd(30),
            RawWord(0x040B),
            WaitStd(35),
            LoadSubs(4),
            ShowSubs,
            WaitStd(58),
            ClearSubs,
            Wait1FrameStd,
            ShowSubs,
            WaitStd(50),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(5),
            ShowSubs,
            WaitStd(92),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(6),
            ShowSubs,
            WaitStd(61),
            ClearSubsDelayed(6),
        ],
        vec![],
        0x73F8,
    ));

    out.push(plan(
        "preboss-support-0",
        FragmentSpace::Bank8Slot3,
        0x11418,
        vec![
            AcToVram {
                src: 0x014001,
                dst: 0x5000,
                size: 0x6000,
            },
            AcToVram {
                src: a.preboss_patch0_grp.offset,
                dst: 0x7A00,
                size: a.preboss_patch0_grp.size,
            },
        ],
        vec![],
        0x7421,
    ));

    out.push(plan(
        "preboss-07-09",
        FragmentSpace::Bank8Slot3,
        0x1143C,
        vec![
            LoadSubs(7),
            ShowSubs,
            WaitStd(134),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(8),
            ShowSubs,
            WaitStd(95),
            ClearSubs,
            WaitStd(37),
            LoadSubs(9),
            ShowSubs,
            WaitStd(2),
        ],
        vec![],
        0x7441,
    ));
    out.push(plan(
        "preboss-09-tail",
        FragmentSpace::Bank8Slot3,
        0x11480,
        vec![WaitStd(106), ClearSubs, WaitStd(179)],
        vec![],
        0x7485,
    ));

    out.push(plan(
        "preboss-support-1",
        FragmentSpace::Bank8Slot3,
        0x11491,
        vec![
            AcToVram {
                src: a.preboss_patch1_map.offset,
                dst: 0x0000,
                size: a.preboss_patch1_map.size,
            },
            AcToVram {
                src: 0x00C001,
                dst: 0x1000,
                size: 0x8000,
            },
            AcToVram {
                src: 0x026601,
                dst: 0x5000,
                size: 0x6000,
            },
            AcToVram {
                src: a.preboss_patch1_grp.offset,
                dst: 0x7A80,
                size: a.preboss_patch1_grp.size,
            },
        ],
        vec![],
        0x74AC,
    ));

    out.push(plan(
        "preboss-10",
        FragmentSpace::Bank8Slot3,
        0x114D0,
        vec![
            WaitStd(5),
            LoadSubs(10),
            ShowSubs,
            WaitStd(60),
            ClearSubs,
            WaitStd(40),
        ],
        vec![],
        0x74D5,
    ));
    out.push(plan(
        "preboss-11",
        FragmentSpace::Bank8Slot3,
        0x11519,
        vec![
            LoadSubs(11),
            ShowSubs,
            WaitStd(359),
            ClearSubs,
            Wait1FrameStd,
        ],
        vec![],
        0x751E,
    ));
    out.push(plan(
        "preboss-13-14",
        FragmentSpace::Bank8Slot3,
        0x11562,
        vec![
            LoadSubs(12),
            ShowSubs,
            WaitStd(125),
            ClearSubs,
            LoadSubs(13),
            ShowSubs,
            WaitStd(254),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(14),
            ShowSubs,
            WaitStd(256),
            ClearSubs,
            LoadSubs(15),
            ShowSubs,
            WaitStd(144),
            ClearSubs,
        ],
        vec![],
        0x7567,
    ));

    let mut ops = vec![WaitStd(115)];
    load_show(&mut ops, 16);
    ops.extend([WaitStd(94), ClearSubs, Wait1FrameStd]);
    load_show(&mut ops, 17);
    ops.extend([WaitStd(75), ClearSubs, WaitStd(78)]);
    load_show(&mut ops, 18);
    ops.extend([WaitStd(47), ClearSubs, Wait1FrameStd]);
    check(&mut ops, 0x790C);
    out.push(plan(
        "preboss-16-18",
        FragmentSpace::Bank8Slot3,
        0x115B3,
        ops,
        vec![],
        0x75B8,
    ));

    out.push(plan(
        "preboss-19",
        FragmentSpace::Bank8Slot3,
        0x1160D,
        vec![LoadSubs(19), ShowSubs, WaitStd(59), ClearSubsDelayed(7)],
        vec![],
        0x7612,
    ));
    out.push(plan(
        "preboss-20",
        FragmentSpace::Bank8Slot3,
        0x11656,
        vec![
            WaitStd(20),
            LoadSubs(20),
            ShowSubs,
            WaitStd(279),
            ClearSubs,
            Wait1FrameStd,
        ],
        vec![],
        0x765B,
    ));
    out.push(plan(
        "preboss-21",
        FragmentSpace::Bank8Slot3,
        0x1169F,
        vec![LoadSubs(21), ShowSubs, WaitStd(120), ClearSubsDelayed(7)],
        vec![],
        0x76A4,
    ));

    let schedule = [
        (22, 42, 72, 26),
        (23, 0, 297, 60),
        (24, 0, 483, 57),
        (25, 0, 282, 0),
        (26, 0, 168, 165),
        (27, 0, 374, 53),
        (28, 0, 76, 37),
        (29, 0, 162, 38),
        (30, 0, 337, 0),
    ];
    let mut ops = Vec::new();
    for (frame, before, visible, after) in schedule {
        if before != 0 {
            ops.push(WaitStd(before));
        }
        load_show(&mut ops, frame);
        ops.push(WaitStd(visible));
        if frame == 30 {
            ops.push(ClearSubsDelayed(7));
        } else {
            ops.push(ClearSubs);
            if frame == 25 {
                ops.push(Wait1FrameStd);
            } else if after != 0 {
                ops.push(WaitStd(after));
            }
        }
    }
    out.push(plan(
        "preboss-22-30",
        FragmentSpace::Bank8Slot3,
        0x116E8,
        ops,
        vec![],
        0x76ED,
    ));

    out.push(plan(
        "preboss-31-32-start",
        FragmentSpace::Bank8Slot3,
        0x11731,
        vec![
            LoadSubs(31),
            ShowSubs,
            WaitStd(89),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(32),
            ShowSubsDelayed(12),
        ],
        vec![],
        0x7736,
    ));
    out.push(plan(
        "preboss-32-33",
        FragmentSpace::Bank8Slot3,
        0x1177A,
        vec![
            WaitStd(58),
            ClearSubs,
            WaitStd(20),
            LoadSubs(33),
            ShowSubs,
            WaitStd(252),
            ClearSubs,
            Wait1FrameStd,
        ],
        vec![],
        0x777F,
    ));

    let schedule = [
        (34, 24, 83, 106, false),
        (35, 0, 50, 28, false),
        (36, 0, 249, 0, true),
        (37, 0, 266, 39, false),
        (38, 0, 49, 32, false),
        (39, 0, 277, 26, false),
    ];
    let mut ops = Vec::new();
    for (frame, before, visible, after, one) in schedule {
        if before != 0 {
            ops.push(WaitStd(before));
        }
        load_show(&mut ops, frame);
        ops.push(WaitStd(visible));
        ops.push(ClearSubs);
        if one {
            ops.push(Wait1FrameStd);
        } else if after != 0 {
            ops.push(WaitStd(after));
        }
    }
    out.push(plan(
        "preboss-34-39",
        FragmentSpace::Bank0Slot2,
        0x117C3,
        ops,
        vec![],
        0x77C8,
    ));

    out.push(plan(
        "preboss-40-41",
        FragmentSpace::Bank0Slot2,
        0x1180C,
        vec![
            LoadSubs(40),
            ShowSubs,
            WaitStd(201),
            ClearSubs,
            WaitStd(35),
            LoadSubs(41),
            ShowSubs,
            WaitStd(318),
            ClearSubs,
            Wait1FrameStd,
        ],
        vec![],
        0x7811,
    ));

    out.push(plan(
        "preboss-42-support-2",
        FragmentSpace::Bank0Slot2,
        0x11831,
        vec![
            LoadSubs(42),
            ShowSubsDelayed(6),
            AcToVram {
                src: 0x092801,
                dst: 0x1000,
                size: 0xA000,
            },
            AcToVram {
                src: a.preboss_patch2_map.offset,
                dst: 0x0000,
                size: a.preboss_patch2_map.size,
            },
            AcToVram {
                src: a.preboss_patch2_grp.offset,
                dst: 0x7800,
                size: a.preboss_patch2_grp.size,
            },
        ],
        vec![],
        0x783A,
    ));
    out.push(plan(
        "preboss-support-3",
        FragmentSpace::Bank0Slot2,
        0x118CC,
        vec![
            AcToVram {
                src: 0x092801,
                dst: 0x1000,
                size: 0xA000,
            },
            AcToVram {
                src: a.preboss_patch3_map.offset,
                dst: 0x0000,
                size: a.preboss_patch3_map.size,
            },
            AcToVram {
                src: a.preboss_patch3_grp.offset,
                dst: 0x1000,
                size: a.preboss_patch3_grp.size,
            },
        ],
        vec![],
        0x78D5,
    ));

    out.push(plan(
        "preboss-43-45",
        FragmentSpace::Bank0Slot2,
        0x1185E,
        vec![
            WaitStd(91),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(43),
            ShowSubs,
            WaitStd(119),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(44),
            ShowSubs,
            WaitStd(165),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(45),
            ShowSubs,
            WaitStd(193),
            ClearSubs,
            Wait1FrameStd,
        ],
        vec![],
        0x7863,
    ));
    out.push(plan(
        "preboss-46-48",
        FragmentSpace::Bank0Slot2,
        0x118A7,
        vec![
            WaitStd(113),
            LoadSubs(46),
            ShowSubs,
            WaitStd(265),
            ClearSubs,
            WaitStd(38),
            LoadSubs(47),
            ShowSubs,
            WaitStd(547),
            ClearSubs,
            WaitStd(64),
            LoadSubs(48),
            ShowSubs,
            WaitStd(262),
            ClearSubs,
            Wait1FrameStd,
        ],
        vec![],
        0x78AC,
    ));

    let schedule = [
        (49, 15, 121, 56, false),
        (50, 0, 232, 0, true),
        (51, 0, 220, 58, false),
        (52, 0, 101, 45, false),
        (53, 0, 132, 54, false),
        (54, 0, 139, 67, false),
        (55, 0, 296, 143, false),
    ];
    let mut ops = Vec::new();
    for (frame, before, visible, after, one) in schedule {
        if before != 0 {
            ops.push(WaitStd(before));
        }
        load_show(&mut ops, frame);
        ops.push(WaitStd(visible));
        ops.push(ClearSubs);
        if one {
            ops.push(Wait1FrameStd);
        } else if after != 0 {
            ops.push(WaitStd(after));
        }
    }
    out.push(plan(
        "preboss-49-55",
        FragmentSpace::Bank0Slot2,
        0x118F9,
        ops,
        vec![],
        0x78FE,
    ));
}

fn ending_plans(out: &mut Vec<PlannedCutmod>, a: &ReferenceSupportLayout) {
    use CutOp::*;

    out.push(plan(
        "ending-00-01",
        FragmentSpace::Bank0Slot2,
        0x119D4,
        vec![
            SetUpScene(2),
            WaitStd(5),
            LoadSubs(0),
            ShowSubs,
            WaitStd(82),
            ClearSubs,
            WaitStd(15),
            LoadSubs(1),
            ShowSubs,
            WaitStd(77),
            ClearSubs,
            Wait1FrameStd,
        ],
        vec![],
        0x79D9,
    ));

    out.push(plan(
        "ending-support-0",
        FragmentSpace::Bank0Slot2,
        0x119F9,
        vec![
            AcToVram {
                src: 0x02B001,
                dst: 0x5000,
                size: 0x6000,
            },
            AcToVram {
                src: a.ending_patch0_map.offset,
                dst: 0x0000,
                size: a.ending_patch0_map.size,
            },
            AcToVram {
                src: a.ending_patch0_grp.offset,
                dst: 0x4400,
                size: a.ending_patch0_grp.size,
            },
        ],
        vec![],
        0x7A02,
    ));

    out.push(plan(
        "ending-02-05",
        FragmentSpace::Bank0Slot2,
        0x11A1D,
        vec![
            WaitStd(140),
            LoadSubs(2),
            ShowSubs,
            WaitStd(325),
            ClearSubs,
            WaitStd(55),
            LoadSubs(3),
            ShowSubs,
            WaitStd(287),
            ClearSubs,
            WaitStd(70),
            LoadSubs(4),
            ShowSubs,
            WaitStd(87),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(5),
            ShowSubs,
            WaitStd(168),
            ClearSubs,
            Wait1FrameStd,
        ],
        vec![],
        0x7A22,
    ));
    out.push(plan(
        "ending-06-08",
        FragmentSpace::Bank0Slot2,
        0x11A6C,
        vec![
            LoadSubs(6),
            ShowSubs,
            WaitStd(99),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(7),
            ShowSubs,
            WaitStd(63),
            ClearSubs,
            Wait1FrameStd,
            LoadSubs(8),
            ShowSubs,
            WaitStd(72),
            ClearSubs,
            WaitStd(4),
        ],
        vec![],
        0x7A71,
    ));
    out.push(plan(
        "ending-09",
        FragmentSpace::Bank8Slot3,
        0x11ABF,
        vec![
            WaitStd(30),
            LoadSubs(9),
            ShowSubs,
            WaitStd(150),
            ClearSubs,
            WaitStd(150),
        ],
        vec![],
        0x7AC4,
    ));
}

fn title_overlay_plans(out: &mut Vec<PlannedCutmod>, overlay: TitleOverlayScript) {
    for (name, splice, return_addr) in [
        ("title-overlay-main", 0x1116A, 0x7173),
        ("title-overlay-attract", 0x1099C, 0x69A5),
    ] {
        out.push(plan(
            name,
            FragmentSpace::Bank8Slot3,
            splice,
            vec![
                CutOp::AcToVram {
                    src: 0x016001,
                    dst: 0x4000,
                    size: 0x1800,
                },
                CutOp::AcToVram {
                    src: overlay.source_offset,
                    dst: 0x5000,
                    size: overlay.pattern_bytes,
                },
            ],
            vec![],
            return_addr,
        ));
    }
}

/// The JP first-play title starts a four-sprite ray effect below the logo. Its
/// narrow vertical patterns belong to the original logo composition and read
/// as corrupt pixels beneath the wider Korean plaque. Replace the start task
/// with its same-size cleanup task; the later original cleanup remains a safe
/// idempotent fallback.
fn title_reveal_ray_cleanup_patch() -> BinaryPatch {
    BinaryPatch::replace(
        "title-overlay-stop-original-rays",
        TITLE_REVEAL_RAYS_MAIN_FILE_OFFSET,
        CutOp::TitleRevealRaysStart.encode(),
        CutOp::TitleRevealRaysStop.encode(),
    )
}

fn plans(
    a: &ReferenceSupportLayout,
    title_overlay: Option<TitleOverlayScript>,
) -> Vec<PlannedCutmod> {
    let mut out = Vec::new();
    if let Some(overlay) = title_overlay {
        title_overlay_plans(&mut out, overlay);
    }
    intro_plans(&mut out);
    preboss_plans(&mut out, a);
    ending_plans(&mut out, a);
    out
}

fn logical_address(space: FragmentSpace, file_offset: u32) -> Result<u16> {
    let value = match space {
        FragmentSpace::Bank0Slot2 => 0x4000u32 + file_offset,
        FragmentSpace::Bank8Slot3 => 0x6000u32 + (file_offset - 0x10000),
    };
    u16::try_from(value).map_err(Into::into)
}

fn compact_sprite_layout_patch(
    intro_base: &[u8],
    label: &'static str,
    file_offset: u32,
    expected_count: usize,
    retained: &[usize],
) -> Result<BinaryPatch> {
    let start = file_offset as usize;
    let record_len = 1 + expected_count * SPRITE_LAYOUT_ENTRY_BYTES;
    let end = start
        .checked_add(record_len)
        .filter(|end| *end <= intro_base.len())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "{label}: sprite-layout record at {file_offset:#x} exceeds intro base ({} bytes)",
                intro_base.len()
            )
        })?;
    let original = &intro_base[start..end];
    if original[0] as usize != expected_count {
        bail!(
            "{label}: expected {expected_count} JP sprite entries at {file_offset:#x}, found {}",
            original[0]
        );
    }
    if retained.len() > u8::MAX as usize {
        bail!(
            "{label}: {} retained sprite entries exceed u8",
            retained.len()
        );
    }

    let mut seen = vec![false; expected_count];
    let mut replacement = Vec::with_capacity(record_len);
    replacement.push(retained.len() as u8);
    for &index in retained {
        if index >= expected_count {
            bail!("{label}: retained sprite index {index} is outside 0..{expected_count}");
        }
        if seen[index] {
            bail!("{label}: retained sprite index {index} is duplicated");
        }
        seen[index] = true;
        let entry_start = 1 + index * SPRITE_LAYOUT_ENTRY_BYTES;
        replacement
            .extend_from_slice(&original[entry_start..entry_start + SPRITE_LAYOUT_ENTRY_BYTES]);
    }

    // WLA-DX overwrites only the compacted prefix. Preserve the now-unread tail
    // so the Rust output is byte-identical to that in-place section rewrite.
    replacement.extend_from_slice(&original[replacement.len()..]);
    debug_assert_eq!(replacement.len(), record_len);

    Ok(BinaryPatch::replace(
        label,
        file_offset,
        original.to_vec(),
        replacement,
    ))
}

fn preboss_sprite_overlay_patches(intro_base: &[u8]) -> Result<Vec<BinaryPatch>> {
    Ok(vec![
        BinaryPatch::replace(
            "preboss-pattern-limit",
            PREBOSS_PATTERN_LIMIT_FILE_OFFSET,
            vec![0x00, 0x20],
            vec![0x00, 0x10],
        ),
        BinaryPatch::replace(
            "preboss-overlay-max",
            PREBOSS_OVERLAY_MAX_FILE_OFFSET,
            vec![0xA9, 0x2D],
            vec![0xA9, 0x1B],
        ),
        compact_sprite_layout_patch(
            intro_base,
            "preboss-overlay-state1",
            PREBOSS_OVERLAY_STATE1_FILE_OFFSET,
            44,
            &PREBOSS_OVERLAY_STATE1_RETAINED,
        )?,
        compact_sprite_layout_patch(
            intro_base,
            "preboss-overlay-state2",
            PREBOSS_OVERLAY_STATE2_FILE_OFFSET,
            45,
            &PREBOSS_OVERLAY_STATE23_RETAINED,
        )?,
        compact_sprite_layout_patch(
            intro_base,
            "preboss-overlay-state3",
            PREBOSS_OVERLAY_STATE3_FILE_OFFSET,
            45,
            &PREBOSS_OVERLAY_STATE23_RETAINED,
        )?,
    ])
}

/// Assemble every caption cut-mod and the few direct data edits needed by the
/// preboss sprite-overlay workaround. `bank0_fragment_start` is the end of the
/// resident driver block, so the allocator cannot overlap it.
pub fn build_full_cutmods(
    bank0_fragment_start: u32,
    assets: &ReferenceSupportLayout,
    title_overlay: Option<TitleOverlayScript>,
    intro_base: &[u8],
) -> Result<FullCutmodBuild> {
    let plans = plans(assets, title_overlay);
    let mut bank0 = bank0_fragment_start;
    let mut bank8 = BANK8_FREE_START;
    let mut patches = Vec::new();

    for p in &plans {
        let len = fragment_bytes(&p.cutmod).len() as u32;
        let cursor = match p.space {
            FragmentSpace::Bank0Slot2 => &mut bank0,
            FragmentSpace::Bank8Slot3 => &mut bank8,
        };
        let limit = match p.space {
            FragmentSpace::Bank0Slot2 => BANK0_FREE_END,
            FragmentSpace::Bank8Slot3 => BANK8_FREE_END,
        };
        if *cursor + len > limit {
            bail!(
                "{} fragment ({} bytes) overflows {:?} at {:#x} (limit {limit:#x})",
                p.name,
                len,
                p.space,
                *cursor
            );
        }
        let logical = logical_address(p.space, *cursor)?;
        let [mut detour, mut fragment] = build_cutmod(&p.cutmod, logical, *cursor);
        detour.label = format!("cutmod:{}:detour", p.name);
        fragment.label = format!("cutmod:{}:fragment", p.name);
        patches.extend([detour, fragment]);
        *cursor += len;
    }

    if title_overlay.is_some() {
        patches.push(title_reveal_ray_cleanup_patch());
    }

    patches.extend(preboss_sprite_overlay_patches(intro_base)?);

    Ok(FullCutmodBuild {
        patches,
        bank0_fragment_bytes: (bank0 - bank0_fragment_start) as usize,
        bank8_fragment_bytes: (bank8 - BANK8_FREE_START) as usize,
        cutmod_count: plans.len(),
    })
}

/// Assemble only the two title-overlay load detours. This keeps graphics-only
/// builds coherent even when cutscene captions are explicitly disabled.
pub fn build_title_overlay_cutmods(title_overlay: TitleOverlayScript) -> Result<FullCutmodBuild> {
    let mut plans = Vec::new();
    title_overlay_plans(&mut plans, title_overlay);
    let mut bank8 = BANK8_FREE_START;
    let mut patches = Vec::new();
    for p in &plans {
        let len = fragment_bytes(&p.cutmod).len() as u32;
        if bank8 + len > BANK8_FREE_END {
            bail!(
                "{} fragment ({} bytes) overflows bank8 at {bank8:#x} (limit {BANK8_FREE_END:#x})",
                p.name,
                len
            );
        }
        let logical = logical_address(FragmentSpace::Bank8Slot3, bank8)?;
        let [mut detour, mut fragment] = build_cutmod(&p.cutmod, logical, bank8);
        detour.label = format!("cutmod:{}:detour", p.name);
        fragment.label = format!("cutmod:{}:fragment", p.name);
        patches.extend([detour, fragment]);
        bank8 += len;
    }
    patches.push(title_reveal_ray_cleanup_patch());
    Ok(FullCutmodBuild {
        patches,
        bank0_fragment_bytes: 0,
        bank8_fragment_bytes: (bank8 - BANK8_FREE_START) as usize,
        cutmod_count: plans.len(),
    })
}

#[cfg(test)]
#[path = "subtitle_plan_tests.rs"]
mod tests;
