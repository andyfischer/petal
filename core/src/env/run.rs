//! The run/step loop: the shared driver that dispatches to the bytecode VM and
//! the bounded/unbounded/speculative run entry points built on top of it.
//!
//! Split out of `env/mod.rs`; see that module for the `Env` struct and core
//! accessors. Extra imports here are the ones only this cluster needs.

use super::*;

use crate::backend::StepResult;
use crate::backend::bytecode::Vm;
use crate::stack::{PathPart, StackStatus, StatePart};

impl Env {
    /// Run one step of execution, dispatching to the active backend. Both
    /// backends return the same [`StepResult`], so the run loops
    /// ([`run`](Self::run) / [`run_bounded`](Self::run_bounded)) are shared.
    pub fn step(&mut self, stack_id: StackKey) -> Result<StepResult, String> {
        Ok(self.step_n(stack_id, 1)?.0)
    }

    /// How many bytecode instructions execute per `Env`-level dispatch. Each
    /// dispatch pays several map lookups plus VM construction — more than a
    /// typical instruction costs to execute — so the run loops hand the VM a
    /// budget and it runs an inner loop, yielding early for GC, completion,
    /// error, or budget exhaustion. The value only caps how stale the GC check
    /// inside a batch can get relative to `run_bounded` budgets; the VM itself
    /// polls `Heap::should_collect` after every instruction.
    const BYTECODE_BATCH: u64 = 65_536;

    /// Run up to `budget` steps, returning the final [`StepResult`] and the
    /// number of steps consumed. The bytecode VM consumes up to the whole
    /// budget in one dispatch.
    fn step_n(&mut self, stack_id: StackKey, budget: u64) -> Result<(StepResult, u64), String> {
        self.step_bytecode(stack_id, budget)
    }

    /// Run the bytecode VM for up to `budget` instructions. Lowers the program
    /// on first use, pushes the root frame on the first step of a run, then
    /// executes the batch (see [`Vm::run_batch`]).
    fn step_bytecode(
        &mut self,
        stack_id: StackKey,
        budget: u64,
    ) -> Result<(StepResult, u64), String> {
        let ck = self.stacks.get(&stack_id).ok_or("Stack not found")?.context;
        let pid = self.stacks.get(&stack_id).unwrap().program_id;
        self.ensure_bytecode(pid)?;
        // Observed values are ids into *this* context's heap; moving execution
        // to another context invalidates whatever is buffered. Cheap: one
        // `Option<ContextKey>` compare per batch dispatch.
        self.observations.enter_context(ck);
        if self.static_audit.enabled {
            self.static_audit.enter(pid);
        }

        // The hooks of a speculative run apply to the session's fork only.
        let spec = match self.spec.as_mut() {
            Some(active) if active.stack == stack_id => Some(&mut *active.hooks),
            _ => None,
        };
        // A speculative run replays nothing: every call runs, so every
        // override reaches the code that reads it.
        let memo = self.policy.memo && !self.trace.enabled && spec.is_none();
        let bc = &self.bytecode.get(&pid).unwrap().1;
        let program = self.programs.get(&pid).ok_or("Program not found")?;
        let stack = self.stacks.get_mut(&stack_id).unwrap();
        let ctx = self.contexts.get_mut(&ck).ok_or("Context not found")?;

        // A running program's own file reads (host natives that load data or
        // assets) see this Env's layer: `crate::source_fs::current()`.
        let _fs = crate::source_fs::enter(self.modules.source_fs());
        let mut vm = make_vm(
            program,
            bc,
            stack,
            ctx,
            &self.native_fns,
            &self.handle_classes,
            &mut self.symbols,
            &mut self.trace,
            &mut self.observations,
            &mut self.profile,
            memo,
            &mut self.effect_audit,
            &mut self.static_audit,
            spec,
        );
        if !vm.stack.vm_started {
            vm.push_root_frame();
            vm.stack.vm_started = true;
        }
        Ok(vm.run_batch(budget))
    }

    /// Run a program to completion. Tracks which `RuntimeStateKey`s are
    /// touched and sweeps untouched entries from the persistent state map
    /// when the program completes — so per-iteration state for a removed
    /// list item, or a top-level state declaration deleted on hot reload,
    /// is reclaimed instead of leaking.
    pub fn run(&mut self, stack_id: StackKey) -> Result<Value, String> {
        let ck = self.stacks.get(&stack_id).ok_or("Stack not found")?.context;
        if let Some(stack) = self.stacks.get_mut(&stack_id) {
            stack.start_run_tracking();
        }
        // Static values a drag left stale are rebuilt by the first run after
        // it pauses (`Env::set_static_debounce`).
        if self.static_rebuilds_due(stack_id) {
            self.flush_static_rebuilds(stack_id);
        }
        self.begin_run_deps(stack_id, ck);
        // Each run reports its own bindings: clear at the start, so a name the
        // program no longer reaches can't report a value from a previous run.
        self.observations.start_run(ck);
        loop {
            match self.step_n(stack_id, Self::BYTECODE_BATCH)?.0 {
                StepResult::Continue => {
                    if self.ctx(ck).heap.should_collect() {
                        self.collect_garbage(ck);
                    }
                }
                StepResult::Complete(val) => {
                    if let Some(stack) = self.stacks.get_mut(&stack_id) {
                        stack.sweep_untouched_state();
                        stack.memo.sweep();
                    }
                    self.finish_run_deps(stack_id, ck);
                    self.announce_static_audit();
                    return Ok(val);
                }
                StepResult::Error(e) => {
                    // A failed run still has a read-set: re-running it with
                    // the same inputs would fail the same way, so the host
                    // may skip until something it read moves.
                    self.finish_run_deps(stack_id, ck);
                    self.note_static_audit_error(stack_id, &e);
                    return Err(e);
                }
            }
        }
    }

