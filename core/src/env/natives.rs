//! Native functions and host handle classes: registering them, their
//! declared parameters, signatures and effects, and looking them up.

use super::*;

impl Env {
    /// The registered name of a native function by table index — how a
    /// [`VmProfile`] report turns its `NativeFnId` counters back into builtin
    /// names. Out-of-range ids report as `<native N>` rather than panicking:
    /// a profile can outlive the table it counted against.
    pub fn native_fn_name(&self, nid: u32) -> String {
        if (nid as usize) < self.native_fns.count() {
            self.native_fns.get_name(NativeFnId(nid)).to_string()
        } else {
            format!("<native {nid}>")
        }
    }

    /// Whether a native of this name is registered.
    pub fn has_native(&self, name: &str) -> bool {
        self.native_fns.lookup_name(name).is_some()
    }

    /// Every registered native's name, in registration order. What a host
    /// test compares against a static list of the natives it provides (see
    /// [`crate::typecheck::globals`]).
    pub fn native_fn_names(&self) -> Vec<String> {
        (0..self.native_fns.count())
            .map(|i| self.native_fns.get_name(NativeFnId(i as u32)).to_string())
            .collect()
    }
    /// Register a native function that can be called from Petal code,
    /// together with its declared [`NativeEffects`]: what it reads, whether it
    /// emits, and whether it does something a replay could not reproduce.
    /// Must be called before `load_program`.
    ///
    /// The reactive layers take the row at its word — the memo classifies
    /// every call from it and never looks at the activity counters — so the
    /// row is required, not advisory. A native that reaches host state
    /// without saying so looks pure, and every memoized scope that calls it
    /// replays stale. `petal run --report effects` / `petal-ui-run
    /// --report effects` hold what a native was observed doing against its row.
    pub fn register_native(
        &mut self,
        name: &str,
        func: NativeFn,
        effects: NativeEffects,
    ) -> NativeFnId {
        self.native_fns.register(name, func, effects)
    }

    /// [`register_native`](Self::register_native) for a native that owns
    /// captured state — a closure instead of a bare `fn`. The embedder's
    /// userdata rides in the captures, so a host registering many natives at
    /// runtime (a C bridge forwarding each one to its own callback) needs no
    /// trampoline pool and no global dispatch table.
    ///
    /// Everything else is as for a bare native: call it before
    /// `load_program`; the effect row is required and means the same thing;
    /// [`set_native_class`](Self::set_native_class) and the effect audit
    /// apply unchanged. Two things to keep in mind:
    ///
    /// - **Captured state is invisible to the runtime.** A closure that
    ///   mutates its captures (through a `Cell`/`RefCell`) must declare
    ///   `effect`, and one that answers from captured state the host changes
    ///   between frames must declare what it reads
    ///   ([`InputClasses::HOST_DATA`](crate::native_fn::InputClasses::HOST_DATA),
    ///   plus [`note_host_data_changed`](Self::note_host_data_changed) when it
    ///   moves) — the effect audit sees only what the call does through its
    ///   [`PetalCxt`](crate::native_fn::PetalCxt), not what it does to its
    ///   captures.
    /// - **Captures are per-`Env`, not per-execution.** A forked execution
    ///   (`fork_execution`, `run_speculative`) calls the same closure; a
    ///   native whose captures must not see speculative calls should keep its
    ///   state in the execution (bindings, counters, output buffers) instead.
    pub fn register_native_boxed(
        &mut self,
        name: &str,
        func: impl Fn(&mut crate::native_fn::PetalCxt) -> crate::native_fn::NativeResult + 'static,
        effects: NativeEffects,
    ) -> NativeFnId {
        self.native_fns.register_boxed(name, Box::new(func), effects)
    }

    /// Declare the parameter names of a native, by the id
    /// [`register_native`](Self::register_native) returned, so Petal code may
    /// call it with named arguments: after
    /// `declare_native_params(id, "x, y, w, h, alpha?")`, a script can write
    /// `fill(x: 0, y: 0, w: 10, h: 10)`. Call it before `load_program`.
    ///
    /// `spec` lists the names in the order the native reads its arguments; a
    /// trailing `?` marks an optional parameter, and optional ones must come
    /// last. The native itself does not change: named arguments are permuted
    /// into positional order before it runs, so it keeps reading by index. A
    /// native that takes several argument counts declares each form with its
    /// own call, and a named call uses the first form it fits. One that
    /// declares nothing keeps refusing names
    /// (`builtin 'f' does not accept named arguments`).
    ///
    /// Errors on a malformed spec (an empty, repeated or non-identifier name,
    /// or a required parameter after an optional one).
    pub fn declare_native_params(&mut self, id: NativeFnId, spec: &str) -> Result<(), String> {
        self.native_fns.declare_params(id, spec)
    }

