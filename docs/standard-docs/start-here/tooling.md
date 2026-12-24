# The tooling

Petal's compiler is unusually willing to answer questions about your program.
Using it beats reading your own code back to yourself.

## `petal lint` — your fastest feedback

```bash
petal lint app.ptl               # compile + type-check, don't run. exit 1 on any error
petal lint --strict app.ptl      # warnings fail it too — use in CI
petal lint --json app.ptl        # {"ok": true, "warnings": [...]} or a structured error
```

`lint`'s compile check sorts what it finds into errors and warnings. An **error** is a line
that fails whenever it runs, and `lint` exits 1 on it: a call to, or read of,
a name nothing defines, a call whose argument count no overload accepts, a
named argument no parameter has. `petal run` starts with the same check and
does not run a program that has one.

**Warnings** are advice, and exit 0 unless you pass `--strict`: a mismatched
annotation, an unknown type name, a discarded pure call, a call to a function
that could not be hoisted above it. The complete lists are in
Errors and warnings (`petal help lint`).

A name is defined by a declaration in the file, by an import, or by being a
core builtin; no host is consulted. So a script for a graphical host starts
with `import ui`, and it checks clean under the plain CLI even though only that
host can run it. `petal lint --fix app.ptl` adds the import lines a script is
missing. Which names exist (`petal help lint`) says where `lint`
finds each host's package.

With `--json`, every error carries a `phase` naming the stage that rejected
the program, and an `errors[]` array with *every* diagnostic rather than only
the last (Error phases (`petal help lint`)).

## `petal fmt` and `petal lint` — layout and spelling, mechanically

```bash
petal fmt app.ptl            # rewrite in the canonical layout (whitespace only)
petal fmt --check app.ptl    # CI mode: write nothing, exit 1 if it would change
petal lint app.ptl           # report code that has a better spelling; exit 1 if any
petal lint --fix app.ptl     # apply the fixes in place
```

`fmt` has one layout and no options: 2-space indentation and consistent
spacing, with strings, comments and hand-made alignment left alone. `lint`
runs named rules, each with a fix: a `var` that no nested function shares
becomes a `let`, `x = x + e` becomes `x += e`, a cast of a value already of
that type is dropped, an `if`/`else if` chain over literals becomes a `match`.
`petal lint --rules` lists them, and `--fix --verify` proves a rewrite against
the compiled IR before writing it.

The rules also know the spellings that a builtin or an operator already
covers, and fix them where the rewrite is provably the same program
(`petal help lint` has the table):

| Written | Lint says | Rule |
|---|---|---|
| `float(i) * 0.5` (an int beside a float) | `i * 0.5`: the arithmetic converts it | `no-redundant-cast` |
| `set xs[i] = get xs[i] + d` | `set xs[i] += d` | `prefer-compound-assign` |
| `set T = {...get T, rev: get T.rev + 1}` | `set T.rev += 1` | `prefer-field-set` |
| `len(filter(xs, p)) > 0` | `any(xs, p)` | `prefer-any` |
| `clear(BG.r, BG.g, BG.b)`, `draw_line(x1, y1, x2, y2, c.r, c.g, c.b)` | `clear(BG)`, `draw_line(x1, y1, x2, y2, c)`: the draw calls take the colour whole | `prefer-color-arg` |
| `0 - n` | `-n` (`0.0 - x` is reported only: `-0.0` is not `0.0`) | `neg-zero-sub` |
| `let dd = dist` and then only `dd` | read `dist` | `dead-alias` |
| `fn sum(xs) …`, `fn gf(r, k, d) if r == nil then d else field(r, k, d) end` | the builtin is already there | `shadows-builtin`, `reimplements-builtin` |

`/` on two ints truncates. You do not need `float()` on every operand to
guard against it: one float operand makes the arithmetic float, and `petal
lint` warns about a literal `1 / 2`.

One rule is off unless you name it: `petal lint
--rules-include=state-as-constant` reports a top-level `state` that nothing
assigns and whose initializer is constant, and with `--fix` rewrites it to
`let NAME = const(…)`. That is right for a table and wrong for a cell your host writes by
name; put `# petal-lint-ignore state-as-constant` on such a line. See
`fmt` (`petal help fmt`) and `lint` (`petal help lint`).

## `petal suggest` — safe refactors, on request

```bash
petal suggest app.ptl                             # report every kind, write nothing
petal suggest --only named-args --apply app.ptl   # name the arguments of long calls
petal suggest --only types --apply app.ptl        # write the implied type annotations
```

