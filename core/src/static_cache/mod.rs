//! The static-value cache: top-level values that depend on no dynamic data
//! are built once and kept on the stack between runs.
//!
//! A host re-runs the whole script every frame, so without this every
//! top-level table is rebuilt every frame. [`crate::static_classify`] says
//! which top-level terms are *static*: a function of the source text alone.
//! Under [`OptFlags::static_cache`](crate::backend::OptFlags) the root code is
//! lowered with extra instructions around the static ones, and a stack keeps
//! what they computed:
//!
//! ```text
//!       static_skip run 0 [r7 = s0, r9 = s1] -> L     ; the group: every value kept? load, jump
//!       static_skip run 1 [r7 = s0] -> A              ; one value: kept? load, jump
//!       ...the instructions that build r7, exactly as they lower without the cache...
//!       static_store [s0 = r7]
//!   A:  static_skip run 2 [r9 = s1] -> L
//!       ...the instructions that build r9...
//!       static_store [s1 = r9]
//!   L:  ...
//! ```
//!
//! **No instruction is moved or removed.** With the flag off the code is the
//! same code without those instructions, which is the oracle the cache is
//! held to (design: `docs/proposals/static-values.md`, section 3; implementation:
//! `docs/internals/static-values.md`, "The cache: stretches, segments and slots").
//!
//! # Stretches, segments and slots
//!
//! The pass works on the lowered root code, after every other pass, because
//! that is where it can see what it must not break:
//!
//! - A **candidate** instruction belongs to a top-level statement whose term
//!   is static *data* and is in the [`StaticPlan`] (not a function, not a
//!   value that reaches a write), and is of a kind that is safe to leave out:
//!   no `state`, no cell, no `return`, no call of a native that is not
//!   constant. A statement with one instruction that fails this is out as a
//!   whole. So is one that reads a register some dynamic instruction writes
//!   (the classifier says that cannot happen; lowering artifacts are checked
//!   here rather than trusted).
//! - A **stretch** is a maximal sequence of candidate instructions. Lowering
//!   can put one statement's instruction in the middle of another's (a
//!   constant materialized where a loop first uses it), so a statement may
//!   be several stretches; one that control flow enters or leaves anywhere
//!   but at its two ends is not a stretch, and the statement that caused it
//!   is out. A function declaration ends a stretch: its `MakeClosure` runs
//!   on every run, where it stands.
//! - A stretch is cut into **segments**, one behind each value that
//!   something outside its own segment reads (`cut`). A segment has a
//!   `StaticSkip` in front and a `StaticStore` behind, so each such value is
//!   built, stored and rebuilt alone. A cut is never placed inside a
//!   top-level statement or across a jump, so a loop and its result are one
//!   segment. A stretch of several segments has one more `StaticSkip` in
//!   front, the **group**, which is the only check a frame makes when every
//!   value of the stretch is kept.
//! - A register gets a **slot** when anything outside the segment that
//!   writes it reads it: dynamic code, a closure capture, a static statement
//!   that is not skippable (a top-level `assert`), the program's result,
//!   and another segment. The last is what keeps sharing intact: `let A =
//!   [P, 1]` and `let B = [P, 2]` hold one `P`, so when `B` is rebuilt it
//!   must be handed the `P` that the kept `A` holds, not a new one. A value
//!   only its own segment reads (the records of a table literal, a list
//!   mapped into the value that is read) has no slot and is built with it.
//! - A stretch whose values nothing reads always executes: an unused
//!   `let BAD = XS[7]` still raises at its line, on every run. So does a
//!   stretch that allocates nothing ([`MIN_WEIGHT`]): loading two numbers
//!   costs less than testing for them. What follows the last value of a
//!   stretch and is read by nothing belongs to the last segment.
//!
//! - **Enum constant data.** `enum Kind  park(code: 2) end` publishes one
//!   record per variant into the stack's enum table, by a call the
//!   declaration makes on every run. Where the data is static that call is a
//!   candidate like any other, and the record it publishes gets a slot
//!   whoever reads it, stored by the segment that publishes it: a frame that
//!   skips the segment leaves the published record where the first run put
//!   it. The enum table and this one are emptied together, so a kept slot
//!   always has its record published.
//!
//! A segment that raises never reaches its `StaticStore`, so its value is
//! not kept and it raises again on the next run, at the same place. The
//! values stored in front of it are kept.
//!
//! # What keeps a kept value from changing
//!
//! Three layers, the first two static and the last one at run time:
//!
//! 1. **A value that is mutated is never kept.** [`StaticPlan`] leaves out
//!    every top-level term whose value reaches the container operand of a
//!    write or of a mutating builtin (`let by_sec = [0, 0, 0]` then
//!    `by_sec[i] = v`), and the pass refuses a slot to any register that
//!    reaches an in-place instruction.
//! 2. **A slot load is never a fresh root.** Escape analysis and the last-use
//!    pass are handed the plan and will not rewrite a mutation in place on a
//!    term a slot may fill (`escape::analyze_with_static_roots`,
//!    `lastuse::apply_with_static_roots`).
//! 3. **The immutable bit.** `StaticStore` marks the value and every
//!    container under it ([`Heap::mark_immutable`](crate::heap::Heap::mark_immutable));
//!    the in-place heap operations copy such an object instead of editing
//!    it. This is what holds when a kept table is handed to a function that
//!    writes its parameter, or an element of it is edited through an alias.
//!
//! A kept value holds no function, `var` cell or host handle: one that does is not stored, its slots are rejected for the life
//! of the table, and [`StaticSlots::rejected`] says so.
//!
//! # Lifetime
//!
//! The table belongs to the [`Stack`](crate::stack::Stack), is a GC root, and
//! is stamped with the lowering it was filled under
//! ([`StaticLayout::id`], new for every lowering, so for every program and
//! every flag set) and the revision of the program's constant table (moved
//! by a literal patched in place). A stack that meets any other stamp starts
//! empty. `transfer_stack_state` clears it with the closures, the enum data
//! and the memo records.
//!
//! # Following the diff
//!
//! [`Env::reload_program`](crate::env::Env::reload_program) and
//! [`Env::set_config_value`](crate::env::Env::set_config_value) put back,
//! after that clearing, the values the edit cannot have changed
//! (`env/static_follow.rs` decides which; [`StaticSlots::install`] takes the
//! answer). A slot is one of three things afterwards:
//!
//! - **kept**: filled with the value it held. Its declaration is not inside
//!   anything the edit touched, the set of declarations it depends on
//!   ([`SlotFollow::deps`], from the classifier) has the same names in
//!   the old and the new program, and none of them is inside anything the
//!   edit touched either.
//! - **rebuilt**: empty, with the old value remembered beside it. The run
//!   executes on the next frame, and a `StaticStore` that finds the new
//!   value [`identical`] to the remembered one keeps the old heap value, so
//!   whatever holds the old one keeps holding the current one.
//! - **deferred**: filled with the value it held although the edit changed
//!   it, because its last build was slow and the edit is one tick of a drag
//!   ([`StaticDebounce`]). It is rebuilt when the drag pauses.
//!
//! A segment executes whenever a slot it stores is empty, so a rebuilt value
//! is built alone: the segments around it are skipped, and it reads the
//! kept values of those it is built from out of their slots. Two things
//! keep that from being told apart from a rebuild of everything:
//!
//! - A value is kept only together with the values its segment read
//!   ([`StaticRun::reads`]) and with those of the same store. Beside a
//!   rebuilt one it would hold the object the rebuild replaced.
//! - A rebuilt value takes the place of an [`identical`] old one only when
//!   it holds no kept object the old one does not ([`replaces`]).
//!
//! An enum's data lives in the stack's enum table as well as in its slot,
//! and a reload empties that table: a kept record is published again by the
//! reload, and one that is rebuilt is never swapped for the old one, because
//! the segment has already published the new.
//!
//! # Observations
//!
//! A host that reads the last value bound to every named term
//! ([`crate::observe`]: Garden's panels, `--report observe`) must read the same
//! thing from a frame that skipped a segment as from one that ran it. So
//! where the lowering preserves observations ([`StaticLayout::observes`]) a
//! segment that executes writes down what was observed while it did, in the
//! functions it called too, one value per term (the buffer is last write
//! wins, and nothing else runs inside a segment, so the last value of each
//! term is all a reader can ever see of it). The `StaticStore` keeps that
//! log with the stack, and a `StaticSkip` that is taken records it again,
//! where the segment stood. This is what a memoized scope does with
//! `Dep::Observed`.
//!
//! The log is part of what a skip needs: a segment counts as built only
//! when it has one ([`StaticSlots::keep_log`]). A reload that leaves the
//! lowering in place (moved text, a patched literal) hands on the log of a
//! segment the edit did not reach, which is asked of every statement in
//! the segment and not only of the ones whose values are stored
//! ([`RunFollow`]): `let K10 = K9` is in the code for its name alone, has
//! no slot, and its segment's log names its value. A reload that
//! recompiles hands on none, since a log names terms of the old program.
//! A segment left with its values and no log executes once more, on the
//! next frame, to write it again, and its `StaticStore` puts the kept
//! values back in the registers (and the kept record of an enum back in
//! the enum table): the values, and what holds them, are as kept as they
//! are with observations off. A log entry that named the value built in
//! place of a kept one names the kept one. A segment whose rebuild a drag
//! put off keeps its log with its old values.
//!
//! One thing is not kept that would be without observations: a statement
//! that edits in place a container another statement built (`apply_runs`).
//! The optimizer edits in place where the program can no longer reach the
//! old value, but the buffer still names it, and shows the edit.
//!
//! The values a log holds are roots for the collector. They are the ones
//! the observation buffer would hold until the next run anyway; with the
//! cache on they are held for as long as the segment is kept.
//!
//! # Inside function bodies
//!
//! A function that builds the same value on every call is given a slot
//! for it too, by the same two instructions in the function's own code:
//! the [`in_fn`] module, which has its own rules for what "the same value
//! on every call" takes (the classifier's "static" is not enough inside a
//! function) and for what it does not keep. Those slots and runs come
//! behind the top-level ones in the layout ([`StaticLayout::root_slots`],
//! [`StaticLayout::root_runs`]); everything above is about the top-level
//! ones, and where the two differ (reloads, observations, timing) that
//! module says how.
//!
//! The cache is off under the `baseline` and `explain` policies, for
//! run-once `petal run`, whenever the per-term trace is preserved (a
//! skipped run records nothing for it, and what it would have recorded is
//! every instruction, not one value per name), and under the static audit.

