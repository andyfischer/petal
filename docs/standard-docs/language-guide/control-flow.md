# Control Flow

## If / Else

`if` is an expression that returns a value:

```petal
let x = 10
if x > 5 then
  print("big")
else
  print("small")

# As an expression
let label = if x > 5 then "big" else "small"
```

Chain conditions with `else if`. It continues the same `if`, so the chain is
one construct, with no nested blocks:

```petal
fn classify(n)
  if n < 0 then "negative"
  else if n == 0 then "zero"
  else "positive"

# Reads well for the multi-way branches common in drawer code:
let color = if line.kind == "hunk" then HUNK
  else if line.kind == "add" then GREEN
  else if line.kind == "del" then RED
  else CONTEXT
```

`else if` on one line always continues the chain. To nest an `if` inside an
`else` block instead, put it on the next line, indented under the `else`:

```petal
fn describe(n)
  if n < 0 then
    "negative"
  else
    if n == 0 then print("zero!")
    "not negative"
```

A line that starts with `else` or `else if` continues the nearest open `if`
that starts at or left of its column, which is what lets a one-line chain run
over several lines as `color` does above.

`elsif` is the old spelling of `else if`. It still works; `petal run` and
`petal lint` warn about it, and `petal migrate` rewrites it (`elsif-to-else-if`). Code
from before `else if` was a chain wrote the nested form on one line
(`else if c then … end end`); that now has an `end` too many, and
`petal migrate` fixes it (`else-if-nesting`).

## For Loops

Iterate over lists or ranges:

```petal
for item in [1, 2, 3] do
  print(item)

for i in range(0, 5) do
  print(i)
```

A `key` clause keys the [`state`](state.md) inside each
iteration by an item's identity instead of its position, so it follows the
item when the list reorders ([Keyed loops](inline-state.md#loops)):

```petal ignore
for t in tasks key t.id do
  task_row(t)
```

### For loops as mapping expressions

Used in **value position** a `for` loop evaluates to a **list** built from the
last expression of each iteration. Value position means the loop's value is
used: it is bound to a name, `return`ed, passed as an argument, placed in a
list or record, interpolated, or it is the tail of a function, of an `if`
branch or `match` arm whose value is used, or of another collecting loop.

```petal
let squares = for i in range(1, 6) do
  i * i
# squares == [1, 4, 9, 16, 25]

fn doubled(xs)
  for x in xs do x * 2 end        # the function's tail: [2, 4, 6] for [1, 2, 3]
```

A bare `for` statement runs for its side effects and builds no list. Inside a
collecting loop, `continue` leaves the iteration out and `break` ends
collection with what was gathered so far. A function that ends in a loop run
only for its side effects should be declared `-> nil`, which turns off its
implicit return so the loop builds nothing.

[Implicit Return Values](../syntax/implicit-return-values.md#loops) has the full
rule: every value position, what a collecting loop gathers, and what `-> nil`
changes.

`while` loops are statement-only: they have no collecting expression form.

### Several generators

A `for` header can name more than one `name in iterable`, separated by
commas. It is the nested loops written in one line, the first generator
outermost, and a later iterable may use the names before it:

```petal
for a in [1, 2], b in ["x", "y"] do
  print("{a}{b}")          # 1x, 1y, 2x, 2y

let below = for a in range(3), b in range(a) do [a, b] end
# below == [[1, 0], [2, 0], [2, 1]]
```

In value position it collects **one flat list**, every combination in that
order (a body value that is itself a list stays one element). Each generator
may have its own `key` clause, which can name the generators before it, and
[`state`](state.md) in the body is keyed per generator exactly as in the
hand-written nested loops. `continue` skips the current combination. `break`
is refused in the body (it would end only the innermost generator): write the
loops out nested when you need it.

This is the usual way to build every candidate of a choice, for example every
cell a piece could move to, with [`set_in`](records.md#paths-as-data):

```petal
let board = {cells: [[0, 0], [0, 0]]}
let moves = for r in range(2), c in range(2) do set_in(board, ["cells", r, c], 1) end
print(len(moves))   # 4
```

## While Loops

```petal
let x = 0
while x < 10 do
  print(x)
  x += 1
```

## Break and Continue

`break` exits the loop; `continue` skips to the next iteration.

```petal
for i in range(0, 100) do
  if i == 5 then
    break       # exit the loop
  if i % 2 == 0 then
    continue    # skip to next iteration
  print(i)
```

## See also

- [Implicit return values](../syntax/implicit-return-values.md): loops that collect a list
- [Pattern matching](match.md)
