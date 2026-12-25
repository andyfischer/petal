//! Memoized scopes: a user-function call whose inputs are what they were the
//! last time it ran is skipped, and its result, output and state effects are
//! replayed instead.
//!
//! The frame gate ([`crate::run_deps`]) skips a whole frame whose inputs did
//! not move. This is the same idea one level down. Every call of a user
//! function through a `Call` instruction is a **scope**, addressed by the call
//! path the frame runs on (the same `[Call(site) | Index(i)]` chain that keys
//! `state`, see docs/internals/state-call-paths.md). While a scope runs, the VM
//! records what it depended on and what it did:
//!
//! - the arguments and captured values it was entered with;
//! - every host binding it read, as a **probe**: the native that read it, its
//!   arguments and its result — re-evaluated at validation time, so a pointer
//!   that moved but did not change `hovered(r)`'s answer does not invalidate
//!   the scope (Salsa-style early cutoff on the probe);
//! - every `state` slot and `var` cell it read, with the value it saw, and
//!   every one it wrote, with the value it wrote;
//! - the child scopes it called, by path and record serial;
//! - the output it emitted (draw commands, events), as a segment per buffer;
//! - the observations it recorded, so a host reading `panel.values` sees a
//!   skipped scope's bindings exactly as a run would have left them.
//!
//! On the next entry with equal arguments and captures, the record is
//! validated in order — a read against the live value, a probe by re-running
//! the native, a child by validating *its* record recursively and, if that
//! fails, re-executing the child alone and comparing what it produced with
//! what it produced before (a child that comes back equal is a cutoff: the
//! parent stays valid). A valid scope is **replayed**: the cached output is
//! spliced back into the buffers, the writes are re-applied in order, the
//! state keys it touched are kept alive through the sweep, and the cached
//! result is returned without pushing a frame.
//!
//! What cannot be replayed is not recorded: a scope that printed, consumed
//! randomness, called a handle method, or let a cell it created escape through its result or a write is
//! *effectful*, and so is every scope enclosing it. Trivial scopes — no
//! dependencies, no output, a handful of instructions — are not worth a
//! record and are folded into their parent.
//!
//! The VM-side half (recording hooks, validation, replay, re-execution) is
//! `backend::bytecode::vm::memo`; this module holds the data model, the table
//! and the value comparisons, which need no VM.

use std::collections::{HashMap, HashSet};

use smallvec::SmallVec;

use crate::closure_table::ClosureTable;
use crate::execution_context::EmitSite;
use crate::heap::{CellId, Heap};
use crate::native_fn::NativeFnId;
use crate::output_segments::{SegMark, SegmentBody};
use crate::program::{ClosureId, FunctionId, TermId};
use crate::stack::{PathPart, RuntimeStateKey, StateTouches, TouchCapture};
use crate::symbol::SymbolId;
use crate::value::Value;

/// A scope's address: the call path of the frame that ran it. The same shape
/// as a `VmFrame::path`.
pub type ScopePath = SmallVec<[PathPart; 4]>;

/// The arguments or captures a scope was entered with. Inline for the arities
/// widgets have, so opening a scope allocates nothing.
pub type ScopeValues = SmallVec<[Value; 6]>;

/// The memo's own maps: scope paths (a few words of already well-mixed
/// callsite hashes and loop indices) and closure-id pairs, looked up a dozen
/// times per scope. The default SipHash was the single largest cost of a
/// replay; [`FxHasher`](crate::fxhash::FxHasher) shows in the profile as
/// noise. Never used for a content fingerprint, where a collision would mean
/// a stale replay.
type FastMap<K, V> = HashMap<K, V, crate::fxhash::FxBuildHasher>;

/// A scope whose subtree retired fewer instructions than this, with nothing
/// recorded and nothing emitted, is folded into its parent rather than given
/// a record: validating it would cost about what running it does.
pub const MIN_SCOPE_INSTS: u64 = 32;

/// Records kept at most. Past this the table stops recording new scopes for
/// the run (existing ones still validate and replay), so a deep recursion or
/// a pathological call graph bounds its own memory.
pub const MAX_SLOTS: usize = 200_000;

/// The memory the table's records may hold, by [`MemoTable::bytes`]'s
/// estimate. The other half of the bound: a record's size is not fixed — it
/// carries its own path, a path per child, and whatever it emitted — so a
/// count alone let a naive `fib(27)` reach [`MAX_SLOTS`] at about 2.7 KB a
/// record (541 MB). Past this the table stops recording for the run, exactly
/// as it does past `MAX_SLOTS`. A record costs 1.5 to 3 KB, so this is room
/// for 30,000 to 60,000 of them: several scopes for each row of a 5,000-row
/// list, which is the largest UI the memo has been measured on.
pub const MAX_TABLE_BYTES: usize = 96 * 1024 * 1024;

/// The deepest frame a memo scope opens at. A scope's record is keyed by its
/// whole call path and names each child by the child's, so a record `d` calls
/// deep costs `O(d)` to make and to keep, and recursion `d` deep cost
/// `O(d^2)`: 479 MB at depth 4,900. A call nested deeper than this runs
/// without a scope and its reads land in the enclosing one, as a folded
/// scope's do. UI nesting (panel, column, row, widget, prelude helper) and
/// a tree view's recursion stay well inside it; what crosses it is a
/// recursive algorithm, whose levels differ every run anyway.
pub const MAX_SCOPE_FRAME_DEPTH: usize = 96;

/// Node budget for one argument comparison. A row record, a style record, a
/// short list of points compare in full; a large structure passed by a fresh
/// allocation every frame is deemed different, which costs a re-run.
pub const ARG_COMPARE_BUDGET: usize = 512;

/// Node budget for comparing a probe's recomputed answer with the recorded
/// one at validation. Validation has just called the native again, so the
/// comparison walks no more than that call built, and failing it re-runs the
/// scope, which reads the answer again at least once. A large answer (a
/// `text_wrap` of a document is one row record per line) therefore compares
/// in full: under [`ARG_COMPARE_BUDGET`] it failed every frame past ~128
/// rows, and the scope re-ran every frame for nothing. The bound only stops a
/// pathological structure.
pub const PROBE_COMPARE_BUDGET: usize = 1 << 20;

/// Node budget for comparing a re-executed child's outputs with the cached
/// ones, per emitted value, on top of a fixed allowance.
pub const OUTPUT_COMPARE_PER_VALUE: usize = 24;

// ── What memoizing costs, in instructions ─────────────────────────────────
//
// Rough weights for the ledger of [`MemoTable::admit`], against the cost of
// running the code: one VM instruction is 1. They are counts and not times,
// so the same program always makes the same decisions. Measured on an Apple
// M-series release build, where a tight instruction takes 2.6 ns: a replay
// with nothing to check took 125 ns, each `var` checked 15 ns, and building a
// string or a small record 100 to 250 ns.

/// A heap allocation, with the work that fills it.
pub const WORK_PER_ALLOC: u64 = 30;
/// A call of a native, or of a Petal function, on top of its instruction.
pub const WORK_PER_NATIVE: u64 = 20;
pub const WORK_PER_CALL: u64 = 10;

/// Opening and closing a scope, whatever comes of it: its path, the output
/// marks, the touch capture.
pub const COST_SCOPE: i64 = 40;
/// Storing a record, on top of its scope.
pub const COST_RECORD: i64 = 60;
/// Each dependency or output value recorded.
pub const COST_PER_DEP: i64 = 3;
/// Looking a record up and comparing its arguments and captures.
pub const COST_CHECK: i64 = 30;
/// Each dependency checked by a validation, children's included.
pub const COST_PER_CHECK: i64 = 4;

/// What a call site may lose before it has earned anything: a few records.
pub const SITE_CREDIT: i64 = 600;
/// The most a site can hold: savings long ago do not pay for losses now.
pub const SITE_CREDIT_MAX: i64 = 20_000;
/// A site may spend one part in this many of the work its scopes watch,
/// whether or not it ever replays. So a call that is heavy next to its record
/// is always recorded, and memoizing never slows a site down by more.
pub const WORK_PER_COST: i64 = 64;
/// How many records a site that has never replayed may make in one run. A
/// recompute that happens once makes thousands that nothing will ask for; a
/// long list records the rest of its rows after its first replay.
pub const UNPROVEN_RECORDS_PER_RUN: u32 = 512;
/// A sleeping site is tried again after 2, 4, 8, ... runs, at most this many
/// (as a power of two): about a second of frames.
pub const MAX_NAP_LOG2: u8 = 6;

/// A scope with more dependency entries than this is not recorded:
/// validating it would cost about what running it does, and its record
/// would be most of the memory the run touched.
pub const MAX_SCOPE_DEPS: usize = 8192;

/// The cells a scope created. Asked about on every `var` read and write the
/// scope makes, so it hashes with the VM's fast hasher rather than SipHash.
pub type CellSet = HashSet<CellId, crate::fxhash::FxBuildHasher>;

