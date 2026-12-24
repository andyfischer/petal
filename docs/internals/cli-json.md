# CLI output formats

What the `petal` commands print for tools: the `--json` objects, the state file,
and the dumps of each compiler stage. How to use a command is in its help text
(`petal help <command>`; [CLI.md](../CLI.md) lists them).

- [Conventions](#conventions)
- [Errors](#errors)
- [Running: `run`, state files, `test`, `bench`](#running)
- [Checking and rewriting: `lint`, `suggest`, `ir-equal`](#checking-and-rewriting)
- [Projects: `package`, `session`](#projects)
- [Questions about values: `why`, `affects`, `explain`, `graph`, `solve`](#questions-about-values)
- [Compiler stages: `show`](#compiler-stages)

## Conventions

- Under `--json`, stdout is one JSON object and nothing else. Two exceptions:
  `run --host ui-headless --json` prints one object per frame, and
  `show tokens` and `show ast` print an array.
- Line and column numbers count from 1.
- `file` is `null` for the entry file, or for inline code.
- Under a [session](../standard-docs/sessions.md), every object also has
  `"session": {name, rev, status, frozen, files_overlaid}`.
- One format is a stable interchange format: the unfiltered
  [IR JSON](#ir-json), which `run --ir` and `lint --ir` load back. The JSON
  reports of `package doc` and `session diff` have schemas in
  [docs/schemas](../schemas/petal-doc.schema.json). The others can gain fields.
  The text dumps can change in any way.

## Errors

A command that fails under `--json` prints an error object:

```json
{
  "error": true,
  "phase": "check",
  "message": "undefined variable `nope`",
  "line": 1,
  "column": 7,
  "caused_by": [],
  "stack": [],
  "errors": [
    {"message": "undefined variable `nope`", "line": 1, "column": 7, "file": null}
  ]
}
```

`message` is the whole readable error, and `line` and `column` locate its last
diagnostic, or are `null` when it has no position. A failure found before the
program runs has `errors`, with one entry per diagnostic: the compiler reports
every error it finds. `caused_by` and `stack` are filled in by a failure while
the program runs.

`phase` is the stage that rejected the program:

| `phase` | Meaning |
| --- | --- |
| `lex` | Tokenizing failed — an unterminated string, an unexpected character, a bad color literal. |
| `parse` | The tokens are not a valid program — a missing `=`, an unclosed construct, an unexpected token. |
| `module` | An `import` could not be resolved, or the imports form a cycle. |
| `compile` | The program parses but is not well-formed — writing a `var` with `=`, assigning to a binding from an outer function, importing a name a module does not export. |
| `check` | The program compiled, and the check found an error: a line that fails whenever it runs (`lint` reports these in `warnings`, with `"ok": false`). |
| `lower` | The term graph could not be lowered to bytecode. |
| `link` | The program needs a host interface or a native this host does not provide (`run` only). |
| `runtime` | The program compiled and ran, and failed during execution (`run` only). |
| `state-storage` | The `--state-storage` file could not be loaded or written (`run` only). |

A phase named after the command or `goal` means that the question was wrong: a
`--fn` that names nothing (`bench`), a name that is not in the program
(`affects`), a goal that cannot be solved (`goal`, from `solve`).

## Running

### `run --json`

```
$ petal run --json --report observe -e 'print("hi"); let a = 2'
{
  "output": "hi\n",
  "observations": {
    "a": 2
  }
}
```

`output` is what the program printed. `observations` is there with
`--report observe` and `channels` with `--report emits`. A failed run adds the
fields of its [error object](#errors). An error found before the run starts is the
error object alone.

**`observations`** holds the last value bound to each named variable. Names are
qualified by function: `b` in `fn f` is `f.b`, nesting composes
(`outer.inner.x`), and an anonymous function contributes `fn<id>`. Only
function bodies qualify a name: a `let` in a top-level `if` keeps its bare
name. A binding that never ran is absent.

**`channels`** is `{<name>: [emit, ...]}`. Each emit is
`{index, value, term, callee, span, args}`, and `index` is the address
`propose-edit --emit` takes. Each argument is
`{index, kind, value, span, editable_span}`:

- `kind` is `literal` (the argument is a literal in the call), `binding` (a name
  that resolves to a literal elsewhere, which other calls may read) or
  `computed`;
- `value` is the literal's value, or `null`.

For a single run (no `--runs`, no `--state-storage`) an emit also has `key`, the
`{chain_hash, path_hash, occurrence}` that `propose-edit` matches emits by, and
`native_args`, the raw arguments the native was handed.

`--record-trace` writes a file of its own, described in
[debugging.md](../standard-docs/debugging.md#4-what-happened-during-a-run-petal-run).

### State files

`run --state-storage`, `run --save` and `petal session state export` write the
same document:

```json
{
  "format": "petal-state",
  "version": 1,
  "slots": [
    {"name": "hits", "key": "28008301391528919", "value": 2}
  ]
}
```

It holds every slot: top-level state, and the slots that a declaration inside a
function or a loop owns, one per call path. `key` is the declaration's id and
identifies the slot, `name` is for reading, and a slot reached through calls or
loops also has a `path`. A top-level slot may be written by hand with only
`name` and `value`.

Values that JSON has no spelling for are objects tagged `"$petal"`: enum
variants, class instances, records whose fields are not in sorted order,
`vec2`/`vec3`, f64 arrays, and non-finite floats. A function, a host handle, an
element, or a container that holds one cannot be stored: the slot is left out
with a warning.

Loading stops with the phase `state-storage`, and leaves the file as it was, when
the file is not valid JSON, is not a state document, has a version this `petal`
does not read, or holds no state that this script declares.

### `test --json`

The document is shown in
[Testing](../standard-docs/testing.md#petal-test). Each test also has
`traces`, with the first steps of [`petal why`](#why---json) for each failed
check, or `null` where there are none.

### `bench --json`

```json
{
  "file": "test/benchmarks/life.ptl",
  "host": "core",
  "runs": {
    "opt":    { "policy": "fast", "runs": 40,
                "ms_per_run": { "min": 19.459542, "median": 19.89675 },
                "lower_ms": 0.857792, "instructions_per_run": 3913944 },
    "no_opt": { "policy": "baseline+memo+gate+clock", "runs": 37,
                "ms_per_run": { "min": 24.884959, "median": 25.342167 },
                "lower_ms": 0.052, "instructions_per_run": 6393899 }
  },
  "timer_overhead_ns": 48.2,
  "functions": [
    {
      "name": "step", "query": "step", "file": null, "line": 26,
      "opt": {
        "calls": 1600, "calls_per_run": 40.0, "outermost_calls": 1600, "replayed_calls": 0,
        "instructions_per_call": { "inclusive": 97663.6, "self": 5403.0,
                                   "min": 97343, "max": 100855 },
        "ms_per_call": { "inclusive": 0.548808, "self": 0.14145, "min": 0.45125,
                         "median": 0.470334, "p95": 0.818083, "max": 11.928625,
                         "percentiles_sampled": false },
        "allocations_per_call": 17.0, "copies_per_call": 0.0, "copied_bytes_per_call": 0.0,
        "gc_collections_per_call": 0.0, "gc_ms_per_call": 0.0
      },
      "no_opt": { "...": "the same fields" },
      "delta_pct": { "instructions_per_call": -38.791, "ms_per_call": -13.785,
                     "allocations_per_call": -94.118, "copies_per_call": -100.0 }
    }
  ]
}
```

- `line` is the line the function is declared on. `query` is the `--fn` it
  answers.
- `calls` is the total over all measured runs. `replayed_calls` counts calls
  that the memo replayed instead of running; they are in no other figure.
- Every per-call value is `null` for a function that was never called. A
  `delta_pct` entry is `null` when a side is missing or the unoptimized figure
  is zero.
- `percentiles_sampled` is true when the percentiles come from a random sample
  of 65,536 calls because there were more.

## Checking and rewriting

### `lint --json`

For one file (`--single-file`, `-`, `-e`):

```
{ "ok": bool,
  "warnings": [ {message, severity, line, column, end_line, end_column, file} ],
  "findings": [ {file, line, column, rule, message, fixable, fixed} ],
  "requires": [ {interface, version, package} ] }      # only when a package states any
```

- `warnings` holds the compile check's findings. `severity` is `"warning"` or
  `"error"`; `ok` is false when there is an error.
- `findings` holds the rules' findings.
- A program that does not compile or lower is an [error object](#errors) with
  `"ok": false` and `findings` added.

Over a walk the object is `{"ok", "files": [...]}`. Each entry is one file's
object plus its `file`. The entry of a module (a file that another walked file
imports) has `"module": true` and no `warnings`.

### `suggest --json`

`{ok, functions, notes, suggestions}`, with the suggestions in source order. Each
has `kind`, `because` and `edits`, a list of `{insert_at, insert_text}` with
offsets in characters into the original text. The other fields depend on `kind`:

| `kind` | Fields |
|---|---|
| `type-annotation` | `function`, `arity`, `slot`, `param`, `type`, `line`, `evidence`; `insert_at` and `insert_text` repeat its one edit |
| `named-args` | `callee`, `line`, `column`, `names`, `call`, `rewrite` |
| `return-type` | `function`, `arity`, `line`, `usage` (`used`, `unused` or `unknown`), `type` (`"list"`, `"nil"`, or `null` when the choice is the author's, and `edits` is then empty), `options` (always `["list", "nil"]`), `preserves_ir` (false for `-> nil`) |
| `advice` | `rule`, `message`; `edits` is always empty |

### `ir-equal --json`

`{"equal": true}`, or
`{"equal": false, "diff": {location, what, left, right, line, column, position}}`,
where `position` is `"line:column"` as one string, or
`{"equal": false, "error": "..."}` when a side does not compile.

## Projects

### `package list --json`

`{project, packages, bundled, errors}`.

- `project` is `null` outside a project. Otherwise it has `name`, `version`,
  `root`, `module_dir`, `modules`, `locked`, `requires`, `dependencies` and
  `required_interfaces` (`{interface, version, package}` across the graph).
- Each entry of `dependencies` has `name` and `source`, and then either `error`
  or `package`, `version`, `root`, `requires`, `repeated` and `dependencies`. A
  git package adds `commit`, `tree` and `vendored`.
- Each entry of `packages` has `name`, `version`, `root`, `module_dir`,
  `modules` and `requires`; each entry of `bundled` has `name`, `version`,
  `modules`, `builtin` and `requires`.

### `package doc --json`

The schema is
[`docs/schemas/petal-doc.schema.json`](../schemas/petal-doc.schema.json), and the
document is tagged `"schema": "petal-doc/1"`:

```
{ "schema": "petal-doc/1", "target": "doc_pkg",
  "package": { "name", "version", "description", "root", "root_module", "doc", "modules": [names] } | null,
  "modules": [ { "name", "file", "doc", "reexports": [ {"module", "canonical", "names"} ],
                 "items": [ <item> ], "error"? } ] }

<item>: { "kind": "fn" | "native_fn" | "class" | "enum" | "let" | "const" | "var" | "state" | "state_var" | "memo",
          "name", "exported", "hidden", "line", "doc",
          "receiver"?,                        # a method's class
          "forms"?: [ { "params": [ {"name", "type", "optional", "default"?, "rest"?} ],
                        "returns", "native", "host"?, "line", "doc" } ],
          "fields"?, "variants"?,             # class / enum
          "type"?, "value"? }                 # bindings

<doc>:  { "body", "summary", "params": {name: text}, "returns", "options": {key: text},
          "example": [source], "see": [names], "deprecated", "hidden", "extra": {…} }
```

- `package` is `null` for a loose file and for `std`. Its `doc` is the root
  module's `@module_doc`; `root` is a directory, or `<bundled:NAME>` for a
  package compiled into the binary.
- A module's `file` is relative to the package root (`src/menu.ptl`), the
  path given for a loose file, or `<memory:std>`.
- An item's `line` is the line of its declaration keyword (past its
  annotations); an overload set's is its first form's.
- **Overloads**: `doc` on the item is the doc of the set's first documented
  form; each form also carries its own `doc`. One `@doc` on one form
  describes the whole set; several each describe their own form.
- A **class** has one form, its constructor (the fields, returning the
  class), and its `fields`. A **method** (`fn Rect.area`) is its own item
  named `Rect.area`, with `receiver`. An **enum** lists `variants`, each
  with its payload `fields` and constant-`data` keys.
- A binding's `value` is its initializer as written, when that fits on one
  line (an `@tunable(…)` binding shows the value written, not the lowered
  call).
- In a doc, `body` and each `example` have a raw string's shared
  indentation and blank first and last lines removed; `summary` is the
  body's first sentence. `extra` is passed through as JSON.
- A module that does not parse has an `error` and no items; the command
  then exits 1 after printing the rest.

`tools/extract-stdlib.ts` and `tools/gen-reference.ts` read this report (see
[scripts.md](../dev/scripts.md)).

### `session --json`

`session show --json` adds `stale`, `conflicts` and `states` to the session and
its files. `session commit --json` lists the paths `written` and `removed`. The
report of `session diff --json` is described by
[`docs/schemas/session-impact.schema.json`](../schemas/session-impact.schema.json).

## Questions about values

### `why --json`

`{heading, steps, cut}`. Each step is
`{label, value, note, file, line, source, from}`, with the steps under it in
`from`. `cut` is true when `--steps` left some out.

### `affects --json`

`{query, lines}`, each line `{file, line, names, source}`.

### `explain --json`

`{term_id, name, output, chain, complete, truncated}`. `output` is what the
program printed, and `truncated` says that the chain was cut short. Each link of
`chain` is `{term_id, name, op, line, column, value, boundary}`. `boundary` is
`null`, except where the chain meets a read of a `var`:

```
{ var, decl_term, captured, host_writable, summary,
  resolution, last_write: {term_id, line, column, seq, value},
  may_writes: [{term_id, line, column}], writes: [{term_id, line, column, seq, value}] }
```

`last_write` is the write that supplied the value. It is matched on the cell
itself, so a declaration that makes several cells (a `var` in a loop body) does
not confuse two of them. `writes` is every recorded write in order, and
`may_writes` every write in the source that could reach the read.

### `graph --json`

Every query returns the same shape:

```
{direction: "back"|"forward", targets: TermId[], target_terms: Term[],
 terms: Term[], edges: [{from, to, kind}, ...], frontier: [...],
 complete: bool, minimal: bool}
```

- `target_terms` are the terms that `--term` named, in order; `terms` is the
  answer.
- `kind` is `"dataflow"`, or `"may"` for an edge from a `var`'s declaration or a
  `set` to a read of the cell. Only a forward walk and a slice have `may` edges.
- For a slice, `edges` are the edges whose two ends are both in `terms`.
- `complete` and `minimal` are false exactly when `frontier` is not empty.

A `frontier` entry is
`{read_term, decl_term, var, summary, captured, host_writable, resolution, writes: [{term_id, line, column}, ...]}`:
a read of a cell that a backward walk stopped at, or that a forward walk reached
by a `may` edge. `captured` is true when the read is a closure capture,
`host_writable` is true for a `state var` (a host can write it through
`set_state`), and `resolution` is always `"not_traced"`, because `graph` does
not run the program. The list of writes is complete: no expression evaluates to
a cell, so the only way to reach one is a name bound to its declaration.

### `solve --json` and `propose-edit --json`

The two print the same object. Fields are only ever added
(`cli/tests/cli_propose_edit_v2.rs` holds it to that). What the commands do is in
[direct-manipulation.md](../features/direct-manipulation.md).

```
{ engine: "v2" | "v1", policy, seed, frames, collateral_weights: {CHANNEL: W, ...},
  goals: [{ channel, emit, kind: "arg"|"native_arg"|"value", index, path,
            key: {chain_hash, path_hash, occurrence}, callee, line,
            to, by, at_most, at_least, within: [lo, hi] | null,
            baseline, target, tolerance, holds_at_baseline }],
  alternatives: [{ rank, engine, verified, description, kind, score,
                   score_parts: {edit, collateral, count, respelled, regime, rng, error},
                   max_error, misses, achieved, predicted, iterations,
                   config_only, stateful, regime_changed, rng_order_changed, rng_difference,
                   changes: [{ term, file, path, line, span, binding, function, site, config,
                               old, new, old_text, new_text, respelled }],
                   edits: [{ file, path, span, new_text }],
                   collateral: { norm, items: [{ channel, callee, line, max_move, key,
                                                  emit, arg, path, moved, label, weight }] },
                   rejections: [rejection] }],
  candidates: [{ term, file, line, span, value, is_int, binding, function, site, config,
                 hint, origin, distance, focus, in_goal_frame,
                 flags: {through_var, through_state, state_init, through_rng, structural, hint_bound,
                         through_const},
                 loaded, eligible, ineligible_reason, quality, column, weight, clock_coupled }],
  diagnostics: { runs, wall_ms, suppressed, budget_exhausted,
                 stopped_by: "runs"|"wall"|"converged", max_runs, max_wall_ms, warnings, discovered,
                 eligible, screened, measured, truncated, subsets_predicted, subsets_verified,
                 rejected_runs, rejections: [rejection] },
  explain: [line, ...] | null,
  applied: { pick, picked_by: "pick"|"only_verified", description, files } | null }

rejection = { summary, message, file, path, line, column, condition, runs,
              tried: [{ term, line, old_text, value }] }
```

**Goals.** A range goal has `target: null` and its bound in `at_most`, `at_least`
or `within`. `holds_at_baseline` says that the program already meets the goal.
`policy` is `"best_effort"` under `--best-effort`.
`engine` is `"v1"` when the goal was not a number, which the legacy engine answers.

**Alternatives.**

- `verified` means that the rounded edit was run again and met the goals.
- `max_error` is in units of each goal's tolerance, so at most 1 means that the
  goal is met. A range goal counts 0 inside and `1 + distance / tolerance`
  outside. `misses` is each goal's distance in its own units.
- `config_only`, and a change's `config`, mean a knob: a literal of a setting
  (`let X = tunable(…)`) or a `tunable` literal.
- `collateral` lists the other emits the edit moves, one item per emit. Numbers
  inside containers count. An item's `emit` is the `--emit` index on its
  channel, `arg` and `path` (a `--field` path) name the number that moved most,
  `moved` is how many of its numbers moved, and `label` says all of that for
  people (`lives[0].2.x +2`).

**The collateral score.** Each other emit counts by its share: how far it moved
relative to the drag, at most 1. The sum is compressed logarithmically above 1.
A channel weight `W` above 1 (`--collateral`) adds `(W - 1) × share`,
uncompressed: a platform moved as far as the drag costs 10 at weight 10, against
about 2.4 for four coins at weight 1. A weight below 1 scales the share down, and
0 leaves the channel out.

**Rejections.** A run that raises an error, usually a failing `assert`, is not
taken: the solver shortens its step and tries again (see
[Constraints between literals](../features/direct-manipulation.md#constraints-between-literals-assert)).
There is one entry per error. `summary` is for people, `message` has no
position, `condition` is the assert's condition as written, `runs` is how many
runs raised it, and `tried` holds the literals that the first of them had
moved. `diagnostics.rejected_runs` counts every rejected run of the request, and
`diagnostics.rejections` groups them the same way.

**Literals.**

- `site` says where in its expression a literal is written: the argument of a
  call (`thorns(x:)`, or `push_output(arg 1)` when the parameter has no name), a
  record field (`spawn(cfg:).speed`) or a list element (`rows[3].x`). It is
  `null` for a binding's whole value and for an operand.
- A candidate's `config` is the setting marker, and its `hint` says whether a
  `tunable` marks it. `weight` is the same for either.
- `distance` counts the call, definition and cell edges from the goals. `focus`
  is the same along only the parts of values that the goals read (the field, the
  list element), or `null` when only other parts depend on the literal. Focused
  literals are screened and measured first.
- `quality` is `errored` for a candidate whose probing run failed.

**Encodings.** Spans have 1-based lines and columns and character offsets. The
hashes in `key` are 64-bit hex strings.

The legacy engine (`propose-edit --v1`) prints one entry per goal under `goals`
(`{arg, goal, proposals}`), and the same three keys at the top level when there
is exactly one goal. Each proposal is
`{description, variable, shared, config, span, new_text}`.

## Compiler stages

The dumps of `petal show`, in the order of the pipeline.

### Shared conventions

**Spans.** Lines and columns are 1-based; span ends are exclusive (one past
the last character); byte offsets, where present, are 0-based.

- *Text dumps* print spans as `@line:col-line:col`, collapsed to `@line:col`
  when the end adds nothing (a single-character AST span; IR term lines,
  which print only the start). A location in a non-entry file is prefixed
  with the file's display name: `@std:21:1`.
- *JSON dumps* use compact arrays. Token rows carry a 4-element
  `[startLine, startCol, endLine, endCol]`. The AST and IR dumps share the
  lossless **SourceSpan** encoding
  `[startLine, startCol, startOffset, endLine, endCol, endOffset]`, with a
  seventh element — the `source_map.files` index — appended only when
  nonzero (non-entry file).

**Id prefixes.** In text dumps every id kind gets a prefix; in JSON the same
ids are bare integers:

| Prefix | Names | Appears as |
|--------|-------|------------|
| `tN` | TermId — a node in the IR term graph | `t117` |
| `rN` | register index in a frame / function register file | `r0` |
| `cN` | ConstantId — index into the constant table | `c3` |
| `fnN` | FunctionId (`fn0`); the bytecode text abbreviates it to `fN` (`closure f0`) | `fn0`, `f0` |
| `blockN` | BlockId | `block1` |
| `kN` | state key (a `u64`) — bytecode text, decimal; the IR text prints the same key as `key=0x…` hex | `k677…`, `key=0x5dff…` |
| `slotN` | loop-cursor slot (bytecode only) | `slot0` |

A state key names the *declaration*; the slot it selects at runtime is that key
plus the call path that reached it (see
[state-call-paths.md](state-call-paths.md)). The path
is a runtime value, so no static dump prints one — what the dumps carry is its
static half: a call term's `call_site` id in `show ir --json`, and `popN` on a
`state_read`/`state_write` in the bytecode text (the number of enclosing loop
steps the access drops to land on its declaration's slot, omitted when zero). A
live path appears only in host state dumps (as `counter#1/[3]/count`).

**Defaults are omitted in JSON.** Every JSON dump skips a field whose value
is its default — a `null` option, a `false` boolean, an empty
array/string/map — and readers must treat absence as the default. (Token
rows omit `value` on unit tokens; the AST omits `exported`/`is_var`/`ty`/…;
the IR omits `name`/`inputs`/`child_blocks`/… .) The one exception is the
structured `inst` object in the bytecode JSON, whose operands keep explicit
`null`s so each opcode has a fixed field set.

### Tokens

`show tokens` prints one token per line: index, kind, quoted value (when the
token carries one), and span.

```
0: Let @1:1-1:4
1: Ident "x" @1:5-1:6
2: Assign @1:7-1:8
3: Int 1 @1:9-1:10
4: Eof @1:10-1:10
```

`--json` prints an array of rows, all of the shape `{kind, value?, span}`:

```json
[
  {"kind": "Let", "span": [1, 1, 1, 4]},
  {"kind": "Ident", "value": "x", "span": [1, 5, 1, 6]},
  {"kind": "Assign", "span": [1, 7, 1, 8]},
  {"kind": "Int", "value": 1, "span": [1, 9, 1, 10]},
  {"kind": "Eof", "span": [1, 10, 1, 10]}
]
```

`kind` is the variant's name in `Token` (`core/src/lexer/mod.rs`): `Let`, `PlusPlus`,
`LParen`, `Newline`. `else if` on one line is one token, `ElseIf`. `value` is
there only on tokens that carry one: a number for `Int` and `Float`, a string for
`String`, `Ident`, `Color`, `JsxTagName` and `JsxText`.

### AST

`show ast` prints a tree, one node per line: the kind, its key facts, and its
span, with children indented by two spaces. Patterns and types are shown as in
source, default facts are left out, and modifiers are words after the kind
(`Let var c`, `FnDecl pub f`). For this source:

```petal ignore
fn square(x: num) -> num
  x * x

let m = match n
  when 0 -> "zero"
  when k if k > 1 -> "big"
```

the dump is:

```
FnDecl square (x: num) -> num @1:1-2:8
  Expr @2:3-2:8
    BinaryOp Mul @2:3-2:8
      Ident x @2:3
      Ident x @2:7
Let m @4:1-6:27
  Match @4:9-6:27
    Ident n @4:15
    Arm 0
      Expr @5:13-5:19
        Literal "zero" @5:13-5:19
    Arm k
      Guard
        BinaryOp Gt @6:13-6:18
          Ident k @6:13
          Literal 1 @6:17
      Expr @6:22-6:27
        Literal "big" @6:22-6:27
```

Parts that are not nodes get label lines with no span: `Then` and `Else` under an
`If`, `Arm <pattern>` and `Guard` under a `Match`, `Key` under every `Memo`,
`Default` for a parameter's default value, `Part`, `Prop` and `Text` inside string
interpolations and elements, `Field` and `Spread` inside records.

A declaration's `@doc(…)` is a `Doc` line above it, with one line per field, and
the statement's `doc` object in JSON. A file's `@module_doc(…)` is a `ModuleDoc`
line at the top; the JSON of such a file is
`{"module_doc": {…}, "stmts": [ … ]}` instead of an array.

#### AST JSON schema

`--json` prints an array of `Stmt`. `Stmt` and `Expr` are
`{kind: <variant>, span: SourceSpan}`, and a `Stmt` has `"exported": true` when
it is declared `pub`. A variant is the one key of its object (serde's externally
tagged encoding). For `let x = 1 + 2`:

```json
[
  {
    "kind": {
      "Let": {
        "name": "x",
        "value": {
          "kind": {
            "BinaryOp": {
              "op": "Add",
              "left": { "kind": { "Literal": { "Int": 1 } }, "span": [1, 9, 8, 1, 10, 9] },
              "right": { "kind": { "Literal": { "Int": 2 } }, "span": [1, 13, 12, 1, 14, 13] }
            }
          },
          "span": [1, 9, 8, 1, 14, 13]
        }
      }
    },
    "span": [1, 1, 0, 1, 14, 13]
  }
]
```

The definitions are in `core/src/ast.rs`, and the tables below cover the common
variants. A field written as `Type (omitted when …)` is absent at its default. A
`test "…"` block is an `FnDecl` named `__test_<n>`. A `for` with several
generators is nested `For`s, the outer ones with `"flatten": true`.

**StmtKind**:

| Variant | Shape |
|---------|-------|
| `Let` | `{"Let": {"name": string, "ty": TypeAnn (omitted when un-annotated), "value": Expr, "is_var": bool (omitted when false), "is_const": bool (omitted when false)}}` — `ty` is the optional declared type annotation; `is_var` is true for `var x = …`; `is_const` for `const X = …` |
| `Assign` | `{"Assign": {"target": AssignTarget, "value": Expr}}` |
| `Set` | `{"Set": {"target": AssignTarget, "value": Expr}}` — a write to a `var` cell, `set x = …` |
| `Expr` | `{"Expr": Expr}` |
| `FnDecl` | `{"FnDecl": {"name": string, "class": string (omitted for ordinary functions), "params": Param[], "ret": TypeAnn (omitted when un-annotated), "body": Stmt[]}}` — `ret` is the optional declared return-type annotation; `class` is set for a method declaration (`fn Rect.center_x(…)` → `class: "Rect"`, `name: "Rect.center_x"`, receiver as `params[0]`) |
| `EnumDecl` | `{"EnumDecl": {"name": string, "variants": EnumVariant[]}}` |
| `ClassDecl` | `{"ClassDecl": {"name": string, "fields": ClassField[]}}` — a `class Name … end` declaration; fields are in declaration (and constructor-argument) order |
| `For` | `{"For": {"var": string, "iter": Expr, "key"?: Expr, "body": Stmt[]}}` — `key` only on a keyed loop (`for x in xs key k do`) |
| `While` | `{"While": {"condition": Expr, "body": Stmt[]}}` |
| `Return` | `{"Return": Expr \| null}` |
| `Break` | `"Break"` |
| `Continue` | `"Continue"` |
| `State` | `{"State": {"name": string, "ty": TypeAnn (omitted when un-annotated), "init": Expr, "is_var": bool (omitted when false)}}` — `ty` is the optional declared type annotation; `is_var` for `state var` |
| `Memo` | `{"Memo": {"name": string, "ty": TypeAnn (omitted when un-annotated), "key": Expr, "init": Expr}}` — `memo(key) name = init`, a content-keyed cache ([Cached results: the `memo` keyword](../standard-docs/language-guide/memo.md)). `key` is required, and there is no `var` form |
| `NativeFn` | `{"NativeFn": {"name": string, "class": string (omitted for a plain function), "params": Param[], "rest": string (omitted when there is no `...rest`), "ret": TypeAnn (omitted when un-annotated)}}` — a `native fn` declaration in an interface package |
| `Import` | `{"Import": {"module": string, "alias": string (omitted when there is no `as`), "names": string[] (omitted for a plain import)}}` — `import json: json_parse` is `{"module": "json", "names": ["json_parse"]}` |

**ExprKind** (expressions):

| Variant | Shape |
|---------|-------|
| `Literal` | `{"Literal": Literal}` |
| `Ident` | `{"Ident": string}` |
| `CellGet` | `{"CellGet": string}` — `get x`, an explicit read of a `var` |
| `BinaryOp` | `{"BinaryOp": {"op": BinOp, "left": Expr, "right": Expr}}` |
| `UnaryOp` | `{"UnaryOp": {"op": UnaryOp, "operand": Expr}}` |
| `Call` | `{"Call": {"function": Expr, "args": Expr[], "arg_names": (string \| null)[] (omitted when no argument is named)}}` — `arg_names` is parallel to `args`: `f(1, y: 2)` has `[null, "y"]`, and a spread argument has the name `"..."` |
| `If` | `{"If": {"condition": Expr, "then_body": Stmt[], "else_body": ElseBranch (omitted when there is no else)}}` |
| `Match` | `{"Match": {"subject": Expr, "arms": MatchArm[]}}` |
| `List` | `{"List": Expr[]}` |
| `Record` | `{"Record": RecordField[]}` |
| `FieldAccess` | `{"FieldAccess": {"object": Expr, "field": string}}` |
| `IndexAccess` | `{"IndexAccess": {"object": Expr, "index": Expr}}` |
| `For` | `{"For": {"var": string, "iter": Expr, "key"?: Expr, "body": Stmt[]}}` — a `for` in value position, which collects a list |
| `OptionalAccess` | `{"OptionalAccess": Expr}` — wraps the `FieldAccess` or `IndexAccess` written with `?.` |
| `Lambda` | `{"Lambda": {"params": Param[], "body": Stmt[]}}` |
| `StringInterp` | `{"StringInterp": {"parts": string[], "exprs": Expr[]}}` — `parts` has one more element than `exprs` |
| `Element` | `{"Element": {"tag": string, "props": [string, Expr][], "children": JsxChild[]}}` |

**Param**: `{"name": string, "ty": TypeAnn (omitted when un-annotated), "default": Expr (omitted when the parameter has none), "optional": true (only on `name?` of a `native fn`)}` — a function/lambda parameter with its optional declared type annotation and its optional [default value](../standard-docs/syntax/default-parameters.md#default-parameter-values). `default` is the expression as written; it is evaluated in the callee on every call that omits the argument, so it is an `Expr`, never a value. In the text output a defaulted parameter shows as `name = …` in the parameter list, with the expression printed as a `Default name` child node ahead of the body.

**ClassField**: one field of a `ClassDecl`, as `{"name": string, "ty": TypeAnn (omitted when un-annotated)}` — the same optional-annotation shape as a **Param**.

**TypeAnn**: a written type annotation as an object `{"name": string, "resolved": Type (omitted when unrecognized)}` — `name` is the type name exactly as written in the source (`"int"`, `"str"`, `"banana"`), and `resolved` is the recognized static type (omitted for an unrecognized name, e.g. `{"name": "banana"}`). An absent annotation omits the `ty`/`ret` field entirely. Annotations appear on `Let`, `State`, `Memo`, `Param`, `ClassField`, and `FnDecl.ret`; a class name resolves to a static type too, but only against the compilation's class table, so a `TypeAnn` naming one carries no `resolved` in the AST dump; they are type-checked and dropped before codegen, so they never appear in the IR.

**Type**: a string naming the recognized static type — one of `"Any"`, `"Nil"`, `"Bool"`, `"Int"`, `"Float"`, `"Num"`, `"String"`, `"List"`, `"Record"`, `"Map"`, `"Function"`, `"Enum"`, `"Vec2"`, `"Vec3"`, `"F64Array"`, `"Element"`, `"Symbol"`, `"Handle"`. Appears as the `resolved` field of a **TypeAnn**. A type that also takes `nil` (`map?`) is `{"OrNil": "Map"}`.

**RecordField**: `{"Named": [string, Expr]}` or `{"Spread": Expr}`.

**JsxChild**: `{"Text": string}` or `{"Expr": Expr}`.

**Literal**: `"Nil"`, `{"Bool": bool}`, `{"Int": number}`, `{"Float": number}`, `{"String": string}`

**BinOp**: `"Add"`, `"Sub"`, `"Mul"`, `"Div"`, `"Mod"`, `"Eq"`, `"Ne"`, `"Lt"`, `"Le"`, `"Gt"`, `"Ge"`, `"And"`, `"Or"`, `"Coalesce"`, `"Concat"`

**UnaryOp**: `"Neg"`, `"Not"`

**AssignTarget**: `{"Name": string}`, `{"Field": [Expr, string]}`, `{"Index": [Expr, Expr]}`

**ElseBranch**: `{"Block": Stmt[]}`, `{"ElseIf": Expr}`

**MatchArm**: `{"pattern": Pattern, "guard": Expr (omitted when unguarded), "body": Stmt[]}` — `body` is a statement list, like an `if` branch; its last expression is the arm's value

**Pattern**: `"Wildcard"`, `{"Literal": Literal}`, `{"Variable": string}`, `{"Variant": {"name": string, "fields": Pattern[] (omitted when empty)}}`, `{"List": {"elements": Pattern[], "rest": string (omitted when there is no `...rest`)}}`, `{"Record": [string, Pattern][]}`, `{"Or": Pattern[]}` — the same encoding the IR JSON's `match_arms` uses (see [ir-as-target.md](ir-as-target.md))

**EnumVariant**: `{"name": string, "fields": string[] (omitted when empty), "data": {"key": string, "value": Expr}[] (omitted when empty)}` — `fields` are the payload field names, `data` the `key: expr` constant-data entries

### IR

`show ir` prints the term graph that the compiler produces, which is then lowered
to [bytecode](#bytecode).

The text form leaves out the builtin [phantom terms](#builtin-phantom-terms) and
everything that belongs to a file other than the entry file: the `std` prelude
and imported modules. Hiding does not renumber ids. `--all` prints everything.

For this program:

```petal
fn double(x)
  x * 2
let msg = match double(4)
  when 0 -> "zero"
  when n if n > 5 -> "big"
  when _ -> "small"
print(msg)
```

`show ir` prints:

```
=== Constants ===
  c0: 2
  c1: 4
  c2: "zero"
  c3: 5
  c4: "big"
  c5: "small"
  c6: "print"

=== Functions ===
  fn0: double params=["x"] body=block1 captures=[]

=== Blocks ===
block0 [root] regs=178
  t176 r171 = MakeClosure(fn0) [] ; double @1:1
  t177 r172 = Copy [t176] @3:17
  t178 r173 = Constant(4) [] @3:24
  t179 r174 = Call [t177, t178] @3:17
  t188 r175 = Match [t179] -> block2, block3, block5 ; msg @3:11
    arm0: when 0 -> block2
    arm1: when n if block4 -> block3
    arm2: when _ -> block5
  t189 r176 = Copy [t188] @7:7
  t190 r177 = BuiltinCall("print") [t189] @7:1

block2 (parent: t188) regs=1
  t180 r0 = Constant("zero") [] @4:13

block4 (guard for t188 arm1) regs=4
  binds: n=t181:r0
  t182 r1 = Copy [t181] @5:13
  t183 r2 = Constant(5) [] @5:17
  t184 r3 = Gt [t182, t183] @5:13

block3 (parent: t188) regs=2
  binds: n=t185:r0
  t186 r1 = Constant("big") [] @5:22

block5 (parent: t188) regs=1
  t187 r0 = Constant("small") [] @6:13

block1 (body of fn0 double) regs=5
  params: x=t171:r0  self: double=t172:r1
  t173 r2 = Copy [t171] @2:3
  t174 r3 = Constant(2) [] @2:7
  t175 r4 = Mul [t173, t174] @2:3
```

Each term line: `t{id} r{register} = {op} [{inputs}] -> {child_blocks} ; {name} @{line}:{col}`
(id prefixes and span form per
[Shared conventions](#shared-conventions)).

The text form is designed to be read without cross-referencing:

- **Constants are resolved inline** in ops, following the bytecode
  disassembler's convention: `Constant(1)`, `Constant("zero")`,
  `BuiltinCall("print")`, `Error("message")`, `GetField(.x)` /
  `GetFieldOpt(.x)` / `SetField(.x)`, `MethodCall(.dist2)` (plus
  `, hint=Rect` when a class hint is present), `MakeEnumVariant(Shape.circle)`,
  `AllocMap{x, y}` (plus ` class=Rect` for class constructors), and
  `AllocElement(div, props=[width])`.
- **Match arms** print under their `Match` term, one line per arm, with the
  pattern rendered source-like (`0`, `n`, `_`, `[a, ...rest]`, `{x: xx}`,
  `Shape.circle(r)`, `"a" | "b"`), the guard block if any (`if block4`), and
  the body block. Guard blocks are labeled in their own header:
  `(guard for t188 arm1)`.
- **Enums** get a section of their own between Constants and Functions when
  the program declares any, one line per enum: each variant with its payload
  fields in parentheses and its data keys in braces
  (`Op: fight(place, won) {tone} | rest {tone}`).
- **Blocks are listed as a tree**: the root block first, then its descendant
  child blocks depth-first in term order (a match arm's guard block just
  before its body); each function's body-block tree follows as its own
  top-level section, labeled `(body of fn0 double)`.
- **Block headers name their bindings** — params, captures, the self
  reference, and match-pattern variables — with term id and register
  (`params: x=t171:r0  self: double=t172:r1`, `binds: n=t181:r0`). A function
  with [default parameter values](../standard-docs/syntax/default-parameters.md#default-parameter-values)
  adds a `given:` segment — one hidden *was-it-passed* flag per optional
  parameter (`given: b#given=t173:r2`), which the body's first terms branch on
  to decide whether to evaluate the default — and its line in the Functions
  section gains `optional=N`. These
  binding terms are hidden phantoms, so the header is what ties `Copy [t171]`
  to the `x` parameter. A reference to any *other* hidden term is annotated
  inline with its name: `Copy [t162(std::sum)]`.
- **State ops show their identity**: `StateInit(count, key=0x5dff…)` /
  `StateRead(...)` / `StateWrite(...)` carry the state's name and key, so a
  write visibly links to its init. The key identifies the *declaration*; which
  slot it lands in also depends on the runtime call path, which no static dump
  can show (see [Shared conventions](#shared-conventions)).
  A `memo(key)` declaration prints as `StateInit memo(name, key=…)`, and its
  bytecode as `state_init memo` / `state_write init memo`.
- **Phi carry-outs** print as a block footer: `phi-out: t126 -> t120 (x)`
  means "when this block's frame pops, copy `t126`'s value into `t120`'s
  register" (the `Phi` term for `x` in the parent block; see `Block.phi_outs`).
- Every term line with a source span ends with a compact `@line:col`
  location (prefixed with the file's display name for non-entry files, e.g.
  `@std:21:1`).

#### IR JSON

`show ir --json` prints the whole `Program`, phantoms and prelude included. It is
the interchange format that `run --ir` and `lint --ir` load, so it is never
filtered by default. Its schema (0.2), the table of ops, and helpers for walking a
document are in [ir-as-target.md](ir-as-target.md#schema).

One part of `FunctionDef` matters only to a reader of a compiled program.
`optional_params` says how many of `params`, always the last ones, have a default
value (omitted when 0). The default expressions are ordinary terms at the head of
the body block. Each optional parameter has a was-it-passed flag, a binding
phantom named `name#given` that sits in the body block's registers straight after
the parameters, so the block's `param_names` has `params.length +
optional_params` entries. A call writes `true` or `false` into each flag, and
`nil` into the register of a parameter it left out, and the body opens with
`name = if name#given then name else <default> end` for each one.

**Filtered view** (`--json --user-only`): the same shape
with the noise filtered out of the arrays: builtin phantom terms, prelude /
imported-module terms, blocks, and functions, and constants referenced only
by them. Ids are preserved as-is (nothing is renumbered), which is why
`constants.values` becomes an **id-keyed object** here
(`{"0": {"Int": 2}, "6": {"String": "print"}}`) instead of an array;
`source_map.term_spans` and `match_arms` are filtered to the kept terms. The
param/capture/self binding phantoms of user blocks are kept so no kept term
references a missing id. A float constant reads as a number
(`{"Float": 1.7}`, or the string `"NaN"`, `"inf"` or `"-inf"`) rather than the
bit pattern the interchange format carries. One key is added at the top
level: `natives`, every native the entry file's code can reach (directly, or
through a module or prelude function it uses), by name, with its effect row
as the CLI registers it:

```json
"natives": {
  "random": {"kind": "read", "reads": ["rng"], "emits": false, "effect": false,
             "declares": false, "command": false, "probe": false,
             "constant": false, "ticks": false, "contained": false,
             "registered": true, "direct": true}
}
```

`reads` lists input classes (`pointer`, `keyboard`, `clock`, `viewport`,
`host_data`, `rng`, `bindings`, `physics`, `net`, `camera`);
`direct` is false for a native reached only through a module function;
`registered: false` (and no flags) marks a called native no host here
provides. `run --ir` does not load this view.

### Bytecode

`show bytecode` prints the instructions the VM executes: the IR lowered through
the passes that a `run` uses, one section per function. The program's top level is
the root function. [Architecture.md](Architecture.md) says how the
compiler and the VM divide the work.

For `let xs = map([1, 2, 3], fn(x) x * 2 end)`:

```
fn <root>  (176 regs, 0 loop slots)
     0  r170 = const 1
     1  r171 = const 2
     2  r172 = const 3
     3  r173 = list [r170, r171, r172]
     4  r174 = closure f0 caps=[]
     5  r175 = builtin "map" [r173, r174]

fn f0  (4 regs, 0 loop slots)
  params:   r0
     0  r2 = const 2
     1  r3 = r0 * r2
```

`rN` is a register in the function's flat register file and `slotN` a loop-cursor
slot. Constants are written inline (`const 1`, `builtin "map"`). Jump targets
(`jump -> 5`) are indexes in the left-hand column of the same function.

Like `run`, this shows what a script that runs once executes. A host that runs a
script every frame also keeps its static values between runs, which adds a
`static_skip` in front of each run of static instructions and a `static_store`
behind it. `PETAL_POLICY=fast petal show bytecode f.ptl` shows them.

#### Bytecode JSON

`--json` emits `{"functions": [Function]}`, root function first.

**Function**:

| Field | Type | Description |
|-------|------|-------------|
| `fn` | `number \| null` | FunctionId (null for the implicit root function) |
| `name` | `string \| null` | Function name (null for the root and for lambdas) |
| `reg_count` | `number` | Size of the function's flat register file |
| `loop_slots` | `number` | Number of loop-cursor slots the function needs |
| `param_regs` | `number[]` | Registers that receive the parameters, in order, followed by the was-it-passed flag register of each parameter that has a default value |
| `optional_params` | `number` | How many trailing parameters have a default value — the last `optional_params` entries of `param_regs` are their flags (`0` for most functions). The text form prints those registers on a separate `given:` line |
| `capture_regs` | `number[]` | Registers that receive captured values, in capture order |
| `self_ref_reg` | `number \| null` | Register holding the self-reference (recursion), if any |
| `code` | `InstRow[]` | The instruction stream |

**InstRow** — each instruction appears twice, structured for tooling and
rendered for reading:

| Field | Type | Description |
|-------|------|-------------|
| `ip` | `number` | Instruction index within this function (what jump targets refer to) |
| `inst` | `object` | Structured instruction: `{"<Opcode>": {operands}}` |
| `text` | `string` | The disassembled text form of the same instruction |

`inst` is the externally tagged encoding of the instruction enum — one key,
the opcode name, mapping to an object of named operands (the same convention
as a term's `op` in the [IR JSON](#ir-json)):

```json
{
  "ip": 5,
  "inst": { "BuiltinCall": { "dst": 175, "name": 3, "args": [173, 174], "in_place": false } },
  "text": "r175 = builtin \"map\" [r173, r174]"
}
```

Operand encoding:

- Registers are plain numbers (`dst`, `a`, `b`, `src`, `args`, …).
- Constant-table operands (`k`, `name`, `field`, `tag`, `class`, `msg`, …)
  are ConstantId indexes into the program's constant table — the same table
  `show ir --json` emits as `constants`. The `text` form resolves them inline.
- Jump-target operands (`to`, `exit`, `next`, `after`) are `ip` indexes
  within the same function.
- Function operands (`func`) are FunctionIds; state operands (`base`) are
  state keys.
- Optional operands are present as `null` rather than omitted, so each opcode
  has a fixed field set — the one exception to the shared
  [omit-defaults rule](#shared-conventions).

The full instruction set is documented in `core/src/backend/bytecode/isa.rs`.

### Static declarations

`show static` says of every top-level declaration whether it is static, a function
or dynamic. What those mean is in `petal help show` and in
[Static values](../standard-docs/language-guide/static-values.md). For this program:

```petal
let SCALE = tunable(2)
let W = SCALE * 3
fn hd(a, b)
  {a: a, b: b, w: W}
let ROWS = [hd(1, 2), hd(3, 4)]
state counter = 0
let next = counter + 1
let by_sec = [0, 0, 0]
by_sec[1] = 5
print(ROWS, next)
```

```
static    tunable let SCALE  line 1    read only by static code (W)
static    let W              line 2    read by dynamic code (captured by hd)
function  fn hd              line 3    static-pure
static    let ROWS           line 5    read by dynamic code (line 10)
dynamic   state counter      line 6    its initializer is static
dynamic   let next           line 7
            = next reads counter at line 7
            = counter is state, which changes between runs at line 6
dynamic   let by_sec         line 8
            = by_sec is assigned again (a value that is mutated is never kept) at line 9

7 declarations: 3 static (2 read by dynamic code), 1 function (1 static-pure), 3 dynamic
```

The lines under a dynamic declaration are the chain of reasons, one link per
declaration or function crossed. A line that starts with `!` is a warning about
the declaration above it: a `const` that is not constant or cannot be verified
here, or a static value that is not kept.

`--all` includes the declarations of imported modules and of the prelude,
under their module-qualified names (`ui::button`). `--json` emits:

```json
{
  "summary": {"declarations": 7, "static": 3, "static_read_by_dynamic": 2,
              "static_mutated": 0, "functions": 1, "functions_static_pure": 1,
              "dynamic": 3},
  "declarations": [
    {"name": "ROWS", "qualified": "ROWS", "kind": "let", "line": 5, "column": 12,
     "class": "static", "read_by_dynamic": true,
     "readers": [{"kind": "dynamic", "line": 10}],
     "direct_depends_on": ["hd"], "depends_on": ["SCALE", "W", "hd"]},
    {"name": "next", "qualified": "next", "kind": "let", "line": 7, "column": 12,
     "class": "dynamic",
     "reason": [{"subject": "next", "text": "reads counter", "line": 7, "column": 12},
                {"subject": "counter", "text": "is state, which changes between runs",
                 "line": 6, "column": 1}],
     "direct_depends_on": ["counter"], "depends_on": ["counter"]}
  ]
}
```

| Field | Meaning |
|---|---|
| `kind` | `let`, `tunable let` (a setting), `const`, `var`, `state`, `fn`, `class` or `enum` |
| `qualified`, `module` | The module-qualified name (`lib::BASE`; the bare name in the entry file) and the module, absent for the entry file |
| `class` | `static`, `function` or `dynamic` |
| `static_pure` | Functions only |
| `reason` | The chain for a dynamic declaration, or for a function that is not static-pure: `{subject, text, file, line, column}` per link |
| `read_by_dynamic`, `readers` | Static data only. A reader's `kind` is `dynamic`, `capture`, `statement` or `static`. A read by name from a host or a tool is not visible to the compiler and is not counted |
| `mutated_by` | Static data only, present when its value reaches an in-place update |
| `initializer_static` | Plain `state` only: whether the initializer is static |
| `depends_on`, `direct_depends_on` | Every declaration the value can depend on, by qualified name, closed transitively, and the direct ones. A method call depends on every method of that name |

A declaration written `let X = const(…)` also has `const_check`: `constant`,
`not_constant` or `unverified` (the only thing in the way is a native that this
command does not register).

#### Dependency classes

`show static --deps` prints two sets of classes for each function: `may`, what a
call may depend on, and `every call`, what every call that returns normally does.

- Inputs: `CLOCK`, `INPUT`, `VIEWPORT`, `HOST_DATA`, `PHYSICS`, `NET`, `RNG` and
  others.
- The program's own sources of change: `STATE`, `VAR`, `MODULE_VAR`, `ENUM`.
- `UNKNOWN` for what the analysis cannot follow, and `ARG` for a call of a
  function that was passed in.
- What it does: `EFFECT`, `COMMAND`, `EMIT`, `DECLARE`, `TICKS`.
- `CONST` when there is nothing, with `(constant)` after it for a function whose
  calls with static arguments are kept.

Then come the functions whose memo record can never be replayed, with the reason
down to the native. An example is in
[debugging.md](../standard-docs/debugging.md#why-does-this-helper-never-replay-show-static---deps).
`--json` prints
`{functions: [{name, file, line, may, every, constant}], findings: [{name, severity, reason, file, line}]}`.

The command knows the natives of the `petal` binary only. A host asks with its own
natives registered (`Env::dep_classes_report`, `pb_vm_dep_classes_report`; for
static declarations, `Env::static_report`). How the classes are worked out is in
[retained-scene-output.md](retained-scene-output.md#l5-dependency-classes-and-effect-kinds).

### Builtin phantom terms

Every compiled program starts with one phantom term per registered native
function (`t0`, `t1`, …) in the root block: a `Copy` with no inputs whose
`name` is the native's name. They exist for name resolution and for using a
builtin as a value, they are not listed in any block's `terms` array, and
they do not execute. User terms are numbered after them, so the first user
term's id is the number of natives registered, and it moves when a host
registers natives of its own.

In `show ir --json` output (and `show ir --all` text) everything before the
first non-phantom term is a phantom; the default text output and the
`--user-only` JSON view hide them.

[Architecture.md](Architecture.md#native-functions) says how natives
are registered and numbered, and
[ir-as-target.md](ir-as-target.md#binding-phantoms-and-builtins) what
an imported IR document needs of them (nothing, unless it wants a builtin as
a value).
