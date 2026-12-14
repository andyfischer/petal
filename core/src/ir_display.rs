//! Human-readable text formatting for the IR, plus the filtered "user-only"
//! JSON view behind `show ir --user-only`.
//!
//! Two kinds of noise are hidden by default (restored with `--all`):
//!
//! - **Phantom terms** — synthetic `Copy` terms with no source location: one
//!   per registered builtin in the root block, plus the param/capture/self
//!   binding terms at the head of each function body ([`is_phantom`]).
//! - **Prelude / module terms** — everything whose source lives in a
//!   non-entry file (`source_map` file index ≠ 0): the auto-loaded `std`
//!   prelude and explicit imports. See [`IrFilter`].

use std::collections::HashMap;
use std::fmt::Write;

use crate::ast::{Literal, Pattern};
use crate::constant_table::{ConstantId, ConstantValue};
use crate::program::{
    Block, BlockId, FunctionId, MapSpreadEntry, Program, Term, TermId, TermOp, base_fn_name,
};
use crate::source_map::{ENTRY_FILE, FileId};

/// Returns true for synthetic builtin terms that have no source location.
/// These flood the output of `show ir` / `graph --dot` on small programs (the
/// builtin function table alone is ~70 phantom Copy terms), so display
/// helpers hide them by default.
pub fn is_phantom(program: &Program, term: &Term) -> bool {
    if !term.is_binding_phantom() {
        return false;
    }
    match program.source_map.get(term.id) {
        Some(span) => span.start.line == 0,
        None => true,
    }
}

// ---------------------------------------------------------------------------
// Entry-file / prelude classification
// ---------------------------------------------------------------------------

/// Classifies every term and block of a program as entry-file or
/// prelude/module content, so display paths can hide the auto-loaded `std`
/// prelude (and imports) by default.
///
/// A term's file is its span's file when it has one; spanless terms (compiler
/// synthesized) inherit their block's file. A block's file comes from its
/// parent term, or — for function bodies, which have no parent term — from
/// the `MakeClosure` site of the function that owns it.
pub struct IrFilter {
    term_prelude: Vec<bool>,
    block_prelude: Vec<bool>,
}

struct FileResolve<'a> {
    program: &'a Program,
    /// Function body block -> owning function.
    body_fn: HashMap<BlockId, FunctionId>,
    /// Function -> a `MakeClosure` term that creates it (its definition site).
    fn_site: HashMap<FunctionId, TermId>,
    memo: Vec<Option<FileId>>,
}

impl FileResolve<'_> {
    fn block_file(&mut self, b: BlockId) -> FileId {
        if let Some(f) = self.memo[b.0 as usize] {
            return f;
        }
        // Cycle guard; parent chains are acyclic in practice.
        self.memo[b.0 as usize] = Some(ENTRY_FILE);
        let block = self.program.get_block(b);
        let f = if b == self.program.root_block {
            ENTRY_FILE
        } else if let Some(pt) = block.parent_term_id {
            self.term_file(pt)
        } else if let Some(&fid) = self.body_fn.get(&b) {
            match self.fn_site.get(&fid).copied() {
                Some(tid) => self.term_file(tid),
                None => ENTRY_FILE,
            }
        } else {
            ENTRY_FILE
        };
        self.memo[b.0 as usize] = Some(f);
        f
    }

    fn term_file(&mut self, t: TermId) -> FileId {
        let term = self.program.get_term(t);
        match self.program.source_map.get(t) {
            // Line 0 marks a synthetic span (builtin phantoms) — no file info.
            Some(span) if span.start.line != 0 => span.file,
            _ => self.block_file(term.block_id),
        }
    }
}

impl<'a> FileResolve<'a> {
    fn new(program: &'a Program) -> Self {
        let body_fn = program.function_ids_by_body();
        let mut fn_site = HashMap::new();
        for term in &program.terms {
            if let TermOp::MakeClosure(fid) = term.op {
                fn_site.entry(fid).or_insert(term.id);
            }
        }
        FileResolve {
            program,
            body_fn,
            fn_site,
            memo: vec![None; program.blocks.len()],
        }
    }
}

/// The file each term's source lives in, indexed by term id. A term with no
/// span of its own (a builtin phantom, a capture) takes its block's file, and
/// a function body's block takes the file of the `fn` that defines it.
pub fn term_files(program: &Program) -> Vec<FileId> {
    let mut resolve = FileResolve::new(program);
    (0..program.terms.len())
        .map(|i| resolve.term_file(TermId(i as u32)))
        .collect()
}

impl IrFilter {
    pub fn new(program: &Program) -> Self {
        let mut resolve = FileResolve::new(program);
        let term_prelude = (0..program.terms.len())
            .map(|i| resolve.term_file(TermId(i as u32)) != ENTRY_FILE)
            .collect();
        let block_prelude = (0..program.blocks.len())
            .map(|i| resolve.block_file(BlockId(i as u32)) != ENTRY_FILE)
            .collect();
        IrFilter {
            term_prelude,
            block_prelude,
        }
    }

