//! Function-level call graph derived from a recursive sweep + xref index.
//!
//! A *function* is the set of instructions reachable from an entry point
//! while staying within "intra-procedural" control flow — i.e. branches
//! and conditional branches are followed, but [`FlowKind::Call`] edges
//! are treated as opaque (they hand control to a different function and
//! return).
//!
//! Function entries are discovered as:
//! - the recursive sweep's user-supplied entry points
//!   ([`RecursiveResult::entry_points`]), and
//! - any address that appears as the target of a [`XRefKind::Call`].
//!
//! After bodies are traced, callee/caller edges are wired from outgoing
//! [`FlowKind::Call`] flows and the graph is searched for cycles using a
//! Tarjan-style iterative SCC pass. A function is marked `recursive` if
//! it directly calls itself, or if it lives in an SCC of size > 1.
//!
//! The same instruction can belong to multiple functions when control
//! flow into a tail-shared block crosses function boundaries — that's
//! intentional, recorded as-is, and used by the renderer to surface
//! "shared body" blocks.
//!
//! Output: text summary or Graphviz DOT digraph; both can be filtered to
//! a subgraph rooted at one function with an optional BFS depth bound.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::instruction::{FlowKind, Instruction};
use super::recursive::RecursiveResult;
use super::xref::{XRefDb, XRefKind};

/// One function in the call graph.
#[derive(Debug, Clone)]
pub struct Function {
    /// Entry PC that other code calls.
    pub entry: u16,
    /// All instruction PCs that belong to this function's body
    /// (control-flow-reachable from `entry`, not crossing `Call` edges).
    pub body: BTreeSet<u16>,
    /// Entry PCs of functions called from this body.
    pub callees: BTreeSet<u16>,
    /// Entry PCs of functions that call this one.
    pub callers: BTreeSet<u16>,
    /// `true` when `callees` is empty.
    pub leaf: bool,
    /// `true` when this function calls itself directly, or it is part of
    /// a multi-node strongly-connected component in the call graph.
    pub recursive: bool,
}

/// Whole-program call graph.
#[derive(Debug, Default, Clone)]
pub struct CallGraph {
    /// Functions keyed by entry PC.
    pub functions: BTreeMap<u16, Function>,
    /// PCs that the recursive sweep decoded but that are not part of
    /// any function body (e.g. entry points that were not also call
    /// targets and lead nowhere, or detached interrupt vectors).
    pub orphan_blocks: BTreeSet<u16>,
}

/// Build a call graph from the recursive sweep + cross-reference index.
pub fn build(result: &RecursiveResult, db: &XRefDb) -> CallGraph {
    // 1. Collect function entries: every Call target that we actually
    //    decoded, plus user-supplied entry points that exist in the
    //    decoded set.
    let mut entries: BTreeSet<u16> = BTreeSet::new();
    for &target in db.code_targets() {
        let is_call_target = db.xrefs_to(target).iter().any(|x| x.kind == XRefKind::Call);
        if is_call_target && result.instructions.contains_key(&target) {
            entries.insert(target);
        }
    }
    for &ep in &result.entry_points {
        if result.instructions.contains_key(&ep) {
            entries.insert(ep);
        }
    }

    // 2. Trace each function body via intra-procedural BFS.
    let mut functions: BTreeMap<u16, Function> = BTreeMap::new();
    for &entry in &entries {
        let body = trace_body(entry, &result.instructions);
        let callees = collect_callees(&body, &result.instructions, &entries);
        let f = Function {
            entry,
            body,
            callees,
            callers: BTreeSet::new(),
            leaf: false,
            recursive: false,
        };
        functions.insert(entry, f);
    }

    // 3. Wire caller edges + leaf flag.
    let edges: Vec<(u16, u16)> = functions
        .iter()
        .flat_map(|(&caller, f)| f.callees.iter().map(move |&callee| (caller, callee)))
        .collect();
    for (caller, callee) in &edges {
        if let Some(target) = functions.get_mut(callee) {
            target.callers.insert(*caller);
        }
    }
    for f in functions.values_mut() {
        f.leaf = f.callees.is_empty();
    }

    // 4. Cycle / SCC detection. Direct self-loops are also marked here.
    let recursive_set = recursive_functions(&functions);
    for entry in recursive_set {
        if let Some(f) = functions.get_mut(&entry) {
            f.recursive = true;
        }
    }

    // 5. Orphans: decoded PCs that no function body covers.
    let mut covered: BTreeSet<u16> = BTreeSet::new();
    for f in functions.values() {
        covered.extend(f.body.iter().copied());
    }
    let orphan_blocks: BTreeSet<u16> = result
        .instructions
        .keys()
        .copied()
        .filter(|pc| !covered.contains(pc))
        .collect();

    CallGraph {
        functions,
        orphan_blocks,
    }
}

