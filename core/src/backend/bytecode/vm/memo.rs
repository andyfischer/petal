//! The VM half of memoized scopes (see [`crate::memo`] for the model): the
//! recording hooks the executor calls, and the validation, replay and
//! re-execution a `Call` goes through before deciding whether to push a frame.
//!
//! Split out of `vm/mod.rs`; see that module for the [`Vm`] struct and the
//! core step loop.

use super::*;

use crate::backend::RuntimeClosure;
use crate::heap::CellId;
use crate::memo::{
    ARG_COMPARE_BUDGET, COST_CHECK, COST_PER_CHECK, COST_PER_DEP, COST_RECORD, COST_SCOPE, Dep, MAX_SCOPE_DEPS, MIN_SCOPE_INSTS, MemoSlot, OUTPUT_COMPARE_PER_VALUE,
    OpenScope, OutputSegment, PROBE_COMPARE_BUDGET, PreviousRecord, ScopePath, ScopeValues, container_args_fingerprint,
    holds_local_cell,
};
use crate::memo::SegmentBodies;
use crate::native_fn::{InputClasses, NativeEffects};
use crate::output_segments::{SegMark, SegmentBody, scope_id};
use std::sync::Arc;
use crate::program::ClosureId;
use crate::stack::RuntimeStateKey;

impl<'a> Vm<'a> {
    // ── Recording hooks ───────────────────────────────────────────────────
    //
    // Each is one flag test when memoization is off or no scope is open,
    // which is every instruction of a top-level script body.

    /// The innermost open scope, when the VM is recording into one.
    #[inline]
    pub(super) fn memo_recording_scope(&mut self) -> Option<&mut OpenScope> {
        if self.memo && self.stack.memo.recording() {
            self.stack.memo.innermost()
        } else {
            None
        }
    }

    /// A named term was observed with `value`.
    #[inline]
    pub(super) fn memo_note_observation(&mut self, term: TermId, value: Value) {
        if let Some(s) = self.memo_recording_scope() {
            s.note(|| Dep::Observed { term, value });
        }
    }

    /// Record again what the skipped static run `run` observed the last time
    /// it executed (see `crate::static_cache`, "Observations"): a segment's
    /// own log, or for a group those of its segments in order.
    pub(super) fn static_replay_observations(&mut self, run: u32) {
        let members = self.bc.statics.segments_under(run);
        let own = [run];
        let mut replayed = 0u64;
        for &segment in if members.is_empty() { &own[..] } else { members } {
            let Some(log) = self.stack.statics.log_of(segment) else { continue };
            for &(term, value) in log.iter() {
                self.observations.record(term, value);
            }
            replayed += log.len() as u64;
        }
        self.stack.statics.stats.replayed += replayed;
    }

    /// A field of an enum variant was read. One entry covers a run of reads:
    /// the dependency is on the stack's whole enum-data table.
    #[inline]
    pub(super) fn memo_note_enum_read(&mut self) {
        let revision = self.stack.enum_data_revision;
        if let Some(s) = self.memo_recording_scope()
            && !matches!(s.deps.last(), Some(Dep::EnumData { .. }))
        {
            s.note(|| Dep::EnumData { revision });
        }
    }

    /// A `state` slot was read (or initialized) and held `value`.
    #[inline]
    pub(super) fn memo_note_state_read(&mut self, key: &RuntimeStateKey, value: Option<Value>) {
        if let Some(s) = self.memo_recording_scope() {
            s.note(|| Dep::StateRead {
                key: key.clone(),
                value,
            });
        }
    }

    /// A `state` slot was written. An in-place producer (`mutated`) already
    /// edited the slot's object, which a replay cannot redo.
    #[inline]
    pub(super) fn memo_note_state_write(
        &mut self,
        key: &RuntimeStateKey,
        value: Value,
        mutated: bool,
    ) {
        if self.memo_recording_scope().is_none() {
            return;
        }
        if mutated || self.memo_value_escapes_local_cell(value) {
            self.stack.memo.note_effect();
        } else if let Some(s) = self.stack.memo.innermost() {
            s.note(|| Dep::StateWrite {
                key: key.clone(),
                value,
            });
        }
    }

    /// Something happened a replay could not reproduce.
    #[inline]
    pub(super) fn memo_note_effect(&mut self) {
        if let Some(s) = self.memo_recording_scope() {
            s.effectful = true;
        }
    }

    /// A `var` cell was created here.
    #[inline]
    pub(super) fn memo_note_cell_new(&mut self, cell: CellId) {
        // Also in a scope that will not be recorded: a child's record must
        // know the cell for its parent's own (`MemoSlot::pure`).
        if self.memo
            && let Some(s) = self.stack.memo.innermost()
        {
            s.local_cells.insert(cell);
        }
    }

    /// A cell created in this scope now lives in a `state` slot: it outlives
    /// the scope, so reads of it from here on are dependencies.
    #[inline]
    pub(super) fn memo_note_cell_escaped(&mut self, cell: CellId) {
        if self.memo {
            for s in &mut self.stack.memo.open {
                s.local_cells.remove(&cell);
            }
        }
    }

    /// A `var` cell was read and held `value`.
    #[inline]
    pub(super) fn memo_note_cell_read(&mut self, cell: CellId, value: Value) {
        if self.memo_recording_scope().is_none() {
            return;
        }
        let mutations = self.heap.cell_mutations(cell);
        if let Some(s) = self.stack.memo.innermost()
            && !s.local_cells.contains(&cell)
        {
            s.note(|| Dep::CellRead {
                cell,
                value,
                mutations,
            });
        }
    }

    /// A `var` cell's container is being written in place (`set xs[i] = v`
    /// lowered to a take/put pair). There is no value to record for a replay
    /// to re-apply — the cell holds the edited container and no copy of what
    /// it was — so unless the cell is the scope's own, the scope is given up
    /// as effectful, like one that mutates a `state` slot in place.
    #[inline]
    pub(super) fn memo_note_cell_mutation(&mut self, cell: CellId) {
        if let Some(s) = self.memo_recording_scope()
            && !s.local_cells.contains(&cell)
        {
            s.effectful = true;
            s.wrote_in_place = true;
        }
    }

