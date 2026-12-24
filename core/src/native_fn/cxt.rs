//! [`PetalCxt`], the handle a native is called with: its arguments, its
//! results, the heap and the host.

use std::collections::HashMap;

use smallvec::SmallVec;

use crate::handle::{HandleClass, HandleClassId, HandleVal};
use crate::heap::Heap;
use crate::symbol::{SymbolId, SymbolTable};
use crate::value::Value;

use super::InputClasses;

/// The handle passed to native functions, providing access to arguments,
/// result pushing, output, and heap.
pub struct PetalCxt<'a> {
    pub(crate) args: &'a [Value],
    pub(crate) heap: &'a mut Heap,
    pub(crate) output: &'a mut Vec<String>,
    pub(crate) symbols: &'a mut SymbolTable,
    pub(crate) output_buffers: &'a mut HashMap<SymbolId, Vec<Value>>,
    /// Whether emits record their call site (copied from the owning
    /// `ExecutionContext`). Gates the push in [`push_output`](Self::push_output).
    pub(crate) trace_emit: bool,
    /// The owning context's call-site attribution for buffered output, borrowed
    /// so [`push_output`](Self::push_output) can stamp this call's
    /// [`origin`](Self::origin) onto the value it emits while `trace_emit` is on.
    /// See [`crate::execution_context::ExecutionContext::emit_origins`].
    pub(crate) emit_origins: &'a mut HashMap<SymbolId, Vec<crate::execution_context::EmitSite>>,
    /// The call chain that reached this native — its own call site, then the
    /// return address of each enclosing call, innermost first. Built by the VM
    /// only while `trace_emit` is on, and copied onto each value this call
    /// emits. Empty otherwise.
    pub(crate) emit_chain: &'a [crate::program::TermId],
    /// The owning context's recorded expectations ([`crate::expect`]), where
    /// `expect` and its kin put a failure and where a native asks to suspend.
    pub(crate) expects: &'a mut crate::expect::ExpectLog,
    /// The running program, for turning [`origin`](Self::origin) into a file
    /// and a line ([`call_location`](Self::call_location)).
    pub(crate) program: &'a crate::program::Program,
    /// How many synchronous closure calls (a `map` callback) enclose this
    /// call. A call inside one cannot suspend: its frames are on the native
    /// stack.
    pub(crate) sync_depth: u32,
    pub(crate) bindings: &'a mut HashMap<SymbolId, Value>,
    pub(crate) binding_revisions: &'a HashMap<SymbolId, u64>,
    /// The running stack's dependency record (see [`crate::run_deps`]),
    /// borrowed so a binding read is noted and a host-data native can declare
    /// itself ([`note_host_read`](Self::note_host_read)).
    pub(crate) run_deps: &'a mut crate::run_deps::RunDeps,
    pub(crate) counters: &'a mut HashMap<SymbolId, u64>,
    /// Per-run xorshift64* PRNG state, borrowed from the owning
    /// `ExecutionContext` so the RNG builtins advance that context's stream.
    pub(crate) rng_state: &'a mut u64,
    /// Per-run Perlin-noise seed, borrowed from the owning `ExecutionContext`.
    pub(crate) noise_seed: &'a mut u64,
    /// The call site (`TermId`) of the instruction invoking this native, when
    /// known: what [`call_location`](Self::call_location) resolves. `None`
    /// when the caller has no origin term to attribute.
    pub(crate) origin: Option<crate::program::TermId>,
    /// Whether `print` echoes to real stdout. False for speculative forks so
    /// their output stays captured in the buffer instead of leaking to stdout.
    pub(crate) echo: bool,
    pub(crate) handle_classes: &'a [HandleClass],
    /// What the native pushed. Inline for the one or two values every
    /// native but a handful returns, so a call allocates nothing for them.
    pub(crate) results: SmallVec<[Value; 2]>,
    /// When true, the caller (the bytecode VM, under `OptFlags::in_place_mutation`)
    /// has proven this call's container argument is uniquely owned and
    /// non-escaping, so a mutating builtin (`append`, `drop_last`, `set`, …) may
    /// mutate the backing store in place and reuse its id instead of cloning.
    /// Always false with optimizations off (the clone-and-alloc baseline).
    pub(crate) in_place: bool,
    /// A speculative run's tap (`crate::backend::bytecode::vm::spec`): where
    /// random draws come from and where emits are recorded. `None` in every
    /// other run.
    pub(crate) spec: Option<&'a mut crate::backend::bytecode::vm::spec::SpecTap>,
    /// While a speculative call (`speculate`) runs, its log of the run's
    /// contained effects: the writers below (`print`, the random stream, the
    /// noise seed, `push_output`, the counters) note what they are about to
    /// change the first time, for the call to put back. `None` otherwise.
    pub(crate) speculation: Option<&'a mut crate::backend::bytecode::vm::speculate::SpecSaves>,
    /// Where this call's implicit key comes from ([`call_key`](Self::call_key)).
    pub(crate) key: CallKeySource<'a>,
    /// The implicit key the native asked for, if it asked: the VM records it
    /// with a command a memoized scope will re-issue, and gives up on a
    /// scope whose probe read it (a probe is re-evaluated with no call path).
    pub(crate) key_taken: Option<u64>,
}

