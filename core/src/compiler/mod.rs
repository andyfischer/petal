//! Compiler - Transforms AST into term-graph IR.
//!
//! Single recursive pass over the AST, emitting terms and blocks.
//!
//! The compiler is split by concern:
//! - `mod.rs`     — compiler state, blocks, scopes, term emission
//! - `imports`    — binding a module's imports, checking their use, capturing exports
//! - `prescan`    — the declaration prescan and forward-reference hoisting
//! - `type_decls` — `class`/`enum` declarations and their methods into the class table
//! - `stmt`       — statement compilation (let/assign/loops/state/decls)
//! - `expr`       — expression compilation (incl. match patterns)
//! - `function`   — function bodies, closures, capture tracking
//! - `phi`        — cross-block rebind detection, phi joins, loop carries
//! - `state_ids`  — the name-derived declaration and callsite ids that key `state` slots

mod callback_state;
mod capture_lag;
mod enums;
use crate::cold_sort::ColdSort;
pub use enums::collect_enums;
mod expr;
mod function;
pub(crate) mod hint_names;
mod imports;
mod match_check;
mod autodiff_removed;
pub(crate) mod moved_widgets;
mod native;
mod phi;
pub(crate) use phi::assigned_names;
mod prescan;
mod state_ids;
mod stmt;
mod type_decls;
pub use type_decls::collect_type_decls;
pub(crate) use type_decls::{method_base_name, resolve_ann};

pub(crate) use state_ids::{append_ordinal, callee_text, shift_arg_names};

use imports::{AmbiguousImport, MergedImport, PreludeShadow};
use prescan::{builtin_class_shadows, misplaced_const_decls};
use type_decls::nested_decls;

use std::collections::{HashMap, HashSet};

use smallvec::{SmallVec, smallvec};

use crate::ast::*;
use crate::classes::DECLARE_METHOD_BUILTIN;
use crate::constant_table::{ConstantId, ConstantTable, ConstantValue};
use crate::error::{LoadError, Phase};
use crate::module::LoadedModule;
use crate::native_fn::NativeFnTable;
use crate::program::*;
use crate::source_map::{ENTRY_FILE, SourceFile, SourceMap, SourceSpan};
use crate::types::FnSignature;

/// Info about a captured variable in the current function being compiled.
struct CaptureInfo {
    /// Term in the outer scope providing the value
    outer_tid: TermId,
    /// Phantom term in the function body that holds the capture value
    local_phantom: TermId,
    /// Variable name
    name: String,
}

/// Compiler state for a single compilation.
pub struct Compiler {
    terms: Vec<Term>,
    blocks: Vec<Block>,
    constants: ConstantTable,
    source_map: SourceMap,
    functions: Vec<FunctionDef>,
    match_arms: HashMap<TermId, Vec<MatchArmMeta>>,

    // Current compilation state
    current_block: BlockId,
    /// Span of the assignment statement being compiled, so the `CellWrite` a
    /// `set` emits carries a source location. Provenance names the write site
    /// at every cell boundary (§6e), and a spanless write renders as
    /// "writer unknown" — the exact silence the boundary exists to break.
    assign_span: Option<SourceSpan>,
    scopes: Vec<HashMap<String, TermId>>,
    // Every enum declared by a module compiled so far, by identity (`Color`
    // in the entry file, `./paint::Color` in another module: unique in a
    // compilation), and the term each enum's name is bound to. A name that
    // resolves to one of those terms *is* that enum, which is what lets
    // `Color.red` compile to the variant. See `enums.rs`.
    enum_terms: HashMap<TermId, String>,
    // The same for classes: each class constructor's term, with the class's
    // identity. What lets a file's imports say which `Circle` a type name
    // means (`visible_class_names`).
    class_terms: HashMap<TermId, String>,
    // Set while an enum's constant data is being compiled: what a data
    // expression cannot use.
    enum_data_scope: Option<enums::EnumDataScope>,
    next_register: HashMap<BlockId, u16>,
    // A block ran out of registers (`alloc_register`): `Some(false)` until
    // the statement being compiled reports it, then `Some(true)` so the
    // program gets one error, not one per value past the limit.
    register_overflow: Option<bool>,

    // Function scope depth tracking for closure capture
    function_boundaries: Vec<usize>, // scope indices that are function boundaries
    /// Top-level rebindings in the module being compiled, for the
    /// capture-lag rule (`compiler::capture_lag`).
    module_rebinds: capture_lag::ModuleRebinds,
    /// Source offset just past each open closure's declaration, outermost
    /// first. A module binding captured by the *outermost* closure is frozen
    /// at that point, so that is the offset a later rebinding is measured
    /// against — an inner lambda only ever re-captures what the enclosing
    /// function already froze.
    ///
    /// `None` for a lambda, which exempts it: an anonymous closure written
    /// inline is overwhelmingly a callback (`map(xs, fn(a) … end)`) that runs
    /// and is discarded inside the statement that created it, so it cannot
    /// outlive a later rebinding. Flagging those would reject a core idiom
    /// with no fix available — a `map` callback's parameter list is not the
    /// author's to extend. A lambda that really is stored and called later
    /// keeps today's behaviour; see `capture_lag`'s note on the gap.
    closure_def_ends: Vec<Option<u32>>,

    // Capture tracking for the current function being compiled (stack for nesting)
    capture_stack: Vec<Vec<CaptureInfo>>,

    // Track function body blocks so capture phantoms are created in the right block
    function_body_blocks: Vec<BlockId>,

    // Value-position tracking, so a `for` in a position whose value is used
    // collects into a list (see `compile_stmts`).
    //
    // `stmt_value_used` is set by `compile_stmts` for the final statement of a
    // value-producing list and taken by `compile_stmt`. `value_used` says the
    // expression about to be compiled has its value consumed; it defaults to
    // true (nearly every expression is compiled in value position) and is
    // taken — reset to true — at the top of `compile_expr_kind`, so only a
    // discarded statement-level expression ever sees it false.
    stmt_value_used: bool,
    value_used: bool,

    // Declared type signatures of named functions, keyed by (name, arity) so
    // arity overloads keep distinct entries. Populated by `prescan_declarations`
    // and consulted by the type checker at call sites. Compile-time only.
    fn_signatures: HashMap<(String, usize), FnSignature>,
    /// Collect the evidence `petal suggest` reads (see
    /// [`Compiler::collecting_inferences`]). Off by default: an ordinary
    /// compile does none of that work.
    collect_inferences: bool,
    /// What every module's checker observed, accumulated. Empty unless
    /// `collect_inferences` is set.
    inferences: crate::typecheck::infer::Inferences,

    // The parameter *names* of those same functions, keyed the same way and
    // kept beside `fn_signatures` rather than inside it: a signature is about
    // types, and only the named-argument check needs the names. Empty for a
    // name nothing declares, which is what keeps that check conservative.
    fn_param_names: HashMap<(String, usize), Vec<String>>,
    // What each function body requires of its un-annotated parameters, keyed
    // the same way; see `crate::typecheck::param_reqs`. Accumulates across
    // modules like `fn_signatures`.
    fn_param_reqs: crate::typecheck::param_reqs::ParamReqs,
    // The same three tables, per declaring module (keyed by module name, ""
    // for the entry file), and the module each exported `fn`'s term was
    // declared by. Together they let the checker hold `player.place(...)` to
    // `player`'s `place` instead of to whichever module last declared a
    // `place` of that arity.
    module_fns: HashMap<String, crate::typecheck::ModuleFns>,
    fn_homes: HashMap<TermId, String>,

