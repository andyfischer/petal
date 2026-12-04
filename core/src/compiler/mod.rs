//! Compiler - Transforms AST into term-graph IR.
//!
//! Single recursive pass over the AST, emitting terms and blocks.
//!
//! The compiler is split by concern:
//! - `mod.rs`     — compiler state, blocks, scopes, term emission, prescan
//! - `stmt`       — statement compilation (let/assign/loops/state/decls)
//! - `expr`       — expression compilation (incl. match patterns)
//! - `function`   — function bodies, closures, capture tracking
//! - `phi`        — cross-block rebind detection, phi joins, loop carries
//! - `state_ids`  — the name-derived declaration and callsite ids that key
//!                  `state` slots

mod callback_state;
mod capture_lag;
mod enums;
pub use enums::collect_enums;
mod expr;
mod function;
pub(crate) mod hint_names;
mod match_check;
mod autodiff_removed;
pub(crate) mod moved_widgets;
mod native;
mod phi;
pub(crate) use phi::assigned_names;
mod state_ids;
mod stmt;

pub(crate) use state_ids::{append_ordinal, callee_text, shift_arg_names};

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
    last_term_in_block: HashMap<BlockId, TermId>,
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
    /// Spans of every literal in the data of a `config let` initializer
    /// (`crate::source_diff::config_data_literals`): the term each compiles
    /// to is marked `is_config`, so `140` in `config let BOX = {x: 140}` is
    /// config data to direct manipulation, as a scalar `config let` is.
    config_literals: HashSet<SourceSpan>,
    /// Spans of the current module's top-level `let` statements that are
    /// settings (`crate::static_value::is_setting`: `let X = tunable(…)` or
    /// `config let`). Their binding term is marked `is_config` and their data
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
    // See docs/syntax/var.md (Cross-function assignment).
    cross_fn_terms: HashSet<TermId>,

    // Per-block local-shadow log: block → (name → the binding that was live in
    // this block immediately before a `let`/`state` in it redeclared the name,
    // or `None` if there was no such in-block binding). Populated by
    // `note_shadow` when a declaration shadows a name the enclosing control
    // flow is carrying. From that point on the name is block-local: rebinds
    // stop sharing the carry slot and stop updating `block_rebinds`, and
    // `wire_phi_outs` carries the *frozen* pre-shadow value out instead of the
    // shadowed local's final value. See docs/syntax/var.md (Lexical shadowing).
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

    // ── Module system state (see docs/module-system.md) ──────────────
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

/// A function name several plain imports offer with disjoint parameter
/// counts, merged into one overload set (see `Compiler::merged_imports`).
struct MergedImport {
    name: String,
    /// Each offering module, the qualifier this file reaches it through, and
    /// the function set it offered, in import order.
    offers: Vec<MergedOffer>,
}

struct MergedOffer {
    module: String,
    qualifier: String,
    set: TermId,
}

/// A bare name two plain imports both offer, with nothing to choose between
/// them.
struct AmbiguousImport {
    name: String,
    /// `(module, the qualifier it is reachable through)`, in import order.
    offers: Vec<(String, String)>,
    /// The first offering module's path as the importing file wrote it.
    pin: String,
    /// The module whose imports met here (`None` for the entry file). A
    /// facade re-exports the marker, so the use that reports it can be in
    /// another file, where `offers`' qualifiers and `pin` mean nothing.
    module: Option<String>,
}

/// A plain import that took a core/std name (see `Compiler::prelude_shadows`).
struct PreludeShadow {
    /// The term the name is bound to through the import.
    bound: TermId,
    /// The exporting module, its qualifier in this file, and its path as
    /// this file wrote it.
    module: String,
    qualifier: String,
    written: String,
}

impl AmbiguousImport {
    /// The error for a use of the name in the module `using` (`None` for
    /// the entry file).
    fn message_in(&self, using: Option<&str>) -> String {
        if using == self.module.as_deref() {
            return self.message();
        }
        // Reached through a facade: name it, and spell an import of one of
        // the original modules the way the using file would write it.
        let modules: Vec<String> = self.offers.iter().map(|(m, _)| m.clone()).collect();
        let facade = self.module.as_deref().unwrap_or("the entry file");
        let first = &modules[0];
        format!(
            "`{name}` is ambiguous: '{facade}' re-exports it from both {modules} — import it \
             from one of them directly, as `import {spelled}: {name}`",
            name = self.name,
            modules = join_quoted(&modules),
            spelled = import_spelling(using, first),
        )
    }

    fn message(&self) -> String {
        let modules: Vec<String> = self.offers.iter().map(|(m, _)| m.clone()).collect();
        let qualified: Vec<String> = self
            .offers
            .iter()
            .map(|(_, q)| format!("`{q}.{}`", self.name))
            .collect();
        format!(
            "`{name}` is ambiguous: {modules} export it — write {qualified}, or pin one with \
             `import {first}: {name}`",
            name = self.name,
            modules = join_quoted(&modules),
            qualified = qualified.join(" or "),
            first = self.pin,
        )
    }
}

/// How the module `using` (`None` for the entry file) would write an import
/// of the module named `target`. A package module is imported by its name
/// from anywhere. A loose module's name is its path from the entry file's
/// directory (`./kit/button`), so from another loose file the path is
/// rebased onto that file's directory.
fn import_spelling(using: Option<&str>, target: &str) -> String {
    let loose = |n: &str| n.starts_with("./") || n.starts_with("../");
    let Some(using) = using.filter(|u| loose(u) && loose(target)) else {
        return target.to_string();
    };
    let segments = |n: &str| -> Vec<String> {
        n.split('/')
            .filter(|s| *s != ".")
            .map(str::to_string)
            .collect()
    };
    let mut from = segments(using);
    from.pop(); // the using file's own name: its directory is what counts
    let to = segments(target);
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    if from[common..].iter().any(|s| s == "..") {
        // Climbing out of a directory reached by `..` needs its name.
        return target.to_string();
    }
    let ups = from.len() - common;
    let rest = to[common..].join("/");
    if ups == 0 {
        format!("./{rest}")
    } else {
        format!("{}{rest}", "../".repeat(ups))
    }
}

