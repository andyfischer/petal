//! Env - The foundational data structure for the Petal runtime.
//!
//! Owns all programs and stacks. Most operations require an Env as context.
//! See docs/internals/Architecture.md for the surrounding runtime design.

use std::collections::HashMap;

use crate::backend::OptFlags;
use crate::backend::bytecode::BytecodeProgram;
use crate::compiler::Compiler;
use crate::execution_context::{ContextKey, ExecutionContext};
use crate::handle::{HandleClass, HandleClassId, HandleVal};
use crate::heap::Heap;
use crate::module::ModuleRegistry;
use crate::native_fn::{NativeEffects, NativeFn, NativeFnId, NativeFnTable};
use crate::observe::Observations;
use crate::policy::RunPolicy;
use crate::effect_audit::EffectAudit;
use crate::profile::VmProfile;
use crate::program::{Program, ProgramId, StateKey};
use crate::stack::{RuntimeStateKey, Stack, StackKey, StateMap};
use crate::stats::{AllocStats, DupStats};
use crate::symbol::SymbolTable;
use crate::trace::TraceBuffer;
use crate::value::Value;

mod compile;
mod fork;
mod gc;
mod host_io;
mod natives;
mod observations_json;
mod packages;
mod reload;
mod run;
pub(crate) mod spec_run;
mod state_json;
mod state_storage;
mod static_follow;
mod statics;
mod testing;

pub use reload::{ConfigSetError, FileChange, ProgramChange, ReloadOutcome, ReloadReport};
pub use state_storage::{StateStorageLoad, StateStorageSave, name_list as state_name_list};
pub use run::{FunctionParam, KeyedPass};
pub use static_follow::{StaleSeed, StaticReload};
pub use statics::{StaticSlotState, StaticValues};
pub use testing::{TestResult, TestStep};

pub struct Env {
    programs: HashMap<ProgramId, Program>,
    stacks: HashMap<StackKey, Stack>,
    native_fns: NativeFnTable,
    /// Interned symbol names ↔ ordinals, shared with the embedding host.
    symbols: SymbolTable,
    /// Execution-local state bundles (heap + runtime registries), one per
    /// isolated execution. Each `Stack` links to its context by key. See
    /// `execution_context::ExecutionContext`.
    contexts: HashMap<ContextKey, ExecutionContext>,
    /// The context used by no-stack accessor methods and by newly created
    /// stacks.
    default_context: ContextKey,
    next_context_id: u32,
    trace: TraceBuffer,
    /// Last value bound to each named IR term. Off by default; see
    /// [`crate::observe`].
    observations: Observations,
    /// Opt-in execution counters (opcodes, builtins, calls, GC). Off by
    /// default; see [`crate::profile`].
    profile: VmProfile,
    /// Opt-in audit of native effect declarations against observed behavior.
    /// Off by default; see [`crate::effect_audit`].
    effect_audit: EffectAudit,
    /// Opt-in audit of the static-value classifier against what static code
    /// was observed reading. Off by default; see [`crate::static_audit`].
    static_audit: crate::static_audit::StaticAudit,
    next_program_id: u32,
    next_stack_id: u32,
    /// How runs execute: optimizer passes, memoization, frame gating.
    policy: RunPolicy,
    /// Whether a reload keeps the static values the edit cannot have
    /// changed (see [`Env::set_static_follow`]).
    static_follow: bool,
    /// How a slow static rebuild is put off during a drag (see
    /// [`Env::set_static_debounce`]).
    static_debounce: Option<crate::static_cache::StaticDebounce>,
    /// Lazily-lowered bytecode, cached next to each `Program`. Populated on the
    /// first bytecode run of a program; an entry's presence means lowering
    /// succeeded. The stored `OptFlags` is the flag set the lowering was built
    /// with — when the active flags change (e.g. `--policy baseline`), the cache is
    /// re-lowered so in-place opcodes match the current optimization gate.
    bytecode: HashMap<ProgramId, (OptFlags, BytecodeProgram)>,
    /// Module resolution: in-memory registrations, search paths, and implicit
    /// imports. See docs/standard-docs/modules/index.md.
    modules: ModuleRegistry,
    /// How many times this env compiled a program and lowered one to
    /// bytecode (see [`Env::work_counters`]). `Cell`s because compiling takes
    /// `&self`.
    compile_count: std::cell::Cell<u64>,
    lower_count: std::cell::Cell<u64>,
    /// The parses of the source texts recent reloads compared, so a reload
    /// parses only the text that is new ([`crate::source_diff::ParseCache`]).
    /// A `RefCell` because [`Env::diff_program`] takes `&self`.
    reload_parses: std::cell::RefCell<crate::source_diff::ParseCache>,
    /// Host-registered foreign-object classes, indexed by `HandleClassId`.
    handle_classes: Vec<HandleClass>,
    /// Manifests that looked like packages and would not load, collected by
    /// the best-effort discovery [`Env::add_module_path`] does. Read with
    /// [`Env::package_errors`] — the CLI reports them, an embedder may not
    /// care that some directory on a search path has a broken `petal.toml`.
    package_errors: Vec<crate::error::LoadError>,
    /// The same, for the ambient `PETAL_PATH` directories scanned by
    /// [`Env::new`]. Kept apart from `package_errors` because the CLI treats
    /// the two differently: a `-I` the user typed that will not load is fatal,
    /// while a broken manifest somewhere on the machine's `PETAL_PATH` must
    /// not fail every command — `petal package list` reports it instead of
    /// swallowing it.
    ambient_package_errors: Vec<crate::error::LoadError>,
    /// Compile without linking; see [`Env::set_check_only`].
    check_only: bool,
    /// The host interfaces this `Env` provides, by name; see
    /// [`Env::provides`].
    provided: std::collections::BTreeMap<String, crate::package::Version>,
    /// The speculative run in progress, if any: the fork it runs and the
    /// hooks its VM consults (`crate::dm::spec`). Set only for the
    /// duration of one run.
    pub(crate) spec: Option<crate::backend::bytecode::vm::spec::ActiveSpec>,
    /// Handle classes whose methods a speculative run may call; see
    /// [`Env::mark_handle_class_spec_safe`].
    pub(crate) spec_safe_handles: std::collections::HashSet<u16>,
}

/// The interface every `Env` provides: the builtins, at the version of this
/// crate. A package that needs a newer core says `[requires] core = ">=x.y"`.
pub const CORE_INTERFACE: &str = crate::bundled::CORE_PACKAGE;

/// How a host's registered natives and its interface packages disagree; see
/// [`Env::verify_interface`].
#[derive(Debug, Default, Clone, PartialEq)]
pub struct InterfaceMismatch {
    /// Host natives a package declares (`native fn`) that the `Env` does not
    /// register, sorted. A script that uses one fails to load.
    pub unregistered: Vec<String>,
    /// Natives the `Env` registers, beyond the builtins, that no package
    /// declares, sorted. No script can reach one.
    pub undeclared: Vec<String>,
    /// Packages that could not be found, and modules that do not parse.
    pub problems: Vec<String>,
}