// The passes below walk instruction positions: one `ip` indexes the code and
// the per-instruction tables beside it (statement, reads, writes, origins),
// and is compared with other positions. Iterating one of the tables instead
// would hide that they are parallel.
#![allow(clippy::needless_range_loop)]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use crate::backend::bytecode::isa::Reg;
use crate::program::{BlockId, Program, StateKey, TermId, TermOp};
use crate::source_map::FileId;
use crate::static_classify::{StaticAnalysis, TermClass};

mod apply;
mod in_fn;
mod slots;

pub use apply::apply;
pub use in_fn::FnPlan;
pub use slots::{
    ObservationLog, Seed, StaticDebounce, StaticSlots, StaticStats, identical,
    identical_but_for_frozen, replaces,
};

/// A stretch lighter than this is not worth a check per run. Counted in
/// allocations, with a call or a loop taken to be two. One is enough: a
/// kept list costs one instruction a frame and no allocation, where
/// building it costs at least the allocation. A stretch of weight zero
/// loads and computes scalars, which a check does not beat.
pub const MIN_WEIGHT: u32 = 1;

// ---------------------------------------------------------------------------
// The layout: what one lowering's static instructions refer to
// ---------------------------------------------------------------------------

/// What one slot holds, for a report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaticSlotInfo {
    /// The declaration whose value it is (`TILES`, `lib::BASE`); `None` for
    /// an unnamed value a later statement reads.
    pub name: Option<String>,
    /// `file:line` of the term that produces it.
    pub at: Option<String>,
    /// That term.
    pub term: Option<TermId>,
    /// Declared with `const`: the author asked for it to be constant, so a
    /// value that cannot be kept is worth saying louder.
    pub is_const: bool,
    /// For a value built inside a function body (see [`in_fn`]): the
    /// function's name. `None` for a top-level value.
    pub function: Option<String>,
}

