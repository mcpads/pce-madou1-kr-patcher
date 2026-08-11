use super::*;
use crate::pce::recursive::disassemble as recursive_disasm;
use crate::pce::xref::build as build_xrefs;

fn build_graph(bytes: &[u8], base_pc: u16, entries: &[u16]) -> (CallGraph, RecursiveResult) {
    let r = recursive_disasm(bytes, base_pc, entries.iter().copied());
    let db = build_xrefs(&r.instructions);
    let g = build(&r, &db);
    (g, r)
}

#[test]
fn entry_only_no_callees() {
    // E000 RTS — single instruction, treated as a function via entry_points.
    let bytes = [0x60u8];
    let (g, _r) = build_graph(&bytes, 0xE000, &[0xE000]);
    assert_eq!(g.functions.len(), 1);
    let f = &g.functions[&0xE000];
    assert!(f.body.contains(&0xE000));
    assert_eq!(f.body.len(), 1);
    assert!(f.callees.is_empty());
    assert!(f.callers.is_empty());
    assert!(f.leaf);
    assert!(!f.recursive);
    assert!(g.orphan_blocks.is_empty());
}

#[test]
fn linear_call_chain() {
    // A($E000) → B($E010) → C($E020). All RTS at end.
    // E000  20 10 E0   JSR $E010
    // E003  60         RTS
    // E010  20 20 E0   JSR $E020
    // E013  60         RTS
    // E020  60         RTS
    let mut bytes = vec![0u8; 0x40];
    bytes[0x00] = 0x20;
    bytes[0x01] = 0x10;
    bytes[0x02] = 0xE0;
    bytes[0x03] = 0x60;
    bytes[0x10] = 0x20;
    bytes[0x11] = 0x20;
    bytes[0x12] = 0xE0;
    bytes[0x13] = 0x60;
    bytes[0x20] = 0x60;
    let (g, _r) = build_graph(&bytes, 0xE000, &[0xE000]);
    assert_eq!(g.functions.len(), 3);

    let a = &g.functions[&0xE000];
    let b = &g.functions[&0xE010];
    let c = &g.functions[&0xE020];

    assert_eq!(a.callees, [0xE010].iter().copied().collect());
    assert_eq!(b.callees, [0xE020].iter().copied().collect());
    assert!(c.callees.is_empty());

    assert!(a.callers.is_empty());
    assert_eq!(b.callers, [0xE000].iter().copied().collect());
    assert_eq!(c.callers, [0xE010].iter().copied().collect());

    assert!(c.leaf);
    assert!(!a.leaf);
    assert!(!a.recursive);
    assert!(!b.recursive);
    assert!(!c.recursive);
}

#[test]
fn self_recursion() {
    // E000  20 00 E0   JSR $E000   (calls self)
    // E003  60         RTS
    let bytes = [0x20, 0x00, 0xE0, 0x60];
    let (g, _r) = build_graph(&bytes, 0xE000, &[0xE000]);
    assert_eq!(g.functions.len(), 1);
    let f = &g.functions[&0xE000];
    assert!(f.recursive);
    assert!(!f.leaf);
    assert_eq!(f.callees, [0xE000].iter().copied().collect());
    assert_eq!(f.callers, [0xE000].iter().copied().collect());
}

#[test]
fn mutual_recursion() {
    // A($E000) calls B($E010), B calls A. Both should be recursive=true.
    // E000  20 10 E0  JSR $E010
    // E003  60        RTS
    // E010  20 00 E0  JSR $E000
    // E013  60        RTS
    let mut bytes = vec![0u8; 0x20];
    bytes[0x00] = 0x20;
    bytes[0x01] = 0x10;
    bytes[0x02] = 0xE0;
    bytes[0x03] = 0x60;
    bytes[0x10] = 0x20;
    bytes[0x11] = 0x00;
    bytes[0x12] = 0xE0;
    bytes[0x13] = 0x60;
    let (g, _r) = build_graph(&bytes, 0xE000, &[0xE000]);
    assert_eq!(g.functions.len(), 2);
    assert!(g.functions[&0xE000].recursive);
    assert!(g.functions[&0xE010].recursive);
}