impl InterfaceMismatch {
    /// Nothing is wrong.
    pub fn is_empty(&self) -> bool {
        self.unregistered.is_empty() && self.undeclared.is_empty() && self.problems.is_empty()
    }
}

impl std::fmt::Display for InterfaceMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts = Vec::new();
        if !self.unregistered.is_empty() {
            parts.push(format!(
                "declared by the interface but not registered by the host: {}",
                self.unregistered.join(", ")
            ));
        }
        if !self.undeclared.is_empty() {
            parts.push(format!(
                "registered by the host but declared by no interface package (add a \
                 `native fn` for each): {}",
                self.undeclared.join(", ")
            ));
        }
        parts.extend(self.problems.iter().cloned());
        write!(f, "{}", parts.join("; "))
    }
}

impl std::error::Error for InterfaceMismatch {}

/// Name of the core prelude module: `import std`.
pub const STD_MODULE: &str = "std";

/// Petal source of the core prelude, standard-library helpers written in Petal
/// over the native builtins. Compiled into the binary (works with no
/// filesystem, e.g. wasm) and registered by [`Env::new`] as a permanent
/// implicit import. See `core/prelude/std.ptl`.
/// Read from `core/build.rs`'s copy, which drops whole-line comments in a
/// wasm build ([`crate::bundled::COMMENTS_STRIPPED`]).
pub const STD_PRELUDE: &str =
    include_str!(concat!(env!("OUT_DIR"), "/embedded/prelude/std.ptl"));

impl Env {
    /// Create a new environment
    pub fn new() -> Self {
        let mut native_fns = NativeFnTable::new();
        crate::builtins::register_builtins(&mut native_fns);
                let default_context = ContextKey(1);
        let mut contexts = HashMap::new();
        contexts.insert(default_context, ExecutionContext::new());
        let mut modules = ModuleRegistry::default();
        // The core prelude ships in every program as the one implicit
        // import.
        modules.register(STD_MODULE, STD_PRELUDE);
        modules.base_implicit_imports = vec![STD_MODULE.to_string()];
        // Libraries sitting on PETAL_PATH are available by package name, the
        // same as the ones a host adds with `add_module_path`. Discovery here
        // is non-fatal: PETAL_PATH is the machine's ambient setting, not this
        // program's argument, so a broken manifest somewhere on it must not
        // fail every Env in the process. The failures are still kept, so
        // `petal package list` can say why a library it was expected to find is
        // missing (see `ambient_package_errors`).
        let mut ambient_package_errors = Vec::new();
        for dir in std::env::var("PETAL_PATH")
            .unwrap_or_default()
            .split(':')
            .filter(|s| !s.is_empty())
        {
            let (packages, errors) = crate::package::discover_packages(std::path::Path::new(dir));
            ambient_package_errors.extend(errors);
            for package in packages {
                modules.add_search_package(package);
            }
        }
        Self {
            programs: HashMap::new(),
            stacks: HashMap::new(),
            native_fns,
            symbols: SymbolTable::new(),
            contexts,
            default_context,
            next_context_id: 2,
            trace: TraceBuffer::new(),
            observations: Observations::new(),
            profile: VmProfile::new(),
            effect_audit: EffectAudit::new(),
            static_audit: crate::static_audit::StaticAudit::from_env(),
            next_program_id: 1,
            next_stack_id: 1,
            policy: RunPolicy::from_env(),
            static_follow: true,
            static_debounce: Some(crate::static_cache::StaticDebounce::default()),
            bytecode: HashMap::new(),
            modules,
            compile_count: std::cell::Cell::new(0),
            lower_count: std::cell::Cell::new(0),
            reload_parses: Default::default(),
            handle_classes: Vec::new(),
            package_errors: Vec::new(),
            ambient_package_errors,
            check_only: false,
            spec: None,
            spec_safe_handles: Default::default(),
            provided: [(
                CORE_INTERFACE.to_string(),
                crate::package::Version::parse(env!("CARGO_PKG_VERSION"))
                    .expect("the crate version is a version"),
            )]
            .into_iter()
            .collect(),
        }
    }

    /// Announce that this host provides the interface `name` at `version`
    /// (`"0.4.0"`): it registers the natives the interface package of that
    /// name declares. A package states what it needs in its `petal.toml`
    /// (`[requires] ui = ">=0.4"`), and loading a program whose packages
    /// require an interface this `Env` does not provide — or provides at a
    /// version the requirement rejects — is a load error before any line
    /// runs. Call it where the host registers the natives; announcing a name
    /// again replaces its version.
    ///
    /// Errors when `version` is not a dotted number (`1`, `0.4`, `1.2.3`).
    pub fn provides(&mut self, name: &str, version: &str) -> Result<(), String> {
        let parsed = crate::package::Version::parse(version).ok_or_else(|| {
            format!("'{version}' is not a version (expected digits and dots, like 0.4.0)")
        })?;
        self.provided.insert(name.to_string(), parsed);
        Ok(())
    }

    /// [`provides`](Self::provides) for an interface package this host has
    /// registered ([`register_package`](Self::register_package) with its
    /// `petal.toml` among the sources, or [`add_package`](Self::add_package)):
    /// the interface is announced under the package's name at the version its
    /// manifest gives, so the two cannot drift apart. Errors when no such
    /// package is registered or its manifest has no (numeric) version.
    pub fn provides_package(&mut self, name: &str) -> Result<(), String> {
        let version = self
            .modules
            .packages()
            .into_iter()
            .find(|p| p.info.name == name)
            .ok_or_else(|| format!("no package named '{name}' is registered"))?
            .info
            .version
            .clone()
            .ok_or_else(|| {
                format!(
                    "package '{name}' has no version to provide — register its petal.toml \
                     with it (a source named \"petal.toml\"), or call provides(name, version)"
                )
            })?;
        self.provides(name, &version)
    }

    /// The interfaces this `Env` provides, `(name, version)`, sorted by name.
    /// Always includes `core`.
    pub fn provided_interfaces(&self) -> Vec<(String, String)> {
        self.provided
            .iter()
            .map(|(name, version)| (name.clone(), version.to_string()))
            .collect()
    }

    /// The version of the interface `name` this `Env` provides, if any.
    pub fn provided_version(&self, name: &str) -> Option<String> {
        self.provided.get(name).map(|v| v.to_string())
    }