    /// [`declare_native_params`](Self::declare_native_params) by the native's
    /// registered name. Errors when no native of that name is registered.
    pub fn declare_native_params_by_name(&mut self, name: &str, spec: &str) -> Result<(), String> {
        let id = self
            .native_fns
            .lookup_name(name)
            .ok_or_else(|| format!("no native named '{name}' is registered"))?;
        self.native_fns.declare_params(id, spec)
    }

    /// Give a native, by the id [`register_native`](Self::register_native)
    /// returned, exactly these parameter lists — the form
    /// [`declare_natives`](Self::declare_natives) takes for one native, for a
    /// host that reads its interface module once and applies it as it
    /// registers each native
    /// ([`NativeDecls::signatures_by_host`](crate::native_decl::NativeDecls::signatures_by_host)).
    pub fn set_native_signatures(
        &mut self,
        id: NativeFnId,
        signatures: Vec<crate::native_fn::NativeSignature>,
    ) {
        self.native_fns.set_signatures(id, signatures);
    }

    /// The parameter lists the native of this name declares. `None` when no
    /// such native is registered; empty when it takes arguments by position
    /// only.
    pub fn native_signatures(&self, name: &str) -> Option<&[crate::native_fn::NativeSignature]> {
        let id = self.native_fns.lookup_name(name)?;
        Some(self.native_fns.signatures(id))
    }

    /// The declared effect row of a native.
    pub fn native_effects(&self, id: NativeFnId) -> NativeEffects {
        self.native_fns.effects(id)
    }

    /// [`native_effects`](Self::native_effects) by name. `None` when no
    /// native of that name is registered here.
    pub fn native_effects_of_name(&self, name: &str) -> Option<NativeEffects> {
        self.native_fns.lookup_name(name).map(|id| self.native_fns.effects(id))
    }

    /// Whether a call to this native can be part of a static value
    /// ([`NativeConstness`](crate::native_fn::NativeConstness)): `Const` only
    /// for a native registered with
    /// [`NativeEffects::CONST`](crate::native_fn::NativeEffects::CONST),
    /// `ConstIfCallbacksAre` for the higher-order builtins, `Dynamic` for
    /// everything else.
    pub fn native_constness(&self, id: NativeFnId) -> crate::native_fn::NativeConstness {
        self.native_fns.constness(id)
    }

    /// [`native_constness`](Self::native_constness) by name. A name nothing
    /// registered — a `native fn` declared by an interface module whose host
    /// is not present, as under `petal lint` — is `Dynamic`.
    pub fn native_constness_of_name(&self, name: &str) -> crate::native_fn::NativeConstness {
        self.native_fns.constness_of_name(name)
    }
    /// Replace the effect row of an already-registered native (see
    /// [`NativeFnTable::set_effects`](crate::native_fn::NativeFnTable::set_effects)):
    /// mark an emitter as a declaration, or a clock read as one that ticks.
    /// Programs compiled before keep the hints they were lowered with; do it
    /// before loading the programs that call the native.
    pub fn set_native_effects(&mut self, id: NativeFnId, effects: crate::native_fn::NativeEffects) {
        self.native_fns.set_effects(id, effects);
    }

    /// Register a class of host-owned foreign objects, returning its id.
    /// Unlike `register_native`, this may be called at any time — handle
    /// classes are not referenced by compiled programs.
    /// Say that the methods of handle class `id` are safe to call in a
    /// speculative run (direct manipulation re-running the script with a
    /// literal nudged, `crate::dm::spec`): they only read the host
    /// objects, or change nothing a run can observe. Without this, a
    /// speculative run that calls a method of the class fails, since the
    /// runtime cannot tell what a method does to the host.
    ///
    /// A side registry rather than a field of [`HandleClass`], so a host
    /// that builds the struct itself keeps compiling.
    pub fn mark_handle_class_spec_safe(&mut self, id: HandleClassId) {
        self.spec_safe_handles.insert(id.0);
    }

    pub fn register_handle_class(&mut self, class: HandleClass) -> HandleClassId {
        let id = HandleClassId(self.handle_classes.len() as u16);
        self.handle_classes.push(class);
        id
    }

    /// Mint a `Value::Handle` for a (slot, serial) address in `class`.
    pub fn make_handle(&self, class: HandleClassId, slot: u32, serial: u32) -> Value {
        Value::Handle(HandleVal {
            class,
            slot,
            serial,
        })
    }

    /// The registered handle classes, indexed by `HandleClassId`.
    pub fn handle_classes(&self) -> &[HandleClass] {
        &self.handle_classes
    }
}