/// One thing a scope depended on or did, in execution order.
#[derive(Debug, Clone)]
pub enum Dep {
    /// A native read a host binding and answered `result` for `args`.
    /// Validated by calling it again: an unchanged answer keeps the scope
    /// valid even when the binding moved.
    Probe {
        native: NativeFnId,
        args: SmallVec<[Value; 4]>,
        /// Content fingerprint of any container arguments, so a container the
        /// scope later mutated in place cannot pass as the argument the native
        /// actually saw.
        args_fp: u64,
        result: Value,
    },
    /// A `state` slot was read (or initialized) and held `value` — `None`
    /// for a read of an absent slot.
    StateRead {
        key: RuntimeStateKey,
        value: Option<Value>,
    },
    /// A `state` slot was written.
    StateWrite { key: RuntimeStateKey, value: Value },
    /// A `var` cell created outside the scope was read and held `value`.
    /// `mutations` is the cell's in-place mutation count at the read
    /// ([`Heap::cell_mutations`]): a read that only looked into the contents
    /// left the cell owning them, so a later write may have changed `value`
    /// itself, and only an unchanged count says it did not.
    CellRead {
        cell: CellId,
        value: Value,
        mutations: u64,
    },
    /// A `var` cell created outside the scope was written.
    CellWrite { cell: CellId, value: Value },
    /// A native consulted host data outside the binding table; valid while the
    /// host has not reported that data changed since the record was made.
    HostRead,
    /// A `query` native read a revisioned class of host data
    /// ([`InputClasses::REVISIONED`](crate::native_fn::InputClasses::REVISIONED):
    /// `PHYSICS`, `NET`) when its revision was `revision`. Valid while the
    /// class's revision is unchanged
    /// ([`crate::run_deps::RunDeps::class_now`]).
    ClassRead {
        class: crate::native_fn::InputClasses,
        revision: u64,
    },
    /// A `command` native changed a revisioned class during its call (a
    /// `camera()` that moved the camera, a push that moved a body): its
    /// revision went from `from` to `to`. Recorded after the call's
    /// `Command`. Validation reads it in order: when the class is at `from`
    /// there (the live revision, or what an earlier change of the walk left),
    /// re-issuing the command brings it to `to` again, so the reads after it
    /// are checked against `to`; when it is not, they cannot be checked and
    /// fail. A scope that sets the camera and then reads it replays while it
    /// starts from the same camera, though validation runs before the replay
    /// re-issues the command.
    ClassChange {
        class: crate::native_fn::InputClasses,
        from: u64,
        to: u64,
    },
    /// A `command` native was issued with `args`. Not a dependency but an
    /// effect, kept in order with the writes: a replay **re-issues** it
    /// (calls the native again with the same arguments), which is what
    /// running the scope's code again would have done. A scope that holds
    /// one is never re-executed speculatively (`MemoSlot::pure` is false).
    Command {
        native: NativeFnId,
        args: SmallVec<[Value; 4]>,
        /// The call's implicit key (`PetalCxt::call_key`), whether or not
        /// the native read it: re-issued with it, since a replay runs on its
        /// parent's path, and compared, so a re-execution's deferred call
        /// matches the record's.
        key: Option<u64>,
    },
    /// A field of an enum variant was read, which may have been constant data
    /// (`k.shape`). Valid while the stack's enum data is what it was then
    /// ([`crate::stack::Stack::enum_data_revision`]): data is evaluated by
    /// every run, and an expression in it may answer differently each time.
    EnumData { revision: u64 },
    /// A child scope ran (or was replayed) here. `serial` names the record
    /// the parent saw; a different serial in the table means the child was
    /// re-recorded by some other call and the parent cannot trust it.
    Child { path: ScopePath, serial: u64 },
    /// A moving clock value ([`crate::value::Value::Ramp`]) was used as a
    /// plain float, or returned as the scope's result, when the clock
    /// binding `sym` read the float with bits `at`. Valid only at that very
    /// reading: what the scope did depends on the clock itself.
    Clock { sym: SymbolId, at: u64 },
    /// Questions about a clock value were answered when the clock read
    /// `asked`, and the earliest of those answers expires when it reaches
    /// `until` (`crate::ramp`). Valid from `asked` up to `until`; a replay
    /// hands the expiry on to the frame gate.
    Deadline { sym: SymbolId, asked: f64, until: f64 },
    /// A named term was observed with `value` (only while observation is
    /// on). Kept in order with the children so a replay reports the same
    /// last value per term a run would: not a dependency, an effect.
    Observed { term: TermId, value: Value },
}

/// What a scope emitted into each segmented buffer: one body per buffer.
pub type SegmentBodies = SmallVec<[(SymbolId, std::sync::Arc<SegmentBody>); 1]>;

/// The values a scope appended to one output buffer.
#[derive(Debug, Clone)]
pub struct OutputSegment {
    pub sym: SymbolId,
    pub values: Vec<Value>,
    /// Emit attribution for each value, when the context was tracing emits.
    pub origins: Option<Vec<EmitSite>>,
}

/// The record of a scope's last execution.
#[derive(Debug, Clone)]
pub struct MemoSlot {
    /// Bumped every time the slot is (re)recorded.
    pub serial: u64,
    /// The run this slot was last recorded, validated or replayed in. Slots
    /// not visited by a run are evicted when it completes.
    pub visited: u64,
    pub fn_id: FunctionId,
    /// The callsite hash this scope was entered through, with `fn_id` the key
    /// of the site table (see [`MemoTable::admit`]).
    pub site: u64,
    /// The site's index in the table's ledger ([`MemoTable::admit`]).
    pub site_ix: u32,
    /// The work the recorded run did, in instructions (`Vm::memo_work`): what
    /// a replay saves.
    pub work: u64,
    /// What making the record cost that its replays have not saved yet. A
    /// record that dies owing is its site's loss.
    pub unearned: i64,
    pub captures: ScopeValues,
    pub args: ScopeValues,
    pub result: Value,
    pub deps: Vec<Dep>,
    pub outputs: Vec<OutputSegment>,
    /// What the scope emitted into segmented buffers, a body per buffer
    /// (see [`crate::output_segments`]). Such a buffer has no entry in
    /// `outputs`.
    pub segments: SegmentBodies,
    /// Every state key the scope's subtree touched.
    pub touches: StateTouches,
    /// Host-data revision when recorded, for a `HostRead` dep.
    pub host_revision: u64,
    /// The scope's subtree wrote no `state` slot and no cell. Only a pure
    /// scope is re-executed during a parent's validation: a re-execution's
    /// writes would land before the parent's own re-run applied them again.
    pub pure: bool,
    /// What the table charged for this record ([`MemoTable::bytes`]); set by
    /// [`MemoTable::insert`], whatever the caller put here.
    pub bytes: usize,
}

impl MemoSlot {
    /// An estimate of the memory this record keeps, stored under `path`: its
    /// table entry, plus what its path, values, dependencies and output hold
    /// on the heap. The entry is charged at 7/4 of its size, the middle of
    /// what a hash table that doubles when 7/8 full spends per entry.
    fn approx_bytes(&self, path: &ScopePath) -> usize {
        use std::mem::size_of;
        fn spilled<A: smallvec::Array>(v: &SmallVec<A>) -> usize {
            if v.spilled() {
                v.capacity() * size_of::<A::Item>()
            } else {
                0
            }
        }
        let mut n = size_of::<(ScopePath, MemoSlot)>() * 7 / 4 + spilled(path);
        n += spilled(&self.captures) + spilled(&self.args);
        n += self.deps.capacity() * size_of::<Dep>();
        for d in &self.deps {
            n += match d {
                Dep::Child { path, .. } => spilled(path),
                Dep::Probe { args, .. } | Dep::Command { args, .. } => spilled(args),
                Dep::StateRead { key, .. } | Dep::StateWrite { key, .. } => spilled(&key.path),
                _ => 0,
            };
        }
        for (_, b) in &self.segments {
            // The body's own values; a child's are charged to its record.
            n += size_of::<SegmentBody>()
                + b.values.len() * size_of::<Value>()
                + b.marks.len() * size_of::<SegMark>();
        }
        for o in &self.outputs {
            n += size_of::<OutputSegment>() + o.values.len() * size_of::<Value>();
            n += o
                .origins
                .as_ref()
                .map_or(0, |v| v.len() * size_of::<EmitSite>());
        }
        n += self
            .touches
            .iter()
            .map(|k| size_of::<RuntimeStateKey>() + spilled(&k.path))
            .sum::<usize>();
        n
    }
}

/// A scope that is executing right now.
#[derive(Debug)]
pub struct OpenScope {
    pub path: ScopePath,
    /// `vm_frames.len()` with the scope's frame on top.
    pub depth: usize,
    pub fn_id: FunctionId,
    /// The callsite the scope was entered through (see [`MemoSlot::site`]).
    pub site: u64,
    pub captures: ScopeValues,
    pub args: ScopeValues,
    pub deps: Vec<Dep>,
    /// Output buffer lengths at entry, so the scope's own segment is the tail.
    pub out_start: SmallVec<[(SymbolId, usize); 2]>,
    /// Segment-mark counts of the segmented buffers at entry, so the marks
    /// the scope's children left are the tail.
    pub seg_start: SmallVec<[(SymbolId, usize); 1]>,
    pub insts_at_entry: u64,
    /// `Vm::memo_work` at entry.
    pub work_at_entry: u64,
    /// The site's index in the ledger ([`MemoTable::admit`]).
    pub site_ix: u32,
    pub rng_at_entry: u64,
    /// Something happened that a replay could not reproduce.
    pub effectful: bool,
    /// The scope wrote a `var` cell's container in place (and the cell was
    /// not its own), which is what made it effectful. A call site that does
    /// this every time is not worth opening a scope for; see
    /// [`MemoTable::note_unrecordable`].
    pub wrote_in_place: bool,
    /// Cells created inside this scope. A read of one is not a dependency; a
    /// result or a write carrying one makes the scope effectful.
    pub local_cells: CellSet,
    /// The touch capture bracketing the scope; taken when it closes.
    pub capture: Option<TouchCapture>,
    /// Re-execution during validation: on close, compare with `previous` and
    /// report the verdict instead of recording a `Child` dep in a parent.
    pub previous: Option<Box<PreviousRecord>>,
}