    /// Check `program`'s required host interfaces
    /// ([`Program::requires`](crate::program::Program::requires)) against
    /// what this `Env` [provides](Self::provides). Every compile that is not
    /// [check-only](Self::set_check_only) runs this, before linking.
    pub fn check_requires(&self, program: &Program) -> Result<(), crate::error::LoadError> {
        let unmet: Vec<&crate::package::RequiredInterface> = program
            .requires
            .iter()
            .filter(|req| self.provided.get(&req.interface).is_none_or(|have| !req.version.matches(have)))
            .collect();
        if unmet.is_empty() {
            return Ok(());
        }
        // Name the packages the program imported, not the ones they bring in
        // (`bloom` requires `ui`, and so does `text_layout`, which bloom
        // imports): those are what the user wrote.
        let imported = Self::entry_import_roots(program);
        let mut interfaces: Vec<String> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        for req in &unmet {
            if interfaces.contains(&req.interface) {
                continue;
            }
            interfaces.push(req.interface.clone());
            let same: Vec<&&crate::package::RequiredInterface> =
                unmet.iter().filter(|r| r.interface == req.interface).collect();
            let direct: Vec<&&&crate::package::RequiredInterface> =
                same.iter().filter(|r| imported.contains(&r.package)).collect();
            let packages: Vec<String> = if direct.is_empty() {
                same.iter().map(|r| format!("'{}'", r.package)).collect()
            } else {
                direct.iter().map(|r| format!("`{}`", r.package)).collect()
            };
            let lead = if direct.is_empty() {
                format!("package {}", packages.join(", "))
            } else {
                format!("the program imports {}, which", packages.join(", "))
            };
            let verb = if direct.is_empty() && packages.len() > 1 { "require" } else { "requires" };
            problems.push(match self.provided.get(&req.interface) {
                None => format!(
                    "{lead} {verb} the host interface `{}` {}, and this host does not provide it",
                    req.interface, req.version
                ),
                Some(have) => format!(
                    "{lead} {verb} the host interface `{}` {}, and this host provides `{}` {have}",
                    req.interface, req.version, req.interface
                ),
            });
        }
        Err(crate::error::LoadError::message(
            crate::error::Phase::Link,
            format!(
                "{} — the program cannot run here{}",
                problems.join("; "),
                crate::native_decl::host_advice(
                    &interfaces,
                    if interfaces.len() == 1 { "it" } else { "them" }
                )
            ),
        ))
    }

    /// The top-level package (or module) names the entry file of `program`
    /// imports itself: `ui` for `import ui/draw`.
    fn entry_import_roots(program: &Program) -> Vec<String> {
        program
            .imports
            .entry
            .iter()
            .filter(|i| !i.implicit)
            .map(|i| i.module.split('/').next().unwrap_or(&i.module).to_string())
            .collect()
    }

    /// Compile without linking: a program may declare (`native fn`) natives
    /// this `Env` does not register. For tools that only *check* a program —
    /// `petal lint`, the LSP, suggest — which answer for a host's
    /// natives from the host's interface module without being that host.
    /// Running such a program still fails, at the first call to a native
    /// that is not there ("Unknown builtin").
    ///
    /// Off by default: loading a program into an `Env` means it is about to
    /// run, and a missing native is then a load error before any line does.
    pub fn set_check_only(&mut self, on: bool) {
        self.check_only = on;
    }

    /// Bind `modules` in every program as a host's implicit prelude: like the
    /// core prelude `std`, reference-gated, every export bare and at the
    /// lowest precedence. Hosts have no implicit imports (a script imports
    /// its host's interface); this is for a tool that models a host which
    /// once had one, as a project's `petal.toml` `[host] imports` describes
    /// it (`petal lsp`, see `lsp/host.rs`).
    pub(crate) fn add_tooling_implicit_imports(&mut self, modules: &[String]) {
        for module in modules {
            if !self.modules.base_implicit_imports.contains(module) {
                self.modules.base_implicit_imports.push(module.clone());
            }
        }
    }

    /// Run `f` with `modules` bound as implicit imports
    /// ([`add_tooling_implicit_imports`](Self::add_tooling_implicit_imports)),
    /// and unbind them afterwards: for a tool whose one `Env` reads files of
    /// several projects, each with its own `[host]`.
    pub(crate) fn with_tooling_implicit_imports<T>(
        &mut self,
        modules: &[String],
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved = self.modules.base_implicit_imports.clone();
        self.add_tooling_implicit_imports(modules);
        let out = f(self);
        self.modules.base_implicit_imports = saved;
        out
    }

    /// Whether this `Env` compiles without linking
    /// ([`set_check_only`](Self::set_check_only)).
    pub fn is_check_only(&self) -> bool {
        self.check_only
    }

    /// Linking: every native a module of `program` declares with `native fn`
    /// and the program's code refers to must be registered here. The error names each declaring module and its
    /// missing natives — a few, then "+N more".
    ///
    /// Every compile this `Env` does runs this (unless it is
    /// [check-only](Self::set_check_only)), so a host normally never calls
    /// it; it is public for a host that builds a `Program` some other way.
    pub fn link_program(&self, program: &Program) -> Result<(), crate::error::LoadError> {
        match crate::native_decl::missing_natives_message(
            &program.native_links,
            |name| self.native_fns.lookup_name(name).is_some(),
            &Self::entry_import_roots(program),
        ) {
            Some(message) => Err(crate::error::LoadError::message(
                crate::error::Phase::Link,
                message,
            )),
            None => Ok(()),
        }
    }

    /// Apply a native interface to this `Env`'s registered natives: every
    /// `native fn` declared in `source` gives the native it binds its
    /// parameter lists, so a call may pass that native's arguments by name
    /// (`fill(x: 0, y: 0, w: 10, h: 10)`). This is how a host's natives get
    /// the parameter names its interface module declares — call it after
    /// registering the natives, with the same source the host registers as
    /// the module. The builtins get theirs from the bundled `core` package
    /// without being asked.
    ///
    /// A declaration replaces whatever parameter lists the native had
    /// ([`declare_native_params`](Self::declare_native_params) included), so
    /// applying an interface twice is harmless.
    ///
    /// Returns the host names `source` declares that are *not* registered
    /// here, in no particular order — empty when the host provides its whole
    /// interface. Errors when `source` does not parse, or declares one name
    /// for two host natives.
    pub fn declare_natives(&mut self, source: &str) -> Result<Vec<String>, String> {
        let decls = crate::native_decl::NativeDecls::parse(source)?;
        Ok(decls.apply_to(&mut self.native_fns))
    }

    /// Set how subsequent runs execute (see [`RunPolicy`]). Changing the
    /// optimizer passes re-lowers each program on its next run; changing
    /// memoization or gating does not.
    ///
    /// Set it between runs, not inside one: a re-lowering mid-run would leave
    /// live frames pointing into code that no longer exists.
    pub fn set_policy(&mut self, policy: RunPolicy) {
        self.policy = policy;
    }

    /// The active run policy. Starts as [`RunPolicy::from_env`].
    pub fn policy(&self) -> RunPolicy {
        self.policy
    }