    // Classes visible to this compilation: the built-ins, plus every `class`
    // declaration found by `prescan_declarations` (so a `fn f(p: Point)` above
    // `class Point` still resolves). Also the checker's source of truth for
    // class-typed annotations and method lookup. Compile-time only.
    classes: crate::classes::ClassTable,
    // Method-call sites the checker pinned to a single class, keyed by the call
    // expression's span. Replaced per module (spans are file-local). Read by
    // `compile_expr` to bind `r.m()` straight to `fn Class.m` — see
    // `crate::typecheck::check_module`.
    method_dispatch: crate::typecheck::MethodDispatch,
    // Qualified names (`"Rect.inset"`) of the `fn Class.method` declarations
    // compiled so far. Nothing hoists, so a call may only bind statically to a
    // declaration that already ran; see `compile_expr`'s method-call arm.
    declared_methods: HashSet<String>,

    // Non-fatal type-checker diagnostics, accumulated during compilation and
    // surfaced alongside the compiled program (a later chunk consumes them).
    warnings: Vec<crate::diagnostic::Diagnostic>,

    // The deprecated `ui` widgets this module has called, so each is warned
    // about once per file ([`moved_widgets`]), and the module's ignore
    // comments. `None` for a module that is not warned at all: `ui`'s own,
    // and bundled first-party copies.
    moved_widget_warned: HashSet<String>,
    moved_widget_ignores: Option<crate::lint::Ignores>,

    // Overloaded function tracking: name → number of unique arities expected
    overloaded_fns: HashMap<String, usize>,
    // Compiled overload variants: name → vec of closure term IDs (one per arity)
    overload_variants: HashMap<String, Vec<TermId>>,

    // What the compiler knows about the *shape* of every function value it has
    // built: which arity a closure term takes, which variants an overload-set
    // term joins, and which module each was declared in. Unlike
    // `overloaded_fns`/`overload_variants` it is **not** cleared per module —
    // it is what lets a module merge its own arity into a set another module
    // owns (see `merge_overload_binding`).
    overload_index: function::OverloadIndex,

    // The function cells *this* module's prescan created, so a declaration
    // writes only a box its own file hoisted. A name that arrives as an
    // imported hoisted `fn` is also a cell binding, and writing that one would
    // reach into the exporting module's own recursion; such a declaration
    // shadows (or merges) instead, like any other redeclaration. Cleared per
    // module.
    own_fn_cells: HashSet<TermId>,
    /// A hoisted fn cell → the binding its name had before the prescan bound
    /// the cell (an imported overload set), for `bind_fn_result` to merge.
    cell_shadows: HashMap<TermId, TermId>,

    // Per-block rebinding log: block → (name → latest rebind term in that
    // block). Populated by `compile_assign` when a name bound in an outer
    // block is reassigned inside a child block. Consumed by `wire_phi_outs`
    // during if/match compilation to join each branch's candidate value.
    block_rebinds: HashMap<BlockId, HashMap<String, TermId>>,

    // Loop-carry slot stack: one entry per currently-open loop body. Each
    // entry maps a carry name to a shared register in that loop body block.
    // When the inner rebinds (plain assigns or phis from nested conditionals)
    // land in the body block, their registers are rewritten to the slot, so
    // every rebind writes to the same register. This makes `break` mid-body
    // leave the slot with whatever the most recent rebind stored — the
    // loop's `phi_out` always reads the up-to-date value, even when the
    // compile-time "latest" rebind term never ran in that iteration.
    carry_slots: Vec<(BlockId, HashMap<String, RegisterIndex>)>,

    // Names declared `var` (mutable cells), one set per entry in `scopes` and
    // pushed/popped in lockstep with it. Kept beside `scopes` rather than in
    // it so that binding kind is looked up exactly like a binding is, and so
    // shadowing works by construction: a `let x` inside a `var x` reports
    // non-var, and vice versa. Rebinds propagate the flag explicitly via
    // `scope_rebind` — a missed propagation loses var-ness and produces a loud
    // "not a var" error rather than silently accepting `=` on a cell.
    var_scopes: Vec<HashSet<String>>,

    // Names bound to a *function cell* — the hoisting mechanism for top-level
    // `fn`s that are referenced before they are declared (mutual recursion, a
    // helper called from a function written above it). One set per entry in
    // `scopes`, pushed/popped in lockstep with it, exactly like `var_scopes`.
    //
    // The binding holds a cell whose contents the declaration writes when it
    // runs, so a reference compiled *before* the declaration still resolves to
    // the same box and reads the closure once it is there. A closure capturing
    // such a name captures the cell, not the (still nil) value — which is what
    // makes `fn a` above `fn b` able to call `b` at all.
    //
    // Only forward-referenced names get one (see `forward_referenced_fns`), so
    // an ordinary declare-then-call program keeps its direct binding and pays
    // nothing.
    fn_cell_scopes: Vec<HashSet<String>>,

    // Spans of the `fn` declarations (see `hoistable_fn_names`) and constant
    // `let`s (see `hoistable_const_lets`) this module's prescan already
    // compiled. `compile_stmt` skips them so a hoisted declaration is not
    // compiled twice. Reset per module — spans are
    // file-local, so two files' spans collide freely.
    hoisted_decls: HashSet<SourceSpan>,
    /// Spans of every literal in the data of a setting's initializer
    /// (`crate::source_diff::config_data_literals`): the term each compiles
    /// to is marked `is_config`, so `140` in `let BOX = tunable({x: 140})` is
    /// config data to direct manipulation, as a scalar setting is.
    config_literals: HashSet<SourceSpan>,
    /// Spans of the current module's top-level `let` statements that are
    /// settings (`crate::static_value::is_setting`: `let X = tunable(…)`).
    /// Their binding term is marked `is_config` and their data
    /// literals go into [`Self::config_literals`]. Reset per module.
    setting_stmts: HashSet<SourceSpan>,
    /// Layout the checks compared while compiling (see
    /// [`crate::diagnostic::LayoutDep`]).
    layout_deps: Vec<crate::diagnostic::LayoutDep>,

    // Imported `var`s visible in the file being compiled, bare name → (owning
    // module, the term that holds the cell). Populated by `bind_imports` for
    // the two forms that bind a bare name (selective and implicit imports);
    // alias access (`m.x`) resolves through the qualified name instead and is
    // not recorded. Reads of these names dereference like any other `var`;
    // the map exists so a `set` on one can say which module owns it, since
    // only the declaring module may write a cell it exports.
    imported_vars: HashMap<String, (String, TermId)>,

    // Fatal compile errors, collected with their spans and drained into the
    // `Err` of `compile_modules`. Distinct from `warnings`: these abort. The
    // compiler's statement/expression walk returns `()`/`TermId` rather than
    // `Result`, so errors accumulate here instead of threading `?` through it.
    // Each is paired with the module it was raised in (`None` for the entry
    // file). A span's line/column are file-local, so an error carried out of a
    // module unattributed renders a caret under the *entry* file's line of
    // that number — a different file than the message names.
    errors: Vec<(crate::diagnostic::Diagnostic, Option<String>)>,

    // Display name of the module whose statements are being compiled, which is
    // what the pairs above are tagged with. `None` while the entry file is.
    error_file: Option<String>,

    // Terms that stand in, inside some function, for a binding owned by an
    // enclosing function: the phis and seed copies that control-flow
    // compilation installs for a name assigned across a function boundary.
    // They keep `is_outer_function_binding` honest after the name has been
    // rebound locally — without them only the first assignment in a branch
    // would be diagnosed, since every later lookup finds the phi.
    // See docs/standard-docs/syntax/var-rules.md (Cross-function assignment).
    cross_fn_terms: HashSet<TermId>,

