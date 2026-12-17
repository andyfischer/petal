//! Levels 3 to 7 over compiled programs: IR equality, the forward dataflow
//! walk from what the session wrote, state, emit sites and natives.
//!
//! # The walk
//!
//! It is the walk `petal graph --direction forward` makes
//! ([`Program::trace_dependents`]): value edges, the may-edges of `var`
//! cells (a declaration reaches its writes and reads, a write reaches every
//! read) and of user-method dispatch. That walk stays inside the graph's
//! edges, which end at function boundaries; an edit's reach does not, so
//! these edges are added here:
//!
//! - **argument → parameter**: a call whose callee resolves statically (a
//!   closure reached through copies, captures and write-once cells) passes
//!   argument `i` to the callee's parameter `i`;
//! - **captured value → capture**: a closure made over a value carries it
//!   into the body;
//! - **state write → state read**: what is written into a `state` slot
//!   (its initializer, an assignment) reaches every read of the slot;
//! - **out of a block**: a phi carry-out reaches the phi it rebinds, and
//!   a block's last term reaches the term that owns the block (an `if`
//!   used as a value, a `state`'s initializer);
//! - **control**: a reached branch, match or loop reaches everything that
//!   runs under it, since what runs there may differ;
//! - **body → closure**: a reached term inside a function means the function
//!   may behave differently, so the closure (and through it every call) is
//!   reached. Conservative: a function whose only change is an emit still
//!   marks its calls.
//!
//! A call whose callee does not resolve is reached like any other term but
//! its callee's body is not: that is a `dynamic_dispatch` caveat. Crossing
//! a cell into a read is a `var_cell` caveat (the walk over-approximates
//! there, it does not under-approximate — every write reaches every read).
//!
//! The walk runs on both sides: on the session's program from the regions
//! the session wrote, and on the base's from the regions it replaced, so a
//! removed declaration still reaches what used to read it. Results are
//! joined by ids that survive edits elsewhere in a file (`path::decl`,
//! `path::decl::callee#n`), never by term ids or line numbers.
//!
//! The declaration-level answer is then closed over the static classifier's
//! dependency sets ([`crate::static_classify::StaticDecl::depends_on`]): a
//! declaration whose value can depend on one the walk reached is reached.
//! Emit sites stay at the walk's precision; a declaration only the
//! dependency sets reach is a `static_only` caveat.

use crate::cold_sort::ColdSort;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::native_fn::{InputClasses, NativeEffects, NativeFnTable};
use crate::program::{BlockId, FunctionId, Program, TermId, TermOp, base_fn_name};
use crate::program_analysis::CellIndex;
use crate::provenance::CallSite;
use crate::source_diff::TopConstruct;
use crate::source_map::FileId;
use crate::static_classify::Deps;

use super::programs::{self, Compiled};
use super::text::{ChangedFile, Region, construct_decl, decl_at};
use super::{
    Caveat, Ctx, EffectsImpact, Footprint, ImpactReport, Level, NativeUse, ProgramImpact, Reach,
    StateImpact, StateRename, StateTransfer, Unchanged, VisibleImpact, module_of,
};

// ---------------------------------------------------------------------------
// One side of one program
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Data,
    Cell,
    Param,
    Capture,
    State,
}

/// A call term in a project file, named so the name survives edits around
/// it.
#[derive(Debug, Clone)]
pub(crate) struct CallInfo {
    /// `path::decl::callee#n`: the `n`th call of `callee` inside `decl`.
    pub id: String,
    /// `path:line callee`.
    pub label: String,
}

/// One compiled program, indexed for the walk.
pub(crate) struct Side<'p> {
    p: &'p Program,
    natives: &'p NativeFnTable,
    /// The project's files in this program, by file id: their path relative
    /// to the project root.
    files: HashMap<FileId, String>,
    cons: HashMap<FileId, Vec<TopConstruct>>,
    phantom: HashMap<(BlockId, String), TermId>,
    body_fn: HashMap<BlockId, FunctionId>,
    closures: HashMap<FunctionId, Vec<TermId>>,
    index: CellIndex,
    users: HashMap<TermId, Vec<(TermId, Edge)>>,
    /// State key -> its `StateInit` term.
    state_inits: HashMap<u64, TermId>,
    pub calls: HashMap<TermId, CallInfo>,
    /// The call terms that emit (see [`Side::is_emit_site`]).
    pub emit_sites: Vec<TermId>,
    analysis: crate::static_classify::StaticAnalysis,
}

impl<'p> Side<'p> {
    /// Index `p`, compiled from `entry`.
    pub fn new(ctx: &Ctx, p: &'p Program, natives: &'p NativeFnTable, entry: &Path) -> Side<'p> {
        let mut files = HashMap::new();
        let mut cons = HashMap::new();
        for i in 0..p.source_map.files.len().max(1) {
            let Some(abs) = programs::file_origin(p, i, entry) else { continue };
            if !ctx.in_project(&abs) {
                continue;
            }
            let fid = FileId(i as u16);
            files.insert(fid, ctx.rel(&abs));
            let source = p.source_map.files.get(i).map(|f| f.source.as_str()).unwrap_or(&p.source);
            if let Ok(list) = crate::source_diff::top_level_constructs(source, fid) {
                cons.insert(fid, list);
            }
        }

        let mut listed: HashSet<TermId> = HashSet::new();
        for b in &p.blocks {
            listed.extend(b.terms.iter().copied());
        }
        let mut phantom = HashMap::new();
        for t in &p.terms {
            if !listed.contains(&t.id)
                && let Some(name) = &t.name
            {
                phantom.entry((t.block_id, name.clone())).or_insert(t.id);
            }
        }
        let body_fn: HashMap<BlockId, FunctionId> = p.functions.iter().map(|f| (f.body_block, f.id)).collect();
        let mut closures: HashMap<FunctionId, Vec<TermId>> = HashMap::new();
        for t in &p.terms {
            if let TermOp::MakeClosure(f) = t.op {
                closures.entry(f).or_default().push(t.id);
            }
        }
        let index = p.cell_index();
        let analysis = crate::static_classify::analyze(p, natives);