    /// A run ended in an error. Under the static audit's static-only build
    /// that is a finding: the statement that raised was called static.
    fn note_static_audit_error(&mut self, stack_id: StackKey, error: &str) {
        if !self.static_audit.enabled {
            return;
        }
        let ip = self
            .stacks
            .get(&stack_id)
            .and_then(|s| s.vm_frames.first())
            .filter(|f| f.func.is_none())
            .and_then(|f| f.ip.checked_sub(1));
        self.static_audit.raised(ip, error);
        self.announce_static_audit();
    }

    /// Under `PETAL_STATIC_AUDIT`, print the findings the run that just
    /// ended added (see [`crate::static_audit`]).
    fn announce_static_audit(&mut self) {
        if !self.static_audit.enabled {
            return;
        }
        let Some(from) = self.static_audit.unannounced() else { return };
        let report = self.static_audit.report_from(
            from,
            |pid| self.programs.get(&pid),
            &self.native_fns,
            &self.symbols,
        );
        for finding in &report.findings {
            eprintln!("static audit failure: {finding}");
        }
    }

    /// Start the dependency record of a run (see [`crate::run_deps`]).
    fn begin_run_deps(&mut self, stack_id: StackKey, ck: ContextKey) {
        let rng = self.ctx(ck).rng_state;
        // A traced or speculative run reads the clock as a plain float: its
        // readers want the values an instruction computed, not their rates.
        let ramps = self.policy.clock
            && !self.trace.enabled
            && !self.spec.as_ref().is_some_and(|active| active.stack == stack_id);
        if let (Some(stack), Some(ctx)) =
            (self.stacks.get_mut(&stack_id), self.contexts.get_mut(&ck))
        {
            stack.run_deps.set_ramps(ramps);
            stack.begin_run_deps(&mut ctx.heap, rng);
        }
    }

    /// Complete the dependency record of a run that ended.
    fn finish_run_deps(&mut self, stack_id: StackKey, ck: ContextKey) {
        if let (Some(stack), Some(ctx)) = (self.stacks.get_mut(&stack_id), self.contexts.get(&ck)) {
            stack.finish_run_deps(
                &ctx.bindings,
                &ctx.binding_revisions,
                &ctx.heap,
                &ctx.closures,
                ctx.rng_state,
            );
        }
    }

    /// Whether running `stack_id` now could produce a different result from
    /// its last run — and if so, why. `None` means every binding the last run
    /// read still holds the value it read, the run consumed no randomness,
    /// consulted no host data the host has since reported changed, and left every `state` slot as it found it: running
    /// again would reproduce the last run's output exactly, so a host may skip
    /// the frame and keep what it drew.
    ///
    /// Ask *after* binding the frame's inputs and *before* `reset_stack`/`run`.
    /// A stack that has never completed a run always needs one. See
    /// [`crate::run_deps`] for what is tracked and
    /// [`RunReason`](crate::run_deps::RunReason) for the answers.
    pub fn run_needed_reason(&self, stack_id: StackKey) -> Option<crate::run_deps::RunReason> {
        let Some(stack) = self.stacks.get(&stack_id) else {
            return Some(crate::run_deps::RunReason::NoRecord);
        };
        let Some(ctx) = self.contexts.get(&stack.context) else {
            return Some(crate::run_deps::RunReason::NoRecord);
        };
        // A drag paused with rebuilds waiting: the run that makes them.
        if self.static_rebuilds_due(stack_id) {
            return Some(crate::run_deps::RunReason::Forced);
        }
        stack
            .run_deps
            .run_needed(&ctx.bindings, &ctx.binding_revisions, &ctx.heap)
    }

    /// The clock time at which the last run of `stack_id`'s answers to clock
    /// questions (`before(t)`, `phase(p)`) stop holding: when a host that
    /// sleeps until the next event should wake up anyway. `None`: the run
    /// asked none, so only input or host data can make another run needed.
    pub fn next_deadline(&self, stack_id: StackKey) -> Option<f64> {
        self.stacks.get(&stack_id)?.run_deps.next_deadline()
    }

    /// Why the last run of `stack_id` did not settle, for a person: the
    /// `state` write that left its slot different, at its source line with a
    /// snippet. `None` when the run settled, or when what changed was a
    /// `state var` cell or an in-place edit with no single write to name.
    ///
    /// A host that runs an instant to quiescence
    /// (`petal_ui::frame_core::FrameCore::instant`) shows this when the
    /// instant hits its cap: an animation that never lands, or a counter
    /// summed from `dt()`.
    pub fn unsettled_report(&self, stack_id: StackKey) -> Option<String> {
        let stack = self.stacks.get(&stack_id)?;
        if let Some(cell) = stack.run_deps.unsettled_cell() {
            // A `state var`: name it by the slot that holds the cell.
            let names = self.state_key_names(stack.program_id);
            let name = stack
                .state
                .iter()
                .find(|(_, v)| **v == Value::Cell(cell))
                .and_then(|(key, _)| names.get(&key.base).cloned())?;
            return Some(format!("`state var {name}` holds a different value after every run"));
        }
        let term = stack.run_deps.unsettled_at()?;
        let program = self.programs.get(&stack.program_id)?;
        Some(crate::backend::errors::annotate_error(
            program,
            term,
            "this `state` write leaves a different value on every run".to_string(),
            &[],
        ))
    }