    // Per-block local-shadow log: block → (name → the binding that was live in
    // this block immediately before a `let`/`state` in it redeclared the name,
    // or `None` if there was no such in-block binding). Populated by
    // `note_shadow` when a declaration shadows a name the enclosing control
    // flow is carrying. From that point on the name is block-local: rebinds
    // stop sharing the carry slot and stop updating `block_rebinds`, and
    // `wire_phi_outs` carries the *frozen* pre-shadow value out instead of the
    // shadowed local's final value. See docs/standard-docs/syntax/var-rules.md (Lexical shadowing).
    block_shadowed: HashMap<BlockId, HashMap<String, Option<TermId>>>,

    // Map from a state variable's StateKey back to its `StateInit` term. Used
    // by `compile_assign` to emit a `StateWrite` even after the state name has
    // been rebound (which replaces its scope binding with a `Copy` term, so a
    // simple scope_lookup chain can no longer reach the StateInit).
    state_inits: HashMap<StateKey, TermId>,
    /// Every `state` declaration's `StateInit`, with what the IR does not
    /// keep about it, for the state-in-callback check (`callback_state`).
    state_decls: HashMap<TermId, callback_state::StateDecl>,

    // ── State slot identity (see `state_ids.rs`) ─────────────────────
    //
    // The lexically enclosing functions of the code being compiled, outermost
    // first; empty at module scope. A named `fn` contributes its name (the
    // internal `"name#arity"` for an overload variant), a lambda its binding
    // name when it has one and a per-enclosing-function ordinal otherwise.
    fn_name_chain: Vec<String>,
    // Unnamed-lambda counter, one per level of `fn_name_chain` plus one for
    // module scope at index 0 — so `lambda_counts.len() == fn_name_chain.len() + 1`.
    lambda_counts: Vec<u32>,
    // Next shadow ordinal for each state-declaration base string. Bumped once
    // per compiled `state` declaration, which is what makes two declarations
    // of one name in one function (or a lambda whose binding name collides
    // with a sibling `fn`) land in distinct slots.
    state_decl_ordinals: HashMap<String, u32>,
    // Loop-body nesting depth of the code being compiled, reset at every
    // function boundary. Only its *difference* between a `state` declaration
    // and a later assignment to that variable is used: that difference is the
    // number of loop `Index` parts the write has to drop to reach the
    // declaration's slot (`Term::path_pop`).
    loop_depth: u32,
    // Loop-body nesting depth each `state` declaration was compiled at, so a
    // reassignment can compute its `path_pop`. Keyed by declaration id, which
    // is unique per declaration site.
    state_decl_depths: HashMap<StateKey, u32>,
    // Next ordinal for each callsite base string (module + enclosing-function
    // chain + canonical callee text). Bumped once per compiled call term, so
    // two calls to `f()` in one function get distinct callsite ids while the
    // same call in a different function is counted separately. See
    // `call_site_for`.
    call_site_ordinals: HashMap<String, u32>,
    // Set just before compiling the initializer of `let f = x -> …`, and taken
    // by the lambda's `compile_function` so it joins the name chain as `f`.
    pending_lambda_name: Option<String>,

    // Builtin name → the phantom Copy TermId created for that builtin during
    // `compile()`. Used at call sites to detect a bare, unshadowed builtin call
    // and compile it to a static `BuiltinCall` instead of a dynamic `Call`.
    builtin_phantoms: HashMap<String, TermId>,
    /// Every term that *is* a host native — each registered native's phantom,
    /// and the phantom a `native fn` declaration made for a native this
    /// `Env` does not register — with the name the host knows it by. A bare
    /// call whose callee resolves to one of these compiles to a static
    /// `BuiltinCall` of that host name, whatever the script calls it
    /// (`native fn _native_rect(...) = "draw_rect"`).
    native_terms: HashMap<TermId, String>,
    /// Host name → the phantom of a declared native the table does not
    /// register (a check-only compile of a host's interface module).
    declared_native_terms: HashMap<String, TermId>,
    /// What `native fn` declarations say, by declared name, accumulated
    /// across the modules compiled so far (like `fn_signatures`). The bundled
    /// `core` package's are consulted behind these. See [`crate::native_decl`].
    native_decls: crate::native_decl::NativeDecls,
    /// Host name → the parameter lists declarations give it, for putting a
    /// named call to a native the table does not register in positional
    /// order.
    declared_native_sigs: HashMap<String, Vec<crate::native_fn::NativeSignature>>,
    /// Every native a module of this program declares (the bundled `core`
    /// package's excepted). The ones the program's code goes on to refer to
    /// (`used_native_terms`) are what the `Env` must have registered before
    /// the program runs.
    native_links: Vec<crate::native_decl::NativeLink>,
    /// Host natives a method call of this program may fall back to; see
    /// [`Program::method_natives`].
    method_natives: HashMap<String, Vec<crate::source_map::FileId>>,
    /// Qualifier → the import path as this file wrote it (`./hud`), for
    /// messages that suggest an import line. Per module.
    alias_written: HashMap<String, String>,
    /// The modules compiled so far that are the bundled copy of a
    /// first-party package ([`is_bundled_copy`]).
    first_party_modules: HashSet<String>,
    /// The native terms some call or read in the program resolved to. Only
    /// tracked once a module has declared a native, which is the only way a
    /// native the `Env` lacks can be named at all.
    used_native_terms: HashSet<TermId>,

    // ── Module system state (see docs/standard-docs/modules/index.md) ──────────────
    //
    // The module the statements currently being compiled belong to; `None`
    // for the entry file. Drives state-key qualification and the qualified
    // display names on module-level closures.
    current_module: Option<String>,
    // The source of the module being compiled, as the lexer indexed it (span
    // offsets count chars). Read by `loop_header_span` to find a loop's `do`.
    module_chars: Vec<char>,
    // Module alias → module name, for the file currently being compiled
    // (`import ui` binds "ui"→"ui", `import ui as u` binds "u"→"ui").
    // Cleared at every module boundary — aliases are file-scoped. A module
    // alias is a compile-time binding kind, not a runtime value; `ui.button`
    // resolves through it statically (see `try_module_member`).
    pub(super) module_aliases: HashMap<String, String>,
    // Export names of every module compiled so far. The exported terms
    // themselves are bound in the global scope under qualified names
    // ("ui::button"), so references to them ride the ordinary scope-lookup /
    // closure-capture machinery.
    module_exports: HashMap<String, Vec<String>>,
    // The top-level names each module compiled so far declares without `pub`,
    // with the keyword of the declaration, for messages about a name that an
    // importer cannot see.
    module_privates: HashMap<String, HashMap<String, &'static str>>,
    // The modules the file being compiled imports, each with its path as the
    // file wrote it. Cleared at every module boundary.
    file_imports: Vec<(String, String)>,
    // Names the module being compiled re-exports (`pub import m` /
    // `pub import m: a, b`), filled by `bind_imports` and consumed by
    // `capture_exports`. Cleared at every module boundary.
    reexported_names: HashSet<String>,
    // Qualifiers an explicit import of the file being compiled bound (as
    // opposed to an implicit one, which an explicit import may take over).
    explicit_aliases: HashSet<String>,
    // Module → every module it imports, directly or not. Decides which of
    // two plain imports offering one name wins: the importer's.
    import_closure: HashMap<String, HashSet<String>>,
    // Marker terms bound in place of a name two plain imports both offer.
    // Not cleared per module: a facade re-exports the marker, and the error
    // belongs to whoever finally uses the name.
    ambiguous_imports: HashMap<TermId, AmbiguousImport>,
    // Overload sets stitched from several plain imports of the file being
    // compiled: set term → the name and what each module offered.
    merged_imports: HashMap<TermId, MergedImport>,
    // Names of the file being compiled whose plain import hides a core/std
    // name. An entry is dropped once warned about.
    prelude_shadows: HashMap<String, PreludeShadow>,
    // For each qualifier an explicit import of the file being compiled
    // bound: what the same name meant as a *value* once the imports were in
    // (a builtin, an export spelled like its module, nothing). While the name
    // still means that, the file has not shadowed the qualifier.
    pub(super) alias_floor: HashMap<String, Option<TermId>>,
    // The plain imports (`import m`, `import m as q`) of the file being
    // compiled, as `(module, qualifier)` in import order. Cleared per module.
    pub(super) plain_imports: Vec<(String, String)>,
    // The entry file's top-level `fn`s that joined an imported module's
    // overload set (see `Program::import_overload_merges`).
    pub(super) import_overload_merges: Vec<crate::program::ImportOverloadMerge>,
}