        let mut side = Side {
            p,
            natives,
            files,
            cons,
            phantom,
            body_fn,
            closures,
            index,
            users: HashMap::new(),
            state_inits: p
                .terms
                .iter()
                .filter(|t| matches!(t.op, TermOp::StateInit) && !t.is_memo)
                .filter_map(|t| t.state_key.map(|k| (k.0, t.id)))
                .collect(),
            calls: HashMap::new(),
            emit_sites: Vec::new(),
            analysis,
        };
        side.users = side.build_users();
        side.index_calls();
        side
    }

    fn module(&self, fid: FileId) -> Option<&str> {
        self.files.get(&fid).map(|r| module_of(r))
    }

    /// The declaration a term is written in, when it is in a project file.
    pub fn decl_of(&self, t: TermId) -> Option<String> {
        let span = self.p.source_map.get(t)?;
        let module = self.module(span.file)?;
        let list = self.cons.get(&span.file).map(Vec::as_slice).unwrap_or(&[]);
        Some(decl_at(module, list, span.start.offset))
    }

    /// The declarations a reached term changes: the one it is written in,
    /// and for an access to a `state` slot or a `var` cell, the one that
    /// declares the slot (`ground_y = …` written in a function changes
    /// `state ground_y`).
    pub fn decls_touched(&self, t: TermId) -> Vec<String> {
        let mut out: Vec<String> = self.decl_of(t).into_iter().collect();
        let term = self.p.get_term(t);
        let owner = match term.op {
            TermOp::StateRead | TermOp::StateWrite => term.state_key.and_then(|k| self.state_inits.get(&k.0).copied()),
            TermOp::CellRead | TermOp::CellWrite => self.index.decl_for_site(t),
            _ => None,
        };
        if let Some(d) = owner.and_then(|o| self.decl_of(o))
            && !out.contains(&d)
        {
            out.push(d);
        }
        out
    }

    /// `path:line` of a term in a project file.
    fn at(&self, t: TermId) -> Option<String> {
        let span = self.p.source_map.get(t)?;
        let rel = self.files.get(&span.file)?;
        Some(format!("{rel}:{}", span.start.line))
    }

    fn in_project(&self, t: TermId) -> bool {
        self.p.source_map.get(t).is_some_and(|s| self.files.contains_key(&s.file))
    }

    /// The function a term's block belongs to, innermost.
    fn fn_of(&self, t: TermId) -> Option<FunctionId> {
        let mut b = self.p.get_term(t).block_id;
        for _ in 0..10_000 {
            if let Some(&f) = self.body_fn.get(&b) {
                return Some(f);
            }
            let parent = self.p.get_block(b).parent_term_id?;
            b = self.p.get_term(parent).block_id;
        }
        None
    }

    /// `path::name` of a function; `<lib>::name` outside the project.
    fn fn_name(&self, f: FunctionId) -> String {
        let def = &self.p.functions[f.0 as usize];
        let name = def.name.as_deref().map(base_fn_name).unwrap_or("<lambda>");
        let name = name.rsplit("::").next().unwrap_or(name);
        match def.span.and_then(|s| self.module(s.file).map(str::to_string)) {
            Some(m) => format!("{m}::{name}"),
            None => format!("<lib>::{name}"),
        }
    }

    fn fn_in_project(&self, f: FunctionId) -> bool {
        self.p.functions[f.0 as usize]
            .span
            .is_some_and(|s| self.files.contains_key(&s.file))
    }

    /// The functions the value of `t` may be, following copies, captures,
    /// overload sets and write-once cells. Empty when it does not resolve.
    fn resolve(&self, t: TermId) -> Vec<FunctionId> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        self.resolve_into(t, &mut out, &mut seen, 0);
        out
    }

    fn resolve_into(&self, t: TermId, out: &mut Vec<FunctionId>, seen: &mut HashSet<TermId>, depth: u32) {
        if depth > 32 || !seen.insert(t) {
            return;
        }
        let term = self.p.get_term(t);
        match &term.op {
            TermOp::MakeClosure(f) => out.push(*f),
            TermOp::MakeOverloadSet => {
                for &i in &term.inputs {
                    self.resolve_into(i, out, seen, depth + 1);
                }
            }
            TermOp::Copy if !term.inputs.is_empty() => self.resolve_into(term.inputs[0], out, seen, depth + 1),
            TermOp::CellRead => {
                if let Some(decl) = term.inputs.first().and_then(|&c| self.index.decl_of(c)) {
                    let d = self.p.get_term(decl);
                    if matches!(d.op, TermOp::CellNew)
                        && let Some(&init) = d.inputs.first()
                    {
                        self.resolve_into(init, out, seen, depth + 1);
                    }
                    for &w in self.index.writes_of(decl) {
                        if let Some(&v) = self.p.get_term(w).inputs.get(1) {
                            self.resolve_into(v, out, seen, depth + 1);
                        }
                    }
                }
            }
            _ if !self.is_listed_phantom(t) => {}
            _ => {
                // A phantom: a capture of an enclosing closure, or a function's
                // reference to itself.
                if let Some(&f) = self.body_fn.get(&term.block_id) {
                    let def = &self.p.functions[f.0 as usize];
                    let name = term.name.as_deref().unwrap_or("");
                    if let Some(i) = def.capture_names.iter().position(|c| c == name) {
                        for &m in self.closures.get(&f).map(Vec::as_slice).unwrap_or(&[]) {
                            if let Some(&v) = self.p.get_term(m).inputs.get(i) {
                                self.resolve_into(v, out, seen, depth + 1);
                            }
                        }
                    } else if def.self_ref_register == Some(term.register) {
                        out.push(f);
                    }
                }
            }
        }
    }

    fn is_listed_phantom(&self, t: TermId) -> bool {
        let term = self.p.get_term(t);
        term.name
            .as_ref()
            .is_some_and(|n| self.phantom.get(&(term.block_id, n.clone())) == Some(&t))
    }

    fn param_phantom(&self, f: FunctionId, i: usize) -> Option<TermId> {
        let def = &self.p.functions[f.0 as usize];
        let name = def.params.get(i)?;
        self.phantom.get(&(def.body_block, name.clone())).copied()
    }

    fn build_users(&self) -> HashMap<TermId, Vec<(TermId, Edge)>> {
        let p = self.p;
        let mut users: HashMap<TermId, Vec<(TermId, Edge)>> = HashMap::new();
        let mut add = |from: TermId, to: TermId, e: Edge| users.entry(from).or_default().push((to, e));
        let mut cell_decls: Vec<TermId> = Vec::new();
        for term in &p.terms {
            for input in self.index.value_inputs(term) {
                add(input, term.id, Edge::Data);
            }
            let pass_args = |args: &[TermId], targets: Vec<FunctionId>, add: &mut dyn FnMut(TermId, TermId, Edge)| {
                for f in targets {
                    let n = p.functions[f.0 as usize].params.len();
                    if args.len() <= n {
                        for (i, &a) in args.iter().enumerate() {
                            if let Some(ph) = self.param_phantom(f, i) {
                                add(a, ph, Edge::Param);
                            }
                        }
                    } else {
                        for &a in args {
                            for i in 0..n {
                                if let Some(ph) = self.param_phantom(f, i) {
                                    add(a, ph, Edge::Param);
                                }
                            }
                        }
                    }
                }
            };
            match &term.op {
                TermOp::Call if !term.inputs.is_empty() => {
                    let targets = self.resolve(term.inputs[0]);
                    pass_args(&term.inputs[1..], targets, &mut add);
                }
                TermOp::MethodCall { .. } => {
                    let mut targets = Vec::new();
                    for d in self.index.dispatch_inputs(term) {
                        targets.extend(self.resolve(d));
                    }
                    pass_args(&term.inputs, targets, &mut add);
                }
                TermOp::MakeClosure(f) => {
                    let def = &p.functions[f.0 as usize];
                    for (i, &input) in term.inputs.iter().enumerate() {
                        // A cell capture is the box, not a value: its reads
                        // inside are the cell's reads, which the cell edges
                        // below already cover.
                        if self.index.decl_of(input).is_some() {
                            continue;
                        }
                        if let Some(name) = def.capture_names.get(i)
                            && let Some(&ph) = self.phantom.get(&(def.body_block, name.clone()))
                        {
                            add(input, ph, Edge::Capture);
                        }
                    }
                }
                TermOp::CellNew => {
                    if let Some(d) = self.index.decl_of(term.id)
                        && !cell_decls.contains(&d)
                    {
                        cell_decls.push(d);
                    }
                }
                _ => {}
            }
        }
        // Values that leave a child block: a phi carry-out rebinds a name in
        // the parent, and a block's last term is the value of the term that
        // owns it (an `if` used as a value, a `state`'s initializer).
        for b in &p.blocks {
            for phi in &b.phi_outs {
                add(phi.src_term, phi.dest_term, Edge::Data);
            }
            if let (Some(parent), Some(&last)) = (b.parent_term_id, b.terms.last()) {
                add(last, parent, Edge::Data);
            }
        }
        // A `state` slot: what is written into it (its initializer, every
        // assignment) reaches every read of it, here and in later runs.
        let mut state_reads: HashMap<u64, Vec<TermId>> = HashMap::new();
        for term in &p.terms {
            if let (TermOp::StateRead, Some(k)) = (&term.op, term.state_key) {
                state_reads.entry(k.0).or_default().push(term.id);
            }
        }
        for term in &p.terms {
            if let (TermOp::StateInit | TermOp::StateWrite, Some(k)) = (&term.op, term.state_key) {
                for &r in state_reads.get(&k.0).map(Vec::as_slice).unwrap_or(&[]) {
                    add(term.id, r, Edge::State);
                }
            }
        }
        for decl in cell_decls {
            let reads = self.index.reads_of(decl).to_vec();
            let writes = self.index.writes_of(decl).to_vec();
            for &w in &writes {
                add(decl, w, Edge::Cell);
            }
            for &r in &reads {
                add(decl, r, Edge::Cell);
                for &w in &writes {
                    add(w, r, Edge::Cell);
                }
            }
        }
        users
    }

    /// Name every call in a project file, and find the emit sites among them.
    fn index_calls(&mut self) {
        let p = self.p;
        let mut calls: Vec<(FileId, u32, TermId, String, String)> = Vec::new();
        for term in &p.terms {
            if !matches!(term.op, TermOp::Call | TermOp::MethodCall { .. } | TermOp::BuiltinCall(_)) {
                continue;
            }
            let Some(span) = p.source_map.get(term.id) else { continue };
            if !self.files.contains_key(&span.file) {
                continue;
            }
            let Some(decl) = self.decl_of(term.id) else { continue };
            let callee = CallSite::resolve(p, term.id)
                .and_then(|c| c.callee)
                .map(|c| c.rsplit("::").next().unwrap_or(&c).to_string())
                .unwrap_or_else(|| "<call>".to_string());
            calls.push((span.file, span.start.offset, term.id, decl, callee));
        }
        calls.cold_sort_by_key(|c| (c.0 .0, c.1));
        let mut counts: HashMap<(String, String), u32> = HashMap::new();
        for (fid, _, t, decl, callee) in calls {
            let n = counts.entry((decl.clone(), callee.clone())).or_insert(0);
            *n += 1;
            let line = p.source_map.get(t).map(|s| s.start.line).unwrap_or(0);
            let rel = self.files.get(&fid).cloned().unwrap_or_default();
            let info = CallInfo {
                id: format!("{decl}::{callee}#{n}"),
                label: format!("{rel}:{line} {callee}"),
            };
            if self.is_emit_site(t) {
                self.emit_sites.push(t);
            }
            self.calls.insert(t, info);
        }
    }

    /// The native a `BuiltinCall` or `MethodCall` names, when there is one.
    fn native_of(&self, t: TermId) -> Option<(String, NativeEffects)> {
        let name = match &self.p.get_term(t).op {
            TermOp::BuiltinCall(c) => *c,
            TermOp::MethodCall { name, .. } => *name,
            _ => return None,
        };
        let name = match self.p.constants.get(name) {
            crate::constant_table::ConstantValue::String(s) => s.to_string(),
            _ => return None,
        };
        let id = self.natives.lookup_name(&name)?;
        Some((name, self.natives.effects(id)))
    }

    /// A call in a project file whose call emits: a call of an emitting
    /// native, or of a function outside the project (a package's `draw_*`
    /// wrapper) that may emit. A call of the project's own helper is not a
    /// site: the emits inside the helper are.
    fn is_emit_site(&self, t: TermId) -> bool {
        if let Some((_, row)) = self.native_of(t) {
            return row.emits || row.declares;
        }
        let term = self.p.get_term(t);
        if !matches!(term.op, TermOp::Call) || term.inputs.is_empty() {
            return false;
        }
        self.resolve(term.inputs[0]).into_iter().any(|f| {
            !self.fn_in_project(f)
                && self
                    .analysis
                    .dep_classes()
                    .function(f)
                    .is_some_and(|d| d.may.intersects(Deps::OUTPUT))
        })
    }

    /// The terms the session wrote on this side: every term whose span lies
    /// inside a written region of its file.
    pub fn seeds(&self, files: &[ChangedFile], session_side: bool) -> HashSet<TermId> {
        let mut regions: HashMap<FileId, Vec<Region>> = HashMap::new();
        for (fid, rel) in &self.files {
            if let Some(f) = files.iter().find(|f| &f.report.path == rel) {
                let r = if session_side { &f.session_regions } else { &f.base_regions };
                if !r.is_empty() {
                    regions.insert(*fid, r.clone());
                }
            }
        }
        let mut out = HashSet::new();
        if regions.is_empty() {
            return out;
        }
        for (t, span) in self.p.source_map.iter() {
            let Some(rs) = regions.get(&span.file) else { continue };
            let hit = rs.iter().any(|r| match *r {
                Region::Whole => true,
                Region::Span(s, e) => span.start.offset >= s && span.end.offset <= e.max(s + 1),
            });
            if hit {
                out.insert(t);
            }
        }
        out
    }

    /// The forward walk from `seeds`. See the module docs.
    pub fn walk(&self, seeds: &HashSet<TermId>, caveats: &mut Vec<Caveat>) -> HashSet<TermId> {
        let mut reached: HashSet<TermId> = HashSet::new();
        let mut queue: VecDeque<TermId> = VecDeque::new();
        for &s in seeds {
            if reached.insert(s) {
                queue.push_back(s);
            }
        }
        let mut crossed: HashSet<TermId> = HashSet::new();
        let mut closures_done: HashSet<FunctionId> = HashSet::new();
        while let Some(t) = queue.pop_front() {
            // Body -> closure.
            if let Some(f) = self.fn_of(t)
                && closures_done.insert(f)
            {
                for &c in self.closures.get(&f).map(Vec::as_slice).unwrap_or(&[]) {
                    if reached.insert(c) {
                        queue.push_back(c);
                    }
                }
            }
            // Control: a reached condition, subject or iterable decides what
            // runs under it, so everything under it may differ.
            let term = self.p.get_term(t);
            if matches!(
                term.op,
                TermOp::Branch
                    | TermOp::Match
                    | TermOp::ForLoop
                    | TermOp::NumericForLoop
                    | TermOp::WhileLoop
                    | TermOp::And
                    | TermOp::Or
                    | TermOp::Coalesce
            ) {
                let mut blocks: Vec<BlockId> = term.child_blocks.to_vec();
                while let Some(b) = blocks.pop() {
                    for &u in &self.p.get_block(b).terms {
                        if reached.insert(u) {
                            queue.push_back(u);
                        }
                        blocks.extend(self.p.get_term(u).child_blocks.iter().copied());
                    }
                }
            }
            self.term_caveats(t, caveats);
            for &(u, edge) in self.users.get(&t).map(Vec::as_slice).unwrap_or(&[]) {
                if edge == Edge::Cell
                    && !matches!(self.p.get_term(u).op, TermOp::CellWrite)
                    && let Some(decl) = self.index.decl_for_site(u)
                    && crossed.insert(decl)
                {
                    let name = self.index.var_name(decl).unwrap_or("?").to_string();
                    let host = self.index.host_writable(decl);
                    caveats.push(Caveat {
                        kind: if host { "host_state" } else { "var_cell" },
                        at: self.at(u),
                        decl: self.decl_of(u),
                        note: if host {
                            format!("the walk crossed `state var {name}`, which the host may also write: every read is taken to see every write")
                        } else {
                            format!("the walk crossed `var {name}`: every read is taken to see every write, so the reach over-approximates here")
                        },
                    });
                }
                if reached.insert(u) {
                    queue.push_back(u);
                }
            }
        }
        reached
    }

    /// The caveats a reached term raises by what it is.
    fn term_caveats(&self, t: TermId, caveats: &mut Vec<Caveat>) {
        let term = self.p.get_term(t);
        if !self.in_project(t) {
            return;
        }
        match &term.op {
            TermOp::Call if !term.inputs.is_empty() && self.resolve(term.inputs[0]).is_empty() => {
                caveats.push(Caveat {
                    kind: "dynamic_dispatch",
                    at: self.at(t),
                    decl: self.decl_of(t),
                    note: "a reached call whose callee is a run-time value: what it calls is not walked".into(),
                });
            }
            TermOp::MethodCall { name, .. }
                if self.index.dispatch_inputs(term).is_empty() && self.native_of(t).is_none() =>
            {
                let name = match self.p.constants.get(*name) {
                    crate::constant_table::ConstantValue::String(s) => s.to_string(),
                    _ => "?".into(),
                };
                caveats.push(Caveat {
                    kind: "dynamic_dispatch",
                    at: self.at(t),
                    decl: self.decl_of(t),
                    note: format!("a reached `.{name}(…)` is found on the receiver at run time: what it calls is not walked"),
                });
            }
            _ => {}
        }
        if let Some((name, row)) = self.native_of(t) {
            let host = InputClasses::HOST_DATA
                .union(InputClasses::BINDINGS)
                .union(InputClasses::PHYSICS)
                .union(InputClasses::NET);
            if row.reads.intersects(host) {
                caveats.push(Caveat {
                    kind: "host_read",
                    at: self.at(t),
                    decl: self.decl_of(t),
                    note: format!("reached code reads the host through `{name}` ({}): a differential run is only as good as the inputs it is given", row.reads.names().join(" | ")),
                });
            }
            if row.reads.contains(InputClasses::RNG) {
                caveats.push(Caveat {
                    kind: "randomness",
                    at: self.at(t),
                    decl: self.decl_of(t),
                    note: format!("reached code draws from the random stream through `{name}`: a change upstream can shift every later draw"),
                });
            }
        }
    }

    /// Every declaration of the project's files in this program.
    pub fn all_decls(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for (fid, list) in &self.cons {
            let module = self.module(*fid).unwrap_or("");
            // An import declares no value of its own: what it binds is
            // counted where it is declared.
            for c in list.iter().filter(|c| c.kind != crate::source_diff::ConstructKind::Import) {
                out.insert(construct_decl(module, c.kind, c.name.as_deref()));
            }
        }
        out
    }

    /// The declarations whose value can depend on one in `seeds`, by the
    /// static classifier's dependency sets.
    pub fn static_closure(&self, seeds: &BTreeSet<String>) -> BTreeSet<String> {
        let decls = &self.analysis.report.declarations;
        let mut id_of: HashMap<&str, String> = HashMap::new();
        for d in decls {
            if let Some(m) = self.module(d.file_id) {
                id_of.insert(d.qualified.as_str(), format!("{m}::{}", d.name));
            }
        }
        let mut out = BTreeSet::new();
        for d in decls {
            let Some(me) = id_of.get(d.qualified.as_str()) else { continue };
            if d
                .depends_on
                .iter()
                .any(|q| id_of.get(q.as_str()).is_some_and(|id| seeds.contains(id) && id != me))
            {
                out.insert(me.clone());
            }
        }
        out
    }

    /// Every `state` declaration: its key and `path::name` (or
    /// `path::fn/name` for one inside a function).
    pub fn state_slots(&self) -> BTreeMap<u64, (String, TermId)> {
        let mut out = BTreeMap::new();
        for t in &self.p.terms {
            if t.is_memo || !matches!(t.op, TermOp::StateInit) {
                continue;
            }
            let Some(key) = t.state_key else { continue };
            out.entry(key.0).or_insert_with(|| (self.state_label(t.id), t.id));
        }
        out
    }

    fn state_label(&self, t: TermId) -> String {
        let term = self.p.get_term(t);
        let name = term.name.as_deref().unwrap_or("?");
        let name = name.rsplit("::").next().unwrap_or(name).to_string();
        match self.decl_of(t) {
            Some(decl) if decl.ends_with(&format!("::{name}")) => decl,
            Some(decl) => format!("{decl}/{name}"),
            None => format!("<lib>::{name}"),
        }
    }

    /// The `state` slots `reached` writes or initializes.
    pub fn slots_written(&self, reached: &HashSet<TermId>) -> BTreeSet<u64> {
        let mut out = BTreeSet::new();
        for &t in reached {
            let term = self.p.get_term(t);
            match term.op {
                TermOp::StateInit | TermOp::StateWrite => out.extend(term.state_key.map(|k| k.0)),
                TermOp::CellWrite => {
                    if let Some(decl) = self.index.decl_for_site(t) {
                        let d = self.p.get_term(decl);
                        if matches!(d.op, TermOp::StateInit) {
                            out.extend(d.state_key.map(|k| k.0));
                        }
                    }
                }
                _ => {}
            }
            // A term inside a `state`'s initializer block writes the slot.
            let blk = self.p.get_block(term.block_id);
            if let Some(parent) = blk.parent_term_id {
                let pt = self.p.get_term(parent);
                if matches!(pt.op, TermOp::StateInit) {
                    out.extend(pt.state_key.map(|k| k.0));
                }
            }
        }
        out
    }

    /// The natives this program calls, by name.
    pub fn natives_called(&self) -> BTreeMap<String, NativeEffects> {
        let mut out = BTreeMap::new();
        for t in &self.p.terms {
            if let Some((name, row)) = self.native_of(t.id) {
                out.insert(name, row);
            }
        }
        out
    }

    /// A hash of each project function's IR and of each project file's
    /// top-level code, names aside: what tells which functions differ when
    /// the program as a whole does.
    pub fn fingerprints(&self) -> BTreeMap<String, u64> {
        let mut out = BTreeMap::new();
        let mut seen: HashMap<String, u32> = HashMap::new();
        for f in &self.p.functions {
            if !self.fn_in_project(f.id) {
                continue;
            }
            let mut name = self.fn_name(f.id);
            let n = seen.entry(name.clone()).or_insert(0);
            *n += 1;
            if *n > 1 {
                name = format!("{name}#{n}");
            }
            let mut h = std::collections::hash_map::DefaultHasher::new();
            f.params.len().hash(&mut h);
            f.capture_names.len().hash(&mut h);
            let mut local = HashMap::new();
            self.hash_block(f.body_block, &mut h, &mut local, None);
            out.insert(name, h.finish());
        }
        for (fid, rel) in &self.files {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            let mut local = HashMap::new();
            self.hash_block(self.p.root_block, &mut h, &mut local, Some(*fid));
            out.insert(format!("{}::<top-level>", module_of(rel)), h.finish());
        }
        out
    }

    fn hash_block(&self, b: BlockId, h: &mut impl Hasher, local: &mut HashMap<TermId, usize>, only: Option<FileId>) {
        let blk = self.p.get_block(b);
        for &t in &blk.terms {
            if let Some(fid) = only
                && self.p.source_map.get(t).map(|s| s.file) != Some(fid)
            {
                continue;
            }
            let term = self.p.get_term(t);
            let id = local.len();
            local.insert(t, id);
            self.op_key(&term.op).hash(h);
            for i in &term.inputs {
                match local.get(i) {
                    Some(n) => n.hash(h),
                    None => usize::MAX.hash(h),
                }
            }
            term.state_key.map(|k| k.0).hash(h);
            term.is_config.hash(h);
            for &c in &term.child_blocks {
                self.hash_block(c, h, local, None);
            }
        }
    }

    fn op_key(&self, op: &TermOp) -> String {
        if let TermOp::MakeClosure(f) = op {
            return format!("MakeClosure({})", self.fn_name(*f));
        }
        let dbg = format!("{op:?}");
        let head = dbg.split(['(', ' ', '{']).next().unwrap_or("").to_string();
        let consts: Vec<String> = op
            .constant_ids()
            .iter()
            .map(|c| format!("{:?}", self.p.constants.get(*c)))
            .collect();
        format!("{head}({})", consts.join(","))
    }
}

