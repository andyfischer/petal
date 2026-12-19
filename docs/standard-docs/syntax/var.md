# `var`: mutable cells

`var`, `set` and `get`: how to use them, the rules they are built on, and how
they are implemented. This page covers declaring, writing and reading a cell;
[More about `var`](#more-about-var) lists the rest. Related pages: the exported-`var` rule in the
[module system](../modules/exporting.md#an-exported-var-is-read-only-to-importers),
[Provenance](var-rules.md#provenance) for the effect on dataflow queries, and [Inline state](../language-guide/inline-state.md) for
`state var`.

Petal's default binding is a *dataflow* binding: `x = e` rebinds a name to a
new value rather than overwriting a slot, which is what lets the compiler trace
every read back to the value it came from. `var` is the escape hatch for code
that genuinely wants a mutable slot, most often an accumulator written from
inside a callback. One keyword per operation, none implicit:

| | |
|---|---|
| `var x = …` | declare the box |
| `set x = …` | write it |
| `get x` | read it across a function boundary |

Prefer `let`. Reaching for `var` costs the provenance queries (`petal graph`)
that can otherwise answer "what produced this value?" (see
[Provenance](var-rules.md#provenance)).

## Declaring and writing a cell

A loop accumulator does not need a `var`. A `let` rebound inside a `for` or
`while` body keeps its new value after the loop:

```petal
let total = 0
for x in [1, 2, 3] do
  total += x
print(total)   # 6
```

A `var` is for a write that happens inside a function or callback and has to
land in a binding outside it:

```petal
var count = 0
fn tap(n)
  set count += n
tap(1)
tap(2)
print(count)   # 3
```

A `var` binds a *box*, not a value. A function or a closure that mentions the
name shares the same box, so a write from inside one is visible outside. This
is the case `=` cannot express: an `=` inside a function targeting a name
bound outside it is an error ([Cross-function assignment](var-rules.md#cross-function-assignment)).
Reach for `var`/`set` when you meant the write to land, and for `let` when you
meant a new local.

```petal
var score = 0
let doubled = map([1, 2, 3], fn(a)
  if a > 1 then set score += 10 end
  a * 2
)
print(doubled, score)   # [2, 4, 6] 20
```

Each *evaluation* of the declaration makes a new box, so a factory hands out
independent counters:

```petal
fn counter()
  var c = 0
  let bump = fn()
    set c += 1
    get c
  bump
let a = counter()
let b = counter()
print(a(), a(), b())   # 1 2 1
```

A `var` takes a type annotation like any binding (`var total: int = 0`), and
there it constrains every `set` as well as typing every read; see
[Type Annotations](../language-guide/types.md#type-annotations).

## Two write keywords

`=` writes a `let` and errors on a `var`; `set` writes a `var` and errors on
anything else. The rule runs in both directions on purpose, so that `=` never
means two opposite things depending on a declaration that may be far away, and
every write to a cell is visible where it happens.

```petal ignore
let a = 1
var b = 1

a = 2          # fine
set b = 2      # fine

set a = 2      # error: `a` is not a `var`; write `a = ...`
b = 2          # error: `b` is a `var`, which is written with `set b = ...`;
               #   unless a nested function shares `b`, declare it `let b`
```

`set` never declares: an unknown name is an error. It takes field, index and
compound targets (`set r.a = 1`, `set xs[0] = 1`, `set n += 1`).

An exported `var` is readable by importers under every import form and writable
only by the module that declared it. There is deliberately no cross-module
write syntax: `set m.x = 1` would be rooted at a module alias, which is not a
binding, so the owning module exports a function instead. A first-class shared
cell (an OCaml-style `ref` escaping into records and arguments) would give up
the containment invariant and would be its own feature.

Both directions are compile errors, so `petal lint` reports them.

## Reading a cell: `get`

Reading a cell from inside a function is written `get`:

```petal
var hits = 0

fn describe()
  "hits so far: {get hits}"

set hits = 3
print(describe())   # hits so far: 3
```

The reason is timing. A bare name is a *captured snapshot* if it names a
`let`/`state` and a *live cell read* if it names a `var`. A function captures
the ordinary bindings it mentions by value at its own textual position
(`MakeClosure` takes the term carrying the value on that line), so in a script
that re-runs per frame the two answers differ by exactly one frame, a defect
that presents as input lag. `get` makes the live read explicit: a bare name
inside a function body is always a value that cannot change under you, and
anything live says `get`.

- **Required only across a function boundary.** Inside the declaring scope
  there is no snapshot to confuse the read with, so a bare read stays legal,
  which keeps the loop-accumulator idiom (`set out = append(out, x)`) free of
  ceremony.
- **A bare read of an outer `var` inside a function is an error** that asks
  for `get`.
- **An error on a non-`var`,** so `get` in a body always means a cell.
- **Primary position, not a prefix operator,** so postfix applies to the
  contents: `get cfg.w` is `(get cfg).w`, which is what a cell holding a
  record wants.
- **A compound `set x += 1` synthesizes its own `get`**, because that read
  has no source text to annotate.

`get` and `set` are keywords, so neither can name a binding, a function or a
method (`fn Point.get(p)` is a parse error). Like every keyword they can still
be a record key and a field name (`{get: 1}`, `r.get`).

## More about `var`

- [Sharing a cell between functions](var-sharing.md) — Containment, and mutable state shared by several functions.
- [Writing a container in place](var-in-place.md) — What `set xs[i] = v` costs, and how cells are implemented.
- [Assignment rules, capture lag, shadowing and provenance](var-rules.md) — Cross-function assignment, capture lag, lexical shadowing, and what cells do to dataflow queries.