    /// Whether the last completed run of `stack_id` read the binding `sym`
    /// as a dependency. A host that sleeps between frames asks this of the
    /// bindings it changes on every frame (its clock, `dt`, a frame count):
    /// a run that read one is needed again on the next frame, whatever the
    /// bindings say right now.
    pub fn last_run_read(&self, stack_id: StackKey, sym: crate::symbol::SymbolId) -> bool {
        self.stacks
            .get(&stack_id)
            .is_some_and(|s| s.run_deps.bindings_read().any(|b| b == sym))
    }

    /// [`run_needed_reason`](Self::run_needed_reason) as a plain yes/no.
    pub fn run_needed(&self, stack_id: StackKey) -> bool {
        self.run_needed_reason(stack_id).is_some()
    }

    /// Ask that the next [`run_needed`](Self::run_needed) answer yes, whatever
    /// the recorded dependencies say. For a host that changed something the
    /// record cannot see: replaced a data provider, edited a document a native
    /// reads, or wants a frame for its own reasons (a debug step). Cleared by
    /// the next run.
    pub fn invalidate_run(&mut self, stack_id: StackKey) {
        if let Some(stack) = self.stacks.get_mut(&stack_id) {
            stack.run_deps.force();
        }
    }

    /// Tell the gate that host-owned data behind a `host_data`-style native
    /// changed. Cheaper than [`invalidate_run`](Self::invalidate_run) when the
    /// host does not know whether the script reads such data: a run that never
    /// called a native that [`note_host_read`](crate::native_fn::PetalCxt::note_host_read)
    /// is unaffected.
    pub fn note_host_data_changed(&mut self, stack_id: StackKey) {
        if let Some(stack) = self.stacks.get_mut(&stack_id) {
            stack.run_deps.note_host_data_changed();
        }
    }

    /// Tell the gate and the memoized scopes that the host data of the
    /// revisioned classes in `classes` changed: a physics step
    /// ([`InputClasses::PHYSICS`](crate::native_fn::InputClasses::PHYSICS)),
    /// a network message applied (`NET`). A scope that read one of them
    /// through a `query` native is valid while its revision holds, and a
    /// scope that read only `HOST_DATA` is not disturbed by it.
    pub fn note_class_changed(
        &mut self,
        stack_id: StackKey,
        classes: crate::native_fn::InputClasses,
    ) {
        if let Some(stack) = self.stacks.get_mut(&stack_id) {
            stack.run_deps.note_class_changed(classes);
        }
    }

    /// Set the revision of the revisioned classes in `classes` on `stack_id`
    /// to `revision` (a fingerprint of the class's state), instead of
    /// bumping it: the frame's camera
    /// ([`InputClasses::CAMERA`](crate::native_fn::InputClasses::CAMERA)),
    /// which a host resets at the start of every run and a run sets again,
    /// reads as unchanged when the run sets it to what it was before. See
    /// [`RunDeps::set_class_revision`](crate::run_deps::RunDeps::set_class_revision).
    pub fn set_class_revision(
        &mut self,
        stack_id: StackKey,
        classes: crate::native_fn::InputClasses,
        revision: u64,
    ) {
        if let Some(stack) = self.stacks.get_mut(&stack_id) {
            stack.run_deps.set_class_revision(classes, revision);
        }
    }

    /// The dependency record of `stack_id`'s most recent run, for hosts and
    /// tools that want more than the yes/no (which bindings were read, whether
    /// host data was consulted).
    pub fn run_deps(&self, stack_id: StackKey) -> Option<&crate::run_deps::RunDeps> {
        self.stacks.get(&stack_id).map(|s| &s.run_deps)
    }

    /// Whether runs memoize user-function calls right now: the
    /// [`RunPolicy::memo`](crate::policy::RunPolicy::memo) switch,
    /// unless the `explain` trace is on — a trace of a replayed scope would
    /// have no instructions in it, and the tools reading it want every one.
    pub fn memo_enabled(&self) -> bool {
        self.policy.memo && !self.trace.enabled
    }

    /// Honour (`true`, the default) or ignore the compile-time memo hints of
    /// the dependency classes on `stack_id`
    /// (`crate::backend::bytecode::memo_hints`): which calls never open a
    /// scope, which skip comparing static arguments, which constant calls
    /// replay unchecked. Off, every call is treated as the runtime alone
    /// would; the reference a test holds the hinted run to.
    pub fn set_memo_hints(&mut self, stack_id: StackKey, on: bool) {
        if let Some(stack) = self.stacks.get_mut(&stack_id) {
            stack.memo.no_hints = !on;
        }
    }

    /// What memoizing has been worth on this stack, as text: the totals, then
    /// the call sites it did the most for and to
    /// ([`MemoTable::site_report`](crate::memo::MemoTable::site_report)). In
    /// instructions, not time; `docs/internals/memo-scopes.md` has the units.
    pub fn memo_report(&self, stack_id: StackKey) -> String {
        use std::fmt::Write;
        let Some(stack) = self.stacks.get(&stack_id) else {
            return String::new();
        };
        let Some(program) = self.programs.get(&stack.program_id) else {
            return String::new();
        };
        let m = &stack.memo.stats;
        let mut out = format!(
            "memo: {} replayed, {} recorded, {} had an effect, {} too small, {} checks failed, {} trials ({} cut off), {} ran with their site asleep\n",
            m.hits, m.records, m.effectful, m.inlined, m.misses, m.reexecs, m.cutoffs, m.cold + m.tiny,
        );
        let mut sites = stack.memo.site_report();
        sites.sort_by_key(|(f, site, t, _)| (std::cmp::Reverse((t.saved - t.spent).abs()), f.0, *site));
        let _ = writeln!(out, "  {:>12} {:>12} {:>9} {:>9} {:>9}  call", "saved", "spent", "replayed", "ran open", "asleep");
        for (f, _, t, asleep) in sites.iter().take(25) {
            let name = program.functions[f.0 as usize].name.as_deref().unwrap_or("<fn>");
            let _ = writeln!(
                out,
                "  {:>12} {:>12} {:>9} {:>9} {:>9}  {name}{}",
                t.saved, t.spent, t.hits, t.scopes, t.asleep,
                if *asleep { " (asleep)" } else { "" },
            );
        }
        if sites.len() > 25 {
            let _ = writeln!(out, "  and {} more call sites", sites.len() - 25);
        }
        out
    }

