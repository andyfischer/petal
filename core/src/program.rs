//! Program - A block of code represented as a collection of terms and blocks.
//!
//! See docs/internals/Architecture.md for the surrounding compiler design.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::ast::Pattern;
use crate::constant_table::{ConstantId, ConstantTable, ConstantValue};
use crate::ir_serialize::{deserialize_termid_map, serialize_termid_map};
use crate::source_map::SourceMap;

// ---------------------------------------------------------------------------
// ID types
// ---------------------------------------------------------------------------

/// Unique identifier for a program within an Env.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProgramId(pub u32);

/// Unique identifier for a term within a Program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TermId(pub u32);

/// Unique identifier for a block within a Program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BlockId(pub u32);

/// Global term identifier - unique within an Env.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GlobalTermId {
    pub program: ProgramId,
    pub term: TermId,
}

/// Register index within a Frame's register file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegisterIndex(pub u16);

/// Unique key for persistent state values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StateKey(pub u64);

/// Identifier for a function definition within a Program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FunctionId(pub u32);

crate::heap::generational_id! {
    /// Identifier for a runtime closure instance: a generational id into the
    /// context's [`ClosureTable`](crate::closure_table::ClosureTable).
    pub struct ClosureId;
}

crate::heap::generational_id! {
    /// Identifier for a runtime overload set (multi-arity function dispatch):
    /// a generational id into the context's
    /// [`ClosureTable`](crate::closure_table::ClosureTable).
    pub struct OverloadSetId;
}

/// Entry in a map-with-spread allocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MapSpreadEntry {
    /// Spread all fields from the input at the given index
    Spread(usize),
    /// Set a named field from the input at the given index
    Named(ConstantId, usize),
}

// ---------------------------------------------------------------------------
// TermOp
// ---------------------------------------------------------------------------