    /// Ensure `pid`'s program is lowered to bytecode and cached. Returns the
    /// lowering error (naming the first unlowered op) if it cannot be lowered.
    pub(crate) fn ensure_bytecode(&mut self, pid: ProgramId) -> Result<(), String> {
        let flags = self.effective_opt_flags();
        // Serve the cache only if it was lowered with the flags in effect now.
        if self.bytecode.get(&pid).map(|(f, _)| *f) == Some(flags) {
            return Ok(());
        }
        // The lowering and the audit both read the static classification:
        // work it out once, here, and leave it beside the program for them
        // and for whoever asks next (`static_classify::analyze_kept`). A
        // compile that checked a `const` has already left it. Memoization
        // reads the dependency classes' hints from it too.
        if flags.static_cache || self.static_audit.enabled || self.policy.memo {
            self.keep_static_analysis(pid);
        }
        let program = self.programs.get(&pid).ok_or("Program not found")?;
        self.lower_count.set(self.lower_count.get() + 1);
        // Builtin names are bound to native ids there, once, rather than per
        // call, and the trivial builtins selected as intrinsics.
        let mut bc = self.lower_with(program, flags)?;
        // The static audit indexes the root code it is about to watch, and in
        // its static-only mode rewrites it (see `crate::static_audit`).
        if self.static_audit.enabled {
            let analysis = crate::static_classify::analyze_kept(program, &self.native_fns);
            self.static_audit.prepare(pid, program, &mut bc, &analysis)?;
        }
        self.bytecode.insert(pid, (flags, bc));
        Ok(())
    }

    /// Classify `pid`'s program unless the classification kept beside it
    /// still holds (same natives, same term graph), and keep the answer
    /// there ([`Program::static_analysis`]).
    fn keep_static_analysis(&mut self, pid: ProgramId) {
        let Some(program) = self.programs.get(&pid) else { return };
        let held = program
            .static_analysis
            .as_ref()
            .is_some_and(|k| k.get(program, &self.native_fns).is_some());
        if held {
            return;
        }
        let analysis = crate::static_classify::analyze(program, &self.native_fns);
        let kept = crate::static_classify::KeptAnalysis::new(program, &self.native_fns, analysis);
        if let Some(program) = self.programs.get_mut(&pid) {
            program.static_analysis = Some(kept);
        }
    }

    /// How much front-end and lowering work this env has done since it was
    /// created: the number of source compiles (every `load_program*` and
    /// `compile_program*`, successful or not) and the number of bytecode
    /// lowerings. A host or a test reads the difference across a reload to
    /// see what the reload cost: an incremental one
    /// ([`reload_program`](Self::reload_program) reporting `relocated` or
    /// `patched`) adds nothing to either.
    pub fn work_counters(&self) -> WorkCounters {
        WorkCounters {
            compiles: self.compile_count.get(),
            lowerings: self.lower_count.get(),
        }
    }

    /// Lower `pid` to bytecode now, under the current policy, instead of on
    /// its first run. A host that wants the cost of a reload paid at the
    /// reload (not as a hitch in the next frame) calls this after
    /// [`reload_program`](Self::reload_program); it is a no-op when the
    /// lowering is already cached.
    pub fn lower_program(&mut self, pid: ProgramId) -> Result<(), String> {
        self.ensure_bytecode(pid)
    }

    /// The bytecode `pid` runs, disassembled: the cached lowering itself
    /// (lowering first if the program has not run yet), not a fresh one. The
    /// text `petal show bytecode` prints for the same program and policy.
    pub fn bytecode_text(&mut self, pid: ProgramId) -> Result<String, String> {
        self.ensure_bytecode(pid)?;
        let program = self.programs.get(&pid).ok_or("Program not found")?;
        let (_, bc) = self.bytecode.get(&pid).ok_or("Program not lowered")?;
        Ok(crate::backend::bytecode::disasm::render_text(bc, program))
    }

    /// The configured flags plus the ones the *current* debug facilities
    /// require. Observation and the `explain` trace both read per-instruction
    /// results, so turning either on holds back the optimization that would
    /// delete the instructions they read (see
    /// [`OptFlags::preserve_observations`]). Because the result is the bytecode
    /// cache key, toggling a facility re-lowers the program on the next run
    /// rather than silently running code compiled for the other setting.
    ///
    /// Toggle between runs, not inside one: a re-lowering mid-run would leave
    /// live frames pointing into code that no longer exists.
    fn effective_opt_flags(&self) -> OptFlags {
        let mut flags = self.policy.opts;
        flags.preserve_observations |= self.observations.enabled || self.trace.enabled;
        flags.preserve_trace |= self.trace.enabled;
        // A run the static cache skips records nothing for the trace, and
        // the static audit watches static code run (in its static-only mode
        // it rewrites the root code itself): the cache is off under either.
        // Observations it reports itself, from what each segment observed
        // when it last executed (`crate::static_cache`, "Observations").
        let audited = self.static_audit.enabled && !self.static_audit.keeps_static_values();
        // A value the cache keeps was built by an earlier run (or an earlier
        // lowering, across a reload): element tracing wants every element of
        // this run built by this run, so its origin names this program's terms.
        let elements_traced = self
            .contexts
            .get(&self.default_context)
            .is_some_and(|c| c.trace_elements);
        if flags.preserve_trace || audited || elements_traced {
            flags.static_cache = false;
        }
        flags
    }

    /// Seed the random-number generator of every execution context in this
    /// env, so `random()` / `random_int()` / `choose()` replay identically.
    ///
    /// Apply it *once*, before the first run: the PRNG then advances naturally
    /// across runs, `reset_stack` frames and forks (a fork copies the state it
    /// was forked at), which is what makes a whole multi-frame session — not
    /// just its first frame — reproducible. Re-seeding every frame would
    /// instead hand every frame the same numbers.
    ///
    /// Seed 0 is remapped ([`normalize_seed`](crate::builtins::normalize_seed)),
    /// since xorshift has no valid zero state.
    pub fn set_seed(&mut self, seed: u64) {
        let state = crate::builtins::normalize_seed(seed);
        for ctx in self.contexts.values_mut() {
            ctx.rng_state = state;
        }
        // A reseeded stream draws different numbers: any run that drew from
        // it is stale (and one that did not is unaffected, but the record
        // cannot say which draws would come next, so force).
        for stack in self.stacks.values_mut() {
            stack.run_deps.force();
        }
    }

    /// Turn stdout echoing of `print` on or off for every execution context in
    /// this env (see [`ExecutionContext::echo`]).
    ///
    /// Prints always accumulate in the context's output buffer; `echo` only
    /// controls whether they *also* go to the process's real stdout. It is
    /// off by default: an embedder drains prints with
    /// [`take_output`](Self::take_output) and decides where they go, so its
    /// stdout carries only what it writes there itself. A host that wants a
    /// script's prints on its terminal as they happen — `petal run` — turns
    /// it on.
    ///
    /// Like [`set_seed`](Self::set_seed), apply it before the first run;
    /// contexts created later (forks) inherit the setting from their parent.
    pub fn set_echo(&mut self, on: bool) {
        for ctx in self.contexts.values_mut() {
            ctx.set_echo(on);
        }
    }

