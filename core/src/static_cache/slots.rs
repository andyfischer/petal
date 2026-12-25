//! The table: the static values one stack holds, and how a value is compared
//! with the one a slot already has.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use crate::backend::bytecode::isa::Reg;
use crate::heap::Heap;
use crate::program::TermId;
use crate::value::Value;

use super::StaticLayout;

// `std::time::Instant::now()` panics on `wasm32-unknown-unknown`, which has
// no clock, and `begin_build` reads the clock on every static build — so the
// clock is read through `wall_now`, which is `None` there. No instant reads
// as never: a live-edit tick never continues a drag, so nothing is deferred,
// and a build is never timed (`build_ns` stays 0, which already means "not
// timed").
use crate::env::spec_run::wall_now;

/// Nanoseconds since `since`, or 0 where there is no clock.
fn build_nanos(since: Option<Instant>) -> u64 {
    since.map_or(0, |t| t.elapsed().as_nanos().min(u64::MAX as u128) as u64)
}

// ---------------------------------------------------------------------------
// The table: what one stack holds
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Slot {
    Empty,
    Filled(Value),
    /// The value could not be kept; the run executes on every run.
    Rejected,
}

/// Counters of one stack's table, cumulative since the stack was created.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StaticStats {
    /// Runs jumped over.
    pub skips: u64,
    /// Instructions those skips did not execute.
    pub skipped_instructions: u64,
    /// Slots filled.
    pub stored: u64,
    /// Slots whose value could not be kept.
    pub rejected: u64,
    /// Times the table was emptied: a reload, a re-lowering, a patched
    /// literal.
    pub clears: u64,
    /// Slots a reload filled again with the value they held.
    pub carried: u64,
    /// Rebuilt values that turned out identical to the one the slot held
    /// before the reload, which was kept instead.
    pub reused: u64,
    /// Observations recorded again for skipped segments (see the module
    /// docs, "Observations").
    pub replayed: u64,
    /// Segments executed with every value kept, only to write down what
    /// they observe: once each after a reload that recompiled.
    pub relogged: u64,
}

/// How a slow rebuild is put off while a value is being dragged (see
/// [`Env::set_static_debounce`](crate::env::Env::set_static_debounce)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaticDebounce {
    /// A slot whose last build took at least this long is not rebuilt on
    /// every tick of a drag.
    pub threshold: Duration,
    /// Two `set_config_value` calls closer together than this are one drag;
    /// a frame that starts this long after the last one rebuilds what the
    /// drag put off.
    pub quiet: Duration,
}

impl Default for StaticDebounce {
    fn default() -> Self {
        StaticDebounce {
            threshold: Duration::from_millis(4),
            quiet: Duration::from_millis(150),
        }
    }
}

/// What a reload puts in one slot of the table it leaves (see the module
/// docs, "Following the diff").
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seed {
    /// Nothing: the slot is new, or held nothing.
    Empty,
    /// The value it held, which the edit cannot have changed.
    Kept(Value),
    /// Empty, but this is what it held: a rebuilt value identical to it is
    /// dropped in its favour.
    Rebuild(Value),
    /// The value it held, which the edit did change; rebuilt when the drag
    /// that changed it pauses.
    Deferred(Value),
}