/// `'a' and 'b'` / `'a', 'b' and 'c'`.
fn join_quoted(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => quoted.join(""),
    }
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
            last_term_in_block: HashMap::new(),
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
        let classes = std::mem::replace(&mut self.classes, crate::classes::ClassTable::new());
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
                            line: stmt.span.start.line as u32,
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
                requires.sort_by(|a, b| {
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
                    is_config,
                    is_var,
                    is_const,
                    ..
                } => crate::static_value::is_setting(value, *is_config, *is_var, *is_const),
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
        self.alias_written.clear();
        for diag in native_errors
            .into_iter()
            .chain(native::misplaced_native_decls(&stmts))
            .chain(native::conflicting_native_decls(&stmts))
            .chain(hint_names::reserved_hint_bindings(&stmts))
            // `dual`, `value_of` and `deriv_of` left `autodiff`
            // (docs/tasks/differentiation-rewrite.md, Phase 5).
            .chain(autodiff_removed::removed_dual_uses(module, &stmts))
        {
            self.errors.push((diag, self.error_file.clone()));
        }
        self.warnings.extend(misplaced_const_decls(&stmts));
        self.warnings.extend(builtin_class_shadows(&stmts, is_entry));
        // A bundled first-party package's own uses are not this program's
        // author's to change.
        if !is_bundled_copy(module) {
            // `const X = e` and `config let X = v` are deprecated
            // (docs/tasks/lifecycle-annotation-functions-refactor.md, Phase 5).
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
        // prelude's set, it joins it (docs/syntax/function-overloading.md, "Across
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

    /// Materialize a module's resolved imports into the current scope, lowest
    /// precedence first so each tier lands on top of the one below it:
    ///
    /// 1. implicit imports (the core prelude, then a host's),
    /// 2. plain imports — `import m` / `import m as x` — which bind every
    ///    export bare, plus the qualifier,
    /// 3. selective imports — `import m: a, b` — which bind exactly those
    ///    names and no qualifier.
    ///
    /// The file's own declarations are compiled afterwards and shadow all of
    /// them. Two plain imports that offer one name are not an error here: the
    /// name is bound to a marker and the error is raised where (and only if)
    /// the file uses it bare — see [`Self::check_import_use`].
    fn bind_imports(&mut self, module: &LoadedModule, stmts: &[Stmt]) -> Result<(), LoadError> {
        let declared = Self::declared_top_level_names(stmts);
        let missing = |m: &str| {
            // load_modules compiles dependencies first; a miss is a bug.
            LoadError::message(
                Phase::Compile,
                format!("internal error: module '{m}' was not compiled before its importer"),
            )
        };

        // What this module (transitively) imports, for the rule that an
        // importer's export shadows the export of what it imports.
        if let Some(name) = &module.name {
            let mut reach: HashSet<String> = HashSet::new();
            for import in &module.imports {
                let m = &import.decl.module;
                reach.insert(m.clone());
                if let Some(deeper) = self.import_closure.get(m) {
                    reach.extend(deeper.iter().cloned());
                }
            }
            self.import_closure.insert(name.clone(), reach);
        }

        // ── 1. implicit imports ──────────────────────────────────────────
        for import in module.imports.iter().filter(|i| i.implicit) {
            let m = &import.decl.module;
            let exports = self.module_exports.get(m).cloned().ok_or_else(|| missing(m))?;
            for name in &exports {
                let tid = self
                    .scope_lookup(&format!("{m}::{name}"))
                    .expect("export is bound under its qualified name");
                self.bind_imported_name(m, name, tid);
            }
            // A host prelude registered under a nested path is reached as
            // `menu.open()`, not by a path no expression can spell.
            self.module_aliases
                .insert(crate::ast::module_local_name(m).to_string(), m.clone());
        }

        // ── 2. plain imports ─────────────────────────────────────────────
        // Qualifiers first, then every offered name with who offers it.
        let mut offered: Vec<(String, Vec<(String, TermId)>)> = Vec::new();
        let mut offered_at: HashMap<String, usize> = HashMap::new();
        let mut qualifier_of: HashMap<String, String> = HashMap::new();
        // How this file spelled each module's path, for messages that suggest
        // an import line.
        let mut written_of: HashMap<String, String> = HashMap::new();
        for import in module.imports.iter().filter(|i| !i.implicit) {
            if import.decl.names.is_some() {
                continue;
            }
            let m = &import.decl.module;
            let exports = self.module_exports.get(m).cloned().ok_or_else(|| missing(m))?;
            let alias = import
                .decl
                .alias
                .clone()
                .unwrap_or_else(|| crate::ast::module_local_name(m).to_string());
            if let Some(existing) = self.module_aliases.get(&alias)
                && existing != m
                && self.explicit_aliases.contains(&alias)
            {
                return Err(LoadError::message(
                    Phase::Compile,
                    format!(
                        "{}: '{}' is already an alias for module '{}' and cannot also \
                         alias '{}'",
                        module.display_name, alias, existing, m
                    ),
                ));
            }
            self.module_aliases.insert(alias.clone(), m.clone());
            self.explicit_aliases.insert(alias.clone());
            self.alias_written
                .insert(alias.clone(), import.written.clone());
            self.plain_imports.push((m.clone(), alias.clone()));
            qualifier_of.entry(m.clone()).or_insert(alias);
            written_of
                .entry(m.clone())
                .or_insert_with(|| import.written.clone());

            for name in &exports {
                let tid = self
                    .scope_lookup(&format!("{m}::{name}"))
                    .expect("export is bound under its qualified name");
                let at = *offered_at.entry(name.clone()).or_insert_with(|| {
                    offered.push((name.clone(), Vec::new()));
                    offered.len() - 1
                });
                let from = &mut offered[at].1;
                // The same declaration reached by two routes (a re-export,
                // or the module imported twice) is one offer.
                if !from.iter().any(|(om, otid)| om == m || *otid == tid) {
                    from.push((m.clone(), tid));
                }
                if import.decl.exported && !declared.contains(name) {
                    self.reexported_names.insert(name.clone());
                }
            }
        }
        for (name, mut from) in offered {
            // An importer's export shadows the export of a module it imports:
            // `bloom` is built on `ui` and redeclares `button` on purpose.
            if from.len() > 1 {
                let modules: Vec<String> = from.iter().map(|(m, _)| m.clone()).collect();
                from.retain(|(m, _)| {
                    !modules.iter().any(|other| {
                        other != m
                            && self
                                .import_closure
                                .get(other)
                                .is_some_and(|reach| reach.contains(m))
                    })
                });
            }
            let prelude = self.prelude_binding(&name);
            let (owner, tid) = match from.as_slice() {
                [(m, tid)] => (m.clone(), *tid),
                _ => {
                    let modules: Vec<String> = from.iter().map(|(m, _)| m.clone()).collect();
                    match self.merge_disjoint_sets(&name, &from) {
                        Some(set) => {
                            let offers = from
                                .iter()
                                .map(|(m, otid)| MergedOffer {
                                    module: m.clone(),
                                    qualifier: qualifier_of.get(m).cloned().unwrap_or_else(
                                        || crate::ast::module_local_name(m).to_string(),
                                    ),
                                    set: *otid,
                                })
                                .collect();
                            self.merged_imports.insert(
                                set,
                                MergedImport {
                                    name: name.clone(),
                                    offers,
                                },
                            );
                            self.scope_bind(name.clone(), set);
                            continue;
                        }
                        None => {
                            // Ambiguous. Nothing is wrong until the file
                            // uses the name bare.
                            let marker = self.emit_phantom_term(name.clone());
                            let pin = written_of
                                .get(&modules[0])
                                .cloned()
                                .unwrap_or_else(|| modules[0].clone());
                            let offers = modules
                                .into_iter()
                                .map(|m| {
                                    let q = qualifier_of.get(&m).cloned().unwrap_or_else(|| {
                                        crate::ast::module_local_name(&m).to_string()
                                    });
                                    (m, q)
                                })
                                .collect();
                            self.ambiguous_imports.insert(
                                marker,
                                AmbiguousImport {
                                    name: name.clone(),
                                    offers,
                                    pin,
                                    module: self.current_module.clone(),
                                },
                            );
                            self.scope_bind(name.clone(), marker);
                            continue;
                        }
                    }
                }
            };
            self.bind_imported_name(&owner, &name, tid);
            if let Some(bound) = self.scope_lookup(&name) {
                // A plain import that takes a core/std name away is worth a
                // word where the file uses it — unless it is the same thing,
                // or a first-party package doing it on purpose.
                if let Some(prelude) = prelude
                    && prelude != tid
                    && !self.first_party_modules.contains(&owner)
                {
                    let q = qualifier_of
                        .get(&owner)
                        .cloned()
                        .unwrap_or_else(|| crate::ast::module_local_name(&owner).to_string());
                    let written = written_of.get(&owner).cloned().unwrap_or(owner.clone());
                    self.prelude_shadows.insert(
                        name.clone(),
                        PreludeShadow {
                            bound,
                            module: owner,
                            qualifier: q,
                            written,
                        },
                    );
                }
            }
        }

        // ── 3. selective imports ─────────────────────────────────────────
        // Selectively-imported name → module it came from, for collision
        // provenance within this one file.
        let mut selective: HashMap<String, String> = HashMap::new();
        for import in module.imports.iter().filter(|i| !i.implicit) {
            let Some(names) = &import.decl.names else {
                continue;
            };
            let m = &import.decl.module;
            let exports = self.module_exports.get(m).cloned().ok_or_else(|| missing(m))?;
            for name in names {
                if !exports.contains(name) {
                    return Err(LoadError::message(
                        Phase::Compile,
                        format!(
                            "{}: module '{}' has no export '{}' (exports: {})",
                            module.display_name,
                            m,
                            name,
                            if exports.is_empty() {
                                "none".to_string()
                            } else {
                                exports.join(", ")
                            }
                        ),
                    ));
                }
                if let Some(other) = selective.get(name) {
                    if other == m {
                        continue;
                    }
                    return Err(LoadError::message(
                        Phase::Compile,
                        format!(
                            "{}: '{}' is imported from both '{}' and '{}'",
                            module.display_name, name, other, m
                        ),
                    ));
                }
                if declared.contains(name) {
                    return Err(LoadError::message(
                        Phase::Compile,
                        format!(
                            "{}: '{}' is imported from '{}' but is also declared in this \
                             file",
                            module.display_name, name, m
                        ),
                    ));
                }
                let tid = self
                    .scope_lookup(&format!("{m}::{name}"))
                    .expect("export is bound under its qualified name");
                // A selective import pins the name: it replaces an ambiguity
                // marker outright, and otherwise lands like any binding.
                if self
                    .scope_lookup(name)
                    .is_some_and(|t| self.ambiguous_imports.contains_key(&t))
                {
                    self.scope_unbind(name);
                }
                self.bind_imported_name(m, name, tid);
                self.prelude_shadows.remove(name);
                selective.insert(name.clone(), m.clone());
                if import.decl.exported {
                    self.reexported_names.insert(name.clone());
                }
            }
        }

        // What each qualifier's own name means now, before the file declares
        // anything: `q.member` is the module's member for as long as the
        // file has not rebound `q` (see `try_module_member`).
        let floors: Vec<(String, Option<TermId>)> = self
            .explicit_aliases
            .iter()
            .map(|alias| (alias.clone(), self.scope_lookup(alias)))
            .collect();
        self.alias_floor.extend(floors);
        Ok(())
    }

    /// What `name` means with no import at all, when that is a core builtin
    /// or a `std` export: the binding a plain import of the same name hides.
    fn prelude_binding(&self, name: &str) -> Option<TermId> {
        if crate::native_decl::core_decls().get(name).is_some() {
            return self.builtin_phantoms.get(name).copied();
        }
        self.scopes
            .first()
            .and_then(|global| global.get(&format!("{}::{name}", crate::env::STD_MODULE)))
            .copied()
    }

    /// One overload set over every offer, when all of them are function sets
    /// and no argument count reaches two of them. `None` otherwise. A variant
    /// with defaults takes every count from its required parameters up, so
    /// `f(a, b = 1)` and another module's `f(a)` share the count 1.
    fn merge_disjoint_sets(&mut self, name: &str, from: &[(String, TermId)]) -> Option<TermId> {
        let mut by_arity: std::collections::BTreeMap<usize, TermId> = Default::default();
        let mut taken: HashSet<usize> = HashSet::new();
        for (_, tid) in from {
            let (_, variants) = self.overload_view(*tid)?;
            for (arity, variant) in variants {
                let optional = self.optional_params(variant);
                for count in arity.saturating_sub(optional)..=arity {
                    if !taken.insert(count) {
                        return None;
                    }
                }
                by_arity.insert(arity, variant);
            }
        }
        let members: Vec<TermId> = by_arity.values().copied().collect();
        let inputs: SmallVec<[TermId; 4]> = members.iter().copied().collect();
        let display = self.qualified_name(name);
        let set = self.emit_term(TermOp::MakeOverloadSet, inputs, Some(display));
        self.record_fn_set(set, members);
        Some(set)
    }

    /// Remove `name` from the innermost scope.
    fn scope_unbind(&mut self, name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.remove(name);
        }
        if let Some(vars) = self.var_scopes.last_mut() {
            vars.remove(name);
        }
        if let Some(cells) = self.fn_cell_scopes.last_mut() {
            cells.remove(name);
        }
    }

    /// The checks a *bare* use of `name` owes its imports, at `span`:
    ///
    /// - an error when two plain imports both offer the name and nothing
    ///   higher (a declaration, a selective import) decides between them;
    /// - a warning, once per name per file, when a plain import took the name
    ///   from a core builtin or a `std` function.
    pub(super) fn check_import_use(&mut self, name: &str, span: SourceSpan) {
        let Some(tid) = self.scope_lookup(name) else {
            return;
        };
        if let Some(ambiguous) = self.ambiguous_imports.get(&tid) {
            let message = ambiguous.message_in(self.current_module.as_deref());
            self.error_at(span, message);
            return;
        }
        if let Some(shadow) = self.prelude_shadows.get(name)
            && shadow.bound == tid
        {
            let message = format!(
                "`{name}` here is the one module '{}' exports, which hides the builtin \
                 `{name}` — write `{}.{name}` to say so, or `import {}: {name}` to take it on \
                 purpose",
                shadow.module, shadow.qualifier, shadow.written
            );
            self.prelude_shadows.remove(name);
            self.warn_at(span, message);
        }
    }

    /// The warning a *call* through a bare name owes its imports: the name is
    /// an overload set stitched together from unrelated plain imports, so
    /// which module answers depends on how many arguments were written.
    /// Warn about a call that reaches a deprecated `ui` widget
    /// ([`moved_widgets`]): once per name per file, unless an ignore comment
    /// covers the call's line.
    pub(super) fn note_moved_widget(&mut self, tid: TermId, name: &str, span: SourceSpan) {
        let Some(ignores) = &self.moved_widget_ignores else {
            return;
        };
        let line = (span.start.line as usize).saturating_sub(1);
        if ignores.suppresses(moved_widgets::RULE, line) {
            return;
        }
        let Some((Some(module), _)) = self.overload_view(tid) else {
            return;
        };
        if module != moved_widgets::MODULE || !self.moved_widget_warned.insert(name.to_string()) {
            return;
        }
        self.warnings
            .push(crate::diagnostic::Diagnostic::new(span, moved_widgets::message(name)));
    }

    pub(super) fn check_import_call(
        &mut self,
        name: &str,
        argc: usize,
        positional: bool,
        span: SourceSpan,
    ) {
        let Some(tid) = self.scope_lookup(name) else {
            return;
        };
        self.note_moved_widget(tid, name, span);
        let Some(merged) = self.merged_imports.get(&tid) else {
            // The function set an import bound, held to the counts *it*
            // takes. The checker's own pass knows functions by bare name
            // across the whole program, so it cannot tell which module's
            // `score` this file's imports resolved to; this is where that is
            // known. A call that names its arguments is left to the run.
            if positional
                && let Some(ranges) = self.imported_arities(tid)
                && !ranges.iter().any(|&(lo, hi)| lo <= argc && argc <= hi)
                && !self.arity_reported_at(span)
            {
                let expected = crate::backend::calls::arity_ranges(ranges);
                self.warnings.push(crate::diagnostic::Diagnostic::error(
                    span,
                    format!(
                        "`{name}` expects {} argument{}, got {argc}",
                        expected.join(" or "),
                        if expected == ["1"] { "" } else { "s" },
                    ),
                ));
            }
            return;
        };
        // The module whose set takes this many arguments is the one the call
        // reaches, so that is the qualifier to suggest. When none does, the
        // call is an arity error, which the checker reports by itself; a
        // warning about which module it picks would only contradict it.
        let fits = |offer: &MergedOffer| {
            self.imported_arities(offer.set)
                .is_some_and(|ranges| ranges.iter().any(|&(lo, hi)| lo <= argc && argc <= hi))
        };
        let picked = if positional {
            merged.offers.iter().find(|o| fits(o))
        } else {
            None
        };
        let modules: Vec<String> = merged.offers.iter().map(|o| o.module.clone()).collect();
        let name = merged.name.clone();
        let message = match picked {
            Some(offer) => format!(
                "`{name}` is exported by {} with different parameter counts; this call takes \
                 {argc} argument{}, so it calls the one from '{}' — qualify it (`{}.{name}`) to \
                 say so",
                join_quoted(&modules),
                if argc == 1 { "" } else { "s" },
                offer.module,
                offer.qualifier,
            ),
            // A call that names its arguments is matched when it runs.
            None if !positional => format!(
                "`{name}` is exported by {} with different parameter counts — qualify the call \
                 ({}) to say which",
                join_quoted(&modules),
                merged
                    .offers
                    .iter()
                    .map(|o| format!("`{}.{name}`", o.qualifier))
                    .collect::<Vec<_>>()
                    .join(" or "),
            ),
            None => return,
        };
        self.warn_at(span, message);
    }

    /// Whether the checker already reported an error for the call at `span`.
    fn arity_reported_at(&self, span: SourceSpan) -> bool {
        self.warnings.iter().any(|d| {
            d.severity == crate::diagnostic::Severity::Error
                && d.span.file == span.file
                && d.span.start.offset == span.start.offset
        })
    }

    /// Bind an import under its bare name, carrying the binding kind over from
    /// the qualified name. An exported `var` has to stay a `var` here: the
    /// bound term holds the *cell*, so a binding that lost its kind would
    /// forward the raw cell id to every read and break the containment
    /// invariant (no expression ever evaluates to a cell — §6d).
    fn bind_imported_name(&mut self, module: &str, name: &str, tid: TermId) {
        // An import over a name some *other* module already put in this scope
        // joins the two overload sets: the higher-precedence import (this one)
        // wins every arity it defines, and the arities only the outgoing
        // binding had stay reachable. Non-functions, and two bindings from the
        // same module, shadow exactly as before.
        if let Some(existing) = self.scope_lookup(name)
            && let Some(merged) = self.merge_overload_binding(name, existing, tid)
        {
            // The merged value is an ordinary function value, not a cell — the
            // exporting module has already run and filled any cell of its own.
            self.scope_bind(name.to_string(), merged);
            return;
        }
        if self.binding_is_var(&format!("{module}::{name}")) {
            self.scope_bind_var(name.to_string(), tid);
            self.imported_vars
                .insert(name.to_string(), (module.to_string(), tid));
        } else if self.binding_is_fn_cell(&format!("{module}::{name}")) {
            // A hoisted `fn` binds its cell; the bare alias has to know that,
            // or a read would forward the cell id instead of the closure.
            self.scope_bind_fn_cell(name.to_string(), tid);
        } else {
            self.scope_bind(name.to_string(), tid);
        }
    }

    /// Record a finished module's exports: every top-level binding declared
    /// with the `pub` modifier that the module didn't itself import (imports
    /// are not re-exported). Each export is also bound in the global scope under
    /// its qualified name (`"ui::button"`), which is how alias access, later
    /// importers, and `Env::call_function` reach it. A module with no `pub`
    /// declarations exports nothing — the default is private.
    fn capture_exports(
        &mut self,
        module: &LoadedModule,
        scope: HashMap<String, TermId>,
        vars: HashSet<String>,
        fn_cells: HashSet<String>,
    ) {
        let module_name = module.name.as_deref().expect("not the entry file");
        // A name this file merely imports is not part of its surface — unless
        // the import said `pub import`, which is exactly the point of one.
        let imported: std::collections::HashSet<&str> = module
            .imports
            .iter()
            .filter(|i| !i.decl.exported)
            .flat_map(|i| i.decl.names.iter().flatten())
            .map(String::as_str)
            .collect();

        let exported = Self::exported_top_level_names(&module.stmts);
        let reexported = &self.reexported_names;

        let mut names: Vec<String> = scope
            .keys()
            .filter(|n| {
                (exported.contains(n.as_str()) || reexported.contains(n.as_str()))
                    && !imported.contains(n.as_str())
            })
            .cloned()
            .collect();
        names.sort_unstable(); // deterministic export order for messages

        let own_fns: HashSet<&str> = module
            .stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                StmtKind::FnDecl { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        for name in &names {
            let tid = scope[name];
            if own_fns.contains(name.as_str()) {
                self.fn_homes.insert(tid, module_name.to_string());
            }
            let qualified = format!("{module_name}::{name}");
            if let Some(global) = self.scopes.first_mut() {
                global.insert(qualified.clone(), tid);
            }
            // An exported `var` stays a `var` under its qualified name, so an
            // importer's read of it dereferences the cell rather than
            // forwarding the raw cell id. Only the owning module can `set` it:
            // `set m.x = 1` is rooted at the module alias, which is not a
            // binding, so there is no cross-module write syntax.
            if vars.contains(name)
                && let Some(global_vars) = self.var_scopes.first_mut()
            {
                global_vars.insert(qualified.clone());
            }
            // A hoisted `fn` exports its *cell* for the same reason: an
            // importer's read has to dereference it, not forward the cell id.
            if fn_cells.contains(name)
                && let Some(global_cells) = self.fn_cell_scopes.first_mut()
            {
                global_cells.insert(qualified);
            }
        }
        self.module_exports.insert(module_name.to_string(), names);
    }

    /// Top-level names a module declares (fn, enum, let, state, and a
    /// class's constructor) — the set a selective import may collide with.
    fn declared_top_level_names(stmts: &[Stmt]) -> std::collections::HashSet<String> {
        let mut names = std::collections::HashSet::new();
        for stmt in stmts {
            match &stmt.kind {
                StmtKind::FnDecl { name, .. }
                | StmtKind::NativeFn(crate::ast::NativeFnDecl { name, .. })
                | StmtKind::Let { name, .. }
                | StmtKind::State { name, .. }
                | StmtKind::Memo { name, .. }
                | StmtKind::ClassDecl { name, .. }
                | StmtKind::EnumDecl { name, .. } => {
                    names.insert(name.clone());
                }
                _ => {}
            }
        }
        names
    }

    /// Top-level names a module explicitly marks `pub` (fn, enum, let,
    /// state, class) — the set that importers may see. Everything else is private.
    /// `pub` is the single privacy rule: a name is exported iff its
    /// declaration is marked `pub`, regardless of a leading underscore
    /// (`pub fn _helper` exports normally).
    fn exported_top_level_names(stmts: &[Stmt]) -> std::collections::HashSet<String> {
        let mut names = std::collections::HashSet::new();
        for stmt in stmts {
            if !stmt.exported {
                continue;
            }
            match &stmt.kind {
                StmtKind::FnDecl { name, .. }
                | StmtKind::NativeFn(crate::ast::NativeFnDecl { name, .. })
                | StmtKind::Let { name, .. }
                | StmtKind::State { name, .. }
                // A class exports *one* name covering both of its positions:
                // the constructor `Point(…)` and the type `Point`. Importers
                // get this set as their class scope too (see
                // `visible_class_names`), so an unexported class is private in
                // type position exactly as it is in call position.
                | StmtKind::ClassDecl { name, .. }
                // An enum exports its one name; its variants are members of
                // it (`mod.Color.red`).
                | StmtKind::EnumDecl { name, .. } => {
                    names.insert(name.clone());
                }
                _ => {}
            }
        }
        names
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
            entry: None,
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

        let prev = self.last_term_in_block.get(&block_id).copied();

        let mut term = Term::new(term_id, op, inputs, block_id, name, reg);
        term.block_prev = prev;
        self.terms.push(term);

        // Link prev -> this
        if let Some(prev_id) = prev {
            self.terms[prev_id.0 as usize].block_next = Some(term_id);
        } else {
            // First term in block — set as entry
            self.blocks[block_id.0 as usize].entry = Some(term_id);
        }

        // The ordered terms array is the wire form of this linked list
        // (schema v0.2); this is its single append site, so the two stay in
        // lockstep by construction.
        self.blocks[block_id.0 as usize].terms.push(term_id);

        self.last_term_in_block.insert(block_id, term_id);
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

    // -----------------------------------------------------------------------
    // Prescan for forward references
    // -----------------------------------------------------------------------

    /// Reject overload groups (same top-level name, 2+ `fn` declarations) whose
    /// members carry inconsistent `pub` markers. Export visibility is tracked
    /// per *name*, and all arities of an overloaded fn share one name binding, so
    /// marking a single arity `pub` would silently export the whole set (and
    /// leak the unmarked arities). Rather than pick a winner, require the author
    /// to be explicit: mark every overload `pub`, or none.
    fn check_overload_export_consistency(stmts: &[Stmt]) -> Result<(), LoadError> {
        // name -> (any exported, any not exported), in first-seen order.
        let mut groups: Vec<String> = Vec::new();
        let mut seen: HashMap<String, (bool, bool)> = HashMap::new();
        for stmt in stmts {
            if let StmtKind::FnDecl { name, .. }
            | StmtKind::NativeFn(crate::ast::NativeFnDecl { name, .. }) = &stmt.kind
            {
                let entry = seen.entry(name.clone()).or_insert_with(|| {
                    groups.push(name.clone());
                    (false, false)
                });
                if stmt.exported {
                    entry.0 = true;
                } else {
                    entry.1 = true;
                }
            }
        }
        for name in groups {
            let (any_exported, any_plain) = seen[&name];
            if any_exported && any_plain {
                return Err(LoadError::message(
                    Phase::Compile,
                    format!(
                        "overloaded function '{name}' has mixed `pub` markers: \
                         mark all overloads `pub` or none"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Register this module's `class` declarations and the methods declared on
    /// them, before anything is compiled. Every diagnostic here is *fatal*
    /// (unlike the type checker's warnings): a duplicate field or a method on
    /// a type that does not exist has no reasonable code to generate.
    fn prescan_classes(&mut self, stmts: &[Stmt], module: Option<&str>) {
        let diags = collect_type_decls(&mut self.classes, stmts, module);
        let file = self.error_file.clone();
        self.errors
            .extend(diags.into_iter().map(|d| (d, file.clone())));
    }

    /// The class and enum names the file being compiled may spell — in an
    /// annotation or in call position, which are the same name — each with
    /// the identity it means (`./shapes::Circle`). A file sees the classes and
    /// enums it declares plus the ones it imports; a module-private class is
    /// invisible outside its own file, exactly as its constructor is.
    /// (Built-in classes need no import and are added by
    /// [`ClassTable::lookup`] itself.)
    ///
    /// A bare name means what the scope binds it to after the imports, so the
    /// import tiers and their ambiguity rule hold in type position too, and
    /// the file's own declaration wins over every import. An import that binds
    /// no bare name still offers its exports bare, when nothing else does: the
    /// constructor is reachable as `shapes.Circle(…)`, and a type annotation
    /// should reach the class as well. Each export is also reachable through
    /// the module's qualifier, as `shapes.Circle`.
    fn visible_class_names(
        &self,
        module: &LoadedModule,
        stmts: &[Stmt],
    ) -> HashMap<String, String> {
        let type_of = |tid: TermId| {
            self.enum_terms
                .get(&tid)
                .or_else(|| self.class_terms.get(&tid))
                .cloned()
        };
        let export_type =
            |m: &str, name: &str| self.scope_lookup(&format!("{m}::{name}")).and_then(type_of);
        let mut names: HashMap<String, String> = HashMap::new();
        // Bare names an import offers that the scope does not bind bare:
        // `None` once two imports offer different types.
        let mut unbound: HashMap<String, Option<String>> = HashMap::new();
        for import in &module.imports {
            let m = &import.decl.module;
            let Some(exports) = self.module_exports.get(m) else {
                continue;
            };
            let offered: Vec<&String> = match &import.decl.names {
                // `import m: A, B` — only the names asked for.
                Some(selected) if !import.implicit => selected.iter().collect(),
                // A plain, alias or implicit import carries the module's
                // whole exported surface.
                _ => exports.iter().collect(),
            };
            for name in offered {
                match self.scope_lookup(name) {
                    Some(tid) => {
                        if let Some(identity) = type_of(tid) {
                            names.insert(name.clone(), identity);
                        }
                    }
                    None => {
                        if let Some(identity) = export_type(m, name) {
                            unbound
                                .entry(name.clone())
                                .and_modify(|seen| {
                                    if seen.as_ref() != Some(&identity) {
                                        *seen = None;
                                    }
                                })
                                .or_insert(Some(identity));
                        }
                    }
                }
            }
        }
        for (name, identity) in unbound {
            if let Some(identity) = identity {
                names.entry(name).or_insert(identity);
            }
        }
        for (alias, m) in &self.module_aliases {
            for name in self.module_exports.get(m).into_iter().flatten() {
                if let Some(identity) = export_type(m, name) {
                    names.insert(format!("{alias}.{name}"), identity);
                }
            }
        }
        for stmt in stmts {
            if let StmtKind::ClassDecl { name, .. } | StmtKind::EnumDecl { name, .. } = &stmt.kind {
                names.insert(name.clone(), self.classes.qualify(name));
            }
        }
        names
    }

    /// The module qualifiers this file may write in a type annotation
    /// (`c: sh.Circle`), each with the module as the file spelled it, for the
    /// "module './shapes' has no export" warning. The same namespaces as
    /// [`Self::visible_namespaces`].
    fn type_qualifiers(&self) -> HashMap<String, crate::classes::Qualifier> {
        self.module_aliases
            .iter()
            .filter_map(|(alias, m)| {
                let exports = self.module_exports.get(m)?;
                let module = self.alias_written.get(alias).unwrap_or(m).clone();
                Some((
                    alias.clone(),
                    crate::classes::Qualifier {
                        module,
                        exports: exports.iter().cloned().collect(),
                    },
                ))
            })
            .collect()
    }

    /// Each module namespace this file can spell, with the names that module
    /// exports. `bind_imports` has already filled `module_aliases` by the time
    /// this runs, and dependencies compile before their importers, so
    /// `module_exports` is complete for everything reachable — including the
    /// re-exports a facade like `bloom` collects with `pub import m`.
    ///
    /// This is what lets the checker treat `bloom.button(r, label)` as a call
    /// to `button` rather than as a method on an opaque value. Without it an
    /// annotation on a library is checked only where a caller wrote
    /// `import bloom: button`, which is the rarer of the two call styles.
    fn visible_namespaces(&self) -> HashMap<String, HashSet<String>> {
        self.module_aliases
            .iter()
            .filter_map(|(alias, m)| {
                let exports = self.module_exports.get(m)?;
                Some((alias.clone(), exports.iter().cloned().collect()))
            })
            .collect()
    }

    /// Take this module's `native fn` declarations into the compile-wide
    /// tables: what the checker reads, the parameter lists a named call binds
    /// against, and the natives the program needs registered to run.
    fn record_native_decls(&mut self, module: &LoadedModule, stmts: &[Stmt]) {
        let own = crate::native_decl::NativeDecls::collect(stmts);
        if own.is_empty() {
            return;
        }
        let module_name = module
            .name
            .clone()
            .unwrap_or_else(|| module.display_name.clone());
        // In declaration order, one link per host native.
        let mut linked: HashSet<&str> = HashSet::new();
        for stmt in stmts {
            let StmtKind::NativeFn(decl) = &stmt.kind else {
                continue;
            };
            let Some(info) = own.get(&decl.name) else {
                continue;
            };
            if !linked.insert(info.host.as_str()) {
                continue;
            }
            let signatures = info.signatures();
            self.declared_native_sigs
                .insert(info.host.clone(), signatures.clone());
            self.native_links.push(crate::native_decl::NativeLink {
                host: info.host.clone(),
                module: module_name.clone(),
                signatures,
            });
        }
        self.native_decls.absorb(&own);
    }

    /// Record that the program refers to the native term `tid` (a call, a
    /// read, a capture): see `used_native_terms`.
    pub(super) fn note_native_use(&mut self, tid: TermId) {
        if !self.native_links.is_empty() && self.native_terms.contains_key(&tid) {
            self.used_native_terms.insert(tid);
        }
    }

    /// Bind the name a `native fn` declares to the host native's term: the
    /// phantom the native already has when this `Env` registers it, else a
    /// phantom made here (named after the host native, so a run under an
    /// `Env` that *does* register it seeds the value by name, the way every
    /// native's is — see `Vm::push_root_frame`).
    fn bind_native_decl(&mut self, decl: &crate::ast::NativeFnDecl) {
        let host = decl.host_name();
        let tid = match self
            .builtin_phantoms
            .get(host)
            .or_else(|| self.declared_native_terms.get(host))
        {
            Some(&tid) => tid,
            None => {
                let tid = self.emit_phantom_term(host.to_string());
                self.declared_native_terms.insert(host.to_string(), tid);
                self.native_terms.insert(tid, host.to_string());
                tid
            }
        };
        self.scope_bind(decl.name.clone(), tid);
    }

    fn prescan_declarations(&mut self, module: &LoadedModule, stmts: &[Stmt]) {
        // Scope first: `collect_type_decls` resolves `fn Circle.diameter(...)`
        // against what this file can see, so a method on another module's
        // private class is an error rather than a silent extension.
        // This module's types take identities under its canonical name; the
        // entry file's keep their bare names.
        self.classes.set_namespace(module.name.clone());
        let visible = self.visible_class_names(module, stmts);
        self.classes.set_scope(visible);
        let qualifiers = self.type_qualifiers();
        self.classes.set_qualifiers(qualifiers);

        // Classes next: a signature may name one (`fn f(p: Point)`), and a
        // method declaration has to find its class whichever order the file
        // declares them in.
        self.prescan_classes(stmts, Some(module.display_name.as_str()));

        // What un-annotated parameters must be, read off the bodies. Computed
        // before this module's signatures join the map, so "declared by some
        // other module" means exactly that.
        // This module's `native fn` declarations join the compile-wide set
        // first: they are where a native's argument slots come from, and a
        // later module's declarations of a name stand in for an earlier one's.
        self.record_native_decls(module, stmts);
        let other_fns: HashSet<&str> = self.fn_signatures.keys().map(|(n, _)| n.as_str()).collect();
        let reqs = crate::typecheck::param_reqs::collect(
            stmts,
            &|n| other_fns.contains(n),
            &self.native_decls,
        );
        // This module's declarations replace any earlier module's of the same
        // `(name, arity)` — including one with no requirements, which must
        // not inherit the earlier one's.
        for stmt in stmts {
            if let StmtKind::FnDecl { name, params, .. } = &stmt.kind {
                self.fn_param_reqs.remove(&(name.clone(), params.len()));
            }
        }
        // Record declared signatures so the checker can verify call sites even
        // across forward references. Accumulates across modules, and is kept
        // per module too (see `module_fns`).
        let own = crate::typecheck::ModuleFns {
            signatures: collect_fn_signatures(stmts, &self.classes),
            param_names: collect_fn_param_names(stmts),
            param_reqs: reqs,
        };
        self.fn_param_reqs.extend(own.param_reqs.clone());
        self.fn_signatures.extend(own.signatures.clone());
        self.fn_param_names.extend(own.param_names.clone());
        self.module_fns
            .insert(module.name.clone().unwrap_or_default(), own);

        // Detect overloaded function names (same name, different arities)
        let mut fn_arities: HashMap<String, std::collections::HashSet<usize>> = HashMap::new();
        for stmt in stmts {
            if let StmtKind::FnDecl { name, params, .. } = &stmt.kind {
                fn_arities
                    .entry(name.clone())
                    .or_default()
                    .insert(params.len());
            }
        }
        for (name, arities) in fn_arities {
            if arities.len() > 1 {
                self.overloaded_fns.insert(name, arities.len());
            }
        }
    }

    /// The emitting half of the prescan: the declarations that are *hoisted* —
    /// class constructors, the cells of forward-referenced functions, enum
    /// phantoms, and the hoisted `fn` bodies themselves — all emitted into the
    /// root block ahead of the file's first statement.
    ///
    /// Split from [`Self::prescan_declarations`] so the type checker can run in
    /// between: a hoisted body's `c.first()` binds statically only if
    /// `method_dispatch` already says which class the receiver is, and that
    /// table is the checker's output.
    fn prescan_emit(&mut self, stmts: &[Stmt]) {
        // Which top-level `fn`s are hoisted, and which of them need a cell.
        // Both are decided before anything is emitted, because the cells have
        // to exist before the first hoisted body is compiled.
        // A `fn` that *shadows* a name already in scope — a builtin, or an
        // import — is left exactly where it is *when the file actually reads
        // the old meaning above the declaration*. That read is a deliberate
        // idiom (`let _draw_line = draw_line` above `fn draw_line`), and both
        // hoisting the declaration and binding the name to a cell would
        // silently turn it into nil or into unbounded recursion.
        //
        // Merely being in scope is not enough to hold a declaration back. Host
        // preludes are implicit imports that bind hundreds of bare names in
        // *every* module, so "in scope" alone would silently un-hoist any
        // library function whose name happens to collide with one of them —
        // making a call written above the declaration reach the prelude's
        // function instead of the module's own. See
        // `shadow_read_fn_names` for the exact reads that count.
        //
        // The predicate is handed to `hoistable_fn_names` rather than filtered
        // out afterwards, so a caller of such a `fn` is held back with it — a
        // hoisted caller would bind to the shadowed meaning.
        let shadow_read = shadow_read_fn_names(stmts);
        let protected = |n: &str| shadow_read.contains(n) && self.scope_lookup(n).is_some();
        let consts = hoistable_const_lets(stmts);
        let hoistable = hoistable_fn_names(stmts, &consts, protected);
        let mut forward = forward_referenced_fns(stmts);
        forward.extend(late_bound_fn_refs(stmts, &hoistable));
        // A variant of an overload set that calls its own name (the 3-argument
        // form forwarding to the 4-argument one) is compiled before the set
        // exists: each variant binds only `name#arity`, so the call would
        // reach whatever `name` meant before the set — another module's set
        // when an import put the name in scope. A cell makes the call reach
        // the set the declarations build. Only when something else already
        // binds the name: otherwise the call reaches the set as it always did,
        // and a cell would only rename the call-path state keys under it.
        forward.extend(
            self_referencing_overloads(stmts, &self.overloaded_fns)
                .into_iter()
                .filter(|n| self.scope_lookup(n).is_some()),
        );
        // Same two exclusions as hoisting: a name whose old meaning the file
        // reads above the declaration keeps that meaning until the declaration
        // shadows it, and a name a `let`/`state` also declares is rebound in
        // source order, which a cell would fight.
        let shadowed = top_level_value_names(stmts);
        forward.retain(|n| !protected(n) && !shadowed.contains(n));
        // Filtered by the same predicate, so a declaration that is still held
        // back warns about the calls above it instead of failing silently.
        let late: Vec<crate::diagnostic::Diagnostic> = late_declaration_warnings(stmts, &hoistable)
            .into_iter()
            .filter(|(name, _)| !protected(name))
            .map(|(_, d)| d)
            .collect();
        self.warnings.extend(late);
        self.hoisted_decls.clear();

        for stmt in stmts {
            match &stmt.kind {
                // A class is *hoisted*: its constructor is emitted here, ahead
                // of every statement in the file, and `compile_stmt` leaves the
                // declaration alone. The type name is already file-wide (the
                // prescan above put it in the table), so the constructor has to
                // be too — otherwise `Point(1, 2)` above `class Point` type-
                // checks clean and then calls nil at runtime. A class body has
                // nothing to evaluate, so there is no order to get wrong.
                StmtKind::ClassDecl { name, fields } => {
                    let ctor = self.compile_class_constructor(name, fields);
                    // The constructor's term is where the class is written.
                    // Hoisting moves *when* it is emitted, never where it came
                    // from — without this every `Point(...)` in a provenance
                    // chain reads `[no location]`, or worse, line 1.
                    self.source_map.add(ctor, stmt.span);
                    self.scope_bind(name.clone(), ctor);
                }
                StmtKind::FnDecl { name, .. } => {
                    if forward.contains(name) {
                        // Hoisted: bind the name to a cell now, ahead of every
                        // statement in the file, so a reference compiled before
                        // the declaration — including one inside a function
                        // written above it — resolves to the same box the
                        // declaration will fill. This is what makes mutual
                        // recursion possible: `a`'s closure captures `b`'s cell
                        // rather than `b`'s (still nil) value.
                        let nil = self.constants.intern(ConstantValue::Nil);
                        let nil_tid = self.emit_term(TermOp::Constant(nil), smallvec![], None);
                        let cell = self.emit_term(TermOp::CellNew, smallvec![nil_tid], None);
                        // Both are the declaration's, placed where it is
                        // written (and so in its module's file).
                        self.source_map.add(nil_tid, stmt.span);
                        self.source_map.add(cell, stmt.span);
                        self.own_fn_cells.insert(cell);
                        // What the name meant before (an imported set): the
                        // declaration still joins it when it fills the cell.
                        // (An overload set has one statement per variant, so
                        // the name may already be bound to this file's cell
                        // from its first variant: carry that cell's shadow.)
                        let shadowed = self.scope_lookup(name).and_then(|existing| {
                            if self.own_fn_cells.contains(&existing) {
                                self.cell_shadows.get(&existing).copied()
                            } else {
                                Some(existing)
                            }
                        });
                        if let Some(existing) = shadowed {
                            self.cell_shadows.insert(cell, existing);
                        }
                        self.scope_bind_fn_cell(name.clone(), cell);
                    } else if self.scope_lookup(name).is_none() {
                        let tid = self.emit_phantom_term(name.clone());
                        self.scope_bind(name.clone(), tid);
                    }
                }
                // A native declaration is file-wide like a class: the name
                // is bound here, ahead of every statement, to the native's
                // term. Nothing is emitted for a native the `Env` registers.
                StmtKind::NativeFn(decl) => self.bind_native_decl(decl),
                // An enum is hoisted like a class: its name is bound here.
                // Its constant data is evaluated below, once every hoisted
                // declaration is in scope.
                StmtKind::EnumDecl { .. } => self.bind_enum(stmt),
                _ => {}
            }
        }

        // Constant `let`s first, in source order, so every hoisted body below
        // can capture them (see `hoistable_const_lets`). Each is compiled by
        // the ordinary `let` path and then skipped where it is written.
        for stmt in stmts {
            if let StmtKind::Let { name, .. } = &stmt.kind
                && consts.contains(name)
            {
                self.compile_stmt(stmt);
                self.hoisted_decls.insert(stmt.span);
            }
        }

        // Emit the hoisted declarations, in source order, ahead of the file's
        // first statement. A hoisted `fn` closes over nothing this file
        // computes at run time (see `hoistable_fn_names`), so moving *when* its
        // closure is created cannot change what it sees — and it makes
        // `main()` above `fn main` work, not just calls between functions.
        // `compile_stmt` skips the declarations recorded here.
        for stmt in stmts {
            let StmtKind::FnDecl {
                name,
                class,
                params,
                ret,
                body,
            } = &stmt.kind
            else {
                continue;
            };
            if !hoistable.contains(name) {
                continue;
            }
            let param_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
            // `def_end` is where the declaration *is written*, not where it is
            // emitted: the capture-lag check compares it against the source
            // position of a later rebind, which hoisting must not move.
            let optional = params.iter().filter(|p| p.has_default()).count();
            let bound = self.compile_fn_decl(
                name,
                &param_names,
                optional,
                body,
                stmt.span,
                !crate::ast::declares_nil(ret.as_ref()),
            );
            if let Some(tid) = bound {
                self.source_map.add(tid, stmt.span);
            }
            // Methods are hoisted with everything else, in source order.
            // They have to be: a method's registration is what lets a pinned
            // `c.first()` bind to the declaration, and a hoisted function whose
            // body contains such a call is now compiled *here*. Registering in
            // this same pass keeps the two in the order the file wrote them.
            if let (Some(class), Some(tid)) = (class, bound) {
                let method = crate::compiler::method_base_name(&stmt.kind).to_string();
                self.emit_declare_method(class, &method, tid);
            }
            self.hoisted_decls.insert(stmt.span);
        }

        // Enum constant data last: it may call a hoisted function or read a
        // hoisted constant, but nothing the file computes as it runs.
        let unavailable: HashSet<String> = shadowed
            .iter()
            .filter(|n| !consts.contains(*n))
            .cloned()
            .collect();
        // A function held back from hoisting (its body reads something the
        // file computes as it runs) is not there to call yet either.
        let late_fns: HashSet<String> = stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                StmtKind::FnDecl { name, class: None, .. } if !hoistable.contains(name) => {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect();
        self.emit_enum_data(stmts, unavailable, &late_fns);
    }
}

/// Names this file binds to a *computed* value at the top level: `let`, `var`,
/// `state` and `memo`. A function body that mentions one of these is tied to the
/// order the file runs in, and so is a `fn` whose own name is one of them.
fn top_level_value_names(stmts: &[Stmt]) -> HashSet<String> {
    let mut names = HashSet::new();
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { name, .. } | StmtKind::State { name, .. } | StmtKind::Memo { name, .. } => {
                names.insert(name.clone());
            }
            _ => {}
        }
    }
    names
}

/// Top-level `fn` names the file *reads outside call position* in a statement
/// that runs before the declaration — the `let _draw_line = draw_line` idiom,
/// where the point of the read is to capture the meaning the declaration below
/// is about to shadow. Hoisting such a `fn` (or routing the name through a
/// cell) would make that read see the new meaning instead: nil at that point,
/// or, once the declaration lands, a function that calls itself forever.
///
/// Only statements that actually execute at that point are inspected. A `fn`
/// or lambda body written above the declaration runs later, by which time the
/// declaration has been made, so it must see the module's own function — that
/// is the ordinary forward reference, and holding a declaration back for it is
/// what silently rebound a library's own `fn spinner` to a host prelude's
/// `spinner` of a different arity.
///
/// Call position does not count either, for the same reason
/// `late_declaration_warnings` reports only calls: `f()` above `fn f` is a use
/// of the function, not a capture of the old meaning, and a hoistable `f` is
/// exactly what such a call wants. A call that cannot be hoisted is warned
/// about rather than silently rebound.
fn shadow_read_fn_names(stmts: &[Stmt]) -> HashSet<String> {
    let mut decl_at: HashMap<&str, usize> = HashMap::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if let StmtKind::FnDecl {
            name, class: None, ..
        } = &stmt.kind
        {
            decl_at.entry(name.as_str()).or_insert(i);
        }
    }
    if decl_at.is_empty() {
        return HashSet::new();
    }

    struct Reads<'a> {
        decl_at: &'a HashMap<&'a str, usize>,
        here: usize,
        out: &'a mut HashSet<String>,
    }
    impl Reads<'_> {
        fn note(&mut self, name: &str) {
            if let Some(&d) = self.decl_at.get(name)
                && d > self.here
            {
                self.out.insert(name.to_string());
            }
        }
    }
    impl crate::ast::ExprVisitor for Reads<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            // A lambda body runs later, like a `fn` body.
            if matches!(e.kind, ExprKind::Lambda { .. }) {
                return;
            }
            // `f(...)` uses `f`, it does not capture it — but the arguments
            // are ordinary reads and are still walked.
            if let ExprKind::Call { function, args, .. } = &e.kind
                && matches!(function.kind, ExprKind::Ident(_))
            {
                for arg in args {
                    self.visit_expr(arg);
                }
                return;
            }
            match &e.kind {
                ExprKind::Ident(name) | ExprKind::CellGet(name) => {
                    let name = name.clone();
                    self.note(&name);
                }
                _ => {}
            }
            crate::ast::walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            if matches!(s.kind, StmtKind::FnDecl { .. }) {
                return;
            }
            crate::ast::walk_stmt(self, s);
        }
    }

    let mut out = HashSet::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if matches!(stmt.kind, StmtKind::FnDecl { .. }) {
            continue;
        }
        let mut v = Reads {
            decl_at: &decl_at,
            here: i,
            out: &mut out,
        };
        crate::ast::ExprVisitor::visit_stmt(&mut v, stmt);
    }
    out
}

/// Top-level `fn` names whose declarations can be emitted ahead of the file's
/// statements — those whose bodies mention nothing the file *computes*: no
/// top-level `let`/`var`/`state` other than a hoisted constant `let` (`consts`,
/// from `hoistable_const_lets`). An enum is hoisted itself, so naming one —
/// or a variant of one — holds nothing back.
///
/// Such a function captures nothing from the file's run-time work, so creating
/// its closure early cannot change what the closure sees; a function that does
/// capture one stays exactly where it was written, capturing the same value it
/// captures today. Over-approximate on purpose — a body that merely reuses a
/// top-level name as a local is treated as depending on it — because the
/// failure mode of a false negative is only "this one is not hoisted".
///
/// An overloaded name is hoisted only if every arity is: the overload set is
/// emitted once the last variant compiles, so a split would gain nothing.
///
/// Blocking is **transitive**. A hoisted body is compiled up front, so every
/// name it calls resolves against the scope as it stands *there* — and a
/// function that stayed behind has not bound its name yet. When the stay-behind
/// also shadows something (`let _rect = draw_rect` above
/// `fn draw_rect(r, c)`, the shape every prelude uses), the early call does not
/// fail loudly: it binds to the *old* meaning, the 7-argument native, and the
/// record-form call dies at run time. So a function that references a
/// non-hoistable top-level function is itself non-hoistable, to a fixpoint.
///
/// `protected` reports the names whose pre-declaration meaning the file still
/// reads — a builtin or an import that a top-level statement above the `fn`
/// captures (see `shadow_read_fn_names`). Those declarations are left where
/// they are for the same reason (see `prescan_emit`), which makes them blocked
/// seeds here so their callers are held back too.
fn hoistable_fn_names(
    stmts: &[Stmt],
    consts: &HashSet<String>,
    protected: impl Fn(&str) -> bool,
) -> HashSet<String> {
    // A constant `let` is emitted ahead of the hoisted bodies (see
    // `hoistable_const_lets`), so reading one does not tie a body to the
    // file's run order.
    let mut computed = top_level_value_names(stmts);
    computed.retain(|n| !consts.contains(n));

    // Every top-level `fn`, with the names its body mentions. Kept so the
    // fixpoint below can re-ask "does this one reach anything blocked?"
    // without re-walking the AST.
    let mut fn_refs: Vec<(&str, HashSet<String>)> = Vec::new();
    // A name a `let`/`state` also declares is never hoisted: the two
    // declarations shadow each other in source order, and moving one of them
    // would change which meaning the statements between them see.
    let mut blocked: HashSet<String> = computed.clone();
    for stmt in stmts {
        // Methods (`fn C.first`, bound under `"C.first"`) are hoisted too:
        // their registration is what a pinned `c.first()` binds to, and the
        // functions containing such calls are hoisted now.
        let StmtKind::FnDecl { name, body, .. } = &stmt.kind else {
            continue;
        };
        let refs = idents_in_stmts(body);
        if refs.iter().any(|id| computed.contains(id.as_str())) || protected(name) {
            blocked.insert(name.clone());
        }
        fn_refs.push((name.as_str(), refs));
    }

    // Fixpoint: a `fn` that reaches a blocked name is blocked. Terminates
    // because `blocked` only grows and is bounded by the file's `fn` names.
    loop {
        let mut changed = false;
        for (name, refs) in &fn_refs {
            if blocked.contains(*name) {
                continue;
            }
            if refs.iter().any(|id| blocked.contains(id.as_str())) {
                blocked.insert((*name).to_string());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    fn_refs
        .iter()
        .map(|(name, _)| (*name).to_string())
        .filter(|n| !blocked.contains(n))
        .collect()
}

/// Top-level `let` names whose declarations can be emitted ahead of the file's
/// statements, alongside the hoisted `fn`s: a plain (non-`var`) `let` whose
/// initializer is a compile-time constant (`let NODE_W = 140`,
/// `let GAP = NODE_W / 2`, `let BG = {r: 20, g: 20, b: 24}`).
///
/// This is what lets a `fn` that reads such a constant be hoisted at all
/// (see `hoistable_fn_names`): the constant's value cannot depend on when it is
/// evaluated, so emitting it early changes nothing but the order — and the
/// common "layout constants at the top, helpers below, a `state` initialized by
/// a call to one of those helpers" file stops dying with `Cannot call nil`.
///
/// A candidate is disqualified — conservatively, since the cost of a false
/// negative is only "this one is not hoisted" — when:
/// - the name is declared more than once at the top level (another `let`, a
///   `var`/`state`, a `fn`, a class or an enum), or is the root of an
///   assignment or `@` anywhere in the file: a rebind would be reordered past;
/// - a statement *above* the `let` mentions the name, in any position: that
///   statement runs (or creates a closure) while the name still means
///   something else, and hoisting would change what it sees;
/// - the initializer is anything but literals, arithmetic/comparison/string
///   operators, lists, records with named fields, members of this file's
///   enums (`Kind.park`), and other hoisted constants declared above it. Division and modulo count only by a non-zero literal,
///   so no run-time error can move ahead of the file's earlier output.
fn hoistable_const_lets(stmts: &[Stmt]) -> HashSet<String> {
    use crate::ast::{AssignTarget, Literal, RecordField};

    // Declaration counts over every top-level binding form.
    let mut decls: HashMap<&str, usize> = HashMap::new();
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { name, .. }
            | StmtKind::State { name, .. }
            | StmtKind::Memo { name, .. }
            | StmtKind::ClassDecl { name, .. }
            | StmtKind::EnumDecl { name, .. } => *decls.entry(name.as_str()).or_default() += 1,
            StmtKind::FnDecl {
                name, class: None, ..
            } => *decls.entry(name.as_str()).or_default() += 1,
            _ => {}
        }
    }

    // Every name that is rebound or mutated anywhere, nesting included.
    struct Writes<'a>(&'a mut HashSet<String>);
    fn target_root(t: &AssignTarget) -> Option<&str> {
        let mut e = match t {
            AssignTarget::Name(n) => return Some(n),
            AssignTarget::Field(obj, _) | AssignTarget::Index(obj, _) => obj.as_ref(),
        };
        loop {
            match &e.kind {
                ExprKind::Ident(n) => return Some(n),
                ExprKind::FieldAccess { object, .. } | ExprKind::IndexAccess { object, .. } => {
                    e = object
                }
                _ => return None,
            }
        }
    }
    impl crate::ast::ExprVisitor for Writes<'_> {
        fn visit_stmt(&mut self, s: &Stmt) {
            if let StmtKind::Assign { target, .. } | StmtKind::Set { target, .. } = &s.kind
                && let Some(root) = target_root(target)
            {
                self.0.insert(root.to_string());
            }
            crate::ast::walk_stmt(self, s);
        }
    }
    let mut written = HashSet::new();
    {
        let mut w = Writes(&mut written);
        for stmt in stmts {
            crate::ast::ExprVisitor::visit_stmt(&mut w, stmt);
        }
    }

    fn is_const(e: &Expr, consts: &HashSet<String>, enums: &HashSet<&str>) -> bool {
        // `const(e)` compiles to `e` (the intrinsic), so it hoists as `e`.
        if let Some(inner) = crate::static_value::const_call_arg(e) {
            return is_const(inner, consts, enums);
        }
        match &e.kind {
            ExprKind::Literal(_) => true,
            ExprKind::Ident(n) => consts.contains(n),
            // `Kind.park`: a member of one of this file's enums.
            ExprKind::FieldAccess { object, .. } => {
                matches!(&object.kind, ExprKind::Ident(n) if enums.contains(n.as_str()))
            }
            ExprKind::UnaryOp { operand, .. } => is_const(operand, consts, enums),
            ExprKind::BinaryOp { op, left, right } => {
                let safe_op = match op {
                    BinOp::Div | BinOp::Mod => {
                        matches!(
                            &right.kind,
                            ExprKind::Literal(Literal::Int(n)) if *n != 0
                        ) || matches!(
                            &right.kind,
                            ExprKind::Literal(Literal::Float(f)) if *f != 0.0
                        )
                    }
                    _ => true,
                };
                safe_op && is_const(left, consts, enums) && is_const(right, consts, enums)
            }
            ExprKind::List(items) => items.iter().all(|i| is_const(i, consts, enums)),
            ExprKind::Record(fields) => fields.iter().all(|f| match f {
                RecordField::Named(_, v) => is_const(v, consts, enums),
                RecordField::Spread(_) => false,
            }),
            _ => false,
        }
    }

    // This file's enums, whose members are constants: the name is bound
    // ahead of the first statement and a variant needs nothing evaluated.
    let enums: HashSet<&str> = stmts
        .iter()
        .filter_map(|stmt| match &stmt.kind {
            StmtKind::EnumDecl { name, .. } if decls.get(name.as_str()) == Some(&1) => {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();

    let mut consts: HashSet<String> = HashSet::new();
    // Names mentioned by the statements seen so far (fn bodies included: a
    // `fn` above the `let` may itself be left in place and create its closure
    // there).
    let mut mentioned_above: HashSet<String> = HashSet::new();
    for stmt in stmts {
        if let StmtKind::Let {
            name,
            value,
            is_var: false,
            ..
        } = &stmt.kind
            && decls.get(name.as_str()) == Some(&1)
            && !written.contains(name)
            && !mentioned_above.contains(name)
            && is_const(value, &consts, &enums)
        {
            consts.insert(name.clone());
        }
        // An enum's constant data is evaluated after the hoisted constants,
        // wherever the declaration stands, so a mention there is not "above".
        if !matches!(stmt.kind, StmtKind::EnumDecl { .. }) {
            mentioned_above.extend(idents_in_stmts(std::slice::from_ref(stmt)));
        }
    }
    consts
}

/// A top-level `class` or `enum` that takes a built-in class's name (today
/// only `Rect`). The class table lets it. In the entry file the declaration
/// keeps the bare identity and so replaces the built-in for the whole
/// program: every library method and annotation that meant the built-in now
/// meets this one. In any other module it takes a module-scoped identity
/// (part C), so it only hides the built-in within that module. A warning,
/// not an error: the name stays the user's to choose
/// (docs/proposals/module-name-collisions.md, part B1).
fn builtin_class_shadows(stmts: &[Stmt], is_entry: bool) -> Vec<crate::diagnostic::Diagnostic> {
    stmts
        .iter()
        .filter_map(|stmt| {
            let (kind, name) = match &stmt.kind {
                StmtKind::ClassDecl { name, .. } => ("class", name),
                StmtKind::EnumDecl { name, .. } => ("enum", name),
                _ => return None,
            };
            let builtin = crate::classes::builtin_class(name)?;
            let methods = match builtin.methods.as_slice() {
                [] => String::new(),
                [a] => format!("its method `{}` and ", a.name),
                [a, b] => format!("its methods (`{}`, `{}`) and ", a.name, b.name),
                [a, b, ..] => format!("its methods (`{}`, `{}`, …) and ", a.name, b.name),
            };
            let message = if is_entry {
                format!(
                    "{kind} `{name}` replaces the built-in `{name}` in this program: \
                     {methods}every library that takes a `{name}` now see this one — \
                     pick another name"
                )
            } else {
                format!(
                    "{kind} `{name}` hides the built-in `{name}` in this module: here \
                     `{name}` means this one, while every library that takes a `{name}` \
                     still expects the built-in — pick another name"
                )
            };
            Some(crate::diagnostic::Diagnostic::new(stmt.span, message))
        })
        .collect()
}

/// A `const` anywhere but the top level of a file. Only a top-level
/// declaration is one value for the life of the program, which is what
/// `const` asserts and what [`crate::static_classify`] can check; inside a
/// function or a loop the binding is made again on every call or pass. Each
/// is an error, and the binding still compiles as the `let` it otherwise is.
///
/// The annotation `const(e)` likewise
/// (docs/tasks/lifecycle-annotation-functions-refactor.md): it means
/// something only as the whole initializer of a top-level `let`. Around a
/// part of one, in a function, on a `var` or a `state`, it is an error, and
/// the compiler erases it there too. Around a setting (`const(tunable(…))`)
/// it is an error because it would hide the `tunable`. A call of `const` with
/// anything but one argument is an error as well.
fn misplaced_const_decls(stmts: &[Stmt]) -> Vec<crate::diagnostic::Diagnostic> {
    use crate::diagnostic::Diagnostic;
    use crate::static_value::{const_call_arg, tunable_args};

    /// What a misplaced `const(…)` gets told, by the statement it is in.
    #[derive(Clone, Copy)]
    enum Place {
        Expr,
        Var,
        State,
    }
    struct Finder {
        depth: usize,
        /// The `const(…)` call that is a top-level `let`'s whole
        /// initializer, while that `let` is walked. By identity, not span:
        /// the call an `@const` annotation builds shares its span with the
        /// value it wraps, which may itself be a written `const(…)`
        /// (`@const let X = const(4)`).
        allowed: Option<*const Expr>,
        place: Vec<Place>,
        out: Vec<Diagnostic>,
    }
    impl crate::ast::ExprVisitor for Finder {
        fn visit_stmt(&mut self, s: &Stmt) {
            let mut place = Place::Expr;
            match &s.kind {
                StmtKind::Let {
                    name,
                    is_const: true,
                    ..
                } if self.depth > 0 => {
                    self.out.push(Diagnostic::error(
                        s.span,
                        format!(
                            "`const {name}` must be declared at the top level of a file, not \
                             inside a function, loop or block; use `let` here"
                        ),
                    ));
                }
                StmtKind::Let {
                    value,
                    is_var: false,
                    is_config,
                    ..
                } if self.depth == 0 => {
                    // `tunable(const(e))`: legal and pointless
                    // (`config-not-data` says so when `e` is not data).
                    if let Some(t) = tunable_args(value)
                        && const_call_arg(t.value).is_some()
                    {
                        self.allowed = Some(t.value as *const Expr);
                    }
                    if let Some(arg) = const_call_arg(value) {
                        self.allowed = Some(value as *const Expr);
                        if *is_config || tunable_args(arg).is_some() {
                            self.out.push(Diagnostic::error(
                                crate::ast::call_diagnostic_span(value),
                                as_written(
                                    value,
                                    "a setting of literals is already static; drop `const(…)`",
                                ),
                            ));
                        }
                    }
                }
                StmtKind::Let { is_var: true, .. } => place = Place::Var,
                StmtKind::State { .. } => place = Place::State,
                _ => {}
            }
            self.place.push(place);
            self.depth += 1;
            crate::ast::walk_stmt(self, s);
            self.depth -= 1;
            self.place.pop();
            if self.depth == 0 {
                self.allowed = None;
            }
        }
        fn visit_expr(&mut self, e: &Expr) {
            if let ExprKind::Call { function, .. } = &e.kind
                && matches!(&function.kind,
                    ExprKind::Ident(f) if f == crate::parse::CONST_ANNOTATION)
            {
                if const_call_arg(e).is_none() {
                    let message = if crate::ast::is_annotation_call(e) {
                        "`@const` takes no arguments: the declared value is the one that must \
                         be constant"
                    } else {
                        "`const(…)` takes one argument, the value that must be constant"
                    };
                    self.out.push(Diagnostic::error(
                        crate::ast::call_diagnostic_span(e),
                        message.to_string(),
                    ));
                } else if self.allowed != Some(e as *const Expr) || self.depth != 1 {
                    let message = match self.place.last() {
                        Some(Place::Var) => {
                            "`const(…)` checks a top-level `let`; a `var` is assigned again by \
                             definition, so it cannot be constant. Drop `const(…)`, or use `let`"
                        }
                        Some(Place::State) => {
                            "`const(…)` checks a top-level `let`; a `state` slot cannot be \
                             constant. Declare `let X = const(…)` and initialise the state \
                             from it"
                        }
                        _ if self.depth > 1 => {
                            "`const(…)` checks a top-level `let`; it cannot be used inside a \
                             function, loop or block. Drop it here"
                        }
                        _ => {
                            "`const(…)` checks a top-level `let`; it must wrap the whole \
                             initializer (`let X = const(…)`), not a part of it"
                        }
                    };
                    self.out.push(Diagnostic::error(
                        crate::ast::call_diagnostic_span(e),
                        as_written(e, message),
                    ));
                }
            }
            crate::ast::walk_expr(self, e);
        }
    }
    /// `message`, which names the call form, naming `@const` where that is
    /// what `call` was written as: an `@const` annotation is dropped, not
    /// `const(…)`.
    fn as_written(call: &Expr, message: &str) -> String {
        if crate::ast::is_annotation_call(call) {
            message
                .replace("`const(…)` checks", "`@const` checks")
                .replace("rop `const(…)`", "rop `@const`")
        } else {
            message.to_string()
        }
    }
    let mut finder = Finder {
        depth: 0,
        allowed: None,
        place: Vec::new(),
        out: Vec::new(),
    };
    for stmt in stmts {
        crate::ast::ExprVisitor::visit_stmt(&mut finder, stmt);
    }
    finder.out
}

/// Warn about the one forward reference hoisting cannot fix: a top-level
/// statement that *runs* a function whose declaration is below it and which
/// could not be hoisted, because its body reads something the file computes.
/// The call reaches a name that is still nil, and without this the only
/// symptom is `Cannot call nil` at run time with no mention of declaration
/// order — the thing that actually went wrong.
///
/// References from inside a function or lambda body are never reported: those
/// run later, by which point the declaration has executed. That is the whole
/// point of the cell, and it is why the visitor stops at every function
/// boundary.
fn late_declaration_warnings(
    stmts: &[Stmt],
    hoistable: &HashSet<String>,
) -> Vec<(String, crate::diagnostic::Diagnostic)> {
    let mut decl_at: HashMap<&str, usize> = HashMap::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if let StmtKind::FnDecl {
            name, class: None, ..
        } = &stmt.kind
        {
            decl_at.entry(name.as_str()).or_insert(i);
        }
    }

    struct Refs<'a> {
        decl_at: &'a HashMap<&'a str, usize>,
        hoistable: &'a HashSet<String>,
        here: usize,
        out: &'a mut Vec<(String, crate::diagnostic::Diagnostic)>,
    }
    impl crate::ast::ExprVisitor for Refs<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            // A lambda body runs later, like a `fn` body.
            if matches!(e.kind, ExprKind::Lambda { .. }) {
                return;
            }
            // Call position only. A bare mention (`let f2 = f`) is sometimes
            // deliberate — capturing a name's *current* meaning before a
            // declaration below shadows it — and the reported failure is
            // always a call.
            if let ExprKind::Call { function, .. } = &e.kind
                && let ExprKind::Ident(name) = &function.kind
                && let Some(&d) = self.decl_at.get(name.as_str())
                && d > self.here
                && !self.hoistable.contains(name)
            {
                self.out.push((
                    name.clone(),
                    crate::diagnostic::Diagnostic::new(
                        function.span,
                        format!(
                            "call to `{name}` before its declaration, which is further down \
                             this file and cannot be hoisted: its body reads a value the file \
                             computes at run time, so at this point `{name}` is still nil. \
                             Move this call below the declaration of `{name}`."
                        ),
                    ),
                ));
            }
            crate::ast::walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            if matches!(s.kind, StmtKind::FnDecl { .. }) {
                return;
            }
            crate::ast::walk_stmt(self, s);
        }
    }

    let mut out = Vec::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if matches!(stmt.kind, StmtKind::FnDecl { .. }) {
            continue;
        }
        let mut v = Refs {
            decl_at: &decl_at,
            hoistable,
            here: i,
            out: &mut out,
        };
        crate::ast::ExprVisitor::visit_stmt(&mut v, stmt);
    }
    out
}