    /// The memo counters of `stack_id`'s table (hits, misses, records, …),
    /// cumulative since the stack was created.
    pub fn memo_stats(&self, stack_id: StackKey) -> Option<crate::memo::MemoStats> {
        self.stacks.get(&stack_id).map(|s| s.memo.stats)
    }

    /// `stack_id`'s record template counters (`crate::record_template`).
    pub fn record_template_stats(&self, stack_id: StackKey) -> Option<crate::record_template::TemplateStats> {
        self.stacks.get(&stack_id).map(|s| s.statics.templates.stats)
    }

    /// `stack_id`'s enum-data revision: bumped when a run publishes constant
    /// data for a variant that differs from what the run before published
    /// (see [`Stack::enum_data_revision`](crate::stack::Stack)). Constant
    /// data leaves it where it is, run after run.
    pub fn enum_data_revision(&self, stack_id: StackKey) -> Option<u64> {
        self.stacks.get(&stack_id).map(|s| s.enum_data_revision)
    }

    /// How many scope records `stack_id`'s table holds.
    pub fn memo_slots(&self, stack_id: StackKey) -> usize {
        self.stacks.get(&stack_id).map_or(0, |s| s.memo.len())
    }

    /// Run a program for at most `max_steps` evaluation steps.
    ///
    /// The bounded counterpart to [`run`](Self::run), for in-process hosts that
    /// must keep control of the thread — e.g. an editor driving Petal-scripted
    /// panels at ~60fps, where a runaway script (`while true`) would otherwise
    /// hang the UI on the main thread. Returns [`RunOutcome::Done`] with the
    /// program's value if it completes within the budget, or
    /// [`RunOutcome::Yielded`] (carrying the number of steps actually consumed)
    /// if the budget is exhausted first.
    ///
    /// A yielded stack is left runnable: call `run_bounded` again to resume it
    /// from exactly where it stopped (e.g. on the next frame), or give up and
    /// [`reset_stack`](Self::reset_stack) / report an error to the user. Because
    /// resumption re-enters the same eval loop, splitting a run across many
    /// `run_bounded` calls produces the same result as a single [`run`](Self::run).
    ///
    /// Run-state tracking (which drives the untouched-state sweep, see
    /// [`run`](Self::run)) is started once when a fresh or `reset` stack first
    /// enters here, and the sweep happens only on completion — so a resumed run
    /// tracks the same key set a single uninterrupted run would.
    pub fn run_bounded(
        &mut self,
        stack_id: StackKey,
        max_steps: u64,
    ) -> Result<RunOutcome, String> {
        let ck = self.stacks.get(&stack_id).ok_or("Stack not found")?.context;

        // Start run tracking only on a fresh entry, not when resuming a
        // previously-yielded run (which would clear the touched-key set and
        // defeat the sweep). reset_stack/create_stack leave the stack `Ready`.
        let mut fresh_entry = false;
        if let Some(stack) = self.stacks.get_mut(&stack_id)
            && matches!(stack.status, StackStatus::Ready)
        {
            stack.start_run_tracking();
            stack.status = StackStatus::Running;
            fresh_entry = true;
        }
        if fresh_entry {
            self.begin_run_deps(stack_id, ck);
        }
        // Observations follow the same fresh-entry rule, and for the same
        // reason: a resume is the *middle* of one run, so clearing here would
        // discard everything observed before the yield. A host driving a frame
        // in small budgets (an editor at 60fps) takes the resume path on nearly
        // every call.
        if fresh_entry {
            self.observations.start_run(ck);
        }

        let mut steps = 0;
        while steps < max_steps {
            let budget = (max_steps - steps).min(Self::BYTECODE_BATCH);
            let (result, consumed) = self.step_n(stack_id, budget)?;
            steps += consumed;
            match result {
                StepResult::Continue => {
                    if self.ctx(ck).heap.should_collect() {
                        self.collect_garbage(ck);
                    }
                }
                StepResult::Complete(val) => {
                    if let Some(stack) = self.stacks.get_mut(&stack_id) {
                        stack.sweep_untouched_state();
                        stack.memo.sweep();
                        stack.status = StackStatus::Complete(val);
                    }
                    self.finish_run_deps(stack_id, ck);
                    self.announce_static_audit();
                    return Ok(RunOutcome::Done(val));
                }
                StepResult::Error(e) => {
                    if let Some(stack) = self.stacks.get_mut(&stack_id) {
                        stack.status = StackStatus::Error(e.clone());
                    }
                    self.finish_run_deps(stack_id, ck);
                    self.note_static_audit_error(stack_id, &e);
                    return Err(e);
                }
            }
        }
        Ok(RunOutcome::Yielded { steps })
    }

    /// Run a program from source directly (convenience method)
    pub fn run_source(&mut self, source: &str) -> Result<Value, String> {
        let pid = self.load_program(source)?;
        let sid = self.create_stack(pid)?;
        self.run(sid)
    }