/// The static values one stack holds: a dense vector of slots indexed by the
/// lowering's [`StaticLayout`], and per run (a segment or a group) the number
/// of slots it feeds that are not filled yet (a `StaticSkip` is a test of
/// that against zero).
#[derive(Debug, Clone, Default)]
pub struct StaticSlots {
    /// (layout id, constant-table revision) the contents belong to.
    stamp: Option<(u64, u64)>,
    slots: Vec<Slot>,
    pending: Vec<u32>,
    rejected: Vec<(u32, &'static str)>,
    /// How many of `rejected` a host has been told about
    /// ([`take_unreported`](Self::take_unreported)).
    reported: usize,
    /// Per slot, the value it held before the reload that emptied it. Empty
    /// when no slot has one.
    prior: Vec<Option<Value>>,
    /// Slots that hold a value an edit changed, waiting for the drag to
    /// pause; and when the last tick of the drag was.
    deferred: Vec<u32>,
    /// Slots rebuilt while others were deferred: they may have been built
    /// from a deferred slot's old value, and are rebuilt again with it.
    redo: Vec<u32>,
    last_live_edit: Option<Instant>,
    /// Per run, how long its last execution took, in nanoseconds; 0 when it
    /// has not been timed, and for a group. Kept across a reload that leaves
    /// the lowering in place.
    build_ns: Vec<u64>,
    building: Option<(u32, Option<Instant>)>,
    /// The lowering preserves observations ([`StaticLayout::observes`]).
    pub(crate) observes: bool,
    /// Per run, what was observed while the segment last executed: the last
    /// value of each term. `None` for a segment that has not completed since
    /// the table was made, and for a group. Empty when `observes` is off.
    logs: Vec<Option<ObservationLog>>,
    /// What the segment in progress has observed so far.
    log: Vec<(TermId, Value)>,
    /// Check the values built inside function bodies instead of trusting
    /// them (see [`set_check`](Self::set_check)).
    check: bool,
    /// Print each mismatch on stderr as it is found: the check was asked
    /// for by the process environment (`PETAL_STATIC_CHECK=1`), so nobody
    /// reads [`mismatches`](Self::mismatches).
    announce_check: bool,
    /// Slots whose code built a value that is not the one kept, under
    /// `check`: each once.
    mismatches: Vec<u32>,
    pub stats: StaticStats,
    /// The record template sites of the lowering (`crate::record_template`).
    pub templates: crate::record_template::TemplateSites,
}

/// What one segment observed: the last value of each named term bound while
/// it executed, in the order of those last bindings.
pub type ObservationLog = Arc<[(TermId, Value)]>;

impl StaticSlots {
    /// Make the table the one for `layout` at constant revision `revision`:
    /// a no-op when it already is, an empty table otherwise. Called on every
    /// dispatch into the VM, so the common case is two comparisons.
    #[inline]
    pub(crate) fn sync(&mut self, layout: &StaticLayout, revision: u64) {
        if self.stamp == Some((layout.id, revision)) {
            return;
        }
        self.reset(layout, revision);
    }

    #[cold]
    fn reset(&mut self, layout: &StaticLayout, revision: u64) {
        if self.slots.iter().any(|s| matches!(s, Slot::Filled(_))) {
            self.stats.clears += 1;
        }
        self.stamp = Some((layout.id, revision));
        self.slots.clear();
        self.slots.resize(layout.slots.len(), Slot::Empty);
        self.templates.reset(layout.template_sites as usize);
        self.pending.clear();
        self.pending.extend(layout.runs.iter().map(|r| r.feeds.len() as u32));
        self.rejected.clear();
        self.reported = 0;
        self.prior.clear();
        self.deferred.clear();
        self.redo.clear();
        self.building = None;
        self.build_ns.clear();
        self.build_ns.resize(layout.runs.len(), 0);
        // Where observations are preserved a segment is not built until its
        // log is written: one more thing pending for it, and for its group.
        self.observes = layout.observes;
        self.logs.clear();
        self.log.clear();
        if self.observes {
            self.logs.resize(layout.runs.len(), None);
            for (i, run) in layout.runs.iter().enumerate() {
                if run.is_group() {
                    continue;
                }
                self.pending[i] += 1;
                if let Some(g) = run.group {
                    self.pending[g as usize] += 1;
                }
            }
        }
    }

    /// Check every value built inside a function body instead of trusting
    /// it: its skip is never taken, so the code runs on every call, and its
    /// store compares what it built with what the slot holds. A difference
    /// is a value that was not invariant; see
    /// [`mismatches`](Self::mismatches). A program runs the same with this
    /// on as with the cache off, at the cost of the cache.
    pub fn set_check(&mut self, on: bool) {
        self.check = on;
    }

    #[inline]
    pub(crate) fn checking(&self) -> bool {
        self.check
    }

    /// The slots found, under [`set_check`](Self::set_check), to have been
    /// built with a value that is not the one they hold. Not cleared by a
    /// reload.
    pub fn mismatches(&self) -> &[u32] {
        &self.mismatches
    }