// ---------------------------------------------------------------------------
// Joining programs and sides into the report
// ---------------------------------------------------------------------------

/// What every analyzed program adds to the report, joined by id.
#[derive(Default)]
struct Acc {
    reach_decls: BTreeSet<String>,
    reach_fns: BTreeSet<String>,
    reach_terms: usize,
    all_decls: BTreeSet<String>,
    /// Emit site id -> label, session side first.
    sites: BTreeMap<String, String>,
    reached_sites: BTreeSet<String>,
    footprint_sites: BTreeSet<String>,
    footprint_state: BTreeSet<String>,
    // State.
    base_state: BTreeMap<u64, String>,
    session_state: BTreeMap<u64, String>,
    written: BTreeSet<String>,
    // Effects.
    base_natives: BTreeMap<String, NativeEffects>,
    session_natives: BTreeMap<String, NativeEffects>,
    analyzed_files: BTreeSet<PathBuf>,
}

/// Levels 3 to 7, written into `report`.
pub(crate) fn run(ctx: &Ctx, files: &[ChangedFile], report: &mut ImpactReport, caveats: &mut Vec<Caveat>) {
    let level = ctx.opts.level;
    let entries = programs::entries(ctx, files);
    let mut acc = Acc::default();
    let mut all_ir_equal = true;
    let mut any_compared = false;
    let mut dynamic = ctx.opts.dynamic.as_ref().filter(|_| level >= Level::Visible).map(|d| super::DynamicImpact {
        inputs: d.label.clone(),
        runs: d.runs.max(1),
        ..Default::default()
    });
    let mut dropped_from_storage: BTreeSet<String> = BTreeSet::new();

    for entry in &entries {
        let rel = ctx.rel(entry);
        let base = ctx
            .base
            .is_file(entry)
            .then(|| programs::compile(ctx, &ctx.base, entry, true));
        let session = ctx
            .session
            .is_file(entry)
            .then(|| programs::compile(ctx, &ctx.session, entry, true));
        let err = |r: &Option<Result<Compiled, String>>| match r {
            Some(Err(e)) => Some(e.clone()),
            _ => None,
        };
        let mut pi = ProgramImpact {
            entry: rel.clone(),
            files: Vec::new(),
            base_error: err(&base),
            session_error: err(&session),
            ir_equal: None,
            ir_identical: None,
            first_difference: None,
            differing_functions: Vec::new(),
        };
        for (side, e) in [("base", &pi.base_error), ("session", &pi.session_error)] {
            if let Some(e) = e {
                caveats.push(Caveat {
                    kind: "compile_error",
                    at: Some(rel.clone()),
                    decl: None,
                    note: format!("{rel} does not compile on the {side} side: {e}"),
                });
            }
        }
        let bp = base.as_ref().and_then(|r| r.as_ref().ok());
        let sp = session.as_ref().and_then(|r| r.as_ref().ok());
        let bprog = bp.and_then(Compiled::program);
        let sprog = sp.and_then(Compiled::program);
        for p in [bprog, sprog].into_iter().flatten() {
            acc.analyzed_files.extend(programs::program_files(p, entry));
        }
        if let Some(p) = sprog.or(bprog) {
            pi.files = programs::program_files(p, entry)
                .iter()
                .filter(|f| ctx.in_project(f))
                .map(|f| ctx.rel(f))
                .collect();
        }

        let bside = bp.zip(bprog).map(|(c, p)| Side::new(ctx, p, c.env.native_table(), entry));
        let sside = sp.zip(sprog).map(|(c, p)| Side::new(ctx, p, c.env.native_table(), entry));

        if let (Some(a), Some(b)) = (bprog, sprog) {
            any_compared = true;
            let strict = crate::ir_equiv::ir_equivalent(a, b);
            let loose = crate::ir_equiv::ir_equivalent_modulo_names(a, b);
            pi.ir_identical = Some(strict.is_ok());
            pi.ir_equal = Some(loose.is_ok());
            if let Err(d) = &loose {
                pi.first_difference = Some(d.to_json());
            } else if let Err(d) = &strict {
                pi.first_difference = Some(d.to_json());
            }
            if loose.is_err() {
                all_ir_equal = false;
                if let (Some(bs), Some(ss)) = (&bside, &sside) {
                    let (fa, fb) = (bs.fingerprints(), ss.fingerprints());
                    let names: BTreeSet<&String> = fa.keys().chain(fb.keys()).collect();
                    pi.differing_functions = names
                        .into_iter()
                        .filter(|n| fa.get(*n) != fb.get(*n))
                        .cloned()
                        .collect();
                }
            }
        } else {
            all_ir_equal = false;
        }

        if level >= Level::Flow {
            let mut seeds_decls: BTreeSet<String> = report.changed_decls.iter().cloned().collect();
            let mut walked: Vec<(&Side, HashSet<TermId>, HashSet<TermId>, bool)> = Vec::new();
            for (side, is_session) in [(&sside, true), (&bside, false)] {
                let Some(side) = side else { continue };
                let seeds = side.seeds(files, is_session);
                let reached = side.walk(&seeds, caveats);
                walked.push((side, seeds, reached, is_session));
            }
            for (side, seeds, reached, is_session) in &walked {
                acc.reach_terms += reached.len();
                acc.all_decls.extend(side.all_decls());
                for &t in reached.iter() {
                    acc.reach_decls.extend(side.decls_touched(t));
                    if let Some(f) = side.fn_of(t)
                        && side.fn_in_project(f)
                    {
                        acc.reach_fns.insert(side.fn_name(f));
                    }
                }
                for &t in &side.emit_sites {
                    let info = &side.calls[&t];
                    let label = if *is_session {
                        info.label.clone()
                    } else {
                        format!("{} (base)", info.label)
                    };
                    acc.sites.entry(info.id.clone()).or_insert(label);
                    if reached.contains(&t) {
                        acc.reached_sites.insert(info.id.clone());
                    }
                    if seeds.contains(&t) {
                        acc.footprint_sites.insert(info.id.clone());
                    }
                }
                let slots = side.state_slots();
                for (key, (label, term)) in &slots {
                    if seeds.contains(term) {
                        acc.footprint_state.insert(label.clone());
                    }
                    let _ = key;
                }
                for key in side.slots_written(reached) {
                    if let Some((label, _)) = slots.get(&key) {
                        acc.written.insert(label.clone());
                    }
                }
                let target = if *is_session { &mut acc.session_state } else { &mut acc.base_state };
                for (key, (label, _)) in slots {
                    target.entry(key).or_insert(label);
                }
                let natives = side.natives_called();
                let target = if *is_session { &mut acc.session_natives } else { &mut acc.base_natives };
                target.extend(natives);
            }
            // Close over the dependency sets, on each side.
            seeds_decls.extend(acc.reach_decls.iter().cloned());
            for (side, _, reached, _) in &walked {
                let term_decls: BTreeSet<String> = reached.iter().flat_map(|&t| side.decls_touched(t)).collect();
                for d in side.static_closure(&seeds_decls) {
                    if !term_decls.contains(&d) && !acc.reach_decls.contains(&d) {
                        caveats.push(Caveat {
                            kind: "static_only",
                            at: None,
                            decl: Some(d.clone()),
                            note: format!("{d} can depend on what the session changed (its dependency set says so), but the dataflow walk found no path into it; its emit sites are counted unchanged on the walk's word"),
                        });
                    }
                    acc.reach_decls.insert(d);
                }
            }
        }

        if let Some(dynamic) = dynamic.as_mut()
            && let Some(dopts) = &ctx.opts.dynamic
        {
            super::dynamic::run(ctx, entry, dopts, &acc.reached_sites, dynamic, &mut dropped_from_storage);
        }

        report.programs.push(pi);
    }

    // A changed source no analyzed program includes.
    for f in files {
        if f.is_ptl && f.report.status != "unchanged" && !acc.analyzed_files.contains(&f.abs) {
            caveats.push(Caveat {
                kind: "not_analyzed",
                at: Some(f.report.path.clone()),
                decl: None,
                note: format!("{} is part of no program that was analyzed (it does not compile, or nothing imports it and it was not an entry)", f.report.path),
            });
        }
    }

    if any_compared {
        report.ir_equal = Some(all_ir_equal && report.programs.iter().all(|p| p.ir_equal == Some(true)));
    }
    if level < Level::Flow {
        return;
    }

    // Footprint and reach.
    let footprint_decls: BTreeSet<String> = report.changed_decls.iter().cloned().collect();
    acc.reach_decls.extend(footprint_decls.iter().cloned());
    for f in &report.files {
        for c in &f.constructs {
            if c.kind == "state" {
                acc.footprint_state.insert(c.decl.clone());
            }
        }
    }
    let label = |id: &String| acc.sites.get(id).cloned().unwrap_or_else(|| id.clone());
    let literals = files.iter().flat_map(|f| f.literals.iter().cloned()).collect();
    report.footprint = Some(Footprint {
        decls: footprint_decls.iter().cloned().collect(),
        state_keys: acc.footprint_state.iter().cloned().collect(),
        emit_sites: acc.footprint_sites.iter().map(label).collect(),
        emit_site_ids: acc.footprint_sites.iter().cloned().collect(),
        literals,
    });
    let mut reach_state: BTreeSet<String> = acc.written.clone();
    reach_state.extend(acc.footprint_state.iter().cloned());
    report.reach = Some(Reach {
        decls: acc.reach_decls.iter().cloned().collect(),
        state_keys: reach_state.into_iter().collect(),
        emit_sites: acc.reached_sites.iter().map(label).collect(),
        emit_site_ids: acc.reached_sites.iter().cloned().collect(),
        functions: acc.reach_fns.iter().cloned().collect(),
        terms: acc.reach_terms,
    });
    let mut all_decls = acc.all_decls.clone();
    all_decls.extend(footprint_decls.iter().cloned());
    let unchanged_decls: Vec<String> = all_decls.difference(&acc.reach_decls).cloned().collect();
    let unchanged_sites: Vec<String> = acc
        .sites
        .iter()
        .filter(|(id, _)| !acc.reached_sites.contains(*id))
        .map(|(_, l)| l.clone())
        .collect();
    report.unchanged_guaranteed = Some(Unchanged {
        decls: unchanged_decls.len(),
        decls_total: all_decls.len(),
        emit_sites: unchanged_sites.len(),
        emit_sites_total: acc.sites.len(),
        decl_names: unchanged_decls,
        emit_site_labels: unchanged_sites,
    });

    if level >= Level::State {
        let base_labels: BTreeSet<&String> = acc.base_state.values().collect();
        let session_labels: BTreeSet<&String> = acc.session_state.values().collect();
        let added: Vec<String> = acc
            .session_state
            .iter()
            .filter(|(k, _)| !acc.base_state.contains_key(*k))
            .map(|(_, l)| l.clone())
            .collect();
        let removed: Vec<String> = acc
            .base_state
            .iter()
            .filter(|(k, _)| !acc.session_state.contains_key(*k))
            .map(|(_, l)| l.clone())
            .collect();
        // A rename: within one file, exactly one slot went and one came.
        let file_of = |l: &String| l.split("::").next().unwrap_or("").to_string();
        let mut renamed = Vec::new();
        let files_touched: BTreeSet<String> = added.iter().chain(&removed).map(file_of).collect();
        for f in files_touched {
            let a: Vec<&String> = added.iter().filter(|l| file_of(l) == f).collect();
            let r: Vec<&String> = removed.iter().filter(|l| file_of(l) == f).collect();
            if a.len() == 1 && r.len() == 1 {
                renamed.push(StateRename {
                    from: r[0].clone(),
                    to: a[0].clone(),
                });
            }
        }
        let renamed_from: BTreeSet<&String> = renamed.iter().map(|r| &r.from).collect();
        let renamed_to: BTreeSet<&String> = renamed.iter().map(|r| &r.to).collect();
        let kept: Vec<String> = acc
            .base_state
            .iter()
            .filter(|(k, _)| acc.session_state.contains_key(*k))
            .map(|(_, l)| l.clone())
            .collect();
        let _ = (base_labels, session_labels);
        report.state = Some(StateImpact {
            added: added.iter().filter(|l| !renamed_to.contains(l)).cloned().collect(),
            removed: removed.iter().filter(|l| !renamed_from.contains(l)).cloned().collect(),
            shape_changed: !added.is_empty() || !removed.is_empty(),
            renamed,
            written_by_reach: acc.written.iter().cloned().collect(),
            transfer: StateTransfer {
                keeps_all: removed.is_empty(),
                kept,
                lost: removed.clone(),
                dropped_from_storage: dropped_from_storage.into_iter().collect(),
            },
        });
    }

    if level >= Level::Visible {
        report.visible = Some(VisibleImpact {
            emit_sites_total: acc.sites.len(),
            reached: acc.reached_sites.iter().map(label).collect(),
            unchanged: acc.sites.len() - acc.reached_sites.len(),
        });
        if let Some(mut d) = dynamic {
            for e in &d.errors {
                caveats.push(Caveat {
                    kind: "run_error",
                    at: None,
                    decl: None,
                    note: e.clone(),
                });
            }
            d.emit_sites_changed.cold_sort();
            d.emit_sites_changed.dedup();
            d.changed_unreached.cold_sort();
            d.changed_unreached.dedup();
            report.dynamic = Some(d);
        }
    }

    if level >= Level::Effects {
        report.effects = Some(EffectsImpact {
            new_natives: acc
                .session_natives
                .iter()
                .filter(|(n, _)| !acc.base_natives.contains_key(*n))
                .map(|(n, row)| NativeUse {
                    name: n.clone(),
                    effects: effect_flags(*row),
                })
                .collect(),
            dropped_natives: acc
                .base_natives
                .keys()
                .filter(|n| !acc.session_natives.contains_key(*n))
                .cloned()
                .collect(),
        });
    }
}

/// A native's effect row as flags (see [`NativeUse::effects`]).
pub(crate) fn effect_flags(row: NativeEffects) -> Vec<String> {
    let mut out: Vec<String> = row.reads.names().into_iter().map(str::to_string).collect();
    for (on, name) in [
        (row.emits && !row.declares, "emits"),
        (row.declares, "declares"),
        (row.command, "command"),
        (row.effect, "effect"),
        (row.effect && !row.contained, "escapes"),
        (row.probe, "probe"),
        (row.ticks, "ticks"),
        (row.is_const(), "const"),
    ] {
        if on {
            out.push(name.to_string());
        }
    }
    out
}