    /// Turn the value-duplication and heap-allocation counters on or off for
    /// every execution context in this env (see [`crate::stats`]). They start
    /// on in debug builds and off in release ones; `petal run --report dups` and
    /// `petal bench` switch them on. Like [`set_echo`](Self::set_echo), apply
    /// it before the first run; forks inherit the setting.
    pub fn set_heap_stats(&mut self, on: bool) {
        for ctx in self.contexts.values_mut() {
            ctx.heap.set_stats_enabled(on);
        }
    }

    /// Shared access to one execution context.
    fn ctx(&self, ck: ContextKey) -> &ExecutionContext {
        self.contexts.get(&ck).expect("context exists")
    }

    /// Mutable access to one execution context.
    fn ctx_mut(&mut self, ck: ContextKey) -> &mut ExecutionContext {
        self.contexts.get_mut(&ck).expect("context exists")
    }

    /// Resolve the context a stack is bound to. `None` if the stack is unknown.
    /// The basis of the `*_for(stack)` accessors that reach a fork's own heap /
    /// output / bindings rather than the default context.
    fn ctx_for(&self, stack_id: StackKey) -> Option<ContextKey> {
        self.stacks.get(&stack_id).map(|s| s.context)
    }

    /// Create a new execution stack for a program
    pub fn create_stack(&mut self, program_id: ProgramId) -> Result<StackKey, String> {
        // Validate the program exists (the stack references it by id).
        self.programs.get(&program_id).ok_or("Program not found")?;

        let key = StackKey(self.next_stack_id);
        self.next_stack_id += 1;

        // The bytecode VM pushes its own root frame on the first step of a run
        // (gated by `vm_started`), so a freshly created stack needs no frame.
        let stack = Stack::new(key, program_id, self.default_context);

        self.stacks.insert(key, stack);
        Ok(key)
    }

    /// Where the random stream of the default context stands. Put it back with
    /// [`set_rng_state`](Self::set_rng_state) to draw the same numbers again.
    pub fn rng_state(&self) -> u64 {
        self.contexts.get(&self.default_context).map_or(0, |c| c.rng_state)
    }

    /// Continue the random stream from a state [`rng_state`](Self::rng_state)
    /// gave.
    pub fn set_rng_state(&mut self, state: u64) {
        for ctx in self.contexts.values_mut() {
            ctx.rng_state = state;
        }
    }

    /// Access the shared trace buffer (for recording/queries).
    pub fn trace(&self) -> &TraceBuffer {
        &self.trace
    }

    /// Mutable access to the trace buffer (to enable/clear/configure).
    pub fn trace_mut(&mut self) -> &mut TraceBuffer {
        &mut self.trace
    }

    /// Access the observation buffer — the last value bound to each named IR
    /// term. Read it by name with
    /// [`get_observations_json`](Self::get_observations_json).
    pub fn observations(&self) -> &Observations {
        &self.observations
    }

    /// Mutable access to the observation buffer (to enable/clear it). Recording
    /// is off by default: `env.observations_mut().enable()` turns it on for
    /// every subsequent run.
    pub fn observations_mut(&mut self) -> &mut Observations {
        &mut self.observations
    }

    /// Execution counters for the last profiled span — opcode and builtin
    /// histograms, call and GC totals. Empty unless profiling was enabled; see
    /// [`crate::profile`].
    pub fn profile(&self) -> &VmProfile {
        &self.profile
    }

    /// Mutable access to the execution counters. Profiling is off by default:
    /// `env.profile_mut().set_enabled(true)` turns it on for subsequent runs
    /// (and clears whatever was already counted).
    pub fn profile_mut(&mut self) -> &mut VmProfile {
        &mut self.profile
    }

    /// The profile report for program `pid`: [`VmProfile::report`] plus the
    /// per-function section, whose function slots are resolved against `pid`'s
    /// bytecode (the lowering that ran). `elapsed` is the wall time measured.
    pub fn profile_report(
        &self,
        pid: ProgramId,
        elapsed: Option<std::time::Duration>,
        top_n: usize,
    ) -> String {
        let bc = self.bytecode.get(&pid).map(|(_, bc)| bc);
        let program = self.programs.get(&pid);
        self.profile.report_with_lines(
            elapsed,
            |nid| self.native_fn_name(nid),
            |slot| {
                let bc = bc?;
                if slot == 0 {
                    return Some("<root>".to_string());
                }
                let f = bc.fns.get(slot - 1)?;
                let name = f.name.as_deref().unwrap_or("<fn>");
                // `file:line` of the body's first instruction with a source
                // position: tells same-named functions in different modules
                // apart, and places anonymous ones.
                let at = program.and_then(|p| {
                    let span = f.origins.iter().flatten().find_map(|&t| {
                        p.source_map.get(t).filter(|s| s.start.line > 0)
                    })?;
                    Some(match p.source_map.file_name_for_span(span) {
                        Some(file) => {
                            let file = file.rsplit('/').next().unwrap_or(file);
                            format!(" {file}:{}", span.start.line)
                        }
                        None => match &self.profile.entry_name {
                            Some(n) => format!(" {n}:{}", span.start.line),
                            None => format!(" line {}", span.start.line),
                        },
                    })
                });
                Some(format!("{name}{}", at.unwrap_or_default()))
            },
            |file| self.profile_file_name(pid, file),
            top_n,
        )
    }

    /// What to print for a [`SourceLine::file`](crate::profile::SourceLine)
    /// of program `pid`: the file's name without its directories, or for
    /// source that came with no name [`VmProfile::entry_name`], else `<entry>`. `None` when the program
    /// has no such file (it was reloaded with fewer).
    pub fn profile_file_name(&self, pid: ProgramId, file: u16) -> Option<String> {
        let program = self.programs.get(&pid)?;
        let entry = || {
            self.profile
                .entry_name
                .clone()
                .unwrap_or_else(|| "<entry>".to_string())
        };
        let Some(source) = program.source_map.file(crate::source_map::FileId(file)) else {
            // A program compiled with no file table has the entry file only.
            return (file == 0).then(entry);
        };
        let name = source.name.as_str();
        Some(match name.rsplit('/').next() {
            Some(base) if !base.is_empty() && base != crate::module::INLINE_ENTRY_NAME => {
                base.to_string()
            }
            _ => entry(),
        })
    }

    /// Turn the native effect audit on (or off) for subsequent runs: every
    /// native call is then classified by inference as well as by its row, and
    /// the two are compared in [`effect_audit_report`](Self::effect_audit_report).
    /// Turning it on clears whatever was already observed.
    pub fn set_effect_audit(&mut self, on: bool) {
        self.effect_audit.set_enabled(on);
    }