Suggests changes that make a file say more. Three kinds are rewrites: **type
annotations** the program already implies, **named arguments** for calls that
pass three or more by position (`draw_rect(0, 0, 320, 48, PANEL)` becomes
`draw_rect(x: 0, y: 0, w: 320, h: 48, c: PANEL)`), and **return types** for a
function that ends in a loop (`-> nil` or `-> list`, see
[`for` in value position](control-flow-basics.md#for-in-value-position-builds-a-list)). Nothing is written without
`--apply`, and `--apply` proves each change first; it leaves a call alone
rather than guess. The fourth kind, **advice**, is a comment such as "this
looks like a hand-written insertion sort — use `sort` or `sort_by`". It has no
fix attached; read it and decide. What counts as evidence and what each proof
checks are in `petal help suggest`.

## `petal refactor` — refactors that change behaviour

```bash
petal refactor convert-to-var app.ptl --target /score --dry-run   # show the diff
petal refactor convert-to-var app.ptl --target /score             # write it
petal refactor convert-to-var physics.ptl --target step/vx        # a local, by path
```

`lint` and `suggest` keep the program the same. `refactor` is for the
refactor that does not: you have decided a binding should be a mutable cell,
usually because the compiler said "`score` is bound outside this function",
and the change has to be made at every mention. `convert-to-var` rewrites the
declaration (`let` → `var`, `state` → `state var`), every `=` write on it
(→ `set`), and every read inside a nested function (→ `get`). Functions that
mention the binding now see the live value instead of the one captured where
they were written.

`--target` is a path of enclosing declarations ending in the binding: `/score`
for a module-level one, `step/vx` for a local of `step`. Get it wrong and the
error lists the paths it could have meant. Nothing is written unless every
touched file compiles afterwards. Target paths, `pub` bindings and the
refusals are in
`petal help refactor`.

## `petal why` — where did this value come from?

The debugging tool to reach for first. It runs the program and walks back from
a value, showing each step with its real value and its line:

```bash
petal why total app.ptl            # a variable
petal why pay.rate app.ptl         # one inside a function
petal why pay.ptl:12 app.ptl       # whatever line 12 made
petal why "Total 1350" app.ptl     # text the program printed
petal why error app.ptl            # what a failing run failed on
```

It follows calls into the function and parameters out to the caller, so the
answer ends at the line that is wrong. `petal run --why total app.ptl` prints
the program's output too, and `petal test` shows the first steps under each
failed check (`--why` shows all of them). See `petal help why`.

## `petal run --vars` — what was everything set to?

Prints the last value bound to every variable after the run — **including when
the program errors**. Names are function-qualified (`list_row.sel` and a
top-level `sel`), one value per name, so a loop variable shows its final pass.

## `petal affects` — what does this change reach?

`petal affects TAX app.ptl` lists every line whose value could change if `TAX`
did, across the program's files. Nothing is run.

## Static dataflow queries

These do *not* run the program:

| Command | Question |
|---|---|
| `petal graph --term x f.ptl` | What does this value depend on? |
| `petal graph --direction forward --term x f.ptl` | What downstream values does this influence? |
| `petal graph --term a --term b f.ptl` | The subgraph connecting several targets |
| `petal graph --dot f.ptl \| dot -Tpng -o g.png` | Draw the whole dataflow graph |

All of them stop at a `var` cell and report it as a *frontier* entry naming the
cell, its declaration and every `set` that could have supplied the value — one
more reason to prefer `let`
(Cells and the frontier).

## Pipeline dumps

```bash
petal show tokens -e 'let x = 1'      # lexer
petal show ast    -e 'let x = 1 + 2'  # parser
petal show ir     -e 'let x = 1 + 2'  # term graph
petal show bytecode f.ptl             # VM lowering
petal show static f.ptl               # which top-level declarations are static
```

All take `--json`. You mostly need these when a construct isn't parsing the way
you expected — `show ast` settles precedence and continuation arguments in
seconds.

## Determinism, tracing, and the rest

- `petal run --seed 42 f.ptl` (or `PETAL_SEED=42`) makes `random`, `random_int`
  and `choose` replay identically — essential for reproducing a bug.
- `petal run --record-trace out.json f.ptl` saves the trace buffer for
  offline analysis.
- `petal run --report profile f.ptl` prints an instruction/builtin histogram.
- `petal bench f.ptl --fn step` reports what one call of `step` costs:
  instructions, milliseconds, allocations and copies per call, with the
  optimizer on and off.
- `petal ir-equal a.ptl b.ptl` asks whether two files are the *same program*,
  ignoring spans and layout — the check behind refactor verification.

## Editors

`petal lsp` is a language server over stdio: point any LSP-capable editor at
the command `petal lsp` for `.ptl` files and it gets diagnostics (the same ones
`petal lint` prints), hover, completion, go-to-definition, document symbols
and folding. It takes no arguments (`petal help lsp`).

## MCP tools, if you use an AI assistant

`petal mcp` serves the same capabilities to an agent as MCP tools:
`TestSnippet`, `LintSnippet`, `ExplainTerm`, `ShowStage` (tokens / AST / IR /
bytecode), `TraceEmits`, `ProposeEdit`. Point the assistant's MCP config at
`{"command": "petal", "args": ["mcp"]}`. See
`petal help mcp`.

---

Next: [A debugging recipe](debugging-recipe.md)
