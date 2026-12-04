//! What the last run of a stack depended on, so a host can skip a frame whose
//! inputs have not changed.
//!
//! Every host re-runs its script once per frame. Most of those frames read
//! exactly what the previous frame read and would draw exactly what it drew.
//! [`RunDeps`] records, per run, the things a run's result can depend on:
//!
//! - the host bindings it read (`mouse_x`, `time`, `screen_width`, …), each
//!   with a content fingerprint of the value it saw;
//! - whether it consulted host data outside the binding table (a `host_data`
//!   or `query` native), which only the host can say has changed;
//! - whether it consumed randomness;
//! - whether it left `state` different from how it found it, in which case the
//!   *next* run may differ even with identical inputs (a counter, a motion
//!   that has not settled).
//!
//! [`crate::env::Env::run_needed`] compares that record against the present:
//! a run is needed if any read binding's fingerprint differs, or any of the
//! other flags says the previous run did not reach a fixed point. A host that
//! consults it before `env.run` gets exact, host-independent frame gating: a
//! form that never reads `time()` stops running while the pointer is still.
//!
//! Recording is cheap and always on. A binding read sets one flag in a vector
//! indexed by symbol id; fingerprints are computed once per completed run for
//! the handful of symbols read, and only for those the host has set since the
//! record before (each binding carries a revision). Nothing here is a GC
//! root: only fingerprints and revisions (u64s) outlive the run.

use std::collections::HashMap;

use crate::closure_table::ClosureTable;
use crate::heap::Heap;
use crate::memo::content_equal;
use crate::native_fn::InputClasses;
use crate::symbol::SymbolId;
use crate::value::Value;

/// Why [`crate::env::Env::run_needed`] says a run is needed. Diagnostic: a
/// host overlay or a test can show which input moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunReason {
    /// No completed run has recorded its dependencies yet (a fresh stack, a
    /// run that yielded or was reset before completing).
    NoRecord,
    /// The host asked for a run ([`crate::env::Env::invalidate_run`]), or
    /// changed state from outside (`set_state`, `restore_state`, hot reload).
    Forced,
    /// A binding the last run read has a different value now.
    BindingChanged(SymbolId),
    /// The last run consulted host data outside the binding table
    /// (`host_data`, `query`, …) and the host has since reported it changed.
    HostDataChanged,
    /// The last run wrote a different value into some `state` slot, so the
    /// next run starts from different state.
    StateUnsettled,
    /// The last run drew from the random stream; another run would draw
    /// different numbers.
    RngConsumed,
    /// The last run asked a clock question whose answer holds only until a
    /// time that has now come ([`RunDeps::note_deadline`]): `before(t)`,
    /// `phase(p)`.
    Deadline,
}

/// A clock question's expiry, as the completed record keeps it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Deadline {
    sym: SymbolId,
    /// What the clock read when the answers were given.
    asked: f64,
    /// When the earliest of them stops holding.
    at: f64,
}

/// A clock binding's value as seconds, if it holds a number.
fn clock_seconds(bindings: &HashMap<SymbolId, Value>, sym: SymbolId) -> Option<f64> {
    match bindings.get(&sym) {
        Some(Value::Float(f)) => Some(*f),
        Some(Value::Int(n)) => Some(*n as f64),
        _ => None,
    }
}

/// The revisioned classes, each with a slot in [`RunDeps`]'s counters.
const REVISIONED_CLASSES: [(InputClasses, &str); 3] = [
    (InputClasses::PHYSICS, "PHYSICS"),
    (InputClasses::NET, "NET"),
    (InputClasses::CAMERA, "CAMERA"),
];
const CLASS_SLOTS: usize = REVISIONED_CLASSES.len();

/// The counter slot of a single revisioned class.
#[inline]
fn class_slot(class: InputClasses) -> Option<usize> {
    REVISIONED_CLASSES.iter().position(|(c, _)| *c == class)
}

/// A snapshot of [`RunDeps::activity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub binding_reads: u32,
    pub host_reads: u32,
    pub emits: u32,
    pub effects: u32,
}