    /// What the audit has observed so far; see [`crate::effect_audit`].
    pub fn effect_audit(&self) -> &EffectAudit {
        &self.effect_audit
    }

    /// The audit's findings against the registered natives' declared rows.
    pub fn effect_audit_report(&self) -> crate::effect_audit::Report {
        self.effect_audit.report(&self.native_fns, &self.symbols)
    }

    /// Turn the static-value audit on (or off) for subsequent runs: while a
    /// top-level term the classifier calls static is being evaluated, every
    /// dynamic input it touches is recorded, and
    /// [`static_audit_report`](Self::static_audit_report) lists them. In
    /// [`StaticOnly`](crate::static_audit::StaticAuditMode::StaticOnly) mode a
    /// run evaluates the static top-level statements and nothing else.
    ///
    /// Setting the mode clears what was observed and drops every cached
    /// lowering, so set it between runs, never inside one. See
    /// [`crate::static_audit`].
    pub fn set_static_audit(&mut self, mode: crate::static_audit::StaticAuditMode) {
        self.static_audit.set_mode(mode);
        self.bytecode.clear();
    }

    /// In the audit's [`StaticOnly`](crate::static_audit::StaticAuditMode::StaticOnly)
    /// mode, leave the static-value cache as the policy has it instead of
    /// forcing it off: the build of the static declarations alone, with what
    /// it builds kept between runs. That is the static part of a frame as a
    /// host with the cache runs it, for a program whose host is not here to
    /// run the rest, and it is for measuring (`test/benchmarks/harness/static_frame.rs`):
    /// a run the cache skips is not watched, so use the plain mode to audit.
    /// Off by default.
    pub fn set_static_only_keeps(&mut self, on: bool) {
        self.static_audit.keeps = on;
    }

    /// The mode [`set_static_audit`](Self::set_static_audit) left.
    pub fn static_audit_mode(&self) -> crate::static_audit::StaticAuditMode {
        self.static_audit.mode()
    }

    /// What the static audit has caught so far, with declarations, natives
    /// and positions named.
    pub fn static_audit_report(&self) -> crate::static_audit::Report {
        self.static_audit
            .report(|pid| self.programs.get(&pid), &self.native_fns, &self.symbols)
    }

    /// Get a reference to a loaded program
    pub fn get_program(&self, id: ProgramId) -> Option<&Program> {
        self.programs.get(&id)
    }

    /// Get a mutable reference to a loaded program — for a tool that adds
    /// diagnostics of its own after the compile (`petal lint`).
    pub fn get_program_mut(&mut self, id: ProgramId) -> Option<&mut Program> {
        let program = self.programs.get_mut(&id)?;
        // Whatever the caller changes, the classification kept beside the
        // program was of what it was before.
        program.static_analysis = None;
        Some(program)
    }

    /// Reset a stack to re-run while keeping state
    pub fn reset_stack(&mut self, stack_id: StackKey) -> Result<(), String> {
        let stack = self.stacks.get_mut(&stack_id).ok_or("Stack not found")?;

        // Keep state, reset execution; the VM re-pushes its root frame on the
        // next run (gated by `vm_started`, cleared by `reset_execution`).
        let ck = stack.context;
        stack.reset_execution();

        // A stack reset is the per-frame boundary (a host resets before each
        // frame's run).
        if let Some(ctx) = self.contexts.get_mut(&ck) {
            // Element origins describe one run's elements, like the emit
            // origins a host drains per frame.
            ctx.element_origins.clear();
            ctx.element_counts.clear();
        }

        Ok(())
    }

    /// Turn call-site attribution of buffered output on or off for the default
    /// context (see
    /// [`ExecutionContext::enable_emit_trace`](crate::execution_context::ExecutionContext::enable_emit_trace)).
    ///
    /// A host turns this on when it wants to map emitted values — draw commands,
    /// most usefully — back to the code that produced them, and reads the result
    /// with [`take_output_origins`](Self::take_output_origins). Off by default,
    /// so a production run never pays for it.
    ///
    /// Turning it on drops the memo records of every stack in the default
    /// context: a record made while tracing was off kept no origins, and a
    /// replay of it would hand back emits attributed to nothing. The next run
    /// re-runs those calls and records them with their origins.
    pub fn enable_emit_trace(&mut self, on: bool) {
        let ck = self.default_context;
        if on && !self.ctx(ck).trace_emit {
            for stack in self.stacks.values_mut().filter(|s| s.context == ck) {
                stack.memo.clear();
            }
        }
        self.ctx_mut(ck).enable_emit_trace(on);
    }

    /// Turn element-origin tracing on or off for the default context (see
    /// [`ExecutionContext::element_origins`](crate::execution_context::ExecutionContext::element_origins)).
    ///
    /// While it is on, every element a run builds records the term that built
    /// it and the call chain that reached it, read back with
    /// [`element_origin`](Self::element_origin). It is how a host maps an
    /// element it received (in an output buffer, a return value, a binding)
    /// back to the source that made it. Off by default; when off, building an
    /// element pays one bool check.
    ///
    /// While it is on, the static-value cache and memoization are off, so
    /// every element the run hands out was built by that run: a kept or
    /// replayed value would carry the origin of the run (and call site, and
    /// program) that first built it. Turning it off drops what was recorded.
    pub fn enable_element_trace(&mut self, on: bool) {
        let ck = self.default_context;
        self.ctx_mut(ck).enable_element_trace(on);
    }

    /// Whether element tracing is on for the default context.
    pub fn element_trace_enabled(&self) -> bool {
        self.ctx(self.default_context).trace_elements
    }

    /// Where element `id` was built, if element tracing was on when it was
    /// (see [`enable_element_trace`](Self::enable_element_trace)). Resolve
    /// [`ElementOrigin::term`](crate::execution_context::ElementOrigin::term)
    /// through the program's source map for its span, and a prop's input
    /// through [`crate::provenance::element_prop_term`] and
    /// [`crate::provenance::trace_value`].
    pub fn element_origin(
        &self,
        id: crate::heap::ElementId,
    ) -> Option<&crate::execution_context::ElementOrigin> {
        self.ctx(self.default_context).element_origin(id)
    }

    /// Every recorded element origin of the default context, in no particular
    /// order. Includes elements of earlier runs that no collection has swept
    /// yet, until [`reset_stack`](Self::reset_stack) clears them.
    pub fn element_origins(
        &self,
    ) -> impl Iterator<Item = (crate::heap::ElementId, &crate::execution_context::ElementOrigin)> {
        self.ctx(self.default_context)
            .element_origins
            .iter()
            .map(|(id, o)| (*id, o))
    }