/// Top-level `fn` names that a *hoisted* body references but that are not
/// themselves hoisted — they are bound where they are written, which is after
/// every hoisted declaration, so the reference has to go through a cell to
/// reach them at all. (A hoisted body referencing another hoisted function
/// declared later is already covered by `forward_referenced_fns`.)
fn late_bound_fn_refs(stmts: &[Stmt], hoistable: &HashSet<String>) -> HashSet<String> {
    let top_level_fns: HashSet<&str> = stmts
        .iter()
        .filter_map(|s| match &s.kind {
            StmtKind::FnDecl {
                name, class: None, ..
            } => Some(name.as_str()),
            _ => None,
        })
        .collect();

    let mut needed = HashSet::new();
    for stmt in stmts {
        // Every hoisted body, methods included — each is compiled before the
        // file's first statement, so each one's references are subject to the
        // same rule.
        let StmtKind::FnDecl { name, body, .. } = &stmt.kind else {
            continue;
        };
        if !hoistable.contains(name) {
            continue;
        }
        for id in idents_in_stmts(body) {
            if top_level_fns.contains(id.as_str()) && !hoistable.contains(&id) {
                needed.insert(id);
            }
        }
    }
    needed
}

/// Every name spelled anywhere inside `stmts`, nesting included: plain
/// identifiers, `get x` / `@x`, and the root of an assignment target. Bindings
/// are not tracked, so this is a superset of the free variables — every caller
/// here wants exactly that conservatism, and every *spelling* of a name has to
/// be in it or a body that reads `get hits` looks independent of `var hits`.
fn idents_in_stmts(stmts: &[Stmt]) -> HashSet<String> {
    struct Idents<'a>(&'a mut HashSet<String>);
    impl crate::ast::ExprVisitor for Idents<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            match &e.kind {
                ExprKind::Ident(name) | ExprKind::CellGet(name) => {
                    self.0.insert(name.clone());
                }
                _ => {}
            }
            crate::ast::walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            // An assignment's target root is a name the statement touches but
            // never an `Ident` expression, so `walk_stmt` would not show it.
            // (`walk_stmt` covers the object/index expressions of the other
            // two target forms, whose roots are ordinary identifiers.)
            if let StmtKind::Assign {
                target: crate::ast::AssignTarget::Name(name),
                ..
            }
            | StmtKind::Set {
                target: crate::ast::AssignTarget::Name(name),
                ..
            } = &s.kind
            {
                self.0.insert(name.clone());
            }
            crate::ast::walk_stmt(self, s);
        }
    }
    let mut names = HashSet::new();
    let mut v = Idents(&mut names);
    for stmt in stmts {
        crate::ast::ExprVisitor::visit_stmt(&mut v, stmt);
    }
    names
}