    /// Call a top-level Petal function by name on an already-run stack,
    /// returning its result. The program must have been `run` at least once so
    /// its top-level functions are defined; the captured function table is
    /// refreshed on every run and dropped on `transfer_state`.
    ///
    /// This is the host-facing alternative to the "re-run the whole program
    /// and capture a side effect in a thread-local" pattern: it invokes one
    /// named function with `args` and hands back the return `Value` directly.
    /// Any heap `Value` passed in `args` must already live on this Env's heap.
    ///
    /// Note on state: a top-level `state` variable referenced inside a function
    /// is captured into its closure by value when the program runs, so a called
    /// function observes that variable as of the last `run` and cannot write it
    /// back into the persistent state map. To feed fresh state into a call, pass
    /// it through `args`, or `run`/`transfer_state` again to recapture.
    ///
    /// A host call runs with no caller frame, so the function's own `state`
    /// declarations are keyed under a root path derived from the name called
    /// (docs/internals/state-call-paths.md §2.5): repeated host calls of one function
    /// share their slots with each other, but not with any in-program call of
    /// the same function. The workaround, as always, is a top-level `state var`.
    ///
    /// The error is a string; [`call_function_diag`](Self::call_function_diag)
    /// is the same call with a typed error that tells "no such function"
    /// apart from "it ran and failed".
    pub fn call_function(
        &mut self,
        stack_id: StackKey,
        name: &str,
        args: &[Value],
    ) -> Result<Value, String> {
        self.call_function_diag(stack_id, name, args)
            .map_err(String::from)
    }

    /// [`call_function`](Self::call_function) with a typed
    /// [`CallError`](crate::error::CallError): a host calling an optional
    /// hook (`on_key`, `update`) matches
    /// [`FunctionNotFound`](crate::error::CallError::FunctionNotFound) instead
    /// of sniffing the message. Whether a function exists can also be asked
    /// up front with [`has_function`](Self::has_function).
    pub fn call_function_diag(
        &mut self,
        stack_id: StackKey,
        name: &str,
        args: &[Value],
    ) -> Result<Value, crate::error::CallError> {
        self.call_function_named(stack_id, name, args, &[])
    }

    /// [`call_function_diag`](Self::call_function_diag) with some arguments
    /// given by parameter name, which is how a host calls a function with a
    /// record of arguments (a JSON object from a tool call, say).
    ///
    /// `arg_names` is parallel to `args` — `None` for a positional argument,
    /// and every positional one before every named one, as in a written call
    /// `f(1, y: 2)` — or empty when nothing is named. Binding is the
    /// language's own: a parameter with a default may be left out, and an
    /// unknown name, a parameter given twice or a required one missing is a
    /// [`Runtime`](crate::error::CallError::Runtime) error naming it.
    pub fn call_function_named(
        &mut self,
        stack_id: StackKey,
        name: &str,
        args: &[Value],
        arg_names: &[Option<&str>],
    ) -> Result<Value, crate::error::CallError> {
        let callable = self.host_function(stack_id, name)?;
        self.call_host(stack_id, callable, args, arg_names, host_call_site(name), &[])
    }

    /// The top-level function `name` of a stack, as a host call finds it.
    fn host_function(&self, stack_id: StackKey, name: &str) -> Result<Value, crate::error::CallError> {
        use crate::error::CallError;
        let stack = self.stacks.get(&stack_id).ok_or(CallError::StackNotFound)?;
        stack.functions.get(name).copied().ok_or_else(|| CallError::FunctionNotFound {
            name: name.to_string(),
        })
    }

    /// [`call_function`](Self::call_function) with its state under `parts`:
    /// the call's `state` (and that of everything it calls) is keyed under
    /// `[host root of name, ...parts]`, so a host driving a function once per
    /// row (a native table, a tree view) gives each row its own slots,
    /// following the row when rows reorder if the parts are keys:
    ///
    /// ```
    /// # use petal::{env::Env, stack::StatePart, value::Value};
    /// let mut env = Env::new();
    /// let pid = env.load_program("fn row(x)\n  state n = 0\n  n += 1\n  n\nend").unwrap();
    /// let sid = env.create_stack(pid).unwrap();
    /// env.run(sid).unwrap();
    /// let a = [StatePart::key("row:1")];
    /// let b = [StatePart::key("row:2")];
    /// assert_eq!(env.call_function_at(sid, "row", &[Value::Nil], &a).unwrap(), Value::Int(1));
    /// assert_eq!(env.call_function_at(sid, "row", &[Value::Nil], &a).unwrap(), Value::Int(2));
    /// assert_eq!(env.call_function_at(sid, "row", &[Value::Nil], &b).unwrap(), Value::Int(1));
    /// ```
    ///
    /// Slots under a name called this way are the host's to manage: the
    /// run-end sweep leaves them alone (a host-driven call is not part of a
    /// run, so a row not drawn this run is not a row that is gone). Drop them
    /// with [`clear_state_under`](Self::clear_state_under) and
    /// [`keep_state_under`](Self::keep_state_under); read them with
    /// [`state_under`](Self::state_under). Two calls with equal parts share
    /// their slots; [`begin_keyed`](Self::begin_keyed) refuses that.
    pub fn call_function_at(
        &mut self,
        stack_id: StackKey,
        name: &str,
        args: &[Value],
        parts: &[StatePart],
    ) -> Result<Value, String> {
        let callable = self.host_function(stack_id, name)?;
        self.call_host_at(stack_id, name, callable, args, parts)
    }

