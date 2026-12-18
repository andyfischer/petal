# Control flow you should know before you write anything

## `else if` continues the chain

```petal
fn classify(n)
  if n < 0 then "negative"
  else if n == 0 then "zero"
  else "positive"
```

One chain, one construct: `else if` on one line continues the same `if` and
never opens a nested one. (An `if` on the line *after* `else`, indented under
it, is nested.) `elsif` is the old spelling; write `else if`.

## `for` in value position builds a list

A bare `for` statement runs for side effects and allocates nothing. A `for`
whose value is *used* — assigned, returned, passed as an argument, used as a
record field, or in tail position — collects the last expression of each
iteration into a list.

```petal
let squares = for i in range(1, 6) do i * i end   # [1, 4, 9, 16, 25]

let tasks = [{title: "a", done: true}, {title: "b", done: false}]
let titles = for t in tasks do
  if t.done then continue end                     # `continue` filters
  t.title
```

Inside a collecting loop `continue` filters the iteration out and `break` ends
collection with what was gathered so far. Nested loops give you nested lists.
Both keywords also work with their ordinary meanings in a plain side-effect
`for` and in a `while`, including from inside a nested loop.

The gotcha: a side-effect loop at the *end of a function body* is in tail
position, so it collects. Declare the function `-> nil` if you don't want the
list — that turns the implicit return off, and the loop allocates nothing:

```petal ignore
fn draw_all(items) -> nil
  for it in items do draw(it) end
```

`petal suggest` points these out, and tells `-> nil` from `-> list` by whether
any caller uses the result. Every position that does and does not capture a
loop is listed in [Implicit Return Values](../syntax/implicit-return-values.md).

`while` is statement-only — no collecting form. A `for` that starts a
statement cannot be piped where it stands (a line `for x in xs do x end |>
len()` is a parse error, `Unexpected token: '|>'`); in value position it can
(`let n = for x in xs do x end |> len()`). The `end` matters there: without
it the one-line body runs to the end of the line, so `for x in xs do x |> f()`
pipes each `x`, not the list.

One thing to keep straight: a collecting loop cannot thread an accumulator — its
value is the list of its iterations, not a running total. When you want to carry
a value forward, use a **bare** `for` and rebind, as in
[`let` — the default](bindings.md#let--the-default-and-a-dataflow-edge).

The one place tail position does *not* apply is the top level of a file: a
trailing `for` there runs for side effects and collects nothing, so the
discarded-result lint still fires on `for i in xs do append(a, i) end` written at
module scope — which is the bug it exists to catch.

## `match`

```petal
fn describe(n)
  match n
    when 0 -> "zero"
    when x if x < 0 -> "negative"
    when x -> "positive: {x}"
```

Patterns cover literals, bindings, enum variants (`when Shape.circle(r) ->`), list
destructuring (`when [head, ...tail] ->`), alternatives (`when "a" | "b" ->`) and
guards (`when x if x > 100 ->`).

An arm's body is a statement list, like an `if` branch: write the statements on
the lines under `->`, and the last expression is the arm's value. `break`,
`continue` and `return` work in it as they do in an `if`.

```petal
fn apply(cmd, pos)
  match cmd
    when "left" | "right" ->
      let dx = if cmd == "left" then -1 else 1 end
      pos + dx
    when "home" -> 0
    when _ -> pos
```

The catch-all is `when _ ->` (or `when name ->` if you want the value bound).
There is no `else` arm — `else -> …` is a parse error.

Leave the catch-all out and a value no arm matches is a runtime error, not a
`nil`. When every arm is a variant of one enum, leaving a variant out is a
compile error instead, so prefer no catch-all there: adding a variant to the
enum then points at every match that has to learn about it.

---

Next: [Data: records, classes, enums, and absent fields](data-shapes.md)