#[test]
fn multiple_callers() {
    // Two callers ($E000, $E010) calling target ($E020).
    // E000  20 20 E0  JSR $E020
    // E003  60        RTS
    // E010  20 20 E0  JSR $E020
    // E013  60        RTS
    // E020  60        RTS
    let mut bytes = vec![0u8; 0x30];
    bytes[0x00] = 0x20;
    bytes[0x01] = 0x20;
    bytes[0x02] = 0xE0;
    bytes[0x03] = 0x60;
    bytes[0x10] = 0x20;
    bytes[0x11] = 0x20;
    bytes[0x12] = 0xE0;
    bytes[0x13] = 0x60;
    bytes[0x20] = 0x60;
    let (g, _r) = build_graph(&bytes, 0xE000, &[0xE000, 0xE010]);
    assert_eq!(g.functions.len(), 3);
    let target = &g.functions[&0xE020];
    let mut callers: Vec<u16> = target.callers.iter().copied().collect();
    callers.sort();
    assert_eq!(callers, vec![0xE000, 0xE010]);
}

#[test]
fn orphan_blocks() {
    // Two user-supplied entries that don't call anything: every
    // decoded PC ends up in some function body, no orphans.
    // E000 EA 60        NOP, RTS
    // E010 EA 60        NOP, RTS  (separate entry)
    let mut bytes = vec![0u8; 0x20];
    bytes[0x00] = 0xEA;
    bytes[0x01] = 0x60;
    bytes[0x10] = 0xEA;
    bytes[0x11] = 0x60;
    let (g, _r) = build_graph(&bytes, 0xE000, &[0xE000, 0xE010]);
    assert_eq!(g.functions.len(), 2);
    assert!(g.orphan_blocks.is_empty());

    // No-op JMP chain stays in one body — still no orphans.
    // E000 4C 03 E0  JMP $E003
    // E003 60        RTS
    // E004 60        RTS  (separate entry)
    let bytes2 = [0x4C, 0x03, 0xE0, 0x60, 0x60];
    let (g2, _r2) = build_graph(&bytes2, 0xE000, &[0xE000, 0xE004]);
    assert!(g2.functions.contains_key(&0xE000));
    assert!(g2.functions.contains_key(&0xE004));
    assert!(g2.orphan_blocks.is_empty());

    // Real orphan scenario: entry $E000 calls $E010, but $E010 is
    // sequentially followed by data we decoded thanks to the JSR
    // fall-through path. The callee body at $E010..$E011 is owned by
    // that function (auto-discovered as a Call target). No orphans
    // are expected here either, but the assertion verifies that the
    // PCs *reachable through Call edges* still get a home.
    //
    // E000 20 10 E0  JSR $E010
    // E003 60        RTS
    // E010 60        RTS
    let bytes3 = vec![
        0x20, 0x10, 0xE0, // E000 JSR $E010
        0x60, // E003 RTS
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x60, // E010 RTS
    ];
    let (g3, _r3) = build_graph(&bytes3, 0xE000, &[0xE000]);
    assert_eq!(g3.functions.len(), 2);
    assert!(g3.functions.contains_key(&0xE000));
    assert!(g3.functions.contains_key(&0xE010));
    assert!(g3.orphan_blocks.is_empty());
}

#[test]
fn dot_output_format_smoke() {
    // A($E000) calls B($E010); both leaves modulo A.
    let mut bytes = vec![0u8; 0x20];
    bytes[0x00] = 0x20;
    bytes[0x01] = 0x10;
    bytes[0x02] = 0xE0;
    bytes[0x03] = 0x60;
    bytes[0x10] = 0x60;
    let (g, r) = build_graph(&bytes, 0xE000, &[0xE000]);
    let dot = render_dot(&g, &r.instructions, None);
    assert!(dot.starts_with("digraph callgraph {"));
    assert!(dot.contains("\"E000\" -> \"E010\";"));
    assert!(dot.contains("\"E000\" ["));
    assert!(dot.contains("\"E010\" ["));
    assert!(dot.trim_end().ends_with("}"));
    // Quotes balance check: even count of double quotes.
    assert_eq!(dot.matches('"').count() % 2, 0);
}