/// The dependency record of one stack's most recent run. Lives on the
/// [`crate::stack::Stack`]; see the module docs.
#[derive(Debug, Clone, Default)]
pub struct RunDeps {
    /// Per-symbol "read this run" flags, indexed by `SymbolId.0`. Grown on
    /// demand; cleared between runs by walking `read_list`, not the vector.
    read_flags: Vec<bool>,
    /// The symbols read this run, in first-read order.
    read_list: Vec<SymbolId>,
    /// The completed record: each binding read by the last run, the
    /// fingerprint of the value it read, and the binding's revision then (see
    /// [`ExecutionContext::binding_revisions`]). A binding still at that
    /// revision still holds that value, so it is not fingerprinted again;
    /// revision 0 is a binding never set and proves nothing.
    ///
    /// [`ExecutionContext::binding_revisions`]: crate::execution_context::ExecutionContext::binding_revisions
    reads: Vec<(SymbolId, u64, u64)>,
    /// The last run called a native that reads host data outside the binding
    /// table. See [`note_host_read`](Self::note_host_read).
    host_read: bool,
    /// Host-data revision the last run saw; the host bumps it through
    /// [`crate::env::Env::note_host_data_changed`].
    host_data_revision: u64,
    /// Current host-data revision.
    host_data_now: u64,
    /// The revisioned classes ([`InputClasses::REVISIONED`]: `PHYSICS`,
    /// `NET`) the last run read, and each one's revision then and now, by
    /// [`class_slot`]. A sub-class of host data with its own counter, so a
    /// physics step does not invalidate what read only host data.
    class_read: u16,
    /// The revisioned classes, and `HOST_DATA`, a native changed during the
    /// run in progress
    /// ([`note_class_changed_in_run`](Self::note_class_changed_in_run)): a
    /// run that read one of them did not reach a fixed point.
    class_changed_in_run: u16,
    class_revision: [u64; CLASS_SLOTS],
    class_now: [u64; CLASS_SLOTS],
    /// The revisioned classes a native changed during its call, each with
    /// its revision before and after, in order: what the VM reads around a
    /// `command` native's call to record the change in the memoized scope
    /// (`crate::memo::Dep::ClassChange`). The VM truncates it back to where
    /// it stood before each native call, so it holds at most the changes of
    /// the calls in progress.
    in_call_changes: Vec<(InputClasses, u64, u64)>,
    /// The RNG state when the run began, to detect draws.
    rng_at_start: u64,
    rng_consumed: bool,
    /// Set by state instructions during the run when a slot ends up holding a
    /// different value than it started with.
    state_unsettled: bool,
    /// The `state` write that first left its slot different this run, when
    /// the VM knows which term it was: what a host names when an instant
    /// will not settle ([`crate::env::Env::unsettled_report`]).
    unsettled_at: Option<crate::program::TermId>,
    /// The `state var` cell found changed at the end of the run, when that
    /// is what unsettled it. An id to look up, never read through.
    unsettled_cell: Option<crate::heap::CellId>,
    /// Whether `reads` and the flags above describe a *completed* run.
    valid: bool,
    /// A host-side request for a run, cleared when the next run begins.
    forced: bool,
    /// The earliest time, on the clock binding named here, at which an answer
    /// the run in progress got from the clock stops holding
    /// ([`note_deadline`](Self::note_deadline)).
    deadline_in_run: Option<(SymbolId, f64)>,
    /// The same, for the last completed run, with what the clock read when
    /// that run finished: [`run_needed`](Self::run_needed) says
    /// [`RunReason::Deadline`] once the clock binding reaches the deadline,
    /// or goes back before the time the answers were given at.
    deadline: Option<Deadline>,
    /// The clock binding [`Value::Ramp`]s are read from
    /// ([`note_clock`](Self::note_clock)). Kept across runs: a ramp that
    /// outlived its run in a closure's captures is still on this clock.
    clock: Option<SymbolId>,
    /// Whether clock natives hand out ramps this run
    /// ([`crate::policy::RunPolicy::clock`]).
    ramps: bool,
    /// Activity counters for the run in progress, read by the VM around each
    /// native call to classify it for memoized scopes (`crate::memo`): how
    /// many binding reads, host-data reads, output pushes and irreproducible effects natives have reported so far.
    /// Wrapping counters compared before and after a call; never reset.
    binding_reads: u32,
    host_reads: u32,
    emits: u32,
    effects: u32,
    /// While set, every binding read is also appended to `binding_log`: the
    /// effect audit ([`crate::effect_audit`]) turns it on around a native
    /// call to learn which bindings that call reached. One branch per read
    /// when off.
    logging: bool,
    binding_log: Vec<SymbolId>,
    /// The container the latest in-place store left exactly as it found it,
    /// if that store changed nothing (see
    /// [`note_in_place_store`](Self::note_in_place_store)). Compared by
    /// identity only, never looked into.
    in_place_kept: Option<Value>,
}

impl RunDeps {
    /// Record that the run in progress read binding `sym`. One flag test on
    /// the hot path; the symbol is listed once no matter how often it is read.
    #[inline]
    pub fn note_binding_read(&mut self, sym: SymbolId) {
        self.binding_reads = self.binding_reads.wrapping_add(1);
        if self.logging {
            self.binding_log.push(sym);
        }
        let i = sym.0 as usize;
        if i >= self.read_flags.len() {
            self.read_flags.resize(i + 1, false);
        }
        if !self.read_flags[i] {
            self.read_flags[i] = true;
            self.read_list.push(sym);
        }
    }

    /// Record that the run in progress consulted host data the binding table
    /// does not cover. Natives that answer from a host-owned source (`host_data`,
    /// a query cache, an editor buffer) call this so the gate knows the run
    /// depends on something only the host can see change.
    #[inline]
    pub fn note_host_read(&mut self) {
        self.host_read = true;
        self.host_reads = self.host_reads.wrapping_add(1);
    }

    /// Record that a native pushed a value into an output buffer.
    #[inline]
    pub fn note_emit(&mut self) {
        self.emits = self.emits.wrapping_add(1);
    }

    /// Record that a native did something a replay could not reproduce:
    /// printed, advanced a counter, reseeded noise.
    #[inline]
    pub fn note_effect(&mut self) {
        self.effects = self.effects.wrapping_add(1);
    }

    /// The activity counters as a snapshot. Two snapshots around a native
    /// call say what the call did.
    #[inline]
    pub fn activity(&self) -> Activity {
        Activity {
            binding_reads: self.binding_reads,
            host_reads: self.host_reads,
            emits: self.emits,
            effects: self.effects,
        }
    }