impl StaticSlotInfo {
    /// The words for a value built inside a function body that the check
    /// ([`StaticSlots::set_check`]) found different from the one kept.
    pub fn mismatch_message(&self) -> String {
        format!(
            "a value kept for {}{} was built different on a later call",
            self.function.as_deref().unwrap_or("a function"),
            self.at.as_ref().map(|a| format!(" ({a})")).unwrap_or_default()
        )
    }

    /// The words for the one difference a correct cache has: the kept value
    /// was frozen by the program and the same value built again is not
    /// ([`identical_but_for_frozen`]).
    pub fn frozen_message(&self) -> String {
        format!(
            "the value kept for {}{} has been frozen and the same value built again is not: \
             `freeze` reached the one value every call returns",
            self.function.as_deref().unwrap_or("a function"),
            self.at.as_ref().map(|a| format!(" ({a})")).unwrap_or_default()
        )
    }
}

/// What a reload needs to know about one slot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotFollow {
    /// What a reload matches this slot by across two lowerings: the
    /// module-qualified name of the declaration whose value it is; for a
    /// value with no declaration of its own (the `[1, 2, 3]` written inside
    /// a call) a key made of its statement's text and shape, which starts
    /// with a NUL (see `unnamed_keys`). `None` for a key two slots of one
    /// lowering would share; such a slot is rebuilt by every reload that
    /// recompiles.
    pub key: Option<String>,
    /// Every declaration the value depends on, the slot's own included, as
    /// sorted indices into [`FollowInfo::decls`]. `None` when that is not
    /// known, which a reload takes to mean "everything".
    pub deps: Option<Box<[u32]>>,
    /// The terms whose instructions write the slot's register: where the
    /// value is written in the source, for a reload asking whether an edit
    /// was inside it.
    pub origins: Vec<TermId>,
    /// For the record an enum variant's constant data publishes: the
    /// variant's tag (`Kind.park`).
    pub enum_tag: Option<String>,
    /// The one literal whose load is the only thing that writes the slot's
    /// register (or whose value a setting's `tunable(v, …)`, the only
    /// writer, returns), when that is all the slot holds: its value is the
    /// literal's, whatever a run would say.
    pub literal: Option<TermId>,
}