/// How many registers one block (a function body, a loop body, a branch) can
/// hold: one per value it computes. `register_count` is a `u16`, and
/// `u16::MAX` is the "unset" sentinel ([`crate::program::REGISTER_UNSET`]), so
/// indices run `0..65535`.
pub(crate) const MAX_BLOCK_REGISTERS: u16 = u16::MAX;

/// The error for a block with more values than [`MAX_BLOCK_REGISTERS`].
pub(crate) fn register_overflow_message() -> String {
    "this block has too many values (limit 65,535): build a large list in a loop or \
     from a file, or split the code into functions"
        .to_string()
}

/// Is this module the copy of a first-party package that is bundled in the
/// binary (`ui`, `bloom`, …)? Those redefine core/std names on purpose
/// (`ui`'s `clamp`-style helpers, bloom's widgets), which is not worth a
/// warning. The test is on the *source*, not the name: a user's package that
/// takes a bundled package's name (through a manifest, `vendor/` or `-I`) is
/// not first-party, while a host that registers the bundled text in memory
/// (petal-ui registers `ui`) is.
pub(crate) fn is_bundled_copy(module: &LoadedModule) -> bool {
    let Some(name) = module.name.as_deref() else {
        return false;
    };
    let package = name.split('/').next().unwrap_or(name);
    crate::bundled::package(package)
        .is_some_and(|p| p.sources().any(|(_, source)| source == module.source))
}

impl Default for Compiler {
    fn default() -> Self {
        Self::new()
    }
}

impl Compiler {
    pub fn new() -> Self {
        Self {
            terms: Vec::new(),
            blocks: Vec::new(),
            constants: ConstantTable::new(),
            source_map: SourceMap::new(),
            functions: Vec::new(),
            match_arms: HashMap::new(),
            current_block: BlockId(0),
            assign_span: None,
            scopes: Vec::new(),
            enum_terms: HashMap::new(),
            class_terms: HashMap::new(),
            enum_data_scope: None,
            next_register: HashMap::new(),
            register_overflow: None,
            fn_signatures: HashMap::new(),
            fn_param_reqs: HashMap::new(),
            module_fns: HashMap::new(),
            fn_homes: HashMap::new(),
            collect_inferences: false,
            inferences: crate::typecheck::infer::Inferences::default(),
            fn_param_names: HashMap::new(),
            classes: crate::classes::ClassTable::new(),
            method_dispatch: crate::typecheck::MethodDispatch::new(),
            declared_methods: HashSet::new(),
            warnings: Vec::new(),
            moved_widget_warned: HashSet::new(),
            moved_widget_ignores: None,
            function_boundaries: Vec::new(),
            module_rebinds: capture_lag::ModuleRebinds::default(),
            closure_def_ends: Vec::new(),
            capture_stack: Vec::new(),
            function_body_blocks: Vec::new(),
            stmt_value_used: false,
            value_used: true,
            overloaded_fns: HashMap::new(),
            overload_variants: HashMap::new(),
            overload_index: function::OverloadIndex::default(),
            own_fn_cells: HashSet::new(),
            cell_shadows: HashMap::new(),
            block_rebinds: HashMap::new(),
            carry_slots: Vec::new(),
            block_shadowed: HashMap::new(),
            cross_fn_terms: HashSet::new(),
            var_scopes: Vec::new(),
            fn_cell_scopes: Vec::new(),
            hoisted_decls: HashSet::new(),
            config_literals: HashSet::new(),
            setting_stmts: HashSet::new(),
            layout_deps: Vec::new(),
            imported_vars: HashMap::new(),
            errors: Vec::new(),
            state_inits: HashMap::new(),
            state_decls: HashMap::new(),
            fn_name_chain: Vec::new(),
            lambda_counts: vec![0],
            loop_depth: 0,
            state_decl_depths: HashMap::new(),
            state_decl_ordinals: HashMap::new(),
            call_site_ordinals: HashMap::new(),
            pending_lambda_name: None,
            builtin_phantoms: HashMap::new(),
            native_terms: HashMap::new(),
            declared_native_terms: HashMap::new(),
            native_decls: crate::native_decl::NativeDecls::new(),
            declared_native_sigs: HashMap::new(),
            native_links: Vec::new(),
            method_natives: HashMap::new(),
            alias_written: HashMap::new(),
            first_party_modules: HashSet::new(),
            used_native_terms: HashSet::new(),
            current_module: None,
            module_chars: Vec::new(),
            error_file: None,
            module_aliases: HashMap::new(),
            module_exports: HashMap::new(),
            module_privates: HashMap::new(),
            file_imports: Vec::new(),
            reexported_names: HashSet::new(),
            explicit_aliases: HashSet::new(),
            import_closure: HashMap::new(),
            plain_imports: Vec::new(),
            import_overload_merges: Vec::new(),
            ambiguous_imports: HashMap::new(),
            merged_imports: HashMap::new(),
            prelude_shadows: HashMap::new(),
            alias_floor: HashMap::new(),
        }
    }

    /// Compile a list of statements into a Program (single-file form: no
    /// imports). Kept as the simple entry point for tools that already hold
    /// parsed statements; the module-aware pipeline is [`compile_modules`].
    pub fn compile(
        self,
        stmts: &[Stmt],
        source: String,
        program_id: ProgramId,
        native_fns: &NativeFnTable,
    ) -> Program {
        let entry = LoadedModule {
            name: None,
            display_name: "<entry>".to_string(),
            source,
            origin: None,
            stmts: stmts.to_vec(),
            imports: Vec::new(),
            file_id: ENTRY_FILE,
            requires: Vec::new(),
            module_doc: None,
        };
        self.compile_modules(&[entry], program_id, native_fns)
            .expect("import-free compilation cannot fail")
    }

    /// Compile a dependency-ordered module list (imports first, entry file
    /// last — the shape [`crate::module::load_modules`] produces) into one
    /// merged Program.
    ///
    /// Each module compiles inside its own scope frame: its top-level
    /// bindings become its exports, qualified-bound in the global scope as
    /// `"module::name"` so importer references ride the ordinary scope-lookup
    /// and closure-capture machinery. Top-level statements of every module are
    /// emitted into the single root block, in dependency order, ahead of the
    /// entry file's — an imported module's body executes exactly once, before
    /// its importers. Errors are import-binding problems (unknown export,
    /// selective-import collisions, private names).
    pub fn compile_modules(
        self,
        modules: &[LoadedModule],
        program_id: ProgramId,
        native_fns: &NativeFnTable,
    ) -> Result<Program, LoadError> {
        self.compile_modules_collecting(modules, program_id, native_fns)
            .map(|(program, _, _)| program)
    }

