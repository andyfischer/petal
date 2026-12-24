//! The pass: cutting the lowered root code into runs that may be skipped,
//! and adding the instructions that skip them and keep their values.

use crate::cold_sort::ColdSort;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::backend::bytecode::isa::{BytecodeProgram, Inst, Label, Reg};
use crate::native_fn::{NativeConstness, NativeFnTable};
use crate::program::{Program, TermId, TermOp};
use crate::static_classify::{StaticAnalysis, TermClass};

use super::{
    FnPlan, FollowDecl, FollowInfo, MIN_WEIGHT, NEXT_LAYOUT_ID, RunFollow, SlotFollow, StaticLayout,
    StaticPlan, StaticRun, StaticSlotInfo, in_fn, literal_held,
};

// ---------------------------------------------------------------------------
// The pass
// ---------------------------------------------------------------------------

/// Whether an instruction may sit in a run that is skipped. Everything a
/// static statement can lower to is here; what is not either cannot be
/// static (`state`, cells) or must run regardless (`return`).
pub(super) fn skippable_inst(inst: &Inst, program: &Program, natives: &NativeFnTable) -> bool {
    match inst {
        Inst::BuiltinCall { name, .. } => {
            let Some(name) = program.get_string_constant(*name) else { return false };
            // The two enum reads answer from the program's own declarations,
            // which is how the classifier takes them. `__enum_data` publishes
            // a variant's record into the stack's enum table, which keeps it
            // for as long as the stack keeps its static values (both are
            // emptied by a reload, and a table rebuilt for another lowering
            // meets another layout id): a skipped publication leaves the
            // record of the run that was not skipped where it is. The record
            // gets a slot of its own (see `apply`), so the run is skipped
            // only while the kept record is the published one.
            natives.constness_of_name(name) != NativeConstness::Dynamic
                || name == crate::program::ENUM_ALL_BUILTIN
                || name == crate::program::ENUM_FROM_BUILTIN
                || name == crate::program::ENUM_DATA_BUILTIN
        }
        Inst::Return { .. }
        | Inst::CellNew { .. }
        | Inst::CellRead { .. }
        | Inst::CellWrite { .. }
        | Inst::StateInit { .. }
        | Inst::StateRead { .. }
        | Inst::StateWrite { .. }
        | Inst::StaticSkip { .. }
        | Inst::StaticStore { .. } => false,
        _ => true,
    }
}