#[test]
fn bfs_depth_limit() {
    // Chain A → B → C → D.
    // E000 JSR $E010 / RTS
    // E010 JSR $E020 / RTS
    // E020 JSR $E030 / RTS
    // E030 RTS
    let mut bytes = vec![0u8; 0x40];
    for (off, target) in [(0x00u16, 0xE010u16), (0x10, 0xE020), (0x20, 0xE030)] {
        bytes[off as usize] = 0x20;
        bytes[off as usize + 1] = (target & 0xFF) as u8;
        bytes[off as usize + 2] = (target >> 8) as u8;
        bytes[off as usize + 3] = 0x60;
    }
    bytes[0x30] = 0x60;
    let (g, _r) = build_graph(&bytes, 0xE000, &[0xE000]);
    assert_eq!(g.functions.len(), 4);

    let only_root = g.reachable_from(0xE000, Some(0));
    assert_eq!(only_root, [0xE000].iter().copied().collect());

    let one_hop = g.reachable_from(0xE000, Some(1));
    let want: BTreeSet<u16> = [0xE000, 0xE010].iter().copied().collect();
    assert_eq!(one_hop, want);

    let two_hops = g.reachable_from(0xE000, Some(2));
    let want: BTreeSet<u16> = [0xE000, 0xE010, 0xE020].iter().copied().collect();
    assert_eq!(two_hops, want);

    let unbounded = g.reachable_from(0xE000, None);
    assert_eq!(unbounded.len(), 4);
}

#[test]
fn shared_block_belongs_to_multiple_bodies() {
    // Two entries that both jump into the same tail block.
    // E000 JMP $E010
    // E008 JMP $E010    (separate entry point — same tail)
    // E010 EA           NOP
    // E011 60           RTS
    let mut bytes = vec![0u8; 0x20];
    bytes[0x00] = 0x4C;
    bytes[0x01] = 0x10;
    bytes[0x02] = 0xE0;
    bytes[0x08] = 0x4C;
    bytes[0x09] = 0x10;
    bytes[0x0A] = 0xE0;
    bytes[0x10] = 0xEA;
    bytes[0x11] = 0x60;
    let (g, _r) = build_graph(&bytes, 0xE000, &[0xE000, 0xE008]);
    assert_eq!(g.functions.len(), 2);
    let a = &g.functions[&0xE000];
    let b = &g.functions[&0xE008];
    // Tail at $E010/$E011 should appear in both bodies.
    assert!(a.body.contains(&0xE010));
    assert!(a.body.contains(&0xE011));
    assert!(b.body.contains(&0xE010));
    assert!(b.body.contains(&0xE011));
}

#[test]
fn render_text_includes_required_lines() {
    let bytes = [0x60u8];
    let (g, r) = build_graph(&bytes, 0xE000, &[0xE000]);
    let txt = render_text(&g, &r.instructions, None);
    assert!(txt.contains("Function $E000"));
    assert!(txt.contains("body: 1 instructions covering 1 bytes"));
    assert!(txt.contains("callees: ()"));
    assert!(txt.contains("leaf=true"));
    assert!(txt.contains("recursive=false"));
}

#[test]
fn included_filter_subgraph() {
    // A → B → C; render text/dot for {A, B} only.
    let mut bytes = vec![0u8; 0x40];
    bytes[0x00] = 0x20;
    bytes[0x01] = 0x10;
    bytes[0x02] = 0xE0;
    bytes[0x03] = 0x60;
    bytes[0x10] = 0x20;
    bytes[0x11] = 0x20;
    bytes[0x12] = 0xE0;
    bytes[0x13] = 0x60;
    bytes[0x20] = 0x60;
    let (g, r) = build_graph(&bytes, 0xE000, &[0xE000]);
    let included: BTreeSet<u16> = [0xE000, 0xE010].iter().copied().collect();
    let dot = render_dot(&g, &r.instructions, Some(&included));
    // C should not appear as a node nor as an edge endpoint.
    assert!(!dot.contains("\"E020\""));
    // The B → C edge is suppressed because C is filtered out.
    assert!(dot.contains("\"E000\" -> \"E010\";"));
    assert!(!dot.contains("-> \"E020\""));

    let txt = render_text(&g, &r.instructions, Some(&included));
    assert!(txt.contains("Function $E000"));
    assert!(txt.contains("Function $E010"));
    assert!(!txt.contains("Function $E020"));
}