    /// Put every named-argument `BuiltinCall` whose names bind into positional
    /// order, and drop the names: `clamp(max: 9, value: v, min: 0)` leaves
    /// here as the term `clamp(v, 0, 9)` would have been.
    ///
    /// The argument *expressions* were already compiled in the order they were
    /// written, so evaluation order is untouched; only which register feeds
    /// which parameter changes. Doing it here rather than in the VM is what
    /// keeps every later pass honest — escape analysis and the in-place
    /// optimizer read a builtin's inputs by position (`append`'s container is
    /// input 0) — and it makes the named call cost exactly what the positional
    /// one does.
    ///
    /// A call whose names do not bind (an unknown name, a slot filled twice, a
    /// native that declares no parameters) is left as written, names and all:
    /// the VM reports it when the line runs, and `petal lint` before that
    /// (`typecheck::globals`).
    fn normalize_named_builtin_calls(&mut self, native_fns: &NativeFnTable) {
        for term in &mut self.terms {
            let TermOp::BuiltinCall(name_cid) = term.op else {
                continue;
            };
            if term.arg_names.is_empty() {
                continue;
            }
            let ConstantValue::String(name) = self.constants.get(name_cid) else {
                continue;
            };
            // The parameter lists a `native fn` of this program declares for
            // the native — the program's own word for it, there whether or
            // not this `Env` registers the native (a check-only compile) or
            // was given the interface (`Env::declare_natives`). Failing that,
            // the registered native's own lists: every core builtin's, from
            // the bundled `core` package.
            let sigs = match self.declared_native_sigs.get(name) {
                Some(sigs) => sigs.as_slice(),
                None => match native_fns.lookup_name(name) {
                    Some(nid) => native_fns.signatures(nid),
                    None => continue,
                },
            };
            if sigs.is_empty() {
                continue;
            }
            let mut names: SmallVec<[Option<&str>; 4]> = SmallVec::new();
            for cid in &term.arg_names {
                names.push(match cid {
                    Some(cid) => match self.constants.get(*cid) {
                        ConstantValue::String(s) => Some(s.as_str()),
                        _ => None,
                    },
                    None => None,
                });
            }
            if let Ok(bound) =
                crate::native_fn::bind_native_args(name, sigs, &term.inputs, &names)
            {
                term.inputs = bound.into_iter().collect();
                term.arg_names.clear();
            }
        }
    }

    /// Also hand back the evidence `petal suggest` reads, and the class table
    /// it must be spelled against — the field declarations a suggestion needs
    /// are in the table, not in the `Program`'s bare list of class names.
    ///
    /// Collection is the caller's choice because it is pure overhead for a
    /// compile that only wants to run the program. The evidence is empty
    /// unless [`Compiler::collecting_inferences`] was called; the class table
    /// is always real.
    pub fn compile_modules_collecting(
        mut self,
        modules: &[LoadedModule],
        program_id: ProgramId,
        native_fns: &NativeFnTable,
    ) -> Result<(Program, crate::typecheck::infer::Inferences, crate::classes::ClassTable), LoadError> {
        // Create root block
        let root_block = self.new_block(None);
        self.current_block = root_block;

        // Push global scope
        self.push_scope(false);

        // Every registered native gets a phantom term, in registration order
        // (the phantom indices are part of the IR's shape). Only the ones the
        // bundled `core` package declares are *bound*: those are the builtins
        // in scope everywhere. A host's native — and a domain builtin, which
        // every Env registers but only its bundled package (`noise`,
        // `vec2`, …) declares — is reachable only through a `native fn`
        // declaration in scope, which binds its name to the phantom made
        // here (`bind_native_decl`).
        let core = crate::native_decl::core_host_names();
        for i in 0..native_fns.count() {
            let name = native_fns
                .get_name(crate::native_fn::NativeFnId(i as u32))
                .to_string();
            let tid = self.emit_phantom_term(name.clone());
            self.builtin_phantoms.insert(name.clone(), tid);
            self.native_terms.insert(tid, name.clone());
            if core.contains(&name) {
                self.scope_bind(name, tid);
            }
        }

        for module in modules {
            self.compile_module(module)?;
        }
        self.normalize_named_builtin_calls(native_fns);

        // Finalize root block
        self.finalize_block(root_block);

        self.pop_scope();

        // Build block→terms index
        let mut block_terms: HashMap<BlockId, Vec<TermId>> = HashMap::new();
        for term in &self.terms {
            block_terms.entry(term.block_id).or_default().push(term.id);
        }

        // An overflow outside any statement (none has reported it yet).
        self.report_register_overflow(SourceSpan::default());

        // Fatal errors abort here, after the whole program has been walked so
        // every one of them has been found. `LoadError`'s `Display` renders
        // each one as `msg [line N, column M]`, joined by newlines — the same
        // bytes this site used to format by hand, which the error-position
        // tests pin.
        if !self.errors.is_empty() {
            return Err(LoadError::from_attributed_diagnostics(
                Phase::Compile,
                &self.errors,
            ));
        }

        let entry = modules
            .iter()
            .find(|m| m.name.is_none())
            .expect("module list contains the entry file");

        // File table for multi-file programs, indexed by FileId (entry = 0,
        // modules at their load-order ids). Single-file programs keep an
        // empty table so their IR serialization stays in the v0 shape.
        if modules.len() > 1 {
            let mut files = vec![
                SourceFile {
                    name: String::new(),
                    source: String::new(),
                    origin: None
                };
                modules.len()
            ];
            for m in modules {
                files[m.file_id.0 as usize] = SourceFile {
                    name: m.display_name.clone(),
                    source: m.source.clone(),
                    origin: m.origin.clone(),
                };
            }
            self.source_map.files = files;
        }

        // A declared native the program never refers to needs no host: only
        // the ones some call or read reached are linked.
        let native_links: Vec<crate::native_decl::NativeLink> =
            std::mem::take(&mut self.native_links)
                .into_iter()
                .filter(|link| {
                    self.builtin_phantoms
                        .get(&link.host)
                        .or_else(|| self.declared_native_terms.get(&link.host))
                        .is_some_and(|tid| self.used_native_terms.contains(tid))
                })
                .collect();

        let inferences = std::mem::take(&mut self.inferences);
        let classes = std::mem::take(&mut self.classes);
        let enums = classes.enums().map(|(name, def)| (name.to_string(), def.clone())).collect();
        let state_decls = std::mem::take(&mut self.state_decls);
        let mut program = Program {
            schema: crate::program::IR_SCHEMA_VERSION.to_string(),
            id: program_id,
            source: entry.source.clone(),
            terms: self.terms,
            blocks: self.blocks,
            root_block,
            constants: self.constants,
            source_map: self.source_map,
            has_errors: false,
            functions: self.functions,
            match_arms: self.match_arms,
            block_terms,
            warnings: self.warnings,
            layout_deps: self.layout_deps,
            import_overload_merges: self.import_overload_merges,
            class_names: self
                .classes
                .iter()
                .map(|(_, def)| def.name.clone())
                .collect(),
            enums,
            introspect: Default::default(),
            static_analysis: None,
            entry_name: entry.display_name.clone(),
            tests: modules
                .iter()
                .flat_map(|m| {
                    m.stmts.iter().filter_map(move |stmt| {
                        let title = stmt.test.as_ref()?;
                        let StmtKind::FnDecl { name, .. } = &stmt.kind else {
                            return None;
                        };
                        Some(crate::program::TestDecl {
                            name: title.clone(),
                            module: m.name.clone(),
                            file: m.display_name.clone(),
                            path: m.origin.clone(),
                            line: stmt.span.start.line,
                            function: match &m.name {
                                Some(module) => format!("{module}::{name}"),
                                None => name.clone(),
                            },
                        })
                    })
                })
                .collect(),
            native_links,
            method_natives: Some(std::mem::take(&mut self.method_natives)),
            requires: {
                let mut requires: Vec<crate::package::RequiredInterface> = Vec::new();
                for r in modules.iter().flat_map(|m| &m.requires) {
                    if !requires.contains(r) {
                        requires.push(r.clone());
                    }
                }
                requires.cold_sort_by(|a, b| {
                    (&a.interface, &a.package).cmp(&(&b.interface, &b.package))
                });
                requires
            },
            imports: crate::program::ImportTable {
                exports: self.module_exports,
                files: modules
                    .iter()
                    .filter_map(|m| Some((m.name.clone()?, m.file_id.0)))
                    .collect(),
                entry: entry
                    .imports
                    .iter()
                    .map(|i| crate::program::EntryImport {
                        module: i.decl.module.clone(),
                        qualifier: i.decl.names.is_none().then(|| {
                            i.decl.alias.clone().unwrap_or_else(|| {
                                crate::ast::module_local_name(&i.decl.module).to_string()
                            })
                        }),
                        names: i.decl.names.clone(),
                        implicit: i.implicit,
                    })
                    .collect(),
            },
        };
        // `state` a builtin's callback is sure to reach fails whenever it
        // runs; the IR is needed to know what each callback is.
        let in_callbacks =
            callback_state::states_in_callbacks(&program, &state_decls, native_fns);
        program.warnings.extend(in_callbacks);
        Ok((program, inferences, classes))
    }