    /// [`call_function_at`](Self::call_function_at) for a function value the
    /// host holds (a callback it was handed). `scope` names the host scope
    /// its state lives under, as the function's name does for
    /// `call_function_at`: pass the same `scope` to
    /// [`state_under`](Self::state_under) and friends. A `scope` equal to a
    /// top-level function's name shares that function's host root.
    pub fn call_closure_at(
        &mut self,
        stack_id: StackKey,
        scope: &str,
        callable: Value,
        args: &[Value],
        parts: &[StatePart],
    ) -> Result<Value, String> {
        self.call_host_at(stack_id, scope, callable, args, parts)
    }

    fn call_host_at(
        &mut self,
        stack_id: StackKey,
        scope: &str,
        callable: Value,
        args: &[Value],
        parts: &[StatePart],
    ) -> Result<Value, String> {
        let root = host_call_site(scope);
        let stack = self.stacks.get_mut(&stack_id).ok_or("Stack not found")?;
        stack.host_roots.insert(root);
        for p in parts {
            if let (PathPart::Key(h), Some(label)) = (p.part, &p.label) {
                stack.loop_key_labels.entry(h).or_insert_with(|| label.clone());
            }
        }
        let path: smallvec::SmallVec<[PathPart; 4]> = parts.iter().map(|p| p.part).collect();
        self.call_host(stack_id, callable, args, &[], root, &path)
            .map_err(String::from)
    }