/// Where a native call's implicit key comes from (see
/// [`PetalCxt::call_key`]).
#[derive(Clone, Copy)]
pub(crate) enum CallKeySource<'a> {
    /// The call has none: it runs in a higher-order builtin's callback (every
    /// element would get the same key), or nothing made it from a call.
    None,
    /// Computed from the live frame stack on request, so a native that does
    /// not ask pays nothing.
    Frames(&'a [crate::backend::bytecode::vm::VmFrame]),
    /// Fixed: a command re-issued by a memo replay gets the key its call was
    /// recorded with.
    Fixed(u64),
}

impl<'a> PetalCxt<'a> {
    /// This call's **implicit key** (retained scene output, L8): a hash of the
    /// call path the call is made on (the `[Call(site) | Index(i) | Key(h)]`
    /// parts that key `state`, docs/internals/state-call-paths.md) followed by the
    /// call's own call site. A host that reconciles declarations by key
    /// (`body`, `point_light`) can key one the script gave no id by it:
    ///
    /// - it is the same on every frame and run while the call path is (a
    ///   reload that does not rename the callee or reorder calls to it keeps
    ///   it), and is the id a memo scope would have at that place;
    /// - a call in a loop gets one per iteration; under `for e in ents key
    ///   e.id` it follows the entity rather than the position;
    /// - within one run it is unique wherever a `state` slot would be: two
    ///   calls get the same key only from one call site on one path, which
    ///   takes a host that calls back into Petal twice for one item.
    ///
    /// `None` in a callback where `state` is an error (`filter`, `reduce`, …:
    /// every element runs on the same path; `map` and `forEach` give each
    /// element a path part, so their callbacks have a key), and for a call made by no call term (a probe re-evaluated by
    /// memo validation). A memo replay hands back what the scope emitted,
    /// keys included; a command it re-issues gets the key it was recorded
    /// with. A **probe** that reads its key makes the enclosing memo scope
    /// unrecordable, since the probe is re-evaluated where there is no path.
    pub fn call_key(&mut self) -> Option<u64> {
        let key = match self.key {
            CallKeySource::None => None,
            CallKeySource::Fixed(k) => Some(k),
            CallKeySource::Frames(frames) => {
                crate::backend::bytecode::vm::call_key_of(frames, self.program, self.origin)
            }
        };
        if key.is_some() {
            self.key_taken = key;
        }
        key
    }

    /// Whether a mutating builtin may mutate its container argument in place
    /// (and reuse its id) rather than cloning. See [`set_in_place`](Self::set_in_place).
    pub fn in_place(&self) -> bool {
        self.in_place
    }

    // --- Argument access (1-indexed, like Lua) ---

    /// Number of arguments passed to the function.
    pub fn arg_count(&self) -> usize {
        self.args.len()
    }

    /// Get the raw Value at 1-indexed position.
    pub fn get_value(&self, index: usize) -> Result<Value, String> {
        if index == 0 || index > self.args.len() {
            return Err(format!(
                "Argument index {} out of range (1..{})",
                index,
                self.args.len()
            ));
        }
        Ok(self.args[index - 1])
    }