/// What a scope produced the last time, for the cutoff comparison after a
/// re-execution.
#[derive(Debug)]
pub struct PreviousRecord {
    pub result: Value,
    pub deps: Vec<Dep>,
    pub outputs: Vec<OutputSegment>,
    pub segments: SegmentBodies,
    pub touches: StateTouches,
}

/// Counters for `--memo-stats` and the tests. Cumulative over the table's
/// life.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoStats {
    /// Scopes replayed instead of run.
    pub hits: u64,
    /// Scopes that had a record but failed validation (arguments, a read, a
    /// probe or a child differed) and ran.
    pub misses: u64,
    /// Scopes recorded (first run, or run after a miss).
    pub records: u64,
    /// Scopes folded into their parent as not worth a record.
    pub inlined: u64,
    /// Scopes that could not be recorded because they did something a replay
    /// cannot reproduce.
    pub effectful: u64,
    /// Children re-executed alone during a parent's validation.
    pub reexecs: u64,
    /// Re-executions that produced what they produced before, so the parent
    /// stayed valid.
    pub cutoffs: u64,
    /// Records evicted for not being visited by a run.
    pub evicted: u64,
    /// Scopes not recorded because their call site went cold — its records
    /// kept being evicted without ever being replayed.
    pub cold: u64,
    /// Scopes not opened because their call site's scopes are always folded
    /// as too small to record .
    pub tiny: u64,
    /// Calls not opened as scopes because the dependency classes say they
    /// never replay: an effect on every path, or a read that changes every
    /// run with no recording scope around the call to use the record
    /// (`crate::static_classify::dep_classes`).
    pub static_skips: u64,
    /// Replay checks that skipped comparing the arguments, because every
    /// argument of the call is static.
    pub static_args: u64,
    /// `command` calls re-issued by a replay.
    pub commands: u64,
}

/// What memoizing the calls of one site has been worth so far. See
/// [`MemoTable::admit`].
#[derive(Debug, Clone)]
struct Site {
    /// Instructions saved less instructions spent, bounded both ways. The
    /// site sleeps when it goes below zero.
    balance: i64,
    /// Has replayed since it last fell asleep.
    proven: bool,
    /// Its last scope was folded as too small to record.
    small: bool,
    /// The run from which a sleeping site is tried again; 0 while awake.
    wake: u64,
    /// The next nap lasts `1 << nap` runs.
    nap: u8,
    /// The run of the last try, and the run that one belongs to: a try is one
    /// record in one run and one check in the next.
    tried: u64,
    /// Records made in `records_run` while unproven.
    records: u32,
    records_run: u64,
    /// For the report ([`MemoTable::site_report`]).
    totals: SiteTotals,
}

/// What a site did since its table was made, for a report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SiteTotals {
    /// Calls replayed.
    pub hits: u64,
    /// Calls opened as a scope.
    pub scopes: u64,
    /// Calls that ran unrecorded because the site was asleep.
    pub asleep: u64,
    /// Instructions replays saved, by the length of the run they stand for.
    pub saved: i64,
    /// Instructions recording and checking cost, by the weights above.
    pub spent: i64,
}

/// Whether a call may be a memo scope: [`MemoTable::admit`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// Replay it, or run and record it.
    Yes,
    /// Replay it if its record is good; do not make another.
    CheckOnly,
    /// Just run it: the site is asleep.
    No,
}

impl Default for Site {
    fn default() -> Self {
        Site {
            balance: SITE_CREDIT,
            proven: false,
            small: false,
            wake: 0,
            nap: 1,
            tried: 0,
            records: 0,
            records_run: 0,
            totals: SiteTotals::default(),
        }
    }
}

impl Site {
    /// A scope ran for `insts` instructions; see [`WORK_PER_COST`].
    fn earn_from_work(&mut self, insts: u64) {
        let share = (insts.min(1 << 40) as i64) / WORK_PER_COST;
        self.balance = (self.balance + share).min(SITE_CREDIT_MAX);
    }

    fn charge(&mut self, cost: i64, run: u64) {
        self.totals.spent += cost;
        self.balance -= cost;
        if self.balance < 0 && self.wake == 0 {
            self.sleep(run);
        }
    }

    fn sleep(&mut self, run: u64) {
        self.balance = 0;
        self.proven = false;
        self.wake = run + (1 << self.nap);
        self.nap = (self.nap + 1).min(MAX_NAP_LOG2);
    }

    /// A replay saved `gain` instructions (less what checking it cost).
    fn credit(&mut self, gain: i64, run: u64) {
        self.totals.saved += gain;
        if gain <= 0 {
            // Checking the record cost more than running the call.
            self.charge(-gain, run);
            return;
        }
        if self.wake != 0 {
            self.wake = 0;
            self.balance = SITE_CREDIT;
            self.nap = self.nap.saturating_sub(2).max(1);
        }
        self.proven = true;
        self.balance = (self.balance + gain).min(SITE_CREDIT_MAX);
    }
}

/// One stack's memo table: the records, the scopes open right now, and the
/// per-run bookkeeping.
#[derive(Debug, Clone, Default)]
pub struct MemoTable {
    slots: FastMap<ScopePath, MemoSlot>,
    /// The sum of the records' [`MemoSlot::bytes`].
    bytes: usize,
    pub open: Vec<OpenScope>,
    run: u64,
    serial: u64,
    pub stats: MemoStats,
    /// Set while a probe is re-evaluated during validation, so the native's
    /// reads are not recorded into whatever scope happens to be open.
    pub suppress: bool,
    /// A re-execution failed: nothing more is recorded or replayed this run.
    pub poisoned: bool,
    /// How many trials (re-executions of a stale child, nested ones count)
    /// are running. A trial leaves no trace: while this is nonzero the VM
    /// stops the trial before anything that would (`Vm::trial_stop`).
    pub reexecuting: u32,
    /// Set by `Vm::trial_stop` on its way out, for `memo_reexecute` to tell
    /// a trial that was stopped from one that raised an error.
    pub trial_stopped: bool,
    /// While a record is validated: what the walk's `StateWrite`s and
    /// `CellWrite`s so far will have left when it is replayed. The whole
    /// walk shares them, children included, since a child runs after what
    /// its parent and its earlier siblings wrote. Empty outside a walk.
    pub pending_state: FastMap<RuntimeStateKey, Value>,
    pub pending_cells: FastMap<CellId, Value>,
    /// The verdict of the most recent re-execution: `Some(true)` if it
    /// produced something different from its previous record.
    pub last_reexec_changed: Option<bool>,
    /// Set while a replay re-issues a command that read its implicit key
    /// (`PetalCxt::call_key`): the key it was recorded with, which the
    /// re-issued call gets in place of one computed from the replay's path.
    pub reissue_key: Option<u64>,
    /// Per call site, what memoizing there has been worth.
    /// A record and an open scope name their site by its index here.
    sites: Vec<Site>,
    site_index: FastMap<(FunctionId, u64), u32>,
    /// What the validation walk in progress has cost: dependencies checked,
    /// and the instructions of trials that came to nothing.
    pub walk_cost: i64,
    /// The work of the calls made so far beyond their instructions
    /// ([`WORK_PER_CALL`], [`WORK_PER_NATIVE`]).
    pub call_work: u64,
    /// The compile-time hints of the dependency classes are ignored (every
    /// call is treated as the runtime alone would): the reference a test
    /// compares the hinted run with. Off by default.
    pub no_hints: bool,
    /// While a record is validated (`memo_validate`, children included): the
    /// revision each revisioned class is taken to have from here on in the
    /// walk, after a [`Dep::ClassChange`], or `None` when the walk passed a
    /// change it could not follow (the class was not at its `from`). Empty
    /// outside a validation, and saved and restored around a nested one.
    pub class_overlay: SmallVec<[(crate::native_fn::InputClasses, Option<u64>); 2]>,
    /// Structural-equality answers for pairs of closures compared this run.
    /// Top-level functions are re-created every run and capture one another,
    /// so the same pairs come up for every scope that takes a callback.
    eq_cache: FastMap<(ClosureId, ClosureId), bool>,
}

impl OpenScope {
    /// Record a dependency, unless the scope is already past recording: one
    /// that is effectful, or that has more than [`MAX_SCOPE_DEPS`] entries
    /// (which makes it effectful here rather than when it closes, so a scope
    /// around a long loop does not keep a list it is going to throw away).
    /// `dep` is only built when it is kept — a `state` dependency clones its
    /// key, whose path is as long as the call is deep.
    #[inline]
    pub fn note(&mut self, dep: impl FnOnce() -> Dep) {
        if self.effectful {
            return;
        }
        if self.deps.len() > MAX_SCOPE_DEPS {
            self.give_up();
            return;
        }
        self.deps.push(dep());
    }