/// The literal a slot written only by `t` holds: `t` itself when it loads a
/// constant, or the value literal of a setting's `tunable(v, …)`, which
/// returns `v` (the bounds do not change it). A drag of the setting patches
/// that literal, and the slot holds what it says now.
fn literal_held(program: &Program, t: TermId) -> Option<TermId> {
    let term = program.get_term(t);
    match term.op {
        TermOp::Constant(_) => Some(t),
        TermOp::BuiltinCall(name)
            if matches!(
                program.constants.get(name),
                crate::constant_table::ConstantValue::String(s) if s == "tunable"
            ) =>
        {
            let v = *term.inputs.first()?;
            matches!(program.get_term(v).op, TermOp::Constant(_)).then_some(v)
        }
        _ => None,
    }
}

impl SlotFollow {
    /// The module-qualified name of the declaration whose value the slot
    /// holds, when it is one.
    pub fn declaration(&self) -> Option<&str> {
        if self.enum_tag.is_some() {
            return None;
        }
        self.key.as_deref().filter(|k| !k.starts_with('\u{0}'))
    }
}

/// One declaration of a program, as a reload needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowDecl {
    /// Module-qualified name (`TILES`, `lib::BASE`).
    pub name: String,
    pub file: FileId,
    /// The terms that bind it: where it is written.
    pub defs: Vec<TermId>,
    /// For a top-level `state`: its key, and what its initializer depends
    /// on (indices into [`FollowInfo::decls`], sorted, closed transitively).
    pub state: Option<(StateKey, Box<[u32]>)>,
    /// For a top-level `state` that code fills behind a test of a cell the
    /// same branch writes (a cache): what the values written there depend
    /// on, as `state`'s indices are
    /// ([`StaticAnalysis::state_cache_dependencies`]). `None` for every
    /// other declaration.
    pub cache: Option<Box<[u32]>>,
}