    /// Get an integer argument at 1-indexed position.
    /// Also accepts floats (truncated to int) for ergonomic creative coding.
    pub fn get_int(&self, index: usize) -> Result<i64, String> {
        match self.get_value(index)? {
            Value::Int(n) => Ok(n),
            Value::Float(f) => Ok(f as i64),
            other => Err(format!(
                "Expected int at arg {}, got {}",
                index,
                other.type_name()
            )),
        }
    }

    /// Get a float argument at 1-indexed position. An int converts.
    pub fn get_float(&self, index: usize) -> Result<f64, String> {
        match self.get_value(index)? {
            Value::Float(f) => Ok(f),
            Value::Int(n) => Ok(n as f64),
            other => Err(format!(
                "Expected float at arg {}, got {}",
                index,
                other.type_name()
            )),
        }
    }

    /// Get a string argument at 1-indexed position.
    pub fn get_string(&self, index: usize) -> Result<String, String> {
        match self.get_value(index)? {
            Value::String(id) => Ok(self.heap.get_string(id).to_string()),
            other => Err(format!(
                "Expected string at arg {}, got {}",
                index,
                other.type_name()
            )),
        }
    }

    /// Look up a registered handle class by id (`None` if unregistered).
    pub fn handle_class(&self, id: HandleClassId) -> Option<&HandleClass> {
        self.handle_classes.get(id.0 as usize)
    }

    /// The id of the registered handle class called `name`, if there is one:
    /// how a library that registers a class finds it again in whichever
    /// `Env` its native is running in.
    pub fn handle_class_id(&self, name: &str) -> Option<HandleClassId> {
        self.handle_classes
            .iter()
            .position(|c| c.name == name)
            .map(|i| HandleClassId(i as u16))
    }

    /// Get a handle argument at 1-indexed position, checked against the
    /// expected class and the class's liveness predicate.
    pub fn get_handle(&self, index: usize, class: HandleClassId) -> Result<HandleVal, String> {
        let expected = &self.handle_classes[class.0 as usize];
        let h = match self.get_value(index)? {
            Value::Handle(h) => h,
            other => {
                return Err(format!(
                    "Expected {} handle at arg {}, got {}",
                    expected.name,
                    index,
                    other.type_name()
                ));
            }
        };
        if h.class != class {
            let got = self
                .handle_classes
                .get(h.class.0 as usize)
                .map(|c| c.name.as_str())
                .unwrap_or("unknown class");
            return Err(format!(
                "Expected {} handle at arg {}, got {} handle",
                expected.name, index, got
            ));
        }
        if !(expected.is_valid)(h.slot, h.serial) {
            return Err(format!(
                "Stale {} handle at arg {}: {}",
                expected.name,
                index,
                (expected.describe)(h.slot, h.serial)
            ));
        }
        Ok(h)
    }

    /// Get a boolean argument at 1-indexed position.
    pub fn get_bool(&self, index: usize) -> Result<bool, String> {
        match self.get_value(index)? {
            Value::Bool(b) => Ok(b),
            other => Err(format!(
                "Expected bool at arg {}, got {}",
                index,
                other.type_name()
            )),
        }
    }

    // --- Push results ---

    pub fn push_nil(&mut self) {
        self.results.push(Value::Nil);
    }

    pub fn push_int(&mut self, n: i64) {
        self.results.push(Value::Int(n));
    }

    pub fn push_float(&mut self, f: f64) {
        self.results.push(Value::Float(f));
    }

    /// Push a fresh `vec2(x, y)`.
    pub fn push_vec2(&mut self, x: f64, y: f64) {
        let v = self.heap.vec2_value(x, y);
        self.results.push(v);
    }

    pub fn push_bool(&mut self, b: bool) {
        self.results.push(Value::Bool(b));
    }

    pub fn push_string(&mut self, s: String) {
        let id = self.heap.alloc_string(s);
        self.results.push(Value::String(id));
    }

    /// Return borrowed text. Prefer this to [`push_string`](Self::push_string)
    /// whenever the value is not already an owned `String`: interning a `&str`
    /// allocates only when the content is new to the heap.
    pub fn push_str(&mut self, s: &str) {
        let id = self.heap.intern_str(s);
        self.results.push(Value::String(id));
    }