/// The top-level `fn` names in `stmts` that are *used before they are
/// declared* — the ones that need hoisting.
///
/// A name qualifies when it appears as an identifier anywhere in a statement
/// that precedes its first declaration, which includes the body of a function
/// declared above it: that is exactly the mutual-recursion case (`fn a` calls
/// `b`, `fn b` calls `a` — `b` is forward-referenced, `a` is not).
///
/// Deliberately an over-approximation: it does not track shadowing, so a local
/// `b` inside an earlier function also marks the top-level `b`. The cost of a
/// false positive is one indirection on reads of that name; the cost of a false
/// negative is a call to nil, so the analysis errs toward hoisting. Names never
/// mentioned before their declaration keep their direct binding and are
/// completely unaffected.
///
/// Method declarations (`fn Point.scaled(...)`, whose bound name is
/// `"Point.scaled"`) can never match: that name has no identifier spelling.
/// Method registration therefore keeps its source-order behaviour.
/// Top-level overloaded `fn` names that one of their own variants' bodies
/// references (see the call site in `prescan_emit`).
fn self_referencing_overloads(
    stmts: &[Stmt],
    overloaded: &HashMap<String, usize>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for stmt in stmts {
        if let StmtKind::FnDecl {
            name,
            class: None,
            body,
            ..
        } = &stmt.kind
            && overloaded.contains_key(name)
            && idents_in_stmts(body).contains(name)
        {
            out.insert(name.clone());
        }
    }
    out
}