    /// A `var` cell was written.
    #[inline]
    pub(super) fn memo_note_cell_write(&mut self, cell: CellId, value: Value) {
        if self.memo_recording_scope().is_none() {
            return;
        }
        if self.memo_value_escapes_local_cell(value) {
            self.stack.memo.note_effect();
        } else if let Some(s) = self.stack.memo.innermost()
            && !s.local_cells.contains(&cell)
        {
            s.note(|| Dep::CellWrite { cell, value });
        }
    }

    /// Whether `value`, stored somewhere that outlives the scope, would carry
    /// one of the scope's own cells out with it.
    fn memo_value_escapes_local_cell(&self, value: Value) -> bool {
        self.stack
            .memo
            .open
            .last()
            .is_some_and(|s| holds_local_cell(&value, self.heap, self.closures, &s.local_cells))
    }

    /// A native call finished: classify it from the row it registered with.
    ///
    /// The mapping, class by class: an `effect` makes the scope unrecordable;
    /// a `HOST_DATA` read becomes the dep a `note_host_read` records for the
    /// frame gate; any other read is a
    /// probe if the row says the call is re-evaluable, else an effect. `RNG`
    /// records nothing here — the scope compares the RNG state at entry and
    /// exit itself.
    ///
    /// The row is taken at its word. What checks it is the effect audit
    /// (`crate::effect_audit`), which brackets every call with activity
    /// snapshots and reports a native seen doing a facet its row lacks.
    #[allow(clippy::too_many_arguments)] // one native call's result, effects and deps
    pub(super) fn memo_note_native(
        &mut self,
        nid: NativeFnId,
        args: &[Value],
        result: Value,
        effects: NativeEffects,
        // The call term, for a command's implicit key.
        origin: Option<TermId>,
        // The implicit key the native read (`PetalCxt::call_key`), if it did.
        key_taken: Option<u64>,
        // Where `RunDeps`'s log of in-call class changes stood before the
        // call: what follows it is what this call changed.
        changes_mark: usize,
    ) {
        if effects.effect {
            self.stack.memo.note_effect();
            return;
        }
        let changed = !self.stack.run_deps.changes_since(changes_mark).is_empty();
        if changed && !effects.command {
            // Only a command is re-issued by a replay; anything else that
            // moved a class in its call would leave the replay's later
            // reads unchecked.
            self.stack.memo.note_effect();
            return;
        }
        if effects.command {
            // Re-issued on replay, so it needs arguments a record can hold
            // and must hand the script nothing a replay would not.
            let holdable = !args.iter().any(|a| {
                matches!(
                    a,
                    Value::Closure(_) | Value::OverloadSet(_) | Value::Cell(_)
                )
            });
            if !holdable || !matches!(result, Value::Nil) {
                self.stack.memo.note_effect();
                return;
            }
            // Every command keeps its call's key, read or not, so a record
            // and a re-execution that defers the call (and cannot know
            // whether the native would read it) agree.
            let key = key_taken.or_else(|| self.call_key_here(origin));
            if let Some(s) = self.stack.memo.innermost() {
                s.note(|| Dep::Command {
                    native: nid,
                    args: args.into(),
                    key,
                });
            }
            // What the call did to a revisioned class, after the command,
            // so validation can follow it (`Dep::ClassChange`).
            if changed {
                let changes: SmallVec<[(InputClasses, u64, u64); 2]> =
                    self.stack.run_deps.changes_since(changes_mark).into();
                if let Some(s) = self.stack.memo.innermost() {
                    for (class, from, to) in changes {
                        s.note(|| Dep::ClassChange { class, from, to });
                    }
                }
            }
        }
        // A revisioned class (`PHYSICS`, `NET`) is validated by its own
        // revision; one entry per class in a row of reads.
        if effects.reads.intersects(InputClasses::REVISIONED) {
            for (class, _) in InputClasses::NAMED {
                if !InputClasses::REVISIONED.contains(class) || !effects.reads.contains(class) {
                    continue;
                }
                let revision = self.stack.run_deps.class_now(class);
                if let Some(s) = self.stack.memo.innermost()
                    && !matches!(s.deps.last(), Some(Dep::ClassRead { class: c, revision: r })
                        if *c == class && *r == revision)
                {
                    s.note(|| Dep::ClassRead { class, revision });
                }
            }
        }
        if effects.reads.contains(InputClasses::HOST_DATA)
            && let Some(s) = self.stack.memo.innermost()
        {
            s.note(|| Dep::HostRead);
        }
        let probed = InputClasses(
            effects.reads.0
                & !(InputClasses::HOST_DATA.0
                    | InputClasses::RNG.0
                    | InputClasses::REVISIONED.0),
        );
        if !probed.is_empty() {
            // A probe is re-evaluated by validation with no call path, so
            // an answer that read the call's key cannot be checked.
            if effects.probe && key_taken.is_none() {
                self.memo_note_probe(nid, args, result, effects.emits);
            } else {
                self.stack.memo.note_effect();
            }
        }
    }

    /// A native read an input: record the call as a probe — the native, its
    /// arguments and its answer — unless it also emitted or took an argument
    /// a fingerprint cannot stand for (a closure, a cell), in
    /// which case it cannot be re-evaluated at validation and the scope is
    /// given up as effectful.
    fn memo_note_probe(&mut self, nid: NativeFnId, args: &[Value], result: Value, emitted: bool) {
        if emitted
            || args.iter().any(|a| {
                matches!(
                    a,
                    Value::Closure(_) | Value::OverloadSet(_) | Value::Cell(_)
                )
            })
        {
            self.stack.memo.note_effect();
            return;
        }
        let args_fp = container_args_fingerprint(args, self.heap);
        if let Some(s) = self.stack.memo.innermost() {
            s.note(|| Dep::Probe {
                native: nid,
                args: args.into(),
                args_fp,
                result,
            });
        }
    }

