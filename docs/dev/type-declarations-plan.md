# Optional Static Type Declarations

Status: **shipped.** Annotations parse, a warning-only checker runs on every
compile, and the warnings surface through the CLI, the LSP and the MCP tools.
This document records the design decisions and what was built. The
user-facing description is the "Type Annotations" section of
[Petal Language Guide](../standard-docs/language-guide/index.md).

Petal stays dynamically typed at runtime. Annotations add a compile-time
*check* on top; they never change how a program executes.

---

## 1. Goals and decisions

### Goals

- Optional annotations on `let`/`var`/`state` bindings, function parameters,
  and function return types.
- A shallow, local checker that catches obvious mismatches.
- Annotated and un-annotated code coexist freely in one file.
- An un-annotated binding gets an inferred type where one is obvious,
  otherwise `any`.

### Decisions

| Question | Decision |
|---|---|
| What happens on a mismatch | A **warning**. The program still compiles and runs. This matches the optional-annotations design decision in the [README](../../README.md#language-design-decisions). |
| Inference depth | Shallow and local: literals, called function signatures, and a table of builtin result types. Anything unclear is `any`. |
| Runtime checks | None. A dynamic value flowing into a typed slot is trusted. |
| Implicit casts | None. The checker never inserts a conversion; the programmer writes `int()`, `float()` or `str()`, which the checker treats as the sanctioned way to satisfy a type. |
| Syntax | Lowercase names, `:` on bindings and parameters, `->` on a named function's return type. Type names mirror what `type()` prints at runtime. |

### Non-goals

- No parameterized types (`list<int>`), arrow types, structural records, or
  user-defined aliases. `list`, `record` and `function` are opaque. Writing
  `list<int>` gets one targeted parse error rather than a confusing
  downstream one.
- No whole-program inference.
- No enum variant field annotations. Inside a variant's parens `key: expr` is
  constant data (`park(shape: "area")`), so a payload field is a bare name
  and there is no place to write its type.

---

## 2. Syntax

```petal
let count: int = 0
let name: string = "Petal"

fn area(r: float) -> float
  3.14159 * r * r
end

fn greet(name: string)          # return type optional
  print("Hello,", name)
end

# annotated and un-annotated params mix freely
fn scale(v, factor: float) -> float
  v * factor
end

# lambda parameters can be annotated
let double = fn(n: int) -> n * 2
```

**Lambdas have no return annotation.** A lambda's `->` introduces its body,
so `fn(n: int) -> int -> n * 2` would need two arrows. Named `fn`
declarations get both.

**Type names are contextual, not reserved.** `int`, `float` and `str` are
also the cast builtins. The lexer keeps emitting identifiers; the parser
treats one as a type only after `:` or `->`. So `int(x)` keeps working and no
common words are reserved.

### Vocabulary

```
any  num  nil  bool  int  float  string (alias: str)
list  record  function  enum  vec2  f64_array  element  symbol  dual
handle  pending
<any class name>
<any enum name>
T?          (any of the above but any/nil: "a T or nil")
```

Every name except `any`, `num` and class and enum names is exactly what
`Value::type_name()` returns, so the name you see at runtime is the name you
write. `num` means "`int` or `float`", the contract most arithmetic actually
has. A class name (`Rect`, or a user class) is a type too; it resolves against
the compilation's class table. So is an enum's name (`Kind`): it is the type
of that enum's variants, where the lowercase `enum` is a variant of any enum.

### Assignability

- `any` is compatible with everything, in both directions. That is what lets
  dynamic and static code interoperate.
- `int` is assignable to `float` (mirrors runtime promotion). `float` to
  `int` is not; write `int()`.
- `int`, `float` and `dual` are assignable to `num`. `num` narrows to
  nothing without a cast. (`dual` is included because rejecting it would warn
  on working autodiff code.)
- `nil` is assignable to `T?`, and so is anything assignable to `T`. A `T?`
  is assignable wherever its `T` is, **including `T` itself**, silently:
  phase 1 of nullable types tracks no nil flow
  ([nullable-types.md](../proposals/nullable-types.md)).
- A class instance is assignable to `record`, not the reverse.
- A variant of a declared enum is assignable to `enum`, and `enum` to a
  declared enum's slot (a variant whose enum is unknown is trusted, as `any`
  is). Two declared enums never mix.
- Otherwise the types must be equal.

---

## 3. What was built

### Type representation — `core/src/types.rs`