    /// Take over the dependencies of a scope folded into this one, under the
    /// same bound as [`note`](Self::note).
    pub fn absorb(&mut self, deps: &mut Vec<Dep>) {
        if self.effectful {
            deps.clear();
        } else if self.deps.len() + deps.len() > MAX_SCOPE_DEPS {
            self.give_up();
            deps.clear();
        } else {
            self.deps.append(deps);
        }
    }

    fn give_up(&mut self) {
        self.effectful = true;
        self.deps = Vec::new();
    }
}

impl Clone for OpenScope {
    /// A stack is only cloned by `Stack::fork`, which sets the open scopes
    /// aside; a capture cannot be duplicated.
    fn clone(&self) -> Self {
        panic!("an open memo scope cannot be cloned")
    }
}

impl MemoTable {
    /// Start a run: nothing is open, and the run stamp advances so eviction
    /// can tell what this run visited.
    pub fn begin_run(&mut self) {
        self.open.clear();
        self.run = self.run.wrapping_add(1);
        self.suppress = false;
        self.poisoned = false;
        self.reexecuting = 0;
        self.last_reexec_changed = None;
        self.eq_cache.clear();
    }

    /// The current run stamp.
    pub fn run(&self) -> u64 {
        self.run
    }

    /// Drop every record a completed run did not visit — the same rule the
    /// state sweep applies: a branch not taken this frame loses its records
    /// and re-records when it is taken again.
    pub fn sweep(&mut self) -> usize {
        let run = self.run;
        let before = self.slots.len();
        let mut lost: Vec<(u32, i64)> = Vec::new();
        let mut freed = 0;
        self.slots.retain(|_, s| {
            let keep = s.visited == run;
            if !keep {
                freed += s.bytes;
                if s.unearned > 0 {
                    lost.push((s.site_ix, s.unearned));
                }
            }
            keep
        });
        self.bytes = self.bytes.saturating_sub(freed);
        // A run that left few records gives back what a larger one grew.
        if self.slots.capacity() > 1024 && self.slots.len() < self.slots.capacity() / 4 {
            self.slots.shrink_to_fit();
        }
        // What the records that died never earned back is their site's loss.
        for (site, cost) in lost {
            self.charge(site, cost);
        }
        let evicted = before - self.slots.len();
        self.stats.evicted += evicted as u64;
        evicted
    }

    /// Whether a call of `fn_id` through callsite `site` should be a memo
    /// scope, and the index of the site.
    ///
    /// Each site keeps a ledger, in instructions. A replay is worth the
    /// instructions the recorded run took, less the check. Against it goes
    /// everything that brought no replay: a record that dies before it has
    /// earned its cost, a check that failed, a scope that turned out to have
    /// an effect or to be too small to keep. And every scope that runs earns
    /// a small part of its own length ([`WORK_PER_COST`]), so that a heavy
    /// call is always worth watching.
    ///
    /// A site whose balance runs out **sleeps**: its calls just run, their
    /// reads landing in the enclosing scope, as a folded scope's do. It is
    /// tried again after a nap that doubles each time, with one record in one
    /// run and one check in the next, and is back in full on a hit. A call
    /// that never replays costs less and less, and one that starts to is
    /// noticed within about as many runs as it had been useless for.
    ///
    /// Whether a call is recorded never changes what a run does, only how
    /// long it takes, and every quantity here is a count, so the decisions
    /// repeat exactly.
    pub fn admit(&mut self, fn_id: FunctionId, site: u64) -> (Admit, u32) {
        let run = self.run;
        let sites = &mut self.sites;
        let ix = *self.site_index.entry((fn_id, site)).or_insert_with(|| {
            sites.push(Site::default());
            sites.len() as u32 - 1
        });
        let s = &mut self.sites[ix as usize];
        (Self::admit_site(s, run, &mut self.stats), ix)
    }

    #[inline]
    fn admit_site(s: &mut Site, run: u64, stats: &mut MemoStats) -> Admit {
        if s.wake == 0 {
            if s.proven {
                return Admit::Yes;
            }
            if s.records_run != run {
                s.records_run = run;
                s.records = 0;
            }
            if s.records < UNPROVEN_RECORDS_PER_RUN {
                return Admit::Yes;
            }
            return Admit::CheckOnly;
        }
        if run >= s.wake {
            if s.tried < s.wake {
                // The record.
                s.tried = run;
                return Admit::Yes;
            }
            if run == s.tried + 1 {
                // The check: once, by the first call as the record was.
                s.wake = run + (1 << s.nap);
                s.nap = (s.nap + 1).min(MAX_NAP_LOG2);
                return Admit::CheckOnly;
            }
            if run > s.tried {
                // The site was not called in the run after its try.
                s.wake = run + (1 << s.nap);
                s.nap = (s.nap + 1).min(MAX_NAP_LOG2);
            }
        }
        s.totals.asleep += 1;
        if s.small {
            stats.tiny += 1;
        } else {
            stats.cold += 1;
        }
        Admit::No
    }

    fn charge(&mut self, site: u32, cost: i64) {
        let run = self.run;
        if let Some(s) = self.sites.get_mut(site as usize) {
            s.charge(cost, run);
        }
    }

    /// A scope from this site closed after `work` instructions and left no
    /// record, at `cost`: it was folded into its parent (`small`), or had an
    /// effect.
    pub fn note_unrecorded(&mut self, site: u32, work: u64, cost: i64, small: bool) {
        let run = self.run;
        if let Some(s) = self.sites.get_mut(site as usize) {
            s.totals.scopes += 1;
            s.small = small;
            s.earn_from_work(work);
            s.charge(cost, run);
        }
    }

    /// A scope from this site was recorded after `work` instructions. What
    /// it cost is owed by the record ([`MemoSlot::unearned`]).
    pub fn note_recorded(&mut self, site: u32, work: u64) {
        if let Some(s) = self.sites.get_mut(site as usize) {
            s.totals.scopes += 1;
            s.small = false;
            s.records += 1;
            s.earn_from_work(work);
        }
    }

    /// The record of a call from this site was checked, at `cost`, and was no
    /// longer good.
    pub fn note_miss(&mut self, site: u32, cost: i64) {
        self.charge(site, cost);
    }

    /// The record at `path` was replayed, after a check that cost `cost`.
    pub fn note_hit(&mut self, path: &ScopePath, cost: i64) {
        let run = self.run;
        if let Some(slot) = self.slots.get_mut(path) {
            let gain = slot.work as i64 - cost;
            // The record pays for itself first.
            slot.unearned = (slot.unearned - gain.max(0)).max(0);
            if let Some(s) = self.sites.get_mut(slot.site_ix as usize) {
                s.totals.hits += 1;
                s.credit(gain, run);
            }
        }
    }

    /// A stale record from this site was tried and still produces the same,
    /// so what encloses it stays valid.
    pub fn note_cutoff(&mut self, site: u32) {
        let run = self.run;
        if let Some(s) = self.sites.get_mut(site as usize) {
            s.credit(COST_SCOPE + COST_RECORD, run);
        }
    }

    /// Every call site's ledger: function, callsite, totals, and whether the
    /// site is asleep now.
    pub fn site_report(&self) -> Vec<(FunctionId, u64, SiteTotals, bool)> {
        self.site_index
            .iter()
            .map(|(&(f, site), &ix)| {
                let s = &self.sites[ix as usize];
                (f, site, s.totals, s.wake != 0)
            })
            .collect()
    }

    /// Forget everything: the program changed under the records.
    pub fn clear(&mut self) {
        self.slots = Default::default();
        self.bytes = 0;
        self.open.clear();
        self.eq_cache.clear();
        self.sites.clear();
        self.site_index.clear();
    }

    pub fn get(&self, path: &ScopePath) -> Option<&MemoSlot> {
        self.slots.get(path)
    }