    // ── Trials ────────────────────────────────────────────────────────────
    //
    // Validation may run a stale child to see whether it still produces what
    // its record says ([`memo_reexecute`](Self::memo_reexecute)). That run is
    // speculative and must leave no trace, whatever the child turns out to
    // do: the executor asks here before each thing that would leave one, and
    // the trial ends there, before it happened. The parent then runs in the
    // ordinary way and does it once.

    /// Whether a trial is running.
    #[inline]
    pub(super) fn in_trial(&self) -> bool {
        self.stack.memo.reexecuting > 0
    }

    /// The running trial is over: the error that unwinds to
    /// [`memo_reexecute`](Self::memo_reexecute). No one reads its message.
    #[cold]
    #[inline(never)]
    fn trial_stop(&mut self) -> Result<(), String> {
        self.stack.memo.trial_stopped = true;
        self.error_already_annotated = true;
        Err(String::new())
    }

    /// Something that outlives the call is about to happen.
    #[inline]
    pub(super) fn trial_effect(&mut self) -> Result<(), String> {
        if self.in_trial() { self.trial_stop() } else { Ok(()) }
    }

    /// Cell `id` is about to be written, or its container taken to be edited.
    /// A cell the trial made is its own; nothing else sees it.
    #[inline]
    pub(super) fn trial_writes_cell(&mut self, id: CellId) -> Result<(), String> {
        if self.in_trial() && !self.heap.cell_born_in_speculation(id) {
            return self.trial_stop();
        }
        Ok(())
    }

    /// Cell `id` is about to be read. One the validation walk has a write
    /// pending for does not hold yet what the child would find in it.
    #[inline]
    pub(super) fn trial_reads_cell(&mut self, id: CellId) -> Result<(), String> {
        if self.in_trial() && self.stack.memo.pending_cells.contains_key(&id) {
            return self.trial_stop();
        }
        Ok(())
    }

    /// Slot `key` is about to be read; as for
    /// [`trial_reads_cell`](Self::trial_reads_cell).
    #[inline]
    pub(super) fn trial_reads_state(&mut self, key: &RuntimeStateKey) -> Result<(), String> {
        if self.in_trial() && self.stack.memo.pending_state.contains_key(key) {
            return self.trial_stop();
        }
        Ok(())
    }

    /// The work done on this stack so far, in instructions: the ledger's
    /// measure of what a replay saves (`MemoTable::admit`).
    #[inline]
    fn memo_work(&self) -> u64 {
        self.stack.insts + self.stack.memo.call_work + self.heap.alloc_work()
    }

    // ── Scope lifecycle ───────────────────────────────────────────────────

    /// The frame on top of the stack just started running `fn_id` as a
    /// scope: open its record. `previous` is set when this is a re-execution
    /// during validation (see [`memo_reexecute`](Self::memo_reexecute)).
    pub(super) fn memo_open(
        &mut self,
        fn_id: FunctionId,
        cid: ClosureId,
        site: u64,
        site_ix: u32,
        args: &[Value],
        previous: Option<Box<PreviousRecord>>,
    ) {
        let path = match self.stack.vm_frames.len() {
            0 => ScopePath::new(),
            n => self.full_path(n - 1),
        };
        let out_start = self.memo_output_lens();
        let seg_start = self.memo_seg_lens();
        let captures: ScopeValues = self
            .closures
            .closure(cid)
            .captures
            .iter()
            .copied()
            .collect();
        let capture = self.stack.begin_touch_capture();
        self.stack.memo.open.push(OpenScope {
            path,
            depth: self.stack.vm_frames.len(),
            fn_id,
            site,
            captures,
            args: args.iter().copied().collect(),
            deps: Vec::new(),
            out_start,
            seg_start,
            insts_at_entry: self.stack.insts,
            work_at_entry: self.memo_work(),
            site_ix,
            rng_at_entry: *self.rng_state,
            effectful: false,
            wrote_in_place: false,
            local_cells: Default::default(),
            capture: Some(capture),
            previous,
        });
    }