/// The operation a term performs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TermOp {
    // --- Core ---
    /// Load a constant from the constant table
    Constant(ConstantId),
    /// A parse error - message stored as a constant
    Error(ConstantId),

    // Arithmetic
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Neg,

    // Comparison
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,

    // Logical
    Not,
    /// Short-circuit AND: inputs=[left], child_blocks=[rhs_block]
    And,
    /// Short-circuit OR: inputs=[left], child_blocks=[rhs_block]
    Or,
    /// Short-circuit coalesce `??`: inputs=[left], child_blocks=[rhs_block].
    /// Yields the RHS when the left is absent (`Nil` or `Pending`), else the left.
    Coalesce,

    // String
    Concat,

    // Binding & identity
    /// Variable reference / identity copy: inputs=[source_term]
    Copy,
    /// Pure-dataflow join point for values rebound inside a child block
    /// (conditional branches, loop bodies). Sits in the parent block *before*
    /// its associated control-flow term (`Branch`, `Match`, `ForLoop`,
    /// `WhileLoop`). On exec it initializes its register from `inputs[0]` —
    /// the pre-control-flow value of the name being joined. Child frames
    /// that rebind the name overwrite the phi's register on pop via
    /// `Block.phi_outs`; branches that don't rebind leave the init value in
    /// place. For loops, each iteration's pop updates the register, and
    /// subsequent iterations read the updated value.
    Phi,

    // Control flow
    /// if/else: inputs=[cond], child_blocks=[then_block, else_block]
    Branch,
    /// for-in loop: inputs=[iterable], child_blocks=[body_block]
    ForLoop,
    /// Numeric for-loop over an integer range (`for i in range(a, b)`):
    /// inputs=[start, end] (both Int-producing terms), child_blocks=[body_block].
    /// Iterates the half-open range [start, end) with no list allocation.
    /// For single-arg `range(n)` the compiler supplies a constant 0 as start.
    NumericForLoop,
    /// while loop: child_blocks=[cond_block, body_block]
    WhileLoop,
    /// `for x in xs key k`: inputs=[key]. Always the first non-phi work of a
    /// `ForLoop`/`NumericForLoop` body block, after the key expression's own
    /// terms. Replaces the loop's positional `Index` path part with
    /// `Key(hash(k))` for the rest of the iteration, so the body's `state`
    /// follows the item rather than its position. Yields nil.
    LoopKey,
    Break,
    Continue,
    /// Return from function: inputs=[value] or empty for bare return
    Return,

    // Functions
    /// Create a closure: inputs=[captured values]
    MakeClosure(FunctionId),
    /// Create an overload set from multiple closures: inputs=[closure0, closure1, ...]
    /// Each closure handles a different arity.
    MakeOverloadSet,
    /// Dynamic call: inputs=[callable, arg0, arg1, ...]
    Call,
    /// Method call: inputs=[object, arg0, arg1, ...], method name as constant.
    /// At runtime: tries record field first, then the receiver's class, then a
    /// builtin with the receiver prepended.
    ///
    /// `hint` is an optional class name for the last-resort case: the receiver
    /// carries a class label naming nothing in *this* program (or carries none
    /// at all), while the declaration of the slot it came from named a class.
    /// That is what a live edit looks like from the inside — the value predates
    /// the code — and the hint is how the call reaches the method anyway. It is
    /// consulted only after the label has failed, so it never overrides the
    /// receiver's own class. See `crate::typecheck::MethodDispatch`.
    MethodCall {
        name: ConstantId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<ConstantId>,
    },
    /// Static builtin call: inputs=[arg0, arg1, ...], builtin name as constant.
    /// Emitted when a bare, unshadowed builtin (e.g. `print`) is called directly,
    /// replacing the dynamic `Call` through a phantom `Copy` of the builtin.
    BuiltinCall(ConstantId),

    // State
    /// Initialize state if not yet set: inputs=[init_value], state_key set
    StateInit,
    /// Read persistent state: state_key set
    StateRead,
    /// Write persistent state: inputs=[value], state_key set
    StateWrite,

    // Cells (`var` bindings)
    /// Allocate a cell holding the initial value: inputs=[init].
    /// The term's *value* is the cell itself — the one place a `Value::Cell`
    /// is produced. Emitted for `var x = init`; a `state var` wraps this in the
    /// `StateInit` init block so the cell is created once and then persists.
    CellNew,
    /// Dereference a cell: inputs=[cell]. Every source-level read of a `var`
    /// name compiles to this, which is what keeps the containment invariant
    /// (§6d) — no other op forwards a cell into the value domain.
    CellRead,
    /// Write through a cell: inputs=[cell, value]. Emitted for `set x = ...`.
    /// Yields the written value so the op has something to put in its register;
    /// nothing reads it.
    CellWrite,

    // Data structures
    /// Allocate a list: inputs=[elem0, elem1, ...]
    AllocList,
    /// Allocate a map/record: inputs=[val0, val1, ...], field names stored here.
    /// `class` names the class this record instantiates (a `class` declaration's
    /// generated constructor sets it); `None` for an ordinary record literal.
    /// See `crate::classes`.
    AllocMap {
        fields: Vec<ConstantId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class: Option<ConstantId>,
    },
    /// Allocate a map with spread: entries describe the order of spreads and named fields.
    /// inputs = [spread_source_0, ..., named_value_0, ...]
    /// Each entry is either Spread (index into inputs for the spread source map)
    /// or Named (field name constant + index into inputs for the value).
    AllocMapSpread {
        entries: Vec<MapSpreadEntry>,
    },
    /// Read a field: inputs=[object], field name as constant
    GetField(ConstantId),
    /// Tolerant field read: like [`TermOp::GetField`], but a record/class that
    /// lacks the field — or a Nil object — yields Nil instead of erroring. Only
    /// emitted where the program explicitly asked for absence-tolerance (the
    /// left side of `??`); a wrong-typed object is still a hard error.
    GetFieldOpt(ConstantId),
    /// Write a field: inputs=[object, value]
    SetField(ConstantId),
    /// Read by index: inputs=[object, index]
    GetIndex,
    /// Tolerant index read: the [`TermOp::GetIndex`] counterpart of
    /// [`TermOp::GetFieldOpt`] — a missing record key or a Nil object yields
    /// Nil. A list index out of bounds still errors.
    GetIndexOpt,
    /// Write by index: inputs=[object, index, value]
    SetIndex,

    // Elements (JSX-like)
    /// Allocate an element: inputs=[prop_val0, ..., child0, ...]
    /// prop_keys.len() determines where prop values end and children begin
    AllocElement {
        tag: ConstantId,
        prop_keys: Vec<ConstantId>,
    },

    // Enums
    /// Construct an enum variant: inputs=[field values], variant name as constant
    MakeEnumVariant(ConstantId),

    // Pattern matching
    /// Match expression: inputs=[subject], child_blocks=[arm body blocks]
    /// Arm metadata stored in Program.match_arms
    Match,
}