    /// Print each mismatch on stderr as it is found: how a whole test suite
    /// (or a host's game) is run under the check without touching a test.
    /// A value that was built different is a `static check failure:` line.
    /// One that differs only in having been frozen is a `static check
    /// note:` line: a program that freezes what a function returned does
    /// that to a correct cache, and a host that greps for failures must not
    /// find it.
    pub(crate) fn set_check_announced(&mut self, on: bool) {
        self.announce_check = on;
    }

    /// Record that the value `slot` keeps is not [`identical`] to the one
    /// just built. `only_frozen`: they are [`identical_but_for_frozen`].
    pub(crate) fn note_mismatch(&mut self, layout: &StaticLayout, slot: u32, only_frozen: bool) {
        if self.mismatches.contains(&slot) {
            return;
        }
        self.mismatches.push(slot);
        if self.announce_check {
            match (layout.slots.get(slot as usize), only_frozen) {
                (Some(info), false) => eprintln!("static check failure: {}", info.mismatch_message()),
                (Some(info), true) => eprintln!("static check note: {}", info.frozen_message()),
                (None, _) => eprintln!("static check failure: slot {slot}"),
            }
        }
    }

    /// Empty every slot of `slots`, which hold values built inside function
    /// bodies: the next call that reaches each one's code builds it again.
    pub(crate) fn empty_function_slots(&mut self, layout: &StaticLayout) {
        for s in layout.root_slots..self.slots.len() {
            if matches!(self.slots[s], Slot::Filled(_)) {
                self.slots[s] = Slot::Empty;
                for &run in layout.feeders(s as u32) {
                    if let Some(p) = self.pending.get_mut(run as usize) {
                        *p += 1;
                    }
                }
            }
        }
    }

    /// Drop every value. The next run rebuilds them.
    pub fn clear(&mut self) {
        if self.slots.iter().any(|s| matches!(s, Slot::Filled(_))) {
            self.stats.clears += 1;
        }
        self.stamp = None;
        self.slots.clear();
        self.templates.clear();
        self.pending.clear();
        self.rejected.clear();
        self.reported = 0;
        self.prior.clear();
        self.deferred.clear();
        self.redo.clear();
        self.building = None;
        self.observes = false;
        self.logs.clear();
        self.log.clear();
        // `build_ns` stays: `install` asks for it when the same lowering is
        // filled again, and `reset` drops it for any other.
    }

    /// The lowering the table was last filled under, and the constant
    /// revision; `None` after a [`clear`](Self::clear).
    pub fn stamp(&self) -> Option<(u64, u64)> {
        self.stamp
    }

    /// Make the table the one for `layout` at `revision`, holding what
    /// `seeds` says slot by slot: what a reload that follows the diff leaves
    /// (see the module docs). `timings` are the per-run build times of the
    /// table this one replaces, kept when it was for the same lowering.
    /// `logs` are that table's observation logs, likewise, with for each
    /// run whether what it observed still holds.
    pub(crate) fn install(
        &mut self,
        layout: &StaticLayout,
        revision: u64,
        seeds: &[Seed],
        timings: Option<Vec<u64>>,
        logs: Option<(Vec<Option<ObservationLog>>, &[bool])>,
    ) {
        let last_live_edit = self.last_live_edit;
        self.reset(layout, revision);
        self.last_live_edit = last_live_edit;
        if let Some(t) = timings.filter(|t| t.len() == layout.runs.len()) {
            self.build_ns = t;
        }
        if let Some((logs, holds)) = logs.filter(|(l, _)| self.observes && l.len() == layout.runs.len()) {
            for (i, log) in logs.into_iter().enumerate() {
                if let (Some(&true), Some(log)) = (holds.get(i), log) {
                    self.set_log(layout, i as u32, log);
                }
            }
        }
        for (i, seed) in seeds.iter().enumerate().take(self.slots.len()) {
            match *seed {
                Seed::Empty => {}
                Seed::Kept(v) | Seed::Deferred(v) => {
                    self.slots[i] = Slot::Filled(v);
                    self.stats.carried += 1;
                    for &run in layout.feeders(i as u32) {
                        if let Some(p) = self.pending.get_mut(run as usize) {
                            *p = p.saturating_sub(1);
                        }
                    }
                    if matches!(seed, Seed::Deferred(_)) {
                        self.deferred.push(i as u32);
                    }
                }
                Seed::Rebuild(v) => {
                    if self.prior.is_empty() {
                        self.prior.resize(self.slots.len(), None);
                    }
                    self.prior[i] = Some(v);
                }
            }
        }
    }