    /// Opt this compile into collecting `petal suggest` evidence.
    pub fn collecting_inferences(mut self) -> Self {
        self.collect_inferences = true;
        self
    }

    /// Compile one module's statements into the root block. For the entry
    /// file (`module.name == None`) bindings land in the global scope frame,
    /// exactly as single-file compilation always has; for an imported module
    /// they land in a dedicated scope frame that is popped afterwards, its
    /// surviving bindings becoming the module's exports.
    fn compile_module(&mut self, module: &LoadedModule) -> Result<(), LoadError> {
        // Lower default parameter values into their bodies before anything
        // else, so prescan and compilation only ever see the desugared form.
        let mut stmts = module.stmts.to_vec();
        crate::desugar::desugar(&mut stmts);
        // A `native fn` sharing its name with Petal `fn`s becomes ordinary
        // overloads that forward to it, so the overload machinery below sees
        // nothing new.
        let native_errors = native::lower_native_overloads(&mut stmts);
        self.setting_stmts = stmts
            .iter()
            .filter(|s| match &s.kind {
                StmtKind::Let {
                    value,
                    is_var,
                    is_const,
                    ..
                } => crate::static_value::is_setting(value, *is_var, *is_const),
                _ => false,
            })
            .map(|s| s.span)
            .collect();

        let is_entry = module.name.is_none();
        self.current_module = module.name.clone();
        self.module_chars = module.source.chars().collect();
        self.moved_widget_warned.clear();
        let in_ui = module
            .name
            .as_deref()
            .is_some_and(|n| n == "ui" || n.starts_with("ui/"));
        self.moved_widget_ignores = if in_ui || is_bundled_copy(module) {
            None
        } else {
            // A file whose comments do not scan is warned in full.
            Some(crate::lint::Ignores::scan(&module.source).unwrap_or_default())
        };
        if is_bundled_copy(module)
            && let Some(name) = &module.name
        {
            self.first_party_modules.insert(name.clone());
        }
        // Attribute this module's errors to it, so the caret is drawn against
        // its own source rather than the entry file's.
        self.error_file = (!is_entry).then(|| module.display_name.clone());
        // Aliases are file-scoped; overload grouping is per-compile and must
        // not leak across module boundaries (prescan counts a module's own
        // declarations only).
        self.module_aliases.clear();
        self.imported_vars.clear();
        self.overloaded_fns.clear();
        self.overload_variants.clear();
        self.own_fn_cells.clear();
        self.cell_shadows.clear();
        self.reexported_names.clear();
        self.explicit_aliases.clear();
        self.merged_imports.clear();
        self.prelude_shadows.clear();
        self.alias_floor.clear();
        self.plain_imports.clear();
        self.file_imports.clear();
        self.alias_written.clear();
        for diag in native_errors
            .into_iter()
            .chain(native::misplaced_native_decls(&stmts))
            .chain(native::conflicting_native_decls(&stmts))
            .chain(hint_names::reserved_hint_bindings(&stmts))
            // `dual`, `value_of` and `deriv_of` left `autodiff`
            // (docs/standard-docs/language-guide/differentiation.md).
            .chain(autodiff_removed::removed_dual_uses(module, &stmts))
        {
            self.errors.push((diag, self.error_file.clone()));
        }
        self.warnings.extend(misplaced_const_decls(&stmts));
        self.warnings.extend(builtin_class_shadows(&stmts, is_entry));
        // A bundled first-party package's own uses are not this program's
        // author's to change.
        if !is_bundled_copy(module) {
            // `const X = e` is deprecated: `let X = const(e)` replaces it.
            self.warnings
                .extend(crate::migrate::deprecated_lifecycle_decls(&stmts, &module.source));
        }

        if !is_entry {
            self.push_scope(false); // module scope frame
        }

        // Top-level rebindings, for the capture-lag rule. Per module: a
        // closure can only capture names from its own module scope.
        self.module_rebinds = capture_lag::ModuleRebinds::collect(&stmts);

        self.bind_imports(module, &stmts)?;
        Self::check_overload_export_consistency(&stmts).map_err(|mut e| {
            // Same bytes as the old `format!("{display_name}: {e}")`.
            for item in &mut e.items {
                item.file = Some(module.display_name.clone());
            }
            e
        })?;
        self.prescan_declarations(module, &stmts);
        let namespaces = self.visible_namespaces();
        // The names this module's scope resolves to a native: the checker
        // knows functions by bare name across the whole program, and must not
        // hold a call to an imported native to some other module's function
        // of the same name. A `fn` of this module's own takes the name from
        // any import (its declaration is not in scope yet at this point, so
        // the scope still answers with the import).
        let own_fns: HashSet<&str> = stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                StmtKind::FnDecl { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        let is_native_here = |name: &str| {
            !own_fns.contains(name)
                && self
                    .scope_lookup(name)
                    .is_some_and(|tid| self.native_terms.contains_key(&tid))
        };
        // A host's natives, and the core builtins another module's function
        // shares a name with: that module's `fn keys(a, b)` — private to it,
        // even — is not what `keys(record)` calls here.
        let core = crate::native_decl::core_decls();
        let native_names: HashSet<String> = self
            .native_decls
            .iter()
            .map(|(name, _)| name)
            .chain(
                self.fn_signatures
                    .keys()
                    .map(|(name, _)| name.as_str())
                    .filter(|name| core.get(name).is_some()),
            )
            .filter(|name| is_native_here(name))
            .map(str::to_string)
            .collect();
        let module_key = module.name.clone().unwrap_or_default();
        // Whether `std` (the core prelude) declares a function `name`. A
        // binding of the same name from anywhere else does not replace the
        // prelude's set, it joins it (docs/standard-docs/syntax/function-overloading.md, "Across
        // modules"): the arities only the prelude has stay callable.
        let std_declares = |name: &str| {
            self.module_fns
                .get(crate::env::STD_MODULE)
                .is_some_and(|fns| fns.signatures.keys().any(|(n, _)| n == name))
        };
        let resolve_callee = |ns: Option<&str>, name: &str| {
            use crate::typecheck::Callee;
            let fns_of = |m: &str| self.module_fns.get(m).map_or(Callee::Unknown, Callee::Fns);
            // One module's tables speak for a bare name only when its set is
            // the whole of what the name calls. A set that joined a
            // lower-precedence one is answered by the compilation-wide
            // tables, which hold every arity of both.
            let alone = |home: &str| {
                if home != crate::env::STD_MODULE && std_declares(name) {
                    Callee::Unknown
                } else {
                    fns_of(home)
                }
            };
            let tid = match ns {
                None if own_fns.contains(name) => {
                    // This module's declaration is not in scope yet, so the
                    // scope answers with what it lands on: a function set of
                    // another module's, which it joins.
                    let joins_an_import = self.scope_lookup(name).is_some_and(|tid| {
                        !self.native_terms.contains_key(&tid) && self.overload_view(tid).is_some()
                    });
                    return if joins_an_import {
                        Callee::Unknown
                    } else {
                        alone(&module_key)
                    };
                }
                None => self.scope_lookup(name),
                Some(ns) => self
                    .module_aliases
                    .get(ns)
                    .and_then(|m| self.scope_lookup(&format!("{m}::{name}"))),
            };
            let Some(tid) = tid else {
                return Callee::Unknown;
            };
            if let Some(home) = self.fn_homes.get(&tid) {
                // A qualified call is that module's export and nothing else.
                if ns.is_some() { fns_of(home) } else { alone(home) }
            } else if self.native_terms.contains_key(&tid) {
                Callee::Native
            } else {
                Callee::Value
            }
        };
        let (diags, dispatch, inferences) = crate::typecheck::check_module(
            &stmts,
            &crate::typecheck::CheckContext {
                fn_signatures: &self.fn_signatures,
                fn_param_names: &self.fn_param_names,
                classes: &self.classes,
                namespaces: &namespaces,
                module: &module_identity(module),
                collect_inferences: self.collect_inferences,
                param_reqs: Some(&self.fn_param_reqs),
                natives: Some(&self.native_decls),
                native_names: Some(&native_names),
                callee: Some(&resolve_callee),
            },
        );
        self.warnings.extend(diags);
        // Spans are file-local, but the evidence is keyed by `(name, arity)`
        // rather than by span, and a caller in one module is evidence about a
        // declaration in another — so unlike `dispatch` this accumulates.
        self.inferences.merge(inferences);
        // Spans are file-local, so this must be *replaced* per module rather
        // than accumulated — two modules' spans collide freely.
        self.method_dispatch = dispatch;
        let (unused, layout) = crate::typecheck::unused::check_unused_with_layout(&stmts);
        self.warnings.extend(unused);
        self.layout_deps.extend(layout);
        let shadowed = crate::typecheck::shadow::check_shadowed_builtins(&stmts, &|name| {
            self.builtin_phantoms.contains_key(name)
        });
        self.warnings.extend(shadowed);
        // After the checker, before the file's statements: a hoisted body is
        // compiled here and wants the dispatch table the checker just built.
        self.prescan_emit(&stmts);
        for stmt in &stmts {
            self.compile_stmt(stmt);
        }

        if !is_entry {
            // Pop both halves of the frame in lockstep — `binding_is_var`
            // indexes `var_scopes` by `scopes` position, so leaving one behind
            // would hand the next module's frame this module's binding kinds.
            let scope = self.scopes.pop().expect("module scope frame");
            let vars = self.var_scopes.pop().expect("module scope var frame");
            let fn_cells = self
                .fn_cell_scopes
                .pop()
                .expect("module scope fn-cell frame");
            self.capture_exports(module, scope, vars, fn_cells);
        }
        self.current_module = None;
        self.error_file = None;
        Ok(())
    }

    /// Display name for a term declared at module scope: qualified for module
    /// code (`"ui::button"`) so host-facing surfaces (`Env::call_function`,
    /// state JSON, `--term` lookup) can address it unambiguously.
    pub(super) fn qualified_name(&self, name: &str) -> String {
        match &self.current_module {
            Some(m) => format!("{m}::{name}"),
            None => name.to_string(),
        }
    }

    // -----------------------------------------------------------------------
    // Block management
    // -----------------------------------------------------------------------

    fn new_block(&mut self, parent_term: Option<TermId>) -> BlockId {
        let id = BlockId(self.blocks.len() as u32);
        self.blocks.push(Block {
            id,
            parent_term_id: parent_term,
            legacy_entry: None,
            terms: Vec::new(),
            param_names: Vec::new(),
            register_count: 0,
            phi_outs: Vec::new(),
        });
        self.next_register.insert(id, 0);
        id
    }

    fn set_block(&mut self, block_id: BlockId) -> BlockId {
        let old = self.current_block;
        self.current_block = block_id;
        old
    }

    /// Finalize a block's register count after compilation.
    fn finalize_block(&mut self, block_id: BlockId) {
        let reg_count = self.next_register.get(&block_id).copied().unwrap_or(0);
        self.blocks[block_id.0 as usize].register_count = reg_count;
    }

    /// Switch to a block, push a new scope, run the compilation closure,
    /// then finalize, pop scope, and restore the previous block.
    fn compile_in_block<F>(&mut self, block_id: BlockId, f: F)
    where
        F: FnOnce(&mut Self),
    {
        let saved = self.set_block(block_id);
        self.push_scope(false);
        f(self);
        self.finalize_block(block_id);
        self.pop_scope();
        self.set_block(saved);
    }

    // -----------------------------------------------------------------------
    // Scope management
    // -----------------------------------------------------------------------

    fn push_scope(&mut self, is_function_boundary: bool) {
        if is_function_boundary {
            self.function_boundaries.push(self.scopes.len());
        }
        self.scopes.push(HashMap::new());
        self.var_scopes.push(HashSet::new());
        self.fn_cell_scopes.push(HashSet::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.var_scopes.pop();
        self.fn_cell_scopes.pop();
        if let Some(&boundary) = self.function_boundaries.last()
            && boundary >= self.scopes.len()
        {
            self.function_boundaries.pop();
        }
    }

    fn scope_bind(&mut self, name: String, term_id: TermId) {
        // A plain rebind in the same scope drops function-cell-ness: whatever
        // is bound now is an ordinary value term, and a read of it must not
        // compile to a `CellRead` of a non-cell.
        if let Some(cells) = self.fn_cell_scopes.last_mut() {
            cells.remove(&name);
        }
        // Likewise `var`-ness: a `let x` (or a `fn x`) declared after a
        // `var x` in the same scope is a new, ordinary binding. The paths
        // that replace a `var`'s term without redeclaring it go through
        // `scope_rebind`, which asks first and marks it again.
        if let Some(vars) = self.var_scopes.last_mut() {
            vars.remove(&name);
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, term_id);
        }
    }

    /// Bind `name` to a hoisted function cell: reads dereference it and a
    /// closure capturing it captures the cell, so the binding is live before
    /// the declaration that fills it has run. See `fn_cell_scopes`.
    pub(super) fn scope_bind_fn_cell(&mut self, name: String, term_id: TermId) {
        self.scope_bind(name.clone(), term_id);
        if let Some(cells) = self.fn_cell_scopes.last_mut() {
            cells.insert(name);
        }
    }

    /// Is the innermost binding of `name` a hoisted function cell? Answered
    /// against the scope that actually binds the name, so a local `let f`
    /// shadowing a hoisted top-level `fn f` reports its own kind.
    pub(super) fn binding_is_fn_cell(&self, name: &str) -> bool {
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if scope.contains_key(name) {
                return self.fn_cell_scopes[i].contains(name);
            }
        }
        false
    }