    /// Start (or, with `false`, stop and clear) logging every binding read
    /// into [`binding_log`](Self::binding_log).
    #[inline]
    pub fn log_bindings(&mut self, on: bool) {
        self.logging = on;
        self.binding_log.clear();
    }

    /// The bindings read since [`log_bindings`](Self::log_bindings) was
    /// turned on, in read order.
    #[inline]
    pub fn binding_log(&self) -> &[SymbolId] {
        &self.binding_log
    }

    /// The host-data revision now.
    pub fn host_data_now(&self) -> u64 {
        self.host_data_now
    }

    /// Record that a `state` slot changed value during the run in progress.
    #[inline]
    pub fn note_state_unsettled(&mut self) {
        self.state_unsettled = true;
    }

    /// Name the term of the write that unsettled the run. The first one is
    /// kept.
    #[inline]
    pub fn note_unsettled_at(&mut self, term: crate::program::TermId) {
        if self.unsettled_at.is_none() {
            self.unsettled_at = Some(term);
        }
    }

    /// A `state var` cell held different contents at the end of the run
    /// than at its start: the run did not settle.
    pub fn note_cell_unsettled(&mut self, cell: crate::heap::CellId) {
        self.state_unsettled = true;
        self.unsettled_cell = Some(cell);
    }

    /// The `state var` cell that left the last run unsettled, if one did.
    pub fn unsettled_cell(&self) -> Option<crate::heap::CellId> {
        self.unsettled_cell.filter(|_| self.state_unsettled)
    }

    /// The `state` write that first left its slot changed in the last run,
    /// if the run did not settle and the write has a term.
    pub fn unsettled_at(&self) -> Option<crate::program::TermId> {
        self.unsettled_at.filter(|_| self.state_unsettled)
    }

    /// Whether the run still needs to know if an in-place store changes its
    /// container. Once the run is unsettled the answer cannot matter.
    #[inline]
    pub fn wants_in_place_stores(&self) -> bool {
        !self.state_unsettled
    }

    /// Record the outcome of an in-place producer (`set_in_place`, an
    /// in-place `append`, …): `Some(container)` if it stored what was already
    /// there, `None` if it changed the container or did not look.
    ///
    /// An in-place edit of a `state` slot's container reaches the gate as a
    /// `mutated` write of the id the slot already holds, with nothing left to
    /// compare. Without this, every such write counted as a change, so a loop
    /// that re-stores the same elements each frame (`xs[i] = f(i)`) never
    /// settled although the same stores issued straight-line — which copy,
    /// and so compare by content — did. Every in-place producer reports here
    /// and each `state` write consumes the report, so it only ever describes
    /// the producer that fed that write.
    #[inline]
    pub fn note_in_place_store(&mut self, kept: Option<Value>) {
        self.in_place_kept = kept;
    }

    /// Record a write that replaced `old` with `new` in a `state` slot, and
    /// mark the run unsettled if that changed the slot (see
    /// [`state_changed`]). `mutated` means an in-place producer already
    /// edited the slot's object, which counts as a change without comparing
    /// unless that producer reported storing what was already there.
    pub fn note_state_write(
        &mut self,
        old: Option<Value>,
        new: Value,
        mutated: bool,
        heap: &Heap,
        closures: &ClosureTable,
    ) {
        let kept = self.in_place_kept.take() == Some(new);
        if self.state_unsettled {
            return;
        }
        // The slot already held this very container and the store into it
        // changed nothing: no walk needed, whatever its size.
        if mutated && kept && old == Some(new) {
            return;
        }
        if (mutated && !kept) || state_changed(old, new, heap, closures) {
            self.state_unsettled = true;
        }
    }

    /// Whether the run in progress (or, after completion, the last run) has
    /// changed some state slot's value.
    pub fn state_unsettled(&self) -> bool {
        self.state_unsettled
    }

    /// Whether the last run consulted host data outside the binding table.
    pub fn host_read(&self) -> bool {
        self.valid && self.host_read
    }

    /// Whether the last run consumed randomness.
    pub fn rng_consumed(&self) -> bool {
        self.valid && self.rng_consumed
    }