/// What a reload needs to know about a lowering to follow an edit through
/// it: every declaration with where it is written and what each `state`
/// initializer reads (in the classifier's report order), and for each slot
/// what it is matched by and what it depends on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FollowInfo {
    pub decls: Vec<FollowDecl>,
    /// One per slot of the layout.
    pub slots: Vec<SlotFollow>,
    /// One per run of the layout: what a segment's observation log depends
    /// on. Empty where the lowering does not observe.
    pub runs: Vec<RunFollow>,
}

/// What a reload needs to know about one segment to say whether what it
/// observed still holds (the module docs, "Observations"). This is wider
/// than what its slots depend on: a segment also holds the statements
/// nothing reads (`let K10 = K9`, kept in the code for its name alone),
/// and the log names their values too.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunFollow {
    /// Every declaration a statement of the segment depends on, as sorted
    /// indices into [`FollowInfo::decls`]. `None` when that is not known.
    pub deps: Option<Box<[u32]>>,
    /// The terms the segment's instructions belong to: where it is written.
    pub origins: Vec<TermId>,
}

/// One `StaticSkip`: a segment of static instructions that builds some
/// values and stores them, or a group of consecutive segments that a frame
/// jumps over together when every one of them is built.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaticRun {
    /// Every slot that must be filled for the skip to be taken: for a
    /// segment the slots it stores, for a group those of all its segments.
    pub feeds: Vec<u32>,
    /// The slots its own `StaticStore` fills. Empty for a group.
    pub stores: Vec<u32>,
    /// The slots of other segments whose registers its instructions read:
    /// the kept values it is built from directly. Empty for a group.
    pub reads: Vec<u32>,
    /// The group the segment is inside, when its stretch has more than one
    /// segment.
    pub group: Option<u32>,
    /// How many root instructions a skip does not execute. The calls among
    /// them run more: this is a floor on what a skip saves.
    pub instructions: usize,
    /// How many of those allocate a list, record or element directly.
    pub allocations: usize,
}

impl StaticRun {
    /// A group of segments: it stores nothing itself.
    pub fn is_group(&self) -> bool {
        self.stores.is_empty()
    }
}

/// The static-value side of one lowering (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct StaticLayout {
    /// Unique to this lowering; 0 when the program was lowered without the
    /// cache. What a stack's table is stamped with.
    pub id: u64,
    pub slots: Vec<StaticSlotInfo>,
    pub runs: Vec<StaticRun>,
    /// Slot -> the runs that feed it (the inverse of [`StaticRun::feeds`]).
    feeders: Vec<Vec<u32>>,
    /// Run -> the segments it is the group of, in code order. Empty for a
    /// segment.
    members: Vec<Vec<u32>>,
    /// The lowering preserves observations: a segment keeps a log of what
    /// was observed while it executed, and a skip records it again (see the
    /// module docs, "Observations").
    pub observes: bool,
    /// Per run, the terms of its instructions, on the way to
    /// [`FollowInfo::runs`].
    run_origins: Vec<Vec<TermId>>,
    /// Runs of candidate instructions the pass found, skippable or not.
    pub candidate_runs: usize,
    /// Root instructions before the pass added its own.
    pub root_instructions: usize,
    /// How many of `slots` and of `runs` belong to the root code: the
    /// first ones. The rest are values built inside function bodies
    /// ([`in_fn`]), one run per kept stretch of a function's code.
    pub root_slots: usize,
    pub root_runs: usize,
    /// The program's declarations, for a reload (see "Following the diff").
    pub follow: Arc<FollowInfo>,
    /// Record literals marked as templates (`crate::record_template`): a
    /// stack keeps one site per literal beside its slots.
    pub template_sites: u32,
}