/// Trace the intra-procedural body reachable from `entry`. Stops at
/// `Return` / `IndirectJump`; treats `Call` as opaque (does not follow
/// into the callee), but continues at the fall-through PC.
fn trace_body(entry: u16, instructions: &BTreeMap<u16, Instruction>) -> BTreeSet<u16> {
    let mut body = BTreeSet::new();
    let mut queue: VecDeque<u16> = VecDeque::new();
    queue.push_back(entry);

    while let Some(pc) = queue.pop_front() {
        if !body.insert(pc) {
            continue;
        }
        let Some(inst) = instructions.get(&pc) else {
            // Reached an external/undecoded address: stop this path,
            // but keep the PC out of the body (no instruction means
            // nothing to record).
            body.remove(&pc);
            continue;
        };
        let next = pc.wrapping_add(inst.length as u16);
        match inst.flow {
            FlowKind::Sequential => queue.push_back(next),
            FlowKind::Branch { target } => queue.push_back(target),
            FlowKind::BranchConditional { target } => {
                queue.push_back(target);
                queue.push_back(next);
            }
            FlowKind::Call { .. } => {
                // Don't follow into callee — but continue at fall-through.
                queue.push_back(next);
            }
            FlowKind::IndirectJump | FlowKind::Return => {
                // End of this path.
            }
            FlowKind::SoftwareInterrupt => {
                // Match recursive sweep: assume BRK returns.
                queue.push_back(next);
            }
        }
    }
    body
}

/// Collect distinct callee entries from `body`. A call to an address
/// that isn't a known function entry is silently dropped (e.g. when the
/// target is external / undecoded).
fn collect_callees(
    body: &BTreeSet<u16>,
    instructions: &BTreeMap<u16, Instruction>,
    entries: &BTreeSet<u16>,
) -> BTreeSet<u16> {
    let mut out = BTreeSet::new();
    for &pc in body {
        if let Some(inst) = instructions.get(&pc)
            && let FlowKind::Call { target } = inst.flow
            && entries.contains(&target)
        {
            out.insert(target);
        }
    }
    out
}

/// Return the set of function entries that are part of any cycle in
/// the call graph: direct self-recursion, or a non-trivial SCC.
///
/// Iterative Tarjan SCC over the function-level graph (small N — one
/// node per discovered function; safe to run without depth concerns).
fn recursive_functions(functions: &BTreeMap<u16, Function>) -> BTreeSet<u16> {
    // Index nodes 0..N for compact arrays.
    let nodes: Vec<u16> = functions.keys().copied().collect();
    let index_of: BTreeMap<u16, usize> = nodes.iter().enumerate().map(|(i, &pc)| (pc, i)).collect();
    let n = nodes.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, &pc) in nodes.iter().enumerate() {
        let f = &functions[&pc];
        for &callee in &f.callees {
            if let Some(&j) = index_of.get(&callee) {
                adj[i].push(j);
            }
        }
    }

    // Tarjan state.
    let mut index = 0i32;
    let mut indices: Vec<i32> = vec![-1; n];
    let mut lowlinks: Vec<i32> = vec![0; n];
    let mut on_stack: Vec<bool> = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut sccs: Vec<Vec<usize>> = Vec::new();

    for start in 0..n {
        if indices[start] != -1 {
            continue;
        }
        let mut work: Vec<Step> = vec![Step::Enter(start)];
        while let Some(step) = work.pop() {
            match step {
                Step::Enter(v) => {
                    indices[v] = index;
                    lowlinks[v] = index;
                    index += 1;
                    stack.push(v);
                    on_stack[v] = true;
                    work.push(Step::Finish(v));
                    work.push(Step::Edge {
                        node: v,
                        edge_idx: 0,
                    });
                }
                Step::Edge {
                    node: v,
                    edge_idx: i,
                } => {
                    if i < adj[v].len() {
                        let w = adj[v][i];
                        // Schedule the next edge after we resolve this one.
                        work.push(Step::Edge {
                            node: v,
                            edge_idx: i + 1,
                        });
                        if indices[w] == -1 {
                            // Recurse into w; on its Finish, propagate
                            // its lowlink back to v.
                            work.push(Step::PostChild {
                                parent: v,
                                child: w,
                            });
                            work.push(Step::Enter(w));
                        } else if on_stack[w] {
                            lowlinks[v] = lowlinks[v].min(indices[w]);
                        }
                    }
                }
                Step::PostChild { parent, child } => {
                    lowlinks[parent] = lowlinks[parent].min(lowlinks[child]);
                }
                Step::Finish(v) => {
                    if lowlinks[v] == indices[v] {
                        let mut comp: Vec<usize> = Vec::new();
                        loop {
                            let w = stack.pop().expect("stack non-empty in SCC root");
                            on_stack[w] = false;
                            comp.push(w);
                            if w == v {
                                break;
                            }
                        }
                        sccs.push(comp);
                    }
                }
            }
        }
    }

    // Mark nodes in non-trivial SCCs, plus self-loops.
    let mut recursive: BTreeSet<u16> = BTreeSet::new();
    for comp in &sccs {
        if comp.len() > 1 {
            for &i in comp {
                recursive.insert(nodes[i]);
            }
        } else {
            let i = comp[0];
            if adj[i].contains(&i) {
                recursive.insert(nodes[i]);
            }
        }
    }
    recursive
}