    fn scope_lookup(&self, name: &str) -> Option<TermId> {
        for scope in self.scopes.iter().rev() {
            if let Some(&tid) = scope.get(name) {
                return Some(tid);
            }
        }
        None
    }

    /// Bind `name` as a `var` — a mutable cell, written with `set`.
    pub(super) fn scope_bind_var(&mut self, name: String, term_id: TermId) {
        self.scope_bind(name.clone(), term_id);
        if let Some(vars) = self.var_scopes.last_mut() {
            vars.insert(name);
        }
    }

    /// Rebind an existing name, preserving whether it was declared `var`.
    /// Used by the paths that replace a binding without redeclaring it:
    /// assignment `Copy`s, phis, and the loop/arm entry seeds.
    pub(super) fn scope_rebind(&mut self, name: String, term_id: TermId) {
        if self.binding_is_var(&name) {
            self.scope_bind_var(name, term_id);
        } else {
            self.scope_bind(name, term_id);
        }
    }

    /// Resolve `name` to the term that carries its value *inside the function
    /// currently being compiled*, adding closure captures along the way when
    /// the binding lives in an enclosing function. `None` if unbound.
    ///
    /// For a `var` the resolved term holds the cell, not the contents — the
    /// caller decides whether to dereference (a read) or write through it.
    pub(super) fn resolve_local_term(&mut self, name: &str) -> Option<TermId> {
        let tid = self.scope_lookup(name)?;
        if self.needs_capture(name) {
            Some(self.get_or_add_capture(name, tid))
        } else {
            Some(tid)
        }
    }