    /// The bindings the last run read, in first-read order.
    pub fn bindings_read(&self) -> impl Iterator<Item = SymbolId> + '_ {
        self.reads.iter().map(|(s, _, _)| *s)
    }

    /// Whether a completed run has recorded its dependencies.
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    /// Ask for a run regardless of what changed (state edited from outside,
    /// the program reloaded, host data replaced).
    pub fn force(&mut self) {
        self.forced = true;
    }

    /// The host's data behind `host_data`-style natives changed. Only matters
    /// if the last run read such data.
    pub fn note_host_data_changed(&mut self) {
        self.host_data_now = self.host_data_now.wrapping_add(1);
    }

    /// The run in progress read a revisioned class (`PHYSICS`, `NET`):
    /// another run is needed once the host reports that class changed.
    /// Classes outside [`InputClasses::REVISIONED`] are ignored.
    #[inline]
    pub fn note_class_read(&mut self, classes: InputClasses) {
        self.class_read |= classes.0 & InputClasses::REVISIONED.0;
        self.host_reads = self.host_reads.wrapping_add(1);
    }

    /// The host's data of the revisioned classes in `classes` changed (a
    /// physics step, a network message applied): bump each one's revision.
    pub fn note_class_changed(&mut self, classes: InputClasses) {
        for (i, (c, _)) in REVISIONED_CLASSES.iter().enumerate() {
            if classes.intersects(*c) {
                self.class_now[i] = self.class_now[i].wrapping_add(1);
            }
        }
    }

    /// A native changed the host's data of the revisioned classes in
    /// `classes` while the run is in progress (a command that moved a body):
    /// bump each one's revision now, so a memoized scope that read the class
    /// earlier in this run (or in an earlier one) is not replayed after the
    /// change, and the run itself counts as not settled when it read one of
    /// them ([`run_needed`](Self::run_needed) answers `HostDataChanged`).
    /// `HOST_DATA` in `classes` does the same for host data in general (an
    /// asset created, so a `mesh_exists`-style read made earlier now answers
    /// differently): [`note_host_data_changed`](Self::note_host_data_changed)
    /// at once, and the run is not settled if it read host data.
    pub fn note_class_changed_in_run(&mut self, classes: InputClasses) {
        for (i, (c, _)) in REVISIONED_CLASSES.iter().enumerate() {
            if classes.intersects(*c) {
                let from = self.class_now[i];
                self.in_call_changes.push((*c, from, from.wrapping_add(1)));
            }
        }
        self.note_class_changed(classes);
        if classes.intersects(InputClasses::HOST_DATA) {
            self.note_host_data_changed();
        }
        self.class_changed_in_run |= classes.0 & (InputClasses::REVISIONED.0 | InputClasses::HOST_DATA.0);
    }

    /// Set the revision of the revisioned classes in `classes` to `revision`
    /// between runs, instead of bumping it: a host whose class has a state it
    /// can fingerprint (the frame's camera, [`InputClasses::CAMERA`]) names
    /// the state, so a run that brings the class back to a state it had
    /// before reads as unchanged. A scope that read the class is valid while
    /// the revision is what it was then, so two states must never share a
    /// revision: use one way or the other for a class, not both.
    pub fn set_class_revision(&mut self, classes: InputClasses, revision: u64) {
        for (i, (c, _)) in REVISIONED_CLASSES.iter().enumerate() {
            if classes.intersects(*c) {
                self.class_now[i] = revision;
            }
        }
    }

    /// [`set_class_revision`](Self::set_class_revision) from a native during
    /// the run (a `camera()` command that moved the camera): as
    /// [`note_class_changed_in_run`](Self::note_class_changed_in_run) when
    /// the revision moves, nothing when it is already `revision`. Whether
    /// any class's revision moved.
    pub fn set_class_revision_in_run(&mut self, classes: InputClasses, revision: u64) -> bool {
        let mut moved = 0;
        for (i, (c, _)) in REVISIONED_CLASSES.iter().enumerate() {
            if classes.intersects(*c) && self.class_now[i] != revision {
                self.in_call_changes.push((*c, self.class_now[i], revision));
                self.class_now[i] = revision;
                moved |= c.0;
            }
        }
        self.class_changed_in_run |= moved;
        moved != 0
    }

    /// How many in-call changes are logged: a mark to take before a native
    /// call, for [`changes_since`](Self::changes_since) after it.
    #[inline]
    pub fn changes_mark(&self) -> usize {
        self.in_call_changes.len()
    }

    /// The revisioned classes changed since `mark`, each with its revision
    /// before and after, in order.
    #[inline]
    pub fn changes_since(&self, mark: usize) -> &[(InputClasses, u64, u64)] {
        self.in_call_changes.get(mark..).unwrap_or(&[])
    }

    /// Forget the changes logged since `mark` (the call that made them has
    /// returned and been recorded).
    #[inline]
    pub fn truncate_changes(&mut self, mark: usize) {
        self.in_call_changes.truncate(mark);
    }

    /// The current revision of one revisioned class (`0` for a class that
    /// is not one).
    #[inline]
    pub fn class_now(&self, class: InputClasses) -> u64 {
        class_slot(class).map_or(0, |i| self.class_now[i])
    }

    /// Start recording a run. Clears the in-progress scratch and marks the
    /// record invalid until [`finish_run`](Self::finish_run).
    pub fn begin_run(&mut self, rng_state: u64) {
        for sym in self.read_list.drain(..) {
            self.read_flags[sym.0 as usize] = false;
        }
        self.host_read = false;
        self.class_read = 0;
        self.class_changed_in_run = 0;
        self.in_call_changes.clear();
        self.state_unsettled = false;
        self.unsettled_at = None;
        self.unsettled_cell = None;
        self.in_place_kept = None;
        self.rng_consumed = false;
        self.rng_at_start = rng_state;
        self.valid = false;
        self.forced = false;
        self.deadline_in_run = None;
    }

    /// A native answered from the clock binding `sym` without making it a
    /// dependency of the run, and its answer holds until that clock reads
    /// `at` (the toast is up until `t`, the caret is on until the next half
    /// second). The run is needed again from then, not on every tick.
    pub fn note_deadline(&mut self, sym: SymbolId, at: f64) {
        match self.deadline_in_run {
            Some((_, t)) if t <= at => {}
            _ => self.deadline_in_run = Some((sym, at)),
        }
    }

    /// The time on its clock binding at which the last completed run's
    /// answers start to go stale, if it asked a clock question: when a host
    /// that waits for events should wake up anyway.
    pub fn next_deadline(&self) -> Option<f64> {
        self.deadline.filter(|d| self.valid && d.at.is_finite()).map(|d| d.at)
    }

    /// Name the clock binding ramps are read from. A native that hands out a
    /// [`Value::Ramp`] calls this (through `PetalCxt::clock_value`).
    #[inline]
    pub fn note_clock(&mut self, sym: SymbolId) {
        self.clock = Some(sym);
    }

    /// The clock binding ramps are on, once a native has handed one out.
    #[inline]
    pub fn clock(&self) -> Option<SymbolId> {
        self.clock
    }

    /// Whether clock natives hand out ramps
    /// ([`crate::policy::RunPolicy::clock`]).
    #[inline]
    pub fn ramps(&self) -> bool {
        self.ramps
    }

    /// Turn ramps on or off for the runs that follow.
    pub fn set_ramps(&mut self, on: bool) {
        self.ramps = on;
    }

    /// Complete the record for a run that ran to completion or stopped on an
    /// error. `bindings`, `revisions` and `heap` are the context the run
    /// executed in; `rng_state` its RNG afterwards.
    pub fn finish_run(
        &mut self,
        bindings: &HashMap<SymbolId, Value>,
        revisions: &HashMap<SymbolId, u64>,
        heap: &Heap,
        rng_state: u64,
    ) {
        // A binding the previous record fingerprinted and nothing has set
        // since keeps that fingerprint: a host that runs every frame must not
        // re-hash a font table it bound once.
        let previous = std::mem::take(&mut self.reads);
        for sym in &self.read_list {
            let revision = revisions.get(sym).copied().unwrap_or(0);
            let kept = previous
                .iter()
                .find(|(s, _, r)| s == sym && *r == revision && revision != 0)
                .map(|(_, fp, _)| *fp);
            let fp = kept.unwrap_or_else(|| fingerprint_binding(bindings.get(sym), heap));
            self.reads.push((*sym, fp, revision));
        }
        self.rng_consumed = rng_state != self.rng_at_start;
        self.host_data_revision = self.host_data_now;
        self.class_revision = self.class_now;
        self.deadline = self.deadline_in_run.take().map(|(sym, at)| Deadline {
            sym,
            asked: clock_seconds(bindings, sym).unwrap_or(f64::NEG_INFINITY),
            at,
        });
        self.valid = true;
    }

    /// Whether a run is needed now, and why. `None` means the last run's
    /// inputs are all unchanged and it reached a fixed point, so running again
    /// would reproduce it.
    pub fn run_needed(
        &self,
        bindings: &HashMap<SymbolId, Value>,
        revisions: &HashMap<SymbolId, u64>,
        heap: &Heap,
    ) -> Option<RunReason> {
        if !self.valid {
            return Some(RunReason::NoRecord);
        }
        if self.forced {
            return Some(RunReason::Forced);
        }
        if self.state_unsettled {
            return Some(RunReason::StateUnsettled);
        }
        if self.rng_consumed {
            return Some(RunReason::RngConsumed);
        }
        // An answer given at `asked` holds from then until `at`. While the
        // clock still reads `asked` the run would reproduce itself, even
        // when the deadline is "the next tick" (`at <= asked`).
        if let Some(d) = self.deadline {
            let now = clock_seconds(bindings, d.sym).unwrap_or(f64::INFINITY);
            if now < d.asked || (now > d.asked && now >= d.at) {
                return Some(RunReason::Deadline);
            }
        }
        if self.host_read
            && (self.host_data_now != self.host_data_revision
                || self.class_changed_in_run & InputClasses::HOST_DATA.0 != 0)
        {
            return Some(RunReason::HostDataChanged);
        }
        // A revisioned class is host data with its own counter. One the run
        // read and also changed (through a native) may have been read
        // before the change.
        if self.class_read & self.class_changed_in_run & InputClasses::REVISIONED.0 != 0 {
            return Some(RunReason::HostDataChanged);
        }
        for (i, (c, _)) in REVISIONED_CLASSES.iter().enumerate() {
            if self.class_read & c.0 != 0 && self.class_now[i] != self.class_revision[i] {
                return Some(RunReason::HostDataChanged);
            }
        }
        for (sym, fp, revision) in &self.reads {
            if *revision != 0 && revisions.get(sym) == Some(revision) {
                continue;
            }
            if fingerprint_binding(bindings.get(sym), heap) != *fp {
                return Some(RunReason::BindingChanged(*sym));
            }
        }
        None
    }
}

