# Expressions

Part of the [Syntax Overview](overview.md): every expression form, each with
the page that explains it. Almost everything in Petal is an expression: `if`,
`match`, `for` and blocks all evaluate to a value. [Statements](statements.md)
covers declarations, assignment and `import`.

## Blocks

A block is the statement sequence after an opener (`then`, `else`, `do`, an
arm's `->`, a `fn` header): the lines indented under it, or the rest of its
line. It evaluates to its last expression.

## `if` / `else if` / `else`

An expression. `then` introduces each branch, and the whole chain is one
construct (one `end` closes it, when one is written). `else if` on one line
continues the same `if` (the lexer reads the two words as one keyword); `else`
at the end of a line followed by an indented `if` on the next is an `else`
block holding a nested `if`. A line that starts with `else` or `else if`
continues the nearest open `if` at or left of its column.
`elsif` is the deprecated spelling of `else if`. See
[If / Else](../language-guide/control-flow.md#if--else).

```petal
let label = if x > 5 then "big" else "small" end

let color = if line.kind == "add" then GREEN
    else if line.kind == "del" then RED
    else CONTEXT
```

## `match` (pattern matching)

Tests a subject against `when` arms in order and evaluates the first whose
pattern matches. After `->` an arm's body is a statement list that runs to the
next `when` or the end of the match. See
[Pattern Matching](../language-guide/match.md).

```petal
enum Shape
  circle(radius),
  rect(w, h),
  unit,

let shape = Shape.rect(2, 3)

let area = match shape
  when Shape.circle(r)  -> 3 * r * r
  when Shape.rect(w, h) ->
    let a = w * h
    print("rect of {a}")    # rect of 6
    a
  when Shape.unit -> 1
print(area)                     # 6
```

| Pattern | Example | Matches |
|---------|---------|---------|
| wildcard | `_` | anything (no binding) |
| variable | `n` | anything, binds `n` (a bare identifier is always a binding, never a variant) |
| literal | `0`, `-1`, `"hi"`, `true`, `nil` | that value, as `==` would |
| enum variant | `Shape.unit`, `Shape.circle(r)`, `mod.Shape.rect(w, h)` | that variant; one sub-pattern per payload field, `_` to ignore one |
| list | `[head, ...tail]`, `[]`, `[a, b]` | list shape, `...rest` captures the tail |
| record | `{x: a, y: b}` | record with those keys, binding values |
| alternatives | `"a" \| "b"`, `Shape.unit \| Shape.circle(_)` | what any alternative matches; each binds the same names |

A **guard** adds a condition: `when x if x < 0 -> "negative"`. An arm must
have a body (`-> nil` for one that does nothing), and there is no `else` arm:
the arm for everything else is `when _ ->`. The older `when pattern do … end`
arm is still accepted. A match over the variants of one enum must
[cover every variant](../language-guide/match.md#exhaustiveness), and a match in
which [no arm matches](../language-guide/match.md#when-no-arm-matches) is a runtime
error, not `nil`.

## `for` (loop / mapping expression)

```petal
for item in [1, 2, 3] do print(item) end   # statement: side effects only

let squares = for i in range(1, 6) do i * i end
# squares == [1, 4, 9, 16, 25]
```

Iterates over a list or range with `in … do`. As a statement it runs for
side effects only. In value position it collects the last expression of each
iteration into a list. See [Loops](implicit-return-values.md#loops) for what
counts as value position.

Several generators are nested loops in one header, the first outermost; in
value position they collect one flat list
([Several generators](../language-guide/control-flow.md#several-generators)):

```petal
let pairs = for a in [1, 2], b in ["x", "y"] do "{a}{b}" end
# pairs == ["1x", "1y", "2x", "2y"]
```

## `while` (loop)

Statement-only; there is no value-collecting `while` form
([While Loops](../language-guide/control-flow.md#while-loops)):

```petal
while x < 10 do
  x += 1
```

## Lambdas

```petal
let double = fn(x) -> x * 2          # arrow body
let describe = fn(x)                 # block body
  print(x)
  x * 2
let answer = fn -> 42                # no parameters: the list may be dropped
let greet = fn print("hi") end
```

Anonymous functions capture their enclosing scope and have no return-type
annotation. After `fn`, a leading `(` is always read as the parameter list.
See [Lambdas](../language-guide/functions.md#lambdas) and
[Closures](../language-guide/functions.md#closures).

## Calls and named arguments

```petal
fn scale(value, by, offset) value * by + offset end

print(scale(2, 10, 1))                      # 21
print(scale(2, by: 10, offset: 1))          # 21
print(scale(by: 10, offset: 1, value: 2))   # 21
```

An argument may be written `name: value`; positional arguments come first.
Builtins take names too. See
[Named arguments](function-overloading.md#named-arguments), and the
[Builtins Reference](../builtins/index.md) for each builtin's parameter names.

The last argument may be a spread, `f(...args)`, which calls `f` with
arguments that are data: a list supplies them by position, a record by
parameter name (defaults honoured; an unknown or missing name is the error the
written call would give). Any callable takes one, builtins included. See
[Calling with a list or record of arguments](../language-guide/functions.md#calling-with-a-list-or-record-of-arguments).

```petal
fn box(w, h = w) "{w}x{h}" end

print(box(...[3, 4]))    # 3x4
print(box(...{w: 5}))    # 5x5
print(box(2, ...{h: 9})) # 2x9
```

## Collection and access forms

```petal
[1, 2, 3]              # list literal
xs[0]                  # index (zero-based; negative counts from the end)
{name: "Alice"}        # record literal
{...defaults, x: 100}  # record spread (later fields override)
{[key]: 1, x: 100}     # computed key: the field is named by a string expression
person.name            # field access
person?.name           # optional access: nil when the field is absent
```

See [Lists](../language-guide/lists.md), [Records](../language-guide/records.md)
and [Spread](../language-guide/records.md#spread).

## JSX-like elements

```petal
let page = <div class="root">
    <h1>Hello, {name}</h1>
    <ul><li>one</li><li>two</li></ul>
</div>
```

Builds a tree-shaped `element` value for a host to render. Attributes are
`name={expr}` or `name="literal"`, a bare `name` is `name={true}`, and an open
tag may put them on separate lines; `{expr}` embeds a child expression; text
between tags is a string child (whitespace at line breaks collapses, as in
React); `{/* … */}` is a comment anywhere in the children, and so is a line
starting with `/*` (a line starting with `#` is text; one starting with `//`
is a comment in the deprecated spelling); `<Tag />` self-closes. See
[JSX-like Elements](../language-guide/elements.md).