    pub fn get_mut(&mut self, path: &ScopePath) -> Option<&mut MemoSlot> {
        self.slots.get_mut(path)
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// The next record serial.
    pub fn next_serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    /// The memory the records hold, as estimated when each was stored.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Whether the table has room for another record: under both the record
    /// count and the memory bound.
    #[inline]
    pub fn has_room(&self) -> bool {
        self.slots.len() < MAX_SLOTS && self.bytes < MAX_TABLE_BYTES
    }

    /// Whether a record is stored at `path`.
    #[inline]
    pub fn contains(&self, path: &ScopePath) -> bool {
        self.slots.contains_key(path)
    }

    /// Store a record, replacing any at the same path. A record replaced
    /// without ever having been replayed charges its site the same way an
    /// eviction does: a scope that misses validation every run is paying for
    /// records it never gets anything back from.
    pub fn insert(&mut self, path: ScopePath, mut slot: MemoSlot) {
        slot.bytes = slot.approx_bytes(&path);
        self.bytes += slot.bytes;
        if let Some(old) = self.slots.insert(path, slot) {
            self.bytes = self.bytes.saturating_sub(old.bytes);
            if old.unearned > 0 {
                self.charge(old.site_ix, old.unearned);
            }
        }
    }

    /// Remove and return a record.
    pub fn take(&mut self, path: &ScopePath) -> Option<MemoSlot> {
        let slot = self.slots.remove(path)?;
        self.bytes = self.bytes.saturating_sub(slot.bytes);
        Some(slot)
    }

    /// Mark a slot visited this run.
    pub fn visit(&mut self, path: &ScopePath) {
        let run = self.run;
        if let Some(s) = self.slots.get_mut(path) {
            s.visited = run;
        }
    }

    /// Whether recording hooks should do anything right now: the innermost
    /// open scope may still be recorded, and nothing is suppressing records.
    #[inline]
    pub fn recording(&self) -> bool {
        self.open.last().is_some_and(|s| !s.effectful) && !self.suppress && !self.poisoned
    }

    /// The innermost open scope.
    #[inline]
    pub fn innermost(&mut self) -> Option<&mut OpenScope> {
        self.open.last_mut()
    }

    /// Start (or end) a validation walk: nothing is pending.
    pub fn clear_pending(&mut self) {
        self.class_overlay.clear();
        self.pending_state.clear();
        self.pending_cells.clear();
    }

    /// Mark the innermost open scope effectful.
    pub fn note_effect(&mut self) {
        if let Some(s) = self.open.last_mut() {
            s.effectful = true;
        }
    }

    /// Every heap value the table holds, for the collector. Records pin the
    /// values they compare against and replay; open scopes pin their
    /// arguments and what they have recorded so far.
    pub fn gc_roots(&self, mut mark: impl FnMut(Value)) {
        let mut seen = HashSet::new();
        for s in self.slots.values() {
            s.captures.iter().chain(&s.args).for_each(|v| mark(*v));
            mark(s.result);
            mark_deps(&s.deps, &mut mark);
            mark_outputs(&s.outputs, &mut mark);
            for (_, b) in &s.segments {
                b.mark_values(&mut seen, &mut mark);
            }
        }
        for s in &self.open {
            s.captures.iter().chain(&s.args).for_each(|v| mark(*v));
            mark_deps(&s.deps, &mut mark);
            if let Some(p) = &s.previous {
                mark(p.result);
                mark_deps(&p.deps, &mut mark);
                mark_outputs(&p.outputs, &mut mark);
                for (_, b) in &p.segments {
                    b.mark_values(&mut seen, &mut mark);
                }
            }
        }
    }

    /// Structural equality of two values for the memo's purposes, with this
    /// run's closure-pair cache. See [`ValueEq`].
    pub fn values_equal(
        &mut self,
        a: &Value,
        b: &Value,
        heap: &Heap,
        closures: &ClosureTable,
        budget: usize,
    ) -> bool {
        ValueEq::new(heap, closures, &mut self.eq_cache, budget).eq(a, b)
    }
}

/// [`ValueEq`] for a one-off comparison, outside a memo table and its
/// closure-pair cache (the frame gate's "did this `state` write change the
/// slot").
pub fn content_equal(
    a: &Value,
    b: &Value,
    heap: &Heap,
    closures: &ClosureTable,
    budget: usize,
) -> bool {
    let mut cache = FastMap::default();
    ValueEq::new(heap, closures, &mut cache, budget).eq(a, b)
}

/// Mark every heap value a record's dependencies hold (see
/// [`MemoTable::gc_roots`]).
fn mark_deps(deps: &[Dep], mark: &mut impl FnMut(Value)) {
    for d in deps {
        match d {
            Dep::Probe { args, result, .. } => {
                args.iter().for_each(|v| mark(*v));
                mark(*result);
            }
            Dep::StateRead { value, .. } => value.iter().for_each(|v| mark(*v)),
            Dep::StateWrite { value, .. }
            | Dep::CellRead { value, .. }
            | Dep::CellWrite { value, .. }
            | Dep::Observed { value, .. } => mark(*value),
            Dep::Command { args, .. } => args.iter().for_each(|v| mark(*v)),
            Dep::HostRead
            | Dep::ClassRead { .. }
            | Dep::ClassChange { .. }
            | Dep::EnumData { .. }
            | Dep::Clock { .. }
            | Dep::Deadline { .. }
            | Dep::Child { .. } => {}
        }
    }
}

fn mark_outputs(outputs: &[OutputSegment], mark: &mut impl FnMut(Value)) {
    outputs
        .iter()
        .flat_map(|seg| &seg.values)
        .for_each(|v| mark(*v));
}

/// Structural equality as the memo needs it. Unlike the language's `==` it
/// compares records by content and closures by function and captures, so a
/// callback re-created this frame from the same code with the same captured
/// values counts as the same callback. Cells compare by identity: two boxes
/// are the same input only if a write through one is visible through the
/// other. It gives up (answers "different", the safe answer) past its node
/// budget.
pub struct ValueEq<'a> {
    heap: &'a Heap,
    closures: &'a ClosureTable,
    cache: &'a mut FastMap<(ClosureId, ClosureId), bool>,
    budget: usize,
    /// Closure pairs on the current comparison path; a pair met again is
    /// assumed equal, which is what makes mutually-capturing functions
    /// comparable.
    visiting: Vec<(ClosureId, ClosureId)>,
}

impl<'a> ValueEq<'a> {
    fn new(
        heap: &'a Heap,
        closures: &'a ClosureTable,
        cache: &'a mut FastMap<(ClosureId, ClosureId), bool>,
        budget: usize,
    ) -> Self {
        ValueEq {
            heap,
            closures,
            cache,
            budget,
            visiting: Vec::new(),
        }
    }

    pub fn eq(&mut self, a: &Value, b: &Value) -> bool {
        if self.budget == 0 {
            return false;
        }
        self.budget -= 1;
        let heap = self.heap;
        match (a, b) {
            (Value::Nil, Value::Nil) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
            (Value::Ramp(a), Value::Ramp(b)) => {
                a.value().to_bits() == b.value().to_bits() && a.rate() == b.rate()
            }
            (Value::String(a), Value::String(b)) => {
                a == b || heap.get_string(*a) == heap.get_string(*b)
            }
            (Value::Symbol(a), Value::Symbol(b)) => a == b,
            (Value::Vec2(a), Value::Vec2(b)) => {
                a == b || {
                    let ((ax, ay), (bx, by)) = (heap.get_vec2(*a), heap.get_vec2(*b));
                    ax.to_bits() == bx.to_bits() && ay.to_bits() == by.to_bits()
                }
            }
            (Value::Vec3(a), Value::Vec3(b)) => {
                a == b || {
                    let (xs, ys) = (heap.get_vec3(*a), heap.get_vec3(*b));
                    xs.iter().zip(ys).all(|(x, y)| x.to_bits() == y.to_bits())
                }
            }
            (Value::List(a), Value::List(b)) => {
                if a == b {
                    return true;
                }
                let (xs, ys) = (heap.get_list(*a), heap.get_list(*b));
                xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| self.eq(x, y))
            }
            (Value::Map(a), Value::Map(b)) => {
                if a == b {
                    return true;
                }
                if heap.map_class_name(*a) != heap.map_class_name(*b) {
                    return false;
                }
                let (xs, ys) = (heap.get_map(*a), heap.get_map(*b));
                // Same shape: the keys match position by position.
                if std::sync::Arc::ptr_eq(xs.shape(), ys.shape()) {
                    return xs.values().zip(ys.values()).all(|(x, y)| self.eq(x, y));
                }
                xs.len() == ys.len()
                    && xs.iter().all(|(k, x)| match ys.get(k) {
                        Some(y) => self.eq(x, y),
                        None => false,
                    })
            }
            // Entry by entry, in order: a scope that iterates the map sees
            // its order, so two orders are two inputs.
            (Value::Dict(a), Value::Dict(b)) => {
                if a == b {
                    return true;
                }
                let (xs, ys) = (heap.get_dict(*a), heap.get_dict(*b));
                xs.len() == ys.len()
                    && xs
                        .iter()
                        .zip(ys.iter())
                        .all(|((xk, xv), (yk, yv))| self.eq(&xk, &yk) && self.eq(&xv, &yv))
            }
            (
                Value::EnumVariant { tag: at, data: ad },
                Value::EnumVariant { tag: bt, data: bd },
            ) => {
                (at == bt || heap.tag_str(*at) == heap.tag_str(*bt))
                    && self.eq(&Value::List(*ad), &Value::List(*bd))
            }
            (Value::F64Array(a), Value::F64Array(b)) => {
                a == b || heap.get_f64_array(*a) == heap.get_f64_array(*b)
            }
            (Value::Element(a), Value::Element(b)) => {
                a == b
                    || (heap.get_string(heap.get_element_tag(*a))
                        == heap.get_string(heap.get_element_tag(*b))
                        && self.eq(
                            &Value::Map(heap.get_element_props(*a)),
                            &Value::Map(heap.get_element_props(*b)),
                        )
                        && self.eq(
                            &Value::List(heap.get_element_children(*a)),
                            &Value::List(heap.get_element_children(*b)),
                        ))
            }
            (Value::Cell(a), Value::Cell(b)) => a == b,
            (Value::Closure(a), Value::Closure(b)) => self.closures_eq(*a, *b),
            (Value::OverloadSet(a), Value::OverloadSet(b)) => {
                if a == b {
                    return true;
                }
                if !self.closures.is_set_live(*a) || !self.closures.is_set_live(*b) {
                    return false;
                }
                let (xs, ys) = (self.closures.set(*a), self.closures.set(*b));
                xs.len() == ys.len()
                    && xs.iter().zip(ys).all(|(x, y)| {
                        x.arity == y.arity && self.closures_eq(x.closure_id, y.closure_id)
                    })
            }
            (Value::NativeFunction(a), Value::NativeFunction(b)) => a == b,
            (Value::Handle(a), Value::Handle(b)) => a == b,
            _ => false,
        }
    }

    fn closures_eq(&mut self, a: ClosureId, b: ClosureId) -> bool {
        if a == b {
            return true;
        }
        if let Some(&known) = self.cache.get(&(a, b)) {
            return known;
        }
        if self.visiting.contains(&(a, b)) {
            return true;
        }
        if !self.closures.is_closure_live(a) || !self.closures.is_closure_live(b) {
            return false;
        }
        let (ca, cb) = (self.closures.closure(a), self.closures.closure(b));
        if ca.function_id != cb.function_id || ca.captures.len() != cb.captures.len() {
            self.cache.insert((a, b), false);
            return false;
        }
        self.visiting.push((a, b));
        let caps_a = ca.captures.clone();
        let caps_b = cb.captures.clone();
        let equal = caps_a.iter().zip(&caps_b).all(|(x, y)| self.eq(x, y));
        self.visiting.pop();
        // Only a definite answer is cached: a comparison that ran out of
        // budget says nothing about the pair.
        if equal || self.budget > 0 {
            self.cache.insert((a, b), equal);
        }
        equal
    }
}