    /// Return a byte range of an existing heap string, interning it without
    /// building the substring first. See [`Heap::intern_substring`].
    pub fn push_substring(&mut self, src: crate::heap::StringId, start: usize, end: usize) {
        let id = self.heap.intern_substring(src, start, end);
        self.results.push(Value::String(id));
    }

    pub fn push_list(&mut self, items: Vec<Value>) {
        let id = self.heap.alloc_list(items);
        self.results.push(Value::List(id));
    }

    pub fn push_value(&mut self, v: Value) {
        self.results.push(v);
    }

    // --- Output ---

    pub fn print(&mut self, line: String) {
        self.run_deps.note_effect();
        if let Some(saves) = self.speculation.as_deref_mut() {
            saves.note_output(self.output.len());
        }
        if self.echo {
            echo_line(&line);
        }
        self.output.push(line);
    }

    // --- Randomness & noise ---

    /// Draw the next uniform `f64` in [0, 1), advancing the owning context's
    /// per-run PRNG state. Backs `random`, `random_int`, and `choose`.
    pub fn rng_next_f64(&mut self) -> f64 {
        if let Some(saves) = self.speculation.as_deref_mut() {
            saves.note_rng(*self.rng_state);
        }
        // A speculative run hands out the draw recorded for this place
        // (docs/internals/direct-manipulation-design.md §2.1.4).
        let raw = match self.spec.as_deref_mut() {
            Some(tap) => tap.next_u64(self.rng_state),
            None => crate::builtins::rng_next_u64(self.rng_state),
        };
        crate::builtins::unit_f64(raw)
    }

    /// The owning context's current Perlin-noise seed.
    pub fn noise_seed(&self) -> u64 {
        *self.noise_seed
    }

    /// Set the owning context's Perlin-noise seed (the `noise_seed()` builtin).
    pub fn set_noise_seed(&mut self, seed: u64) {
        self.run_deps.note_effect();
        if let Some(saves) = self.speculation.as_deref_mut() {
            saves.note_noise(*self.noise_seed);
        }
        *self.noise_seed = seed;
    }

    // --- Symbols & buffered output ---

    /// Intern a symbol name, returning its stable id. Idempotent.
    pub fn intern_symbol(&mut self, name: &str) -> SymbolId {
        self.symbols.intern(name)
    }

    /// Get a symbol argument at 1-indexed position.
    pub fn get_symbol(&self, index: usize) -> Result<SymbolId, String> {
        match self.get_value(index)? {
            Value::Symbol(id) => Ok(id),
            other => Err(format!(
                "Expected symbol at arg {}, got {}",
                index,
                other.type_name()
            )),
        }
    }

    /// Push a value into the buffered-output channel bound to `sym`.
    /// The host pulls it later via `Env::take_output_buffer`.
    ///
    /// While the owning context has emit tracing on, this also records the
    /// call's [`origin`](Self::origin) at the same index, so the host can
    /// attribute the emitted value back to the code that produced it
    /// (`Env::take_output_origins`). Off — the default — it is the same single
    /// push it always was.
    pub fn push_output(&mut self, sym: SymbolId, value: Value) {
        self.run_deps.note_emit();
        if let Some(tap) = self.spec.as_deref_mut() {
            tap.note_emit(sym, value, self.heap);
        }
        if let Some(saves) = self.speculation.as_deref_mut()
            && !saves.has_buffer(sym)
        {
            let len = self.output_buffers.get(&sym).map_or(0, Vec::len);
            let origins = self.emit_origins.get(&sym).map_or(0, Vec::len);
            saves.note_buffer(sym, len, origins);
        }
        self.output_buffers.entry(sym).or_default().push(value);
        if self.trace_emit {
            // Pad rather than assume alignment: tracing can be switched on
            // mid-frame, leaving values already in the buffer with no origin.
            // Padding keeps index i of the origins the attribution of index i
            // of the values, which is the whole contract.
            let origins = self.emit_origins.entry(sym).or_default();
            let values_len = self.output_buffers[&sym].len();
            origins.resize_with(values_len.saturating_sub(1), Default::default);
            origins.push(crate::execution_context::EmitSite {
                chain: self.emit_chain.into(),
            });
        }
    }