    /// True when the term's source lives in a non-entry file (prelude/import).
    pub fn term_is_prelude(&self, t: TermId) -> bool {
        self.term_prelude
            .get(t.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    /// True when the block belongs to a non-entry file (prelude/import).
    pub fn block_is_prelude(&self, b: BlockId) -> bool {
        self.block_prelude
            .get(b.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    /// Per-constant visibility for the filtered views: a constant stays
    /// visible when a visible term references it (or when nothing references
    /// it at all — better to over-show than to hide something real).
    pub fn visible_constants(&self, program: &Program) -> Vec<bool> {
        let n = program.constants.values().len();
        let mut used_any = vec![false; n];
        let mut used_visible = vec![false; n];
        for term in &program.terms {
            let hidden = self.term_is_prelude(term.id) || is_phantom(program, term);
            for cid in term.op.constant_ids() {
                if let Some(slot) = used_any.get_mut(cid.0 as usize) {
                    *slot = true;
                }
                if !hidden && let Some(slot) = used_visible.get_mut(cid.0 as usize) {
                    *slot = true;
                }
            }
        }
        (0..n).map(|i| used_visible[i] || !used_any[i]).collect()
    }
}

// ---------------------------------------------------------------------------
// Constant / pattern rendering helpers
// ---------------------------------------------------------------------------

/// Resolve a constant to a compact literal for display (strings quoted).
/// Shares `ConstantValue::display_compact` with the bytecode disassembler.
fn kconst(program: &Program, k: ConstantId) -> String {
    program.constants.get(k).display_compact()
}

/// Resolve a constant that names something (a field, method, class, enum
/// variant, element tag): string constants render bare, everything else
/// falls back to [`kconst`].
fn kname(program: &Program, k: ConstantId) -> String {
    match program.constants.get(k) {
        ConstantValue::String(s) => s.clone(),
        _ => kconst(program, k),
    }
}

fn format_literal(lit: &Literal) -> String {
    match lit {
        Literal::Nil => "nil".to_string(),
        Literal::Bool(b) => b.to_string(),
        Literal::Int(n) => n.to_string(),
        Literal::Float(f) => f.to_string(),
        Literal::String(s) => format!("{:?}", s),
    }
}

/// Render a match pattern back to source-like text.
pub fn format_pattern(pattern: &Pattern) -> String {
    pattern.render(&format_literal)
}

// ---------------------------------------------------------------------------
// Text rendering
// ---------------------------------------------------------------------------

pub fn display_program(program: &Program) -> String {
    display_program_with(program, true)
}

/// Render the program as text. With `hide_noise` (the default), phantom
/// terms and prelude/module content are omitted — ids are never renumbered,
/// their lines are simply not printed. `--all` passes `false`.
pub fn display_program_with(program: &Program, hide_noise: bool) -> String {
    let filter = IrFilter::new(program);
    let const_visible = filter.visible_constants(program);
    let state_names = state_name_index(program);
    let guard_of = guard_index(program);
    let body_fn: HashMap<BlockId, &crate::program::FunctionDef> = program
        .functions
        .iter()
        .map(|f| (f.body_block, f))
        .collect();
    // Phantom binding terms per block, in id order (they are not on the
    // block's linked list).
    let mut block_phantoms: HashMap<BlockId, Vec<&Term>> = HashMap::new();
    for term in &program.terms {
        if is_phantom(program, term) {
            block_phantoms.entry(term.block_id).or_default().push(term);
        }
    }

    let mut out = String::new();

    // === Constants ===
    writeln!(out, "=== Constants ===").unwrap();
    for i in 0..program.constants.values().len() {
        if hide_noise && !const_visible[i] {
            continue;
        }
        writeln!(out, "  c{}: {}", i, kconst(program, ConstantId(i as u32))).unwrap();
    }
    writeln!(out).unwrap();

    // === Enums === (only a program that declares one has the section)
    if !program.enums.is_empty() {
        writeln!(out, "=== Enums ===").unwrap();
        for (name, def) in &program.enums {
            let variants: Vec<String> = def
                .variants
                .iter()
                .map(|v| {
                    let mut text = v.name.clone();
                    if !v.fields.is_empty() {
                        text.push_str(&format!("({})", v.fields.join(", ")));
                    }
                    if !v.data.is_empty() {
                        text.push_str(&format!(" {{{}}}", v.data.join(", ")));
                    }
                    text
                })
                .collect();
            writeln!(out, "  {}: {}", name, variants.join(" | ")).unwrap();
        }
        writeln!(out).unwrap();
    }

    // === Functions ===
    writeln!(out, "=== Functions ===").unwrap();
    for func in &program.functions {
        if hide_noise && filter.block_is_prelude(func.body_block) {
            continue;
        }
        let name = func.name.as_deref().map(base_fn_name).unwrap_or("<lambda>");
        let params: Vec<&str> = func.params.iter().map(|s| s.as_str()).collect();
        let captures: Vec<&str> = func.capture_names.iter().map(|s| s.as_str()).collect();
        // Only a function with default parameter values says so, which keeps
        // every other function's line as it was.
        let optional = match func.optional_params {
            0 => String::new(),
            n => format!(" optional={n}"),
        };
        writeln!(
            out,
            "  fn{}: {} params={:?}{} body=block{} captures={:?}",
            func.id.0, name, params, optional, func.body_block.0, captures,
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    // === Blocks === (root tree first, then each function body's tree)
    writeln!(out, "=== Blocks ===").unwrap();
    for &bid in &block_order(program) {
        if hide_noise && filter.block_is_prelude(bid) {
            continue;
        }
        let block = program.get_block(bid);
        render_block(
            &mut out,
            program,
            block,
            hide_noise,
            &filter,
            &state_names,
            &guard_of,
            &body_fn,
            block_phantoms
                .get(&bid)
                .map(|v| v.as_slice())
                .unwrap_or(&[]),
        );
    }

    out
}

/// Map each state key to the name of its (named) state term, so
/// `StateRead`/`StateWrite` lines can show which state they touch.
fn state_name_index(program: &Program) -> HashMap<u64, String> {
    let mut names = HashMap::new();
    for (key, name) in program.state_terms() {
        if let Some(name) = name {
            names.entry(key.0).or_insert_with(|| name.clone());
        }
    }
    names
}

/// Map each guard block to `(match term, arm index)` for header labels.
fn guard_index(program: &Program) -> HashMap<BlockId, (TermId, usize)> {
    let mut guards = HashMap::new();
    for (&match_term, arms) in &program.match_arms {
        for (i, arm) in arms.iter().enumerate() {
            if let Some(gb) = arm.guard_block {
                guards.insert(gb, (match_term, i));
            }
        }
    }
    guards
}

/// Blocks in tree order: the root block, then its descendants depth-first
/// (child blocks in term order; a match arm's guard block just before its
/// body). Function bodies follow as their own top-level trees, in function
/// order. Any block left over (defensive) is appended in id order.
fn block_order(program: &Program) -> Vec<BlockId> {
    let mut order = Vec::with_capacity(program.blocks.len());
    let mut visited = vec![false; program.blocks.len()];
    visit_block(program, program.root_block, &mut order, &mut visited);
    for func in &program.functions {
        visit_block(program, func.body_block, &mut order, &mut visited);
    }
    for (i, &seen) in visited.iter().enumerate() {
        if !seen {
            order.push(BlockId(i as u32));
        }
    }
    order
}

fn visit_block(program: &Program, bid: BlockId, order: &mut Vec<BlockId>, visited: &mut Vec<bool>) {
    let idx = bid.0 as usize;
    if idx >= visited.len() || visited[idx] {
        return;
    }
    visited[idx] = true;
    order.push(bid);
    let block = program.get_block(bid);
    for &t in &block.terms {
        let term = program.get_term(t);
        if let Some(arms) = program.match_arms.get(&t) {
            for arm in arms {
                if let Some(gb) = arm.guard_block {
                    visit_block(program, gb, order, visited);
                }
                visit_block(program, arm.body_block, order, visited);
            }
        } else {
            for &cb in &term.child_blocks {
                visit_block(program, cb, order, visited);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_block(
    out: &mut String,
    program: &Program,
    block: &Block,
    hide_noise: bool,
    filter: &IrFilter,
    state_names: &HashMap<u64, String>,
    guard_of: &HashMap<BlockId, (TermId, usize)>,
    body_fn: &HashMap<BlockId, &crate::program::FunctionDef>,
    phantoms: &[&Term],
) {
    let func = body_fn.get(&block.id).copied();
    let label = if block.id == program.root_block {
        " [root]".to_string()
    } else if let Some(f) = func {
        format!(
            " (body of fn{} {})",
            f.id.0,
            f.name.as_deref().map(base_fn_name).unwrap_or("<lambda>")
        )
    } else if let Some(&(match_term, arm)) = guard_of.get(&block.id) {
        format!(" (guard for t{} arm{})", match_term.0, arm)
    } else if let Some(parent) = block.parent_term_id {
        format!(" (parent: t{})", parent.0)
    } else {
        String::new()
    };

    writeln!(
        out,
        "block{}{} regs={}",
        block.id.0, label, block.register_count
    )
    .unwrap();

    // Bindings header: params/captures/self with their term ids and
    // registers, so the (hidden) phantom binding terms leave no dangling
    // tNNN references in the visible term inputs.
    let by_name: HashMap<&str, &Term> = phantoms
        .iter()
        .filter_map(|t| t.name.as_deref().map(|n| (n, *t)))
        .collect();
    let mut consumed: Vec<TermId> = Vec::new();
    let bind = |name: &str, consumed: &mut Vec<TermId>| -> String {
        match by_name.get(name) {
            Some(t) => {
                consumed.push(t.id);
                format!("{}=t{}:r{}", name, t.id.0, t.register.0)
            }
            None => name.to_string(),
        }
    };
    let mut segments: Vec<String> = Vec::new();
    let param_names: &[String] = match func {
        Some(f) => &f.params,
        None => &block.param_names,
    };
    if !param_names.is_empty() {
        let parts: Vec<String> = param_names.iter().map(|n| bind(n, &mut consumed)).collect();
        segments.push(format!("params: {}", parts.join(", ")));
    }
    if let Some(f) = func {
        // The was-it-passed flag of each parameter that has a default value.
        if f.optional_params > 0 {
            let parts: Vec<String> = f.params[f.required_params()..]
                .iter()
                .map(|n| bind(&crate::ast::arg_given_name(n), &mut consumed))
                .collect();
            segments.push(format!("given: {}", parts.join(", ")));
        }
        if !f.capture_names.is_empty() {
            let parts: Vec<String> = f
                .capture_names
                .iter()
                .map(|n| bind(n, &mut consumed))
                .collect();
            segments.push(format!("captures: {}", parts.join(", ")));
        }
        if let Some(self_reg) = f.self_ref_register
            && let Some(t) = phantoms.iter().find(|t| t.register == self_reg)
        {
            consumed.push(t.id);
            segments.push(format!(
                "self: {}=t{}:r{}",
                t.name.as_deref().map(base_fn_name).unwrap_or("<self>"),
                t.id.0,
                t.register.0
            ));
        }
    }
    // Any remaining phantom bindings — match-arm pattern variables, mostly —
    // get their own segment so no visible term references an invisible one.
    // The root block is exempt: its phantoms are the builtin table.
    if block.id != program.root_block {
        let leftover: Vec<String> = phantoms
            .iter()
            .filter(|t| !consumed.contains(&t.id))
            .filter_map(|t| {
                t.name
                    .as_deref()
                    .map(|n| format!("{}=t{}:r{}", n, t.id.0, t.register.0))
            })
            .collect();
        if !leftover.is_empty() {
            segments.push(format!("binds: {}", leftover.join(", ")));
        }
    }
    if !segments.is_empty() {
        writeln!(out, "  {}", segments.join("  ")).unwrap();
    }

    // With --all, the phantom binding terms print ahead of the linked list
    // (they are not on it).
    if !hide_noise {
        for term in phantoms {
            render_term(out, program, term, hide_noise, filter, state_names);
        }
    }

    for &t in &block.terms {
        let term = program.get_term(t);
        if hide_noise && (is_phantom(program, term) || filter.term_is_prelude(t)) {
            continue;
        }
        render_term(out, program, term, hide_noise, filter, state_names);
    }

    for phi in &block.phi_outs {
        let dest_name = program
            .get_term(phi.dest_term)
            .name
            .as_deref()
            .map(|n| format!(" ({})", n))
            .unwrap_or_default();
        writeln!(
            out,
            "  phi-out: t{} -> t{}{}",
            phi.src_term.0, phi.dest_term.0, dest_name
        )
        .unwrap();
    }

    writeln!(out).unwrap();
}

fn render_term(
    out: &mut String,
    program: &Program,
    term: &Term,
    hide_noise: bool,
    filter: &IrFilter,
    state_names: &HashMap<u64, String>,
) {
    let op_str = format_op(program, term, state_names);
    // An input that points at a hidden term gets its name inlined —
    // `Copy [t162(std::sum)]` — so nothing visible dangles. Same-block
    // binding phantoms are exempt: the block header already names them.
    let fmt_input = |i: &TermId| -> String {
        let input = program.get_term(*i);
        if hide_noise && let Some(name) = input.name.as_deref() {
            let phantom = is_phantom(program, input);
            let hidden = phantom || filter.term_is_prelude(*i);
            let header_covers =
                phantom && input.block_id == term.block_id && input.block_id != program.root_block;
            if hidden && !header_covers {
                return format!("t{}({})", i.0, name);
            }
        }
        format!("t{}", i.0)
    };
    // A named argument of a call prints as `limit: t7`; a positional one, and
    // every input of every other op, is unchanged.
    let arg_offset = term.op.arg_offset().unwrap_or(0);
    let inputs: Vec<String> = term
        .inputs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let rendered = fmt_input(t);
            match i
                .checked_sub(arg_offset)
                .and_then(|a| term.arg_names.get(a))
                .and_then(|n| n.as_ref())
            {
                Some(cid) => format!("{}: {}", kname(program, *cid), rendered),
                None => rendered,
            }
        })
        .collect();
    let blocks: Vec<String> = term
        .child_blocks
        .iter()
        .map(|b| format!("block{}", b.0))
        .collect();

    let blocks_str = if blocks.is_empty() {
        String::new()
    } else {
        format!(" -> {}", blocks.join(", "))
    };

    let name_str = match &term.name {
        // Overload variants carry the internal `box#1`; show the source name,
        // as the function and closure headers above already do.
        Some(name) => format!(" ; {}", base_fn_name(name)),
        None => String::new(),
    };

    // Compact source location: `@line:col`, prefixed with the file's display
    // name for non-entry files (`@std:21:1`).
    let loc_str = match program.source_map.get(term.id) {
        Some(span) if span.start.line > 0 => match program.source_map.file_name_for_span(span) {
            Some(file) => format!(" @{}:{}:{}", file, span.start.line, span.start.column),
            None => format!(" @{}:{}", span.start.line, span.start.column),
        },
        _ => String::new(),
    };

    writeln!(
        out,
        "  t{} r{} = {} [{}]{}{}{}",
        term.id.0,
        term.register.0,
        op_str,
        inputs.join(", "),
        blocks_str,
        name_str,
        loc_str,
    )
    .unwrap();

    // Match-arm metadata: one line per arm, pattern rendered source-like.
    if let Some(arms) = program.match_arms.get(&term.id) {
        for (i, arm) in arms.iter().enumerate() {
            let guard = match arm.guard_block {
                Some(gb) => format!(" if block{}", gb.0),
                None => String::new(),
            };
            writeln!(
                out,
                "    arm{}: when {}{} -> block{}",
                i,
                format_pattern(&arm.pattern),
                guard,
                arm.body_block.0
            )
            .unwrap();
        }
    }
}

/// State-op suffix: the state's name (from its named init/copy term) and the
/// key value, so a write visibly links to its init.
fn state_id(term: &Term, state_names: &HashMap<u64, String>) -> String {
    match term.state_key {
        Some(key) => {
            let key_str = format!("key={:#x}", key.0);
            match term
                .name
                .as_deref()
                .or_else(|| state_names.get(&key.0).map(|s| s.as_str()))
            {
                Some(name) => format!("({}, {})", name, key_str),
                None => format!("({})", key_str),
            }
        }
        None => String::new(),
    }
}

fn format_op(program: &Program, term: &Term, state_names: &HashMap<u64, String>) -> String {
    let op = &term.op;
    match op {
        TermOp::Constant(cid) => format!("Constant({})", kconst(program, *cid)),
        TermOp::Error(cid) => format!("Error({})", kconst(program, *cid)),
        TermOp::Add => "Add".into(),
        TermOp::Sub => "Sub".into(),
        TermOp::Mul => "Mul".into(),
        TermOp::Div => "Div".into(),
        TermOp::Mod => "Mod".into(),
        TermOp::Neg => "Neg".into(),
        TermOp::Eq => "Eq".into(),
        TermOp::Ne => "Ne".into(),
        TermOp::Lt => "Lt".into(),
        TermOp::Le => "Le".into(),
        TermOp::Gt => "Gt".into(),
        TermOp::Ge => "Ge".into(),
        TermOp::Not => "Not".into(),
        TermOp::And => "And".into(),
        TermOp::Or => "Or".into(),
        TermOp::Coalesce => "Coalesce".into(),
        TermOp::Concat => "Concat".into(),
        TermOp::Copy => "Copy".into(),
        TermOp::Phi => "Phi".into(),
        TermOp::Branch => "Branch".into(),
        TermOp::ForLoop => "ForLoop".into(),
        TermOp::NumericForLoop => "NumericForLoop".into(),
        TermOp::WhileLoop => "WhileLoop".into(),
        TermOp::Break => "Break".into(),
        TermOp::Continue => "Continue".into(),
        TermOp::LoopKey => "LoopKey".into(),
        TermOp::Return => "Return".into(),
        TermOp::MakeClosure(fid) => format!("MakeClosure(fn{})", fid.0),
        TermOp::MakeOverloadSet => "MakeOverloadSet".into(),
        TermOp::Call => "Call".into(),
        TermOp::StateInit if term.is_memo => format!("StateInit memo{}", state_id(term, state_names)),
        TermOp::StateInit => format!("StateInit{}", state_id(term, state_names)),
        TermOp::StateRead => format!("StateRead{}", state_id(term, state_names)),
        TermOp::StateWrite => format!("StateWrite{}", state_id(term, state_names)),
        TermOp::CellNew => "CellNew".into(),
        TermOp::CellRead => "CellRead".into(),
        TermOp::CellWrite => "CellWrite".into(),
        TermOp::AllocList => "AllocList".into(),
        TermOp::AllocMap { fields, class } => {
            let names: Vec<String> = fields.iter().map(|c| kname(program, *c)).collect();
            match class {
                Some(c) => format!(
                    "AllocMap{{{}}} class={}",
                    names.join(", "),
                    kname(program, *c)
                ),
                None => format!("AllocMap{{{}}}", names.join(", ")),
            }
        }
        TermOp::AllocMapSpread { entries } => {
            let parts: Vec<String> = entries
                .iter()
                .map(|e| match e {
                    MapSpreadEntry::Spread(idx) => format!("...#{}", idx),
                    MapSpreadEntry::Named(cid, idx) => {
                        format!("{}=#{}", kname(program, *cid), idx)
                    }
                })
                .collect();
            format!("AllocMapSpread({})", parts.join(", "))
        }
        TermOp::GetField(cid) => format!("GetField(.{})", kname(program, *cid)),
        TermOp::GetFieldOpt(cid) => format!("GetFieldOpt(.{})", kname(program, *cid)),
        TermOp::SetField(cid) => format!("SetField(.{})", kname(program, *cid)),
        TermOp::GetIndex => "GetIndex".into(),
        TermOp::GetIndexOpt => "GetIndexOpt".into(),
        TermOp::SetIndex => "SetIndex".into(),
        TermOp::MakeEnumVariant(cid) => format!("MakeEnumVariant({})", kname(program, *cid)),
        TermOp::MethodCall { name, hint } => match hint {
            Some(h) => format!(
                "MethodCall(.{}, hint={})",
                kname(program, *name),
                kname(program, *h)
            ),
            None => format!("MethodCall(.{})", kname(program, *name)),
        },
        TermOp::BuiltinCall(cid) => format!("BuiltinCall({})", kconst(program, *cid)),
        TermOp::Match => "Match".into(),
        TermOp::AllocElement { tag, prop_keys } => {
            let keys: Vec<String> = prop_keys.iter().map(|c| kname(program, *c)).collect();
            if keys.is_empty() {
                format!("AllocElement({})", kname(program, *tag))
            } else {
                format!(
                    "AllocElement({}, props=[{}])",
                    kname(program, *tag),
                    keys.join(", ")
                )
            }
        }
    }
}

// ---------------------------------------------------------------------------
// User-only JSON view (`show ir --json --user-only`)
// ---------------------------------------------------------------------------

/// The Program JSON with builtin phantom terms, prelude/module terms, blocks,
/// functions, and prelude-only constants filtered out of the arrays. Ids are
/// preserved as-is (nothing is renumbered), which is why `constants.values`
/// becomes an id-keyed object here instead of an array. This is a debugging
/// VIEW — it is not loadable by `run --ir`, use the unfiltered
/// `show ir --json` for the interchange format.
pub fn user_only_json(program: &Program) -> serde_json::Value {
    use serde_json::Value;

    let filter = IrFilter::new(program);
    let const_visible = filter.visible_constants(program);

    // Builtin phantoms (root block) go; the param/capture/self binding
    // phantoms of entry-file blocks stay — visible terms reference them, and
    // they carry the param/register mapping.
    let keep_term = |t: &Term| {
        !filter.term_is_prelude(t.id)
            && !(is_phantom(program, t) && t.block_id == program.root_block)
    };
    let kept_terms: std::collections::HashSet<u64> = program
        .terms
        .iter()
        .filter(|t| keep_term(t))
        .map(|t| t.id.0 as u64)
        .collect();

    let mut v = serde_json::to_value(program).expect("program serializes");
    let obj = v.as_object_mut().expect("program is a JSON object");

    if let Some(Value::Array(terms)) = obj.get_mut("terms") {
        terms.retain(|t| t["id"].as_u64().is_some_and(|id| kept_terms.contains(&id)));
    }
    if let Some(Value::Array(blocks)) = obj.get_mut("blocks") {
        blocks.retain(|b| {
            b["id"]
                .as_u64()
                .is_some_and(|id| !filter.block_is_prelude(BlockId(id as u32)))
        });
        // A kept block's ordered `terms` array may still list filtered terms
        // (the root block lists the prelude's top-level terms); drop those so
        // the view has no dangling ids.
        for b in blocks.iter_mut() {
            if let Some(Value::Array(terms)) = b.get_mut("terms") {
                terms.retain(|t| t.as_u64().is_some_and(|id| kept_terms.contains(&id)));
            }
        }
    }
    if let Some(Value::Array(functions)) = obj.get_mut("functions") {
        functions.retain(|f| {
            f["body_block"]
                .as_u64()
                .is_some_and(|b| !filter.block_is_prelude(BlockId(b as u32)))
        });
    }
    // Constants: an id-keyed object so filtering can't shift ids. A float
    // reads as a number here (`{"Float": 1.7}`), not as the bit pattern the
    // interchange format carries.
    if let Some(constants) = obj.get_mut("constants")
        && let Some(Value::Array(values)) = constants.get_mut("values")
    {
        let kept: serde_json::Map<String, Value> = values
            .iter()
            .enumerate()
            .filter(|(i, _)| const_visible[*i])
            .map(|(i, val)| {
                let val = match program.constants.values().get(i) {
                    Some(ConstantValue::Float(bits)) => {
                        serde_json::json!({ "Float": readable_float(f64::from_bits(*bits)) })
                    }
                    _ => val.clone(),
                };
                (i.to_string(), val)
            })
            .collect();
        constants["values"] = Value::Object(kept);
    }
    if let Some(source_map) = obj.get_mut("source_map")
        && let Some(Value::Object(spans)) = source_map.get_mut("term_spans")
    {
        spans.retain(|k, _| k.parse::<u64>().is_ok_and(|id| kept_terms.contains(&id)));
    }
    if let Some(Value::Object(arms)) = obj.get_mut("match_arms") {
        arms.retain(|k, _| k.parse::<u64>().is_ok_and(|id| kept_terms.contains(&id)));
    }

    v
}

/// A float as a JSON number, or — for what JSON has no number for — the
/// string `"NaN"`, `"inf"` or `"-inf"`.
fn readable_float(f: f64) -> serde_json::Value {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "inf".into() } else { "-inf".into() }
    } else {
        serde_json::Number::from_f64(f).map_or(serde_json::Value::Null, serde_json::Value::Number)
    }
}

/// The `natives` table that goes alongside the user-only view (`petal
/// show ir --json --user-only`, petal-web-canvas's `dataflow_ir`): every
/// native the entry file's code can reach, by name, with its effect row as
/// this `Env` registers it ([`NativeEffects::to_json`]) plus:
///
/// - `direct`: the entry file's own code names it — a `BuiltinCall` of it,
///   or the native used as a value (`map(xs, sin)`). `false` when it is
///   reached only through a module or prelude function the program calls
///   (`sum` reaches `reduce`), or through a module-level value it reads.
/// - `registered`: `false` for a name a `BuiltinCall` calls that this `Env`
///   has no native for (a `native fn` whose host is not present); such a
///   row carries no flags.
///
/// Reach is a walk over the term graph from every entry-file term: the
/// inputs of each term (dataflow, and the captures a `MakeClosure` takes),
/// the child blocks of control terms, and the body of every function a
/// reached `MakeClosure` makes. It over-approximates — a module function
/// whose closure is reached counts as called — and does not follow method
/// dispatch by name.
///
/// [`NativeEffects::to_json`]: crate::native_fn::NativeEffects::to_json
pub fn natives_json(env: &crate::env::Env, program: &Program) -> serde_json::Value {
    let filter = IrFilter::new(program);
    let root_phantom =
        |t: &Term| t.block_id == program.root_block && is_phantom(program, t);
    let body_of: HashMap<FunctionId, BlockId> =
        program.functions.iter().map(|f| (f.id, f.body_block)).collect();

    let n = program.terms.len();
    // Visited as reached from entry-file code directly, and at all.
    let mut seen_direct = vec![false; n];
    let mut seen_any = vec![false; n];
    let mut stack: Vec<(TermId, bool)> = program
        .terms
        .iter()
        .filter(|t| !filter.term_is_prelude(t.id) && !root_phantom(t))
        .map(|t| (t.id, true))
        .collect();
    // name -> reached directly
    let mut found: std::collections::BTreeMap<String, bool> = Default::default();

    let push_block = |stack: &mut Vec<(TermId, bool)>, b: BlockId| {
        if let Some(block) = program.blocks.get(b.0 as usize) {
            stack.extend(block.terms.iter().map(|t| (*t, false)));
        }
    };

    while let Some((id, direct)) = stack.pop() {
        let i = id.0 as usize;
        if i >= n || (direct && seen_direct[i]) || (!direct && seen_any[i]) {
            continue;
        }
        seen_any[i] = true;
        seen_direct[i] |= direct;
        let term = &program.terms[i];

        let native = match &term.op {
            TermOp::BuiltinCall(c) => program.get_string_constant(*c).map(str::to_string),
            _ if root_phantom(term) => term
                .name
                .as_deref()
                .filter(|name| env.has_native(name))
                .map(str::to_string),
            _ => None,
        };
        if let Some(name) = native {
            *found.entry(name).or_insert(false) |= direct;
        }

        // A root-block phantom an entry-file term reads is still "direct":
        // that is the native used as a value.
        for input in &term.inputs {
            let d = direct
                && program
                    .terms
                    .get(input.0 as usize)
                    .is_some_and(&root_phantom);
            stack.push((*input, d));
        }
        for b in &term.child_blocks {
            push_block(&mut stack, *b);
        }
        if let TermOp::MakeClosure(fid) = term.op
            && let Some(body) = body_of.get(&fid)
        {
            push_block(&mut stack, *body);
        }
    }

    let table: serde_json::Map<String, serde_json::Value> = found
        .into_iter()
        .map(|(name, direct)| {
            let mut row = match env.native_effects_of_name(&name) {
                Some(effects) => {
                    let mut row = effects.to_json();
                    row["registered"] = true.into();
                    row
                }
                None => serde_json::json!({ "registered": false }),
            };
            row["direct"] = direct.into();
            (name, row)
        })
        .collect();
    serde_json::Value::Object(table)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::Env;
    use crate::program::ProgramId;

    fn compile(src: &str) -> Program {
        Env::new()
            .compile_program(ProgramId(0), src)
            .expect("test source compiles")
    }

    const STD_USER: &str = "print(sum([1, 2, 3]))";

    #[test]
    fn prelude_hidden_by_default() {
        let program = compile(STD_USER);
        let text = display_program(&program);
        // No prelude term lines (`; std::x` binding comments) — the only
        // `std::` allowed is the inline annotation on a hidden-input reference.
        assert!(
            !text.contains("; std::"),
            "prelude bindings leaked:\n{}",
            text
        );
        assert!(!text.contains("is_empty"), "prelude fn leaked:\n{}", text);
        assert!(
            !text.contains("\"reduce\""),
            "prelude-only constant leaked:\n{}",
            text
        );
        // User content is still there, with constants resolved inline.
        assert!(text.contains("BuiltinCall(\"print\")"), "{}", text);
        assert!(text.contains("Constant(3)"), "{}", text);
        // The reference to the hidden prelude binding is annotated by name.
        assert!(text.contains("(std::sum)]"), "{}", text);
    }

    #[test]
    fn all_restores_prelude_and_phantoms() {
        let program = compile(STD_USER);
        let text = display_program_with(&program, false);
        assert!(text.contains("std::sum"), "{}", text);
        assert!(text.contains("is_empty"), "{}", text);
        // Builtin phantom Copy terms print in the root block with --all.
        assert!(text.contains("Copy [] ; map"), "{}", text);
    }

    #[test]
    fn ids_stay_stable_when_hiding() {
        let program = compile(STD_USER);
        let hidden = display_program(&program);
        let full = display_program_with(&program, false);
        // The same user term line appears in both outputs (same ids/registers),
        // modulo tree ordering.
        let user_line = hidden
            .lines()
            .find(|l| l.contains("BuiltinCall(\"print\")"))
            .expect("print call rendered");
        assert!(full.contains(user_line), "{} not in full dump", user_line);
    }

    #[test]
    fn enums_or_patterns_and_block_arms_rendered() {
        let program = compile(
            "enum Op\n  fight(place, won, tone: \"bad\"),\n  rest(tone: \"ok\"),\nend\n\
             let r = match Op.rest\n  \
               when Op.fight(p, true | false) | Op.fight(p, _) ->\n    print(p)\n    p\n  \
               when Op.rest -> Op.rest.tone\n\
             end\n\
             print(r, 3 == 3)",
        );
        let text = display_program(&program);
        assert!(
            text.contains("=== Enums ===\n  Op: fight(place, won) {tone} | rest {tone}\n"),
            "{}",
            text
        );
        assert!(
            text.contains("when Op.fight(p, true | false) | Op.fight(p, _) -> block"),
            "{}",
            text
        );
        assert!(text.contains("MakeEnumVariant(Op.rest)"), "{}", text);
        // A program with no enum has no section.
        assert!(!display_program(&compile("print(1)")).contains("Enums"));
    }

    #[test]
    fn match_arms_and_guards_rendered() {
        let program = compile(
            "enum Shape\n  Circle(radius),\nend\n\
             let msg = match 5\n  \
               when 0 -> \"zero\"\n  \
               when n if n > 10 -> \"big\"\n  \
               when [a, ...rest] -> \"list\"\n  \
               when {x: xx} -> \"rec\"\n  \
               when Shape.Circle(r) -> \"circle\"\n  \
               when _ -> \"other\"\n\
             end\n\
             print(msg)",
        );
        let text = display_program(&program);
        assert!(text.contains("arm0: when 0 -> block"), "{}", text);
        assert!(text.contains("if block"), "{}", text);
        assert!(text.contains("when [a, ...rest] -> block"), "{}", text);
        assert!(text.contains("when {x: xx} -> block"), "{}", text);
        assert!(text.contains("when Shape.Circle(r) -> block"), "{}", text);
        assert!(text.contains("when _ -> block"), "{}", text);
        // The enum's shape: payload fields in parens, data keys in braces.
        assert!(text.contains("=== Enums ===\n  Shape: Circle(radius)\n"), "{}", text);
        assert!(text.contains("(guard for t"), "{}", text);
        assert!(text.contains("arm1)"), "{}", text);
        // The pattern variable's binding phantom is named in the block header.
        assert!(text.contains("binds: n=t"), "{}", text);
    }

    #[test]
    fn phi_outs_rendered_with_dest_name() {
        let program = compile("let x = 1\nif x > 0 then\n  x = x + 10\nend\nprint(x)");
        let text = display_program(&program);
        assert!(text.contains("phi-out: t"), "{}", text);
        assert!(text.contains("(x)"), "{}", text);
    }

    #[test]
    fn constants_resolved_inline() {
        let program = compile("let r = {x: 1, y: 2}\nprint(r.x)\nlet e = <box width={3} />");
        let text = display_program(&program);
        assert!(text.contains("AllocMap{x, y}"), "{}", text);
        assert!(text.contains("GetField(.x)"), "{}", text);
        assert!(text.contains("Constant(1)"), "{}", text);
        assert!(
            text.contains("AllocElement(box, props=[width])"),
            "{}",
            text
        );
    }

    #[test]
    fn state_ops_show_identity() {
        let program = compile("state count = 0\ncount = count + 1\nprint(count)");
        let text = display_program(&program);
        assert!(text.contains("StateInit(count, key=0x"), "{}", text);
        assert!(text.contains("StateWrite(count, key=0x"), "{}", text);
    }

    #[test]
    fn block_headers_list_bindings() {
        let program = compile(
            "fn make_adder(n)\n  fn add(x)\n    if x > 100 then add(x - n) else x + n end\n  end\n  add\nend\nprint(make_adder(3)(5))",
        );
        let text = display_program(&program);
        assert!(text.contains("params: x=t"), "{}", text);
        assert!(text.contains("captures: n=t"), "{}", text);
        assert!(text.contains("self: add=t"), "{}", text);
        assert!(text.contains("(body of fn"), "{}", text);
    }

    #[test]
    fn term_lines_carry_source_locations() {
        let program = compile("let x = 41\nprint(x + 1)");
        let text = display_program(&program);
        assert!(text.contains("; x @1:"), "{}", text);
        assert!(text.contains("@2:"), "{}", text);
    }

    #[test]
    fn function_names_drop_arity_suffix() {
        let program = compile("fn f(a)\n  a\nend\nfn f(a, b)\n  a + b\nend\nprint(f(1))");
        let text = display_program(&program);
        let functions = text
            .split("=== Functions ===")
            .nth(1)
            .unwrap()
            .split("=== Blocks ===")
            .next()
            .unwrap();
        assert!(functions.contains("fn0: f "), "{}", functions);
        assert!(!functions.contains("f#"), "{}", functions);
        // Block headers use the stripped name too.
        assert!(text.contains("(body of fn0 f)"), "{}", text);
        assert!(text.contains("self: f=t"), "{}", text);
    }

    #[test]
    fn user_only_json_filters_noise_and_keeps_ids() {
        let program = compile(STD_USER);
        let full = serde_json::to_value(&program).unwrap();
        let view = user_only_json(&program);

        let full_terms = full["terms"].as_array().unwrap().len();
        let view_terms = view["terms"].as_array().unwrap();
        assert!(
            view_terms.len() < full_terms / 10,
            "expected a big cut: {} of {}",
            view_terms.len(),
            full_terms
        );
        // No prelude bindings, no builtin phantoms.
        assert!(
            view_terms
                .iter()
                .all(|t| t["name"].as_str().is_none_or(|n| !n.starts_with("std::"))),
        );
        // Ids preserved as-is: every kept term exists verbatim in the full dump.
        for t in view_terms {
            assert!(full["terms"].as_array().unwrap().contains(t));
        }
        // Prelude functions and blocks are gone; the root block stays.
        assert!(view["functions"].as_array().unwrap().is_empty());
        let root = view["root_block"].as_u64().unwrap();
        let blocks = view["blocks"].as_array().unwrap();
        assert!(blocks.iter().any(|b| b["id"].as_u64() == Some(root)));
        assert_eq!(blocks.len(), 1);
        // Constants: id-keyed map, prelude-only entries dropped.
        let consts = view["constants"]["values"].as_object().unwrap();
        assert!(
            consts
                .values()
                .any(|v| v.get("String").and_then(|s| s.as_str()) == Some("print"))
        );
        assert!(
            !consts
                .values()
                .any(|v| v.get("String").and_then(|s| s.as_str()) == Some("reduce"))
        );
        let full_consts = full["constants"]["values"].as_array().unwrap();
        for (k, val) in consts {
            let idx: usize = k.parse().unwrap();
            assert_eq!(&full_consts[idx], val, "constant id shifted");
        }
    }

    #[test]
    fn user_only_json_keeps_user_binding_phantoms() {
        let program = compile("fn double(x)\n  x * 2\nend\nprint(double(4))");
        let view = user_only_json(&program);
        let names: Vec<&str> = view["terms"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"x"), "param binding missing: {:?}", names);
        // Every input reference resolves within the view (no dangling ids).
        // `inputs` is omitted when empty (schema v0.2), so tolerate absence.
        let ids: std::collections::HashSet<u64> = view["terms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_u64().unwrap())
            .collect();
        for t in view["terms"].as_array().unwrap() {
            let Some(inputs) = t.get("inputs").and_then(|i| i.as_array()) else {
                continue;
            };
            for input in inputs {
                assert!(ids.contains(&input.as_u64().unwrap()), "dangling input");
            }
        }
        // Same for the kept blocks' terms arrays.
        for b in view["blocks"].as_array().unwrap() {
            let Some(terms) = b.get("terms").and_then(|t| t.as_array()) else {
                continue;
            };
            for t in terms {
                assert!(ids.contains(&t.as_u64().unwrap()), "dangling block term");
            }
        }
    }

    const G1_SRC: &str = "import ui
state angle = 0.9
var total = 0
let delta = dt()
angle += 1.7 * delta
for k in range(0, 3) do
  set total = total + k
end
for item in [1, 2] do
  print(item)
end
while total < 10 do
  set total = total + 1
end
let x = 3.0
if x < 1.0 then x = 5.0 end
draw_circle(x, angle, 4.0)
fn toggle(label, x, y)
  label
end
";

    /// The entry-file source text of each user term `pred` picks, in term
    /// order (`None` for a spanless one). Offsets count chars.
    fn user_span_texts(
        program: &Program,
        pred: impl Fn(&crate::program::Term) -> bool,
    ) -> Vec<Option<String>> {
        let filter = IrFilter::new(program);
        program
            .terms
            .iter()
            .filter(|t| pred(t) && !filter.term_is_prelude(t.id))
            .map(|t| {
                let span = program.source_map.get(t.id)?;
                assert_eq!(span.file, ENTRY_FILE);
                Some(
                    program
                        .source
                        .chars()
                        .skip(span.start.offset as usize)
                        .take((span.end.offset - span.start.offset) as usize)
                        .collect(),
                )
            })
            .collect()
    }

    /// Declarations, writes, rebinding copies, loops, loop variables and a
    /// function that joins an overload set are placed at the statement as
    /// written (docs/dev/dataflow-visualizer-gaps.md, G1).
    /// `G1_SRC` compiled as `petal show ir` does: check-only, since `ui`
    /// needs host natives this test `Env` does not register.
    fn compile_g1() -> Program {
        let mut env = Env::new();
        env.set_check_only(true);
        env.compile_program(ProgramId(0), G1_SRC).expect("G1_SRC compiles")
    }

    #[test]
    fn declarations_writes_and_loops_carry_statement_spans() {
        let program = compile_g1();
        let texts = |pred: &dyn Fn(&crate::program::Term) -> bool| user_span_texts(&program, pred);
        let one = |s: &str| vec![Some(s.to_string())];
        let named = |t: &crate::program::Term, n: &str| t.name.as_deref() == Some(n);
        assert_eq!(
            texts(&|t| matches!(t.op, TermOp::StateInit) && named(t, "angle")),
            one("state angle = 0.9")
        );
        assert_eq!(
            texts(&|t| matches!(t.op, TermOp::CellNew) && named(t, "total")),
            one("var total = 0")
        );
        assert_eq!(
            texts(&|t| matches!(t.op, TermOp::StateWrite)),
            one("angle += 1.7 * delta")
        );
        // The copies that rebind `angle` and, in the `if` arm, `x` (not the
        // arm's entry copy of `x`, which no statement wrote).
        let rebinds: Vec<Option<String>> = texts(&|t| {
            matches!(t.op, TermOp::Copy)
                && (named(t, "angle") || named(t, "x"))
                && t.inputs.len() == 1
                && !matches!(program.get_term(t.inputs[0]).op, TermOp::Phi)
        });
        assert_eq!(
            rebinds,
            [Some("angle += 1.7 * delta".to_string()), Some("x = 5.0".to_string())]
        );
        assert_eq!(
            texts(&|t| matches!(t.op, TermOp::NumericForLoop)),
            one("for k in range(0, 3) do")
        );
        assert_eq!(texts(&|t| matches!(t.op, TermOp::ForLoop)), one("for item in [1, 2] do"));
        assert_eq!(texts(&|t| matches!(t.op, TermOp::WhileLoop)), one("while total < 10 do"));
        assert_eq!(
            texts(&|t| matches!(t.op, TermOp::Copy) && named(t, "k")),
            one("for k in range(0, 3) do")
        );
        assert_eq!(
            texts(&|t| matches!(t.op, TermOp::MakeClosure(_)) && named(t, "toggle")),
            one("fn toggle(label, x, y)\n  label\nend")
        );
    }

    /// An imported module's top-level terms are placed in the module's file,
    /// so the user-only view holds none of them (G3).
    #[test]
    fn user_only_json_drops_imported_module_top_level_terms() {
        let program = compile_g1();
        let view = user_only_json(&program);
        let terms = view["terms"].as_array().unwrap();
        let spans = view["source_map"]["term_spans"].as_object().unwrap();
        for t in terms {
            let name = t["name"].as_str().unwrap_or("");
            assert!(!name.contains("::") && !name.starts_with('_'), "module term leaked: {t}");
            // Every root-block term is placed, bar binding phantoms.
            let phantom = t["op"] == "Copy" && t.get("inputs").is_none() && !name.is_empty();
            if t["block_id"] == view["root_block"] && !phantom {
                assert!(spans.contains_key(&t["id"].to_string()), "spanless root term: {t}");
            }
        }
        // The program's own declarations are still there.
        assert!(terms.iter().any(|t| t["op"] == "StateInit" && t["name"] == "angle"));
        assert!(terms.iter().any(|t| t["op"] == "CellNew" && t["name"] == "total"));
    }

    #[test]
    fn user_only_json_floats_are_readable() {
        let program = compile("let a = 1.7\nlet b = -0.25\nprint(a + b)");
        let view = user_only_json(&program);
        let floats: Vec<f64> = view["constants"]["values"]
            .as_object()
            .unwrap()
            .values()
            .filter_map(|v| v.get("Float"))
            .map(|f| f.as_f64().expect("a number, not bits"))
            .collect();
        assert!(floats.contains(&1.7) && floats.contains(&-0.25), "{floats:?}");
        // The interchange format is untouched: still the bit pattern.
        let full = serde_json::to_value(&program).unwrap();
        assert!(
            full["constants"]["values"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.get("Float").and_then(|f| f.as_u64()) == Some(1.7f64.to_bits()))
        );
    }

    #[test]
    fn readable_float_names_what_json_cannot_hold() {
        assert_eq!(readable_float(f64::NAN), "NaN");
        assert_eq!(readable_float(f64::INFINITY), "inf");
        assert_eq!(readable_float(f64::NEG_INFINITY), "-inf");
        assert_eq!(readable_float(2.5), 2.5);
    }

    #[test]
    fn natives_json_lists_reached_natives_with_their_rows() {
        let env = Env::new();
        let program = env
            .compile_program(
                ProgramId(0),
                "let r = random()\nprint(sum([1, 2, 3]))\nlet ys = map([1.5], sin)\n",
            )
            .unwrap();
        let natives = natives_json(&env, &program);
        let random = &natives["random"];
        assert_eq!(random["reads"], serde_json::json!(["rng"]), "{natives}");
        assert_eq!(random["kind"], "read");
        assert_eq!(random["direct"], true);
        assert_eq!(random["registered"], true);
        assert_eq!(natives["print"]["effect"], true);
        assert_eq!(natives["print"]["kind"], "effect");
        // Used as a value, not called: still the program's own reference.
        assert_eq!(natives["sin"]["direct"], true, "{natives}");
        assert_eq!(natives["sin"]["constant"], true);
        assert_eq!(natives["map"]["direct"], true);
        // `sum` is a prelude function; the native it calls is reached, not
        // named by the program.
        assert_eq!(natives["reduce"]["direct"], false, "{natives}");
        // Nothing the program cannot reach.
        assert!(natives.get("draw_circle").is_none() && natives.get("cos").is_none());
    }

    #[test]
    fn natives_json_follows_user_functions() {
        let env = Env::new();
        let program = env
            .compile_program(ProgramId(0), "fn roll()\n  random_int(1, 6)\nend\nprint(roll())\n")
            .unwrap();
        let natives = natives_json(&env, &program);
        assert_eq!(natives["random_int"]["direct"], true, "{natives}");
        assert_eq!(natives["random_int"]["reads"], serde_json::json!(["rng"]));
    }
}
