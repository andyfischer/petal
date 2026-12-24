//! The table of registered natives.

use std::collections::HashMap;

#[cfg(doc)]
use super::bind_native_args;
use super::{
    BoxedNativeFn, NativeConstness, NativeEffects, NativeFn, NativeFnId, NativeResult,
    NativeSignature, PetalCxt,
};

/// How a registered native is invoked: a bare function pointer (every
/// builtin, and most host natives) or a closure owning captured state.
enum NativeImpl {
    Fn(NativeFn),
    Boxed(BoxedNativeFn),
}
/// Entry in the native function table.
struct NativeFnEntry {
    name: String,
    func: NativeImpl,
    /// The declared effect row.
    effects: NativeEffects,
    /// The parameter lists this native declares for named arguments; empty
    /// (the default) for one that takes arguments by position only.
    signatures: Vec<NativeSignature>,
}

fn next_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Registry of native functions, mapping IDs to names and function pointers.
pub struct NativeFnTable {
    entries: Vec<NativeFnEntry>,
    /// Name → id index over `entries`. Every `BuiltinCall` resolves a name
    /// through it, several million times in a compute-heavy run, so the lookup
    /// must not be a scan of the table (which is ~150 entries deep and answers
    /// with a string compare per entry).
    by_name: HashMap<String, NativeFnId>,
    /// Renewed by every change to the table: a registration, a class, a
    /// class method, a signature. An answer computed from the table (the
    /// static classification of a program) is stamped with it. The numbers
    /// come from one counter for the whole process, so two tables have the
    /// same revision only when neither has changed since they were the same
    /// table (or both are empty): an answer stamped by one `Env` is never
    /// taken for another's.
    revision: u64,
    /// IDs for higher-order builtins that need evaluator intrinsic dispatch.
    /// The core natives the VM can retire inline, indexed by
    /// [`IntrinsicOp`](crate::backend::bytecode::isa::IntrinsicOp): the ids
    /// `register_builtins` gave `float`, `int`, `min`, … . A name a host has
    /// since registered over resolves to another id and so is not one of
    /// these (see `BytecodeProgram::select_intrinsics`).
    pub core_intrinsics:
        [Option<NativeFnId>; crate::backend::bytecode::isa::IntrinsicOp::COUNT],
    pub intrinsic_map: Option<NativeFnId>,
    pub intrinsic_filter: Option<NativeFnId>,
    pub intrinsic_reduce: Option<NativeFnId>,
    pub intrinsic_for_each: Option<NativeFnId>,
    /// `sort`, which is *conditionally* an intrinsic: the one-argument
    /// `sort(list)` is an ordinary native, while `sort(list, cmp)` calls a
    /// user comparator and so must be driven by the VM. The dispatcher picks by
    /// argument count.
    /// The builtins that follow a clock value instead of consuming it, by
    /// native id (see [`crate::ramp::RampOp`]).
    pub ramp_ops: Vec<(NativeFnId, crate::ramp::RampOp)>,
    pub intrinsic_sort: Option<NativeFnId>,
    /// `sort_by(list, key_fn)` / `sort_by(list, key_fn, descending)` — always an
    /// intrinsic; it calls the key function once per element.
    pub intrinsic_sort_by: Option<NativeFnId>,
    /// `any(list, pred)` / `all(list, pred)` / `find(list, pred)` — always
    /// intrinsics; they call the predicate until one element decides.
    pub intrinsic_any: Option<NativeFnId>,
    pub intrinsic_all: Option<NativeFnId>,
    pub intrinsic_find: Option<NativeFnId>,
    /// `__declare_method`, which the VM intercepts instead of calling: it
    /// publishes a user-declared `fn Class.method` into the running stack's
    /// method table, which no native can reach through [`PetalCxt`].
    pub intrinsic_declare_method: Option<NativeFnId>,
    /// `__enum_data`, `__enum_from` and `__enum_all`, intercepted for the
    /// same reason: the first writes the running stack's enum table, the
    /// second reads the program, the third reads (and fills) the table.
    pub intrinsic_enum_data: Option<NativeFnId>,
    pub intrinsic_enum_from: Option<NativeFnId>,
    pub intrinsic_enum_all: Option<NativeFnId>,
    /// The core `tunable` and `rigid` hints (`builtins::hints`), by the ids
    /// `register_builtins` gave them. A name a host has since registered over
    /// resolves to another id, and is then not a hint
    /// (`crate::dm::hints`).
    pub hint_tunable: Option<NativeFnId>,
    pub hint_rigid: Option<NativeFnId>,
    /// `fn_info(f)` / `fn_ast(f)` (experimental): they read the closure table
    /// and the program, which no native can reach through [`PetalCxt`]. See
    /// [`crate::fn_introspect`].
    pub intrinsic_fn_info: Option<NativeFnId>,
    pub intrinsic_fn_ast: Option<NativeFnId>,
    /// `speculate(f, ...args)`, `speculating()` and `speculate_place(key,
    /// value)`: a hypothetical call and the two natives a library uses inside
    /// one. They read and write the running stack's speculation record
    /// (`vm::speculate`), which no native can reach through [`PetalCxt`].
    pub intrinsic_speculate: Option<NativeFnId>,
    pub intrinsic_speculating: Option<NativeFnId>,
    pub intrinsic_speculate_place: Option<NativeFnId>,
    /// `speculate_value(f, ...args)`: `speculate` returning only the value.
    pub intrinsic_speculate_value: Option<NativeFnId>,
    /// Built-in class methods, indexed `class -> method -> native`. The same
    /// natives are in `entries` under their qualified names (`Rect.inset`);
    /// this index exists so method dispatch is a two-hop lookup on borrowed
    /// `&str`s rather than a formatted name per call.
    class_methods: HashMap<String, HashMap<String, NativeFnId>>,
}