/// Fingerprint budget: the number of heap nodes a binding may span before it
/// is treated as unfingerprintable. Host bindings are small (a key list, a
/// palette record); anything larger is deemed changed on every check rather
/// than risk two different values hashing alike after truncation.
const FINGERPRINT_BUDGET: usize = 4096;

/// A fingerprint that never matches a real one, for a value that could not be
/// fingerprinted: it makes every check report "changed", which is the safe
/// answer.
const UNFINGERPRINTABLE: u64 = u64::MAX;

/// Content fingerprint of a bound value, `None`/absent included. Two bindings
/// with equal content — a fresh list of the same key names, the same palette
/// record re-allocated this frame — fingerprint alike, so a host re-binding
/// its inputs every frame does not defeat the gate.
pub fn fingerprint_binding(value: Option<&Value>, heap: &Heap) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut budget = FINGERPRINT_BUDGET;
    match value {
        None => h.write_u8(0xFF),
        Some(v) => {
            if !hash_content(v, heap, &mut h, &mut budget) {
                return UNFINGERPRINTABLE;
            }
        }
    }
    let fp = h.finish();
    if fp == UNFINGERPRINTABLE { fp - 1 } else { fp }
}

/// Content fingerprint of a value, or `None` when it has none (a closure, an
/// overload set, a structure past the budget). A handle
/// fingerprints as its (class, slot, serial) triple, not the object it names. Equal content fingerprints alike;
/// used where a value is about to be edited in place and can no longer be
/// compared against afterwards.
pub fn fingerprint_contents(value: &Value, heap: &Heap) -> Option<u64> {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut budget = FINGERPRINT_BUDGET;
    hash_content(value, heap, &mut h, &mut budget).then(|| h.finish())
}