fn forward_referenced_fns(stmts: &[Stmt]) -> HashSet<String> {
    // First declaration index per top-level fn name.
    let mut decl_at: HashMap<&str, usize> = HashMap::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if let StmtKind::FnDecl {
            name, class: None, ..
        } = &stmt.kind
        {
            decl_at.entry(name.as_str()).or_insert(i);
        }
    }
    if decl_at.is_empty() {
        return HashSet::new();
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut forward = HashSet::new();
    for (i, stmt) in stmts.iter().enumerate() {
        for (name, &d) in &decl_at {
            if d == i && seen.contains(*name) {
                forward.insert((*name).to_string());
            }
        }
        seen.extend(idents_in_stmts(std::slice::from_ref(stmt)));
    }
    forward
}

/// Fold every `class` declaration in `stmts`, every `enum` declaration, and
/// every method declared on a class or an enum into `classes`. `module` is the declaring
/// file's display name, used to name
/// both sides of a cross-module duplicate; `None` for a single-file
/// compilation. Returns the fatal diagnostics found — a nested `class`, a
/// duplicate field, a redeclared class, a name that collides with a built-in
/// type, a duplicate method, a method on a type that does not exist, or a
/// method on an enum whose name its variants already answer to. Pure
/// over the class table so it is unit-testable without a live [`Compiler`], and
/// so the checker's tests can build the same table the compiler would.
pub fn collect_type_decls(
    classes: &mut crate::classes::ClassTable,
    stmts: &[Stmt],
    module: Option<&str>,
) -> Vec<crate::diagnostic::Diagnostic> {
    let mut diags = Vec::new();
    let mut err = |span: SourceSpan, message: String| {
        diags.push(crate::diagnostic::Diagnostic::new(span, message));
    };

    // A `class` is a top-level declaration, so a nested one is rejected before
    // anything else — it is never registered, and never becomes a second,
    // invisible meaning for a name the table already holds.
    let nested = nested_decls(stmts, |s| match &s.kind {
        StmtKind::ClassDecl { name, .. } => Some(name),
        _ => None,
    });
    for (span, name) in nested {
        err(
            span,
            format!(
                "class `{name}` must be declared at the top level of a file, not inside \
                 a function or block"
            ),
        );
    }

    for stmt in stmts {
        let StmtKind::ClassDecl { name, fields } = &stmt.kind else {
            continue;
        };
        let mut seen: HashSet<&str> = HashSet::new();
        let mut defs = Vec::new();
        for f in fields {
            if !seen.insert(f.name.as_str()) {
                // The *second* `x`, not the class — a field-level mistake is
                // reported at the field (see `ClassFieldDecl::span`).
                err(
                    if f.span.start.line > 0 {
                        f.span
                    } else {
                        stmt.span
                    },
                    format!("duplicate field `{}` in class `{}`", f.name, name),
                );
                continue;
            }
            defs.push(crate::classes::ClassField {
                name: f.name.clone(),
                ty: f.ty.as_ref().and_then(|t| t.resolved),
            });
        }
        if let Err(msg) = classes.declare(
            crate::classes::ClassDef {
                name: name.clone(),
                fields: defs,
                methods: Vec::new(),
                builtin: false,
            },
            module,
        ) {
            err(stmt.span, msg);
        }
    }

    // Enums after the classes, so a class and an enum of one name in one file
    // is reported against the enum, and before the methods, so a method's
    // signature may name an enum of this file (`fn Point.paint(p, k: Kind)`).
    let enum_diags = collect_enums(classes, stmts, module);

    // Methods last: a class declared anywhere in the file is now known, so
    // `fn Point.shifted(...)` above `class Point` is fine. A method may be
    // declared on an enum as well (`fn Kind.describe(k: Kind)`), under the
    // same rules plus the naming rules of `enum_method_name_clash`.
    let mut method_diags = Vec::new();
    for stmt in stmts {
        let StmtKind::FnDecl {
            class: Some(class),
            params,
            ret,
            ..
        } = &stmt.kind
        else {
            continue;
        };
        let owner = match (classes.lookup(class), classes.lookup_enum(class)) {
            (Some(id), _) => crate::types::Type::Class(id),
            (None, Some(id)) => crate::types::Type::EnumOf(id),
            (None, None) => {
                err(
                    stmt.span,
                    format!(
                        "cannot declare a method on `{class}`: no class of that name \
                         (declare it with `class {class}` and its fields indented under it)"
                    ),
                );
                continue;
            }
        };
        let method = method_base_name(&stmt.kind);
        if let crate::types::Type::EnumOf(id) = owner {
            // Only an enum this file declares takes methods: two importers of
            // one enum could otherwise each declare the same method on it.
            let bare = crate::program::strip_module(class.rsplit('.').next().unwrap_or(class));
            if classes.enum_name(id) != classes.qualify(bare) {
                err(
                    stmt.span,
                    format!(
                        "cannot declare a method on `{class}`: `{class}` is an enum of \
                         another module, and methods are declared only on an enum of this \
                         file (write a function that takes the variant, `fn {method}(v: \
                         {class}, …)`)"
                    ),
                );
                continue;
            }
            if let Some(d) = enum_method_name_clash(stmts, bare, method, stmt.span) {
                method_diags.push(d);
                continue;
            }
        }
        // The receiver is the first parameter and the call site supplies it, so
        // a method with no parameters can never be called: `c.f()` passes one
        // argument to a function that takes none. Reject the declaration rather
        // than let every call site report a baffling arity mismatch.
        let Some(recv) = params.first() else {
            err(
                stmt.span,
                format!(
                    "method `{class}.{method}` declares no receiver parameter \
                     (write `fn {class}.{method}(self: {class}, …)`)"
                ),
            );
            continue;
        };
        // That receiver is whatever `recv.method(...)` dispatched on, so it is
        // always an instance of the type the method is declared on. An
        // annotation that such an instance cannot fill describes a call that
        // can never happen: the declaration is malformed, not merely suspect,
        // so this is fatal rather than one of the checker's warnings.
        let instance = match owner {
            crate::types::Type::EnumOf(_) => "a variant",
            _ => "an instance",
        };
        if let Some(declared) = resolve_ann(recv.ty.as_ref(), classes)
            && !owner.is_assignable_to(&declared)
        {
            err(
                stmt.span,
                format!(
                    "method `{class}.{method}` declares its receiver `{}` as `{}`, \
                     but a method on `{class}` always receives {instance} of `{class}`",
                    recv.name,
                    declared.display(classes),
                ),
            );
        }
        // The same signature shape `collect_fn_signatures` builds for a free
        // function, receiver included — it is what lets a call site read the
        // method's return type instead of inferring `any`.
        let sig = FnSignature {
            params: params
                .iter()
                .map(|p| resolve_ann(p.ty.as_ref(), classes))
                .collect(),
            ret: resolve_ann(ret.as_ref(), classes),
            optional: params.iter().filter(|p| p.has_default()).count(),
        };
        let declared = match owner {
            crate::types::Type::Class(id) => classes.declare_method(id, method, sig),
            crate::types::Type::EnumOf(id) => classes.declare_enum_method(id, method, sig),
            _ => unreachable!("a method's owner is a class or an enum"),
        };
        if let Err(msg) = declared {
            err(stmt.span, msg);
        }
    }
    diags.extend(method_diags);
    diags.extend(enum_diags);
    diags
}