    /// Convenience: build a `Value::EnumVariant { tag, data }` on the heap and
    /// push it into the buffer bound to `sym`. This is the standard encoding for
    /// host command streams (e.g. draw commands): a string tag plus a flat list
    /// of argument values.
    pub fn emit(&mut self, sym: SymbolId, tag: &str, data: Vec<Value>) {
        let tag = self.heap.enum_tag_str(tag);
        let data = self.heap.alloc_list(data);
        self.push_output(sym, Value::EnumVariant { tag, data });
    }

    /// Read the host→script value bound to `sym` (a GLSL-uniform-style input),
    /// or `Nil` if nothing is bound. The read is recorded in the run's
    /// dependency record, so the host can skip the next frame if nothing the
    /// script read has changed (see [`crate::run_deps`]).
    pub fn binding(&mut self, sym: SymbolId) -> Value {
        self.run_deps.note_binding_read(sym);
        self.bindings.get(&sym).copied().unwrap_or(Value::Nil)
    }

    /// Declare that this native answered from host-owned data the binding
    /// table does not cover (a data provider, a query cache, an editor
    /// buffer). The run is then re-run when the host reports that data changed
    /// ([`crate::env::Env::note_host_data_changed`]); a native that reads such
    /// data and does not call this can leave a skipped frame stale.
    pub fn note_host_read(&mut self) {
        self.run_deps.note_host_read();
    }

    /// Read a binding without making it a dependency of the run: for a
    /// native that answers a clock question and declares, with
    /// [`note_deadline`](Self::note_deadline), until when its answer holds.
    /// Any other use leaves a skipped frame stale.
    pub fn binding_untracked(&mut self, name: &str) -> (SymbolId, Value) {
        let sym = self.symbols.intern(name);
        (sym, self.bindings.get(&sym).copied().unwrap_or(Value::Nil))
    }

    /// Read the clock binding `name` as a value that knows it is moving: a
    /// [`Value::Ramp`] at the binding's float, one unit per second. This is
    /// what a `time()` native returns. The read is not a dependency of the
    /// run; whatever the script does with the ramp decides that (a
    /// comparison asks for a run when it flips, a draw command makes the
    /// clock a dependency). See [`crate::ramp`].
    ///
    /// With clock values off ([`crate::policy::RunPolicy::clock`]), or for a
    /// binding that is not a float, it is an ordinary tracked read.
    pub fn clock_value(&mut self, name: &str) -> Value {
        let sym = self.symbols.intern(name);
        match self.bindings.get(&sym).copied() {
            Some(Value::Float(f)) if self.run_deps.ramps() => {
                self.run_deps.note_clock(sym);
                crate::value::Ramp::or_float(f, 1.0)
            }
            _ => self.binding(sym),
        }
    }

    /// Declare that this native's answer, read from the clock binding `sym`
    /// with [`binding_untracked`](Self::binding_untracked), holds until that
    /// binding reaches `at`. The frame gate runs the script again from then
    /// ([`crate::run_deps::RunReason::Deadline`]), and a host that waits for
    /// events reads the time to wake at from
    /// [`crate::env::Env::next_deadline`].
    pub fn note_deadline(&mut self, sym: SymbolId, at: f64) {
        self.run_deps.note_deadline(sym, at);
    }

    /// Declare that this native read a revisioned class of host data
    /// ([`InputClasses::PHYSICS`], [`InputClasses::NET`]): the frame gate
    /// re-runs once the host reports that class changed
    /// ([`crate::env::Env::note_class_changed`]). A `query` native calls it
    /// as a `host_data` reader calls [`note_host_read`](Self::note_host_read).
    pub fn note_class_read(&mut self, classes: InputClasses) {
        self.run_deps.note_class_read(classes);
    }

    /// Declare that this native changed a revisioned class of host data
    /// ([`InputClasses::PHYSICS`], [`InputClasses::NET`]) during the run: a
    /// `command` that moved a body, a declaration applied in the call. Bumps
    /// the class's revision at once, as
    /// [`Env::note_class_changed`](crate::env::Env::note_class_changed) does
    /// between runs, so a memoized scope that read the class before the
    /// change is not replayed with the old answer later in this run or the
    /// next. A host that changes the class only between runs need not call
    /// it. Classes outside [`InputClasses::REVISIONED`] are ignored.
    pub fn note_class_changed(&mut self, classes: InputClasses) {
        self.run_deps.note_class_changed_in_run(classes);
    }

