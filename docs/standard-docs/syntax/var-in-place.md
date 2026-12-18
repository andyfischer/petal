# Writing a container in place

Part of [`var`: mutable cells](var.md).

## Writing a container in place

`set xs[i] = v`, `set r.f = v` and `set xs = append(xs, v)` change the cell's
own list or record when the cell is its only holder, from any function that
can see the cell; so do `set m[k] = v` and `set m = remove(m, k)` on a
[map](../language-guide/maps.md). A loop can be factored into helpers without changing what it
costs. Values still behave as values: whatever took the contents earlier keeps
what it took, and the next write pays for one copy.

```petal
var xs = [1, 2, 3]
let snap = xs
fn poke()
  set xs[0] = 99
poke()
print(snap, xs)   # [1, 2, 3] [99, 2, 3]
```

`set xs[i] = v` lowers to a `CellRead`, a `SetIndex` on what it read, and a
`CellWrite` of the result. Left at that, every such write copies its whole
container: the read hands the list to a register, so the mutation can never be
its only holder. The two in-place routes of the optimizer do not help, because
both prove a container unique from where it was allocated, and a cell's
contents were allocated in some other function, on some other frame, or in an
earlier run.

So uniqueness is tracked per cell, at run time. The heap keeps an *owned* bit
beside each cell's value, set while the cell is the only holder of its
container, and the compiler picks the accesses that can keep it set:

| Lowered as | Source | What it does |
|---|---|---|
| take, in-place mutation, put | `set xs[i] = v`, `set r.f = v`, `set xs = append(xs, v)` | mutates the cell's own container if the cell owns it, a fresh copy otherwise; either way the cell owns the result |
| peek | `get xs[i]`, `get r.f`, `len(get xs)` | looks into the contents and lets them go; ownership is untouched |
| shared read / write | everything else | hands the contents out, or stores a value something else may hold; clears the bit |

The first write after anything else got hold of the contents pays one copy and
the writes after it pay none, from any function that can see the cell: a
top-level function writing a module-level `var` or `state var`, or a closure
writing an enclosing function's local. Value semantics needs no special case.
`let snap = get xs` is a shared read, so the write after it copies and `snap`
keeps what it saw.

Three limits, all of which fall back to copying rather than to a wrong
answer. Each comes with the habit that avoids it:

- **A call between the read and the write, on a captured or `state` cell.**
  `set xs = append(xs, f(x))` reads `xs`, then runs `f`. When no closure
  captures `xs` and it is no `state var` (a plain `var` that only its own
  function uses), no callee can reach it, and the write stays in place. When
  a closure captures it, or it is a `state var`, `f` might read or write `xs`
  itself, so the write copies. Bind the argument first: `let v = f(x)` then
  `set xs = append(xs, v)`.
- **Inner containers.** `set g[i][j] = v` rewrites `g` in place and copies row
  `i`; `set ps[i].x = v` copies one record. The bit covers the cell's top-level
  container only, since `get g[i]` hands a row out. Keep hot data one level
  deep: parallel flat lists (`xs`, `ys`, `vx`, `vy`) avoid both.
- **A write whose value is read.** A `set` is an expression, and `fn put(i, v)
  set xs[i] = v end` returns the whole list. Called as a statement, that result
  is dropped and the write stays in place; `let ys = put(i, v)` reads it, so
  that write hands the list out and the next one copies. Call a writing
  helper as a statement. Whether the caller uses the result reaches the
  callee at run time, which is also why a
  script whose *last* statement is such a call copies once per run: its value
  is the program's result.

Reading or writing a cell is not a slow path in the VM either. The
straight-line loop retires `CellRead`, `CellWrite` and
`SetIndexInPlace` itself, and hands one to the general executor only when
something outside the script has to hear of it: an open memo scope that did
not create the cell, or the frame gate's fingerprint before a `state var` is
first mutated in a run.

The optimization is on by default, and it stands down while the `explain` trace is recording,
because the trace is a history of values that an in-place write would rewrite.
Three things outside the script read a cell across a write (memo records, the
frame gate, the observation buffer); each is accounted for, so an in-place
write never changes what a program computes, only what it costs. `petal run
--no-opt` turns it off, and `petal bench` reports
the copies a call makes with the optimizer on and off.

## Cells

`var x = e` allocates a cell value, a one-value box in
a heap slab, via a `CellNew` term. Every source-level read of the name lowers
to `CellRead`, every `set` to `CellWrite`.

The binding itself is never rebound. That is the whole mechanism: a `var` never
enters the SSA/phi machinery, which is what makes writes from inside a
conditional, a loop, a function or a closure work. Closure capture needs no
special case either: captures are by value, and the captured value *is* the
cell id, which gives Lua/JS upvalue semantics for free.

`state var` puts the `CellNew` inside the `StateInit` block, so the persisted
slot holds the cell and persistence is automatic. A slot is a declaration plus
the call path that reached it ([Inline state](../language-guide/inline-state.md)),
so there is one cell per slot:

- one per callsite/iteration for a `state var` declared inside a function,
- exactly one for a top-level `state var`, the idiom for shared cross-function
  state, since module scope is a single call path. Holding a `Map` in it gives
  one value per key, which replaces the removed `state(key) var`.