impl TermOp {
    /// The constant-table ids this op references into `Program.constants`.
    /// Single source of truth for the (previously duplicated) enumeration of
    /// which variants carry constants — used by IR validation to range-check
    /// them.
    pub fn constant_ids(&self) -> Vec<ConstantId> {
        match self {
            TermOp::Constant(c)
            | TermOp::Error(c)
            | TermOp::GetField(c)
            | TermOp::GetFieldOpt(c)
            | TermOp::SetField(c)
            | TermOp::BuiltinCall(c)
            | TermOp::MakeEnumVariant(c) => vec![*c],
            TermOp::MethodCall { name, hint } => {
                let mut v = vec![*name];
                v.extend(hint.iter().copied());
                v
            }
            TermOp::AllocMap { fields, class } => {
                let mut v = fields.clone();
                v.extend(class.iter().copied());
                v
            }
            TermOp::AllocElement { tag, prop_keys } => {
                let mut v = vec![*tag];
                v.extend(prop_keys.iter().copied());
                v
            }
            TermOp::AllocMapSpread { entries } => entries
                .iter()
                .filter_map(|e| match e {
                    MapSpreadEntry::Named(c, _) => Some(*c),
                    MapSpreadEntry::Spread(_) => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Where a call op's arguments start in `Term.inputs`: after the callee
    /// (`Call`) or the receiver (`MethodCall`), at 0 for a `BuiltinCall`.
    /// `None` for everything that is not a call. The single definition of the
    /// slice [`Term::arg_names`] is parallel to.
    pub fn arg_offset(&self) -> Option<usize> {
        match self {
            TermOp::Call | TermOp::MethodCall { .. } => Some(1),
            TermOp::BuiltinCall(_) => Some(0),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Term
// ---------------------------------------------------------------------------

/// `skip_serializing_if` helper for SmallVec fields (the derive needs a
/// callable path, and inherent `is_empty` doesn't name the generic).
fn smallvec_empty<A: smallvec::Array>(v: &SmallVec<A>) -> bool {
    v.is_empty()
}

/// Sentinel a deserialized term's `register` defaults to when the wire form
/// omits it (schema v0.2 makes registers optional). A real register can never
/// be `u16::MAX`: `register_count` is a `u16`, so an assignment reaching
/// 65535 registers would already overflow the frame. The IR loader recomputes
/// every register when it sees this value — see
/// `Program::recompute_registers` in `ir_validate.rs`.
pub const REGISTER_UNSET: RegisterIndex = RegisterIndex(u16::MAX);

fn register_unset() -> RegisterIndex {
    REGISTER_UNSET
}

/// `skip_serializing_if` helper for count fields whose default is 0.
fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// A single expression/node in the program graph.
#[derive(Serialize, Deserialize)]
pub struct Term {
    pub id: TermId,
    pub op: TermOp,
    /// Input terms (dataflow edges)
    #[serde(default, skip_serializing_if = "smallvec_empty")]
    pub inputs: SmallVec<[TermId; 4]>,
    /// The block this term belongs to
    pub block_id: BlockId,
    /// The next term of this block in a legacy (schema v0) document's
    /// linked list, read only by the IR loader to rebuild [`Block::terms`]
    /// (`Program::relink_block_terms`), which then clears it. Execution order
    /// is `Block::terms`; nothing else reads or maintains this.
    #[serde(default, rename = "block_next", skip_serializing)]
    pub(crate) legacy_block_next: Option<TermId>,
    /// Optional name for binding terms (variable declarations)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Register assignment for evaluation. Optional on the wire: when any
    /// term omits it, the loader recomputes the whole assignment (see
    /// [`REGISTER_UNSET`]). `show ir --json` always emits it.
    #[serde(default = "register_unset")]
    pub register: RegisterIndex,
    /// For state terms: unique identifier for state reconciliation
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_key: Option<StateKey>,
    /// Child blocks for control flow terms (Branch, ForLoop, WhileLoop, Match, And, Or)
    #[serde(default, skip_serializing_if = "smallvec_empty")]
    pub child_blocks: SmallVec<[BlockId; 2]>,
    /// For a `StateWrite`/`StateRead`: how many innermost loop `Index` parts to
    /// drop from the live frame path so the access lands on the slot its
    /// **declaration** owns — the number of loop bodies between the declaration
    /// and this access, which are always in the same function (assigning to a
    /// captured binding is rejected). Zero for a same-depth access, and always
    /// zero on a `StateInit`, which *is* the declaration. This is what keeps the
    /// top-level accumulator idiom (`state xs = []` plus `xs = append(xs, i)`
    /// inside a `for`) writing to the one persisted slot.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub path_pop: u32,
    /// For a call term (`Call`/`MethodCall`/`BuiltinCall`): the stable
    /// **callsite id** — a hash of the canonical callee text plus its ordinal
    /// among identically-spelled callees in the enclosing function, qualified
    /// by module and enclosing-function chain. Pushed onto the callee frame's
    /// path as [`crate::stack::PathPart::Call`], which is what gives each
    /// callsite of a function its own `state` slots. Name/structure-derived so
    /// it survives a hot reload; see
    /// `Compiler::call_site_for` and docs/internals/state-call-paths.md §3.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_site: Option<u64>,
    /// For a call term (`Call`/`MethodCall`/`BuiltinCall`): the written name of
    /// each argument of `f(x, limit: 10)`, interned into the constant table.
    ///
    /// Parallel to the op's **argument slice** — `inputs[1..]` for `Call` and
    /// `MethodCall` (the callee/receiver is never named), all of `inputs` for
    /// `BuiltinCall` — the same slices `backend::bytecode::lower` cuts. Empty
    /// means every argument is positional, the overwhelmingly common case;
    /// when non-empty it has exactly the length of that slice.
    #[serde(default, skip_serializing_if = "smallvec_empty")]
    pub arg_names: SmallVec<[Option<ConstantId>; 4]>,
    /// For a loop control term (`ForLoop`/`NumericForLoop`/`WhileLoop`): collect
    /// each iteration's body result into a list and yield it as the term's
    /// value. Set only when the loop is used in value position (`x = for …`);
    /// a bare statement loop leaves this false so it allocates nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collect: bool,
    /// The binding this term defines is a setting (`let X = tunable(…)`) —
    /// a tuning knob — or the term is a literal in a setting's data. Direct manipulation defaults to editing config bindings and
    /// pinning the rest (see `direct_manipulation::propose_edits`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_config: bool,
    /// The binding this term defines was declared `const`: its value must be
    /// static, which [`crate::static_classify`] decides and every compile an
    /// `Env` does reports when it is not (`Env::check_consts`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_const: bool,
    /// On a `StateInit`: the declaration is a `memo(key)`, not a `state`.
    /// The slot is keyed by the key value alone ([`crate::stack::PathPart::Memo`]),
    /// and it is a cache rather than state: [`Program::state_terms`] leaves it
    /// out, so state dumps, `--state-storage` and a reload never carry it
    /// (docs/standard-docs/language-guide/memo.md).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_memo: bool,
}

impl Term {
    /// Is this term a binding phantom — an unexecuted `Copy` that only names a
    /// register (builtin bindings, params, captures, self-refs, match-pattern
    /// variables)? Structural check only; "not listed in any block's `terms`
    /// array" is enforced separately by `ir_validate`.
    pub fn is_binding_phantom(&self) -> bool {
        matches!(self.op, TermOp::Copy) && self.inputs.is_empty() && self.name.is_some()
    }

    /// A term carrying no optional metadata: `state_key`, `child_blocks`,
    /// `path_pop`, `call_site`, `arg_names`, `collect`, `is_config`, `is_const` and `is_memo` all at their
    /// serialization defaults, and the block links unset. The single place
    /// those defaults are written down, so adding a `Term` field does not mean
    /// hunting down every construction site.
    pub fn new(
        id: TermId,
        op: TermOp,
        inputs: SmallVec<[TermId; 4]>,
        block_id: BlockId,
        name: Option<String>,
        register: RegisterIndex,
    ) -> Term {
        Term {
            id,
            op,
            inputs,
            block_id,
            legacy_block_next: None,
            name,
            register,
            state_key: None,
            child_blocks: SmallVec::new(),
            path_pop: 0,
            call_site: None,
            arg_names: SmallVec::new(),
            collect: false,
            is_config: false,
            is_const: false,
            is_memo: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Block
// ---------------------------------------------------------------------------

/// A control flow block within a Program.
#[derive(Serialize, Deserialize)]
pub struct Block {
    pub id: BlockId,
    /// The term that creates this block's scope. None for the root block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_term_id: Option<TermId>,
    /// The first term of a legacy (schema v0) document's linked list. Loader
    /// input only, cleared on load; see `Term::legacy_block_next`.
    #[serde(default, rename = "entry", skip_serializing)]
    pub(crate) legacy_entry: Option<TermId>,
    /// The block's terms in execution order: the in-memory form and, since
    /// schema v0.2, the wire form (replacing the legacy
    /// `entry`/`block_next`/`block_prev` linked list).
    /// `Compiler::emit_term` is the single append site. Binding phantoms
    /// (params, captures, self-refs, builtins) are deliberately *not* listed —
    /// they don't execute.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<TermId>,
    /// Parameter names for function body blocks and for-loop bodies
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_names: Vec<String>,
    /// Total registers needed for this block's frame. Optional on the wire
    /// (recomputed when registers are omitted; filled from the max register
    /// when absent).
    #[serde(default)]
    pub register_count: u16,
    /// Phi carry-outs: when this block's frame pops, copy each `src_term`'s
    /// register value to the parent frame at each `dest_term`'s register.
    /// Emitted when a conditional branch rebinds a name that was bound in
    /// an outer scope — see the phi-join discussion in `docs/internals/Architecture.md`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phi_outs: Vec<PhiOut>,
}

/// One phi-slot copy: read `src_term`'s value and write to `dest_term`'s
/// register in the parent frame when a child frame pops.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhiOut {
    pub src_term: TermId,
    pub dest_term: TermId,
}

// ---------------------------------------------------------------------------
// FunctionDef
// ---------------------------------------------------------------------------

/// Compile-time function metadata.
#[derive(Serialize, Deserialize)]
pub struct FunctionDef {
    pub id: FunctionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
    /// How many of `params` — always the trailing ones — have a default value
    /// and may be left out of a call. Each owns a hidden *was-it-passed* flag:
    /// the body block's parameter registers continue past `params` with one
    /// flag per optional parameter, in order (they are the tail of the body
    /// block's `param_names`, spelled `name#given`), and the body opens by
    /// testing each flag to decide whether to evaluate the default.
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub optional_params: u16,
    pub body_block: BlockId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capture_names: Vec<String>,
    /// Which body registers get capture values (indexed same as captures).
    /// Optional on the wire when registers are omitted: the loader re-derives
    /// each entry from the body block's binding phantom of the same name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capture_registers: Vec<RegisterIndex>,
    /// Which body register gets the self-reference for recursion. Re-derived
    /// (from a body-block phantom named after the function) when registers
    /// are omitted on the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_ref_register: Option<RegisterIndex>,
    #[serde(default)]
    pub register_count: u16,
    /// Where the function is written: the whole `fn ... end` of a declaration
    /// or of a lambda. `None` for a synthesized function (a class or enum
    /// constructor) and for a program loaded from IR. Not part of the wire
    /// format: it is what `fn_info` / `fn_ast` use to find the function's AST
    /// in the program's source (see [`crate::fn_introspect`]).
    #[serde(skip)]
    pub span: Option<crate::source_map::SourceSpan>,
}

fn is_zero_u16(n: &u16) -> bool {
    *n == 0
}

impl FunctionDef {
    /// The capture slot whose register inside the body is `reg`, if any.
    pub fn capture_slot(&self, reg: RegisterIndex) -> Option<usize> {
        self.capture_registers.iter().position(|r| *r == reg)
    }

    /// How many leading parameters every call must supply.
    pub fn required_params(&self) -> usize {
        self.params.len().saturating_sub(self.optional_params as usize)
    }

    /// How many values a frame for this function is seeded with: one per
    /// parameter, then one was-it-passed flag per optional parameter.
    pub fn bound_arg_count(&self) -> usize {
        self.params.len() + self.optional_params as usize
    }
}

/// Strip the internal `#arity` overload suffix from a function's internal name
/// (e.g. `"foo#2"` → `"foo"`), returning the base source name. Function names
/// carry at most one `#` (source identifiers can't contain it), so splitting on
/// the last one recovers the original source name.
pub fn base_fn_name(name: &str) -> &str {
    match name.rfind('#') {
        Some(pos) => &name[..pos],
        None => name,
    }
}

// ---------------------------------------------------------------------------
// OverloadSet
// ---------------------------------------------------------------------------

/// A set of function closures dispatched by argument count.
/// Created at runtime by MakeOverloadSet terms.
#[derive(Debug, Clone)]
pub struct OverloadEntry {
    pub arity: usize,
    pub closure_id: ClosureId,
}

// ---------------------------------------------------------------------------
// MatchArmMeta
// ---------------------------------------------------------------------------

/// Metadata for a compiled match arm.
#[derive(Serialize, Deserialize)]
pub struct MatchArmMeta {
    pub pattern: Pattern,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard_block: Option<BlockId>,
    pub body_block: BlockId,
}

// ---------------------------------------------------------------------------
// Program
// ---------------------------------------------------------------------------

/// The IR JSON schema version this build reads and writes. The loader also
/// accepts documents with no `schema` field at all (pre-v0.2 "schema v0"
/// shapes — see docs/internals/ir-as-target.md).
pub const IR_SCHEMA_VERSION: &str = "0.2";

fn default_schema() -> String {
    IR_SCHEMA_VERSION.to_string()
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One `test "title" do … end` block of a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestDecl {
    /// The title as written.
    pub name: String,
    /// The module the block is written in (`sim`, `bloom/menu`), or `None`
    /// for the entry file.
    pub module: Option<String>,
    /// The file's display name, as diagnostics spell it (`sim.ptl`,
    /// `<entry>` for an entry with no path).
    pub file: String,
    /// The file's path on disk, when it has one.
    pub path: Option<std::path::PathBuf>,
    /// 1-based line of the `test` keyword.
    pub line: u32,
    /// The top-level function the block compiles to, as the stack's function
    /// table names it (`__test_0`, `sim::__test_2`).
    pub function: String,
}

/// A top-level `fn` of the entry file whose name an explicitly imported
/// module also exports as a function, where the two were joined into one
/// overload set by arity instead of the file's declaration shadowing the
/// import (`Compiler::merge_overload_binding`). A call with one of
/// `imported_arities` arguments dispatches to the module's function.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportOverloadMerge {
    /// The function's name, as declared.
    pub name: String,
    /// The declaration (the first variant's, for an overloaded name).
    pub span: crate::source_map::SourceSpan,
    /// The module the file imports the colliding function through, as the
    /// import names it (`ui`).
    pub module: String,
    /// What the file writes to reach that module (`ui`, or an `as` alias).
    pub qualifier: String,
    /// The argument counts that still go to the module's function.
    pub imported_arities: Vec<usize>,
}

/// A compiled program ready for execution.
#[derive(Serialize, Deserialize)]
pub struct Program {
    /// Wire-format version tag (see [`IR_SCHEMA_VERSION`]). Serialized on
    /// every dump; a document without one deserializes to the current version
    /// and `Program::validate` rejects any other value.
    #[serde(default = "default_schema")]
    pub schema: String,
    pub id: ProgramId,
    /// Original source text. Optional for imported IR (see docs/internals/ir-as-target.md).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,

    // IR data
    pub terms: Vec<Term>,
    pub blocks: Vec<Block>,
    pub root_block: BlockId,
    pub constants: ConstantTable,
    /// Source spans. Optional for imported IR.
    #[serde(default, skip_serializing_if = "SourceMap::is_empty")]
    pub source_map: SourceMap,
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_errors: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<FunctionDef>,
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        serialize_with = "serialize_termid_map",
        deserialize_with = "deserialize_termid_map"
    )]
    pub match_arms: HashMap<TermId, Vec<MatchArmMeta>>,
    /// Index from block to all terms in that block (including phantoms).
    /// Built once at compile time to avoid O(N) scans over all terms.
    #[serde(skip)]
    pub block_terms: HashMap<BlockId, Vec<TermId>>,
    /// Non-fatal compile-time diagnostics (type-checker warnings). A compile-time
    /// artifact, NOT part of the portable IR — skipped in (de)serialization.
    #[serde(skip)]
    pub warnings: Vec<crate::diagnostic::Diagnostic>,
    /// The pairs of source positions whose layout a compile-time check
    /// compared (see [`crate::diagnostic::LayoutDep`]). Like `warnings`, a
    /// compile-time artifact and not part of the portable IR.
    #[serde(skip)]
    pub layout_deps: Vec<crate::diagnostic::LayoutDep>,
    /// The entry file's top-level `fn` declarations that joined an overload
    /// set an imported module offers under the same name, rather than
    /// replacing it (read by the `import-overload-merge` lint). Compile-time
    /// only, like `warnings`.
    #[serde(skip)]
    pub import_overload_merges: Vec<ImportOverloadMerge>,
    /// Every class name this program declares, built-ins included.
    ///
    /// The class *table* is compile-time only, but the VM needs one question
    /// answered at runtime: is the label on this value a class that still
    /// exists here? A value can outlive the program that built it — that is
    /// what `transfer_state` is for — so a label alone does not prove its class
    /// is real. This is what tells a live instance apart from a leftover one,
    /// and it gates the `hint` on [`TermOp::MethodCall`].
    ///
    /// A `BTreeSet` rather than a `HashSet`: this is part of the serialized IR,
    /// and the lint round-trip asserts that formatting a file leaves its IR
    /// byte-identical — which a hash set's iteration order would break at
    /// random.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub class_names: std::collections::BTreeSet<String>,
    /// The enums this program declares, by name. A variant value carries only
    /// its tag (`"Kind.park"`) and its payload, so this is where a field read
    /// finds the payload's field names (`op.place`), and where `Kind.from`
    /// finds the variants. A `BTreeMap` for the same reason `class_names` is a
    /// `BTreeSet`: it is part of the serialized IR.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub enums: std::collections::BTreeMap<String, EnumDef>,
    /// What `fn_info` / `fn_ast` have worked out about this program's
    /// functions so far (parsed source, per-function metadata). Filled on
    /// demand, never serialized, and dropped whenever the source text changes
    /// in place. See [`crate::fn_introspect`].
    #[serde(skip)]
    pub introspect: crate::fn_introspect::Cache,
    /// Every host native a module of this program declares with `native fn`
    /// and its code refers to (the bundled `core` package's excepted): what
    /// an `Env` must have registered before the program can run in it. Checked when the program
    /// is loaded ([`crate::env::Env`], "linking"); a check-only compile reads
    /// it to know which names are declared. Not part of the serialized IR —
    /// an imported program is linked by name when a call runs, as before.
    #[serde(skip)]
    pub native_links: Vec<crate::native_decl::NativeLink>,
    /// The host natives a method call in this program may fall back to
    /// (`x.name(…)` meaning `name(x, …)`): the ones a `native fn` declares
    /// under their own name where some method call of that name is written.
    /// Keyed by name, with the files whose method calls may reach it: the
    /// declaration must be in scope in the *calling* file, as for a bare
    /// call. The `core` builtins need no entry. `None` for a program loaded
    /// from serialized IR, which is linked by name when a call runs.
    #[serde(skip)]
    pub method_natives:
        Option<std::collections::HashMap<String, Vec<crate::source_map::FileId>>>,
    /// The host interfaces this program's packages require: the `[requires]`
    /// of every package a loaded file belongs to (the entry's project
    /// included), sorted by interface then package. Checked against what the
    /// host [provides](crate::env::Env::provides) when the program is loaded
    /// to run; `petal lint` reports it. Not serialized.
    #[serde(skip)]
    pub requires: Vec<crate::package::RequiredInterface>,
    /// How the program's modules name each other: every module's exports and
    /// the entry file's imports as they resolved. For tools (the language
    /// server, `petal migrate`); never serialized, and empty for a
    /// program loaded from IR.
    #[serde(skip)]
    pub imports: ImportTable,
    /// The program's test blocks (`test "title" do … end`), entry file and
    /// modules alike, in the order their files were loaded and then source
    /// order. A compile-time table for test runners
    /// ([`crate::env::Env::tests`]); not part of the serialized IR, and empty
    /// for a program loaded from it.
    #[serde(skip)]
    pub tests: Vec<TestDecl>,
    /// The entry file's display name, as diagnostics spell it (`game.ptl`;
    /// `<entry>` for an entry with no path). Empty for a program loaded from
    /// IR.
    #[serde(skip)]
    pub entry_name: String,
    /// The static classification the compile computed for the `const`
    /// check, kept for the lowering that follows it so the classifier runs
    /// once ([`crate::static_classify::KeptAnalysis`]). `None` for a
    /// program with no `const`: the lowering classifies it itself.
    #[serde(skip)]
    pub static_analysis: Option<crate::static_classify::KeptAnalysis>,
}

/// See [`Program::imports`].
#[derive(Debug, Clone, Default)]
pub struct ImportTable {
    /// Canonical module name → the names it exports, sorted.
    pub exports: HashMap<String, Vec<String>>,
    /// Canonical module name → its index in the program's file table.
    pub files: HashMap<String, u16>,
    /// The entry file's imports, lowest precedence first.
    pub entry: Vec<EntryImport>,
}

/// One import of the entry file, resolved.
#[derive(Debug, Clone)]
pub struct EntryImport {
    /// The module's canonical name.
    pub module: String,
    /// The qualifier it is reachable through (`m.name`), when it has one.
    pub qualifier: Option<String>,
    /// `Some` for a selective import: the names it binds.
    pub names: Option<Vec<String>>,
    /// An import the file did not write (the core prelude, a host's).
    pub implicit: bool,
}

/// The builtin a variant's constant data is published through:
/// The members every enum has besides its variants (`Kind.all`,
/// `Kind.from(name)`), which a variant may not be named.
pub const ENUM_MEMBERS: [&str; 2] = ["all", "from"];
/// The field every variant value answers with its own name (`k.name`), which
/// a payload field or a data key may not take.
pub const VARIANT_NAME_FIELD: &str = "name";

/// `__enum_data(tag, record)`, emitted once per variant that declares
/// `key: expr` data. Intercepted by the VM, which keeps the record in the
/// running stack's table ([`crate::stack::Stack::enums`]) where a field
/// read on a variant value finds it.
pub const ENUM_DATA_BUILTIN: &str = "__enum_data";

/// The builtin behind `Enum.from(name)`: `__enum_from(enum name, name)` yields
/// the payload-free variant of that name, or nil. Intercepted by the VM, which
/// answers from [`Program::enums`].
pub const ENUM_FROM_BUILTIN: &str = "__enum_from";

/// The builtin behind `Enum.all`: `__enum_all(enum name)` yields the list of
/// the enum's payload-free variants, in declaration order. Intercepted by the
/// VM, which builds the list once per stack and hands the same one out after
/// ([`crate::enum_table::EnumTable::all`]) — so it is deliberately *not* a
/// builtin that returns a fresh container.
pub const ENUM_ALL_BUILTIN: &str = "__enum_all";

/// The tag a variant value carries: `"Kind.park"` for an enum the entry file
/// declares, `"./level::Kind.park"` for one another module declares.
/// `enum_name` is the enum's identity, which is unique in a compilation, so
/// the tag names one variant of one enum.
pub fn enum_variant_tag(enum_name: &str, variant: &str) -> String {
    format!("{enum_name}.{variant}")
}

/// A class or enum identity, or a variant tag, without its module part:
/// `./level::Kind` → `Kind`, `./level::Kind.park` → `Kind.park`. What
/// `print`, `str` and `type()` show. `::` never appears in an identifier, so
/// the module part is everything up to the last one.
pub fn strip_module(name: &str) -> &str {
    name.rsplit_once("::").map_or(name, |(_, rest)| rest)
}

/// Split a variant value's tag into its enum's name and the variant's own.
/// A tag with no `.` is a variant a host built by hand, which belongs to no
/// declared enum.
pub fn split_enum_tag(tag: &str) -> (Option<&str>, &str) {
    match tag.rsplit_once('.') {
        Some((enum_name, variant)) => (Some(enum_name), variant),
        None => (None, tag),
    }
}

/// One declared `enum`: its variants in declaration order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumDef {
    pub variants: Vec<EnumVariantDef>,
}

impl EnumDef {
    /// The shape an `enum` declaration's variants declare.
    pub fn declared(variants: &[crate::ast::EnumVariant]) -> Self {
        EnumDef {
            variants: variants
                .iter()
                .map(|v| EnumVariantDef {
                    name: v.name.clone(),
                    fields: v.fields.clone(),
                    data: v.data.iter().map(|d| d.key.clone()).collect(),
                })
                .collect(),
        }
    }

    pub fn variant(&self, name: &str) -> Option<&EnumVariantDef> {
        self.variants.iter().find(|v| v.name == name)
    }
}

/// One variant of an [`EnumDef`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumVariantDef {
    pub name: String,
    /// Payload field names, in constructor-argument order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// Constant-data keys, in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<String>,
}

impl Program {
    /// The test block compiled as the function `function`, which may be
    /// module-qualified (`sim::__test_0`) or bare; a bare name finds the
    /// entry file's test first.
    pub fn test_of_function(&self, function: &str) -> Option<&TestDecl> {
        self.tests.iter().find(|t| t.function == function).or_else(|| {
            self.tests
                .iter()
                .find(|t| t.function.rsplit("::").next() == Some(function))
        })
    }
}

impl Program {
    /// Every block `term` runs: its child blocks and, for a `Match`, each
    /// arm's guard block (if it has one) followed by its body block. In that
    /// order, without dedup; callers sort or dedup as they need.
    pub fn blocks_run_by<'a>(&'a self, term: &'a Term) -> impl Iterator<Item = BlockId> + 'a {
        let arms = matches!(term.op, TermOp::Match)
            .then(|| self.match_arms.get(&term.id))
            .flatten()
            .into_iter()
            .flatten();
        term.child_blocks
            .iter()
            .copied()
            .chain(arms.flat_map(|arm| arm.guard_block.into_iter().chain(std::iter::once(arm.body_block))))
    }

    /// The function whose body block is `block` (not a block nested in it).
    /// A linear scan; a pass that asks per term builds a map with
    /// [`Program::function_ids_by_body`] or [`Program::function_indices_by_body`].
    pub fn function_of_body(&self, block: BlockId) -> Option<&FunctionDef> {
        self.functions.iter().find(|f| f.body_block == block)
    }

    /// Body block -> function id, for every function, collected into any map.
    pub fn function_ids_by_body<C: FromIterator<(BlockId, FunctionId)>>(&self) -> C {
        self.functions.iter().map(|f| (f.body_block, f.id)).collect()
    }

    /// Body block -> index into `functions`, collected into any map.
    pub fn function_indices_by_body<C: FromIterator<(BlockId, usize)>>(&self) -> C {
        self.functions.iter().enumerate().map(|(i, f)| (f.body_block, i)).collect()
    }

    /// The declaration behind a variant value's tag, if this program declares
    /// one. A value can outlive the program that built it (state kept across a
    /// reload), so a tag is not proof that its enum is still here.
    pub fn enum_variant(&self, tag: &str) -> Option<&EnumVariantDef> {
        let (enum_name, variant) = split_enum_tag(tag);
        self.enums.get(enum_name?)?.variant(variant)
    }

    pub fn get_term(&self, id: TermId) -> &Term {
        &self.terms[id.0 as usize]
    }

    /// Iterate the program's state-bearing terms as `(state key, optional
    /// variable name)`. The single scan behind both `Env::state_key_names`
    /// (which keeps the named keys) and cross-run state transfer (which keeps
    /// every key) — each caller applies its own filter to this.
    ///
    /// A `memo(key)` declaration is not state and is left out: nothing names,
    /// dumps or carries its entries (see [`Term::is_memo`]).
    pub fn state_terms(&self) -> impl Iterator<Item = (StateKey, Option<&String>)> {
        self.terms
            .iter()
            .filter(|t| !t.is_memo)
            .filter_map(|t| t.state_key.map(|k| (k, t.name.as_ref())))
    }

    /// Whether the slot declared under `key` holds a cell rather than a plain
    /// value: a `state var`, whose `StateInit` init block ends in a `CellNew`
    /// (see `compiler::stmt`). What a host seeding the slot from outside has
    /// to know, since every read and `set` of the variable is compiled
    /// against the cell.
    pub fn state_slot_is_cell(&self, key: StateKey) -> bool {
        let init_blocks: SmallVec<[BlockId; 2]> = self
            .terms
            .iter()
            .filter(|t| matches!(t.op, TermOp::StateInit) && t.state_key == Some(key))
            .filter_map(|t| t.child_blocks.first().copied())
            .collect();
        !init_blocks.is_empty()
            && self
                .terms
                .iter()
                .any(|t| matches!(t.op, TermOp::CellNew) && init_blocks.contains(&t.block_id))
    }

    pub fn get_block(&self, id: BlockId) -> &Block {
        &self.blocks[id.0 as usize]
    }

    /// Resolve a ConstantId that's expected to be a string. Returns None if not a string.
    pub fn get_string_constant(&self, cid: ConstantId) -> Option<&str> {
        match self.constants.get(cid) {
            ConstantValue::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Method name -> the function terms a `fn Class.name` declaration
    /// publishes under it, keyed by the same interned constant a
    /// [`TermOp::MethodCall`] carries.
    ///
    /// **Why this exists.** A user method is dispatched at runtime by name, so
    /// `base.dist2()` has no operand naming the function it calls — its inputs
    /// are the receiver and the arguments, nothing else. Every dataflow answer
    /// (`graph`, `explain`, `graph --dot`) would then
    /// omit the code that computes the value, which is the one thing a slice
    /// must never do. This recovers the edge from the registration statement
    /// the compiler emits for each declaration
    /// (`__declare_method(class, name, func)`).
    ///
    /// It is a **may**-edge, like a cell's: dispatch is by name, so a call
    /// links to every method of that name in the program, not only the one the
    /// receiver's class would pick. Over-approximating is the safe direction —
    /// a slice that is too big loses precision, one that is too small computes
    /// a different value.
    pub fn dispatch_targets(&self) -> HashMap<ConstantId, Vec<TermId>> {
        let mut out: HashMap<ConstantId, Vec<TermId>> = HashMap::new();
        for term in &self.terms {
            let TermOp::BuiltinCall(name) = term.op else {
                continue;
            };
            if self.get_string_constant(name) != Some(crate::classes::DECLARE_METHOD_BUILTIN) {
                continue;
            }
            // inputs = [class name, method name, function] (`emit_declare_method`).
            let (Some(&method_tid), Some(&func)) = (term.inputs.get(1), term.inputs.get(2)) else {
                continue;
            };
            let TermOp::Constant(method_cid) = self.get_term(method_tid).op else {
                continue;
            };
            let slot = out.entry(method_cid).or_default();
            if !slot.contains(&func) {
                slot.push(func);
            }
        }
        out
    }
}