    /// Set the revision of a revisioned class of host data during the run,
    /// as [`Env::set_class_revision`](crate::env::Env::set_class_revision)
    /// does between runs: a `command` that moved the frame's camera
    /// ([`InputClasses::CAMERA`]) names the camera it set. Nothing happens
    /// when the revision is already `revision`; otherwise it is a change in
    /// the run, as [`note_class_changed`](Self::note_class_changed) is.
    /// Whether the revision moved.
    pub fn set_class_revision(&mut self, classes: InputClasses, revision: u64) -> bool {
        self.run_deps.set_class_revision_in_run(classes, revision)
    }

    /// Declare that this native did something a replay could not reproduce
    /// — wrote host state, advanced a counter, printed. A memoized scope
    /// (see [`crate::memo`]) that calls it is never skipped. The `PetalCxt`
    /// operations with an effect of their own (`print`, the counters, the
    /// noise seed) declare it themselves; a
    /// native that reaches host state some other way must call this.
    pub fn note_effect(&mut self) {
        self.run_deps.note_effect();
    }

    /// The serial of the last change to `sym`'s binding (0 if it was never
    /// bound): equal revisions mean the binding has not been set or cleared
    /// in between, in this or any other context. A native that keeps
    /// something decoded from a binding checks this instead of reading the
    /// value again. Recorded as a read of the binding, like
    /// [`binding`](Self::binding), since the native's answer depends on it.
    pub fn binding_revision(&mut self, sym: SymbolId) -> u64 {
        self.run_deps.note_binding_read(sym);
        self.binding_revisions.get(&sym).copied().unwrap_or(0)
    }

    /// [`binding_revision`](Self::binding_revision) for the symbol named `name`.
    pub fn binding_revision_named(&mut self, name: &str) -> u64 {
        let sym = self.symbols.intern(name);
        self.binding_revision(sym)
    }

    /// Read the value bound to the symbol named `name`. Convenience for native
    /// fns that address a well-known uniform by name.
    pub fn binding_named(&mut self, name: &str) -> Value {
        let sym = self.symbols.intern(name);
        self.binding(sym)
    }

    /// Return the current value of the counter for `sym`, then increment it.
    /// Used for per-run id allocation (offscreen canvases, element ids).
    pub fn next_counter(&mut self, sym: SymbolId) -> u64 {
        self.run_deps.note_effect();
        if let Some(saves) = self.speculation.as_deref_mut() {
            saves.note_counter(sym, self.counters.get(&sym).copied());
        }
        let c = self.counters.entry(sym).or_insert(0);
        let v = *c;
        *c += 1;
        v
    }

    /// Read the counter for `sym` without advancing it (0 if unset). With
    /// [`set_counter`](Self::set_counter) this makes a counter usable as a
    /// per-run scalar cell — petal-ui keeps the active offscreen render
    /// target in one, so `draw_to` can hand back the target it replaced.
    pub fn peek_counter(&self, sym: SymbolId) -> u64 {
        self.counters.get(&sym).copied().unwrap_or(0)
    }

    /// Overwrite the counter for `sym`.
    pub fn set_counter(&mut self, sym: SymbolId, value: u64) {
        self.run_deps.note_effect();
        if let Some(saves) = self.speculation.as_deref_mut() {
            saves.note_counter(sym, self.counters.get(&sym).copied());
        }
        self.counters.insert(sym, value);
    }

    // --- Heap access ---

    pub fn heap(&self) -> &Heap {
        self.heap
    }

    pub fn heap_mut(&mut self) -> &mut Heap {
        self.heap
    }

    /// The call site (`TermId`) of the instruction invoking this native, when
    /// known: a host keys or attributes what the call asked for with it (the
    /// line a fetch was made on, say). `None` when the caller has no origin
    /// term to attribute. [`call_location`](Self::call_location) is the same
    /// site as a file, line and column.
    pub fn origin(&self) -> Option<crate::program::TermId> {
        self.origin
    }