/// Whether `v` holds (directly, in a container, or through a closure's
/// captures) a cell in `locals`. A scope whose result or a write carries one of
/// its own cells has let mutable state escape, and cannot be replayed: the
/// cached cell would carry writes made after the scope returned.
pub fn holds_local_cell(
    v: &Value,
    heap: &Heap,
    closures: &ClosureTable,
    locals: &CellSet,
) -> bool {
    let mut budget = LOCAL_CELL_SCAN_BUDGET;
    !locals.is_empty() && scan_for_local_cell(v, heap, closures, locals, &mut budget)
}

/// The first `var` cell `v` holds (directly, in a container, or through a
/// closure's captures, to any depth) that `allowed` rejects.
///
/// This is the check on a `memo(key)` value (docs/standard-docs/language-guide/memo.md): an entry
/// is handed to every caller with an equal key, in this run and later ones,
/// so a value carrying mutable state would share it between them (a closure
/// over a local `var`), or keep a cell a later run no longer uses (a closure
/// over a top-level `var`, which each run makes afresh). Unlike
/// [`holds_local_cell`] there is no budget: it runs only on a miss, over a
/// value the initializer just produced.
pub fn find_cell(
    v: &Value,
    heap: &Heap,
    closures: &ClosureTable,
    allowed: &dyn Fn(CellId) -> bool,
) -> Option<CellId> {
    fn walk(
        v: &Value,
        heap: &Heap,
        closures: &ClosureTable,
        allowed: &dyn Fn(CellId) -> bool,
        seen: &mut HashSet<ClosureId>,
    ) -> Option<CellId> {
        match v {
            Value::Cell(id) => (!allowed(*id)).then_some(*id),
            Value::List(id) => heap
                .get_list(*id)
                .iter()
                .find_map(|e| walk(e, heap, closures, allowed, seen)),
            Value::Map(id) => heap
                .get_map(*id)
                .values()
                .find_map(|e| walk(e, heap, closures, allowed, seen)),
            Value::Dict(id) => heap
                .get_dict(*id)
                .all_values()
                .find_map(|e| walk(&e, heap, closures, allowed, seen)),
            Value::EnumVariant { data, .. } => walk(&Value::List(*data), heap, closures, allowed, seen),
            Value::Element(id) => walk(&Value::Map(heap.get_element_props(*id)), heap, closures, allowed, seen)
                .or_else(|| walk(&Value::List(heap.get_element_children(*id)), heap, closures, allowed, seen)),
            Value::Closure(id) => {
                if !closures.is_closure_live(*id) || !seen.insert(*id) {
                    return None;
                }
                closures
                    .closure(*id)
                    .captures
                    .iter()
                    .find_map(|c| walk(c, heap, closures, allowed, seen))
            }
            Value::OverloadSet(id) => {
                if !closures.is_set_live(*id) {
                    return None;
                }
                closures
                    .set(*id)
                    .iter()
                    .find_map(|e| walk(&Value::Closure(e.closure_id), heap, closures, allowed, seen))
            }
            _ => None,
        }
    }
    walk(v, heap, closures, allowed, &mut HashSet::new())
}

/// Node budget for one [`holds_local_cell`] scan; past it the scan assumes
/// the worst.
const LOCAL_CELL_SCAN_BUDGET: usize = 256;

fn scan_for_local_cell(
    v: &Value,
    heap: &Heap,
    closures: &ClosureTable,
    locals: &CellSet,
    budget: &mut usize,
) -> bool {
    if *budget == 0 {
        // Out of budget: assume the worst.
        return true;
    }
    *budget -= 1;
    match v {
        Value::Cell(id) => locals.contains(id),
        Value::List(id) => heap
            .get_list(*id)
            .iter()
            .any(|e| scan_for_local_cell(e, heap, closures, locals, budget)),
        Value::Map(id) => heap
            .get_map(*id)
            .values()
            .any(|e| scan_for_local_cell(e, heap, closures, locals, budget)),
        Value::Dict(id) => heap
            .get_dict(*id)
            .all_values()
            .any(|e| scan_for_local_cell(&e, heap, closures, locals, budget)),
        Value::EnumVariant { data, .. } => {
            scan_for_local_cell(&Value::List(*data), heap, closures, locals, budget)
        }
        Value::Element(id) => {
            scan_for_local_cell(
                &Value::Map(heap.get_element_props(*id)),
                heap,
                closures,
                locals,
                budget,
            ) || scan_for_local_cell(
                &Value::List(heap.get_element_children(*id)),
                heap,
                closures,
                locals,
                budget,
            )
        }
        Value::Closure(id) => {
            closures.is_closure_live(*id)
                && closures
                    .closure(*id)
                    .captures
                    .iter()
                    .any(|c| scan_for_local_cell(c, heap, closures, locals, budget))
        }
        Value::OverloadSet(id) => {
            closures.is_set_live(*id)
                && closures.set(*id).iter().any(|e| {
                    scan_for_local_cell(
                        &Value::Closure(e.closure_id),
                        heap,
                        closures,
                        locals,
                        budget,
                    )
                })
        }
        _ => false,
    }
}

/// Whether a value is a heap container a scope could mutate in place after
/// handing it to a native — the arguments a probe fingerprints.
pub fn is_container(v: &Value) -> bool {
    matches!(
        v,
        Value::List(_) | Value::Map(_) | Value::Dict(_) | Value::F64Array(_) | Value::Element(_)
    )
}