/// Why `fn Kind.method` may not take the name `method`, if it may not: the
/// name is already something `Kind`'s variants answer to, so the method
/// would be unreachable or ambiguous. `enum_name` is the enum as this file
/// declares it, and `span` the method's declaration. The refused names:
///
/// - a **variant** of the enum: `Op.fight(…)` builds the variant while
///   `op.fight()` would call the method;
/// - a **payload field or data key** of any variant: method-call dispatch
///   tries a variant's own fields first, so the method would never run on
///   that variant;
/// - **`name`, `all`, `from`**: the members every enum and every variant
///   already has.
///
/// The error cites the variant whose name it collides with, by line.
fn enum_method_name_clash(
    stmts: &[Stmt],
    enum_name: &str,
    method: &str,
    span: SourceSpan,
) -> Option<crate::diagnostic::Diagnostic> {
    use crate::program::{ENUM_MEMBERS, VARIANT_NAME_FIELD};
    if method == VARIANT_NAME_FIELD || ENUM_MEMBERS.contains(&method) {
        let what = if method == VARIANT_NAME_FIELD {
            format!("every variant's own `.{method}`")
        } else {
            format!("the enum's own `{enum_name}.{method}`")
        };
        return Some(crate::diagnostic::Diagnostic::new(
            span,
            format!(
                "method `{enum_name}.{method}` has the name of {what}, which it could never \
                 replace: pick another name"
            ),
        ));
    }
    let variants = stmts.iter().find_map(|s| match &s.kind {
        StmtKind::EnumDecl { name, variants } if name == enum_name => Some(variants),
        _ => None,
    })?;
    for v in variants {
        if v.name == method {
            return Some(crate::diagnostic::Diagnostic::citing(
                span,
                format!(
                    "method `{enum_name}.{method}` has the name of the variant \
                     `{enum_name}.{method}` (line {{line}}): `{enum_name}.{method}` is the \
                     variant, and a method of its enum may not share its name — pick \
                     another name"
                ),
                v.span,
            ));
        }
        let what = if v.fields.iter().any(|f| f == method) {
            "payload field"
        } else if v.data.iter().any(|d| d.key == method) {
            "data key"
        } else {
            continue;
        };
        return Some(crate::diagnostic::Diagnostic::citing(
            span,
            format!(
                "method `{enum_name}.{method}` has the name of a {what} of `{enum_name}` \
                 (`{enum_name}.{}` declares `{method}` on line {{line}}): `v.{method}` reads \
                 the {what}, so the method could never be called on that variant — pick \
                 another name",
                v.name
            ),
            v.span,
        ));
    }
    None
}