impl StaticLayout {
    /// Whether the lowering has anything to keep.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// The runs that execute while `slot` is empty: its segment, and the
    /// group the segment is in.
    pub fn feeders(&self, slot: u32) -> &[u32] {
        self.feeders.get(slot as usize).map(|v| &v[..]).unwrap_or(&[])
    }

    /// The segment whose `StaticStore` fills `slot`.
    pub fn segment_of(&self, slot: u32) -> Option<&StaticRun> {
        self.feeders(slot).iter().filter_map(|r| self.runs.get(*r as usize)).find(|r| !r.is_group())
    }

    /// The segments of the group `run`, in code order; empty when `run` is
    /// a segment itself.
    pub fn segments_under(&self, run: u32) -> &[u32] {
        self.members.get(run as usize).map(|m| &m[..]).unwrap_or(&[])
    }

    /// The checks a frame makes in the root code when every value is kept:
    /// one per stretch of static instructions, whether it is a group or a
    /// lone segment.
    pub fn checks(&self) -> usize {
        self.runs.iter().take(self.root_runs).filter(|r| r.group.is_none()).count()
    }

    /// How many `StaticSkip`s of the root code guard one segment (the rest
    /// guard a group).
    pub fn segments(&self) -> usize {
        self.runs.iter().take(self.root_runs).filter(|r| !r.is_group()).count()
    }

    /// Whether `slot` holds a value built inside a function body.
    pub fn in_function(&self, slot: u32) -> bool {
        slot as usize >= self.root_slots
    }

    /// How many slots hold a value built inside a function body, and how
    /// many stretches of function code they are stored by.
    pub fn function_slots(&self) -> (usize, usize) {
        (self.slots.len() - self.root_slots.min(self.slots.len()), self.runs.len() - self.root_runs.min(self.runs.len()))
    }

    /// Work out the two inverse tables again, after runs were added.
    fn index(&mut self) {
        self.feeders = vec![Vec::new(); self.slots.len()];
        self.members = vec![Vec::new(); self.runs.len()];
        for (i, run) in self.runs.iter().enumerate() {
            for &s in &run.feeds {
                self.feeders[s as usize].push(i as u32);
            }
            if let Some(g) = run.group {
                self.members[g as usize].push(i as u32);
            }
        }
    }
}

static NEXT_LAYOUT_ID: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// The plan: which top-level terms may be kept at all
// ---------------------------------------------------------------------------

/// The top-level terms a slot may fill, decided on the term graph before
/// lowering so the in-place analyses can be told (see the module docs,
/// "What keeps a kept value from changing").
#[derive(Debug, Clone, Default)]
pub struct StaticPlan {
    /// Root-block terms that are static data and whose value reaches no
    /// write.
    pub roots: HashSet<TermId>,
    /// Every term, in a function body too, whose value may be the
    /// container some mutation writes into (`mutated_terms`).
    pub mutated: HashSet<TermId>,
}