    /// The scope on top finished with `result`: record it, fold it into its
    /// parent, or give it up as effectful.
    pub(super) fn memo_close(&mut self, result: Value) {
        let Some(mut sc) = self.stack.memo.open.pop() else {
            return;
        };
        debug_assert_eq!(
            sc.depth,
            self.stack.vm_frames.len(),
            "memo scope closed off its frame"
        );
        // Ended below, once it is known whether the record is kept: the keys
        // are copied out only for a record that will hold them.
        let capture = sc.capture.take();
        let detached = sc.previous.is_some();
        let insts = self.stack.insts.saturating_sub(sc.insts_at_entry);
        let work = self.memo_work().saturating_sub(sc.work_at_entry);

        // The output the scope appended, per buffer. A segmented buffer's is
        // moved into a segment body below, once the record is known to be
        // kept.
        let mut outputs = Vec::new();
        let seg_emitted = self.memo_seg_emitted(&sc);
        for (sym, buf) in self.output_buffers.iter() {
            if !self.trace_emit && self.segments.contains_key(sym) {
                continue;
            }
            let start = sc
                .out_start
                .iter()
                .find(|(s, _)| s == sym)
                .map_or(0, |(_, n)| *n);
            if buf.len() > start {
                let origins = if self.trace_emit {
                    Some(
                        self.emit_origins
                            .get(sym)
                            .and_then(|o| o.get(start..))
                            .map(|o| o.to_vec())
                            .unwrap_or_default(),
                    )
                } else {
                    None
                };
                outputs.push(OutputSegment {
                    sym: *sym,
                    values: buf[start..].to_vec(),
                    origins,
                });
            }
        }

        let effectful = sc.effectful
            || self.stack.memo.poisoned
            || *self.rng_state != sc.rng_at_entry
            || sc.deps.len() > MAX_SCOPE_DEPS
            || holds_local_cell(&result, self.heap, self.closures, &sc.local_cells);
        if effectful {
            if let Some(c) = capture {
                self.stack.discard_touch_capture(c);
            }
            self.stack.memo.stats.effectful += 1;
            if !detached {
                let cost = COST_SCOPE + COST_PER_DEP * sc.deps.len() as i64;
                self.stack.memo.note_unrecorded(sc.site_ix, work, cost, false);
            }
            if detached {
                self.stack.memo.last_reexec_changed = Some(true);
            } else if let Some(p) = self.stack.memo.innermost() {
                p.effectful = true;
            }
            return;
        }

        // A tiny scope with nothing to validate is folded into its parent,
        // whose output range and record already cover it — a `draw_rect`
        // wrapper in the prelude is one of these. With no parent to fold
        // into, an emitting scope is recorded regardless: it is the unit the
        // top-level loop calling it would otherwise re-run.
        let has_parent = !self.stack.memo.open.is_empty();
        let worth = detached
            || !sc.deps.is_empty()
            || insts >= MIN_SCOPE_INSTS
            || ((!outputs.is_empty() || seg_emitted) && !has_parent);
        if !worth || (!detached && !self.stack.memo.has_room()) {
            // Fold into the parent: its record covers this call's reads,
            // observations and output range, and inherits its cells so a
            // later escape through the parent's result is still caught.
            if let Some(c) = capture {
                self.stack.discard_touch_capture(c);
            }
            self.stack.memo.stats.inlined += 1;
            self.stack.memo.note_unrecorded(sc.site_ix, work, COST_SCOPE, !worth);
            if let Some(p) = self.stack.memo.innermost() {
                p.absorb(&mut sc.deps);
                p.local_cells.extend(sc.local_cells.drain());
            }
            return;
        }

        let pure = sc.deps.iter().all(|d| match d {
            Dep::StateWrite { .. }
            | Dep::CellWrite { .. }
            | Dep::Command { .. }
            | Dep::ClassChange { .. } => false,
            Dep::Child { path, .. } => self.stack.memo.get(path).is_some_and(|c| c.pure),
            // An enclosing scope's own `var`: it keeps no history, so a
            // trial would read what the scope left in it at its end and not
            // what this call found.
            Dep::CellRead { cell, .. } => {
                !self.stack.memo.open.iter().any(|s| s.local_cells.contains(cell))
            }
            _ => true,
        });
        let touches = match capture {
            Some(c) => self.stack.end_touch_capture(c),
            None => Default::default(),
        };
        let segments = if seg_emitted {
            self.memo_seg_collapse(&sc)
        } else {
            Default::default()
        };
        if !detached {
            self.stack.memo.note_recorded(sc.site_ix, work);
        }
        let emitted: usize = outputs.iter().map(|o| o.values.len()).sum();
        let cost = COST_SCOPE + COST_RECORD + COST_PER_DEP * (sc.deps.len() + emitted) as i64;
        // The record keeps these for as long as it lives; the slack a
        // growing `Vec` leaves is most of a small record.
        sc.deps.shrink_to_fit();
        let serial = self.stack.memo.next_serial();
        let mut slot = MemoSlot {
            serial,
            visited: self.stack.memo.run(),
            fn_id: sc.fn_id,
            site: sc.site,
            site_ix: sc.site_ix,
            work,
            unearned: cost,
            captures: sc.captures,
            args: sc.args,
            result,
            deps: sc.deps,
            outputs,
            segments,
            touches,
            host_revision: self.stack.run_deps.host_data_now(),
            pure,
            bytes: 0,
        };
        if let Some(previous) = sc.previous {
            let changed = !self.memo_same_effects(&previous, &slot);
            if !changed {
                self.stack.memo.stats.cutoffs += 1;
                self.stack.memo.note_cutoff(slot.site_ix);
                // The same output: keep the bodies the host was given, so a
                // cutoff does not make the host decode an equal segment
                // again under a new serial.
                slot.segments = previous.segments;
            }
            self.stack.memo.last_reexec_changed = Some(changed);
        } else if let Some(p) = self.stack.memo.innermost() {
            p.note(|| Dep::Child {
                path: sc.path.clone(),
                serial,
            });
        }
        self.stack.memo.stats.records += 1;
        self.stack.memo.insert(sc.path, slot);
    }

    /// Whether a re-executed scope did what its previous record says it
    /// did: same result, same output, same writes and children, same state
    /// touched. Reads may differ — that is the whole point of a cutoff.
    fn memo_same_effects(&mut self, prev: &PreviousRecord, now: &MemoSlot) -> bool {
        if !self.memo_eq(prev.result, now.result, ARG_COMPARE_BUDGET) {
            return false;
        }
        if prev.touches != now.touches
            || prev.outputs.len() != now.outputs.len()
            || prev.segments.len() != now.segments.len()
        {
            return false;
        }
        for ((sa, a), (sb, b)) in prev.segments.iter().zip(&now.segments) {
            if sa != sb || !self.memo_same_body(a, b) {
                return false;
            }
        }
        for (a, b) in prev.outputs.iter().zip(&now.outputs) {
            if a.sym != b.sym || a.values.len() != b.values.len() {
                return false;
            }
            let budget = 256 + OUTPUT_COMPARE_PER_VALUE * a.values.len();
            for (x, y) in a.values.iter().zip(&b.values) {
                if !self.memo_eq(*x, *y, budget) {
                    return false;
                }
            }
        }
        fn is_effect(d: &&Dep) -> bool {
            matches!(
                d,
                Dep::StateWrite { .. }
                    | Dep::CellWrite { .. }
                    | Dep::Child { .. }
                    | Dep::Command { .. }
            )
        }
        let mut a = prev.deps.iter().filter(is_effect);
        let mut b = now.deps.iter().filter(is_effect);
        loop {
            let same = match (a.next(), b.next()) {
                (None, None) => return true,
                (
                    Some(Dep::StateWrite { key: ka, value: va }),
                    Some(Dep::StateWrite { key: kb, value: vb }),
                ) => ka == kb && self.memo_eq(*va, *vb, ARG_COMPARE_BUDGET),
                (
                    Some(Dep::CellWrite {
                        cell: ca,
                        value: va,
                    }),
                    Some(Dep::CellWrite {
                        cell: cb,
                        value: vb,
                    }),
                ) => ca == cb && self.memo_eq(*va, *vb, ARG_COMPARE_BUDGET),
                (
                    Some(Dep::Child {
                        path: pa,
                        serial: sa,
                    }),
                    Some(Dep::Child {
                        path: pb,
                        serial: sb,
                    }),
                ) => pa == pb && sa == sb,
                (
                    Some(Dep::Command {
                        native: na,
                        args: aa,
                        key: ka,
                    }),
                    Some(Dep::Command {
                        native: nb,
                        args: ab,
                        key: kb,
                    }),
                ) => {
                    na == nb
                        && ka == kb
                        && aa.len() == ab.len()
                        && aa
                            .iter()
                            .zip(ab.iter())
                            .all(|(x, y)| self.memo_eq(*x, *y, ARG_COMPARE_BUDGET))
                }
                _ => false,
            };
            if !same {
                return false;
            }
        }
    }