/// Fingerprint of a probe's container arguments (0 when there are none).
pub fn container_args_fingerprint(args: &[Value], heap: &Heap) -> u64 {
    let mut fp = 0u64;
    for a in args {
        if is_container(a) {
            fp = fp.rotate_left(7) ^ crate::run_deps::fingerprint_binding(Some(a), heap);
        }
    }
    fp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::RuntimeClosure;

    #[test]
    fn records_compare_by_content_and_closures_by_structure() {
        let mut heap = Heap::new();
        let mut closures = ClosureTable::new();
        let mut table = MemoTable::default();

        let mut m1 = crate::heap::RecordMap::default();
        m1.insert("x".to_string(), Value::Int(1));
        let a = Value::Map(heap.alloc_map(m1.clone()));
        let b = Value::Map(heap.alloc_map(m1.clone()));
        assert!(table.values_equal(&a, &b, &heap, &closures, ARG_COMPARE_BUDGET));

        let c1 = closures.alloc_closure(RuntimeClosure {
            function_id: FunctionId(3),
            captures: vec![a],
        });
        let c2 = closures.alloc_closure(RuntimeClosure {
            function_id: FunctionId(3),
            captures: vec![b],
        });
        let c3 = closures.alloc_closure(RuntimeClosure {
            function_id: FunctionId(3),
            captures: vec![Value::Int(9)],
        });
        let (v1, v2, v3) = (Value::Closure(c1), Value::Closure(c2), Value::Closure(c3));
        assert!(table.values_equal(&v1, &v2, &heap, &closures, ARG_COMPARE_BUDGET));
        assert!(!table.values_equal(&v1, &v3, &heap, &closures, ARG_COMPARE_BUDGET));
        // Cached answers survive.
        assert!(table.values_equal(&v1, &v2, &heap, &closures, ARG_COMPARE_BUDGET));

        // A cell is an identity, not a value.
        let cell_a = Value::Cell(heap.alloc_cell(Value::Int(1)));
        let cell_b = Value::Cell(heap.alloc_cell(Value::Int(1)));
        assert!(!table.values_equal(&cell_a, &cell_b, &heap, &closures, ARG_COMPARE_BUDGET));
        assert!(table.values_equal(&cell_a, &cell_a, &heap, &closures, ARG_COMPARE_BUDGET));
    }

    #[test]
    fn comparison_gives_up_past_the_budget() {
        let mut heap = Heap::new();
        let closures = ClosureTable::new();
        let big: Vec<Value> = (0..300).map(Value::Int).collect();
        let a = Value::List(heap.alloc_list(big.clone()));
        let b = Value::List(heap.alloc_list(big));
        assert!(!content_equal(&a, &b, &heap, &closures, 256));
        // Same id short-circuits regardless of size.
        assert!(content_equal(&a, &a, &heap, &closures, 256));
    }

    #[test]
    fn mutually_capturing_closures_compare_without_looping() {
        let heap = Heap::new();
        let mut closures = ClosureTable::new();
        let mut table = MemoTable::default();
        let a = closures.alloc_closure(RuntimeClosure {
            function_id: FunctionId(1),
            captures: vec![],
        });
        let b = closures.alloc_closure(RuntimeClosure {
            function_id: FunctionId(1),
            captures: vec![],
        });
        closures.closure_mut(a).captures = vec![Value::Closure(b)];
        closures.closure_mut(b).captures = vec![Value::Closure(a)];
        assert!(table.values_equal(
            &Value::Closure(a),
            &Value::Closure(b),
            &heap,
            &closures,
            ARG_COMPARE_BUDGET
        ));
    }

    #[test]
    fn a_local_cell_is_found_through_a_closure_in_a_record() {
        let mut heap = Heap::new();
        let mut closures = ClosureTable::new();
        let cell = heap.alloc_cell(Value::Int(0));
        let c = closures.alloc_closure(RuntimeClosure {
            function_id: FunctionId(1),
            captures: vec![Value::Cell(cell)],
        });
        let mut m = crate::heap::RecordMap::default();
        m.insert("on_click".to_string(), Value::Closure(c));
        let rec = Value::Map(heap.alloc_map(m));
        let mut locals = CellSet::default();
        assert!(!holds_local_cell(&rec, &heap, &closures, &locals));
        locals.insert(cell);
        assert!(holds_local_cell(&rec, &heap, &closures, &locals));
    }

    #[test]
    fn sweep_keeps_only_slots_visited_this_run() {
        let mut table = MemoTable::default();
        let slot = |visited| MemoSlot {
            serial: 1,
            visited,
            fn_id: FunctionId(0),
            site: 0,
            site_ix: 0,
            work: 100,
            unearned: 0,
            captures: ScopeValues::new(),
            args: ScopeValues::new(),
            result: Value::Nil,
            deps: vec![],
            outputs: vec![],
            segments: Default::default(),
            touches: StateTouches::default(),
            host_revision: 0,
            pure: true,
            bytes: 0,
        };
        table.begin_run();
        let run = table.run();
        let p1: ScopePath = SmallVec::from_slice(&[PathPart::Call(1)]);
        let p2: ScopePath = SmallVec::from_slice(&[PathPart::Call(2)]);
        table.insert(p1.clone(), slot(run));
        table.insert(p2.clone(), slot(run.wrapping_sub(1)));
        assert_eq!(table.sweep(), 1);
        assert!(table.get(&p1).is_some());
        assert!(table.get(&p2).is_none());
        assert_eq!(table.stats.evicted, 1);
    }
}

/// End-to-end checks through `Env::run`, the way a console program or a host
/// frame loop exercises the memo.
#[cfg(test)]
mod env_tests {
    use super::*;
    use crate::env::Env;
    use crate::value::Value;

    fn env(src: &str) -> (Env, crate::stack::StackKey) {
        let mut env = Env::new();
        // The memo is what is under test. A top-level call with constant
        // arguments is a static value, and with the static cache on the
        // second run would not make the call at all.
        env.set_static_cache(false);
        let pid = env.load_program(src).unwrap();
        let sid = env.create_stack(pid).unwrap();
        (env, sid)
    }

    /// A function big enough to be worth a record (see `MIN_SCOPE_INSTS`).
    const SQUARE: &str = "fn square(x)
  let acc = 0
  for k in range(0, 20) do acc = acc + x end
  acc * x / 20 + 1
end
";

    #[test]
    fn a_pure_call_is_replayed_on_the_second_run() {
        let src = format!(
            "{SQUARE}let total = 0
for i in range(0, 10) do total = total + square(i) end
total"
        );
        let (mut env, sid) = env(&src);
        let first = env.run(sid).unwrap();
        assert_eq!(first, Value::Int(295));
        let recorded = env.memo_stats(sid).unwrap().records;
        env.reset_stack(sid).unwrap();
        let second = env.run(sid).unwrap();
        assert_eq!(second, first);
        let stats = env.memo_stats(sid).unwrap();
        assert!(recorded > 0, "the calls were recorded");
        assert_eq!(stats.hits, recorded, "and every one replayed");
    }

    #[test]
    fn a_site_whose_records_are_never_replayed_goes_cold() {
        // Every call gets an argument it has never been called with, so no
        // record can ever be replayed and each run throws the last run's
        // away. Once the site's credit is spent it sleeps, a try now and
        // then aside, instead of paying for 20
        // records a run forever.
        let src = format!(
            "{SQUARE}\nstate n = 0\nn = n + 1\nlet t = 0\nfor i in range(0, 20) do t = t + square(n * 100 + i) end\nt"
        );
        let (mut env, sid) = env(&src);
        let mut per_run = Vec::new();
        for _ in 0..8 {
            let before = env.memo_stats(sid).unwrap().records;
            env.reset_stack(sid).unwrap();
            env.run(sid).unwrap();
            per_run.push(env.memo_stats(sid).unwrap().records - before);
        }
        let stats = env.memo_stats(sid).unwrap();
        assert_eq!(
            stats.hits, 0,
            "a fresh argument every call can never replay"
        );
        assert!(stats.cold > 0, "the site went cold: {stats:?}");
        assert_eq!(
            per_run[0], 20,
            "it records everything at first: {per_run:?}"
        );
        assert!(
            per_run[7] <= 1,
            "and only probes once a run when cold: {per_run:?}"
        );
    }

    #[test]
    fn a_site_whose_scopes_are_always_folded_stops_opening_them() {
        // `twice` is far under MIN_SCOPE_INSTS, so every scope it opens is
        // folded into the caller. After some folds the site stops
        // opening scopes, a try now and then aside; the answer is unchanged.
        let src = "fn twice(x)\n  x * 2\nend\nlet t = 0\nfor i in range(0, 20) do t = t + twice(i) end\nt";
        let (mut env, sid) = env(src);
        let mut folded_per_run = Vec::new();
        for _ in 0..4 {
            let before = env.memo_stats(sid).unwrap().inlined;
            env.reset_stack(sid).unwrap();
            assert_eq!(env.run(sid).unwrap(), Value::Int(380));
            folded_per_run.push(env.memo_stats(sid).unwrap().inlined - before);
        }
        let stats = env.memo_stats(sid).unwrap();
        assert!(stats.tiny > 0, "the site went tiny: {stats:?}");
        assert!(
            folded_per_run[3] <= 1,
            "and opens only its probe scope per run: {folded_per_run:?}"
        );
    }

    #[test]
    fn a_tiny_site_is_recorded_again_once_its_calls_grow() {
        // `work(n)` is tiny while `n` is 0, then loops once `n` grows: the
        // once-per-run probe records it and replays resume.
        let src = "fn work(n)
  let acc = 0
  for k in range(0, n) do acc = acc + k end
  acc
end
state n = 0
let t = 0
for i in range(0, 30) do t = t + work(n + i * 0) end
n = 40
t";
        let (mut env, sid) = env(src);
        env.run(sid).unwrap();
        for _ in 0..6 {
            env.reset_stack(sid).unwrap();
            env.run(sid).unwrap();
        }
        let stats = env.memo_stats(sid).unwrap();
        assert!(stats.tiny > 0, "it went tiny while n was 0: {stats:?}");
        assert!(stats.hits > 0, "and replays once it grew: {stats:?}");
    }

    #[test]
    fn a_cold_site_records_again_once_it_starts_replaying() {
        // The same shape, but the arguments settle after the site has gone
        // cold. The once-per-run probe notices, and replays resume.
        let src = format!(
            "{SQUARE}\nstate n = 0\nif n < 4 then n = n + 1 end\nlet t = 0\nfor i in range(0, 20) do t = t + square(n * 100 + i) end\nt"
        );
        let (mut env, sid) = env(&src);
        for _ in 0..40 {
            env.reset_stack(sid).unwrap();
            env.run(sid).unwrap();
        }
        let stats = env.memo_stats(sid).unwrap();
        assert!(stats.cold > 0, "it went cold while `n` moved: {stats:?}");
        assert!(
            stats.hits > 0,
            "and replays again once it settled: {stats:?}"
        );
    }

    /// Records made in each of `runs` runs of `src`.
    fn records_per_run(src: &str, runs: usize) -> Vec<u64> {
        let (mut env, sid) = env(src);
        (0..runs)
            .map(|_| {
                let before = env.memo_stats(sid).unwrap().records;
                env.reset_stack(sid).unwrap();
                env.run(sid).unwrap();
                env.memo_stats(sid).unwrap().records - before
            })
            .collect()
    }