    /// The per-run observation logs, for the table that replaces this one.
    pub(crate) fn logs(&self) -> Vec<Option<ObservationLog>> {
        self.logs.clone()
    }

    /// Whether segments keep a log of what they observe.
    #[inline]
    pub(crate) fn observes(&self) -> bool {
        self.observes
    }

    /// A named term was bound to `value`. Written down while a segment is
    /// executing, for the skips that will stand in for it.
    #[inline]
    pub(crate) fn note_observation(&mut self, term: TermId, value: Value) {
        if self.observes && self.building.is_some() {
            self.log.push((term, value));
        }
    }

    /// What `run` observed the last time it executed to its store.
    #[inline]
    pub(crate) fn log_of(&self, run: u32) -> Option<&ObservationLog> {
        self.logs.get(run as usize)?.as_ref()
    }

    /// Whether the segment `run` has its values but not its log: it was
    /// kept through a reload that recompiled.
    pub(crate) fn lacks_log(&self, run: u32) -> bool {
        self.observes && matches!(self.logs.get(run as usize), Some(None))
    }

    /// Whether every slot of a `StaticStore` holds a value.
    pub(crate) fn all_filled(&self, slots: &[(u32, Reg)]) -> bool {
        slots.iter().all(|(s, _)| matches!(self.slots.get(*s as usize), Some(Slot::Filled(_))))
    }

    /// In the log of the segment in progress, make every entry that names
    /// `from` name `to`: the store put `to` in the register in place of the
    /// value the segment built. A heap value is the same object wherever it
    /// is named; a number is only the slot's own where one of `origins`
    /// (the terms that write the slot's register) bound it.
    pub(crate) fn rename_logged(&mut self, from: Value, to: Value, origins: &[TermId]) {
        let scalar =
            matches!(from, Value::Nil | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Symbol(_));
        for (term, value) in &mut self.log {
            if *value == from && (!scalar || origins.contains(term)) {
                *value = to;
            }
        }
    }

    /// The segment `run` reached its store and its values are kept: keep
    /// what it observed, the last value of each term.
    pub(crate) fn keep_log(&mut self, layout: &StaticLayout, run: u32) {
        if !self.observes {
            return;
        }
        let mut seen: HashSet<TermId> = HashSet::with_capacity(self.log.len());
        let mut last: Vec<(TermId, Value)> =
            self.log.drain(..).rev().filter(|(t, _)| seen.insert(*t)).collect();
        last.reverse();
        self.set_log(layout, run, last.into());
    }

    fn set_log(&mut self, layout: &StaticLayout, run: u32, log: ObservationLog) {
        let Some(entry) = self.logs.get_mut(run as usize) else { return };
        if entry.replace(log).is_some() {
            return;
        }
        let group = layout.runs.get(run as usize).and_then(|r| r.group);
        for r in [Some(run), group].into_iter().flatten() {
            if let Some(p) = self.pending.get_mut(r as usize) {
                *p = p.saturating_sub(1);
            }
        }
    }

    /// The segment in progress is not kept: neither is what it observed.
    pub(crate) fn drop_log(&mut self) {
        self.log.clear();
    }

    /// The per-run build times, for the table that replaces this one.
    pub(crate) fn timings(&self) -> Vec<u64> {
        self.build_ns.clone()
    }

    /// How long the segment that builds `slot` took the last time it ran,
    /// with everything only it reads. (A group is never timed.)
    pub fn build_time(&self, layout: &StaticLayout, slot: u32) -> Duration {
        let ns: u64 = layout
            .feeders(slot)
            .iter()
            .map(|r| self.build_ns.get(*r as usize).copied().unwrap_or(0))
            .sum();
        Duration::from_nanos(ns)
    }

    /// The value `slot` held before the reload that emptied it, if a rebuilt
    /// value should be compared with it.
    #[inline]
    pub(crate) fn prior(&self, slot: u32) -> Option<Value> {
        self.prior.get(slot as usize).copied().flatten()
    }