impl StaticPlan {
    pub fn of(program: &Program, analysis: &StaticAnalysis) -> StaticPlan {
        let mutated = mutated_terms(program);
        // The classifier's own answer for declarations, which follows the
        // same aliases; either one is enough to leave a term out.
        let declared_mutated: HashSet<TermId> = analysis
            .report
            .declarations
            .iter()
            .filter(|d| d.mutated_by.is_some())
            .map(|d| d.term)
            .collect();
        let mut roots = HashSet::new();
        if let Some(terms) = program.block_terms.get(&program.root_block) {
            for &t in terms {
                if analysis.term_class(t) == TermClass::Data
                    && !mutated.contains(&t)
                    && !declared_mutated.contains(&t)
                {
                    roots.insert(t);
                }
            }
        }
        StaticPlan { roots, mutated }
    }

    /// The root registers of those terms. The root block is the first block
    /// of the root function's register file, so a root term's register is
    /// its flat register.
    pub fn root_regs(&self, program: &Program) -> HashSet<Reg> {
        self.roots
            .iter()
            .filter_map(|t| program.terms.get(t.0 as usize))
            .map(|t| t.register.0)
            .collect()
    }
}

/// Whether `term` writes into its first operand's container: an indexed or
/// field write, or a mutating builtin called bare or as a method. These are
/// the terms lowering may turn into an in-place update.
fn may_update_in_place(program: &Program, term: &crate::program::Term) -> bool {
    let builtin = |c| {
        program
            .get_string_constant(c)
            .is_some_and(crate::builtins::is_mutating_builtin)
    };
    match term.op {
        TermOp::SetIndex | TermOp::SetField(_) => true,
        TermOp::BuiltinCall(c) => builtin(c),
        TermOp::MethodCall { name, .. } => builtin(name),
        _ => false,
    }
}

/// Every term whose value may be the container some mutation writes into:
/// the container operands themselves, and back from each through what
/// carries a value unchanged (a copy, a phi and its carry-outs, the value of
/// a branch or match arm, the container of an earlier mutation).
fn mutated_terms(program: &Program) -> HashSet<TermId> {
    let mut last: HashMap<BlockId, TermId> = HashMap::new();
    let mut carried: HashMap<TermId, Vec<TermId>> = HashMap::new();
    for block in &program.blocks {
        if let Some(&t) = block.terms.last() {
            last.insert(block.id, t);
        }
        for po in &block.phi_outs {
            carried.entry(po.dest_term).or_default().push(po.src_term);
        }
    }
    let mut work: Vec<TermId> = program
        .terms
        .iter()
        .filter(|t| may_update_in_place(program, t))
        .filter_map(|t| t.inputs.first().copied())
        .collect();
    let mut seen: HashSet<TermId> = HashSet::new();
    while let Some(t) = work.pop() {
        if !seen.insert(t) {
            continue;
        }
        let Some(term) = program.terms.get(t.0 as usize) else { continue };
        let arm_results = |work: &mut Vec<TermId>| {
            for b in &term.child_blocks {
                work.extend(last.get(b).copied());
            }
            if let Some(arms) = program.match_arms.get(&t) {
                for arm in arms {
                    work.extend(last.get(&arm.body_block).copied());
                }
            }
        };
        match term.op {
            TermOp::Copy => work.extend(term.inputs.iter().copied()),
            TermOp::Phi => {
                work.extend(term.inputs.iter().copied());
                work.extend(carried.get(&t).into_iter().flatten().copied());
            }
            TermOp::Branch | TermOp::Match => arm_results(&mut work),
            TermOp::And | TermOp::Or | TermOp::Coalesce => {
                work.extend(term.inputs.first().copied());
                arm_results(&mut work);
            }
            _ if may_update_in_place(program, term) => work.extend(term.inputs.first().copied()),
            _ => {}
        }
    }
    seen
}

/// A part of a declaration's build that is run again on every run although
/// the declaration is static data: see [`unkept_part`].
#[derive(Debug, Clone, PartialEq)]
pub struct UnkeptPart {
    /// The term that gets no slot: the container a mutation may write into.
    pub term: TermId,
    /// What may write into it: a builtin's name (`append`), or `None` for an
    /// indexed or field write.
    pub writer: Option<String>,
}