    #[test]
    fn a_sleeping_site_is_tried_less_and_less_often() {
        let src = format!(
            "{SQUARE}\nstate n = 0\nn = n + 1\nlet t = 0\nfor i in range(0, 20) do t = t + square(n * 100 + i) end\nt"
        );
        let per_run = records_per_run(&src, 400);
        let tries: Vec<usize> = (10..400).filter(|&i| per_run[i] > 0).collect();
        assert!(tries.iter().all(|&i| per_run[i] == 1), "a try is one record: {per_run:?}");
        assert!((4..=9).contains(&tries.len()), "tried in runs {tries:?}");
        let gaps: Vec<usize> = tries.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.windows(2).all(|g| g[1] >= g[0]), "the naps grow: {gaps:?}");
        assert!(gaps.iter().all(|&g| g <= 70), "and stop growing: {gaps:?}");
    }

    #[test]
    fn a_heavy_call_is_always_worth_a_record() {
        // Never the same argument, but one record is nothing next to the call.
        let src = "fn heavy(x)
  let acc = 0
  for k in range(0, 5000) do acc = acc + x end
  acc
end
state n = 0
n = n + 1
heavy(n)";
        assert!(records_per_run(src, 60).iter().all(|&r| r == 1));
    }

    #[test]
    fn a_site_that_has_never_replayed_makes_a_bounded_number_of_records() {
        let src = format!("{SQUARE}\nlet t = 0\nfor i in range(0, 2000) do t = t + square(i) end\nt");
        let per_run = records_per_run(&src, 4);
        assert_eq!(per_run[0], UNPROVEN_RECORDS_PER_RUN as u64, "{per_run:?}");
        assert_eq!(per_run[1], 2000 - per_run[0], "the rest once the first replayed: {per_run:?}");
        assert_eq!(per_run[2..], [0, 0], "and then it all replays");
    }

    #[test]
    fn a_call_whose_result_is_mutated_in_place_is_not_replayed() {
        // `build`'s result roots an in-place web in the caller, so the call
        // is kept out of memoized scopes: a record would hold the array the
        // loop then rewrites, and the next run would replay it already bumped.
        let (mut env, sid) = env("fn build(n)
  let s = 0
  for k in range(0, 40) do s = s + k end
  f64_array(n)
end
let a = build(4)
for i in range(0, 4) do a[i] = a[i] + 1.0 end
a[0]");
        for _ in 0..3 {
            env.reset_stack(sid).unwrap();
            assert_eq!(env.run(sid).unwrap(), Value::Float(1.0));
        }
        assert_eq!(env.memo_stats(sid).unwrap().hits, 0);
    }

    #[test]
    fn a_counter_in_a_called_function_keeps_counting() {
        let (mut env, sid) = env("fn tick()
  state n = 0
  n = n + 1
  n
end
tick() + tick()");
        assert_eq!(env.run(sid).unwrap(), Value::Int(2));
        env.reset_stack(sid).unwrap();
        assert_eq!(env.run(sid).unwrap(), Value::Int(4));
        env.reset_stack(sid).unwrap();
        assert_eq!(env.run(sid).unwrap(), Value::Int(6));
        assert_eq!(
            env.memo_stats(sid).unwrap().hits,
            0,
            "a scope that changes its state never validates"
        );
    }

    #[test]
    fn a_printing_call_prints_on_every_run() {
        let (mut env, sid) = env("fn hello(i) print(\"hi {i}\") end
for i in range(0, 3) do hello(i) end");
        for _ in 0..3 {
            env.reset_stack(sid).unwrap();
            env.run(sid).unwrap();
            assert_eq!(env.take_output().len(), 3);
        }
        assert_eq!(env.memo_stats(sid).unwrap().hits, 0);
    }

    #[test]
    fn records_do_not_survive_a_program_transfer() {
        let src = format!("{SQUARE}square(1) + square(2)");
        let (mut env, sid) = env(&src);
        assert_eq!(env.run(sid).unwrap(), Value::Int(7));
        assert!(env.memo_slots(sid) > 0);
        let pid = env.stack(sid).unwrap().program_id;
        let program = env.compile_program(pid, &src).unwrap();
        env.transfer_state(sid, program).unwrap();
        assert_eq!(env.memo_slots(sid), 0);
        env.reset_stack(sid).unwrap();
        assert_eq!(env.run(sid).unwrap(), Value::Int(7));
    }

    #[test]
    fn unvisited_records_are_evicted() {
        let src = format!(
            "state var which = 0
{SQUARE}fn cube(x)
  let acc = 0
  for k in range(0, 20) do acc = acc + x * x end
  acc * x / 20
end
let r = if get which == 0 then square(3) else cube(3) end
set which = 1 - get which
r"
        );
        let (mut env, sid) = env(&src);
        assert_eq!(env.run(sid).unwrap(), Value::Int(10));
        assert_eq!(env.memo_slots(sid), 1);
        env.reset_stack(sid).unwrap();
        assert_eq!(env.run(sid).unwrap(), Value::Int(27));
        assert_eq!(
            env.memo_slots(sid),
            1,
            "square's record went with its branch"
        );
        assert_eq!(env.memo_stats(sid).unwrap().evicted, 1);
    }
    #[test]
    fn deep_recursion_opens_no_scope_past_the_depth_bound() {
        // Each level's record would carry a path as long as the level is
        // deep, so only the top `MAX_SCOPE_FRAME_DEPTH` levels get one.
        let src = "fn down(n)\n  if n == 0 then 0 else 1 + down(n - 1) end\nend\ndown(3000)";
        let (mut env, sid) = env(src);
        assert_eq!(env.run(sid).unwrap(), Value::Int(3000));
        let slots = env.memo_slots(sid);
        assert!(
            slots > 0 && slots <= MAX_SCOPE_FRAME_DEPTH,
            "{slots} records for 3000 levels"
        );
        // The top record still replays the whole recursion.
        let hits = env.memo_stats(sid).unwrap().hits;
        env.reset_stack(sid).unwrap();
        assert_eq!(env.run(sid).unwrap(), Value::Int(3000));
        assert_eq!(env.memo_stats(sid).unwrap().hits, hits + 1);
    }

    #[test]
    fn the_table_counts_its_records_bytes_and_stops_at_the_bound() {
        let mut table = MemoTable::default();
        let slot = |values: usize| MemoSlot {
            serial: 1,
            visited: 0,
            fn_id: FunctionId(0),
            site: 0,
            site_ix: 0,
            work: 100,
            unearned: 0,
            captures: ScopeValues::new(),
            args: ScopeValues::new(),
            result: Value::Nil,
            deps: vec![],
            outputs: vec![OutputSegment {
                sym: SymbolId(0),
                values: vec![Value::Nil; values],
                origins: None,
            }],
            segments: Default::default(),
            touches: StateTouches::default(),
            host_revision: 0,
            pure: true,
            bytes: 0,
        };
        table.begin_run();
        let p1: ScopePath = SmallVec::from_slice(&[PathPart::Call(1)]);
        let p2: ScopePath = SmallVec::from_slice(&[PathPart::Call(2)]);
        table.insert(p1.clone(), slot(10));
        let one = table.bytes();
        assert!(one >= 10 * std::mem::size_of::<Value>());
        // Replacing a record charges the new one and refunds the old.
        table.insert(p1.clone(), slot(10));
        assert_eq!(table.bytes(), one);
        assert!(table.has_room());
        // One record past the byte bound: no room, long before MAX_SLOTS.
        table.insert(
            p2.clone(),
            slot(MAX_TABLE_BYTES / std::mem::size_of::<Value>()),
        );
        assert!(!table.has_room());
        assert!(table.take(&p2).is_some());
        assert_eq!(table.bytes(), one);
        assert!(table.has_room());
        // Neither record was visited by a later run: the sweep refunds both.
        table.begin_run();
        table.sweep();
        assert_eq!((table.len(), table.bytes()), (0, 0));
    }

    #[test]
    fn a_scope_past_the_dependency_bound_stops_keeping_them() {
        let mut scope = OpenScope {
            path: ScopePath::new(),
            depth: 1,
            fn_id: FunctionId(0),
            site: 0,
            captures: ScopeValues::new(),
            args: ScopeValues::new(),
            deps: Vec::new(),
            out_start: SmallVec::new(),
            seg_start: SmallVec::new(),
            insts_at_entry: 0,
            work_at_entry: 0,
            site_ix: 0,
            rng_at_entry: 0,
            effectful: false,
            wrote_in_place: false,
            local_cells: Default::default(),
            capture: None,
            previous: None,
        };
        for _ in 0..=MAX_SCOPE_DEPS {
            scope.note(|| Dep::HostRead);
        }
        assert!(!scope.effectful);
        assert_eq!(scope.deps.len(), MAX_SCOPE_DEPS + 1);
        scope.note(|| Dep::HostRead);
        assert!(scope.effectful, "one more gives the scope up");
        assert!(scope.deps.is_empty());
        scope.note(|| panic!("an effectful scope builds no dependency"));
        // A folded child's dependencies are dropped the same way.
        let mut child = vec![Dep::HostRead];
        scope.absorb(&mut child);
        assert!(child.is_empty() && scope.deps.is_empty());
    }
}
