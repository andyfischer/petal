//! Observation — the last value bound to every named IR term.
//!
//! Where [`crate::trace`] records *history* (every retired instruction, in a
//! bounded ring buffer, so `explain` can walk backwards), this records only the
//! *present*: one slot per term, overwritten on every write. That makes it
//! cheap enough to leave on for a whole session, and answers "what is `grid`
//! right now?" with no help from the program. Off by default.
//!
//! # Values belong to one execution context
//! The stored `Value`s are heap ids, and a fork ([`crate::env::Env::fork_execution`])
//! runs against a *different* heap — the same id means a different object there.
//! So the buffer stamps itself with the [`ContextKey`] its contents came from
//! ([`Observations::enter_context`]) and clears whenever execution moves to
//! another context. Readers and the garbage collector both check the stamp
//! before touching a value: decoding an id against the wrong heap produces
//! plausible-looking nonsense rather than an error.

use crate::execution_context::ContextKey;
use crate::program::TermId;
use crate::value::Value;

/// Last-write-wins values for named IR terms, scoped to one execution context.
///
/// Only *named*, non-phantom terms are recorded; the VM applies that filter at
/// the recording sites (see `Vm::is_observable`) so the buffer never holds
/// entries no reader could name.
#[derive(Default)]
pub struct Observations {
    /// The VM checks this before doing any per-instruction observation work.
    pub enabled: bool,
    /// Set while a memo trial runs: what it computes is not what the
    /// program's names held this run, so nothing is written here. `enabled`
    /// stays on, for the trial's record to keep its own observations.
    pub paused: bool,
    /// The execution context `values` were recorded in — i.e. the heap their
    /// ids index. `None` when the buffer is empty.
    context: Option<ContextKey>,
    /// The value of each term, by its index in the program: a write per named
    /// term executed is on the VM's hot path, and term ids are dense.
    values: Vec<Option<Value>>,
    /// The terms with a value in `values`, in the order first written, so a
    /// clear or a walk costs what was recorded and not the program's length.
    recorded: Vec<TermId>,
}

impl Observations {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enable(&mut self) {
        self.enabled = true;
    }

    pub fn disable(&mut self) {
        self.enabled = false;
    }

    /// Drop every recorded value and the context stamp with it.
    pub fn clear(&mut self) {
        self.clear_values();
        self.context = None;
    }

    fn clear_values(&mut self) {
        for term in self.recorded.drain(..) {
            self.values[term.0 as usize] = None;
        }
    }

    /// The context the recorded values belong to, or `None` when empty. The GC
    /// marks this buffer only for the matching context, and readers refuse to
    /// decode against any other heap.
    pub fn context(&self) -> Option<ContextKey> {
        self.context
    }

    /// Point the buffer at `ck`, discarding anything recorded in a different
    /// context. Called wherever execution is about to enter a context (both VM
    /// construction sites in `env::run`), so a fork's values can never be read
    /// or marked against its parent's heap, or vice versa.
    pub fn enter_context(&mut self, ck: ContextKey) {
        if self.context != Some(ck) {
            self.clear_values();
            self.context = Some(ck);
        }
    }

    /// Clear the buffer and stamp it with `ck`. Called at the start of a run —
    /// and only there, never on resuming a yielded one — so each run reports
    /// its own bindings rather than accumulating across frames.
    pub fn start_run(&mut self, ck: ContextKey) {
        self.clear_values();
        self.context = Some(ck);
    }

    /// Record `value` as `term_id`'s current binding, when enabled.
    #[inline]
    pub fn record(&mut self, term_id: TermId, value: Value) {
        if !self.enabled || self.paused {
            return;
        }
        match self.values.get_mut(term_id.0 as usize) {
            Some(slot @ Some(_)) => *slot = Some(value),
            _ => self.record_first(term_id, value),
        }
    }

    /// The first value of a term in this run, or in this buffer's life.
    #[cold]
    fn record_first(&mut self, term_id: TermId, value: Value) {
        let at = term_id.0 as usize;
        if at >= self.values.len() {
            self.values.resize(at + 1, None);
        }
        self.values[at] = Some(value);
        self.recorded.push(term_id);
    }

    /// The current value of one term, if it has been bound since the last clear.
    pub fn get(&self, term_id: TermId) -> Option<Value> {
        self.values.get(term_id.0 as usize).copied().flatten()
    }

    pub fn len(&self) -> usize {
        self.recorded.len()
    }

    pub fn is_empty(&self) -> bool {
        self.recorded.is_empty()
    }

    /// Every recorded `(term, value)` pair, in unspecified order. Callers that
    /// need determinism (the JSON reader does, because several terms can share
    /// one qualified name) must sort.
    pub fn iter(&self) -> impl Iterator<Item = (TermId, Value)> + '_ {
        self.recorded.iter().filter_map(|&term| Some((term, self.get(term)?)))
    }
}
