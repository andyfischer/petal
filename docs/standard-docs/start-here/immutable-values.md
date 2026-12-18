# Values are immutable

Lists, records and class instances are values. Nothing mutates in place.

```petal
let nums = [1, 2, 3]
nums = append(nums, 4)      # append returns a NEW list — capture it
print(nums)                 # [1, 2, 3, 4]

let r = {a: 1}
let s = r
r.a = 2
print(r, s)                 # { a: 2 } { a: 1 }
```

`r.a = 2` is a *rebind of `r`* to an updated record, exactly like `r = …`. So a
function that assigns to a field of its parameter updates its own local binding,
not the caller's record. To share one record between writers, declare it `var`
and write it with `set r.a = …`.

## Indexing, and writing to a grid

`xs[i]` reads; `xs[i] = v` writes — and the write is a **rebind of `xs`**, on
exactly the same terms as `r.a = 2`. It nests, which is what makes a 2D board
practical:

```petal
let row = [1, 2, 3]
row[0] = 99                 # row is now [99, 2, 3]

let grid = for r in range(0, 3) do
  for c in range(0, 3) do 0 end
  # a 3x3 of zeros — nested collecting loops
grid[1][2] = 5              # one cell, by row then column
```

Since it is a rebind, the same function-boundary rule applies: a helper cannot
write a grid that its caller holds. When several functions — or a recursive one,
like a flood fill — must all write one board, that is the case `var` exists for,
and `set` takes index targets too:

```petal
var board = for r in range(0, 4) do
  for c in range(0, 4) do 0 end

fn flood(r, c)
  if r < 0 || r > 3 || c < 0 || c > 3 then return nil end
  if get board[r][c] == 1 then return nil end
  set board[r][c] = 1                    # `set` writes an index or a field
  flood(r + 1, c)
  flood(r, c + 1)
  nil
```

Note `get board[r][c]`: `get` binds tighter than `[]` and `.`, so it
dereferences the cell first and indexes the contents — `(get board)[r][c]`,
which is what you want.

## Helpers that write shared data

That flood fill is the general pattern for mutable data that more than one
function writes: the data goes in a cell, and every function that can see the
cell writes it with `set` and reads it with `get`. Where the cell is declared
decides which functions can see it:

- **Data that lives for one call** goes in local `var`s, with the helpers
  nested beside them as closures. The function stays a pure function of its
  arguments, and only the helpers say `get`.
- **Data that outlives the call** goes in a top-level `var` or, in an app that
  re-runs every frame, a `state var`, written by top-level functions. A plain
  `state` will not do: a function cannot write it with `=`.

Writes into a cell's list or record are in place, so moving a loop body into a
helper does not turn each write into a copy. Both shapes, the habits that keep
writes in place (including flat parallel lists for hot loops), and the worked
example in `examples/games/physics-playground` are in
[Mutable state shared by several functions](../syntax/var-sharing.md#mutable-state-shared-by-several-functions).

The classic newcomer bug is dropping the result of a pure call. The compiler
lints it:

```
warning: result of `append` is discarded, so this call does nothing — `append`
returns a new value and never mutates its argument. Capture it, e.g.
`xs = append(xs, …)`.
```

(Old code may write this as `append(@nums, 4)`. That `@` rebind operator was
removed; `petal migrate` rewrites it to `nums = append(nums, 4)`.)

---

Next: [Numbers and strings — the four things that bite](numbers-and-strings.md)