/// Hash `v` by content. Returns false when the value is not fingerprintable
/// (a closure, an overload set, or a structure past the
/// budget). A handle hashes as its triple: whether the host object behind it
/// changed is host data, reported through `Env::note_host_data_changed`.
fn hash_content(
    v: &Value,
    heap: &Heap,
    h: &mut impl std::hash::Hasher,
    budget: &mut usize,
) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    match v {
        Value::Nil => h.write_u8(0),
        Value::Bool(b) => {
            h.write_u8(1);
            h.write_u8(*b as u8);
        }
        Value::Int(n) => {
            h.write_u8(2);
            h.write_i64(*n);
        }
        Value::Float(f) => {
            h.write_u8(3);
            h.write_u64(f.to_bits());
        }
        Value::Ramp(r) => {
            h.write_u8(20);
            h.write_u64(r.value().to_bits());
            h.write_u32((r.rate() as f32).to_bits());
        }
        Value::String(id) => {
            h.write_u8(4);
            h.write(heap.get_string(*id).as_bytes());
            h.write_u8(0);
        }
        Value::List(id) => {
            h.write_u8(5);
            let elems = heap.get_list(*id);
            h.write_usize(elems.len());
            for e in elems {
                if !hash_content(e, heap, h, budget) {
                    return false;
                }
            }
        }
        Value::Map(id) => {
            h.write_u8(6);
            let map = heap.get_map(*id);
            h.write_usize(map.len());
            for (k, e) in map {
                h.write(k.as_bytes());
                h.write_u8(0);
                if !hash_content(e, heap, h, budget) {
                    return false;
                }
            }
        }
        // In order, like a record: a reordered map prints differently.
        Value::Dict(id) => {
            h.write_u8(17);
            let d = heap.get_dict(*id);
            h.write_usize(d.len());
            for e in d.all_values() {
                if !hash_content(&e, heap, h, budget) {
                    return false;
                }
            }
        }
        Value::EnumVariant { tag, data } => {
            h.write_u8(7);
            h.write(heap.tag_str(*tag).as_bytes());
            h.write_u8(0);
            return hash_content(&Value::List(*data), heap, h, budget);
        }
        Value::F64Array(id) => {
            h.write_u8(8);
            let data = heap.get_f64_array(*id);
            h.write_usize(data.len());
            for f in data {
                h.write_u64(f.to_bits());
            }
        }
        Value::Vec2(id) => {
            h.write_u8(9);
            let (x, y) = heap.get_vec2(*id);
            h.write_u64(x.to_bits());
            h.write_u64(y.to_bits());
        }
        Value::Vec3(id) => {
            h.write_u8(16);
            for f in heap.get_vec3(*id) {
                h.write_u64(f.to_bits());
            }
        }
        Value::Symbol(s) => {
            h.write_u8(11);
            h.write_u32(s.0);
        }
        Value::Element(id) => {
            h.write_u8(12);
            h.write(heap.get_string(heap.get_element_tag(*id)).as_bytes());
            h.write_u8(0);
            if !hash_content(&Value::Map(heap.get_element_props(*id)), heap, h, budget) {
                return false;
            }
            return hash_content(
                &Value::List(heap.get_element_children(*id)),
                heap,
                h,
                budget,
            );
        }
        Value::Handle(hv) => {
            h.write_u8(13);
            h.write_u32(hv.class.0.into());
            h.write_usize(hv.slot as usize);
            h.write_u64(hv.serial as u64);
        }
        Value::NativeFunction(id) => {
            h.write_u8(14);
            h.write_u32(id.0);
        }
        // A cell's identity is what a script reads through; its contents are
        // runtime state, not host input, so hash the contents.
        Value::Cell(id) => {
            h.write_u8(15);
            return hash_content(&heap.cell_read(*id), heap, h, budget);
        }
        // Closures and overload sets have no content identity a host
        // could re-create equal; treat them as always changed.
        Value::Closure(_) | Value::OverloadSet(_) => return false,
    }
    true
}

/// Node budget for one state-write comparison. Small records and short lists
/// compare in full; a large collection is deemed changed.
const STATE_COMPARE_BUDGET: usize = 256;