    /// Whether two segment bodies hold the same output: equal values, and
    /// the same child segments at the same places.
    fn memo_same_body(&mut self, a: &SegmentBody, b: &SegmentBody) -> bool {
        if a.values.len() != b.values.len()
            || a.marks.len() != b.marks.len()
            || a.marks
                .iter()
                .zip(&b.marks)
                .any(|(x, y)| x.at != y.at || x.body.serial != y.body.serial)
        {
            return false;
        }
        let budget = 256 + OUTPUT_COMPARE_PER_VALUE * a.values.len();
        a.values
            .iter()
            .zip(&b.values)
            .all(|(x, y)| self.memo_eq(*x, *y, budget))
    }

    /// The mark count of every segmented buffer now (see
    /// [`OpenScope::seg_start`]).
    fn memo_seg_lens(&self) -> SmallVec<[(SymbolId, usize); 1]> {
        if self.trace_emit {
            return SmallVec::new();
        }
        self.segments
            .iter()
            .map(|(s, ch)| (*s, ch.marks.len()))
            .collect()
    }

    /// Where `sc` started in segmented buffer `sym`: its value index and
    /// mark index.
    fn memo_seg_start(sc: &OpenScope, sym: SymbolId) -> (usize, usize) {
        let at = |v: &[(SymbolId, usize)]| v.iter().find(|(s, _)| *s == sym).map_or(0, |(_, n)| *n);
        (at(&sc.out_start), at(&sc.seg_start))
    }

    /// Whether `sc` emitted anything into a segmented buffer, itself or
    /// through a child.
    fn memo_seg_emitted(&self, sc: &OpenScope) -> bool {
        !self.trace_emit
            && self.segments.iter().any(|(sym, ch)| {
                let (start, mstart) = Self::memo_seg_start(sc, *sym);
                let len = self.output_buffers.get(sym).map_or(0, Vec::len);
                len > start || ch.marks.len() > mstart
            })
    }

    /// `sc` is being recorded: move what it emitted into each segmented
    /// buffer (its own values and its children's marks) into a body, and
    /// leave one mark for the body in its place.
    fn memo_seg_collapse(&mut self, sc: &OpenScope) -> SegmentBodies {
        let mut bodies = SegmentBodies::new();
        let id = scope_id(&sc.path);
        for (sym, ch) in self.segments.iter_mut() {
            let (start, mstart) = Self::memo_seg_start(sc, *sym);
            let buf = self.output_buffers.entry(*sym).or_default();
            if buf.len() <= start && ch.marks.len() <= mstart {
                continue;
            }
            let values = buf.split_off(start.min(buf.len()));
            let mut marks = ch.marks.split_off(mstart.min(ch.marks.len()));
            for m in &mut marks {
                m.at -= start;
            }
            let body = Arc::new(SegmentBody::new(id, values, marks));
            ch.marks.push(SegMark {
                at: start,
                body: body.clone(),
            });
            bodies.push((*sym, body));
        }
        bodies
    }

    /// Every output buffer's length now, to find what a scope appends.
    fn memo_output_lens(&self) -> SmallVec<[(SymbolId, usize); 2]> {
        self.output_buffers
            .iter()
            .map(|(s, v)| (*s, v.len()))
            .collect()
    }

    /// Whether two published data records of one variant hold the same data.
    pub(super) fn memo_same_enum_data(
        &mut self,
        old: crate::heap::MapId,
        new: crate::heap::MapId,
    ) -> bool {
        self.memo_eq(Value::Map(old), Value::Map(new), ARG_COMPARE_BUDGET)
    }

    fn memo_eq(&mut self, a: Value, b: Value, budget: usize) -> bool {
        self.stack
            .memo
            .values_equal(&a, &b, self.heap, self.closures, budget)
    }

