# Assignment rules, capture lag, shadowing and provenance

Part of [`var`: mutable cells](var.md).

## Cross-function assignment

Assignment to a name bound outside the current function is a compile error at
the assignment site. It applies to every declaration site (module `let`,
module `state`, lambda capture, enclosing fn local) and every syntactic form
(`x =`, `xs[i] =`, `r.f =`).

Such an assignment would create a function-local shadow and silently leave the
outer binding alone. `var`/`set` is exempt: a `set` really does modify the
outer binding, which is the point of the escape hatch.

A rejected assignment is dropped whole, so it leaves no half-compiled
statement behind to cause a second, confusing error.

When fixing such an error, code that was silently shadowing should become a
`let` local, not a `var`; converting it to `var` would start actually mutating
and change behavior. Only intended mutation becomes `var` + `set`.

When the mutation is intended, `petal refactor convert-to-var <file>
--target /name` makes the conversion mechanically: the declaration (a `let`
becomes a `var`, a `state` a `state var`), every `=` (to `set`) and every read
across a function boundary (to `get`), following a `pub` binding into its
importers. It resolves mentions lexically, by the shadowing rules below. See
`petal help refactor`.

## Capture lag

A function reading a `let` that is rebound below it sees the earlier binding.
That is the defined behaviour: the later `let` is a new binding, and the
function reads the one in scope where it was written. Nothing is reported.

A module-level `state` is different. Writing it with `=` does not create a new
binding. It writes the persisted slot, and the *next* run of the file
initialises the name from that slot. So a function above the write reads one
run behind, every run:

```petal ignore
state scroll = 0

fn row_y(r)
  GRID_Y + (r - scroll) * ROW_H   # warning: reads `scroll` one run behind

scroll = scroll + 3
draw_row(row_y(2))                # uses the previous run's `scroll`
```

That is a **warning**, not an error: the program compiles and `petal lint`
exits 0. Pass the value in when you want the current one:

```petal ignore
fn row_y(r, scroll)
  GRID_Y + (r - scroll) * ROW_H
```

A `state` that is never written after the function is fine to capture, which
is the common case.

The compiler warns on a *named* function whose body reads a module
binding that is rebound after the declaration. The diagnostic is reported at
the read and names the rebinding's line; the fix is a parameter. It covers
reactive bindings only:

- **`let` is exempt.** Capturing at the definition is the defined behaviour
  for a `let`: the later `let` is a new binding, and the function above it is
  meant to read the earlier one.
- **Module-level `state` warns.** `x = e` on a `state` does not create a new
  binding; it emits a `StateWrite` into the persisted slot, and the next run
  initialises the name from that slot, so the read really is one run behind.
  A `state` declared inside a function is one slot per call path, is not a
  module binding, and is not scanned.
- **`var`/`state var` are exempt.** A bare outer-cell read is already a hard
  error, and the `get` it demands is a live read that cannot lag.

Two deliberate under-approximations: inline lambdas are exempt (a
`map(xs, fn(a) … end)` callback cannot outlive the statement that made it, and
the author does not control a callback's parameter list, so a warning would be
unfixable), and only module bindings are scanned.

## Lexical shadowing

A `let`/`state` shadows from its own line onward. An assignment that lexically
*precedes* the declaration targets the outer binding and carries out; one after
it is block-local.

```petal
let x = 1
for i in [1, 2, 3] do
  x = 5              # targets the outer x, and reaches it
  let x = i * 10
  x += 1             # body-local
print(x)             # 5
```

Two halves make this work and both are required: the compiler's pre-scan of
the names a block assigns is scope-aware, and
the compiler freezes the value the block carries out at the
declaration. Making the pre-scan lexical alone is worse than no fix at all,
because the value a block carries out is read from its final binding, so the shadowed
local's value would carry out to the outer name.

Without this, a phi hoisted past the block that owns a `let` resolves the name
at the outer level, where it can hit an imported function of the same name
(`std::take`), so every addition to `std` could break user code using that
name as a local.

## Provenance

A cell operand (of a `CellRead`, a `CellWrite`, or a `MakeClosure` capture)
names *which box*, not which value. The backward walk is defined over value
edges only, so it stops at every `CellRead` and reports a `CellFrontier`
carrying the var name, the declaration, the
complete static write set, and `host_writable`. A result with a non-empty
frontier is by definition incomplete, and the return type says so.

- Backward is a *must* question, so may-writes go in the frontier as
  possibilities rather than as edges. Forward is already a *may* question, so
  may-edges (decl → writes, decl → reads, write → reads) belong
  in it.
- Four consumers share the walk: `petal graph` backward (provenance and
  slices), `petal graph` forward (dependents), `petal explain`, and the
  "Caused by:" block of a runtime error.
- `slice` exposes `minimal()` (fallible, byte-identical to cell-free behaviour)
  and `conservative()` (closes over cells to a fixed point). Conservative is
  sufficient in *terms*, not faithful in *order*; neither yields an
  extractable program.
- Dynamic resolution matches on `CellId`, not on the declaration term, since
  one declaration mints a fresh cell per execution (per key, per loop entry,
  per call). With the trace on, `explain` re-roots across the boundary and the
  chain is complete.
