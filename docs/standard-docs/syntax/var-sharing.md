# Sharing a cell between functions

Part of [`var`: mutable cells](var.md).

## Containment

**No expression ever evaluates to a cell.** Reads dereference; there is no
syntax that yields the box. Storing a `var` in a record, passing it to a
function, or printing it all move the *contents* as of that moment. The only
way to share a box is closure capture, which is lexically visible.

```petal
var x = 1
let r = { a: x }
fn bump()
  set x = 2
bump()
print(r, x)   # { a: 1 } 2
```

This invariant keeps the feature small: equality, hashing, `print`,
`value_to_json`, `get_state_json`, the type checker's value domain and
`HostData` need no cell case. Any new name-binding path (imports, for example)
is a place to re-check it; binding kind must travel with the name.

## Mutable state shared by several functions

A `var` is how several functions update the same data. `=` cannot do it, since
a function may not assign a name bound outside itself, and returning a fresh
copy from every helper stops being practical once the data is a handful of
lists that a loop writes thousands of times. Put the data in cells: every
function that can see a cell reads it with `get` and writes it with `set`.

There are two places to put the cells, and the choice is about how long the
data lives.

**For one call: local `var`s and nested functions.** Declare the cells in the
function that owns the work, then the helpers as closures over them, then the
algorithm:

```petal
fn settle(heights: list, passes: int) -> list
  var h = heights
  var moves = 0

  # Move one unit from a to b if a stands at least two higher.
  let level = fn(a, b)
    if get h[a] - get h[b] < 2 then return nil end
    set h[a] -= 1
    set h[b] += 1
    set moves += 1

  for pass in range(0, passes) do
    for i in range(0, len(h) - 1) do
      level(i, i + 1)
      level(i + 1, i)
  print("moves:", moves)
  h

print(settle([6, 0, 0, 2], 8))
```

`settle` is still a pure function of its arguments. Each call makes its own
cells, nothing of them outlives it, and what it returns is an ordinary value.
Its own code reads the cells bare (`len(h)`, and `h` on the last line), so only
the helpers pay for `get`. Prefer this shape whenever the data belongs to one
computation: a solver step, a parser, a layout pass.

**For the whole program: a top-level `var` or `state var`, and top-level
functions.** This is the shape for data that outlives any one call, which in a
script that re-runs every frame means a
[`state var`](../language-guide/inline-state.md):

```petal
state var board = [0, 0, 0, 0]
state var turn = 0

fn mark(i: int)
  if get board[i] != 0 then return nil end
  set board[i] = 1 + get turn % 2
  set turn += 1

mark(2)
mark(2)       # taken: nothing happens
mark(0)
print(board, turn)   # [2, 0, 1, 0] 2
```

Every function reads these cells with `get`, however plain the function, and
module scope reads them bare. A top-level `var` without `state` is made afresh
on each run; `state var` keeps its value across runs. A module can export
either, and importers can read it but not write it
([module system](../modules/exporting.md#an-exported-var-is-read-only-to-importers)).

A plain `state` cannot stand in for the second shape. It persists, but it is
still a dataflow binding, so a function that assigns one gets the same error
as for a `let`:

```petal ignore
state score = 0

fn award(n)
  score = score + n   # error: `score` is bound outside this function
```

Declare it `state var score = 0` and write `set score = get score + n`, or
keep the `state` and have the function return the new value for module scope
to assign. `petal refactor convert-to-var game.ptl --target /score` makes
that conversion for you ([Cross-function assignment](var-rules.md#cross-function-assignment)).

Writes into a cell's container happen in place, so a helper that writes one
element costs one element, not a copy of the list;
[Writing a container in place](var-in-place.md) has the rule and the habits that
keep it so. A physics simulation typically uses both shapes: its solver step
is a function with closures over local cells, and the app around it edits its
`state var`s from top-level functions.
