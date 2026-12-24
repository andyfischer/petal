# Bindings: `let`, `var`, `state`

This is the part of Petal that has no direct equivalent in most languages, and
it is worth ten minutes up front. There are three binding forms and they answer
three different questions.

## `let` — the default, and a dataflow edge

```petal
let x = 10
x = 20          # rebinds the name; not a write to a slot
```

`x = 20` does not overwrite a cell — it *rebinds the name to a new value*. The
compiler therefore knows exactly which earlier value every read came from, which
is what makes the dataflow tools in [The tooling](tooling.md) work. Use `let` unless
you have a specific reason not to.

Because it is a rebind, an `=` inside a function targeting a name bound outside
it is an **error**, not a silent shadow:

```
Error: `n` is bound outside this function; this assignment creates a local
shadow and does not modify `n`. Use `let` for a new local, return the value,
or — if it really must be mutable — declare it `var n = ...` and write it
with `set n = ...`
```

**A rebind inside a loop or an `if` carries out of it.** This is the rule that
decides how most Petal code is written, so learn it before you reach for
anything else: within one function, `=` reaches the enclosing scope, so an
ordinary accumulator needs no special machinery.

```petal
fn tally(xs)
  let total = 0
  for x in xs do
    total += x             # carries to the next iteration, and out of the loop
  total                    # 6 for [1, 2, 3]

# Threading a value through a loop works the same way — this is how you write
# a simulation step, and why a *bare* `for` is not a dead end.
let flock = [1, 2, 3]
for i in range(0, 3) do
  flock = map(flock, fn(x) -> x * 2)
print(flock)               # [8, 16, 24]
```

The boundary is the **function**, not the block. `=` crossing into a nested
`fn` is the error above; `=` crossing into a `for`, `while`, `if` or `match` arm
in the same function is just a rebind.

## `const(…)` — a top-level table that must stay constant

Write a top-level table, and anything derived from one, as
`let NAME = const(…)`:

```petal
fn tile(name, cost)
  {name: name, cost: cost}

let TILES = const([tile("grass", 1), tile("road", 0)])
let COSTS = const(map(TILES, fn(t) -> t.cost))
print(COSTS)
```

