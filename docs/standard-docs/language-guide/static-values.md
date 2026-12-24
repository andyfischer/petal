# Static values and `const(…)`

A **static value** is a value that is a function of the source text alone: it
reads no `state`, no input, no clock and no host data, so every run of the
program builds the same thing. Petal builds such a value once, keeps it
between runs, and builds it again when an edit changes the source it depends
on. `let NAME = const(e)` is the declaration that says a value must be
static.

```petal
fn tile(name, cost)
  {name: name, cost: cost}

let TILES = const([tile("grass", 1), tile("road", 0), tile("water", 9)])
let COSTS = const(map(TILES, fn(t) -> t.cost))

state frame = 0
frame += 1
print(frame, COSTS)
```

Petal hosts run a script again and again: once per frame in a game or a UI,
once per edit while live coding. Run three times on one stack, the program
above calls `tile` three times in total, not nine: the first run builds
`TILES` and `COSTS`, and the next two read the kept values and jump over the
code that builds them.

This page is the reference for static values as a script author and a host
embedder see them.

- [What is static](#what-is-static)
- [`const(…)`](#const)
- [Built once, kept between runs](#built-once-kept-between-runs)
- [Tools](#tools)
- [`const(…)`, `let` or `state`](#const-let-or-state)

[Static values: hot reload, limits and host natives](static-values-reload.md)
covers what an edit under a running program does to kept values, the values
that cannot be kept, and constant host natives.

## What is static

A value is static when it is built only from:

- literals, and lists and records of static parts;
- operators on static operands;
- other static declarations: a `const(…)`, a `let` that is itself static, a
  setting (`let X = tunable(…)`), an enum's constant data;
- calls of constant builtins (`len`, `map`, `sort`, `sqrt`, the string,
  collection, colour, vector and formatting builtins) with static arguments;
- calls of **static-pure** functions with static arguments. A function is
  static-pure when its body reads no `state`, no `var` but its own, and no
  dynamic native, prints nothing, and calls only static-pure functions.
  `tile` above is one.

Everything else is dynamic: `state` and `var` and anything that reads them,
`random()`, `print`, input, the clock, and every host native the host has not
declared constant. A few rules decide the cases that are less obvious:

| Rule | Example |
|---|---|
| A name that is assigned again is dynamic at every definition. | `xs[i] = v`, `xs = append(xs, v)`, a rebind inside a top-level `if` or loop. |
| A loop, a branch or a `match` is static only as a whole: its inputs and everything inside it. | `let D = if N > 2 then live else 0 end` is dynamic whichever way `N` points. |
| A value that would hold a function is dynamic. | `let HANDLERS = {open: open_file}` |
| A function argument is static only for `map`, `filter`, `reduce`, `sort` and `sort_by`, and only if the function is static-pure. | `apply(double, 2)` is dynamic; `map(XS, double)` is not. |
| A method call is static only if every method of that name is. | One `fn Square.area` that reads `state` makes every `.area()` dynamic. |
| One arity of an overloaded function that is not static-pure makes the whole name not static-pure. | |

The answer never depends on the value of a literal, only on the shape of the
program and the names in it. Editing a number cannot turn a static value
dynamic.

[`petal show static`](#tools) prints the answer for every top-level
declaration of a file, with the reason for each dynamic one.

## `const(…)`

`let NAME = const(expr)` is a `let` whose value must be static. It is
evaluated exactly as the `let` would be: `const` is an
[annotation](annotations.md), a builtin that returns its
argument, and the compiler erases the call. What it adds is a check at
compile time: a `const(…)` that is not static is an error, with the chain of
reasons down to the term that makes it dynamic.

```petal
state clicks = 0

fn label(n)
  "clicked {n}"

let TITLE = const(label(clicks))
```

```text
error: `TITLE` is declared `const` but is not constant
  = TITLE reads clicks at line 7
  = clicks is state, which changes between runs at line 1
 --> [line 7, column 19]
  |
7 | let TITLE = const(label(clicks))
  |                   ^^^^^^^^^^^^^
```

`petal lint` exits non-zero on it and `petal run` does not start. A host
that reloads a script while it is being edited reports the error and keeps
running, with the binding behaving as the `let` it otherwise is.

A plain `let` that happens to be static is kept between runs in the same way.
But it silently stops being kept the day someone adds a `print` to a
constructor or reads the screen size in a helper. `const(…)` turns that into
an error at the declaration instead of a slowdown nobody notices.

The rules:

- **The whole initializer of a top-level `let`.** Anywhere else `const(…)`
  is an error: inside a function, a loop or a branch (only a top-level
  declaration is one value for the life of the program), around part of an
  initializer (`let T = {a: const(x)}`), on a `var` (assigned by definition)
  or a `state` (declare `let X = const(…)` and initialise the state from
  it).

  ```text
  error: `const(…)` checks a top-level `let`; it cannot be used inside a function, loop or block. Drop it here
  ```

- **Never assigned.** `A = …`, `A[i] = …` and `A.f = …` on a `const(…)` are
  an error, with the reason `A is assigned again (a value that is mutated is
  never kept)`.
- **Data, not a function.** `let f = const(fn(x) -> x)` is an error (``is
  declared `const` but is a function, not a constant value; declare it with
  `fn` or `let` ``), and so is a list or record that holds a function.
- **`pub let X = const(…)`** exports it like any binding.
- **Not around a setting.** `let X = const(tunable(4))` is an error: a
  setting of literals is already static, and `tunable` is about who edits
  the value, not about what it depends on. Without the error the `const`
  would hide the setting from hosts.
- **Hoisting** is as for `let`: a `const(…)` whose argument is literals and
  arithmetic is in place before the file's first statement, so a hoisted
  function that reads it can be called from above
  ([Declaration order](functions.md#declaration-order-top-level-fns-are-hoisted)).
- The name `const` is reserved: it cannot name a binding. It can still be a
  record key or a field (`{const: 1}`, `r.const`).
- **Build it without `append`.** A value that may be written in place is
  never kept between runs, and `append` may write into the list it is
  handed. So in `let ALL = const(append(for id in IDS do … end, EXTRA))` the
  comprehension runs on every frame although `ALL` is constant, and the
  compile warns:

  ```
  warning: `ALL` is declared `const`, but part of what builds it is built
  again on every run: the value written on line 3 is handed to `append`, …
  ```

  `concat(for … end, [EXTRA])` and `(for … end) ++ [EXTRA]` build a new list
  and are kept whole. The same warning names a `const(…)` that is itself
  handed to `append` at top level (`let U = const(append(T, x))` warns about
  `T`).

**The `@const` spelling.** `@const let NAME = expr` is another spelling of
`let NAME = const(expr)`, with the same rules: the parser turns it into the
call ([Writing an annotation with `@`](annotations.md#writing-an-annotation-with-)).
On a long table it saves the closing `)` and makes adding or removing the
check a one-line edit:

```petal
@const
pub let KINDS = {
  sedan: {mass: 1200.0, max_speed: 30.0},
  van: {mass: 1800.0, max_speed: 25.0},
}
print(KINDS.van.mass)   # 1800.0
```

**The older spelling.** `const NAME = expr` (and `pub const`) is the same
declaration and still works, with the same rules (`config const` is an
error). It is deprecated: the compile check warns about each one
(`[const-decl-deprecated]`), and `petal migrate` rewrites it to
`let NAME = const(expr)`.

A `const(…)` built from a host's natives is checked by the host, not by
`petal lint`: see [Host natives](static-values-reload.md#host-natives-constant-or-not).

## Built once, kept between runs

A host that runs the script every frame builds each static value on the first
run after a load and keeps it on the stack. Later runs jump over the code
that builds it. Nothing changes in what the program does: it prints, returns,
raises and stores what it would with every value rebuilt on every run.

What is kept:

- **Top-level values** that code running on every run reads: a `const(…)`, a
  static `let`, a static table written inside a call, an enum's constant
  data.
- **Values built inside function bodies** that read nothing of the call: the
  `{kind: "none", ml: 0}` a scanner returns for "nothing here", a colour
  literal built once per cell of a heat map. The first call that reaches the
  code builds the value and every later call loads it. A value that reads a
  parameter, a loop variable, a `state` or a `var` is a value of the call and
  is not kept.

What is not, although it is static:

- **A value that is written to.** `let by_sec = [0, 0, 0]` followed by
  `by_sec[i] = v` is rebuilt on every run, as is a list handed to `append`
  under another name. `show static` marks the second case `! not kept`.
- **A value nothing reads.** An unused `let BAD = XS[7]` still raises at its
  line, on every run. A top-level `assert` runs on every run too.
- **Numbers and other scalars standing alone.** Loading one costs what the
  check would.

**A kept value cannot be changed.** A kept table handed to a function that
writes to its parameter, or edited through an alias, is copied by that write.
The kept value stays as it was built.

```petal
fn grow(xs)
  xs[0] = 99
  xs

let BASE = const([1, 2, 3])
print(BASE, grow(BASE))   # [1, 2, 3] [99, 2, 3]
```

**The one thing a program can tell** is `frozen`, which answers about the
heap object and not the value. A kept table passed to `freeze` is frozen once
and is still frozen at the top of the next run. Rebuilt on every run, it was
a new unfrozen table each time. The same holds for a value kept inside a
function: after `freeze(mk())`, `frozen(mk())` is true.

**Where it is on.** Values are kept under the `fast` and `replay`
run policies, which is what a frame-loop
host runs (petal-sdl, Garden, an embedding engine). They are not kept under
`baseline` and `explain`, or while a host has the per-term trace on. A plain
`petal run` runs the script once and keeps nothing, since there is no second
run to keep a value for. `petal run --runs <n>` runs it `n` times on one
stack the way a host does, with values kept:

```text
$ petal run --runs 3 tiles.ptl
1 [1, 0, 9]
2 [1, 0, 9]
3 [1, 0, 9]
```

`--policy fast-static` turns the cache off, and `--policy fast-fnstatic`
turns off only the values kept inside function bodies. A host does the same
with `Env::set_static_cache(false)` (`pb_vm_set_static_cache` from C). Output
is the same either way, so a difference between the two is a bug in Petal.

## Tools

**`petal show static file.ptl`** lists every top-level declaration as static,
a function (static-pure or not) or dynamic, says who reads each static one,
and gives the chain of reasons for each dynamic one. It compiles the program
and never runs it. A `state` whose initializer is static says so. `--json`
adds each declaration's dependencies.
(`petal help show`)

```text
$ petal show static tiles.ptl
function  fn tile      line 1    static-pure
static    const TILES  line 5    read only by static code (COSTS)
static    const COSTS  line 6    read by dynamic code (line 10)
dynamic   state frame  line 8    its initializer is static
```

**`petal run --report static file.ptl`** holds that answer against a run. While
each static declaration is being evaluated it watches everything a static
value may not depend on (host bindings, host data, output, effects, the
random stream, `state`, a native not registered constant), reports each one
touched, and exits with status 1 if there was one. A finding is nearly always
a native registered `CONST` that is not one. `petal-ui-run` takes the same
flag for a UI script.
(`petal help run`)

```text
static audit: 14 static declarations, 310 native calls under static terms, 1 failure
  LAB_W (app.ptl:784) read the binding `font`: text_width at app.ptl:382
```

A clean run is evidence for the calls that run made, not a proof. The audit
does not see a read of a `var`, or of a value that another statement updates in
place. It does not see a call that is replayed from the memo table either, so
audit with memoization off, which is what `petal run` does by default.
`PETAL_STATIC_AUDIT=watch` in the environment starts every `Env` of the process
with the audit on and prints each finding on stderr: with it, a whole test
suite can be audited without changing a test.

**`petal run --static-only file.ptl`** evaluates only the static top-level
statements and skips the rest, under the same audit. Static code calls only
constant natives, so this builds the constant tables of a game or a panel
from the plain CLI, without its host. With `--report observe` it prints the values
it built.

**`PETAL_STATIC_CHECK=1`** in the environment makes every `Env` of the
process check the values kept inside function bodies instead of trusting
them: the code runs on every call and what it builds is compared with what is
kept. A difference prints `static check failure: …` on stderr and is a bug in
Petal. A value that differs only because the program froze it prints `static
check note: …`. `Env::set_static_check(true)` does the same for one `Env`.

**`petal lint --rules-include=state-as-constant`** reports a plain top-level
`state` that nothing assigns and whose initializer is static, and `--fix`
rewrites it as `let NAME = const(init)`
([Inline state: the `state` keyword](inline-state.md)).

**The language server** shows the classification on hover (`static, kept
between runs`, `dynamic:` with the first reason, `function, static-pure`) and
reports a `const(…)` that is not constant as an error.

**The reload report** names the constants a reload rebuilt and the stale
seeds it left ([above](static-values-reload.md#the-reload-report)).

## `const(…)`, `let` or `state`

| Declare it | When | Built | After an edit to its source |
|---|---|---|---|
| `let X = const(…)` | The value is a table, a palette, a lookup, a set of rules: something that depends only on what is written in the file, and should stay that way. | Once, then kept. | Rebuilt. |
| `let` | Anything else that is computed. A `let` that happens to be static is kept like a `const(…)`, with no error if it stops being static. | Every run, unless it is static. | Rebuilt if it was kept; otherwise it is built every run anyway. |
| `state` | The value changes while the program runs and must be remembered: a score, a cursor, a hover timer. | Once, then it holds whatever was last assigned. | Not rebuilt: an existing slot keeps its value. |

Use `const(…)` for a table you would not want to become slow by accident. Use
`let` for small values and for anything that depends on the frame. Use
[`state`](inline-state.md) only for what the program itself changes.

A `state` that is never assigned is a constant in disguise. It is built once
and then stops following edits to its own source, and each reload reports it
as a stale seed. Declare it `let X = const(…)`; the `state-as-constant` lint finds these
and rewrites them. Keep `state` where a host writes the slot by name, or
where the value is meant to survive a reload.

A value that depends on the screen size, the theme or text measurement is
not static, because the host can change those. Compute it in a `let`, or put
it behind a function the memo can replay.

## See also

- [Inline state: the `state` keyword](inline-state.md): the `state` keyword,
  and [State and hot reload](inline-state.md#state-and-hot-reload).
- [Memo and hot reload](memo.md#memo-and-hot-reload).
- [Embedding](../modules/embedding.md): what a host does to offer its own
  modules and natives.