/// Every declaration `declares` picks out of `stmts` that is *not* at the top
/// level, with the span to blame and the name it tried to declare.
///
/// Classes and enums are top-level-only. The alternative — genuinely scoped,
/// distinct nested classes — would need a scoped class table, per-scope heap
/// tags and a scoped `type()`; without all of that a nested `class Inner` was
/// simply a second, unregistered meaning for a name whose tag, dispatch and
/// annotations all still pointed at the top-level `Inner`.
fn nested_decls(
    stmts: &[Stmt],
    declares: fn(&Stmt) -> Option<&String>,
) -> Vec<(SourceSpan, String)> {
    struct Collect(fn(&Stmt) -> Option<&String>, Vec<(SourceSpan, String)>);
    impl crate::ast::ExprVisitor for Collect {
        fn visit_stmt(&mut self, s: &Stmt) {
            if let Some(name) = (self.0)(s) {
                self.1.push((s.span, name.clone()));
            }
            crate::ast::walk_stmt(self, s);
        }
    }
    let mut v = Collect(declares, Vec::new());
    // `walk_stmt` visits a statement's *children*, so a top-level declaration
    // is skipped and everything nested underneath one is not.
    for stmt in stmts {
        crate::ast::walk_stmt(&mut v, stmt);
    }
    v.1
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
        Some(path) => std::fs::canonicalize(path)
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

/// Resolve a written annotation, falling back to the class table for a name the
/// parser could not resolve on its own (class names need context — see
/// [`crate::types::Type::resolve`]). `None` means "no annotation, or a name
/// nothing recognizes", which the checker treats as `any`.
pub(crate) fn resolve_ann(
    ann: Option<&crate::ast::TypeAnn>,
    classes: &crate::classes::ClassTable,
) -> Option<crate::types::Type> {
    let ann = ann?;
    ann.resolved.or_else(|| classes.declared_type(&ann.name))
}

/// The bare method name of a method declaration — `center_x` for
/// `fn Rect.center_x(...)`, whose [`StmtKind::FnDecl::name`] is the qualified
/// `Rect.center_x`. Returns the whole name for a plain function.
pub(crate) fn method_base_name(kind: &StmtKind) -> &str {
    let StmtKind::FnDecl { name, class, .. } = kind else {
        return "";
    };
    match class {
        Some(c) => &name[c.len() + 1..],
        None => name,
    }
}

#[cfg(test)]
mod import_spelling_tests {
    use super::import_spelling;

    #[test]
    fn an_import_is_spelled_from_the_using_file() {
        // A package module, and any module seen from the entry file, as named.
        assert_eq!(import_spelling(None, "./kit/button"), "./kit/button");
        assert_eq!(import_spelling(Some("./app/user"), "kit/button"), "kit/button");
        // A loose module, from a loose file elsewhere.
        assert_eq!(import_spelling(Some("./app/user"), "./kit/button"), "../kit/button");
        assert_eq!(import_spelling(Some("./kit/menu"), "./kit/button"), "./button");
        assert_eq!(import_spelling(Some("./user"), "./kit/button"), "./kit/button");
        assert_eq!(import_spelling(Some("./a/b/c"), "./x"), "../../x");
        assert_eq!(import_spelling(Some("./app/user"), "../shared/rng"), "../../shared/rng");
    }
}

#[cfg(test)]
mod enum_method_decl_tests {
    //! The declaration rules for a method on an enum
    //! (docs/proposals/enum-methods.md): the class rules, plus the names an
    //! enum's variants already answer to.
    use super::collect_type_decls;
    use crate::classes::ClassTable;
    use crate::rewrite::parse_ast;

    const ENUM: &str = "enum Op\n  fight(cost: 0),\n  flee(cost: 2),\n  walk(steps, cost: 1),\nend\n";

    /// The fatal diagnostics of `ENUM` followed by `methods`.
    fn errors(methods: &str) -> Vec<String> {
        let (_, stmts) = parse_ast(&format!("{ENUM}{methods}")).expect("parse");
        let mut classes = ClassTable::new();
        collect_type_decls(&mut classes, &stmts, None)
            .into_iter()
            .map(|d| d.message)
            .collect()
    }

    fn one_error(methods: &str) -> String {
        match errors(methods).as_slice() {
            [one] => one.clone(),
            other => panic!("expected one error for {methods:?}, got {other:?}"),
        }
    }

    #[test]
    fn a_method_on_an_enum_is_declared() {
        let (_, stmts) =
            parse_ast(&format!("{ENUM}fn Op.label(o: Op) -> string\n  o.name\nend\nfn Op.label(o, x)\n  x\nend\n"))
                .unwrap();
        let mut classes = ClassTable::new();
        assert!(collect_type_decls(&mut classes, &stmts, None).is_empty());
        let id = classes.lookup_enum("Op").unwrap();
        let arities: Vec<usize> = classes.enum_methods(id).iter().map(|m| m.arity).collect();
        assert_eq!(arities, [1, 2], "overloads by arity, receiver included");
    }

    #[test]
    fn a_method_may_not_take_a_variants_name() {
        let e = one_error("fn Op.fight(o)\n  1\nend\n");
        assert!(e.contains("has the name of the variant `Op.fight` (line 2)"), "{e}");
    }

    #[test]
    fn a_method_may_not_take_a_payload_fields_name() {
        let e = one_error("fn Op.steps(o)\n  1\nend\n");
        assert!(
            e.contains("has the name of a payload field of `Op` (`Op.walk` declares `steps` on line 4)"),
            "{e}"
        );
    }

    #[test]
    fn a_method_may_not_take_a_data_keys_name() {
        let e = one_error("fn Op.cost(o)\n  1\nend\n");
        assert!(
            e.contains("has the name of a data key of `Op` (`Op.fight` declares `cost` on line 2)"),
            "{e}"
        );
    }

    #[test]
    fn a_method_may_not_take_an_enum_members_name() {
        for name in ["name", "all", "from"] {
            let e = one_error(&format!("fn Op.{name}(o)\n  1\nend\n"));
            assert!(e.contains(&format!("method `Op.{name}` has the name of")), "{e}");
            assert!(e.contains("pick another name"), "{e}");
        }
    }

    #[test]
    fn the_class_rules_hold_for_an_enum_method() {
        let e = one_error("fn Op.f()\n  1\nend\n");
        assert!(e.contains("declares no receiver parameter"), "{e}");
        let e = one_error("fn Op.f(o: int)\n  1\nend\n");
        assert!(e.contains("always receives a variant of `Op`"), "{e}");
        let e = one_error("fn Op.f(o)\n  1\nend\nfn Op.f(o)\n  2\nend\n");
        assert!(e.contains("method `Op.f` is already declared with 1 parameter"), "{e}");
    }
}

#[cfg(test)]
mod prescan_tests {
    use super::collect_fn_signatures;
    use crate::rewrite::parse_ast;
    use crate::types::{FnSignature, Type};

    fn sigs(src: &str) -> std::collections::HashMap<(String, usize), FnSignature> {
        let (_, stmts) = parse_ast(src).expect("parse");
        collect_fn_signatures(&stmts, &crate::classes::ClassTable::new())
    }

    #[test]
    fn collects_param_and_return_types() {
        let table = sigs("fn area(r: float) -> float\n  r * r\nend");
        assert_eq!(
            table.get(&("area".to_string(), 1)),
            Some(&FnSignature {
                params: vec![Some(Type::Float)],
                ret: Some(Type::Float),
                optional: 0,
            })
        );
    }

    #[test]
    fn un_annotated_and_unknown_slots_are_none() {
        // `b` un-annotated, `banana` unrecognized, no return annotation.
        let table = sigs("fn f(a: int, b, c: banana)\n  a\nend");
        assert_eq!(
            table.get(&("f".to_string(), 3)),
            Some(&FnSignature {
                params: vec![Some(Type::Int), None, None],
                ret: None,
                optional: 0,
            })
        );
    }

    #[test]
    fn arity_overloads_get_distinct_entries() {
        let table =
            sigs("fn g(x: int) -> int\n  x\nend\nfn g(x: int, y: int) -> int\n  x + y\nend");
        assert_eq!(table.len(), 2);
        assert_eq!(table[&("g".to_string(), 1)].params, vec![Some(Type::Int)]);
        assert_eq!(
            table[&("g".to_string(), 2)].params,
            vec![Some(Type::Int), Some(Type::Int)]
        );
    }

    #[test]
    fn no_functions_yields_empty_table() {
        assert!(sigs("let x: int = 5\nprint(x)").is_empty());
    }

    fn param_names(src: &str) -> std::collections::HashMap<(String, usize), Vec<String>> {
        let (_, stmts) = parse_ast(src).expect("parse");
        super::collect_fn_param_names(&stmts)
    }

    #[test]
    fn collects_param_names_by_arity() {
        let table = param_names("fn g(x)\n  x\nend\nfn g(x, limit: int)\n  x\nend");
        assert_eq!(table[&("g".to_string(), 1)], vec!["x".to_string()]);
        assert_eq!(
            table[&("g".to_string(), 2)],
            vec!["x".to_string(), "limit".to_string()]
        );
    }

    #[test]
    fn collects_method_names_under_the_qualified_name() {
        let table = param_names("class R\n  w: int\nend\nfn R.grow(r, by)\n  r\nend");
        assert_eq!(
            table[&("R.grow".to_string(), 2)],
            vec!["r".to_string(), "by".to_string()]
        );
    }

    #[test]
    fn no_functions_yields_no_param_names() {
        assert!(param_names("let x = 5\nprint(x)").is_empty());
    }
}

#[cfg(test)]
mod hoisting_tests {
    use super::{hoistable_const_lets, hoistable_fn_names, shadow_read_fn_names};
    use crate::rewrite::parse_ast;
    use std::collections::HashSet;

    fn shadow_reads(src: &str) -> Vec<String> {
        let (_, stmts) = parse_ast(src).expect("parse");
        let mut v: Vec<String> = shadow_read_fn_names(&stmts).into_iter().collect();
        v.sort();
        v
    }

    /// `hoistable_fn_names` with the rule `prescan_emit` uses: a name is
    /// protected only when it is already in scope *and* read above its own
    /// declaration. `in_scope` lists the names a host prelude or builtin set
    /// would have bound before the file starts.
    fn hoistable(src: &str, in_scope: &[&str]) -> Vec<String> {
        let (_, stmts) = parse_ast(src).expect("parse");
        let scope: HashSet<&str> = in_scope.iter().copied().collect();
        let reads = shadow_read_fn_names(&stmts);
        let mut v: Vec<String> = hoistable_fn_names(&stmts, &hoistable_const_lets(&stmts), |n| {
            reads.contains(n) && scope.contains(n)
        })
        .into_iter()
        .collect();
        v.sort();
        v
    }

    #[test]
    fn a_bare_read_above_the_declaration_is_a_shadow_read() {
        assert_eq!(
            shadow_reads(
                "let old = spinner
fn spinner(n)
  n
end"
            ),
            vec!["spinner"]
        );
    }

    #[test]
    fn a_call_above_the_declaration_is_not() {
        // `spinner(1)` wants the function, it does not capture the old
        // meaning — so it must not hold the declaration back.
        assert_eq!(
            shadow_reads(
                "print(spinner(1))
fn spinner(n)
  n
end"
            ),
            Vec::<String>::new()
        );
        // ...but a bare mention in an argument still counts.
        assert_eq!(
            shadow_reads(
                "print(apply(spinner))
fn spinner(n)
  n
end"
            ),
            vec!["spinner"]
        );
    }

    #[test]
    fn a_read_from_a_deferred_body_is_not() {
        // The library-module regression: `go` runs after the whole file has,
        // so its `spinner` must be the module's own, not a prelude's.
        assert_eq!(
            shadow_reads(
                "fn go()
  spinner(1)
end
fn spinner(n)
  n
end"
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            shadow_reads(
                "let f = fn() spinner end
fn spinner(n)
  n
end"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_read_below_the_declaration_is_not() {
        assert_eq!(
            shadow_reads(
                "fn spinner(n)
  n
end
let also = spinner"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_colliding_library_fn_is_hoisted_when_nothing_reads_the_old_meaning() {
        // The regression from applying host implicit imports to every module:
        // `spinner` collides with a prelude export, but no statement in this
        // file reads the prelude's meaning, so both functions hoist and `go`
        // binds to this file's `spinner`.
        let src = "pub fn go()
  spinner(1)
end
fn spinner(n)
  n
end";
        assert_eq!(hoistable(src, &["spinner"]), vec!["go", "spinner"]);
    }

    #[test]
    fn the_shadow_read_idiom_still_blocks_hoisting() {
        // `let _native = spinner` above `fn spinner` is the prelude idiom;
        // blocking is transitive, so `widget` is held back with it.
        let src = "let _native = spinner
fn spinner(r)
  _native(r.a)
end
fn widget()
  spinner({a: 1})
end";
        assert_eq!(hoistable(src, &["spinner"]), Vec::<String>::new());
    }

    fn const_lets(src: &str) -> Vec<String> {
        let (_, stmts) = parse_ast(src).expect("parse");
        let mut v: Vec<String> = hoistable_const_lets(&stmts).into_iter().collect();
        v.sort();
        v
    }

    #[test]
    fn literal_and_derived_lets_are_constants() {
        assert_eq!(
            const_lets(
                "let W = 140
let HALF = W / 2
let NEG = -W
let BG = {r: 1, g: 2, b: 3}
let XS = [1, 2.5, \"a\", nil, true]
let S = \"a\" ++ \"b\""
            ),
            vec!["BG", "HALF", "NEG", "S", "W", "XS"]
        );
    }

    #[test]
    fn computed_rebound_or_early_read_lets_are_not() {
        // A call is not constant; nor is anything built from it.
        assert_eq!(
            const_lets("let a = len([1])\nlet b = a + 1"),
            Vec::<String>::new()
        );
        // Division by a non-literal could fail at run time.
        assert_eq!(const_lets("let a = 1\nlet b = 10 / a"), vec!["a"]);
        // `var`, rebinds, field writes and duplicate declarations.
        assert_eq!(const_lets("var a = 1"), Vec::<String>::new());
        assert_eq!(const_lets("let a = 1\na = 2"), Vec::<String>::new());
        assert_eq!(const_lets("let r = {x: 1}\nr.x = 2"), Vec::<String>::new());
        assert_eq!(const_lets("let a = 1\nlet a = 2"), Vec::<String>::new());
        // A statement above reads the name's earlier meaning.
        assert_eq!(const_lets("print(a)\nlet a = 1"), Vec::<String>::new());
        // A let reading a later one: `b` is not constant, and `a` is read
        // above its declaration so it stays put too.
        assert_eq!(const_lets("let b = a\nlet a = 1"), Vec::<String>::new());
    }

    #[test]
    fn a_fn_reading_only_constant_lets_hoists() {
        let src = "let W = 140
let n = len([1])
fn uses_const() W * 2 end
fn uses_computed() n end
fn calls_computed() uses_computed() end";
        assert_eq!(hoistable(src, &[]), vec!["uses_const"]);
    }

    #[test]
    fn a_shadow_read_of_a_name_that_is_not_in_scope_blocks_nothing() {
        // Nothing to preserve: the read is of this file's own function.
        let src = "let alias = helper
fn helper()
  1
end";
        assert_eq!(hoistable(src, &[]), vec!["helper"]);
    }
}
