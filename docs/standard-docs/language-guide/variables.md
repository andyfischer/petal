# Variables

Variables are declared with `let` and can be reassigned:

```petal
let x = 10
let name = "Petal"
x = 20
```

## `var` and `set`

`let` bindings are *dataflow* bindings: `x = 20` above does not overwrite a
slot, it rebinds the name to a new value, and the compiler can trace exactly
which earlier value each read came from. That is the default, and it is what
makes a Petal program readable as a diagram.

A loop accumulator is a `let`. A `let` rebound inside a `for` or `while` body
keeps its new value after the loop:

```petal
let total = 0
for x in [1, 2, 3] do
  total += x
print(total)   # 6
```

Some code genuinely wants a mutable slot instead, most often an accumulator
written from inside a nested function or callback. Declare it `var` and write
it with `set`:

```petal
var count = 0
fn tap(n)
  set count += n
tap(1)
tap(2)
print(count)   # 3
```

A `var` is a box that functions and closures share, so a write from inside one
is visible outside. `=` writes a `let` and `set` writes a `var`; each rejects
the other. Prefer `let`, and reach for `var` when a write has to land in a
binding outside the function that makes it. [`var`: mutable cells](../syntax/var.md)
is the full reference.

## `get`

Inside a function, reading a `var` declared outside it is written `get x`,
and the keyword is required there. A function captures a `let` or `state` by
value where the function is written, while `get` reads the cell's contents
now. See [Reading a cell](../syntax/var.md#reading-a-cell-get).

```petal
var hits = 0

fn describe()
  "hits so far: {get hits}"

set hits = 3
print(describe())   # hits so far: 3
```

## Mutable state shared by several functions

Several functions update the same data by putting it in cells: local `var`s
closed over by nested helpers when the data lives for one call, or a top-level
`var` or `state var` when it lives for the whole program. Writes into a cell's
list, record or [map](maps.md) happen in place. A table that several functions
look things up in and add to is a `state var` (or `var`) holding a map,
written with `set m[k] = v`. See
[Mutable state shared by several functions](../syntax/var-sharing.md#mutable-state-shared-by-several-functions)
and [Writing a container in place](../syntax/var-in-place.md#writing-a-container-in-place).

## Settings: `tunable(…)` — declaring a tuning knob

A top-level `let` whose whole initializer is a `tunable(…)` call is a
**setting**: a value that tools and hosts are meant to adjust.

```petal
let offset = tunable(10)
pub let speed = tunable(4.0, 0, 10)
let mode = tunable("title", options: ["title", "play"])
```

`tunable` returns its first argument, so the binding evaluates exactly as a
plain `let`; what changes is how editors and live-editing hosts treat it.
A setting holds any data. A number can carry a range (`min`, `max`,
`step`), and `options:` lists the allowed values. See
[Settings](../syntax/settings.md) for the rules and for what tools do with
them.

The same settings can be written with the annotation before the
declaration (see [Annotations](annotations.md)); the bounds may be named:

```petal
@tunable let offset = 10
@tunable(0, 10) pub let speed = 4.0
@tunable(min: 0, max: 10, step: 0.5) let gain = 2.0
```

## `const(…)` — a value that must be constant

`let NAME = const(expr)` is a `let` whose value must be **static**: it can
depend on nothing that changes between one run of the program and the next.
It is evaluated exactly as the `let` would be; what `const(…)` adds is a
check.

```petal
fn tile(name, cost)
  {name: name, cost: cost}

let TILES = const([tile("grass", 1), tile("road", 0)])
let COSTS = const(map(TILES, fn(t) -> t.cost))
print(COSTS)
```

A static value is built from literals, lists and records of static parts,
operators, other static declarations, constant builtins (`len`, `map`,
`sort`, `sqrt`, …), and calls of functions that read no `state`, no `var`
but their own, no dynamic native, and print nothing. Anything else is a
compile error that gives the chain of reasons down to the term that makes
the value dynamic:

```text
error: `LAB_W` is declared `const` but is not constant
  = LAB_W calls build_label_w at line 12
  = build_label_w calls text_width, which is not declared constant at line 4
```

`const(…)` means something only as the whole initializer of a top-level
`let` (`pub let` exports it). Anywhere else it is an error: around part of
an initializer, inside a function, on a `var` or a `state`, and around a
setting (`const(tunable(…))`, which is static already). The binding is never
assigned and holds data, not a function. A static top-level value is built
once, kept between runs, and rebuilt when an edit changes the source it
depends on, which a table parked in `state` never is.

The older spelling, `const NAME = expr`, still works and means the same; it
is deprecated (the compile check warns, and `petal migrate` rewrites it).
`@const let NAME = expr` is another spelling of `let NAME = const(expr)`
(see [Annotations](annotations.md)), handy on a long table: no closing `)`.

The full rules, what is kept and when, how a `const(…)` built from a host's
natives is checked, and the tools (`petal show static`, the
`state-as-constant` lint) are in
[Static values and `const(…)`](static-values.md).

## See also

- [`var`, `set` and `get`](../syntax/var.md): mutable cells in full
- [Settings](../syntax/settings.md): `let X = tunable(…)`
- [Static values and `const(…)`](static-values.md)
- [Annotations](annotations.md): the `@` form