    /// Where this call is written: the file, line and column of the call
    /// expression. `None` when the call has no source position (a program
    /// loaded from IR, a call the host made itself).
    pub fn call_location(&self) -> Option<crate::expect::CallLocation> {
        let span = self.program.source_map.get(self.origin?)?;
        if span.start.line == 0 {
            return None;
        }
        let file = match self.program.source_map.file_name_for_span(span) {
            Some(name) => name.to_string(),
            None => self.program.entry_name.clone(),
        };
        Some(crate::expect::CallLocation {
            file,
            line: span.start.line,
            column: span.start.column,
        })
    }

    /// Note an expectation that held (see [`crate::expect`]). A host native
    /// that checks something of its own calls this or
    /// [`fail_expectation`](Self::fail_expectation), so a test's count of
    /// checks includes it.
    pub fn pass_expectation(&mut self) {
        self.expects.pass();
    }

    /// Record an expectation that did not hold, at this call's position, and
    /// carry on: the failure is reported by whoever reads the log (the test
    /// runner, [`Env::take_expect_failures`](crate::env::Env::take_expect_failures)),
    /// not raised. `check` names what was checked (`expect_eq`, or a host's
    /// own `expect_pixel`), and `message` is the whole failure in one line.
    pub fn fail_expectation(&mut self, check: &str, message: String) {
        self.fail_expectation_with(check, message, None, None, None, None);
    }

    /// [`fail_expectation`](Self::fail_expectation) with the values that
    /// were compared, already rendered.
    pub fn fail_expectation_with(
        &mut self,
        check: &str,
        message: String,
        actual: Option<String>,
        expected: Option<String>,
        tolerance: Option<String>,
        note: Option<String>,
    ) {
        let at = self.call_location();
        let (file, line, column) = match at {
            Some(at) => (at.file, at.line, at.column),
            None => (String::new(), 0, 0),
        };
        self.expects.fail(crate::expect::ExpectFailure {
            check: check.to_string(),
            file,
            line,
            column,
            message,
            actual,
            expected,
            tolerance,
            note,
        });
    }

    /// Whether [`suspend`](Self::suspend) would succeed here.
    pub fn can_suspend(&self) -> bool {
        self.expects.suspendable && self.sync_depth == 0
    }

    /// Ask the test this call runs in to stop after this call returns, so
    /// the host can do something that takes time — run some of its frames —
    /// and then carry on from the next instruction with
    /// [`Env::test_resume`](crate::env::Env::test_resume). This is how a
    /// host writes `wait_frames(n)`: the native notes `n` where the host's
    /// loop can see it and calls `suspend`.
    ///
    /// The call still returns normally, and what it pushed is its value.
    /// An error when nothing can resume the call: outside a test driven by
    /// [`Env::test_resume`](crate::env::Env::test_resume) (an ordinary run,
    /// `Env::call_function`), or inside a callback of `map`, `filter`,
    /// `reduce`, `forEach` or `sort`, whose frames cannot be set aside.
    pub fn suspend(&mut self) -> Result<(), String> {
        if !self.expects.suspendable {
            return Err(
                "this can only wait inside a test that the host is running step by step \
                 (not in an ordinary run, and not in a function the host called directly)"
                    .to_string(),
            );
        }
        if self.sync_depth > 0 {
            return Err(
                "a test cannot wait inside a callback of map, filter, reduce, forEach or sort; \
                 use a `for` loop"
                    .to_string(),
            );
        }
        self.expects.suspend_requested = true;
        // The VM leaves its loop where it would for a due collection.
        self.heap.interrupt();
        Ok(())
    }

    /// Consume the state and return the single value a call yields to Petal:
    /// the first result the native pushed, or `Nil` if it pushed none. `count`
    /// is what the native itself reported — a native that returns `Ok(0)` has
    /// no result even if it left something on the stack.
    pub fn take_result(self, count: u32) -> Value {
        if count == 0 {
            return Value::Nil;
        }
        self.results.first().copied().unwrap_or(Value::Nil)
    }
}

/// Echo one line of program output to stdout. A reader that stops early
/// (`petal run x.ptl | head -1`) closes the pipe; the program's output has
/// nowhere left to go, so the process ends quietly rather than panicking as
/// `println!` would.
fn echo_line(line: &str) {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    if let Err(e) = writeln!(stdout, "{line}") {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        panic!("failed printing to stdout: {e}");
    }
}