impl NativeFnTable {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            by_name: HashMap::new(),
            core_intrinsics: [None; crate::backend::bytecode::isa::IntrinsicOp::COUNT],
            intrinsic_map: None,
            intrinsic_filter: None,
            intrinsic_reduce: None,
            intrinsic_for_each: None,
            ramp_ops: Vec::new(),
            intrinsic_sort: None,
            intrinsic_sort_by: None,
            intrinsic_any: None,
            intrinsic_all: None,
            intrinsic_find: None,
            intrinsic_declare_method: None,
            intrinsic_enum_data: None,
            intrinsic_enum_all: None,
            hint_tunable: None,
            hint_rigid: None,
            intrinsic_enum_from: None,
            intrinsic_fn_info: None,
            intrinsic_fn_ast: None,
            intrinsic_speculate: None,
            intrinsic_speculating: None,
            intrinsic_speculate_place: None,
            intrinsic_speculate_value: None,
            class_methods: HashMap::new(),
            revision: 0,
        }
    }

    /// Which state of the table this is (see the field).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The inline form of native `id`, if it is one of the core builtins the
    /// VM retires without a call.
    pub fn intrinsic_op(
        &self,
        id: NativeFnId,
    ) -> Option<crate::backend::bytecode::isa::IntrinsicOp> {
        use crate::backend::bytecode::isa::IntrinsicOp;
        IntrinsicOp::ALL
            .into_iter()
            .find(|op| self.core_intrinsics[*op as usize] == Some(id))
    }

    /// Index an already-registered native as the built-in implementation of
    /// `class.method`. See [`NativeFnTable::class_methods`].
    pub fn register_class_method(&mut self, class: &str, method: &str, id: NativeFnId) {
        self.revision = next_revision();
        self.class_methods
            .entry(class.to_string())
            .or_default()
            .insert(method.to_string(), id);
    }

    /// The built-in native implementing `class.method`, if any.
    pub fn lookup_class_method(&self, class: &str, method: &str) -> Option<NativeFnId> {
        self.class_methods.get(class)?.get(method).copied()
    }

    /// Register a native function together with its declared
    /// [`NativeEffects`], returning its ID. The row is what the reactive
    /// layers consult on every call, so it is not optional: a native that
    /// reaches host state without saying so would look pure, and every
    /// memoized scope that called it would replay stale.
    pub fn register(&mut self, name: &str, func: NativeFn, effects: NativeEffects) -> NativeFnId {
        self.insert(name, NativeImpl::Fn(func), effects)
    }

    /// [`register`](Self::register) for a native that owns captured state
    /// (see [`BoxedNativeFn`]). Everything else is identical: the id is
    /// allocated the same way, the row means the same thing, and
    /// [`set_class`](Self::set_class), the effect audit and the compiler's
    /// name resolution treat the two kinds alike.
    pub fn register_boxed(
        &mut self,
        name: &str,
        func: BoxedNativeFn,
        effects: NativeEffects,
    ) -> NativeFnId {
        self.insert(name, NativeImpl::Boxed(func), effects)
    }

    fn insert(&mut self, name: &str, func: NativeImpl, effects: NativeEffects) -> NativeFnId {
        self.revision = next_revision();
        let id = NativeFnId(self.entries.len() as u32);
        self.entries.push(NativeFnEntry {
            name: name.to_string(),
            func,
            effects,
            signatures: Vec::new(),
        });
        // Last registration of a name wins, matching the scan this replaced:
        // it returned the *first* match, so a re-registration under an existing
        // name was previously unreachable. Overwriting is the more useful of
        // the two readings (a host replacing a builtin gets its own), and no
        // caller registers a duplicate today.
        self.by_name.insert(name.to_string(), id);
        id
    }

    /// Replace the effect row of an already-registered native: how a host
    /// marks an emitter it registered through a fixed-row path as a
    /// [`declare`](NativeEffects::declares), or a read as one that
    /// [`ticks`](NativeEffects::ticks). Bumps the table's revision, so a
    /// kept static analysis (which read the old row) is recomputed. Apply it
    /// before compiling the programs that call the native.
    pub fn set_effects(&mut self, id: NativeFnId, effects: NativeEffects) {
        self.revision = next_revision();
        let entry = &mut self.entries[id.0 as usize];
        entry.effects = effects;
    }

    /// Declare a parameter list for an already-registered native, so calls
    /// may pass its arguments by name. Opt-in, and applied by id after
    /// registration like [`set_effects`](Self::set_effects): a native that
    /// declares nothing keeps refusing names.
    ///
    /// `spec` is the parameter names in the order the native reads its
    /// arguments, comma-separated, a `?` marking each trailing optional one
    /// (`"x, y, w, h, color, alpha?"`). A native that dispatches on argument
    /// count declares each form with its own call; a named call takes the
    /// first declared form it fits (see [`bind_native_args`]).
    ///
    /// The names are the caller's vocabulary only. The native is still handed
    /// a positional argument list, exactly the one the equivalent positional
    /// call would have passed.
    pub fn declare_params(&mut self, id: NativeFnId, spec: &str) -> Result<(), String> {
        self.revision = next_revision();
        let sig = NativeSignature::parse(spec)?;
        self.entries[id.0 as usize].signatures.push(sig);
        Ok(())
    }

    /// Replace every parameter list of a native with `signatures` — what
    /// applying a `native fn` declaration does
    /// ([`Env::declare_natives`](crate::env::Env::declare_natives)), so
    /// applying the same interface twice is harmless.
    pub fn set_signatures(&mut self, id: NativeFnId, signatures: Vec<NativeSignature>) {
        self.revision = next_revision();
        self.entries[id.0 as usize].signatures = signatures;
    }

    /// The parameter lists a native declares; empty when it declares none.
    #[inline]
    pub fn signatures(&self, id: NativeFnId) -> &[NativeSignature] {
        &self.entries[id.0 as usize].signatures
    }

    /// The clock-value form of a builtin, if it has one: `floor`, `clamp`
    /// and the rest of [`crate::ramp::RampOp`].
    pub fn ramp_op(&self, id: NativeFnId) -> Option<crate::ramp::RampOp> {
        self.ramp_ops.iter().find(|(n, _)| *n == id).map(|(_, op)| *op)
    }

    /// The declared effect row of a native.
    pub fn effects(&self, id: NativeFnId) -> NativeEffects {
        self.entries[id.0 as usize].effects
    }

    /// Whether a call to this native can be part of a static value. See
    /// [`NativeConstness`]; `Dynamic` unless the native's row opted in with
    /// [`NativeEffects::CONST`], or it is one of the higher-order builtins,
    /// whose answer depends on the functions they are handed.
    pub fn constness(&self, id: NativeFnId) -> NativeConstness {
        let Some(entry) = self.entries.get(id.0 as usize) else {
            return NativeConstness::Dynamic;
        };
        let id = Some(id);
        // `forEach` is deliberately absent: it exists for its callback's
        // effects and returns nothing worth keeping.
        if id == self.intrinsic_map
            || id == self.intrinsic_filter
            || id == self.intrinsic_reduce
            || id == self.intrinsic_sort
            || id == self.intrinsic_sort_by
            || id == self.intrinsic_any
            || id == self.intrinsic_all
            || id == self.intrinsic_find
        {
            return NativeConstness::ConstIfCallbacksAre;
        }
        if entry.effects.is_const() {
            NativeConstness::Const
        } else {
            NativeConstness::Dynamic
        }
    }

    /// [`constness`](Self::constness) by name; `Dynamic` for a name nothing
    /// registered.
    pub fn constness_of_name(&self, name: &str) -> NativeConstness {
        match self.lookup_name(name) {
            Some(id) => self.constness(id),
            None => NativeConstness::Dynamic,
        }
    }

    /// Look up a native function by name.
    pub fn lookup_name(&self, name: &str) -> Option<NativeFnId> {
        self.by_name.get(name).copied()
    }

    /// Get the name of a native function by ID.
    pub fn get_name(&self, id: NativeFnId) -> &str {
        &self.entries[id.0 as usize].name
    }

    /// The function pointer of a native registered with
    /// [`register`](Self::register); `None` for a boxed native. To invoke
    /// either kind, use [`call`](Self::call).
    pub fn get_func(&self, id: NativeFnId) -> Option<NativeFn> {
        match self.entries[id.0 as usize].func {
            NativeImpl::Fn(f) => Some(f),
            NativeImpl::Boxed(_) => None,
        }
    }

    /// Invoke a native against `cxt`. The one call site for both kinds: a
    /// bare function pointer is called directly, a boxed native through its
    /// closure.
    #[inline]
    pub fn call(&self, id: NativeFnId, cxt: &mut PetalCxt) -> NativeResult {
        match &self.entries[id.0 as usize].func {
            NativeImpl::Fn(f) => f(cxt),
            NativeImpl::Boxed(f) => f(cxt),
        }
    }

    /// Number of registered native functions.
    pub fn count(&self) -> usize {
        self.entries.len()
    }
}

impl Default for NativeFnTable {
    fn default() -> Self {
        Self::new()
    }
}