`Type` is an enum with one variant per vocabulary entry plus
`Class(ClassId)` and `EnumOf(EnumId)`. `Type::from_name` parses the fixed
vocabulary; `Type::resolve(name, classes)` also handles class and enum names:
the `ClassTable` holds the compilation's enums beside its classes, so whatever
resolves or spells a type has both. The checker types `Kind.park` and
`Kind.custom(…)` as `EnumOf(Kind)`, and warns on a field read no variant of
the enum answers (`check_enum_field`). `is_assignable_to`
implements the rules above. `FnSignature { params, ret }` is a function's
declared signature. None of this is in the serialized IR: types are
compile-time side tables only, and codegen drops annotations to plain names.

### AST and parser

- `TypeAnn { name, resolved: Option<Type>, span }` is a written annotation.
  An unknown name is kept (not dropped) so the checker can warn on it, with a
  caret under just the type name.
- `Param { name, ty }`; `Let`/`State` carry `ty`; `FnDecl` carries `ret`.
- The parser builds both the direct AST and the CST event stream, and the CST
  projection is authoritative, so annotation syntax lives in four places:
  `parse/stmt.rs`, `cst/mod.rs` (`SyntaxKind::TypeAnnotation` / `ReturnType`),
  `cst_project/mod.rs`, and `ast.rs`. A `debug_assert_eq!` in `cst/driver.rs`
  compares the two on every parse in debug builds.
- The tree-sitter grammar (`editor-support/tree-sitter-petal`) and the vim
  syntax file model the same syntax.

### The checker — `core/src/typecheck/`

`check_module` runs from `compile_module` after the declaration pre-scan. It
keeps a scoped environment, infers bottom-up, and warns at these sites:

- unknown type name;
- a typed `let`/`var`/`state` whose initializer conflicts;
- reassignment (`=` or `set`) of an annotated binding, including from inside
  a closure;
- call arguments against declared parameter types, and argument *count*
  against every known arity (functions, constructors, methods);
- a function body's tail expression and every explicit `return` against the
  declared return type;
- a field read that the value's class does not declare;
- a **qualified call** into an imported module (`m.f(x)`, `bloom.button(r, l)`)
  against that module's declared signature. The compiler hands the checker a
  map of module namespace → exported names (`Compiler::visible_namespaces`),
  built from the same `module_aliases`/`module_exports` tables `bind_imports`
  fills, so re-exports through a facade resolve too. Three guards keep it off
  an ordinary field access: the object must be a bare name, nothing in scope
  may shadow it, and the module must actually export the name being called.
  This matters more than it looks: most callers reach a library through its
  namespace, so before it an annotation on a library was checked only at the
  rarer `import m: f` call sites;
- a discarded result of a known-pure builtin (`push(xs, x)` as a statement;
  `typecheck/unused.rs`).

Inference is deliberately conservative: a false negative is always preferred
to a false positive. Notes that follow from that:

- A `var` or `state` without an annotation reads as `any`, because a `set`
  can retype the cell from anywhere and this pass cannot see it. An annotated
  cell types every read and checks every write.
- Match-arm variables, loop variables and lambda parameters bind as `any`.
- Builtin result types come from the builtins' `native fn` declarations
  (`core/packages/core/src/`), plus the argument-dependent rules in
  `typecheck/builtin_types.rs` — but only certainties: `len` is `int`;
  `abs`/`min`/`clamp`/`round` preserve int-ness; `reverse`/`slice`/`get`
  declare no result because theirs is a runtime question. **Treat a result
  type added to a declaration as a correctness change**: `lint --fix` deletes identity casts based on it, so a wrong
  entry becomes a wrong source rewrite, not just a spurious warning.
- Field and index writes (`set r.a = …`) are unchecked, because `record` and
  `list` are opaque.
- A qualified call's *signature* still comes from the compilation-wide
  `(name, arity)` table, so two modules exporting the same name at the same
  arity share one entry. That is the pre-existing looseness of the
  selective-import path, and it is warning-only either way. `lint`'s
  redundant-cast pass deliberately runs with *no* namespaces, so knowing a
  qualified call's return type can never make it delete a cast it would have
  left alone.

The whole un-annotated corpus must stay silent: `petal lint` over every
`.ptl` in the repo must not gain a warning from a checker change.

### Annotations drive static dispatch

An annotation buys more than a warning. When the checker pins a method-call
receiver to exactly one class, the compiler binds that call directly to
`fn Class.method` instead of emitting a runtime `MethodCall`. This is what lets
a live edit take effect on values whose class label predates it, and it gives
a slice the exact callee.