    /// A call of `fn_id` (through closure `cid`, with `args`) is about to run
    /// at `path`. If its record is still good, replay it and return the
    /// cached result; otherwise `None`, and the caller pushes the frame.
    ///
    /// `static_args` says every argument is static (the lowering's
    /// `Inst::Call::static_args`): the same value on every run at this call,
    /// so they are not compared. `constant` says the callee is a constant
    /// function of its arguments (`MemoHint::constant`); with static
    /// arguments as well the record holds for the life of the program, so
    /// neither the captures nor the dependencies are checked either, as long
    /// as the record's own entries are only children and observations.
    pub(super) fn memo_try(
        &mut self,
        path: &ScopePath,
        fn_id: FunctionId,
        cid: ClosureId,
        args: &[Value],
        static_args: bool,
        constant: bool,
    ) -> Option<Value> {
        let hints = !self.stack.memo.no_hints;
        let static_args = hints && static_args;
        let slot = self.stack.memo.get(path)?;
        let in_trial = self.stack.memo.reexecuting > 0;
        // Its writes would be the trial's; running it stops at the first.
        if in_trial && !slot.pure {
            return None;
        }
        let same_fn = slot.fn_id == fn_id;
        let retained = static_args
            && constant
            && same_fn
            && slot.args.len() == args.len()
            && slot
                .deps
                .iter()
                .all(|d| matches!(d, Dep::Child { .. } | Dep::Observed { .. }));
        if retained {
            self.stack.memo.stats.static_args += 1;
            self.stack.memo.stats.hits += 1;
            self.stack.memo.note_hit(path, COST_CHECK);
            return self.memo_replay(path, true);
        }
        let (recorded_args, recorded_caps) = (slot.args.clone(), slot.captures.clone());
        let site_ix = slot.site_ix;
        let captures: ScopeValues = self
            .closures
            .closure(cid)
            .captures
            .iter()
            .copied()
            .collect();
        let same_args = if static_args && recorded_args.len() == args.len() {
            self.stack.memo.stats.static_args += 1;
            true
        } else {
            self.memo_all_eq(&recorded_args, args)
        };
        let same_call = same_fn && same_args && self.memo_all_eq(&recorded_caps, &captures);
        // A call made by a trial is checked as part of the walk the trial
        // belongs to: what is pending there is pending for it too.
        let walked = self.stack.memo.walk_cost;
        let valid = same_call && {
            if !in_trial {
                self.stack.memo.clear_pending();
            }
            let valid = self.memo_validate(path);
            if !in_trial {
                self.stack.memo.clear_pending();
            }
            valid
        };
        let cost = COST_CHECK + (self.stack.memo.walk_cost - walked);
        if !valid {
            self.stack.memo.stats.misses += 1;
            self.stack.memo.note_miss(site_ix, cost);
            return None;
        }
        self.stack.memo.stats.hits += 1;
        self.stack.memo.note_hit(path, cost);
        self.memo_replay(path, true)
    }

    /// Whether two value lists have the same length and pairwise-equal
    /// elements, by [`memo_eq`](Self::memo_eq).
    fn memo_all_eq(&mut self, recorded: &[Value], now: &[Value]) -> bool {
        recorded.len() == now.len()
            && recorded
                .iter()
                .zip(now)
                .all(|(a, b)| self.memo_eq(*a, *b, ARG_COMPARE_BUDGET))
    }

    /// Walk a record's dependencies in order against the present. Writes
    /// seen along the way are pending (`MemoTable::pending_state`), so a read
    /// after a write, in this record or in a later one of the same walk,
    /// checks against what the replay will have written.
    fn memo_validate(&mut self, path: &ScopePath) -> bool {
        let (mut deps, host_rev) = {
            let Some(slot) = self.stack.memo.get_mut(path) else {
                return false;
            };
            (
                std::mem::take(&mut slot.deps),
                slot.host_revision,
            )
        };
        let mut ok = true;
        for dep in deps.iter_mut() {
            self.stack.memo.walk_cost += COST_PER_CHECK;
            let valid = match dep {
                Dep::Probe {
                    native,
                    args,
                    args_fp,
                    result,
                } => {
                    if *args_fp != container_args_fingerprint(args, self.heap) {
                        false
                    } else {
                        self.stack.memo.suppress = true;
                        let answer = self.call_native_fn(*native, args, false, None);
                        self.stack.memo.suppress = false;
                        match answer {
                            Ok(v) => self.memo_eq(v, *result, PROBE_COMPARE_BUDGET),
                            Err(_) => false,
                        }
                    }
                }
                Dep::StateRead { key, value } => {
                    let now = self
                        .stack
                        .memo
                        .pending_state
                        .get(key)
                        .copied()
                        .or_else(|| self.stack.state.get(key).copied());
                    match (now, *value) {
                        (None, None) => true,
                        (Some(a), Some(b)) => self.memo_eq(a, b, ARG_COMPARE_BUDGET),
                        _ => false,
                    }
                }
                Dep::StateWrite { key, value } => {
                    self.stack.memo.pending_state.insert(key.clone(), *value);
                    true
                }
                Dep::CellRead {
                    cell,
                    value,
                    mutations,
                } => {
                    if !self.heap.is_live(Value::Cell(*cell)) {
                        false
                    } else if let Some(written) = self.stack.memo.pending_cells.get(cell).copied() {
                        // Read back from a write earlier in the walk.
                        self.memo_eq(written, *value, ARG_COMPARE_BUDGET)
                    } else {
                        // The count first: once the container has been
                        // written in place, `value` may *be* the live
                        // container and would compare equal to itself.
                        self.heap.cell_mutations(*cell) == *mutations && {
                            let now = self.heap.cell_read(*cell);
                            self.memo_eq(now, *value, ARG_COMPARE_BUDGET)
                        }
                    }
                }
                Dep::CellWrite { cell, value } => {
                    if !self.heap.is_live(Value::Cell(*cell)) {
                        false
                    } else {
                        self.stack.memo.pending_cells.insert(*cell, *value);
                        true
                    }
                }
                Dep::HostRead => self.stack.run_deps.host_data_now() == host_rev,
                Dep::ClassRead { class, revision } => {
                    self.memo_class_revision(*class) == Some(*revision)
                }
                Dep::ClassChange { class, from, to } => {
                    // Re-issued from the same revision, the command makes
                    // the same change; from any other, what it makes is
                    // unknown here, and only a read after it can tell.
                    let next = (self.memo_class_revision(*class) == Some(*from)).then_some(*to);
                    let overlay = &mut self.stack.memo.class_overlay;
                    match overlay.iter_mut().find(|(c, _)| c == class) {
                        Some(e) => e.1 = next,
                        None => overlay.push((*class, next)),
                    }
                    true
                }
                Dep::Command { .. } => true,
                Dep::EnumData { revision } => self.stack.enum_data_revision == *revision,
                Dep::Child { path, serial } => match self.memo_verify_child(path, *serial) {
                    Some(s) => {
                        *serial = s;
                        true
                    }
                    None => false,
                },
                Dep::Observed { .. } => true,
                Dep::Clock { sym, at } => self.memo_clock_holds(*sym, *at),
                Dep::Deadline { sym, asked, until } => {
                    self.memo_deadline_holds(*sym, *asked, *until)
                }
            };
            if !valid {
                ok = false;
                break;
            }
        }
        match self.stack.memo.get_mut(path) {
            Some(slot) => {
                slot.deps = deps;
                ok
            }
            None => false,
        }
    }