    /// The `state` slots under host scope `scope` (a function name given to
    /// [`call_function_at`](Self::call_function_at), or a `scope` given to
    /// [`call_closure_at`](Self::call_closure_at)) and `parts`, for
    /// inspectors and tests: each slot's declaration name (`n`, or `?` for
    /// one the program no longer declares) and value, a `state var`'s cell
    /// read through. Slots of nested calls and loops under that place are
    /// listed too, under their own declaration's name. Sorted by name.
    pub fn state_under(&self, stack_id: StackKey, scope: &str, parts: &[StatePart]) -> Vec<(String, Value)> {
        let Some(stack) = self.stacks.get(&stack_id) else {
            return Vec::new();
        };
        let names = self.state_key_names(stack.program_id);
        let prefix = host_prefix(scope, parts);
        let mut out: Vec<(String, Value)> = stack
            .state
            .iter()
            .filter(|(k, _)| k.path.starts_with(&prefix))
            .map(|(k, v)| {
                let name = names.get(&k.base).cloned().unwrap_or_else(|| "?".to_string());
                let v = match *v {
                    Value::Cell(c) => self.heap().cell_read(c),
                    v => v,
                };
                (name, v)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Drop every `state` slot under host scope `scope` and `parts` now (a
    /// row was deleted), rather than waiting for
    /// [`keep_state_under`](Self::keep_state_under). Returns how many were
    /// dropped.
    pub fn clear_state_under(&mut self, stack_id: StackKey, scope: &str, parts: &[StatePart]) -> usize {
        let prefix = host_prefix(scope, parts);
        let Some(stack) = self.stacks.get_mut(&stack_id) else {
            return 0;
        };
        let before = stack.state.len();
        stack.state.retain(|k, _| !k.path.starts_with(&prefix));
        let dropped = before - stack.state.len();
        if dropped > 0 {
            self.invalidate_run(stack_id);
        }
        dropped
    }

    /// The host's version of the run-end sweep for host scope `scope`: drop
    /// every slot under it whose parts do not start with one of `live`. A
    /// host-driven call is not part of a run, so only the host knows which
    /// rows are gone; it says which are live, as a keyed loop does
    /// implicitly. Returns how many slots were dropped.
    pub fn keep_state_under(&mut self, stack_id: StackKey, scope: &str, live: &[Vec<StatePart>]) -> usize {
        let root = PathPart::Call(host_call_site(scope));
        let live: Vec<Vec<PathPart>> =
            live.iter().map(|ps| ps.iter().map(|p| p.part).collect()).collect();
        let Some(stack) = self.stacks.get_mut(&stack_id) else {
            return 0;
        };
        let before = stack.state.len();
        stack.state.retain(|k, _| match k.path.split_first() {
            Some((first, rest)) if *first == root => live.iter().any(|l| rest.starts_with(l)),
            _ => true,
        });
        let dropped = before - stack.state.len();
        if dropped > 0 {
            self.invalidate_run(stack_id);
        }
        dropped
    }

    /// Start a host "pass" (one drawing of a table's rows, say) whose
    /// [`KeyedPass::call_at`] refuses a second call with the same scope and
    /// parts, with a keyed loop's wording: the two would share their state.
    pub fn begin_keyed(&mut self, stack_id: StackKey) -> KeyedPass<'_> {
        KeyedPass { env: self, stack_id, seen: std::collections::HashSet::new() }
    }

    /// Run `callable` from the host on `stack_id`, under the path
    /// `[Call(site), ...parts]`.
    fn call_host(
        &mut self,
        stack_id: StackKey,
        callable: Value,
        args: &[Value],
        arg_names: &[Option<&str>],
        site: u64,
        parts: &[PathPart],
    ) -> Result<Value, crate::error::CallError> {
        use crate::error::CallError;
        let stack = self
            .stacks
            .get(&stack_id)
            .ok_or(CallError::StackNotFound)?;
        let ck = stack.context;
        let pid = stack.program_id;
        self.ensure_bytecode(pid).map_err(CallError::Runtime)?;
        self.observations.enter_context(ck);
        if self.static_audit.enabled {
            self.static_audit.enter(pid);
        }

        let bc = &self.bytecode.get(&pid).unwrap().1;
        let program = self
            .programs
            .get(&pid)
            .ok_or_else(|| CallError::Runtime("Program not found".into()))?;
        let stack = self.stacks.get_mut(&stack_id).unwrap();
        let ctx = self
            .contexts
            .get_mut(&ck)
            .ok_or_else(|| CallError::Runtime("Context not found".into()))?;

        // A call that fails stops where it failed, with its frames still
        // pushed (a run is the same, and the next run's reset clears them).
        // Nothing resets between two host calls, so they are dropped here:
        // left in place they would sit under every later call, be listed in
        // its stack trace, and count against its depth limit.
        let base_depth = stack.vm_frames.len();
        // Nor is any synchronous call or builtin callback in flight between
        // two host calls: one left recorded can only be from a call unwound
        // past its restore (a panic the C bridge caught), and would make the
        // function's `state` an error inside a callback it is not in.
        stack.sync_depth = 0;
        stack.callback = None;

        // A host call runs outside any frame's run: nothing it does is
        // recorded into a scope, and nothing is replayed for it.
        // A running program's own file reads (host natives that load data or
        // assets) see this Env's layer: `crate::source_fs::current()`.
        let _fs = crate::source_fs::enter(self.modules.source_fs());
        let result = make_vm(
            program,
            bc,
            stack,
            ctx,
            &self.native_fns,
            &self.handle_classes,
            &mut self.symbols,
            &mut self.trace,
            &mut self.observations,
            &mut self.profile,
            false,
            &mut self.effect_audit,
            &mut self.static_audit,
            None,
        )
        .call_closure_sync_named_at(callable, args, arg_names, site, parts);
        if result.is_err()
            && let Some(stack) = self.stacks.get_mut(&stack_id)
        {
            stack.vm_frames.truncate(base_depth);
            stack.last_pop_result = None;
        }
        // The call may have written state the next run reads; the run's
        // dependency record cannot tell, so the next frame must run.
        self.invalidate_run(stack_id);
        result.map_err(CallError::Runtime)
    }

    /// The parameters of the top-level function [`call_function`](Self::call_function)
    /// would call, as its source declares them: what a host needs to check or
    /// convert arguments that arrive loosely typed (JSON). `None` when there
    /// is no such function, or it has no single declaration to read (an
    /// overload set, a builtin). A parameter's `ty` is `None` when it has no
    /// annotation or the program has no source text.
    pub fn function_params(&self, stack_id: StackKey, name: &str) -> Option<Vec<FunctionParam>> {
        let stack = self.stacks.get(&stack_id)?;
        let Value::Closure(cid) = stack.functions.get(name).copied()? else {
            return None;
        };
        let ctx = self.contexts.get(&stack.context)?;
        let program = self.programs.get(&stack.program_id)?;
        let fid = ctx.closures.closure(cid).function_id;
        let def = program.functions.get(fid.0 as usize)?;
        let meta = program.introspect.meta(program, fid);
        let required = def.required_params();
        Some(
            def.params
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let pm = meta.as_ref().and_then(|m| m.params.get(i));
                    FunctionParam {
                        name: name.clone(),
                        ty: pm.and_then(|p| p.ty.clone()),
                        has_default: i >= required,
                        default_source: pm.and_then(|p| p.default_source.clone()),
                    }
                })
                .collect(),
        )
    }

    /// Whether [`call_function`](Self::call_function) would find a top-level
    /// function named `name` on this stack — i.e. the stack's last run
    /// defined it. `false` for an unknown stack.
    pub fn has_function(&self, stack_id: StackKey, name: &str) -> bool {
        self.stacks
            .get(&stack_id)
            .is_some_and(|s| s.functions.contains_key(name))
    }

    /// Run one frame without disturbing the source execution at all.
    ///
    /// Implemented on top of `fork_execution`: fork the stack into an isolated
    /// context, run the fork, return its result, then drop the fork. Because the
    /// fork owns its own heap and registries (including a *fresh* output sink),
    /// nothing about the source is touched — not its state, not its heap
    /// objects, and not its print output. (The previous snapshot/restore
    /// implementation left the source stack reset and leaked the speculative
    /// run's print output into the shared buffer; the fork-based version does
    /// neither.) The fork's own side effects are discarded when it is dropped.
    ///
    /// Nor is the host: the fork is a
    /// [`set_speculative`](Self::set_speculative) one, so a native whose
    /// effect would escape it is not called, stdout stays silent, and the
    /// Env-wide recorders (trace, observations, profile) are put aside for
    /// the run.
    pub fn run_speculative(&mut self, stack_id: StackKey) -> Result<Value, String> {
        let fork = self.fork_execution(stack_id)?;
        let recorders = self.put_recorders_aside();
        let result = self
            .set_speculative(fork)
            .and_then(|()| self.reset_stack(fork))
            .and_then(|()| self.run(fork));
        self.put_recorders_back(recorders);
        self.drop_fork(fork);
        result
    }
}

/// One parameter of a function, as declared (see [`Env::function_params`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionParam {
    pub name: String,
    /// The type annotation's name exactly as written (`float`, `Kind`).
    pub ty: Option<String>,
    /// Whether a call may leave the parameter out.
    pub has_default: bool,
    /// The source text of the default expression.
    pub default_source: Option<String>,
}

/// The root path part for a host-invoked function (`Env::call_function`).
/// Derived from the name the host asked for, so every host call of one function
/// lands on the same slots; the `host ` marker (a space cannot appear in an
/// identifier) keeps it disjoint from every compiled callsite id.
pub(super) fn host_call_site(name: &str) -> u64 {
    crate::compiler::Compiler::hash_state_name(&format!("host {name}"))
}