    /// Is the scope that binds `name` below index `limit`? Used to ask whether
    /// a binding is module-level: `limit` is the outermost function boundary,
    /// so anything below it was declared outside every function.
    pub(super) fn binding_is_below_scope(&self, name: &str, limit: usize) -> bool {
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if scope.contains_key(name) {
                return i < limit;
            }
        }
        false
    }

    /// Was the innermost binding of `name` declared `var`? Answered against
    /// the scope that actually binds the name, so an inner `let` shadowing an
    /// outer `var` (or the reverse) reports its own kind.
    pub(super) fn binding_is_var(&self, name: &str) -> bool {
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if scope.contains_key(name) {
                return self.var_scopes[i].contains(name);
            }
        }
        false
    }

    /// Record a non-fatal diagnostic at `span`. Compilation succeeds; the
    /// warning rides along on the compiled program, like the type checker's.
    pub(super) fn warn_at(&mut self, span: SourceSpan, message: String) {
        self.warnings
            .push(crate::diagnostic::Diagnostic::new(span, message));
    }

    /// Record a fatal compile error at `span`. Compilation continues so a
    /// single run can report more than one, but `compile_modules` will fail.
    pub(super) fn error_at(&mut self, span: SourceSpan, message: String) {
        let file = self.error_file.clone();
        self.errors
            .push((crate::diagnostic::Diagnostic::new(span, message), file));
    }

    // -----------------------------------------------------------------------
    // Term emission
    // -----------------------------------------------------------------------

    fn emit_term(
        &mut self,
        op: TermOp,
        inputs: SmallVec<[TermId; 4]>,
        name: Option<String>,
    ) -> TermId {
        let block_id = self.current_block;
        let reg = self.alloc_register(block_id);
        let term_id = TermId(self.terms.len() as u32);

        self.terms
            .push(Term::new(term_id, op, inputs, block_id, name, reg));
        // The block's ordered terms array is its execution order (and the
        // wire form); this is its single append site.
        self.blocks[block_id.0 as usize].terms.push(term_id);
        term_id
    }

    fn emit_term_with_children(
        &mut self,
        op: TermOp,
        inputs: SmallVec<[TermId; 4]>,
        name: Option<String>,
        child_blocks: SmallVec<[BlockId; 2]>,
    ) -> TermId {
        let tid = self.emit_term(op, inputs, name);
        self.terms[tid.0 as usize].child_blocks = child_blocks;
        tid
    }

    /// Create a phantom term — allocates a register and creates a term for scope
    /// resolution, but does NOT link it into the block's execution list.
    fn emit_phantom_term(&mut self, name: String) -> TermId {
        let block_id = self.current_block;
        let reg = self.alloc_register(block_id);
        let term_id = TermId(self.terms.len() as u32);
        self.terms.push(Term::new(
            term_id,
            TermOp::Copy,
            SmallVec::new(),
            block_id,
            Some(name),
            reg,
        ));
        term_id
    }

    // `>=` keeps the guard right if MAX_BLOCK_REGISTERS drops below u16::MAX.
    #[allow(clippy::absurd_extreme_comparisons)]
    fn alloc_register(&mut self, block_id: BlockId) -> RegisterIndex {
        let reg = self.next_register.get(&block_id).copied().unwrap_or(0);
        if reg >= MAX_BLOCK_REGISTERS {
            // Past the limit every value shares the last register. The program
            // never runs: `report_register_overflow` makes it a compile error.
            self.register_overflow.get_or_insert(false);
            return RegisterIndex(MAX_BLOCK_REGISTERS - 1);
        }
        self.next_register.insert(block_id, reg + 1);
        RegisterIndex(reg)
    }

    /// Turn a block running out of registers into a compile error at `span`,
    /// the first time it is seen.
    pub(super) fn report_register_overflow(&mut self, span: SourceSpan) {
        if self.register_overflow == Some(false) {
            self.register_overflow = Some(true);
            self.error_at(span, register_overflow_message());
        }
    }
}

/// Collect declared function signatures from a statement list, keyed by
/// `(name, arity)`. Only the *resolved* types are kept — an un-annotated or
/// unrecognized-name parameter/return becomes `None` (checked as `any`). Later
/// declarations of the same `(name, arity)` win. Pure so it is unit-testable
/// without a live [`Compiler`]; `prescan_declarations` folds the result into
/// A module's *stable* identity, for deciding whether two declarations of the
/// same `(name, arity)` are the same declaration seen twice.
///
/// Not the display name: the same file is `button.ptl` when it is the entry
/// and `bloom/button` when something imports it, so comparing display names
/// would make one declaration look like two — and `petal suggest --from`,
/// which deliberately compiles a library both ways, would then discard every
/// suggestion as ambiguous. The canonical path is the same either way; an
/// in-memory module has no path and falls back to its registered name.
fn module_identity(module: &LoadedModule) -> String {
    match &module.origin {
        Some(path) => crate::source_fs::try_canonicalize(path)
            .unwrap_or_else(|_| path.clone())
            .to_string_lossy()
            .into_owned(),
        None => module.display_name.clone(),
    }
}

/// [`Compiler::fn_signatures`].
pub(crate) fn collect_fn_signatures(
    stmts: &[Stmt],
    classes: &crate::classes::ClassTable,
) -> HashMap<(String, usize), FnSignature> {
    let mut sigs = HashMap::new();
    for stmt in stmts {
        if let StmtKind::FnDecl {
            name, params, ret, ..
        } = &stmt.kind
        {
            let sig = FnSignature {
                params: params
                    .iter()
                    .map(|p| resolve_ann(p.ty.as_ref(), classes))
                    .collect(),
                ret: resolve_ann(ret.as_ref(), classes),
                optional: params.iter().filter(|p| p.has_default()).count(),
            };
            sigs.insert((name.clone(), params.len()), sig);
        }
    }
    sigs
}

/// Collect declared parameter *names*, keyed by `(name, arity)` exactly like
/// [`collect_fn_signatures`], so a call site can be checked against the names
/// the declaration wrote (`f(limit: 10)`). Later declarations of the same
/// `(name, arity)` win, as there too.
pub(crate) fn collect_fn_param_names(stmts: &[Stmt]) -> HashMap<(String, usize), Vec<String>> {
    let mut names = HashMap::new();
    for stmt in stmts {
        if let StmtKind::FnDecl { name, params, .. } = &stmt.kind {
            names.insert(
                (name.clone(), params.len()),
                params.iter().map(|p| p.name.clone()).collect(),
            );
        }
    }
    names
}