The guards are the design: a call stays dynamically dispatched whenever the
two mechanisms could disagree — a field of the same name (data beats
declarations), a method the class does not declare (a global native could
still answer), an arity no overload accepts, or a declaration written *below*
the call (nothing in Petal hoists). Each guard has a test in
`core/tests/all/static_dispatch.rs`.

For an un-annotated `state`/`var` (typed `any`, so never pinned), the call
carries its declaration's class as a *hint*, consulted only when the
receiver's label names no class that still exists in the program. This keeps
`state c = C(1)` working across a rename of `C` without inferring a type from
a mutable binding's initializer, which would break polymorphism through one
binding (`state shape = Circle(2)` then `shape = Square(3)`).

Method declarations carry a signature too, so a pinned `r.center_x()` infers
its declared return type and checks its arguments. The built-in `Rect` is
fully typed: its fields are `num`, the edge accessors return `num`, and
`inset`/`offset` return `Rect` so they chain.

### Surfacing

- `petal lint` prints warnings with carets to stderr and exits 0;
  `--json` adds a `warnings[]` array; `--strict` exits 1 when any warning
  exists (for CI).
- `petal run` prints warnings to stderr before executing. Under `--json` they
  still go to stderr so stdout stays clean for JSON consumers.
- MCP `LintSnippet` forwards `lint --json`; `TestSnippet` shows them via
  `run`'s stderr.
- `show ast --json` serializes an annotation as `{"name": "int",
  "resolved": "Int"}` (`resolved` omitted for an unknown name).

### Docs and examples

`language-guide.md` (Type Annotations), `CLI.md` (`lint`), `Builtins.md`
(casts), `goals.md` ("Types as a projection"; that file has since been
replaced by the [README](../../README.md#goals)), `examples/console/typed.ptl`
with its golden.

---

### Suggesting annotations

`petal suggest` — the safe-refactor tool — proposes, as one of its kinds of
suggestion, the annotations a program already implies, from its
own call sites and function bodies, and can apply them behind a verification
gate. It reads evidence the checker records on its ordinary walk, so what it
believes about a type is by construction what the checker believes. See
[suggestions-plan.md](suggestions-plan.md).

---

## 4. Still open

- **Nullable types, phase 2** (strict nil checking). Phase 1 shipped
  2026-11-09: `T?` is in the vocabulary (`Type::OrNil(NonNil)`, a `Copy`
  mirror of the non-nil variants, so `Type` stays `Copy` and table-free),
  `nil`/`T` → `T?` is accepted, `T?` → `T` is silent, and `petal suggest`
  proposes `T?` from nil evidence. Still open: inferring `T?` from
  `if … else nil`, `?.` and `??`, narrowing after `!= nil` tests, and the
  "may be nil here" warning — behind `--strict-nil` or the `// @strict`
  pragma below first, after a prototype has been measured against the corpus.
  See [nullable-types.md](../proposals/nullable-types.md).

- **Structured warnings in `run --json`.** A `warnings[]` field on the run
  report would let `TestSnippet` return them as data instead of stderr text.
- **Parameterized and richer types**, user aliases, unions (`T | U`, of
  which `T?` would become sugar for `T | nil`), deeper inference — all
  deferred by design.
- **A per-file `// @strict` pragma** to opt a file into error-level
  enforcement. The warning channel was designed so this is a small addition.
- **Compile-time unknown-method warnings** were considered and dropped:
  dispatch also reaches embedder-registered natives the checker cannot see,
  so the warning would fire on working code.

---

## 5. Verification recipe

```bash
cd core && cargo test --lib typecheck::        # checker unit tests
cargo test --test all type_annotations::             # the annotation grammar
cargo test --test all static_dispatch::              # dispatch pinning and its guards
cd .. && npx vitest run test/vitest/type-annotations.test.ts test/vitest/type-warnings.test.ts
cd editor-support/tree-sitter-petal && npx tree-sitter generate && npx tree-sitter test

B=core/target/debug/petal
$B run examples/console/typed.ptl                  # clean, no warnings
$B check --json -e 'let x: int = "hi"'             # {"ok":true,"warnings":[…]}
$B check --strict -e 'let x: int = "hi"'; echo $?  # exit 1
$B check -e 'let xs: list<int> = [1]'              # "parameterized types are not supported"
$B check -e 'let r = Rect("a", 1, 2, 3)'           # field `x` expects `num`, found `string`
```