/// The path a host call under `scope` and `parts` runs on.
fn host_prefix(scope: &str, parts: &[StatePart]) -> Vec<PathPart> {
    std::iter::once(PathPart::Call(host_call_site(scope)))
        .chain(parts.iter().map(|p| p.part))
        .collect()
}

/// A host pass of [`Env::call_function_at`] calls that refuses a repeated
/// place: see [`Env::begin_keyed`].
pub struct KeyedPass<'e> {
    env: &'e mut Env,
    stack_id: StackKey,
    seen: std::collections::HashSet<Vec<PathPart>>,
}

impl KeyedPass<'_> {
    /// [`Env::call_function_at`], refusing parts this pass already called
    /// `name` under.
    pub fn call_at(&mut self, name: &str, args: &[Value], parts: &[StatePart]) -> Result<Value, String> {
        if !self.seen.insert(host_prefix(name, parts)) {
            let shown: Vec<String> = parts
                .iter()
                .map(|p| match (&p.label, p.part) {
                    (Some(l), _) => l.clone(),
                    (None, PathPart::Index(i)) => format!("#{i}"),
                    (None, other) => format!("{other:?}"),
                })
                .collect();
            return Err(format!(
                "Duplicate host key {}: two calls of `{name}` in one keyed pass have the same \
                 key, so they would share their `state`",
                shown.join(", ")
            ));
        }
        self.env.call_function_at(self.stack_id, name, args, parts)
    }

    /// [`Env::call_closure_at`], refusing a repeated scope and parts.
    pub fn call_closure_at(
        &mut self,
        scope: &str,
        callable: Value,
        args: &[Value],
        parts: &[StatePart],
    ) -> Result<Value, String> {
        if !self.seen.insert(host_prefix(scope, parts)) {
            return Err(format!(
                "Duplicate host key: two calls under `{scope}` in one keyed pass have the same \
                 key, so they would share their `state`"
            ));
        }
        self.env.call_closure_at(self.stack_id, scope, callable, args, parts)
    }
}

/// Bundle `Env`'s runtime borrows into a [`Vm`] for one dispatch. The borrows
/// come from disjoint fields of `Env` (plus the resolved program / bytecode /
/// stack / context), so the caller splits them out before calling. Both run
/// paths — [`Env::step_bytecode`] and [`Env::call_function`] — construct an
/// identical VM this way.
#[allow(clippy::too_many_arguments)] // one borrow per disjoint field of `Env`
pub(super) fn make_vm<'a>(
    program: &'a Program,
    bc: &'a BytecodeProgram,
    stack: &'a mut Stack,
    ctx: &'a mut ExecutionContext,
    native_fns: &'a NativeFnTable,
    handle_classes: &'a [HandleClass],
    symbols: &'a mut SymbolTable,
    trace: &'a mut TraceBuffer,
    observations: &'a mut Observations,
    profile: &'a mut crate::profile::VmProfile,
    memo: bool,
    audit: &'a mut crate::effect_audit::EffectAudit,
    static_audit: &'a mut crate::static_audit::StaticAudit,
    spec: Option<&'a mut crate::backend::bytecode::vm::spec::SpecHooks>,
) -> Vm<'a> {
    // Read the Copy fields before splitting `ctx`'s fields into disjoint borrows.
    let trace_emit = ctx.trace_emit;
    // A speculative run that records some element sites' elements needs
    // them numbered as a traced run numbers them.
    let trace_elements = ctx.trace_elements || spec.as_deref().is_some_and(|s| !s.elements.is_empty());
    // An element a memo replay hands back was built by another call, maybe
    // from another call site: its recorded origin would be wrong for this
    // one. Element tracing re-runs every call instead.
    let memo = memo && !trace_elements;
    // One flag standing for "some per-instruction hook is armed" (see `Vm::hooks`).
    let hooks = trace.enabled || observations.enabled || profile.enabled || spec.is_some();
    // The profiler charges allocations to the line that made them, from the
    // heap's per-kind counts: they are counted while it is on, and attributed
    // from the start of this run (`VmProfile::begin_run`).
    if profile.enabled {
        if !ctx.heap.alloc_stats().enabled() {
            ctx.heap.alloc_stats_mut().set_enabled(true);
        }
        profile.begin_run();
    }
    // The stack's enum table is the one for this lowering's layout: a pointer
    // comparison, except on the first dispatch after a load or a reload.
    stack.enums.sync(&bc.enum_layout, &mut ctx.heap);
    // Likewise the static values: two comparisons unless the lowering or a
    // literal changed under the stack, and then it starts empty.
    stack.statics.sync(&bc.statics, program.constants.revision());
    stack.statics.set_check(static_audit.check_kept);
    stack.statics.set_check_announced(static_audit.announce_check);
    stack.statics.templates.set_enabled(!static_audit.templates_off);
    Vm {
        program,
        bc,
        stack,
        heap: &mut ctx.heap,
        closures: &mut ctx.closures,
        native_fns,
        handle_classes,
        output: &mut ctx.output,
        symbols,
        output_buffers: &mut ctx.output_buffers,
        segments: &mut ctx.segments,
        trace_emit,
        emit_origins: &mut ctx.emit_origins,
        trace_elements,
        element_origins: &mut ctx.element_origins,
        element_counts: &mut ctx.element_counts,
        bindings: &mut ctx.bindings,
        binding_revisions: &ctx.binding_revisions,
        counters: &mut ctx.counters,
        rng_state: &mut ctx.rng_state,
        noise_seed: &mut ctx.noise_seed,
        echo: ctx.echo,
        trace,
        observations,
        profile,
        hooks,
        error_already_annotated: false,
        memo,
        audit,
        static_audit,
        expects: &mut ctx.expects,
        spec,
    }
}