/// What an instruction adds to its run's weight (see [`MIN_WEIGHT`]).
pub(super) fn weight(inst: &Inst) -> u32 {
    match inst {
        Inst::AllocList { .. }
        | Inst::AllocMap { .. }
        | Inst::AllocMapSpread { .. }
        | Inst::AllocElement { .. }
        | Inst::Concat { .. }
        | Inst::SetField { .. }
        | Inst::SetIndex { .. } => 1,
        Inst::MakeEnumVariant { fields, .. } if !fields.is_empty() => 1,
        Inst::Call { .. }
        | Inst::MethodCall { .. }
        | Inst::BuiltinCall { .. }
        | Inst::ForEachInit { .. }
        | Inst::RangeInit { .. }
        | Inst::WhileInit { .. } => 2,
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Depends on dynamic data: what it writes is not static.
    Dynamic,
    /// Static, but executes on every run.
    Always,
    /// Static and may be skipped.
    Candidate,
}

/// One segment of a stretch of candidate instructions: `start..end` of the
/// root code, ending behind the last write of the registers it stores.
struct Segment {
    start: usize,
    end: usize,
    /// The registers it writes that anything outside it reads.
    own: Vec<Reg>,
    /// Index into [`StaticLayout::runs`].
    index: u32,
    first_slot: u32,
    /// The stretch it is part of, and whether it is its first segment.
    stretch: usize,
}

/// A stretch that is kept: its segments (indices into the pass's list),
/// and the group run in front of them when there is more than one.
struct Kept {
    start: usize,
    end: usize,
    segments: std::ops::Range<usize>,
    group: Option<u32>,
}

/// Cut the stretch `start..end` into segments, one behind each register
/// that something outside its own segment reads, and return for each
/// segment its end and those registers. `ext` are the registers something
/// outside the stretch reads. `None` when no cut is possible or sound, and
/// the stretch is then one segment that stores `ext`.
///
/// A cut is never placed inside a top-level statement, across a jump, or
/// between two writes of a register that gets a slot; a register's slot is
/// stored by the segment holding all its writes. A register read across a
/// cut needs a slot of its own, which may add a cut, so this runs to a fixed
/// point. The last segment runs to the end of the stretch, so static code
/// that nothing reads is skipped, and raises, with a value that is read.
#[allow(clippy::too_many_arguments)]
fn cut(
    start: usize,
    end: usize,
    ext: &[Reg],
    code: &[Inst],
    stmt: &[Option<TermId>],
    reads: &[Vec<Reg>],
    writes: &[Vec<Reg>],
    published: &HashMap<usize, Reg>,
    storable: &dyn Fn(Reg) -> bool,
) -> Option<Vec<(usize, Vec<Reg>)>> {
    let len = end - start;
    // `no_cut[c - start]`: no boundary between instruction `c - 1` and `c`.
    let mut no_cut = vec![false; len + 1];
    let forbid = |no_cut: &mut Vec<bool>, from: usize, to: usize| {
        for c in from.max(start + 1)..=to.min(end.saturating_sub(1)) {
            no_cut[c - start] = true;
        }
    };
    // Inside a statement: a loop's setup and its exit, a branch and its
    // arms, and whatever else lowering put between them.
    let mut first_of: HashMap<TermId, usize> = HashMap::new();
    let mut last_of: HashMap<TermId, usize> = HashMap::new();
    for ip in start..end {
        let s = stmt[ip]?;
        first_of.entry(s).or_insert(ip);
        last_of.insert(s, ip);
    }
    for (s, &f) in &first_of {
        forbid(&mut no_cut, f + 1, last_of[s]);
    }
    // Across a jump: over a forward one, or into the loop of a backward one.
    for ip in start..end {
        for to in code[ip].targets() {
            let to = to as usize;
            if to > ip {
                forbid(&mut no_cut, ip + 1, to.saturating_sub(1));
            } else {
                forbid(&mut no_cut, to + 1, ip);
            }
        }
    }
    // Where each register is first and last written. The publication of an
    // enum's record counts as its last write: the segment that stores the
    // record is the one that publishes it.
    let mut first: HashMap<Reg, usize> = HashMap::new();
    let mut last: HashMap<Reg, usize> = HashMap::new();
    let mut touched: HashMap<Reg, Vec<usize>> = HashMap::new();
    for ip in start..end {
        for &r in &writes[ip] {
            first.entry(r).or_insert(ip);
            last.insert(r, ip);
            touched.entry(r).or_default().push(ip);
        }
    }
    for ip in start..end {
        if let Some(r) = published.get(&ip)
            && let Some(l) = last.get_mut(r)
        {
            *l = (*l).max(ip);
        }
        for r in &reads[ip] {
            if let Some(at) = touched.get_mut(r) {
                at.push(ip);
            }
        }
    }
    let mut slots: BTreeSet<Reg> = ext.iter().copied().collect();
    let mut seg_of = vec![0usize; len];
    let mut ends: Vec<usize>;
    loop {
        if !slots.iter().all(|r| storable(*r)) {
            return None;
        }
        for r in &slots {
            forbid(&mut no_cut, first[r] + 1, last[r]);
        }
        let mut cuts: BTreeSet<usize> = BTreeSet::new();
        for r in &slots {
            let mut c = last[r] + 1;
            while c < end && no_cut[c - start] {
                c += 1;
            }
            cuts.insert(c);
        }
        ends = cuts.into_iter().collect();
        // What follows the last stored value runs with it.
        *ends.last_mut()? = end;
        let mut k = 0;
        for ip in start..end {
            while ip >= ends[k] {
                k += 1;
            }
            seg_of[ip - start] = k;
        }
        let before = slots.len();
        for (r, at) in &touched {
            if !slots.contains(r) && at.iter().any(|ip| seg_of[ip - start] != seg_of[at[0] - start]) {
                slots.insert(*r);
            }
        }
        if slots.len() == before {
            break;
        }
    }
    if ends.len() < 2 {
        return None;
    }
    let mut out: Vec<(usize, Vec<Reg>)> = ends.iter().map(|e| (*e, Vec::new())).collect();
    for r in &slots {
        // Every write of a stored register is in the segment that stores it.
        let k = seg_of[last[r] - start];
        if seg_of[first[r] - start] != k {
            return None;
        }
        out[k].1.push(*r);
    }
    // A record is published by the segment that stores it.
    for ip in start..end {
        if let Some(r) = published.get(&ip)
            && !out[seg_of[ip - start]].1.contains(r)
        {
            return None;
        }
    }
    out.iter().all(|(_, own)| !own.is_empty()).then_some(out)
}

/// Wrap the runs of static instructions in `bc`'s root code in
/// `StaticSkip` / `StaticStore` and record the layout in `bc.statics`. See
/// the module docs for the rules. Runs after every other pass: it reads
/// registers and labels as they finally are, and nothing after it moves
/// code.
///
/// `observes`: the lowering preserves observations, so a skipped segment
/// must report what it observed (the module docs, "Observations").
pub fn apply(
    bc: &mut BytecodeProgram,
    program: &Program,
    analysis: &StaticAnalysis,
    natives: &NativeFnTable,
    plan: &StaticPlan,
    observes: bool,
    in_functions: bool,
) {
    let mut slots = apply_runs(bc, program, analysis, natives, plan, observes);
    bc.statics.root_slots = bc.statics.slots.len();
    bc.statics.root_runs = bc.statics.runs.len();
    slots.resize(bc.statics.root_slots, SlotFollow::default());
    // Values built inside function bodies, and which terms there are
    // invariant (the record templates use it too). Not where observations
    // are preserved: a skipped stretch would have to report the names bound
    // inside it, per call.
    let fn_plan = (in_functions && !observes).then(|| FnPlan::of(program, analysis, plan));
    if let Some(fn_plan) = &fn_plan {
        in_fn::apply(bc, program, analysis, natives, plan, fn_plan, &mut slots);
    }
    // Record templates tag values and move no instruction. Where
    // observations are preserved only constants and top-level values count
    // as static fields.
    bc.statics.template_sites = crate::record_template::apply(bc, program, plan, fn_plan.as_ref());
    follow(&mut bc.statics, slots, program, analysis);
}

/// Record what a reload needs to follow an edit through this lowering: the
/// program's declarations, and for each slot what it is matched by and what
/// it depends on (see the module docs, "Following the diff"). `slots` comes
/// with each slot's writers and enum tag filled in.
fn follow(
    layout: &mut StaticLayout,
    mut slots: Vec<SlotFollow>,
    program: &Program,
    analysis: &StaticAnalysis,
) {
    slots.resize(layout.slots.len(), SlotFollow::default());
    let decls: Vec<FollowDecl> = analysis
        .report
        .declarations
        .iter()
        .enumerate()
        .map(|(i, d)| FollowDecl {
            name: d.qualified.clone(),
            file: d.file_id,
            defs: d.defs.clone(),
            state: (d.kind == crate::static_classify::DeclKind::State)
                .then(|| program.get_term(d.term).state_key)
                .flatten()
                .map(|key| {
                    // What it was seeded from: its initializer's reads, not
                    // those of the statements that assign it afterwards (a
                    // counter set from a table on every run is not stale).
                    let mut deps = analysis.state_initializer_dependencies(d.term).unwrap_or_default();
                    deps.retain(|x| *x != i as u32);
                    (key, deps.into())
                }),
            cache: (d.kind == crate::static_classify::DeclKind::State)
                .then(|| analysis.state_cache_dependencies(d.term))
                .flatten()
                .map(|mut deps| {
                    deps.retain(|x| *x != i as u32);
                    deps.into()
                }),
        })
        .collect();
    let canonical: HashMap<TermId, &crate::static_classify::StaticDecl> =
        analysis.report.declarations.iter().map(|d| (d.term, d)).collect();
    let parents = crate::static_audit::block_parents(program);
    for (slot, info) in slots.iter_mut().zip(&layout.slots) {
        // Everything any writer of the register depends on. One writer the
        // classifier knows nothing about makes the whole set unknown.
        let mut deps: Option<BTreeSet<u32>> = Some(BTreeSet::new());
        if slot.origins.is_empty() {
            deps = None;
        }
        for &t in &slot.origins {
            let of = crate::static_audit::root_statement(program, &parents, t)
                .and_then(|root| analysis.root_dependencies(program, root));
            match (of, deps.as_mut()) {
                (Some(of), Some(all)) => all.extend(of),
                _ => deps = None,
            }
        }
        slot.deps = deps.map(|d| d.into_iter().collect());
        slot.literal = match slot.origins[..] {
            [t] => literal_held(program, t),
            _ => None,
        };
        // A writer with no position of its own (the record of an enum's
        // data) that belongs to a declaration is placed by the declaration,
        // which is in the dependency set; only the writers a reload has to
        // place itself stay.
        slot.origins.retain(|t| {
            program.source_map.get(*t).is_some_and(|s| s.start.line > 0)
                || crate::static_audit::root_statement(program, &parents, *t)
                    .and_then(|root| analysis.declaration_of(root))
                    .is_none()
        });
        slot.key = match &slot.enum_tag {
            // A tag is unique in a program, and no declaration's name
            // holds a NUL.
            Some(tag) => Some(format!("\u{0}enum\u{0}{tag}")),
            None => info
                .term
                .and_then(|t| canonical.get(&t))
                .filter(|d| d.kind != crate::static_classify::DeclKind::Enum)
                .map(|d| d.qualified.clone()),
        };
    }
    unnamed_keys(&mut slots, program);
    // A value built inside a function is matched by nothing and depends on
    // nothing a reload asks about: every reload rebuilds it.
    for slot in slots.iter_mut().skip(layout.root_slots) {
        *slot = SlotFollow::default();
    }
    // A key two slots share names neither.
    let mut seen: HashMap<String, usize> = HashMap::new();
    for slot in &slots {
        if let Some(k) = &slot.key {
            *seen.entry(k.clone()).or_default() += 1;
        }
    }
    for slot in &mut slots {
        if slot.key.as_ref().is_some_and(|k| seen.get(k).copied().unwrap_or(0) > 1) {
            slot.key = None;
        }
    }
    // What each segment's observation log depends on: every statement in
    // it, stored or not.
    let runs: Vec<RunFollow> = std::mem::take(&mut layout.run_origins)
        .into_iter()
        .map(|origins| {
            let mut deps: Option<BTreeSet<u32>> = Some(BTreeSet::new());
            for &t in &origins {
                let of = crate::static_audit::root_statement(program, &parents, t)
                    .and_then(|root| analysis.root_dependencies(program, root));
                match (of, deps.as_mut()) {
                    (Some(of), Some(all)) => all.extend(of),
                    _ => deps = None,
                }
            }
            RunFollow { deps: deps.map(|d| d.into_iter().collect()), origins }
        })
        .collect();
    layout.follow = Arc::new(FollowInfo { decls, slots, runs });
}

/// Keys for the slots that hold a value with no declaration of its own
/// (the `[1, 2, 3]` written inside a call, the `len(TILES)` hoisted out of
/// one): what a reload matches them by across two lowerings.
///
/// Such a value is written inside exactly one top-level statement. The key
/// is that statement's text, the shape the statement compiled to (the
/// operation, position and name of each of its top-level terms, and the
/// name of a `var` it initializes), and where in that sequence the value's
/// term is. Two programs that give the same
/// key compiled the same text to the same terms, so the term is the same
/// expression; whether what it refers to is unchanged is the dependency
/// set's question, as for a declaration. A statement written twice gives
/// its values the same keys, and a key two slots share is dropped.
fn unnamed_keys(slots: &mut [SlotFollow], program: &Program) {
    use std::hash::{Hash, Hasher};
    if slots.iter().all(|s| s.key.is_some()) {
        return;
    }
    let Some(root) = program.block_terms.get(&program.root_block) else { return };
    // Every positioned term of the root block, in block order.
    struct At {
        term: TermId,
        file: u16,
        start: u32,
        end: u32,
    }
    let placed: Vec<At> = root
        .iter()
        .filter_map(|t| {
            let span = program.source_map.get(*t).filter(|s| s.start.line > 0)?;
            Some(At {
                term: *t,
                file: span.file.0,
                start: span.start.offset,
                end: span.end.offset.max(span.start.offset),
            })
        })
        .collect();
    // The statements: the spans no other span contains.
    let mut order: Vec<usize> = (0..placed.len()).collect();
    order.cold_sort_by_key(|&i| (placed[i].file, placed[i].start, std::cmp::Reverse(placed[i].end)));
    let mut statements: Vec<(u16, u32, u32)> = Vec::new();
    for &i in &order {
        let a = &placed[i];
        match statements.last() {
            Some(&(file, _, end)) if file == a.file && a.end <= end => {}
            _ => statements.push((a.file, a.start, a.end)),
        }
    }
    let statement_of = |file: u16, start: u32| -> Option<usize> {
        let at = statements.partition_point(|s| (s.0, s.1) <= (file, start));
        let i = at.checked_sub(1)?;
        let (f, s, e) = statements[i];
        (f == file && s <= start && start < e.max(s + 1)).then_some(i)
    };
    // The terms of each statement that holds an unnamed slot.
    let position: HashMap<TermId, usize> =
        placed.iter().enumerate().map(|(i, a)| (a.term, i)).collect();
    let mut wanted: HashMap<usize, Vec<usize>> = HashMap::new();
    let slot_at = |slot: &SlotFollow| -> Option<(usize, usize)> {
        if slot.key.is_some() {
            return None;
        }
        let [t] = slot.origins[..] else { return None };
        let i = *position.get(&t)?;
        Some((statement_of(placed[i].file, placed[i].start)?, i))
    };
    for slot in slots.iter() {
        if let Some((st, _)) = slot_at(slot) {
            wanted.entry(st).or_default();
        }
    }
    if wanted.is_empty() {
        return;
    }
    for (i, a) in placed.iter().enumerate() {
        if let Some(st) = statement_of(a.file, a.start)
            && let Some(terms) = wanted.get_mut(&st)
        {
            terms.push(i);
        }
    }
    // What a statement's value is bound to, when the binding has no
    // position of its own: the cell of `var PARTS = []`. Without it the
    // statement is the text `[]`, which the next `var` shares.
    let mut bound: HashMap<usize, Vec<&str>> = HashMap::new();
    for t in root {
        if position.contains_key(t) {
            continue;
        }
        let term = program.get_term(*t);
        let (Some(name), Some(i)) = (term.name.as_deref(), term.inputs.first().and_then(|i| position.get(i)))
        else {
            continue;
        };
        if let Some(st) = statement_of(placed[*i].file, placed[*i].start)
            && wanted.contains_key(&st)
        {
            bound.entry(st).or_default().push(name);
        }
    }
    let mut texts: HashMap<u16, Vec<char>> = HashMap::new();
    let mut prefix: HashMap<usize, String> = HashMap::new();
    for (&st, terms) in &wanted {
        let (file, start, end) = statements[st];
        let chars = texts.entry(file).or_insert_with(|| {
            match program.source_map.files.get(file as usize) {
                Some(f) => f.source.chars().collect(),
                None => program.source.chars().collect(),
            }
        });
        let Some(text) = chars.get(start as usize..end as usize) else { continue };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        bound.get(&st).hash(&mut h);
        terms.len().hash(&mut h);
        for &i in terms {
            let term = program.get_term(placed[i].term);
            std::mem::discriminant(&term.op).hash(&mut h);
            (placed[i].start - start, placed[i].end - start).hash(&mut h);
            term.name.hash(&mut h);
            term.inputs.len().hash(&mut h);
        }
        let name = program
            .source_map
            .files
            .get(file as usize)
            .map(|f| f.name.as_str())
            .unwrap_or("");
        prefix.insert(st, format!("\u{0}{name}\u{0}{:016x}", h.finish()));
    }
    let keys: Vec<Option<String>> = slots
        .iter()
        .map(|slot| {
            let (st, i) = slot_at(slot)?;
            let at = wanted.get(&st)?.iter().position(|x| *x == i)?;
            Some(format!("{}\u{0}{at}", prefix.get(&st)?))
        })
        .collect();
    for (slot, key) in slots.iter_mut().zip(keys) {
        if key.is_some() {
            slot.key = key;
        }
    }
}

/// The runs and slots themselves. Returns, per slot, the terms that write
/// its register and the enum tag it is the data of.
fn apply_runs(
    bc: &mut BytecodeProgram,
    program: &Program,
    analysis: &StaticAnalysis,
    natives: &NativeFnTable,
    plan: &StaticPlan,
    observes: bool,
) -> Vec<SlotFollow> {
    let mut written_by: Vec<SlotFollow> = Vec::new();
    let mut layout = StaticLayout {
        id: NEXT_LAYOUT_ID.fetch_add(1, Ordering::Relaxed),
        observes,
        ..Default::default()
    };
    let n = bc.root.code.len();
    layout.root_instructions = n;
    if n == 0 || plan.roots.is_empty() {
        bc.statics = layout;
        return written_by;
    }
    let class = |t: TermId| analysis.term_class(t);
    let origin = |ip: usize| bc.root.origins.get(ip).copied().flatten();

    // The top-level statement each root instruction belongs to. An
    // instruction with no origin of its own (a loop's bookkeeping) goes with
    // the one before it, and leading ones with the first statement.
    let parents = crate::static_audit::block_parents(program);
    let mut stmt: Vec<Option<TermId>> = Vec::with_capacity(n);
    for ip in 0..n {
        let own = origin(ip).and_then(|t| crate::static_audit::root_statement(program, &parents, t));
        let prev = stmt.last().copied().flatten();
        stmt.push(own.or(prev));
    }
    if let Some(first) = stmt.iter().copied().flatten().next() {
        for s in stmt.iter_mut().take_while(|s| s.is_none()) {
            *s = Some(first);
        }
    }

    let mut reads: Vec<Vec<Reg>> = Vec::with_capacity(n);
    let mut writes: Vec<Vec<Reg>> = Vec::with_capacity(n);
    for inst in &bc.root.code {
        reads.push(inst.read_regs().to_vec());
        let mut w = Vec::new();
        inst.for_each_write(&bc.match_binds, |r| w.push(r));
        writes.push(w);
    }

    // Statements that are out as a whole.
    let mut demoted: HashSet<TermId> = HashSet::new();
    for ip in 0..n {
        let Some(s) = stmt[ip] else { continue };
        if !plan.roots.contains(&s) {
            continue;
        }
        let own_dynamic = origin(ip).is_some_and(|t| class(t) == TermClass::Dynamic);
        if own_dynamic || !skippable_inst(&bc.root.code[ip], program, natives) {
            demoted.insert(s);
        }
    }
    // Under observation, an instruction that edits a container in place is
    // only left out with the statement that built the container. The
    // optimizer writes in place where the program can no longer reach the
    // old value, but the observation buffer still names it: `let BASE =
    // [..]` that is rebuilt on every run, then `let cur = drop_last(BASE)`
    // in place, shows the shortened list under both names. A frame that
    // skipped the second statement would show the whole list under `BASE`.
    if observes {
        for ip in 0..n {
            let Some(s) = stmt[ip] else { continue };
            let container = match &bc.root.code[ip] {
                Inst::SetFieldInPlace { obj, .. } | Inst::SetIndexInPlace { obj, .. } => Some(*obj),
                Inst::BuiltinCall { args, in_place: true, .. } => args.first().copied(),
                _ => None,
            };
            let Some(container) = container else { continue };
            // The registers the container may have come through unchanged.
            let mut carried: Vec<Reg> = vec![container];
            let mut at = 0;
            while at < carried.len() {
                let r = carried[at];
                at += 1;
                for inst in &bc.root.code {
                    let from = match inst {
                        Inst::Move { dst, src } if *dst == r => Some(*src),
                        Inst::MatchArm { subject, term, arm, .. }
                            if bc.match_binds.get(&(*term, *arm)).is_some_and(|b| b.iter().any(|(_, x)| *x == r)) =>
                        {
                            Some(*subject)
                        }
                        _ => None,
                    };
                    if let Some(from) = from.filter(|f| !carried.contains(f)) {
                        carried.push(from);
                    }
                }
            }
            let foreign = (0..n).any(|w| stmt[w] != Some(s) && writes[w].iter().any(|r| carried.contains(r)));
            if foreign {
                demoted.insert(s);
            }
        }
    }

    let mut kind = vec![Kind::Dynamic; n];
    let mut tainted: HashSet<Reg> = HashSet::new();
    let mut bounds: Vec<(usize, usize)> = Vec::new();
    let mut run_of: Vec<Option<usize>> = vec![None; n];
    // Each round takes at least one statement out, so this ends.
    loop {
        for ip in 0..n {
            let stmt_dynamic = stmt[ip].is_none_or(|s| class(s) == TermClass::Dynamic);
            let own_dynamic = origin(ip).is_some_and(|t| class(t) == TermClass::Dynamic);
            kind[ip] = if stmt_dynamic || own_dynamic {
                Kind::Dynamic
            } else if stmt[ip].is_some_and(|s| plan.roots.contains(&s) && !demoted.contains(&s)) {
                Kind::Candidate
            } else {
                Kind::Always
            };
        }
        // A register any dynamic instruction writes is not static, whoever
        // else writes it.
        tainted.clear();
        for ip in 0..n {
            if kind[ip] == Kind::Dynamic {
                tainted.extend(writes[ip].iter().copied());
            }
        }
        let mut changed = false;
        for ip in 0..n {
            if kind[ip] == Kind::Candidate
                && reads[ip].iter().any(|r| tainted.contains(r))
                && let Some(s) = stmt[ip]
            {
                changed |= demoted.insert(s);
            }
        }
        if changed {
            continue;
        }

        bounds.clear();
        run_of.iter_mut().for_each(|r| *r = None);
        let mut ip = 0;
        while ip < n {
            if kind[ip] != Kind::Candidate {
                ip += 1;
                continue;
            }
            let start = ip;
            while ip < n && kind[ip] == Kind::Candidate {
                run_of[ip] = Some(bounds.len());
                ip += 1;
            }
            bounds.push((start, ip));
        }
        // Control enters a run at its first instruction and leaves it at its
        // end, or the run cannot be jumped over.
        for ip in 0..n {
            for to in bc.root.code[ip].targets() {
                let to = to as usize;
                if let Some(k) = run_of[ip] {
                    let (s, e) = bounds[k];
                    if (to < s || to > e)
                        && let Some(st) = stmt[ip]
                    {
                        changed |= demoted.insert(st);
                    }
                }
                if to < n
                    && let Some(j) = run_of[to]
                    && run_of[ip] != Some(j)
                    && to != bounds[j].0
                    && let Some(st) = stmt[to]
                {
                    changed |= demoted.insert(st);
                }
            }
        }
        if !changed {
            break;
        }
    }
    layout.candidate_runs = bounds.len();
    if bounds.is_empty() {
        bc.statics = layout;
        return written_by;
    }

    // Registers that reach the container operand of an in-place instruction,
    // back through what carries a value unchanged. No slot may fill one.
    let mut in_place: HashSet<Reg> = HashSet::new();
    for inst in &bc.root.code {
        match inst {
            Inst::SetFieldInPlace { obj, .. } | Inst::SetIndexInPlace { obj, .. } => {
                in_place.insert(*obj);
            }
            Inst::BuiltinCall { args, in_place: true, .. } => {
                in_place.extend(args.first().copied());
            }
            _ => {}
        }
    }
    loop {
        let before = in_place.len();
        for inst in &bc.root.code {
            match inst {
                Inst::Move { dst, src } if in_place.contains(dst) => {
                    in_place.insert(*src);
                }
                Inst::MatchArm { subject, term, arm, .. } => {
                    let binds = bc.match_binds.get(&(*term, *arm));
                    if binds.is_some_and(|b| b.iter().any(|(_, r)| in_place.contains(r))) {
                        in_place.insert(*subject);
                    }
                }
                _ => {}
            }
        }
        if in_place.len() == before {
            break;
        }
    }

    // The record each `__enum_data` call publishes, and the variant it is
    // the data of. A run that publishes one keeps the record in a slot,
    // whoever else reads it: that is what marks it immutable, what refuses
    // a record that cannot be kept, and what makes the run something a
    // frame can skip at all (nothing reads the call's own result).
    let mut published: HashMap<usize, Reg> = HashMap::new();
    let mut published_name: HashMap<Reg, String> = HashMap::new();
    let mut published_tag: HashMap<Reg, String> = HashMap::new();
    for (ip, inst) in bc.root.code.iter().enumerate() {
        let Inst::BuiltinCall { name, args, .. } = inst else { continue };
        if program.get_string_constant(*name) != Some(crate::program::ENUM_DATA_BUILTIN) {
            continue;
        }
        let Some(&record) = args.get(1) else { continue };
        published.insert(ip, record);
        let tag = origin(ip)
            .and_then(|t| program.get_term(t).inputs.first().copied())
            .and_then(|t| match program.get_term(t).op {
                TermOp::Constant(c) => program.get_string_constant(c),
                _ => None,
            });
        if let Some(tag) = tag {
            published_name.insert(record, format!("enum data of {tag}"));
            published_tag.insert(record, tag.to_string());
        }
    }

    let mut readers: HashMap<Reg, Vec<usize>> = HashMap::new();
    for (ip, rs) in reads.iter().enumerate() {
        for r in rs {
            readers.entry(*r).or_default().push(ip);
        }
    }

    // Which stretches are kept, and where each is cut.
    let storable = |r: Reg| !tainted.contains(&r) && !in_place.contains(&r);
    let mut segments: Vec<Segment> = Vec::new();
    let mut kept: Vec<Kept> = Vec::new();
    for &(start, end) in &bounds {
        let stretch = &bc.root.code[start..end];
        if stretch.iter().map(weight).sum::<u32>() < MIN_WEIGHT {
            continue;
        }
        let mut written: Vec<Reg> = (start..end).flat_map(|ip| writes[ip].iter().copied()).collect();
        written.cold_sort();
        written.dedup();
        let records: HashSet<Reg> = (start..end).filter_map(|ip| published.get(&ip).copied()).collect();
        // A record this stretch publishes but does not build cannot be kept
        // by it; the publication then runs every time.
        if !records.iter().all(|r| written.binary_search(r).is_ok()) {
            continue;
        }
        // What anything outside the stretch reads: every one of those gets
        // a slot, whoever the reader is. A later stretch that is rebuilt
        // while this one is skipped reads the kept value, not a new copy.
        let ext: Vec<Reg> = written
            .iter()
            .copied()
            .filter(|r| {
                bc.root.result_reg == Some(*r)
                    || records.contains(r)
                    || readers.get(r).is_some_and(|at| at.iter().any(|ip| !(start..end).contains(ip)))
            })
            .collect();
        // A stretch nothing reads always executes: an unused failing
        // binding raises at its line on every run.
        if ext.is_empty() {
            continue;
        }
        let parts = cut(start, end, &ext, &bc.root.code, &stmt, &reads, &writes, &published, &storable)
            .or_else(|| ext.iter().all(|r| storable(*r)).then(|| vec![(end, ext.clone())]));
        let Some(parts) = parts else { continue };
        let from = segments.len();
        let mut at = start;
        for (to, own) in parts {
            segments.push(Segment { start: at, end: to, own, index: 0, first_slot: 0, stretch: kept.len() });
            at = to;
        }
        kept.push(Kept { start, end, segments: from..segments.len(), group: None });
    }

    // Number the runs and the slots in code order.
    let decl_names: HashMap<TermId, &str> = analysis
        .report
        .declarations
        .iter()
        .map(|d| (d.term, d.qualified.as_str()))
        .collect();
    let mut writer_term: HashMap<Reg, TermId> = HashMap::new();
    let mut writer_terms: HashMap<Reg, Vec<TermId>> = HashMap::new();
    // A register some instruction with no term behind it writes: nothing
    // says what that value depends on.
    let mut unattributed: HashSet<Reg> = HashSet::new();
    for ip in 0..n {
        match origin(ip) {
            Some(t) => {
                for r in &writes[ip] {
                    writer_term.insert(*r, t);
                    let all = writer_terms.entry(*r).or_default();
                    if !all.contains(&t) {
                        all.push(t);
                    }
                }
            }
            None => unattributed.extend(writes[ip].iter().copied()),
        }
    }
    let allocations = |code: &[Inst]| {
        code.iter()
            .filter(|i| {
                matches!(
                    i,
                    Inst::AllocList { .. }
                        | Inst::AllocMap { .. }
                        | Inst::AllocMapSpread { .. }
                        | Inst::AllocElement { .. }
                )
            })
            .count()
    };
    let mut slot_of: HashMap<Reg, u32> = HashMap::new();
    for stretch in kept.iter_mut() {
        if stretch.segments.len() > 1 {
            stretch.group = Some(layout.runs.len() as u32);
            layout.runs.push(StaticRun {
                instructions: stretch.end - stretch.start,
                allocations: allocations(&bc.root.code[stretch.start..stretch.end]),
                ..Default::default()
            });
        }
        for seg in &mut segments[stretch.segments.clone()] {
            seg.index = layout.runs.len() as u32;
            seg.first_slot = layout.slots.len() as u32;
            for r in &seg.own {
                // A root term's register is its flat register, so the term
                // that names the value is the root term with this register
                // when there is one, else whatever instruction wrote it.
                let term = plan
                    .roots
                    .iter()
                    .copied()
                    .find(|t| program.get_term(*t).register.0 == *r && decl_names.contains_key(t))
                    .or_else(|| writer_term.get(r).copied());
                slot_of.insert(*r, layout.slots.len() as u32);
                layout.slots.push(StaticSlotInfo {
                    name: published_name.get(r).cloned().or_else(|| {
                        term.and_then(|t| {
                            decl_names
                                .get(&t)
                                .map(|s| s.to_string())
                                .or_else(|| program.get_term(t).name.clone())
                        })
                    }),
                    at: term.and_then(|t| crate::static_audit::position(program, t)),
                    term,
                    is_const: term.is_some_and(|t| program.get_term(t).is_const),
                    function: None,
                });
                written_by.push(SlotFollow {
                    key: None,
                    deps: None,
                    origins: if unattributed.contains(r) {
                        Vec::new()
                    } else {
                        writer_terms.get(r).cloned().unwrap_or_default()
                    },
                    enum_tag: published_tag.get(r).cloned(),
                    literal: None,
                });
            }
            let stores: Vec<u32> = (0..seg.own.len() as u32).map(|i| seg.first_slot + i).collect();
            if let Some(g) = stretch.group {
                layout.runs[g as usize].feeds.extend(stores.iter().copied());
            }
            layout.runs.push(StaticRun {
                feeds: stores.clone(),
                stores,
                reads: Vec::new(),
                group: stretch.group,
                instructions: seg.end - seg.start,
                allocations: allocations(&bc.root.code[seg.start..seg.end]),
            });
        }
    }
    // The kept values each segment is built from directly.
    for seg in &segments {
        let mut from: BTreeSet<u32> = BTreeSet::new();
        for ip in seg.start..seg.end {
            from.extend(reads[ip].iter().filter(|r| !seg.own.contains(r)).filter_map(|r| slot_of.get(r)));
        }
        layout.runs[seg.index as usize].reads = from.into_iter().collect();
    }
    if observes {
        layout.run_origins = vec![Vec::new(); layout.runs.len()];
        for seg in &segments {
            let mut seen: HashSet<TermId> = HashSet::new();
            layout.run_origins[seg.index as usize] =
                (seg.start..seg.end).filter_map(origin).filter(|t| seen.insert(*t)).collect();
        }
    }
    layout.index();
    if layout.runs.is_empty() {
        bc.statics = layout;
        return written_by;
    }

    // Insert the instructions and move every label. In front of an old
    // instruction go, in this order: the store of the segment that ends
    // there, the skip of the group that starts there, the skip of the
    // segment that starts there.
    let seg_start: HashMap<usize, usize> = segments.iter().enumerate().map(|(i, s)| (s.start, i)).collect();
    let seg_end: HashMap<usize, usize> = segments.iter().enumerate().map(|(i, s)| (s.end, i)).collect();
    let group_start: HashMap<usize, usize> = kept
        .iter()
        .enumerate()
        .filter(|(_, k)| k.group.is_some())
        .map(|(i, k)| (k.start, i))
        .collect();
    let mut seg_at: Vec<Option<usize>> = vec![None; n];
    for (i, s) in segments.iter().enumerate() {
        seg_at[s.start..s.end].iter_mut().for_each(|x| *x = Some(i));
    }
    let slots_of = |seg: &Segment| -> Vec<(u32, Reg)> {
        seg.own.iter().enumerate().map(|(i, r)| (seg.first_slot + i as u32, *r)).collect()
    };
    let old_code = std::mem::take(&mut bc.root.code);
    let old_origins = std::mem::take(&mut bc.root.origins);
    let mut code: Vec<Inst> = Vec::with_capacity(n + 2 * layout.runs.len());
    let mut origins: Vec<Option<TermId>> = Vec::with_capacity(code.capacity());
    // Where each old instruction lands, and where what was put in front of
    // it does.
    let mut new_pos: Vec<usize> = vec![0; n + 1];
    let mut skip_pos: Vec<usize> = vec![0; segments.len()];
    let mut store_pos: Vec<usize> = vec![0; segments.len()];
    let mut group_pos: Vec<usize> = vec![0; kept.len()];
    // Which old instruction each new one was, for the labels.
    let mut was: Vec<Option<usize>> = Vec::with_capacity(code.capacity());
    let mut old = old_code.into_iter().zip(old_origins.into_iter().chain(std::iter::repeat(None)));
    for ip in 0..=n {
        if let Some(&i) = seg_end.get(&ip) {
            store_pos[i] = code.len();
            code.push(Inst::StaticStore { slots: slots_of(&segments[i]).into() });
            origins.push(None);
            was.push(None);
        }
        if let Some(&k) = group_start.get(&ip) {
            // A frame that skips the group loads what anything outside the
            // stretch reads; the rest is only read by the stretch itself.
            let stretch = &kept[k];
            let outside = |r: &Reg| {
                bc.root.result_reg == Some(*r)
                    || readers
                        .get(r)
                        .is_some_and(|at| at.iter().any(|ip| !(stretch.start..stretch.end).contains(ip)))
            };
            let loads: Vec<(u32, Reg)> = segments[stretch.segments.clone()]
                .iter()
                .flat_map(slots_of)
                .filter(|(_, r)| outside(r))
                .collect();
            group_pos[k] = code.len();
            code.push(Inst::StaticSkip { after: 0, run: stretch.group.unwrap_or(0), slots: loads.into() });
            origins.push(None);
            was.push(None);
        }
        if let Some(&i) = seg_start.get(&ip) {
            skip_pos[i] = code.len();
            code.push(Inst::StaticSkip {
                after: 0,
                run: segments[i].index,
                slots: slots_of(&segments[i]).into(),
            });
            origins.push(None);
            was.push(None);
        }
        new_pos[ip] = code.len();
        if let Some((inst, o)) = old.next() {
            code.push(inst);
            origins.push(o);
            was.push(Some(ip));
        }
    }
    // Where control goes that enters segment `i` from outside it.
    let entry = |i: usize| -> usize {
        let stretch = &kept[segments[i].stretch];
        match stretch.group {
            Some(_) if stretch.segments.start == i => group_pos[segments[i].stretch],
            _ => skip_pos[i],
        }
    };
    let retarget = |from: usize, to: usize| -> Label {
        let from_seg = seg_at.get(from).copied().flatten();
        // A jump out of a segment to its end lands on the store.
        if let Some(i) = from_seg
            && segments[i].end == to
        {
            return store_pos[i] as Label;
        }
        // A jump to a segment's first instruction from outside lands on the
        // skip.
        if let Some(&i) = seg_start.get(&to)
            && from_seg != Some(i)
        {
            return entry(i) as Label;
        }
        new_pos[to.min(n)] as Label
    };
    let group_of: HashMap<u32, usize> =
        kept.iter().enumerate().filter_map(|(k, s)| Some((s.group?, k))).collect();
    let segment_of: HashMap<u32, usize> = segments.iter().enumerate().map(|(i, s)| (s.index, i)).collect();
    for (inst, from) in code.iter_mut().zip(&was) {
        match (inst, from) {
            (Inst::StaticSkip { after, run, .. }, _) => {
                *after = if let Some(&k) = group_of.get(run) {
                    // Past every segment and the last store.
                    new_pos[kept[k].end] as Label
                } else {
                    // Past the segment and its store: onto the next
                    // segment's skip, or out of the stretch.
                    let i = segment_of[run];
                    let stretch = &kept[segments[i].stretch];
                    if i + 1 < stretch.segments.end {
                        skip_pos[i + 1] as Label
                    } else {
                        new_pos[stretch.end] as Label
                    }
                };
            }
            (other, Some(from)) => other.for_each_target_mut(|to| *to = retarget(*from, *to as usize)),
            _ => {}
        }
    }
    bc.root.code = code;
    bc.root.origins = origins;
    bc.statics = layout;
    written_by
}