    /// Whether any slot is waiting for a value to compare with.
    #[inline]
    pub(crate) fn has_prior(&self) -> bool {
        !self.prior.is_empty()
    }

    /// The slots holding a value an edit changed, not rebuilt yet.
    pub fn deferred(&self) -> &[u32] {
        &self.deferred
    }

    /// The slots that were rebuilt while others were deferred (see
    /// [`set_redo`](Self::set_redo)).
    pub fn redo(&self) -> &[u32] {
        &self.redo
    }

    /// Name the slots that the edit which deferred some rebuilds also
    /// reached and that are being rebuilt now. One of them may read a
    /// deferred slot, and would then be built from its old value, so
    /// [`flush_deferred`](Self::flush_deferred) rebuilds them again.
    pub(crate) fn set_redo(&mut self, slots: Vec<u32>) {
        self.redo = if self.deferred.is_empty() { Vec::new() } else { slots };
    }

    /// A tick of a drag happened now. Returns whether it continues one: the
    /// tick before it was less than `quiet` ago.
    pub(crate) fn note_live_edit(&mut self, quiet: Duration) -> bool {
        let now = wall_now();
        let continues = matches!((now, self.last_live_edit), (Some(now), Some(t)) if now.duration_since(t) < quiet);
        self.last_live_edit = now;
        continues
    }

    /// Whether the drag that deferred some rebuilds has paused for `quiet`.
    pub(crate) fn drag_paused(&self, quiet: Duration) -> bool {
        !self.deferred.is_empty() && self.last_live_edit.is_none_or(|t| t.elapsed() >= quiet)
    }

    /// Empty every deferred slot, remembering its value for the comparison:
    /// the next run rebuilds them. Returns how many there were.
    pub(crate) fn flush_deferred(&mut self, layout: &StaticLayout) -> usize {
        let slots = std::mem::take(&mut self.deferred);
        let redo = std::mem::take(&mut self.redo);
        for &s in slots.iter().chain(&redo) {
            let Some(entry) = self.slots.get_mut(s as usize) else { continue };
            let Slot::Filled(v) = *entry else { continue };
            *entry = Slot::Empty;
            if self.prior.is_empty() {
                self.prior.resize(self.slots.len(), None);
            }
            self.prior[s as usize] = Some(v);
            for &run in layout.feeders(s) {
                if let Some(p) = self.pending.get_mut(run as usize) {
                    *p += 1;
                }
            }
        }
        // A value built inside a function since the drag began may have
        // been built from one of those.
        if !slots.is_empty() {
            self.empty_function_slots(layout);
        }
        slots.len()
    }

    /// A run is about to execute (its `StaticSkip` fell through).
    #[inline]
    pub(crate) fn begin_build(&mut self, run: u32) {
        self.building = Some((run, wall_now()));
        // A segment that raised left its half-written log behind.
        self.log.clear();
    }

    /// The run in progress reached its `StaticStore`: which one it was.
    #[inline]
    pub(crate) fn end_build(&mut self) -> Option<u32> {
        let (run, since) = self.building.take()?;
        if let Some(ns) = self.build_ns.get_mut(run as usize) {
            *ns = build_nanos(since);
        }
        Some(run)
    }

    /// How many slots the table has, and how many hold a value.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn filled(&self) -> usize {
        self.slots.iter().filter(|s| matches!(s, Slot::Filled(_))).count()
    }

    /// The value in `slot`, if it holds one.
    pub fn get(&self, slot: u32) -> Option<Value> {
        match self.slots.get(slot as usize) {
            Some(Slot::Filled(v)) => Some(*v),
            _ => None,
        }
    }