    /// How many recorded elements were built at construction site `term`, by
    /// any call chain: the site's fan-out. One means editing the site changes
    /// only that element.
    pub fn element_site_count(&self, term: crate::program::TermId) -> usize {
        self.ctx(self.default_context)
            .element_origins
            .values()
            .filter(|o| o.term == term)
            .count()
    }

    /// Whether emit tracing is on for the default context.
    pub fn emit_trace_enabled(&self) -> bool {
        self.ctx(self.default_context).trace_emit
    }

    /// Classify every top-level declaration of `program` as static data, a
    /// function or dynamic, against this `Env`'s natives: the reason chain
    /// for a dynamic one, whether dynamic code reads a static one, and the
    /// declarations each depends on. Nothing is run and nothing changes. See
    /// [`crate::static_classify`]; `petal show static` prints the result.
    ///
    /// `program` should be one this `Env` compiled (or one compiled against
    /// the same natives): a native this `Env` does not register is dynamic.
    ///
    /// Served from the classification kept beside the program when the
    /// compile or the lowering left one that still holds; the classifier
    /// runs otherwise.
    pub fn static_report(&self, program: &Program) -> crate::static_classify::StaticReport {
        match crate::static_classify::analyze_kept(program, &self.native_fns) {
            std::borrow::Cow::Borrowed(kept) => kept.report.clone(),
            std::borrow::Cow::Owned(analysis) => analysis.report,
        }
    }

    /// [`static_report`](Self::static_report), keeping the class of every
    /// term for a caller that walks the graph.
    pub fn static_analysis(&self, program: &Program) -> crate::static_classify::StaticAnalysis {
        crate::static_classify::analyze_kept(program, &self.native_fns).into_owned()
    }

    /// The dependency classes of every function of `program` against this
    /// `Env`'s natives, and the `never-replays` findings, as text: what
    /// `petal show static --deps` prints, for a host whose natives the CLI
    /// does not have (`crate::static_classify::dep_classes`).
    pub fn dep_classes_report(&self, program: &Program, all_modules: bool) -> String {
        crate::static_classify::analyze_kept(program, &self.native_fns)
            .dep_classes()
            .render(program, all_modules)
    }

    /// The functions of `program`'s entry file (or of every module) whose
    /// calls never (or rarely) replay from the memo table, and why, judged
    /// against this `Env`'s natives: the `never-replays` lint as data.
    pub fn replay_findings(
        &self,
        program: &Program,
        all_modules: bool,
    ) -> Vec<crate::static_classify::ReplayFinding> {
        crate::static_classify::analyze_kept(program, &self.native_fns)
            .dep_classes()
            .findings(program, all_modules)
    }

    /// [`static_analysis`](Self::static_analysis) worked out from nothing,
    /// whatever is kept beside the program: what the kept one is tested
    /// against.
    pub fn static_analysis_from_scratch(
        &self,
        program: &Program,
    ) -> crate::static_classify::StaticAnalysis {
        crate::static_classify::analyze(program, &self.native_fns)
    }

    // ── Heap access ──────────────────────────────────────────────

    pub fn heap(&self) -> &Heap {
        &self.ctx(self.default_context).heap
    }

    pub fn heap_mut(&mut self) -> &mut Heap {
        let ck = self.default_context;
        &mut self.ctx_mut(ck).heap
    }

    /// The default context's closures and overload sets — collected with the
    /// heap (see [`ClosureTable`](crate::closure_table::ClosureTable)). Host
    /// introspection: a per-frame embedder watches `closure_count()` to see
    /// that re-running a program is not accumulating closures.
    pub fn closures(&self) -> &crate::closure_table::ClosureTable {
        &self.ctx(self.default_context).closures
    }

    /// Heap of the context a specific stack is bound to. For a forked stack this
    /// is the fork's own heap — the one its state `Value` ids resolve against —
    /// not the default context's. Use this (not [`heap`](Self::heap)) to decode
    /// or diff a fork's objects. `None` if the stack is unknown.
    pub fn heap_for(&self, stack_id: StackKey) -> Option<&Heap> {
        self.ctx_for(stack_id).map(|ck| &self.ctx(ck).heap)
    }

    /// Mutable [`heap_for`](Self::heap_for): the heap of a specific stack's
    /// context, e.g. to allocate inputs directly into a fork before running it.
    pub fn heap_for_mut(&mut self, stack_id: StackKey) -> Option<&mut Heap> {
        let ck = self.ctx_for(stack_id)?;
        Some(&mut self.ctx_mut(ck).heap)
    }

    // ── Duplication statistics ───────────────────────────────────

    /// Value-duplication statistics for the default execution context. Counts
    /// copy-on-write duplications and fork copies; all zero unless collection
    /// is on ([`set_heap_stats`](Self::set_heap_stats)). See [`crate::stats`].
    pub fn dup_stats(&self) -> &DupStats {
        self.ctx(self.default_context).dup_stats()
    }

    /// Heap-allocation statistics (objects created per kind) for the default
    /// execution context. See [`crate::stats`].
    pub fn alloc_stats(&self) -> &AllocStats {
        self.ctx(self.default_context).alloc_stats()
    }

    /// Allocation statistics for the context a specific stack is bound to.
    /// `None` if the stack is unknown.
    pub fn alloc_stats_for(&self, stack_id: StackKey) -> Option<&AllocStats> {
        self.ctx_for(stack_id).map(|ck| self.ctx(ck).alloc_stats())
    }

    // ── State inspection ─────────────────────────────────────────

    /// Get the current value of a single top-level state variable.
    /// For state reached through a call path, use `get_all_state` and filter by
    /// base key.
    ///
    /// # Contract: the returned `Value` is a snapshot, not a handle
    /// Read it — or copy what you need out of it — **before the next run of this
    /// stack**, and do not stash it. A container id in a state slot may be
    /// mutated *in place* by a later run: the escape analysis
    /// (`backend::bytecode::escape`, "the `state`-backed accumulator") proves the
    /// slot's id is the program's alone and lets a frame-loop simulation update
    /// its arrays without cloning them every write. A `Value` held across a run
    /// would observe those updates instead of the values it was handed.
    ///
    /// In-tree this holds by construction: the only non-test caller is
    /// [`Env::get_state_json`], which serializes immediately.
    pub fn get_state(&self, stack_id: StackKey, key: StateKey) -> Option<Value> {
        let stack = self.stacks.get(&stack_id)?;
        // Top-level state runs on the root frame, whose path is empty.
        let runtime_key = RuntimeStateKey {
            base: key,
            path: smallvec::SmallVec::new(),
        };
        stack.state.get(&runtime_key).copied()
    }

    /// Get all current state as a reference to the HashMap.
    ///
    /// The same snapshot contract as [`Env::get_state`] applies to every `Value`
    /// in the map: read it before the next run of this stack, and do not retain
    /// it — a later run may mutate a state container's backing store in place.
    pub fn get_all_state(&self, stack_id: StackKey) -> Option<&StateMap> {
        self.stacks.get(&stack_id).map(|s| &s.state)
    }