A `let` wrapped in `const(…)` fails to compile if its value could ever differ
between two runs of the same source: if it reads `state` or a `var`, the
screen, the clock, `random()`, or calls a function that does, or one that
prints. The error names the chain (`TILES calls tile`, `tile calls print`),
so a debugging `print` left in a constructor is caught instead of quietly
turning a table into per-frame work. It is top level only, never assigned,
and holds data, not functions. Scalars (`let NODE_W = 140`) gain nothing from
it; use it where the value is a table or is computed. The full rule is in
[`const(…)`](../language-guide/variables.md#const--a-value-that-must-be-constant). Do not
write the older `const NAME = …` declaration in new code: it means the same
and is deprecated.

**Do not park a constant table in `state`** to avoid rebuilding it. A `state`
cell keeps its first value across hot reloads, so the table stops following
your edits. `petal lint --rules-include=state-as-constant` reports these, and
with `--fix` rewrites them to `let NAME = const(…)`.

## `var` / `set` / `get` — the mutable escape hatch

Because of that carry rule, a plain accumulator does **not** need `var`. What
needs `var` is a write from inside a *nested function* — a callback, a closure,
or a recursive helper — which is exactly the case `=` refuses:

```petal
fn count_matching(xs, pred)
  var hits = 0
  forEach(xs, fn(x)
    if pred(x) then set hits += 1 end   # a plain `hits = …` here is an error
  )
  get hits
```

Declare it `var`, and say so at every use:

| | |
|---|---|
| `var x = …` | declare the box |
| `set x = …` | write it |
| `get x` | read it — **required** when the read is inside a function other than the declaring scope |

`get` is required across a function boundary because the two readings differ: a
plain name is captured *by value where the function is written*, and `get` reads
the box *now*. Petal makes you pick, rather than making it depend on a
declaration hundreds of lines away. Forget it and the error tells you exactly
this:

```
Error: `n` is a `var` declared outside this function; write `get n` to read the
cell's current value.
```

Prefer `let`. Every `var` is a place the dataflow story goes dark, and
`petal graph` loses precision there. [`var`: mutable cells](../syntax/var.md) has
the complete rules for [`var` and `set`](../syntax/var.md#declaring-and-writing-a-cell)
and [`get`](../syntax/var.md#reading-a-cell-get), and explains how cells work
underneath.
A `var` only earns its keep when a nested `fn` or lambda reads or writes it.
An accumulator that stays in one function is a `let` rebind, even across
loops and branches:

```petal
let fx = 30
fx += 40
fx += 40
print(fx)   # 110
```

`petal lint` makes this rewrite for you (`var` → `let`, dropping `set`/`get`)
wherever it is safe.

The other direction is a decision, so it is a command you run on one binding:
`petal refactor convert-to-var app.ptl --target step/vx` turns that `let`
into a `var` (or a `state` into a `state var`), puts `set` on every write and
`get` on every read inside a nested function. See
[`petal refactor`](tooling.md#petal-refactor--refactors-that-change-behaviour).

## `state` — persistence across runs

`state` declares a slot that is initialized once and keeps its value across
subsequent runs of the program and across hot reloads. This is what makes a
script that re-runs every frame able to remember anything. This section is
the short version; [Inline state](../language-guide/inline-state.md) is the reference.

```petal
state hits = 0
hits += 1
print(hits)    # 1 on the first run, 2 on the second, ...
```

A host that runs the script every frame keeps the slots between runs. `petal
run` is a single run, so it prints `1` every time and warns that the script
declares state; `petal run --state-storage hits.json app.ptl` keeps the slots
in a file between invocations.

The rule that surprises people: **which slot you get depends on the call path**
— the chain of callsites and loop iterations that reached the declaration. Same
path ⇒ same slot. This is React's `useState`, with the call path standing in for
the component instance.

```petal
fn counter()
  state n = 0
  n += 1
  n
fn left()   counter() end
fn right()  counter() end
print(left(), right())   # 1 1 — two callsites, two independent slots
```

Consequences worth memorizing:

- A helper **cannot** be used to launder shared state — each caller gets its own
  slot. For genuinely shared state use a **top-level `state var`**, where module
  scope is one path so there is exactly one cell.
- A `state` inside a `for` gets one slot per iteration — positional keying, with
  React's un-keyed-list cost when the list reorders. Give the loop a key,
  `for t in tasks key t.id do`, and each item's state (in the body and in
  every function it calls) follows the item instead. The key is relative to
  the loop, must be unique within one run of it, and a removed item's slots
  are dropped with no cleanup code.
- State that is shared on purpose lives in a top-level `state var`, a `Map`
  keyed by id when there is one value per entity; remove an entry when its
  entity goes away. A pure value computed from a key is a `memo(key)`.
  The old keyed form `state(id) x = …` was removed and is a compile error.
- A callback of `map`, `forEach` or `sort_by` keeps its `state` per element,
  like a `for` iteration; `key: "id"` (or `key: fn(x) …`) makes it follow
  the item when the list reorders. A callback of `filter`, `reduce`, `sort`,
  `any`, `all` or `find` may not declare `state`, itself or in anything it
  calls: it is an error, which `petal lint` reports when it can prove it. Use
  `map` or a `for` loop for a value per element, and `reduce`'s accumulator
  for a value carried from one element to the next
  ([Callbacks of `map` and friends](../language-guide/inline-state.md#callbacks-of-map-and-friends)).
- A slot that a run does not reach is dropped when that run ends. A `state`
  behind an `if` that was not taken, or one in a loop iteration for an item that
  is no longer in the list, starts from its initializer the next time it is
  reached.
  To keep a value through runs that do not use it, declare it at the top
  level, outside any condition
  ([Interaction with control flow](../language-guide/inline-state.md#interaction-with-control-flow)).

```petal
state var total = 0                          # one cell for the whole program

fn accumulate(v)
  set total += v
  get total
```

*Every* function reads a module-level `var` with `get`, plain helpers called
from the top level as much as callbacks. Only module scope itself reads the
cell bare, and a bare read inside a function is a compile error.

```petal
state var hp = Map()                         # one entry per entity id

fn health(id, damage)
  set hp[id] = (get hp[id] ?? 100) - damage
  get hp[id]
```

[Inline state](../language-guide/inline-state.md) is the full treatment:
call paths, keys, lifetime, and `state` inside functions and loops.

---

Next: [Values are immutable](immutable-values.md)