    /// The slots whose value could not be kept, with what it held.
    pub fn rejected(&self) -> &[(u32, &'static str)] {
        &self.rejected
    }

    /// The rejections since the last call: each is handed out once per
    /// life of the table, so a host that prints them prints each once per
    /// load and once more after each reload that leaves it standing.
    pub fn take_unreported(&mut self) -> &[(u32, &'static str)] {
        let from = std::mem::replace(&mut self.reported, self.rejected.len());
        &self.rejected[from.min(self.rejected.len())..]
    }

    /// Whether `slot` was given up on (see [`rejected`](Self::rejected)).
    pub fn is_rejected(&self, slot: u32) -> bool {
        matches!(self.slots.get(slot as usize), Some(Slot::Rejected))
    }

    /// Whether every slot `run` feeds is filled.
    #[inline]
    pub(crate) fn ready(&self, run: u32) -> bool {
        self.pending.get(run as usize) == Some(&0)
    }

    /// Whether a `StaticStore` over `slots` has anything to do: none of them
    /// was rejected, and not all of them are filled already.
    pub(crate) fn wants(&self, slots: &[(u32, Reg)]) -> bool {
        let mut any_empty = false;
        for (s, _) in slots {
            match self.slots.get(*s as usize) {
                Some(Slot::Empty) => any_empty = true,
                Some(Slot::Filled(_)) => {}
                Some(Slot::Rejected) | None => return false,
            }
        }
        any_empty
    }

    /// Fill `slot`. A slot that already holds a value keeps it: the segment
    /// was executed again only because another slot of its store is empty,
    /// and what it computed is the same value.
    pub(crate) fn fill(&mut self, layout: &StaticLayout, slot: u32, value: Value) {
        let Some(entry) = self.slots.get_mut(slot as usize) else { return };
        if !matches!(entry, Slot::Empty) {
            return;
        }
        *entry = Slot::Filled(value);
        self.stats.stored += 1;
        if let Some(p) = self.prior.get_mut(slot as usize) {
            *p = None;
        }
        for &run in layout.feeders.get(slot as usize).map(|v| &v[..]).unwrap_or(&[]) {
            if let Some(p) = self.pending.get_mut(run as usize) {
                *p = p.saturating_sub(1);
            }
        }
    }

    /// Give up on every slot of one `StaticStore`: `slot` held `what`.
    pub(crate) fn reject(&mut self, slots: &[(u32, Reg)], slot: u32, what: &'static str) {
        for (s, _) in slots {
            if let Some(entry) = self.slots.get_mut(*s as usize)
                && matches!(entry, Slot::Empty)
            {
                *entry = Slot::Rejected;
                self.stats.rejected += 1;
            }
        }
        self.rejected.push((slot, what));
    }

    /// Every kept value, for the collector.
    pub fn gc_roots(&self, mut mark: impl FnMut(Value)) {
        for s in &self.slots {
            if let Slot::Filled(v) = s {
                mark(*v);
            }
        }
        for v in self.prior.iter().flatten() {
            mark(*v);
        }
        // What a skip records again, and what the segment in progress has
        // observed: a value bound inside a function the segment called is
        // held by nothing else.
        for log in self.logs.iter().flatten() {
            for (_, v) in log.iter() {
                mark(*v);
            }
        }
        for (_, v) in &self.log {
            mark(*v);
        }
        // A template site compares the records it builds with these.
        self.templates.gc_roots(&mut mark);
    }
}

/// Whether two values are the same value to everything a program can ask:
/// the same kinds, numbers bit for bit (so `1` is not `1.0` and `0.0` is
/// not `-0.0`), strings by content, lists in order, records with the same
/// class and the same keys in the same order, and the same answer to
/// `frozen`. Stricter than `==`. Anything a kept value cannot hold (a
/// function, a cell, a handle) is never identical to anything.
pub fn identical(a: Value, b: Value, heap: &Heap) -> bool {
    same(a, b, heap, false, true)
}

/// [`identical`] but for the answer to `frozen`: the same contents, one of
/// them (or a part of one) frozen where the other is not. What a kept value
/// and the same value built again are when the program froze something that
/// holds the kept one: `freeze` is about the heap object, so it reaches the
/// one object every call returns. The cache did nothing wrong there.
pub fn identical_but_for_frozen(a: Value, b: Value, heap: &Heap) -> bool {
    same(a, b, heap, false, false)
}

/// Whether the old value `old` of a slot may stand in for `new`, the value
/// a rebuild just made, without anything being able to tell: the two are
/// [`identical`], and wherever they are not the same heap object the new
/// one is the rebuild's own (not yet immutable). A container of `new` that
/// is immutable already is a kept value, or part of one, that something
/// else holds as well; the old value holds another object there, and
/// `freeze` through one name would then not reach the other.
pub fn replaces(old: Value, new: Value, heap: &Heap) -> bool {
    same(old, new, heap, true, true)
}

/// [`identical`]; with `private`, also [`replaces`]: no container of `b`
/// that is a different object from its counterpart in `a` is immutable.
/// Without `frozen_too`, two values that differ only in what is frozen are
/// the same ([`identical_but_for_frozen`]).
fn same(a: Value, b: Value, heap: &Heap, private: bool, frozen_too: bool) -> bool {
    let frozen = |x: Value, y: Value| !frozen_too || heap.is_frozen(x) == heap.is_frozen(y);
    let own = |y: Value| !private || !heap.is_immutable(y);
    match (a, b) {
        (Value::Nil, Value::Nil) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
        (Value::String(x), Value::String(y)) => {
            x == y || (frozen(a, b) && heap.get_string(x) == heap.get_string(y))
        }
        (Value::Symbol(x), Value::Symbol(y)) => x == y,
        // Heap leaves like a vec3: the same object, or equal components and
        // the same answer to `frozen`.
        (Value::Vec2(x), Value::Vec2(y)) => {
            x == y || {
                let ((ax, ay), (bx, by)) = (heap.get_vec2(x), heap.get_vec2(y));
                frozen(a, b) && ax.to_bits() == bx.to_bits() && ay.to_bits() == by.to_bits()
            }
        }
        (Value::Vec3(x), Value::Vec3(y)) => {
            x == y || {
                let (p, q) = (heap.get_vec3(x), heap.get_vec3(y));
                frozen(a, b) && p.iter().zip(&q).all(|(m, n)| m.to_bits() == n.to_bits())
            }
        }
        (Value::List(x), Value::List(y)) => {
            if x == y {
                return true;
            }
            let (xs, ys) = (heap.get_list(x), heap.get_list(y));
            frozen(a, b)
                && own(b)
                && xs.len() == ys.len()
                && xs.iter().zip(ys).all(|(p, q)| same(*p, *q, heap, private, frozen_too))
        }
        (Value::F64Array(x), Value::F64Array(y)) => {
            if x == y {
                return true;
            }
            let (xs, ys) = (heap.get_f64_array(x), heap.get_f64_array(y));
            frozen(a, b)
                && own(b)
                && xs.len() == ys.len()
                && xs.iter().zip(ys).all(|(p, q)| p.to_bits() == q.to_bits())
        }
        (Value::Map(x), Value::Map(y)) => {
            if x == y {
                return true;
            }
            if !frozen(a, b) || !own(b) || heap.map_class_name(x) != heap.map_class_name(y) {
                return false;
            }
            let (xs, ys) = (heap.get_map(x), heap.get_map(y));
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|((k, p), (l, q))| k == l && same(*p, *q, heap, private, frozen_too))
        }
        (Value::Dict(x), Value::Dict(y)) => {
            if x == y {
                return true;
            }
            if !frozen(a, b) || !own(b) {
                return false;
            }
            let (xs, ys) = (heap.get_dict(x), heap.get_dict(y));
            xs.len() == ys.len()
                && xs.iter().zip(ys.iter()).all(|((k, p), (l, q))| {
                    same(k, l, heap, private, frozen_too) && same(p, q, heap, private, frozen_too)
                })
        }
        (Value::EnumVariant { tag: at, data: ad }, Value::EnumVariant { tag: bt, data: bd }) => {
            (at == bt || heap.tag_str(at) == heap.tag_str(bt))
                && same(Value::List(ad), Value::List(bd), heap, private, frozen_too)
        }
        (Value::Element(x), Value::Element(y)) => {
            x == y
                || (heap.get_string(heap.get_element_tag(x)) == heap.get_string(heap.get_element_tag(y))
                    && same(
                        Value::Map(heap.get_element_props(x)),
                        Value::Map(heap.get_element_props(y)),
                        heap,
                        private,
                        frozen_too,
                    )
                    && same(
                        Value::List(heap.get_element_children(x)),
                        Value::List(heap.get_element_children(y)),
                        heap,
                        private,
                        frozen_too,
                    ))
        }
        _ => false,
    }
}