    /// Set a top-level state variable's value directly.
    ///
    /// The stack takes ownership of `value`: pass a container the caller does
    /// not otherwise hold or share with another slot, since a later run may
    /// mutate it in place (the counterpart of the [`Env::get_state`] contract).
    /// The in-tree caller, [`Env::set_state_from_json`], allocates a fresh value
    /// per call.
    pub fn set_state(&mut self, stack_id: StackKey, key: StateKey, value: Value) {
        let runtime_key = RuntimeStateKey {
            base: key,
            path: smallvec::SmallVec::new(),
        };
        // A `state var`'s slot holds a cell, and the script reads that cell —
        // replacing the slot outright would strand every `CellRead` compiled
        // against it. Write *through* the cell instead, which is also what the
        // caller means: they are setting the variable, not the box.
        let existing = self
            .stacks
            .get(&stack_id)
            .and_then(|s| s.state.get(&runtime_key).copied());
        // State edited from outside is a change the run's dependency record
        // cannot see: the next frame must run.
        self.invalidate_run(stack_id);
        if let Some(Value::Cell(cell)) = existing {
            let ck = self.ctx_for(stack_id).unwrap_or(self.default_context);
            self.ctx_mut(ck).heap.cell_write(cell, value);
            return;
        }
        if let Some(stack) = self.stacks.get_mut(&stack_id) {
            stack.state.insert(runtime_key, value);
        }
    }

    // ── State key name resolution ────────────────────────────────

    /// Build a map from StateKey → variable name by scanning program terms.
    /// O(n) over terms, call once or on hot-reload.
    pub fn state_key_names(&self, program_id: ProgramId) -> HashMap<StateKey, String> {
        let mut map = HashMap::new();
        if let Some(program) = self.programs.get(&program_id) {
            for (sk, name) in program.state_terms() {
                if let Some(name) = name {
                    map.entry(sk).or_insert_with(|| name.clone());
                }
            }
        }
        map
    }

    // ── State snapshots ──────────────────────────────────────────

    /// Clone all state values. Cheap since Value is Copy.
    ///
    /// `memo(key)` cache entries are left out: they are not state, so a
    /// [`restore_state`](Self::restore_state) of the snapshot drops them and
    /// the next run recomputes whatever it asks for.
    pub fn snapshot_state(&self, stack_id: StackKey) -> Option<StateMap> {
        self.stacks.get(&stack_id).map(|s| {
            s.state
                .iter()
                .filter(|(k, _)| !k.is_memo())
                .map(|(k, v)| (k.clone(), *v))
                .collect()
        })
    }

    /// Restore state from a previous snapshot, replacing all current state.
    /// Takes any collection of slots, so a map built by the caller with the
    /// standard hasher is accepted as well as a [`snapshot_state`](Self::snapshot_state).
    pub fn restore_state(
        &mut self,
        stack_id: StackKey,
        snapshot: impl IntoIterator<Item = (RuntimeStateKey, Value)>,
    ) {
        if let Some(stack) = self.stacks.get_mut(&stack_id) {
            stack.state = snapshot.into_iter().collect();
            stack.run_deps.force();
        }
    }

    // ── Internal accessors (used by transfer_state module) ─────────

    /// Get a shared reference to a stack.
    pub(crate) fn stack(&self, key: StackKey) -> Option<&Stack> {
        self.stacks.get(&key)
    }

    /// Get a mutable reference to a stack.
    pub(crate) fn stack_mut(&mut self, key: StackKey) -> Option<&mut Stack> {
        self.stacks.get_mut(&key)
    }

    /// Insert or replace a program. Replacing under the same id (hot reload /
    /// `transfer_state`) drops the cached bytecode lowering, which is derived
    /// from the program and would otherwise be served stale by `ensure_bytecode`.
    pub(crate) fn insert_program(&mut self, id: ProgramId, program: Program) {
        self.bytecode.remove(&id);
        self.static_audit.forget(id);
        self.programs.insert(id, program);
    }

    /// Clear all runtime closures and overload sets.
    pub(crate) fn clear_closures(&mut self) {
        let ck = self.default_context;
        let ctx = self.ctx_mut(ck);
        ctx.closures.clear();
        // A test set aside on a stack of this context holds ids of the
        // closures just cleared.
        for stack in self.stacks.values_mut() {
            if stack.context == ck {
                stack.invalidate_test("the program was reloaded while the test was waiting");
            }
        }
    }
}

/// Counts of the expensive work an [`Env`] has done (see
/// [`Env::work_counters`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorkCounters {
    /// Source compiles: parse, check and compile to the term graph.
    pub compiles: u64,
    /// Lowerings of a program to bytecode, optimizer passes included.
    pub lowerings: u64,
}

/// Outcome of a bounded run (see [`Env::run_bounded`]).
#[derive(Debug, Clone, PartialEq)]
pub enum RunOutcome {
    /// The program ran to completion within the step budget, producing `Value`.
    Done(Value),
    /// The step budget was exhausted before the program completed. `steps` is
    /// how many steps were consumed (equal to the budget). The stack is left
    /// runnable — call [`Env::run_bounded`] again to resume.
    Yielded { steps: u64 },
}

/// One state variable that differs between two executions (see
/// [`Env::diff_state`]). `source`/`fork` hold the variable's JSON value in each
/// run, or `None` where that run has no such variable.
#[derive(Debug, Clone, PartialEq)]
pub struct StateDiff {
    pub name: String,
    pub source: Option<serde_json::Value>,
    pub fork: Option<serde_json::Value>,
}

/// One source file a program was compiled from (see
/// [`Env::module_manifest`]). `origin` is the filesystem path when the module
/// was resolved from disk (`None` for in-memory registrations and inline
/// entry sources); `content_hash` is a stable hash of the source text so
/// hosts can detect real changes without re-reading files.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleManifestEntry {
    pub name: String,
    pub origin: Option<std::path::PathBuf>,
    pub content_hash: u64,
}

impl Default for Env {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Env {
    /// Summary view: counts rather than full contents, so a host struct that
    /// embeds an `Env` can `#[derive(Debug)]` (needed by `unwrap_err` /
    /// `expect_err` in tests, and for logging). The heap, closures, and trace
    /// buffer are intentionally elided via `finish_non_exhaustive`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let default_ctx = self.contexts.get(&self.default_context);
        f.debug_struct("Env")
            .field("programs", &self.programs.len())
            .field("stacks", &self.stacks.len())
            .field("native_fns", &self.native_fns.count())
            .field("contexts", &self.contexts.len())
            .field(
                "closures",
                &default_ctx.map(|c| c.closures.closure_count()).unwrap_or(0),
            )
            .field(
                "pending_output_lines",
                &default_ctx.map(|c| c.output.len()).unwrap_or(0),
            )
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