    /// The revision a revisioned class has at this point of a validation
    /// walk: what the last `Dep::ClassChange` of the walk left (`None`: not
    /// known), else the live one.
    fn memo_class_revision(&self, class: InputClasses) -> Option<u64> {
        match self.stack.memo.class_overlay.iter().find(|(c, _)| *c == class) {
            Some((_, r)) => *r,
            None => Some(self.stack.run_deps.class_now(class)),
        }
    }

    /// A parent's record names child `path` at record `serial`. Still good?
    /// Validate the child; if that fails and the child is pure, run it alone
    /// and see whether it produces what it produced before. Returns the
    /// serial the parent should now name, or `None` if the child's effects
    /// changed (or may have: a child that wrote something is not tried, since
    /// a trial stops at the first write).
    fn memo_verify_child(&mut self, path: &ScopePath, serial: u64) -> Option<u64> {
        let slot = self.stack.memo.get(path)?;
        if slot.serial != serial {
            return None;
        }
        let pure = slot.pure;
        if self.memo_validate(path) {
            self.stack.memo.visit(path);
            return Some(serial);
        }
        // A re-execution would read the live revisions, not the ones an
        // earlier change of this walk stands for (the command is not
        // re-issued until the parent replays).
        if !pure || !self.stack.memo.class_overlay.is_empty() {
            return None;
        }
        self.memo_reexecute(path)
    }

    /// Run the scope recorded at `path` again, alone, with the arguments and
    /// captures it recorded, at the same path. Its record is refreshed; the
    /// output it emits is discarded (the parent's own replay or re-run
    /// supplies it). Returns the new serial if it produced the same effects.
    ///
    /// This is a **trial**: it changes nothing the program or its host can
    /// see. Emits, state touches, observations and trace events are taken
    /// back here; containers older than the trial are copied when edited in
    /// place (`Heap::begin_speculation`); and everything else that would
    /// outlive the call stops the trial before it happens (`trial_stop`).
    /// It steps with [`step`](Self::step), never `run_straight`, so only the
    /// general executor has to ask.
    fn memo_reexecute(&mut self, path: &ScopePath) -> Option<u64> {
        self.stack.memo.stats.reexecs += 1;
        // The record is consumed: the re-execution writes a fresh one at the
        // same path, and the old one is only needed for the comparison.
        let slot = self.stack.memo.take(path)?;
        let (fn_id, site, captures, args) = (slot.fn_id, slot.site, slot.captures, slot.args);
        let site_ix = slot.site_ix;
        let previous = PreviousRecord {
            result: slot.result,
            deps: slot.deps,
            outputs: slot.outputs,
            segments: slot.segments,
            touches: slot.touches,
        };
        let bcfn = self.bc.function(fn_id);
        let func = self.program.functions.get(fn_id.0 as usize)?;
        // The recorded arguments are the bound ones: a value per parameter,
        // then the was-it-passed flag of each optional parameter.
        if args.len() != func.bound_arg_count() {
            return None;
        }
        let target = self.stack.vm_frames.len();
        let out_lens = self.memo_output_lens();
        let seg_lens = self.memo_seg_lens();

        // The frame is built by hand: there is no live closure for this call.
        // A function that refers to itself gets one minted for its
        // self-reference register and left to the collector.
        let closure = RuntimeClosure {
            function_id: fn_id,
            captures: captures.to_vec(),
        };
        self.heap
            .charge_external_alloc(ClosureTable::alloc_cost(&closure));
        let cid = self.closures.alloc_closure(closure);
        let mut frame = self.frame_from_pool(Some(fn_id), bcfn.reg_count, None, None, None);
        // The recorded path is the whole path: nothing is inherited.
        frame.path = path.iter().copied().collect();
        for (i, &preg) in bcfn.param_regs.iter().enumerate() {
            if let Some(slot) = frame.regs.get_mut(preg as usize) {
                *slot = args[i];
            }
        }
        for (i, &creg) in bcfn.capture_regs.iter().enumerate() {
            if let (Some(slot), Some(cap)) = (frame.regs.get_mut(creg as usize), captures.get(i)) {
                *slot = *cap;
            }
        }
        if let Some(sreg) = bcfn.self_ref_reg
            && let Some(slot) = frame.regs.get_mut(sreg as usize)
        {
            *slot = Value::Closure(cid);
        }
        frame.memo_scope = true;
        self.stack.vm_frames.push(frame);
        let touches = self.stack.begin_trial_touches();
        let rng = *self.rng_state;
        let work = self.memo_work();
        let tracing = std::mem::replace(&mut self.trace.enabled, false);
        let paused = std::mem::replace(&mut self.observations.paused, true);
        let logging = std::mem::replace(&mut self.stack.statics.observes, false);
        let elements = self.trace_elements.then(|| self.element_counts.clone());
        let epoch = self.heap.begin_nested_speculation();
        self.memo_open(fn_id, cid, site, site_ix, &args, Some(Box::new(previous)));
        // A re-execution runs the function, so a call bench counts it.
        self.bench_enter(fn_id, target);
        self.stack.memo.last_reexec_changed = None;
        self.stack.memo.reexecuting += 1;

        let mut failed = false;
        loop {
            if self.stack.vm_frames.len() <= target {
                break;
            }
            match self.step() {
                StepResult::Continue => {}
                StepResult::Complete(_) => break,
                StepResult::Error(_) => {
                    failed = true;
                    break;
                }
            }
        }
        self.stack.memo.reexecuting = self.stack.memo.reexecuting.saturating_sub(1);
        self.heap.end_nested_speculation(epoch);
        if let Some(counts) = elements {
            *self.element_counts = counts;
        }
        self.stack.statics.observes = logging;
        self.observations.paused = paused;
        self.trace.enabled = tracing;
        // Only a native whose row does not say it draws can have moved it.
        *self.rng_state = rng;
        let stopped = std::mem::take(&mut self.stack.memo.trial_stopped);
        if failed {
            self.error_already_annotated = false;
        }
        // The output it emitted is not this frame's: the parent replays or
        // re-runs it. A channel with no length from before is one the trial
        // was the first to emit on.
        fn before(lens: &[(SymbolId, usize)], sym: &SymbolId) -> usize {
            lens.iter().find(|(s, _)| s == sym).map_or(0, |(_, n)| *n)
        }
        for (sym, buf) in self.output_buffers.iter_mut() {
            buf.truncate(before(&out_lens, sym));
        }
        for (sym, origins) in self.emit_origins.iter_mut() {
            origins.truncate(before(&out_lens, sym));
        }
        for (sym, ch) in self.segments.iter_mut() {
            ch.marks.truncate(before(&seg_lens, sym));
        }
        if failed || self.stack.vm_frames.len() > target {
            // Unwind what the unfinished run left. After an error, also stop
            // memoizing for the rest of this run: the parent will re-run and
            // hit the same error in the ordinary way.
            while self.stack.vm_frames.len() > target {
                let f = self.stack.vm_frames.pop().unwrap();
                self.recycle_frame(f);
            }
            self.profile.bench.unwind(target);
            while self
                .stack
                .memo
                .open
                .last()
                .is_some_and(|s| s.depth > target)
            {
                let mut sc = self.stack.memo.open.pop().unwrap();
                if let Some(c) = sc.capture.take() {
                    self.stack.discard_touch_capture(c);
                }
            }
            self.stack.end_trial_touches(touches);
            if !stopped {
                self.stack.memo.poisoned = true;
            }
            self.stack.memo.walk_cost += self.memo_work().saturating_sub(work) as i64;
            return None;
        }
        self.stack.end_trial_touches(touches);
        match self.stack.memo.last_reexec_changed.take() {
            Some(false) => self.stack.memo.get(path).map(|s| s.serial),
            _ => None,
        }
    }