/// Whether a `state` slot (or a `state var` cell) that held `old` — `None` for
/// a slot being created — is changed by now holding `new`. Compares by content
/// ([`crate::memo::content_equal`]) and gives up past a small node budget:
/// "changed" is always the safe answer here, it only costs one more run.
pub fn state_changed(old: Option<Value>, new: Value, heap: &Heap, closures: &ClosureTable) -> bool {
    match old {
        None => true,
        Some(old) => !content_equal(&old, &new, heap, closures, STATE_COMPARE_BUDGET),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bindings(entries: &[(u32, Value)]) -> HashMap<SymbolId, Value> {
        entries.iter().map(|(s, v)| (SymbolId(*s), *v)).collect()
    }

    #[test]
    fn host_data_changed_during_a_run_that_read_it_leaves_the_run_unsettled() {
        let heap = Heap::new();
        let none: HashMap<SymbolId, Value> = HashMap::new();
        let revs: HashMap<SymbolId, u64> = HashMap::new();
        let mut deps = RunDeps::default();
        deps.begin_run(0);
        deps.note_host_read();
        let before = deps.host_data_now();
        deps.note_class_changed_in_run(InputClasses::HOST_DATA);
        assert_eq!(deps.host_data_now(), before.wrapping_add(1));
        deps.finish_run(&none, &revs, &heap, 0);
        assert_eq!(deps.run_needed(&none, &revs, &heap), Some(RunReason::HostDataChanged));
        // Read with nothing changed: settled. Changed but not read: settled.
        deps.begin_run(0);
        deps.note_host_read();
        deps.finish_run(&none, &revs, &heap, 0);
        assert_eq!(deps.run_needed(&none, &revs, &heap), None);
        deps.begin_run(0);
        deps.note_class_changed_in_run(InputClasses::HOST_DATA);
        deps.finish_run(&none, &revs, &heap, 0);
        assert_eq!(deps.run_needed(&none, &revs, &heap), None);
    }

    #[test]
    fn a_class_changed_during_a_run_that_read_it_leaves_the_run_unsettled() {
        let heap = Heap::new();
        let none: HashMap<SymbolId, Value> = HashMap::new();
        let revs: HashMap<SymbolId, u64> = HashMap::new();
        let mut deps = RunDeps::default();
        // Read, then changed by a native in the same run: not a fixed point.
        deps.begin_run(0);
        deps.note_class_read(InputClasses::PHYSICS);
        let before = deps.class_now(InputClasses::PHYSICS);
        deps.note_class_changed_in_run(InputClasses::PHYSICS);
        assert_eq!(deps.class_now(InputClasses::PHYSICS), before.wrapping_add(1));
        deps.finish_run(&none, &revs, &heap, 0);
        assert_eq!(deps.run_needed(&none, &revs, &heap), Some(RunReason::HostDataChanged));
        // The next run reads it and changes nothing: settled.
        deps.begin_run(0);
        deps.note_class_read(InputClasses::PHYSICS);
        deps.finish_run(&none, &revs, &heap, 0);
        assert_eq!(deps.run_needed(&none, &revs, &heap), None);
        // Changing a class the run did not read leaves it settled too.
        deps.begin_run(0);
        deps.note_class_read(InputClasses::PHYSICS);
        deps.note_class_changed_in_run(InputClasses::NET);
        deps.finish_run(&none, &revs, &heap, 0);
        assert_eq!(deps.run_needed(&none, &revs, &heap), None);
    }

    #[test]
    fn fresh_record_always_needs_a_run() {
        let heap = Heap::new();
        let deps = RunDeps::default();
        assert_eq!(
            deps.run_needed(&HashMap::new(), &HashMap::new(), &heap),
            Some(RunReason::NoRecord)
        );
    }

    #[test]
    fn a_binding_at_the_same_revision_is_not_fingerprinted_again() {
        let mut heap = Heap::new();
        let sym = SymbolId(1);
        let revs: HashMap<SymbolId, u64> = [(sym, 4)].into_iter().collect();
        let first = bindings(&[(1, Value::List(heap.alloc_list(vec![Value::Int(1)])))]);
        let mut deps = RunDeps::default();
        deps.begin_run(0);
        deps.note_binding_read(sym);
        deps.finish_run(&first, &revs, &heap, 0);
        // Different content under the same revision cannot happen through
        // `set_binding`; here it shows the revision alone answered.
        let other = bindings(&[(1, Value::List(heap.alloc_list(vec![Value::Int(2)])))]);
        assert_eq!(deps.run_needed(&other, &revs, &heap), None);
        deps.begin_run(0);
        deps.note_binding_read(sym);
        deps.finish_run(&other, &revs, &heap, 0);
        assert_eq!(deps.run_needed(&first, &revs, &heap), None);
        // A new revision is compared by content again: equal content is
        // still unchanged, different content is not.
        let moved: HashMap<SymbolId, u64> = [(sym, 5)].into_iter().collect();
        assert_eq!(deps.run_needed(&first, &moved, &heap), None);
        assert_eq!(
            deps.run_needed(&other, &moved, &heap),
            Some(RunReason::BindingChanged(sym))
        );
    }

    #[test]
    fn unchanged_read_bindings_need_no_run() {
        let mut heap = Heap::new();
        let b = bindings(&[(1, Value::Int(5)), (2, Value::Int(9))]);
        let mut deps = RunDeps::default();
        deps.begin_run(7);
        deps.note_binding_read(SymbolId(1));
        deps.finish_run(&b, &HashMap::new(), &heap, 7);
        assert_eq!(deps.run_needed(&b, &HashMap::new(), &heap), None);

        // An unread binding may change freely.
        let b2 = bindings(&[(1, Value::Int(5)), (2, Value::Int(10))]);
        assert_eq!(deps.run_needed(&b2, &HashMap::new(), &heap), None);

        // A read one may not.
        let b3 = bindings(&[(1, Value::Int(6)), (2, Value::Int(9))]);
        assert_eq!(
            deps.run_needed(&b3, &HashMap::new(), &heap),
            Some(RunReason::BindingChanged(SymbolId(1)))
        );
    }

    #[test]
    fn a_deadline_is_needed_once_its_clock_reaches_it() {
        let heap = Heap::new();
        let clock = SymbolId(9);
        let mut deps = RunDeps::default();
        deps.begin_run(0);
        deps.note_deadline(clock, 2.0);
        deps.note_deadline(clock, 1.5);
        deps.note_deadline(clock, 3.0);
        deps.finish_run(&HashMap::new(), &HashMap::new(), &heap, 0);
        assert_eq!(deps.next_deadline(), Some(1.5), "the earliest one");
        let at = |t: f64| bindings(&[(9, Value::Float(t))]);
        assert_eq!(deps.run_needed(&at(1.0), &HashMap::new(), &heap), None);
        assert_eq!(deps.run_needed(&at(1.5), &HashMap::new(), &heap), Some(RunReason::Deadline));
        // A run that asks nothing of the clock clears it.
        deps.begin_run(0);
        deps.finish_run(&at(1.5), &HashMap::new(), &heap, 0);
        assert_eq!(deps.next_deadline(), None);
        assert_eq!(deps.run_needed(&at(99.0), &HashMap::new(), &heap), None);
    }

    #[test]
    fn equal_content_in_a_fresh_allocation_fingerprints_alike() {
        let mut heap = Heap::new();
        let s1 = heap.alloc_string("a".into());
        let l1 = heap.alloc_list(vec![Value::String(s1), Value::Int(1)]);
        let b1 = bindings(&[(1, Value::List(l1))]);
        let mut deps = RunDeps::default();
        deps.begin_run(0);
        deps.note_binding_read(SymbolId(1));
        deps.finish_run(&b1, &HashMap::new(), &heap, 0);

        let s2 = heap.alloc_string("a".into());
        let l2 = heap.alloc_list(vec![Value::String(s2), Value::Int(1)]);
        let b2 = bindings(&[(1, Value::List(l2))]);
        assert_eq!(deps.run_needed(&b2, &HashMap::new(), &heap), None);

        let l3 = heap.alloc_list(vec![Value::String(s2), Value::Int(2)]);
        let b3 = bindings(&[(1, Value::List(l3))]);
        assert!(deps.run_needed(&b3, &HashMap::new(), &heap).is_some());
    }

    #[test]
    fn a_read_of_an_absent_binding_notices_it_appearing() {
        let mut heap = Heap::new();
        let mut deps = RunDeps::default();
        deps.begin_run(0);
        deps.note_binding_read(SymbolId(3));
        deps.finish_run(&HashMap::new(), &HashMap::new(), &heap, 0);
        assert_eq!(deps.run_needed(&HashMap::new(), &HashMap::new(), &heap), None);
        let b = bindings(&[(3, Value::Nil)]);
        assert_eq!(
            deps.run_needed(&b, &HashMap::new(), &heap),
            Some(RunReason::BindingChanged(SymbolId(3)))
        );
    }

    #[test]
    fn the_other_flags_each_force_a_run() {
        let heap = Heap::new();
        let b = HashMap::new();

        let mut deps = RunDeps::default();
        deps.begin_run(1);
        deps.finish_run(&b, &HashMap::new(), &heap, 2);
        assert_eq!(deps.run_needed(&b, &HashMap::new(), &heap), Some(RunReason::RngConsumed));

        let mut deps = RunDeps::default();
        deps.begin_run(1);
        deps.note_state_unsettled();
        deps.finish_run(&b, &HashMap::new(), &heap, 1);
        assert_eq!(
            deps.run_needed(&b, &HashMap::new(), &heap),
            Some(RunReason::StateUnsettled)
        );

        let mut deps = RunDeps::default();
        deps.begin_run(1);
        deps.finish_run(&b, &HashMap::new(), &heap, 1);
        deps.force();
        assert_eq!(deps.run_needed(&b, &HashMap::new(), &heap), Some(RunReason::Forced));
        deps.begin_run(1);
        deps.finish_run(&b, &HashMap::new(), &heap, 1);
        assert_eq!(deps.run_needed(&b, &HashMap::new(), &heap), None);
    }

    #[test]
    fn host_data_changes_matter_only_to_a_run_that_read_them() {
        let heap = Heap::new();
        let b = HashMap::new();
        let mut deps = RunDeps::default();
        deps.begin_run(0);
        deps.finish_run(&b, &HashMap::new(), &heap, 0);
        deps.note_host_data_changed();
        assert_eq!(
            deps.run_needed(&b, &HashMap::new(), &heap),
            None,
            "did not read host data"
        );

        deps.begin_run(0);
        deps.note_host_read();
        deps.finish_run(&b, &HashMap::new(), &heap, 0);
        assert_eq!(deps.run_needed(&b, &HashMap::new(), &heap), None);
        deps.note_host_data_changed();
        assert_eq!(
            deps.run_needed(&b, &HashMap::new(), &heap),
            Some(RunReason::HostDataChanged)
        );
    }
}