/// Iterative Tarjan SCC frame. Edge frames are reused per outgoing
/// edge slot so we can resume after a child DFS returns.
enum Step {
    Enter(usize),
    Finish(usize),
    Edge { node: usize, edge_idx: usize },
    PostChild { parent: usize, child: usize },
}

impl CallGraph {
    /// Functions reachable from `root` via callee edges, optionally
    /// limited by BFS depth (`Some(0)` = root only, `Some(1)` = root +
    /// direct callees, `None` = unbounded). Always includes `root`
    /// itself when present.
    pub fn reachable_from(&self, root: u16, max_depth: Option<usize>) -> BTreeSet<u16> {
        let mut out = BTreeSet::new();
        if !self.functions.contains_key(&root) {
            return out;
        }
        let mut queue: VecDeque<(u16, usize)> = VecDeque::new();
        queue.push_back((root, 0));
        while let Some((pc, depth)) = queue.pop_front() {
            if !out.insert(pc) {
                continue;
            }
            if let Some(limit) = max_depth
                && depth >= limit
            {
                continue;
            }
            if let Some(f) = self.functions.get(&pc) {
                for &callee in &f.callees {
                    queue.push_back((callee, depth + 1));
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Output formatting
// ---------------------------------------------------------------------------

/// Render a text summary of the call graph (or a subgraph filtered by
/// `included` entries — `None` means "everything").
pub fn render_text(
    graph: &CallGraph,
    instructions: &BTreeMap<u16, Instruction>,
    included: Option<&BTreeSet<u16>>,
) -> String {
    use std::fmt::Write;
    let mut out = String::new();

    let entries: Vec<u16> = graph
        .functions
        .keys()
        .copied()
        .filter(|pc| included.is_none_or(|s| s.contains(pc)))
        .collect();

    let _ = writeln!(out, "; callgraph: {} function(s)", entries.len());
    for entry in &entries {
        let f = &graph.functions[entry];
        let body_bytes: u32 = f
            .body
            .iter()
            .map(|pc| instructions.get(pc).map(|i| i.length as u32).unwrap_or(0))
            .sum();
        let _ = writeln!(
            out,
            "Function ${:04X} (callers: {}, callees: {})",
            entry,
            f.callers.len(),
            f.callees.len()
        );
        let _ = writeln!(
            out,
            "  body: {} instructions covering {} bytes",
            f.body.len(),
            body_bytes
        );
        if f.callees.is_empty() {
            let _ = writeln!(out, "  callees: ()");
        } else {
            let list = f
                .callees
                .iter()
                .map(|pc| format!("${pc:04X}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "  callees: {list}");
        }
        if !f.callers.is_empty() {
            let list = f
                .callers
                .iter()
                .map(|pc| format!("${pc:04X}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "  callers: {list}");
        }
        let _ = writeln!(out, "  -> leaf={}, recursive={}", f.leaf, f.recursive);
    }

    if !graph.orphan_blocks.is_empty() && included.is_none() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "; orphan_blocks: {} PC(s) not in any function body",
            graph.orphan_blocks.len()
        );
        for pc in &graph.orphan_blocks {
            let _ = writeln!(out, ";   ${pc:04X}");
        }
    }
    out
}

/// Render Graphviz DOT for the call graph (or filtered subgraph).
pub fn render_dot(
    graph: &CallGraph,
    instructions: &BTreeMap<u16, Instruction>,
    included: Option<&BTreeSet<u16>>,
) -> String {
    use std::fmt::Write;
    let mut out = String::new();

    let _ = writeln!(out, "digraph callgraph {{");
    let _ = writeln!(out, "  rankdir=LR;");
    let _ = writeln!(out, "  node [fontname=\"monospace\"];");

    let entries: Vec<u16> = graph
        .functions
        .keys()
        .copied()
        .filter(|pc| included.is_none_or(|s| s.contains(pc)))
        .collect();

    // Emit nodes first so attributes apply even to leaf-only nodes.
    for entry in &entries {
        let f = &graph.functions[entry];
        let ops = f.body.len();
        let mut attrs: Vec<String> = Vec::new();
        attrs.push(format!("label=\"{entry:04X} ({ops} ops)\""));
        if f.recursive {
            attrs.push("style=filled".to_string());
            attrs.push("fillcolor=\"#ffd0d0\"".to_string());
        } else if f.leaf {
            attrs.push("shape=box".to_string());
        }
        // Touch instructions to keep the parameter referenced (also lets
        // us flag truncated bodies in the future without a signature
        // change).
        let _ = instructions.get(entry);
        let _ = writeln!(out, "  \"{:04X}\" [{}];", entry, attrs.join(", "));
    }

    // Edges.
    for entry in &entries {
        let f = &graph.functions[entry];
        for callee in &f.callees {
            if included.is_none_or(|s| s.contains(callee)) {
                let _ = writeln!(out, "  \"{entry:04X}\" -> \"{callee:04X}\";");
            }
        }
    }

    let _ = writeln!(out, "}}");
    out
}

#[cfg(test)]
#[path = "callgraph_tests.rs"]
mod tests;