    /// Replay a validated record: splice its output back, re-apply its writes
    /// and its children's in order, keep its state alive through the sweep,
    /// and restore its observations. Returns the cached result.
    ///
    /// A record's output segment already covers its children's output, so
    /// the recursion into children passes `with_output = false` and replays
    /// only their writes and observations.
    fn memo_replay(&mut self, path: &ScopePath, with_output: bool) -> Option<Value> {
        let mut slot = self.stack.memo.take(path)?;
        debug_assert!(slot.pure || !self.in_trial(), "a trial replayed a record that writes");
        slot.visited = self.stack.memo.run();
        for (sym, body) in slot.segments.iter().filter(|_| with_output) {
            let buf = self.output_buffers.entry(*sym).or_default();
            match self.segments.get_mut(sym) {
                // One mark for the whole scope: no value is appended.
                Some(ch) if !self.trace_emit => ch.marks.push(SegMark {
                    at: buf.len(),
                    body: body.clone(),
                }),
                // The buffer stopped being segmented (or emits are being
                // traced) since the record was made: append it flat.
                _ => {
                    body.flatten_into(buf);
                    if self.trace_emit {
                        let len = buf.len();
                        self.emit_origins
                            .entry(*sym)
                            .or_default()
                            .resize_with(len, Default::default);
                    }
                }
            }
        }
        for seg in slot.outputs.iter().filter(|_| with_output) {
            let buf = self.output_buffers.entry(seg.sym).or_default();
            buf.extend_from_slice(&seg.values);
            if self.trace_emit {
                let len = buf.len();
                let origins = self.emit_origins.entry(seg.sym).or_default();
                origins.resize_with(len - seg.values.len(), Default::default);
                match &seg.origins {
                    Some(o) if o.len() == seg.values.len() => origins.extend(o.iter().cloned()),
                    _ => origins.resize_with(len, Default::default),
                }
            }
        }
        for dep in &slot.deps {
            match dep {
                Dep::StateWrite { key, value } => {
                    self.stack.touch_state(key);
                    let old = self.stack.state.insert(key.clone(), *value);
                    self.stack.run_deps.note_state_write(
                        old,
                        *value,
                        false,
                        self.heap,
                        self.closures,
                    );
                }
                Dep::CellWrite { cell, value } => {
                    if self.heap.is_live(Value::Cell(*cell)) {
                        self.heap.cell_write(*cell, *value);
                    }
                }
                Dep::Child { path, .. } => {
                    self.memo_replay(path, false);
                }
                Dep::Command { native, args, key } => {
                    // Issued again, as running the code would, with the
                    // implicit key it was recorded with. Not recorded into
                    // an enclosing scope: its `Child` entry for this record
                    // already covers it.
                    let was = std::mem::replace(&mut self.stack.memo.suppress, true);
                    let was_key = std::mem::replace(&mut self.stack.memo.reissue_key, *key);
                    let _ = self.call_native_fn(*native, args, false, None);
                    self.stack.memo.reissue_key = was_key;
                    self.stack.memo.suppress = was;
                    self.stack.memo.stats.commands += 1;
                }
                Dep::Observed { term, value } if self.observations.enabled => {
                    self.observations.record(*term, *value);
                    // A static segment that is executing writes down
                    // what a replayed scope reports, like the rest.
                    self.stack.statics.note_observation(*term, *value);
                }
                _ => {}
            }
        }
        self.stack.retain_touches(&slot.touches);
        if self.stack.memo.recording() {
            let serial = slot.serial;
            if let Some(p) = self.stack.memo.innermost() {
                p.note(|| Dep::Child {
                    path: path.clone(),
                    serial,
                });
            }
        }
        let result = slot.result;
        self.stack.memo.insert(path.clone(), slot);
        Some(result)
    }
}