/// The first part of what builds the root term `decl` that is static data
/// and still gets no slot, because its value may be the container of an
/// in-place update ([`mutated_terms`], the first guard of "What keeps a kept
/// value from changing"). `decl` itself counts. The walk follows `decl`'s
/// operands through the root block and stops at `stop`: the terms of other
/// declarations, which answer for themselves.
///
/// This is what makes `const X = append(for … end, Y)` cost a frame what the
/// comprehension costs: `X` has a slot and the list `append` is handed has
/// none. `None` when every part is kept.
pub fn unkept_part(
    program: &Program,
    analysis: &StaticAnalysis,
    decl: TermId,
    stop: &HashSet<TermId>,
) -> Option<UnkeptPart> {
    let mutated = mutated_terms(program);
    let root: HashSet<TermId> = program
        .block_terms
        .get(&program.root_block)
        .map(|ts| ts.iter().copied().collect())
        .unwrap_or_default();
    let mut work = vec![decl];
    let mut seen: HashSet<TermId> = HashSet::new();
    let mut found = None;
    while let Some(t) = work.pop() {
        if !seen.insert(t) || !root.contains(&t) {
            continue;
        }
        if mutated.contains(&t) && analysis.term_class(t) == TermClass::Data {
            // The earliest in the source is the one to name.
            if found.is_none_or(|f: TermId| t.0 < f.0) {
                found = Some(t);
            }
        }
        let Some(term) = program.terms.get(t.0 as usize) else { continue };
        work.extend(term.inputs.iter().copied().filter(|i| !stop.contains(i)));
    }
    let term = found?;
    // What writes into it: the mutation whose container operand it is.
    let writer = program
        .terms
        .iter()
        .find(|w| may_update_in_place(program, w) && w.inputs.first() == Some(&term))
        .and_then(|w| match w.op {
            TermOp::BuiltinCall(c) => program.get_string_constant(c).map(str::to_string),
            TermOp::MethodCall { name, .. } => program.get_string_constant(name).map(str::to_string),
            _ => None,
        });
    Some(UnkeptPart { term, writer })
}

/// A summary of a layout and one line per slot, for `PETAL_OPT_STATS` and
/// tests.
pub fn describe(layout: &StaticLayout) -> String {
    let top = || layout.runs.iter().take(layout.root_runs).filter(|r| r.group.is_none());
    let instructions: usize = top().map(|r| r.instructions).sum();
    let allocations: usize = top().map(|r| r.allocations).sum();
    let mut out = format!(
        "static cache: {} candidate runs, {} skippable in {} segments, {} slots; a frame that \
         skips them all leaves out {} of {} root instructions ({} of them allocations) for {} checks\n",
        layout.candidate_runs,
        layout.checks(),
        layout.segments(),
        layout.root_slots,
        instructions,
        layout.root_instructions,
        allocations,
        layout.checks(),
    );
    let (fn_slots, fn_runs) = layout.function_slots();
    if fn_slots > 0 {
        let runs = &layout.runs[layout.root_runs..];
        out.push_str(&format!(
            "static cache: {fn_slots} slots for values built inside function bodies, in {fn_runs} stretches \
             of {} instructions ({} of them allocations)\n",
            runs.iter().map(|r| r.instructions).sum::<usize>(),
            runs.iter().map(|r| r.allocations).sum::<usize>(),
        ));
    }
    for (i, s) in layout.slots.iter().enumerate() {
        out.push_str(&format!(
            "  s{i}: {}{}\n",
            match (&s.function, s.name.as_deref()) {
                (Some(f), _) => format!("(in {f})"),
                (None, Some(name)) => name.to_string(),
                (None, None) => "(unnamed)".to_string(),
            },
            s.at.as_ref().map(|a| format!(" at {a}")).unwrap_or_default()
        ));
    }
    out
}
