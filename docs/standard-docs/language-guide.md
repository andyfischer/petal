# Petal Language Guide

This is a user-facing reference for the Petal programming language. It covers all syntax,
types, operators, and features with examples.

For a compact, reference-style map of the whole surface syntax, see
[Syntax Overview](../syntax/overview.md). A few topics have their own pages, and
this guide only summarises them: [`var`, `set` and `get`](../syntax/var.md),
[overloading, named arguments and default parameters](../syntax/function-overloading.md),
[implicit returns and collecting loops](../syntax/implicit-return-values.md), and
the [`state` keyword](../features/inline-state.md). For built-in functions (math,
collections, color, vectors, autodiff, etc.) see [Builtins.md](../Builtins.md);
the everyday ones are in scope everywhere and the domain sets are one
`import` away ([Modules and imports](#modules-and-imports)). For
the `petal` CLI and the IR JSON schema, see [CLI.md](../CLI.md). For the design
philosophy behind the language, see the [README](../../README.md#goals).

## Hello World

```petal
print("hello, world")
```

## Comments

A comment starts with `#` and runs to the end of the line. `/* … */` is a
block comment, which can sit inside a line and nests.

```petal
# a whole-line comment
let speed = 4      # a trailing comment
let area = 3 /* width */ * 2 /* height */
print(speed, area) # 4 6
```

`#!` on the first line is a shebang and is skipped. `//` is the old
line-comment marker: it still works, `petal lint` reports it, and
`petal migrate` rewrites it (`hash-comments`). A `#` directly
followed by a color-shaped word (`#f80`) is an error, because that was a
[color literal](#color-literals) before `#` became the comment marker; put a
space after the `#` to write such a comment.

## Blocks and Indentation

Indentation delimits blocks. A block starts after its opener (`then`, `else`,
`do`, the `->` of a `match` arm, or the header of a `fn`, `class`, `enum` or
`match`) and ends at the first line indented less than its statements:

```petal
fn describe(n)
  if n > 2 then
    print("big")       # in the `if`
    print("really")    # still in the `if`
  print("done")        # after the `if`, still in the function

describe(3)
```

Every statement of a block starts at the same column. Indent with spaces (two
is the convention, and what `petal fmt` writes); a tab in indentation is an
error.

Code on the opener's own line is a one-line body, which runs to the end of the
line:

```petal
fn double(x) x * 2
let label = if double(2) > 3 then "big" else "small"
print(label)   # big
```

`end` closes a block too, and is optional. It is how a one-line body stops
before the end of its line (`if c then 1 else 2 end + 3`), how one holds two
statements (`if c then a; b end`), and how a block is piped onward
(`end |> join(", ")`). On a line of its own it must line up with the line that
opened its block. Code written with an `end` on every block is still valid, and
`petal migrate` removes the ones indentation makes redundant
(`end-lines`). The full rules, and the error messages, are in
[Indentation and Blocks](../syntax/indentation.md).

## Variables

Variables are declared with `let` and can be reassigned:

```petal
let x = 10
let name = "Petal"
x = 20
```

### `var` and `set`

`let` bindings are *dataflow* bindings: `x = 20` above does not overwrite a
slot, it rebinds the name to a new value, and the compiler can trace exactly
which earlier value each read came from. That is the default, and it is what
makes a Petal program readable as a diagram.

Some code genuinely wants a mutable slot instead, most often an accumulator
written from inside a callback. Declare it `var` and write it with `set`:

```petal
var count = 0
for i in [1, 2, 3] do
  set count = count + i
print(count)   # 6
```

A `var` is a box that functions and closures share, so a write from inside one
is visible outside. `=` writes a `let` and `set` writes a `var`; each rejects
the other. Prefer `let`, and reach for `var` when a write has to land in a
binding outside the function that makes it. [`var`: mutable cells](../syntax/var.md)
is the full reference.

### `get`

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

### Mutable state shared by several functions

Several functions update the same data by putting it in cells: local `var`s
closed over by nested helpers when the data lives for one call, or a top-level
`var` or `state var` when it lives for the whole program. Writes into a cell's
list, record or [map](#maps) happen in place. A table that several functions
look things up in and add to is a `state var` (or `var`) holding a map,
written with `set m[k] = v`. See
[Mutable state shared by several functions](../syntax/var.md#mutable-state-shared-by-several-functions)
and [Writing a container in place](../syntax/var.md#writing-a-container-in-place).

### Settings: `tunable(…)` — declaring a tuning knob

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
declaration (see [Annotations](#annotations)); the bounds may be named:

```petal
@tunable let offset = 10
@tunable(0, 10) pub let speed = 4.0
@tunable(min: 0, max: 10, step: 0.5) let gain = 2.0
```

### `const(…)` — a value that must be constant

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
(see [Annotations](#annotations)), handy on a long table: no closing `)`.

The full rules, what is kept and when, how a `const(…)` built from a host's
natives is checked, and the tools (`petal show static`, the
`state-as-constant` lint) are in
[Static values and `const(…)`](../features/static-values.md).

### Annotations

`const`, `tunable` and `rigid` are **annotations**: reserved builtin
functions that return their first argument and change only what the
checker or the tools do with the value. A keyword (`let`, `var`, `state`,
`memo`, `fn`) changes what a program does; an annotation never does.

| Annotation | Checked or used by | Means something |
|---|---|---|
| `const(e)` | the compiler: an error unless `e` is static | as the whole initializer of a top-level `let` |
| `tunable(v, …)` | hosts list a setting; direct manipulation prefers the knob | a top-level `let`'s whole initializer is a setting; anywhere else a hint |
| `rigid(v)` | direct manipulation never moves `v` | anywhere |

The names are reserved: a program cannot bind `const`, `tunable` or
`rigid` as a function, variable, parameter or import alias, so every
reader can recognise the call by its name.

#### Writing an annotation with `@`

On a declaration, an annotation can be written before it with `@`, and
means exactly the call around the whole initializer. The declared value goes
in as the **first argument**, before the annotation's own arguments:

```petal
@tunable(0, 10) let SPEED = 4.0        # let SPEED = tunable(4.0, 0, 10)
@tunable let KICK = 6.0                # let KICK = tunable(6.0)
@tunable(min: 3.0, max: 12.0)
pub let RUN = 7.0                      # pub let RUN = tunable(7.0, min: 3.0, max: 12.0)
@rigid let G = 9.8                     # let G = rigid(9.8)

@const
let KINDS = {
  sedan: {mass: 1200.0, max_speed: 30.0},
  van: {mass: 1800.0, max_speed: 25.0},
}                                      # let KINDS = const({ … })
print(SPEED, KICK, RUN, G, KINDS.van.mass)
```

The two spellings are interchangeable and neither is preferred: the parser
turns the `@` form into the call, so the compiler, the tools and hosts see
the same program. The rules:

- An annotation is `@const`, `@tunable` or `@rigid`, with arguments in
  parentheses when it takes some, and no space after the `@`.
- It goes on the declaration's line or on lines of its own above it
  (comments and blank lines may sit in between), and **before** `pub`.
- It annotates a `let` (and is allowed wherever the call is: `@const` on a
  top-level `let`, `@tunable` and `@rigid` on any `let`). On a `var`,
  `state` or `memo` it means the call there too, with the call's
  diagnostics (`@const var X` is an error, `@tunable var X` a lint finding).
- Stacked annotations apply bottom-up, as the nested calls would:
  `@a @b(1) let X = v` is `let X = a(b(v, 1))`.
- `@` is not an expression, and `@const`, `@tunable` and `@rigid` do not go
  on a `fn`, `class` or `enum`, which take only the compile-time annotation
  `@doc`. Inside an expression, write the call: `apex * rigid(2.0)`.

#### Compile-time annotations

`@doc(…)` and `@module_doc(…)` are **compile-time annotations**: written
like the others, but they do not call anything. The parser reads their
arguments and stores them with the declaration, nothing reaches the compiled
program, and a program with them runs exactly as it does without them (it
compiles to the same IR). Unlike `const`, `tunable` and `rigid`, the names
are not reserved: `let doc = 1` and `doc(x)` stay ordinary code. See
[Documentation](#documentation).

#### Documentation

A comment is a note to whoever maintains the code. **Documentation** is
written with `@doc(…)` before a declaration, and is what tools show: hover
and completion in an editor, generated reference pages, a settings panel's
labels.

```petal
@module_doc("""
Small numeric helpers.
""")

@doc("""
Constrain a value to the range `[lo, hi]`. Three `int` arguments give an
`int`; a `float` argument makes the result a `float`.
""",
  params: {value: "The number to constrain.", lo: "The lower bound.", hi: "The upper bound."},
  returns: "The value, moved into the range.",
  example: """
    limit(15.0, 0.0, 10.0)   # 10.0
    limit(9, 0, 5)           # 5
  """,
  see: ["min", "max"])
pub fn limit(value, lo, hi)
  min(max(value, lo), hi)

@doc("Gravity, in px/s² at 1.0 g.") @tunable(0, 2000) let GRAVITY = 980.0

print(limit(9, 0, 5), GRAVITY)
```

- `@doc` goes before a `fn` (also `pub fn`, a method `fn T.m` and a
  `native fn`), a `class`, an `enum`, or a `let`, `var`, `state` or `memo`,
  on the declaration's line or on lines of its own, and before `pub`. A
  declaration takes at most one. On a binding it stacks with `@tunable`,
  `@const` and `@rigid` in any order; a `fn`, `class` or `enum` takes no
  other annotation.
- `@module_doc` documents the file. It is a statement of its own, before
  every other statement, imports included (comments and blank lines may come
  first), and a file has at most one. `petal fmt` puts a blank line after
  it. A package's documentation is its root module's `@module_doc`.
- The first, positional argument is the **body**, in Markdown; its first
  sentence is the summary. The other arguments are named fields:

  | Field | Takes | Meaning |
  |---|---|---|
  | `params` | a record of strings | One line per parameter, by name. |
  | `returns` | a string | What the function gives back. |
  | `options` | a record of strings | The keys a trailing `style`/`opts` record accepts. |
  | `example` | a string, or a list of strings | Petal source, shown as code (not run). |
  | `see` | a list of strings | Related names (`"lerp"`, `"ui/drag"`). |
  | `deprecated` | a string | What to use instead. |
  | `hidden` | `true` or `false` | Leave the item out of generated reference pages. |
  | `extra` | a record of any literals | Fields for hosts and tools, carried through untouched. |

  `@module_doc` takes the body, `see`, `deprecated`, `hidden` and `extra`.
  Any other field is an error with a suggestion (`param:` → `params:`), or
  the hint to put a tool's own field in `extra: {…}`. A doc with nothing in
  it (`@doc()`, or `@doc` with no parentheses) is an error too: give it the
  text or remove it.
- Every argument is a **literal**: a string, a number, `true`/`false`,
  `nil`, or a list or record of them, so a tool can read the docs without
  running anything. A `"…"` string with a `{…}` interpolation is an error,
  since doc text often names a record (`{x, y}`): write `\{`, or use a raw
  string `"""…"""`, which is the better choice for anything longer than a
  line. A raw string keeps its lines as written; when a doc is displayed,
  the indentation its lines share and a leading or trailing blank line are
  removed, so an `example:` can be indented with the code around it.
- A comment above a declaration is not its documentation, however it is
  written.
- `petal lint` checks docs against the code: a `params:` key that no form of
  the function takes and a `see:` entry that names nothing reachable
  (`doc-params`), a call to an item whose doc says `deprecated:` (`deprecated`,
  with the doc's text), and a package `description` that disagrees with the
  root `@module_doc` (`package-description`). The opt-in `undocumented-pub`
  lists `pub` items with no doc. See [CLI.md](../CLI.md#rules).
- `petal doc <package|module|file>` prints a module's or package's `pub`
  items with their signatures and docs (`--brief` for an index, `--json` for
  tools); see [CLI.md](../CLI.md) (`doc`).
- The API references, [Builtins.md](../Builtins.md), `ui`'s
  [reference.md](../../core-stdlib/ui/docs/reference.md) and bloom's
  [components.md](../../core-stdlib/bloom/docs/components.md), are generated
  from these docs by `npm run reference`. To change one, edit the `@doc` or
  `@module_doc` and regenerate; CI fails when a page is stale.
- An editor shows the doc when hovering a name and beside each completion
  (`petal lsp`), for the builtins too. A program reads a function's doc with
  [`fn_info(f).doc`](../features/function-introspection.md), and a host reads a
  binding's from `static_bindings` (a setting's label).

## Types

Petal has the following value types:

| Type | Examples |
|------|----------|
| `int` | `42`, `-3`, `0` |
| `float` | `3.14`, `-0.5`, `1.0` |
| `bool` | `true`, `false` |
| `string` | `"hello"`, `"world"` |
| `nil` | `nil` |
| `list` | `[1, 2, 3]` |
| `record` | `{name: "Alice", age: 30}` |
| `map` | `Map([[1, "one"], [[2, 3], "pair"]])` (keys of any type; see [Maps](#maps)) |
| `color` | `:ff8800`, `:f80` (desugars to record) |
| an enum | `Color.red`, `Shape.circle(2)` (a variant of a declared [enum](#enums)) |
| `vec2` | `vec2(3.0, 4.0)` (see [Vectors](#vectors)) |
| `vec3` | `vec3(1.0, 2.0, 3.0)` (see [Vectors](#vectors)) |
| a class | `Rect(0, 0, 8, 8)` (a record tagged with its [class](#classes--methods)) |

Use `type(value)` to get the type name as a string at runtime. For a class
instance that is the class's own name (`"Rect"`), not `"record"`, and for a
variant it is its enum's name (`"Color"`).

## Type Annotations

Petal is dynamically typed, but you can *optionally* annotate every binding form
(`let`, `var`, `state`), function and lambda parameters, and a named function's
return type. Annotations are checked at compile time and are **advisory only**: a
mismatch is a warning, never an error, and annotations have no effect at runtime
— with two exceptions, both of which change what is compiled rather than what is
checked: an annotation that pins a method call's receiver to one
[class](#classes--methods), and a return type of **`-> nil`**, which turns off
the function's [implicit return](../syntax/implicit-return-values.md).
Run `petal lint <file>` to see the warnings, or `petal lint --strict` to make
them fail the exit code (see [CLI.md](../CLI.md#lint--check-programs-without-running-them)).

```petal
let count: int = 0
let name: string = "Petal"        # `str` is also accepted for `string`

fn area(r: float) -> float        # `:` before a param type, `->` before the return type
  3.14159 * r * r

fn greet(who: string)             # the return type is optional
  print("Hello, {who}!")

# Typed and un-annotated code mix freely — an omitted annotation is inferred
# where possible, otherwise treated as `any` (which suppresses checking).
fn scale(v, factor: float) -> float
  v * factor

let double = fn(n: int) -> n * 2  # lambda params take annotations too
```

A lambda's `->` already introduces its body, so a lambda has **no** return-type
annotation — write `fn(n: int) -> n * 2`, not `fn(n: int) -> int -> n * 2`.

**Cells and reactive bindings.** `var` and `state` take the same `: type` slot,
and it means more there than on a `let`:

```petal
var total: int = 0
set total = "oops"        # warning: `total` declared `int` but assigned `string`

state count: int = 0
state var seen: list = []
state var by_id: map = Map()
```

A `var` is a heap cell and a `state` is a reactive binding, so their initializers
say nothing about what a *later* read observes — a `set` or the next frame can
replace the value from anywhere. Un-annotated, both read as `any`, and the
checker stays quiet about them. An annotation is what makes them checkable: it
types every read *and* constrains every write, wherever the write is.

The type names are the ones `type(value)` reports, written lowercase: `nil`,
`bool`, `int`, `float`, `string` (alias `str`), `list`, `record`, `map`, `function`,
`enum`, `vec2`, `vec3`, `f64_array`, `element`, `symbol`, `handle` —
plus two that no value ever reports: `any`, the dynamic escape hatch, and
`num`, meaning **`int` or `float`**. They are recognized only in type position,
so `int`, `float`, and `str` remain callable as the cast builtins everywhere
else.

Write `num` for a slot that genuinely takes either numeric width — the common
case, since arithmetic accepts both. It is what the built-in `Rect` declares
for its edges, which are ints in pixel layout and floats in sub-pixel layout:

```petal
fn scale_by(v: num, factor: num) -> num
  v * factor

scale_by(3, 2)        # ok
scale_by(3.5, 2)      # ok
scale_by("3", 2)      # warning: argument 1 to `scale_by`: expected `num`, found `string`
```

The name of any [class](#classes--methods) — declared or built in — is a type
name too, anywhere in the file that declares it (a class declaration is
hoisted) and in any file that imports it. So is the name of any
[enum](#the-enums-name-as-a-type): `k: Kind` is a variant of `Kind`, where the
lowercase `enum` is a variant of any enum. These names are reserved: a class
or an enum may not take one of the lowercase built-in type names above.

**Nullable types.** Add `?` to any type name to also allow `nil`: `int?` is
"an `int` or `nil`", `Rect?` a `Rect` or `nil`. Write it wherever a type goes —
parameters, return types, `let`, `var`, `state` and class fields. It is the
honest annotation for the slots where `nil` means "absent":

```petal
fn plural(n: int, one: string, many: string? = nil) -> string
  if n == 1 then "1 {one}" else "{n} {many ?? one ++ "s"}" end

fn lookup(k: string) -> record?        # a record, or nil when there is none
  if k == "" then return nil end
  {key: k}

class Val
  code: string,
  lit: int?,                            # nil unless the value is a literal

state var hud: record? = nil            # "not built yet"
```

`nil` and a `T` both fill a `T?` slot; anything that would not fill `T` still
warns (`plural(3, "mouse", 2)` → ``expected `string?`, found `int` ``).

**Nothing checks where nil can flow yet.** A `T?` value is accepted wherever a
`T` is, without a warning, and a field read on a `Rect?` is checked as on a
`Rect` — so `-> record?` documents and constrains the *non-nil* values, but
does not make you test for `nil` before you use one. (A later phase may add
that; see [docs/proposals/nullable-types.md](../proposals/nullable-types.md).)
Locals made by `??` and `?.` need no annotation: annotate the boundary —
parameters, returns, fields and `state` — not the locals.

`-> T?` is **not** `-> nil`: only `-> nil` turns off the implicit return, and
`-> int?` keeps the tail as the value. `nil?` is just `nil` and `any?` just
`any` (both warn); a type takes one `?` only (`int??` is a parse error); and
since `Foo?` in type position means a nullable `Foo`, a class or enum may not
be named with a trailing `?`.

A type is a single bare name. There are no parameterized types (`list<int>`),
arrow types, structural record types, or user-defined aliases — `list` and
`record` are opaque, which is why a write through a field or index
(`set r.a = …`, `xs[0] = …`) is never checked against an element type.

**Assignability.** An `int` may be used where a `float` is expected (the same
promotion arithmetic already does), but the reverse is not allowed — there is no
implicit casting. Cross types explicitly with `int()`, `float()`, or `str()`:

```petal
let n: int = 3.9          # warning: `n` declared `int` but assigned `float`
let n: int = int(3.9)     # ok — explicit cast, n is 3
let x: float = 5          # ok — int promotes to float
```

`num` widens but never narrows: an `int` and a `float` both satisfy a
`num` slot, and a `num` satisfies neither `int` nor `float` without an explicit
cast — otherwise accepting one would be the implicit truncation the rule above
forbids.

```petal
fn width(r: Rect) -> num
  r.w                     # ok — a rect edge is a num

fn pixels(n: int) n end
fn place(x: num)
  pixels(x)               # warning: argument 1 to `pixels`: expected `int`, found `num`
  pixels(int(x))          # ok — explicit cast
```

`any` on either side of a check is always compatible, so a value flowing in from
un-annotated (dynamic) code is trusted. Unrecognized type names are kept as
written and reported too — `let x: banana = 5` warns `unknown type name
\`banana\`` rather than failing to compile.

**Calls through a binding.** A parameter annotation travels with the function,
not just with its name, so calling one through a binding is checked the same way
a direct call is:

```petal
let double = fn(n: int) -> n * 2
double("hi")              # warning: argument 1 to `double`: expected `int`, found `string`

fn greet(who: string)
  print("Hello, {who}!")
let hello = greet
hello(7)                  # warning: argument 1 to `hello`: expected `string`, found `int`
```

Re-assigning the binding drops what was known about it — the slot holds a
different function now. A function that merely *arrives* as an argument
(`fn apply(f, x) f(x)`) is unknown, and unknown callables are never checked.

**Argument counts.** A call that no declaration can accept is an **error**,
not a warning: Petal [overloads by arity](../syntax/function-overloading.md), so
such a call cannot resolve at runtime. `petal lint` reports it without running
the program and exits non-zero:

```petal
fn f(a, b)
  a
f(1)            # error: `f` expects 2 arguments, got 1

class Point
  x: int,
  y: int,
Point(1)        # error: `Point` expects 2 arguments, got 1
```

Every declared arity counts as a candidate — with `fn f(a)` and `fn f(a, b)`
both declared, `f(1, 2, 3)` reports `` `f` expects 1 or 2 arguments, got 3 ``.
Methods are checked the same way, counted as the call site writes them (the
receiver is not one of them): with `fn Point.shift(p: Point, dx: int)`,
`p.shift()` reports `` method `Point.shift` expects 1 argument, got 0 ``.
Builtins are checked against their declared signatures too (`len(1, 2, 3)` is
`` `len` expects 1 argument, got 3 ``); only the variadic ones, such as
`print`, take any count.

Inference is deliberately shallow and local (literals and the signatures of
called functions); anything else infers `any` and so reports nothing. The pass
prefers missing a mismatch to inventing one.

## Arithmetic

```petal
let a = 10 + 3    # 13
let b = 10 - 3    # 7
let c = 10 * 3    # 30
let d = 10 / 3    # 3
let e = 10 % 3    # 1
let f = -a        # -13
```

Float arithmetic works the same way. Mixed int/float operations promote to float.

Integer arithmetic is checked: a result outside the 64-bit range
(`9223372036854775807 + 1`, `-x` or `abs(x)` for the smallest integer) is a
runtime error, never a silent wraparound. Division and `%` truncate toward
zero (`-7 % 3` is `-1`), and dividing by zero is an error.

There are no bit operators; the bit operations are builtins on ints:
`bit_and`, `bit_or`, `bit_xor`, `bit_not`, `bit_shl` and `bit_shr`
(`bit_and(mask, bit_shl(1, 3)) != 0` tests bit 3). A shift drops the bits
it pushes out rather than raising an overflow error.

Float results are the same on every platform: `+ - * /` and `sqrt` are
exact by IEEE 754, and the transcendental builtins (`sin`, `exp`, `pow`,
...) use one portable implementation rather than the platform's math
library, so a replay or a state hash agrees between a native host and a
WASM one.

### Vectors

`vec2(x, y)` and `vec3(x, y, z)` are built-in vector values with float
components. The arithmetic operators work on them directly: `+ - * /` between
two vectors of the same kind is component-wise, a number on either side of
`+ - *` (or on the right of `/`) applies to every component, and `-v` negates.
Components read as fields.

```petal
import vec2
let p = vec3(1.0, 2.0, 3.0)
let v = vec3(0.5, 0.0, -1.0)
print(p + v * 2)     # vec3(2.0, 2.0, 1.0)
print(-p)            # vec3(-1.0, -2.0, -3.0)
print(p.x + p.z)     # 4.0
print(p == vec3(1.0, 2.0, 3.0))   # true
```

`mag`, `distance`, `normalize`, `dot`, `limit` and `lerp` take either kind;
`cross` is 3D and `rotate` 2D. A number divides a vector too (`1.0 / v`).
The math builtins that GLSL applies per component do the same on a vector,
with a number standing for every component: `floor(v)`, `pow(v, 2.2)`,
`min(v, w)`, `clamp(v, 0.0, 1.0)`, `smoothstep(0.0, 1.0, v)`, and `abs`,
`sign`, `ceil`, `round`, `fract`, `sqrt`, `exp`, `log` and the trigonometry.
`vec2(s)` and `vec3(s)` repeat one number, and `vec3(v, z)` extends a
`vec2`. See [Builtins.md](../Builtins.md#vec2).
A `vec2` is stored inline, while a `vec3` is a small immutable heap object —
three f64s do not fit in a value slot — so it costs an allocation to make but
otherwise behaves as a plain value. The one visible difference: a zero `vec2`
is falsy, whereas every `vec3` is truthy (like a record).

### Compound Assignment

```petal
let x = 10
x += 5   # x is now 15
x -= 3   # x is now 12
x *= 2   # x is now 24
x /= 4   # x is now 6
x %= 4   # x is now 2

let s = "pe"
s ++= "tal"       # "petal" — also works on lists: xs ++= [4]
let port = nil
port ??= 8080     # 8080 — assigns only when the value is nil
```

Each `x op= e` is exactly `x = x op e`: a rebind of a `let`, or with `set`, a
write to a `var` (`set count += 1`).

## String Operations

### Concatenation

Use `++` to concatenate strings:

```petal
let greeting = "hello" ++ " " ++ "world"
```

### String Interpolation

Use `{}` inside strings to embed expressions:

```petal
let name = "Petal"
print("hello, {name}!")
print("2 + 2 = {2 + 2}")
```

A nested string inside a hole may be written bare or backslash-escaped; both
spellings mean the same thing:

```petal
print("{if name == "" then "anon" else name end}")
print("{if name == \"\" then \"anon\" else name end}")
```

Such a nested string has to close on the same line it opened on. Without that
rule a stray quote silently swallows the rest of the file, and the error surfaces
far from its cause.

For a literal brace, escape it or use a raw string:

```petal
print("\{" ++ name ++ "\}")   # {Petal}
print("""{""" ++ name ++ """}""")
```

A bare `"{"` is a parse error — the brace opens a hole, so the quote that was
meant to close the string opens a nested one instead.

### Raw (triple-quoted) strings

Use `"""..."""` for a raw, multi-line string. The contents are captured
verbatim: `{` and `}` are literal (no interpolation), backslashes are not
treated as escapes, and raw newlines are allowed. This is handy for embedding
source code or any text full of braces and quotes:

```petal
let src = """
    fn step(input)
        str(input) ++ "!"
    step
"""
```

Ordinary double-quoted strings may also span multiple lines, but a `{` inside
them starts an interpolation hole — use a raw string when you want braces to be
literal. (A string nested *inside* a hole is the one exception: it must close on
the line it opened on.)

Write a regular expression as a raw string. In a double-quoted string a
quantifier opens a hole (`"\\d{1,2}"` is a parse error, and `"\\d{4}"`
silently inserts the number 4), and every backslash has to be doubled. In a raw
string the pattern reads as it does everywhere else:

```petal
let date = """^\d{4}-\d{1,2}-\d{1,2}$"""
```

`petal lint` reports a hole that holds only a number (`quantifier-hole`).

### String Builtins

```petal
len("hello")          # 5
split("a,b,c", ",")   # ["a", "b", "c"]
join(["a", "b"], ",")  # "a,b"
contains("hello", "ell")  # true
reverse("hello")       # "olleh"
slice("hello", 1, 3)   # "el"
index_of("hello", "l") # 2
```

### Characters and Offsets

A string position counts **characters** (Unicode code points), never bytes.
`len`, `slice`, `index_of` and indexing all use that one unit, so they compose:

```petal
let name = "Óscar Delgado"
print(len(name))                         # 13
print(name[0])                           # Ó
print(name[-1])                          # o
print(slice(name, 0, index_of(name, " ")))  # Óscar
```

`s[i]` gives a one-character string. As with a list, a negative index counts
from the end and an index out of range is an error; `char_at(s, i)` gives `""`
instead. `for c in chars(s)` visits each character in turn.

These are constant-time on ASCII text. On a string with non-ASCII characters
they walk to the position, resuming from the previous one, so reading a string
front to back stays linear.

When you do need the encoded size, for a wire format or a storage limit,
`byte_len(s)` and `byte_slice(s, start, end)` count UTF-8 bytes. See
[String offsets](../Builtins.md#string-offsets) for every builtin that takes or
returns a position.

## Comparison and Logical Operators

```petal
# Comparisons (return bool)
x == y    x != y
x < y     x <= y
x > y     x >= y

# Logical operators (short-circuit)
a && b    # true if both true
a || b    # true if either true
!a        # negation
```

`==` compares by value. Lists, records and enum variants are equal when their
contents are (`{a: 1, b: 2} == {b: 2, a: 1}` is `true`; a class instance only
equals an instance of the same class), and functions are equal only to
themselves. Numbers compare exactly across int and float: `2 == 2.0` is `true`,
but a large integer is never equal to a float it merely rounds to
(`9007199254740993 == 9007199254740992.0` is `false`). NaN is unordered: every comparison with it,
including `NaN == NaN`, is `false` (and `sort` puts NaNs last).

Values that are `==` are the same key everywhere keys matter — a
[map](#maps) and `memo(key)` included — so `memo({id: 1})` finds the same entry
each run, and `m[2]` and `m[2.0]` read one map entry.

## Control Flow

### If / Else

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

`elsif` is the old spelling of `else if`. It still works; `petal lint`
reports it and `petal migrate` rewrites it (`elsif-to-else-if`). Code
from before `else if` was a chain wrote the nested form on one line
(`else if c then … end end`); that now has an `end` too many, and
`petal migrate` fixes it (`else-if-nesting`).

### For Loops

Iterate over lists or ranges:

```petal
for item in [1, 2, 3] do
  print(item)

for i in range(0, 5) do
  print(i)
```

A `key` clause keys the [`state`](#state) inside each
iteration by an item's identity instead of its position, so it follows the
item when the list reorders ([Keyed loops](../features/inline-state.md#loops)):

```petal ignore
for t in tasks key t.id do
  task_row(t)
```

#### For loops as mapping expressions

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

#### Several generators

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
[`state`](#state) in the body is keyed per generator exactly as in the
hand-written nested loops. `continue` skips the current combination. `break`
is refused in the body (it would end only the innermost generator): write the
loops out nested when you need it.

This is the usual way to build every candidate of a choice, for example every
cell a piece could move to, with [`set_in`](#paths-as-data):

```petal
let board = {cells: [[0, 0], [0, 0]]}
let moves = for r in range(2), c in range(2) do set_in(board, ["cells", r, c], 1) end
print(len(moves))   # 4
```

### While Loops

```petal
let x = 0
while x < 10 do
  print(x)
  x += 1
```

### Break and Continue

`break` exits the loop; `continue` skips to the next iteration.

```petal
for i in range(0, 100) do
  if i == 5 then
    break       # exit the loop
  if i % 2 == 0 then
    continue    # skip to next iteration
  print(i)
```

## Functions

Functions are declared with `fn`. The last expression is the implicit return value:

```petal
fn add(a, b)
  a + b

print(add(2, 3))  # 5
```

The implicit return reaches into a trailing `if`, `match` or `for`, and a
function declared `-> nil` has none at all — see
[Implicit Return Values](../syntax/implicit-return-values.md) for the whole rule.

Use `return` for early exit:

```petal
fn abs(x)
  if x < 0 then
    return -x
  x
```

### Named Arguments

An argument may be written `name: value`, binding it to the parameter of that
name rather than to its position. Positional arguments come first. Lambdas,
methods and builtins take names too.

```petal
fn scale(value, by, offset)
  value * by + offset

print(scale(2, by: 10, offset: 1))    # 21
print(scale(by: 10, offset: 1, value: 2))  # 21
```

See [Named arguments](../syntax/function-overloading.md#named-arguments) for the
rules, the errors, and how names work on builtins.

### Default Parameter Values

A parameter may be given a default with `= expression`. A call that leaves the
argument out gets the default, and a later parameter can be reached by naming
it. The default is evaluated on every call that omits the argument, never once
at declaration, and it may use the parameters declared before it.

```petal
fn greet(name, greeting = "Hello", punct = "!")
  "{greeting}, {name}{punct}"

print(greet("Ada"))                  # Hello, Ada!
print(greet("Ada", "Hi"))            # Hi, Ada!
print(greet("Ada", punct: "?"))      # Hello, Ada?
```

See [Default parameter values](../syntax/function-overloading.md#default-parameter-values)
for the full rules.

### Calling with a list or record of arguments

`f(...args)` calls `f` with arguments that are data. What `args` holds
decides how they bind:

- a **list** supplies arguments **by position** — `f(...[1, 2])` is `f(1, 2)`;
- a **record** supplies arguments **by parameter name** —
  `f(...{b: 2, a: 1})` is `f(a: 1, b: 2)`.

```petal
fn toll(id: string, cents: int = 5, note = "none")
  "{id}: {cents} ({note})"

print(toll(...["bridge", 25]))                # bridge: 25 (none)
print(toll(...{id: "bridge", note: "peak"}))  # bridge: 5 (peak)

let request = {id: "tunnel", cents: 40}
print(toll(...request))                       # tunnel: 40 (none)
```

Positional arguments may come first, and the spread is always the last
argument: `toll("bridge", ...rest)`. A list then continues the positions and a
record names the parameters that are left. A named argument cannot be written
beside a spread — put it in the record (`toll(...{...request, note: "x"})`).

The call is the one that would have been written out, so everything about a
call holds:

- **Defaults are honoured.** A parameter with a
  [default](#default-parameter-values) may be left out of the record or off
  the end of the list.
- **The errors are the written call's**, and each names what is wrong:
  a key that is no parameter is `toll() has no parameter named 'sents'`, a
  required parameter left out is `toll() is missing a value for parameter
  'id'`, a parameter given by position and again by name is `toll() got
  multiple values for parameter 'id'`, and a list that is too long is
  `toll() expects 1-3 arguments, got 4`. A record with an unknown key is an
  error rather than being ignored: filter it first if the data is loose.
- **Anything callable takes one**: a `fn`, a lambda or closure held in a
  variable or a record field, a module's function (`lib.scale(...args)`), an
  [overloaded](../syntax/function-overloading.md) function (the list's length, or the
  record's keys, pick the variant), a class constructor (`Rect(...{w: 3, h:
  4})`), a method (`r.grow(...{by: 2})` — the receiver is still the first
  argument), and a builtin, which binds a record against the parameter names
  its [reference entry](../Builtins.md) shows (`clamp(...{value: 15, lo: 0, hi:
  10})`). The variadic builtins (`print`, `format`) take a list and refuse a
  record, as they refuse a named argument.
- Spreading anything but a list or a record is an error (`A spread argument
  (...) must be a list (arguments by position) or a record (arguments by
  parameter name), got int`).

Together with [`fn_info`](../Builtins.md#fn_info), which reports a function's
parameters as data, this makes a table of functions callable from data — a
command bus, or the tools an agent may call — with each one declared once:

```petal
fn toll(id: string, cents: int = 5)
  "toll on {id} is {cents}"
fn close(id: string)
  "{id} closed"

let tools = {toll: toll, close: close}

fn call_tool(name, args)
  let f = tools[name] ?? nil
  if f == nil then return "no tool named {name}" end
  # The declaration is the schema: reject a key it does not have.
  let known = fn_info(f).params.map(fn(p) -> p.name)
  for key in keys(args) do
    if !contains(known, key) then return "{name} has no parameter {key}" end
  f(...args)

print(call_tool("toll", {id: "bridge", cents: 25}))  # toll on bridge is 25
print(call_tool("close", {id: "tunnel"}))            # tunnel closed
print(call_tool("close", {name: "tunnel"}))          # close has no parameter name
```

`petal lint` does not look inside a spread: what the call binds is known only
when it runs.

### Recursion

```petal
fn factorial(n)
  if n <= 1 then 1
  else n * factorial(n - 1)
```

Calls may nest 20,000 deep (5,000 on the way to a `state`). A recursion that goes deeper, usually one that never reaches
its base case, stops with an error rather than running out of memory:

```
Error: Stack overflow: more than 20000 nested calls. A recursive function that never reaches its base case causes this; if the recursion is meant to be this deep, rewrite it as a loop [line 1, column 13]
  |
1 | fn f(n) 1 + f(n + 1) end
  |             ^^^^^^^^
Stack trace:
  in f() [line 1, column 13]
  ... previous line repeated 19997 more times
  in f() [line 2, column 7]
```

A function that recurses through a callback (`map(xs, fn(x) -> walk(x))`) has
a lower limit, because each callback level also uses the native stack. The
limit is a native-stack budget, not a count, so it varies with the build and
the shape of the call: a release build stops a one-element `map` recursion at
256 levels with `Stack overflow: callbacks nested 256 deep`, and a debug build
at 29 (measured 16 October 2026). A tree walk is fine. A recursion as deep as a list is long is not, so write that one as a
loop.

### Declaration order: top-level `fn`s are hoisted

A top-level `fn` is usable **above** where it is written, so declaration order
inside a file does not matter and mutual recursion works. Every declaration's
rule, in one table, is in [Declaration order](../syntax/declaration-order.md).

```petal
fn is_even(n)
  if n == 0 then true else is_odd(n - 1) end

fn is_odd(n)
  if n == 0 then false else is_even(n - 1) end

print(is_even(10))  # true
```

The hoist is deliberately conservative, because moving a declaration must never
change what it captures. A top-level `fn` stays exactly where it is written when

- its body mentions something the file computes at run time (a top-level
  `var` or `state`, or a `let` that is reassigned or whose initializer calls a
  function or holds one), or
- a statement above it *reads* a name it shadows — so `let old_max = max` above
  `fn max` still reads the builtin.

A `let` (or `let X = const(…)`) built only from literals, operators, lists and records of
them, enum variants and other such bindings does not count for the first rule:
it is itself in place before the file's first statement, so a function that
reads it is still hoisted.

The second rule needs the read. A name simply being in scope is not enough: a
plain import such as `import ui` binds hundreds of bare names in a module, and
a library's own `fn spinner` must still win for the calls in that module even
though `spinner` is also a `ui` export. Only a read that captures the older
meaning holds a declaration back.

For the one case that leaves — a top-level *call* to a declaration below it that
was not hoistable — the compiler warns "call to `h` before its declaration" at
compile time, so the runtime `Cannot call nil` at the call site does not
arrive unexplained. A reference from *inside* another function body is always
fine: that body runs after the whole file has.

### Lambdas

Anonymous functions use `fn` without a name:

```petal
let double = fn(x) -> x * 2
print(double(5))  # 10
```

A lambda body can also be a block, indented under the `fn(…)` or written on
its line and closed with `end`, and a lambda that takes no arguments may leave
the parameter list out altogether:

```petal
let describe = fn(x)
  print(x)
  x * 2

let answer = fn -> 42        # argless arrow lambda
let greet = fn print("hi") end
let nothing = fn end         # empty body, returns nil
```

Argless lambdas are the usual way to pass a callback that needs no arguments:

```petal
on_click(fn set_count(count + 1) end)
```

**Wart:** after `fn`, a leading `(` is *always* parsed as the parameter list,
so an argless lambda's body cannot begin with a parenthesized expression.
`fn (a + b) * 2 end` reads `(a + b)` as a parameter list and is an error.
Write `fn -> (a + b) * 2` instead.

### Closures

Functions capture variables from their enclosing scope:

```petal
fn make_adder(n)
  return fn(x) -> x + n

let add5 = make_adder(5)
print(add5(10))  # 15
```

A captured `let` is captured by value, where the function is written: a
rebinding of the name further down is not seen by the function. A `var` is
shared instead, and read inside the function with `get`. See
[Reading a cell](../syntax/var.md#reading-a-cell-get) and
[Capture lag](../syntax/var.md#capture-lag).

### Pipe Operator

The pipe operator `|>` passes a value as the first argument to a function:

```petal
let result = [3, 1, 2] |> sort |> reverse
print(result)  # [3, 2, 1]
```

### Method Syntax

Dot notation desugars to a function call with the receiver as the first argument:

```petal
fn greet(person)
  print("hello, {person.name}!")

let alice = {name: "Alice"}
alice.greet()  # same as greet(alice)
```

This is the last of four things `value.name(...)` can resolve to; a callable
record field and a [class's methods](#resolution-order) are tried first.

## Lists

```petal
let nums = [1, 2, 3]
print(nums[0])        # 1 (zero-indexed)
nums = append(nums, 4)   # append returns a new list — rebind to keep it
print(len(nums))      # 4
```

Lists are immutable values: `append` produces a new list rather than changing
the original, so `let b = append(a, x)` leaves `a` untouched. Grow an
accumulator by rebinding the variable (`xs = append(xs, x)`).

**Commas are required** between elements — here and in every other
comma-separated construct (call arguments, parameters, record literals, enum
declarations, and the matching patterns). Neither whitespace nor a newline
separates elements: `[1 2]` is a parse error. A trailing comma before the
closing delimiter is always allowed, so a list may be written one element per
line:

```petal
let xs = [
    1,
    2,
    3,
]
print(len(xs))    # 3
```

See [Commas](../syntax/commas.md) for the full rule.

### List Builtins

```petal
sort([3, 1, 2])                # [1, 2, 3]
reverse([1, 2, 3])             # [3, 2, 1]
slice([1, 2, 3, 4], 1, 3)     # [2, 3]
flat([[1, 2], [3, 4]])         # [1, 2, 3, 4]
contains([1, 2, 3], 2)         # true
enumerate(["a", "b"])           # [[0, "a"], [1, "b"]]
zip([1, 2], ["a", "b"])        # [[1, "a"], [2, "b"]]
```

### Higher-Order Functions

```petal
map([1, 2, 3], fn(x) -> x * 2)              # [2, 4, 6]
filter([1, 2, 3, 4], fn(x) -> x > 2)        # [3, 4]
reduce([1, 2, 3], 0, fn(acc, x) -> acc + x) # 6
```

### Sorting

`sort(list)` orders numbers and strings. For records, a descending order or an
order of your own, `sort_by(list, key, descending?)` sorts by a key read off
each element; reach for it first. `sort(list, compare)` takes a comparator of
two elements, for an order a single key cannot express. All three return a new
list, and the sorts are stable.

```petal
let rows = [{name: "Ada", score: 3}, {name: "Bo", score: 9}, {name: "Cy", score: 3}]

sort_by(rows, fn(r) -> r.score)           # Ada, Cy, Bo
sort_by(rows, fn(r) -> r.score, "desc")   # Bo, Ada, Cy
sort(rows, fn(a, b) -> a.score < b.score) # lowest score first
```

A key must be a number or a string, and `petal lint` reports any other key
ahead of time when it can see what the key function returns. A comparator is
called about `n log n` times where a key function is called `n` times, so
prefer `sort_by` when a key will do. See
[`sort_by`](../Builtins.md#sort_by) and
[`sort`](../Builtins.md#sort) in the Builtins Reference.

## Records

Records are key-value structures with string keys:

```petal
let person = {name: "Alice", age: 30}
print(person.name)      # "Alice"
person.age = 31          # mutation
```

### Nested Records

```petal
let user = {
    name: "Bob",
    address: {
        city: "Portland",
        region: "OR"
    }
}
print(user.address.city)  # "Portland"
```

### Field assignment

You can assign to a field directly, including nested fields and fields of
records stored inside lists.

```petal
let p = {x: 1, y: 2}
p.x = 10                     # field assignment
p.y = p.y + 1

let pts = [{x: 0, y: 0}, {x: 0, y: 0}]
pts[0].x = 100               # through a list element

let user = {name: "Bob", address: {city: "Portland"}}
user.address.city = "Seattle" # nested field
```

This is a *rebind of the name*, exactly like `p = ...`: it produces an updated
record and points `p` at it. Records are values, so anything else holding the
old one keeps it, and the compiler can still trace where each value came from.

```petal
let r = {a: 1}
let s = r
r.a = 2
print(r, s)   # { a: 2 } { a: 1 }
```

The same is true across a call: a function that assigns to a field of its
parameter updates its own local binding, not the caller's record. To share one
record between writers, declare it [`var`](#var-and-set) and write it with
`set r.a = ...`.

### Paths as data

`get_in(value, path)` and `set_in(value, path, v)` read and replace a value
nested inside records, lists and maps when the path is data rather than code.
A path is a list of steps: a field name (a string), a list index (an int;
negative counts from the end) or a map key.

```petal
let st = {meetings: [{room: 1}, {room: 2}, {room: 5}]}
let moved = set_in(st, ["meetings", 2, "room"], 3)
print(get_in(moved, ["meetings", 2, "room"]))   # 3
print(st.meetings[2].room)                      # 5
```

`set_in` is the expression form of the path assignment `st.meetings[2].room =
3`: it returns the updated value and leaves `st` alone (the second line
prints 5). That makes it the convenient form inside a collecting loop, which
builds one updated copy per iteration without rebinding a loop-carried name. The last step may add a
field to a record or a key to a map; every step before it must exist, and a
list index must be in bounds. An error names the step that failed, as a
position and as the path so far: `set_in(): path step 2 of 3 (.meetings[5]):
Index 5 out of bounds (len 3)`. An empty path is the value itself (`get_in`)
or `v` (`set_in`).

### Spread

Use `...expr` inside a record literal to copy all fields from another record.
Fields that follow the spread override the copied values.

```petal
let defaults = {x: 0, y: 0, color: "gray"}
let moved = {...defaults, x: 100}    # {x: 100, y: 0, color: "gray"}
```

Spread and field assignment both produce an updated record — spread names the
fields it keeps, field assignment names the fields it changes. Use whichever
reads better at the call site.

### Computed keys

A field written `[expr]: value` takes its name from an expression, which must
be a string. It sits among the other fields and follows the same rule as they
do: a later field of the same name overrides an earlier one.

```petal
let stat = "speed"
let car = {name: "coupe", [stat]: 120, [stat ++ "_max"]: 180}
print(car.speed, car.speed_max)        # 120 180
print({speed: 1, [stat]: 5})           # { speed: 5 }
```

With a spread it is how a record is built or updated by a name that is data,
as an expression — where `set r[key] = v` is the statement:

```petal
fn index_by(xs, key)
  reduce(xs, {}, fn(acc, x) -> {...acc, [key(x)]: x})

let towns = [{id: "ames", pop: 66}, {id: "bend", pop: 99}]
print(index_by(towns, fn(t) -> t.id).bend.pop)   # 99
```

A key that is not a string is an error that says so (`A computed record key
([key]: value) must be a string, got int — write [str(key)] to use its
text`). The field is the spread of a one-field record, which is how tools that
print a syntax tree (`petal show ast`, `fn_ast`) show it.

### Ragged records — reading a field that may not be there

Reading a field a record does not carry is a **hard error**. That is deliberate:
a typo'd field name should fail where it is written, not silently read as nil.

```petal
let el = {tag: "p"}
print(el.fragment)     # error (No field 'fragment' on record)
```

Data that is legitimately ragged — decoded JSON, a partial style record — says
so with `??`. The nil-coalescing operator makes its **left side** tolerant: a
field (or `[key]`) the record does not carry reads as nil there, so the fallback
runs instead of the frame aborting.

```petal
print(el.fragment ?? "")        # "" — no error
print(el["fragment"] ?? "")     # "" — same for index syntax
```

The tolerance covers the whole access chain on the left of `??`, so a link
missing partway down is fine too:

```petal
let cfg = {}
print(cfg.window.width ?? 800)  # 800
```

It covers *only* an absent record key. A wrong-typed base and an out-of-bounds
list index are bugs, not ragged data, and stay hard errors on both sides of the
operator:

```petal
let n = 3
print(n.width ?? 800)           # error (Cannot access field 'width' on int)
print([1, 2][9] ?? 0)           # error (Index 9 out of bounds)
```

When there is no sensible fallback to write — the value is simply absent and the
caller will deal with it — `?.` asks for the tolerance on its own:

```petal
print(el?.fragment)             # nil — no error, no fallback needed
print(el?.fragment ?? "")       # "" — the two compose
print(el?.["fragment"])         # nil — the index spelling
```

One `?.` covers the rest of its chain, the way JavaScript's does, so a missing
link partway down does not then fail on the link written after it:

```petal
let cfg = {}
print(cfg?.window.width)        # nil
```

`?.` softens absence and nothing else — the same line the `??` rule draws:

```petal
print(3?.width)                 # error (Cannot access field 'width' on int)
print([1, 2]?.[9])              # error (Index 9 out of bounds)
```

It is a read, not a write: `a?.b = v` is not an assignment target.

When the key is computed, a builtin spells the same rule as a function —
`field(rec, key, fallback)`, plus `has_field(rec, key)` for the one question
`??` cannot answer (a key that is present but nil):

```petal
field({a: 1}, "zz", 7)          # 7
has_field({a: nil}, "a")        # true
field({a: nil}, "a", 7)         # 7 — nil coalesces
```

### Record Builtins

```petal
keys({a: 1, b: 2})     # ["a", "b"]
values({a: 1, b: 2})   # [1, 2]
```

## Maps

A record's keys are field names. A **map** is a lookup table whose keys can be
any value: numbers, strings, lists, records, other maps, enum variants. Build
one with `Map()`, or from a list of `[key, value]` pairs with `Map(pairs)`:

```petal
let ages = Map([["ana", 31], ["bo", 27]])
let grid = Map()
grid[[0, 0]] = "start"
grid[[3, 1]] = "goal"
print(grid[[3, 1]])     # goal
print(type(grid))       # map
```

The constructor is capitalized, like a class's, because `map` is the
[higher-order builtin](#higher-order-functions).

**Keys are compared by content**, by the same rule as `==`. A list rebuilt
with the same elements finds the entry stored under the first one, a record
finds it whatever its field order, and `2` and `2.0` are one key because
`2 == 2.0`:

```petal
let m = Map([[2, "two"], [{x: 1, y: 2}, "point"]])
print(m[2.0])             # two
print(m[{y: 2, x: 1}])    # point
```

A key must be something `==` compares by content and that is equal to
itself, so a function, a `var` cell and NaN (anywhere inside the key) are
errors: `Cannot use a function as a map key`.

**Reading an absent key gives `nil`**, without the `?.` or `??` a record
needs, because asking is how a lookup table is used. `??` supplies a default:

```petal
let counts = Map()
print(counts["apple"])           # nil
print(counts["apple"] ?? 0)      # 0
```

**Writing** follows the rules of every other Petal value. `m[k] = v` on a
`let` rebinds the name to an updated map, and anything else holding the old
one keeps it. A map that several functions share lives in a
[`var`](#var-and-set) or `state var` and is written with `set`:

```petal
var counts = Map()

fn count(word)
  set counts[word] = (get counts[word] ?? 0) + 1

for w in ["a", "b", "a"] do
  count(w)
print(get counts)                # Map([["a", 2], ["b", 1]])
```

These writes happen in place, as they do for a list or record in a cell, so
building a map of `n` entries costs `n` inserts.

**Order** is insertion order: `keys`, `values`, `entries`, `print` and a
`for` loop all visit the entries in the order their keys were first added.
Overwriting a key keeps its place, and removing one keeps the order of the
rest. `for k in m` visits the keys:

```petal
let stock = Map([["pear", 4], ["fig", 0]])
for fruit in stock do
  print(fruit, stock[fruit])
```

Two maps are `==` when they hold the same keys with equal values, in any
order, so a map can itself be a key.

### Map builtins

The record and list builtins take a map:

```petal
let m = Map([[1, "one"], ["k", true]])
len(m)             # 2
keys(m)            # [1, "k"]
values(m)          # ["one", true]
entries(m)         # [[1, "one"], ["k", true]] — Map(entries(m)) == m
contains(m, "k")   # true: membership is by key
remove(m, 1)       # Map([["k", true]]), a new map
```

A map prints as the call that rebuilds it (`Map([[1, "one"]])`, or `Map()`
when empty). It crosses JSON as `{"type": "map", "entries": [[key, value],
...]}`, which `json_parse` and state restore read back as a map, so a map in
`state` survives `--state-storage` and a hot reload.

## Color Literals

A color literal is a `:` followed by hex digits, as in CSS but with `:` for the
`#`. It desugars into a record with `r`, `g`, `b` (and `a`) fields. Values are
integers 0–255.

```petal
let red = :ff0000        # {r: 255, g: 0, b: 0}
let coral = :ff7f50      # {r: 255, g: 127, b: 80}
print(coral.r)           # 255
```

Four formats are supported:

| Format | Example | Expansion |
|--------|---------|-----------|
| `:rgb` | `:f80` | `{r: 255, g: 136, b: 0}` |
| `:rgba` | `:f80a` | `{r: 255, g: 136, b: 0, a: 170}` |
| `:rrggbb` | `:ff8800` | `{r: 255, g: 136, b: 0}` |
| `:rrggbbaa` | `:ff8800aa` | `{r: 255, g: 136, b: 0, a: 170}` |

In the short 3/4-digit forms, each digit is doubled (e.g. `f` → `ff` = 255).

`:` is also the separator of record fields, named arguments and type
annotations. It starts a color only where a value can start: directly followed
by 3, 4, 6 or 8 hex digits, and not directly after a name or a value. The rule
looks at the token before the `:`, not at spaces:

```petal
let theme = {tint: :000, edge: :ff8800aa}   # colors, after the field's own `:`
let tint = :f80                             # a color
let size = {w:100, h:200}                   # separators: `w` and `h` are names
print(theme.edge.a, tint.g, size.w)         # 170 136 100
```

A color cannot follow a value or a name directly, so the body of a one-line
function takes parentheses: `fn ink() (:fff)`.

`#ff8800` is the old spelling, removed when `#` became the comment marker: it
is an error that says to write `:ff8800`. `petal migrate` rewrites it
(the `colour-literals` migration). A `"#ff8800"` inside a string was never a
literal and stays as it is.

## Enums

An enum is a named, closed set of variants. A variant is a member of its enum
and is always written through it: `Color.red`, never a bare `red`.

```petal
enum Color
  red,
  green,
  custom(r, g, b),

let c = Color.red
let pink = Color.custom(255, 192, 203)

print(c)                    # Color.red
print(c == Color.red)       # true
print(c == Color.green)     # false
print(type(c))              # Color
```

A variant name is any identifier, lowercase or uppercase. Variants are
separated by commas, on one line (`enum Axis x, y`) or one per line.

Because a variant lives inside its enum, two enums may declare the same
variant name. `Kind.park` and `Use.park` are different values and never
compare equal. Two variants are equal when they belong to the same enum, are
the same variant, and carry equal payloads. Variants have no order: `<` on two
of them is an error.

A bare variant name does not resolve, in an expression or anywhere else, and
a variant the enum does not declare is a compile error:

```text
Undefined variable: red — did you mean Color.red?
enum `Color` has no variant `rde` — did you mean Color.red?
```

### Payload fields

A bare identifier inside a variant's parens is a **payload field**: a value
supplied each time the variant is constructed. The fields are positional when
constructing and named when reading.

```petal
enum Op
  fight(place, won),
  gift(amount),
  rest,

let op = Op.fight("bridge", true)
print(op)                               # Op.fight("bridge", true)
print(op.place)                         # bridge
print(op.won)                           # true
print(op == Op.fight("bridge", true))   # true
print(op == Op.fight("tunnel", true))   # false
```

A constructor takes exactly its fields: `Op.fight("bridge")` is the compile
error `Op.fight takes 2 arguments (place, won), got 1`. Uncalled, `Op.fight`
is the constructor as a function value, so `map(places, fn(p) -> Op.fight(p, false))`
and `let make = Op.gift` both work.

### Constant data

`key: expr` inside a variant's parens is **constant data**: a value that
belongs to the variant itself, the same for every value of that variant. It
replaces a lookup table kept beside the enum.

```petal
enum Use
  road,
  green,

enum Kind
  parkway(shape: "route", use: Use.road),
  park(shape: "area", use: Use.green),

print(Kind.park.shape)                 # area
print(Kind.parkway.use == Use.road)    # true
```

Payload fields and constant data may be mixed in one variant. The payload
comes from the constructor call, the data from the declaration:

```petal
enum Op
  fight(place, won, tone: "bad"),
  gift(amount, tone: "good"),

let op = Op.fight("bridge", true)
print(op.place)             # bridge
print(op.tone)              # bad
print(Op.gift(100).tone)    # good
```

Every variant of one enum declares the same data keys, so a data read works
on any variant of the enum. A missing or extra key is a compile error that
names the variant and the key.

A data expression may name a variant of any enum, whichever is declared
first, and may use literals, constant `let`s and functions. It is evaluated
when the file starts, before its statements run, and never again for a read
or a construction. So it cannot read a `let`, `var` or `state` the file
computes as it runs; that is a compile error. A `let` whose value is itself
constant (a literal, arithmetic on constants, a list or record of them, or a
variant such as `let fallback = Use.road`) is fine.

A host that runs the script every frame evaluates a variant's data once per
load, not once per frame, when the data is [static](#const--a-value-that-must-be-constant)
(literals, constant `let`s, functions that read nothing else): it is kept
with the program's other static values and rebuilt after a reload that
reaches the enum. Data
that calls a function reading `state` is evaluated at the start of every
run, as is all of it where static values are not kept.

Data may read other data, in either order of declaration; what is read is
evaluated first:

```petal
enum Tier
  gold(cost: Tier.silver.cost * 2),
  silver(cost: 5),

print(Tier.gold.cost)    # 10
```

Two variants whose data read each other are a compile error.

A function held as data, or in a payload field, is called through the field
as it is on a record:

```petal
enum Scale
  double(apply: fn(n) -> n * 2),
  same(apply: fn(n) -> n),

print(Scale.double.apply(4))    # 8
```

### Reading a variant

```petal
enum Op
  fight(place, won, tone: "bad"),
  gift(amount, tone: "good"),

let op = Op.fight("bridge", true)
print(op.place)    # bridge    a payload field, by name
print(op.tone)     # bad       constant data
print(op.name)     # fight     the variant's name, as a string
print(type(op))    # Op
print(op)          # Op.fight("bridge", true)
```

Every variant answers `.name`, so a payload field or data key may not be
called `name`. `type()` of a variant is its enum's name, and `str()` and
`print` show it as it is written in source.

Reading a field the variant does not have is a runtime error, as it is on a
record: `op.amount` above fails with `No field 'amount' on enum variant
Op.fight`. `op.amount ?? 0` and `op?.amount` tolerate the missing field, as
they do on a record. To take a variant apart by which variant it is, use
[`match`](#enum-patterns).

### `all` and `from`

```petal
enum Kind
  parkway(shape: "route"),
  park(shape: "area"),

print(Kind.all)            # [Kind.parkway, Kind.park]
print(Kind.from("park"))   # Kind.park
print(Kind.from("lake"))   # nil

for k in Kind.all do
  print("{k.name}: {k.shape}")
```

`Kind.all` lists the enum's variants in declaration order, and
`Kind.from(name)` is the variant with that name, or `nil` when there is none.
Both cover only the variants without payload fields: a variant with a payload
is not one value, so it is left out of `all` and `from` answers `nil` for it.
`from` is how a string from a file or from the host becomes a variant.
`Kind.all` is built once and costs nothing to read again, so there is no
reason to keep a copy of it in a `let` or in `state`.

A variant may not be named `all` or `from`.

### Methods on an enum

`fn Kind.describe(k: Kind, …)` declares a method on an enum, called as
`k.describe(…)` on any of its variants. It is a [class
method](#methods) in every respect: the receiver is the first parameter and
the call site supplies it, methods overload by arity, they are top-level and
hoisted, and a call whose receiver's enum is known is bound to the method at
compile time.

```petal
enum Ty
  float(dim: 1),
  vec2(dim: 2),
  named(id, dim: 0),

fn Ty.text(t: Ty) -> string
  match t
    when Ty.named(id) -> id
    when _ -> t.name

fn Ty.is_vec(t: Ty) -> bool
  t.dim > 1

print(Ty.vec2.text(), Ty.named("Fx").text(), Ty.vec2.is_vec())   # vec2 Fx true
```

**Data or a method?** Use [constant data](#constant-data) for a fixed value
per variant (`park(upkeep: 2)`, read as `k.upkeep`), and a method for an
answer computed from the variant, usually from its payload, as `text` reads
`named`'s `id` above. A method that is a `match` returning one constant per
variant is a table, and is better written as data.

A method may not take a name the enum's variants already answer to, each a
compile error that names the clashing declaration:

- a **variant** of the enum (`fn Op.fight` beside the variant `Op.fight`);
- a **payload field or data key** of any variant (`fn Piece.cells` beside the
  data key `cells`), since a variant's own field would answer
  `p.cells()` first;
- **`name`, `all` or `from`**, which every enum and variant already has.

Methods may be declared only on an enum of the same file; a method on an
imported enum is a compile error. There are no enum-level functions:
`Kind.parse(s)` would read as a variant named `parse`. A function that takes
no variant stays a free function.

### Declaration rules

`enum` is a top-level declaration and is hoisted, like `class`: code above
the declaration can use it, and an `enum` inside a function, loop or block is
a compile error. One name can be declared as an enum only once in a file,
and may not be the name of a class of that file or a built-in type.

An enum belongs to the module that declares it. Two modules may each declare
`enum Phase`; their variants are different values even when they share a
name, and both print as `Phase.play`. Comparing variants of two different
enums with `==` is a checker warning, since it is always false. See the
[Module System](../module-system.md#classes-and-methods).

The enum's name is an ordinary binding. `pub enum` exports the name, and the
variants come with it as its members:

```petal no-check
# palette.ptl
pub enum Color
  red,
  green,

# main.ptl
import ./palette
print(palette.Color.red)

# or, importing the name itself
import ./palette: Color
print(Color.red)
```

Editing an enum while the program runs is covered in
[features/hot-reload.md](../features/hot-reload.md#editing-an-enum).

### The enum's name as a type

The enum's name is also a type name, for a parameter, a return value, a
binding or a class field. It means "a variant of this enum", and `petal lint`
holds the slot to it:

```petal
enum Use
  road,
  green,

enum Kind
  parkway(shape: "route", use: Use.road),
  park(shape: "area", use: Use.green),

fn pick(k: Kind, wide: bool) -> Kind
  if wide then Kind.parkway else k end

pick(Kind.park, true)    # ok
pick(Use.road, true)     # warning: argument 1 to `pick`: expected `Kind`, found `Use`
pick("park", true)       # warning: argument 1 to `pick`: expected `Kind`, found `string`
```

A value the checker knows to be a `Kind` — through an annotation, or because
it was written `Kind.park` — is also held to the fields a `Kind` has: `name`,
the enum's data keys, and the payload fields of its variants.

```petal
enum Kind
  parkway(shape: "route"),
  park(shape: "area"),

fn label(k: Kind)
  k.shap             # warning: no variant of enum `Kind` has a field `shap`
  #          (fields of `Kind`: shape, name)

Kind.park.colour       # warning: `Kind.park` has no field `colour`
#          (it has: shape, name)
```

Both are warnings, like every type check, and both describe a line that fails
when it runs. `Kind.from(name)` may be `nil`, so its result is unchecked; the
lowercase type `enum` takes a variant of any enum; and `a.field ?? fallback`
and `a?.field` ask for a missing field to be tolerated, so they are not warned
about.

## Classes & Methods

A `class` declares a **named record type**: fields with optional types, and a
constructor bound to the class's name.

```petal
class Box
  x: int,
  y: int,
  w: int,
  h: int,

let r = Box(0, 0, 100, 40)
print(r.x)        # 0 — field access, exactly as on a record
print(type(r))    # "Box"
```

Fields are comma-separated, on one line or many, and follow the
[comma rule](../syntax/commas.md) exactly as an `enum` body does — a newline is not
a separator, and a trailing comma after the last field is fine. Field annotations use
the same grammar as a parameter's, and an un-annotated field is `any`.

A `class` is a **top-level declaration**: it belongs at the top level of a file,
not inside a function, a loop or an `if`. Nesting one is an error
([below](#errors)). The declaration is also **hoisted** — the constructor and
the type name are both available throughout the file, above the `class` line as
well as below it — so declaration order within a file never matters.

A class name may not be a [built-in type name](#type-annotations): `class int`
and `class list` are errors. The built-in vocabulary wins in type position, so
such a class could never be named in an annotation — `x: int` would keep meaning
the primitive while `int(…)` built a record. A class or enum named like a
[built-in class](#the-built-in-rect) (`Rect`) is allowed, with a warning.

A class or enum another module exports can be named through that module's
qualifier, `c: sh.Circle` after `import ./shapes as sh` (see
[module-system.md](../module-system.md#classes-and-methods)).

An instance **is a record** — it carries a tag naming its class, and nothing
else changes. `keys(r)`, `values(r)`, `r.x`, `r.x = 5` and printing all behave
as they do for `{x: …, y: …}`, and any function that takes a plain rect-shaped
record accepts one. Values stay immutable: `r.x = 5` produces a *new* instance
(still a `Box`) rather than mutating this one. A spread, though, builds a plain
record — `{...r, label: "hi"}` is no longer that class's shape, so it loses the
tag.

### The class name as a type

The name works in every type position ([Type Annotations](#type-annotations)),
and checking follows the same warning-only rules:

```petal
fn center_x(r: Rect) -> int
  r.x + r.w / 2

center_x("nope")   # warning: argument 1 to `center_x`: expected `Rect`, found `string`
```

A field read is typed by its declaration, so with `class Point x: int`,
`Point(4).x` is an `int`. An un-annotated field is `any` and reads as `any`. The
built-in `Rect`'s edges are declared [`num`](#type-annotations), since an edge
may be an `int` or a `float`. Two classes are never interchangeable, however
alike their fields. An instance *is* assignable to a `record` slot; a plain
record is not assignable to a class slot.

The declared fields are also the *only* ones the checker expects, so reading a
name the class does not declare is a warning:

```petal
fn label(r: Rect) -> string
  r.caption          # warning: class `Rect` has no field `caption`
```

A plain `record` or an un-annotated (`any`) value has no declared shape, so
neither warns. Method names are not fields, and never warn — `r.center_x()` is
resolved by [method dispatch](#resolution-order), not a field read.

### Methods

`fn <Class>.<name>(receiver, ...)` declares a method. The receiver is an
ordinary first parameter — the call site supplies it:

```petal
fn Rect.center_x(rect: Rect) -> int
  rect.x + rect.w / 2

fn Rect.shifted(rect: Rect, dx: int, dy: int) -> Rect
  Rect(rect.x + dx, rect.y + dy, rect.w, rect.h)

let r = Rect(0, 0, 100, 40)
print(r.center_x())            # 50
print(r.shifted(10, 0).center_x())   # 60
```

Methods may be declared on your own classes and on the built-in ones alike.
A method is a top-level `fn`, so it is
[hoisted](#declaration-order-top-level-fns-are-hoisted) like one and can be
called from above its declaration. Two methods may share a name on one
class only if their arities differ (the same rule as
[function overloading](../syntax/function-overloading.md)); the same name on *different*
classes is entirely independent.

A method's annotations are read at the call site, exactly like a function's: the
arguments you write are checked against the declared parameters, and the call
takes the declared return type.

```petal
fn Rect.scaled(rect: Rect, by: num) -> Rect
  Rect(rect.x, rect.y, rect.w * by, rect.h * by)

let r = Rect(0, 0, 10, 10)
r.scaled("2")                  # warning: argument 1 to `scaled`: expected `num`, found `string`
let s: string = r.scaled(2)    # warning: `s` declared `string` but assigned `Rect`
```

The receiver is not one of the arguments you write, so `argument 1` is the
first one in the parentheses.

This only happens when the call resolves to exactly one method — the same
condition as step 2 of [resolution order](#resolution-order) below. If a field
of that name could win, if the class declares no such method, or if the
receiver's type is unknown, the call stays `any` and nothing is checked, because
the declaration you can see may not be the code that runs.

The built-in `Rect` methods carry signatures too: `center_x`, `center_y`,
`right` and `bottom` return `num` (an int rect yields ints, a float rect
floats), while `inset` and `offset` return a `Rect`, so they chain.

### Resolution order

`value.name(args...)` tries, in order, and takes the first match:

1. **A callable record field** — `r.f()` where `f` is a field holding a
   function. Data beats declarations, and an instance is a record. On an enum
   variant, a payload field or data value holding a function.
2. **A user-declared method** for the receiver's class or enum —
   `fn Rect.area(...)`, or `fn Kind.describe(...)` for a variant, whose enum
   is the part of its tag before the variant's name.
3. **A built-in method** of that class — `Rect.center_x` and friends. A user
   declaration therefore overrides a built-in method of the same name. (Enums
   have no built-in methods.)
4. **The declaring slot's class or enum**, when the label the receiver carries
   means nothing here — see [stale labels](#when-a-label-outlives-its-class)
   below. This is a last resort, reached only after 2 and 3 have found
   nothing.
5. **A builtin**, with the receiver passed as its first argument — this
   is the [method syntax](#method-syntax) that makes `[1,2,3].len()` work.
   `p.str()` and `p.keys()` reach a class instance this way too, since an
   instance is a record. A core builtin is reached from any file; a builtin
   that lives in a package (`normalize`, `mag`, `lerp`, …) or a host's native
   is reached only in a file that imports it, so `v.normalize()` needs
   `import vec2` in the file that writes the call.

Calling something none of these resolve reports the class by name:
`No method 'nope' on class Rect` (or `No method 'nope' on enum Kind` for a
variant). So does step 5 *failing* on a class
instance: `P(1).first()` is a call to a method that does not exist, not a call
to the global `first`, so it reports `No method 'first' on class P` rather than
the builtin's own complaint.

An arity error counts the arguments you wrote. The receiver is supplied by the
call site, so a two-parameter `fn C.foo(c: C, n: int)` called as `C(1).foo()`
reports `C.foo() expects 1 argument, got 0` — the same wording a builtin uses.

### When the call is resolved at compile time

The order above is what happens *at runtime*, reading the class label the
receiver carries. But when the compiler can already tell which class the
receiver is, it skips the search and binds the call straight to that class's
method — the same thing a plain function call does. The receiver is pinned when
it is a constructor call, a `let` bound to one, or **any binding or parameter
carrying a class annotation**:

```petal
class C
  a: int,
fn C.value(c: C)
  c.a

let pinned = C(1)             # pinned: the initializer says so
state also: C = C(1)          # pinned: the annotation says so
fn takes_one(c: C)            # pinned: the parameter is annotated
  c.value()

state loose = C(1)            # not pinned — un-annotated, so `any`
fn takes_any(c)               # not pinned
  c.value()

print(pinned.value(), also.value(), takes_one(C(2)), loose.value(), takes_any(C(3)))
```

This never changes what a working program computes; it is the same method
either way. What it changes is *when the choice is made*, and two things follow
from that.

**Live editing.** A value in `state` outlives the edit that reshaped its class:
it keeps the fields it was built with and the label it was built under, because
a class instance is a plain record plus a name — never a link back to the code
that made it. Dispatching on that label means an old value can go looking for a
class the program no longer has. A pinned call instead runs the method the code
*now says*, so renaming a class or moving a method takes effect on the values
already live:

```petal
# before the edit
class C
  x: int,
fn C.value(c: C)
  c.x
state c: C = C(1)
print(c.value())        # 1
```

```petal
# after: the class is renamed and the method rewritten. `c` still holds the
# instance built above, labelled `C` — but the call is bound to `D.value`, so
# the edit lands on it.
class D
  x: int,
fn D.value(d: D)
  d.x + 100
state c: D = D(1)
print(c.value())        # 101, computed from the old value
```

Petal does **not** migrate state: a field the edit adds is not invented on an
instance built before it existed (`No field 'y' on class C`), and no value is
rewritten when a declaration changes. That is the same contract as changing a
state variable's type on reload.

### When a label outlives its class

Without the annotation the call above is not pinned, so it dispatches on the
label — and after the rename, `C` names nothing. Rather than dead-end there,
dispatch falls back to the class the *declaration* named (step 4 of the
[resolution order](#resolution-order)), and the edit lands anyway.

The fallback is deliberately a last resort, not a preference. It applies only
when the receiver's label is meaningless in the program now running: it names
no class here, or there is no label at all because the value predates the
class. A label naming a class that really exists always wins, so one binding
holding different classes over time keeps working:

```petal
class Circle
  r: int,
class Square
  s: int,
fn Circle.area(c: Circle)
  3 * c.r * c.r
fn Square.area(q: Square)
  q.s * q.s

state shape = Circle(2)
print(shape.area())        # 12 — dispatches on the label
shape = Square(3)
print(shape.area())        # 9  — still the label, not the declaration
```

Methods on enums follow the same two rules. A variant in `state` keeps its
tag across an edit, so after renaming `enum Mode` to `Gait` (and `fn
Mode.label` to `fn Gait.label`), `state m: Gait = …` binds `m.label()` to
`Gait.label`, and an un-annotated `state m = Gait.run(3)` falls back to it
because the label `Mode` names nothing. Either way the new method runs on the
old `Mode.run` value; its `match` arms for `Gait` do not match it, so a `when
_` arm answers. See
[features/hot-reload.md](../features/hot-reload.md#editing-an-enum).

So the two mechanisms answer different questions. An annotation says *this slot
is a C*, and the call is bound before it ever runs — predictable, and it gives
the dataflow tools an exact edge. The fallback says *nothing else could
answer*, and only rescues a value whose class has been edited out from under
it. Annotating is still worth doing for the predictability and the exact
dataflow edge.

**Dataflow.** A pinned call names its callee like any other call, so
`graph` and `graph --dot` get the exact function. An
unpinned one is recovered as a *may*-edge to every method of that name, since
which one runs is not knowable until the receiver arrives.

Pinning does not depend on where the method is written: a `c.bump()` above
its `fn C.bump` pins to that method too. The declaration still has to have run
by the time the call executes.

### The built-in `Rect`

`Rect` is built into the language — no declaration and no import. Writing
`class Rect` yourself in the entry file is allowed and *replaces* it for
that program, the same way a user binding shadows a builtin anywhere else.
Because every library method and annotation that meant the built-in then meets
yours, the compile check warns: ``class `Rect` replaces the built-in `Rect` in
this program``. In an imported module the declaration is that module's own
type and only hides the built-in there, which warns too (``hides the built-in
`Rect` in this module``). Its fields are
`x`, `y`, `w`, `h`, and it carries the geometry that layout code otherwise
rewrites by hand. See [Builtins.md](../Builtins.md#coreclasses) for the
methods.

```petal
let card = Rect(0, 0, 100, 40)
card.center_x()        # 50
card.right()           # 100  (x + w)
card.inset(5)          # Rect(5, 5, 90, 30)
card.offset(10, 10)    # Rect(10, 10, 100, 40)
```

An edge may be an `int` or a `float`, and stays the one it was given: there is
no implicit casting in Petal, so the constructor never truncates. A method's
result follows the same arithmetic the language does — `Rect(0, 0, 101, 40)`
centers at `50` (int division), `Rect(0.0, 0.0, 101.0, 40.0)` at `50.5`.

In `petal-ui`, `rect` is this same constructor exported by the `ui` package
under that name, so every rect an app already passes around gains the methods.

### Classes across files

Method dispatch spans the whole program rather than one file: a module can
declare `fn Rect.area(…)` and every file's rects gain it, and a file can extend
a class it imported.

The class *name* is an ordinary binding governed by `pub`, and it is one
name covering both positions — exporting a class exports the constructor
`Point(…)` **and** the type `Point` in an annotation. A class its module does
not export is private in both. A class belongs to the module that declares
it, so two modules may each declare `class Point`: they are two classes that
print alike (`type(p)` is `"Point"` for both). See the
[Module System](../module-system.md#classes-and-methods).

### Errors

These are hard compile errors, not warnings — there is no reasonable code to
generate for any of them:

| Mistake | Message |
|---------|---------|
| `class Point` twice | `class \`Point\` is already declared` |
| `class` inside a function or block | ``class `Point` must be declared at the top level of a file`` |
| `class int` (a built-in type name) | ``class `int` collides with the built-in type name `int`` `` |
| two fields named `x` | `duplicate field \`x\` in class \`Point\`` |
| `fn Nope.thing(...)` | `cannot declare a method on \`Nope\`: no class of that name` |
| two `fn Point.f(p)` | `method \`Point.f\` is already declared with 1 parameter` |
| `fn Point.f()` | `method \`Point.f\` declares no receiver parameter` |
| `fn Point.f(p: Other)` | `method \`Point.f\` declares its receiver \`p\` as \`Other\`, but a method on \`Point\` always receives an instance of \`Point\`` |
| `fn Op.fight(o)` beside the variant `Op.fight` | ``method `Op.fight` has the name of the variant `Op.fight` (line 2): …`` |
| `fn Op.cost(o)` beside the data key `cost` | ``method `Op.cost` has the name of a data key of `Op` (`Op.flee` declares `cost` on line 3): …`` |
| `fn Phase.f(p)` on an imported enum | ``cannot declare a method on `Phase`: `Phase` is an enum of another module, …`` |

Each is reported at the field or declaration that is wrong, with the source
line and a caret under it. The last three apply to [methods on
enums](#methods-on-an-enum), which are otherwise held to the class rules.

The two receiver rows are the receiver rule. A method's first parameter *is* the
receiver, and the call site supplies it, so a method must declare one. `p.f(…)`
then only ever dispatches on a `Point`, so annotating that receiver with
anything a `Point` cannot fill describes a call that can never happen. `Point`,
`record`, `any` and no annotation at all are all fine.

### Not supported

There is no inheritance, no `self`/`this` (the receiver is a named parameter),
no private fields, no static methods, no constructor body, and no
`Rect{x: 0, …}` literal form — construct with the positional call. Classes are
a naming and dispatch feature over records, not an object system.

## Pattern Matching

`match` tests a value against patterns, top to bottom, and runs the first arm
whose pattern matches. It is an expression, and it is also the statement for
branching on a value:

```petal
fn describe(x)
  match x
    when 0 -> "zero"
    when 1 -> "one"
    when n -> "other: {n}"

print(describe(0))    # zero
print(describe(7))    # other: 7
```

Each arm is `when pattern -> body`. A pattern is one of:

| Pattern | Example | Matches |
|---------|---------|---------|
| literal | `0`, `-1`, `2.5`, `"hi"`, `true`, `nil` | that value, as `==` would (`when 1` matches `1.0`) |
| binding | `n` | anything, and names it `n` in the arm |
| wildcard | `_` | anything, naming nothing |
| enum variant | `Shape.unit`, `Shape.circle(r)` | that variant; sub-patterns match its payload |
| list | `[]`, `[a, b]`, `[head, ...tail]` | a list of that shape |
| record | `{x: 0, y: y}` | a record with those fields; other fields are ignored |
| alternatives | `"a" \| "b"` | what either pattern matches |

Patterns nest: a list, record or variant pattern holds a pattern in each
position. A bare identifier in a pattern is always a binding, whatever its
case, so a variant must be written through its enum to be matched.

### Arm bodies

After `->` an arm's body is a statement list, like an `if` branch. It runs
until the next `when` of the same match, or the end of the match (the line
where its indentation ends, or its `end`), and its last expression is the
arm's value. A one-expression arm is the short form of the
same thing.

```petal
enum Cmd
  quit,
  move(dx, dy),
  say(text),

var x = 0
var y = 0

fn step(cmd)
  match cmd
    when Cmd.quit -> "bye"
    when Cmd.move(dx, dy) ->
      set x += dx
      set y += dy
      "moved to {get x}, {get y}"
    when Cmd.say(text) ->
      let loud = text ++ "!"
      loud

print(step(Cmd.move(2, 3)))    # moved to 2, 3
print(step(Cmd.say("hi")))     # hi!
print(step(Cmd.quit))          # bye
```

A name bound by a pattern or in a body is local to its arm. `break`,
`continue` and `return` inside a body do what they do inside an `if` branch,
so a match can steer the loop it sits in:

```petal
enum Kind
  park,
  plaza,
  road(lanes),

var lanes = 0
for k in [Kind.park, Kind.road(3), Kind.plaza, Kind.road(2)] do
  match k
    when Kind.park | Kind.plaza -> continue
    when Kind.road(n) -> set lanes += n
print(get lanes)    # 5
```

A `match` may be nested in a body: the inner one's `when`s are indented under
it, and it ends where they do.

An arm must have a body. One that does nothing is written `when _ -> nil`.
There is no `else` arm; the arm for everything else is `when _ ->`. The older
`when pattern do … end` form is still accepted.

### Enum Patterns

A variant pattern is written through its enum, like the variant itself. Its
sub-patterns match the payload fields in order.

```petal
enum Shape
  circle(radius),
  rect(w, h),
  unit,

fn area(shape)
  match shape
    when Shape.circle(r)  -> 3 * r * r
    when Shape.rect(w, h) -> w * h
    when Shape.unit       -> 1

print(area(Shape.circle(2)))    # 12
print(area(Shape.rect(2, 5)))   # 10
print(area(Shape.unit))         # 1
```

A pattern lists every payload field of its variant, with `_` for the ones it
ignores: `when Shape.rect(w, _)`. A sub-pattern can be any pattern, so
`when Shape.rect(0, _)` matches only a rect of no width, and a payload that
holds another variant or a list can be taken apart in place
(`when Event.hit(Shape.circle(r), [x, y])`).

Through a module the pattern is qualified the same way the value is:
`when shapes.Shape.unit`.

`when unit ->` is not a variant pattern. It is a binding: it matches every
value and names it `unit`.

### Or-patterns

`a | b` matches what either alternative matches. Alternatives may be
literals, variants or any other pattern, and may be nested inside one.

```petal
enum Kind
  park,
  plaza,
  road(lanes),
  lane(lanes),

fn surface(kind)
  match kind
    when Kind.park | Kind.plaza -> "open"
    when Kind.road(n) | Kind.lane(n) -> "paved, {n} wide"

fn is_vowel(ch)
  match ch
    when "a" | "e" | "i" | "o" | "u" -> true
    when _ -> false

print(surface(Kind.plaza))      # open
print(surface(Kind.lane(2)))    # paved, 2 wide
print(is_vowel("e"))            # true
```

Every alternative must bind the same names, so the body can use them
whichever one matched. `when Kind.road(n) | Kind.park` is a compile error.
A long pattern may continue on the next line, which then begins with `|`.

### Exhaustiveness

A match whose arms are all variants of one enum must have an arm for every
variant of that enum, or an arm that takes everything else (`when _ ->` or
`when name ->`). Leaving one out is a compile error that lists the missing
variants. With the `Kind` above, a match with arms for `park`, `plaza` and
`road` only is refused:

```text
this match does not cover every variant of `Kind`: no arm for `Kind.lane`
(add the missing arm, or a `when _ ->` arm for everything else)
```

So when a variant is added to an enum, every match that has to learn about it
stops compiling until it does. A catch-all arm gives that up: prefer listing
the variants when the match should handle each one.

Two kinds of arm do not count towards covering a variant: an arm with an `if`
guard, and an arm whose payload patterns can fail (`when Kind.road(2)`).
A payload of bindings and `_` cannot fail, so `when Kind.road(n)` covers
`Kind.road`.

Only such a match is checked. A match on strings, numbers or lists, or one
mixing variants with other patterns, is not held to covering anything.

`petal lint` also warns about an arm that can never run: one that repeats a
literal or a variant an earlier arm already matched, and any arm after one
that matches every value.

### When no arm matches

A match that reaches its end without any arm matching is a runtime error
naming the value and the match's position. It does not evaluate to `nil`.

```petal
fn rank(name)
  match name
    when "gold" -> 1
    when "silver" -> 2

print(rank("gold"))    # 1
```

Here `rank("tin")` stops the program with

```text
No matching pattern for value: "tin" [line 2, column 5]
```

For a match that should yield `nil` for everything else, say so with a last
arm `when _ -> nil`.

### List Destructuring

A list pattern matches a list of exactly its length, or, with `...rest` last,
of at least that length.

```petal
fn first(list)
  match list
    when [head, ...tail] -> head
    when []              -> nil

print(first([4, 5, 6]))    # 4
print(first([]))           # nil
```

### Record Patterns

A record pattern matches a record that has every field it names, each written
`field: pattern`. Fields the pattern does not name are ignored.

```petal
fn where(p)
  match p
    when {x: 0, y: 0} -> "origin"
    when {x: 0, y: y} -> "on the y axis at {y}"
    when {x: x, y: y} -> "{x}, {y}"
    when _            -> "not a point"

print(where({x: 0, y: 0}))          # origin
print(where({x: 0, y: 4}))          # on the y axis at 4
print(where({x: 2, y: 4, z: 9}))    # 2, 4
print(where({x: 2}))                # not a point
```

### Guards

A guard adds a condition to an arm. The arm is taken when its pattern matches
and the guard is true; the guard can use the names the pattern binds.

```petal
fn classify(n)
  match n
    when x if x < 0 -> "negative"
    when 0 -> "zero"
    when x if x > 100 -> "big"
    when x -> "small positive"

print(classify(-3))     # negative
print(classify(500))    # big
print(classify(7))      # small positive
```

A guard applies to the whole pattern, so with an or-pattern it is tested
whichever alternative matched.

### How a match is compiled

Arms are tried in order, and the first match wins. Consecutive arms whose
patterns are string literals, int literals or enum variants are entered
through a jump table: one hash of the value instead of a comparison per arm,
so a forty-arm match on a command name costs the same as a four-arm one. The
result is the same as trying the arms in order. `--no-opt` turns the table
off.

## State

The `state` keyword declares a persistent variable: initialized once, then
keeping its value from one run of the program to the next, and across a hot
reload. It is how a script that re-runs every frame remembers anything.

```petal
state hits = 0
hits += 1
print(hits)   # 1 on the first run, 2 on the second, ...
```

Each call path that reaches a declaration gets its own slot, so two callsites
of a helper hold two independent values, and a function called inside a `for`
holds one per iteration, keyed by its position, or by the item with
`for t in tasks key t.id`. A top-level `state var` is
the one cell that every function shares; holding a [map](#maps) in it gives
shared state with one value per key. The keyed form `state(key) name = …` was
removed (it is a compile error) in favour of keyed loops, that map and
[`memo`](#memo--a-cached-result).
A callback of a higher-order builtin (`map`, `filter`, `reduce`, …) runs once
per element and has no place of its own, so declaring `state` in one is an
error; write the loop instead.

The full description is in [Inline state](../features/inline-state.md): the
keying rules, `state var`, how long a slot lives, why a table
that never changes belongs in a [`const`](#const--a-value-that-must-be-constant)
and not in `state`, and what a hot reload keeps.

### `memo` — a cached result

`memo(key) name = init` caches a pure result by key. The initializer runs only
when the declaration has no entry for the key's value; otherwise the name is
bound to the value computed before. Unlike `state`, the entry ignores the call
path, so every caller that asks for the same key shares it.

```petal
fn glyph_width(ch)
  memo(ch) w = len(ch) * 7   # computed once per character
  w
print(glyph_width("a") + glyph_width("a"))   # 14
```

A memo cannot be reassigned, is dropped when a run does not use it, and is a
cache rather than state: host state dumps and `--state-storage` leave it out,
and a reload that changes the program clears it. See
[Cached results: `memo`](../features/memo.md).

### `speculate` — a hypothetical call

`speculate(f, ...args)` calls `f(...args)` as if: the call sees the live
program's state and data, and when it returns every `state` write, every
`set`, every random draw and everything it emitted is put back. A native
whose effect would escape the run (a host's `save_file`) is not called. It
returns `{value, emits, places}`: what `f` returned, what it would have drawn
or pushed (`[{channel, value, at}]`), and what it recorded with
`speculate_place(key, value)`.

```petal
fn bump()
  state n = 0
  n += 1
  speculate_place("n", n)
let r = speculate(bump)
print(r.value)              # 1
print(r.places[0].value)    # 1
print(speculate(bump).value) # 1
```

`speculating()` is true inside one; a `speculate` inside another is an
error. See [Hypothetical calls: `speculate`](../features/speculate.md).

## JSX-like Elements

Petal supports a JSX-style element syntax for building tree-shaped data,
which a host walks to produce its output: `petal-web-html` renders the tree as
DOM.

```petal
let page = <div class="root">
    <h1>Hello, {name}</h1>
    <ul>
        <li>one</li>
        <li>two</li>
    </ul>
</div>
```

- Attributes are `name={expr}` or `name="string"`. A quoted value
  interpolates like any other string, so `id="{key}_box"` is
  `id={"{key}_box"}`; one with no `{…}` hole is a literal. A bare `name` is
  `name={true}`, as in JSX (`<video muted />`). A name can be a keyword, as a
  record key can (`<video in={2.0} />`).
- An open tag can put its attributes on separate lines:

  ```petal
  let clip = <video
      src="media/beach.mp4"
      start={0.5}
      muted
  />
  ```

- Text between tags is treated as a string child. Whitespace follows React's
  rule: text on one line is kept as written; text over several lines loses
  the whitespace at each line break, drops blank lines, and joins what is
  left with single spaces. Space beside a `{hole}` or a tag on the same line
  stays, so `Hello, {name}` keeps its space. A line break in the text
  is therefore not a child; write `<br />` (or `{"\n"}`) where one should be.
- Self-closing tags use `<Tag />`.
- `{expr}` embeds a Petal expression as a child.
- A comment in the children is a hole that holds nothing else, `{/* … */}`,
  on a line of its own or beside anything. A line whose first non-blank
  characters are `/*` is a comment too. A line that starts with `#` is
  **text**, not a comment (`# of items`), unlike everywhere else in Petal.
  A line that starts with `//` is still read as a comment, but that spelling
  is deprecated (`petal migrate` rewrites it to `{/* … */}`); text
  that really starts a line with `//` is written `{"//"}`. A `/*` or `//`
  comment line inside a run of text drops out as if it were not there, so
  the lines around it still join with one space.

  ```petal
  let card = <group>
      {/* the photo */}
      <image src="a.png" />
      /* the caption,
         set in the brand font */
      <text>Summer {/* TODO: year */} sale</text>
  </group>
  ```

Elements are runtime values of type `element`, with the fields `tag` (a
string), `props` (a record of the attributes, in order) and `children` (a
list).

An element literal whose attributes and children are literals is a
[static value](../features/source-preservation.md) too, so a config-style file can hold a
tree of elements that a host reads without running the program and edits in
place: a path step `.name` names an attribute (`items[0].start`), set, added
and removed like a record field.

## Function Overloading

Petal supports defining multiple functions with the same name but different
numbers of parameters. Dispatch happens at runtime by argument count (and,
for a variant with [default parameter values](#default-parameter-values), by
which variant accepts the call):

```petal
fn greet()       print("hi") end
fn greet(name)   print("hi", name) end
fn greet(a, b)   print("hi", a, b) end
```

See [syntax/function-overloading.md](../syntax/function-overloading.md) for the full rules.

## Modules and imports

A program can be split across files, and everything beyond the core builtins
arrives through an `import` at the top of the file:

```petal ignore
import ./level              # level.ptl beside this file: go(), level.go()
import ./level as lv        # the same, with the qualifier renamed
import ./level: go, reset   # only these names, and no qualifier
import noise                # a package: noise(x), noise.noise(x)
import ui                   # the petal-ui interface, for a UI script
```

A path that starts with `./` or `../` is a file relative to the importing one;
anything else starts with a package name. Declarations are private to their
file unless marked `pub`. In scope with no import are the `core` builtins
(`print`, `len`, `str`, `range`, the casts, collections, strings, records,
plain math, assertions) and `std`, the part of the standard library written in
Petal (`sum`, `first`, `mean`, …).

The [Module System](../module-system.md) has the full rules (which name wins,
exports, `native fn` interfaces), [Packages](../packages.md) covers `petal.toml`,
dependencies and the package commands, and
[Which builtins need an import](../Builtins.md#which-builtins-need-an-import)
lists the bundled packages' functions.

## Assertions

```petal
assert(x > 0, "x must be positive")
assert_eq(total, expected)
```

`assert` aborts with `assertion failed: <msg>` plus the source location when
its condition is false. `assert_eq` reports both operand values on failure.
Both are built-ins — no import needed.

## Tests

A `test` block is code beside the code it tests. `petal run` and a host
running the file never execute it; `petal test` finds the blocks of a file or
a directory, runs each one on its own and reports what failed.

```petal
fn after_hit(lives: int) -> int
  max(lives - 1, 0)

test "a hit costs one life" do
  expect_eq(after_hit(3), 2)
  expect_eq(after_hit(0), 0, "never below zero")
```

- A test is written at the top level of a file, and its name is a plain
  string, unique within the file. `test` is a keyword only in that position;
  anywhere else it is an ordinary name.
- The body is a function body: it sees the file's top-level declarations,
  private ones included, and reads a module-level `var` or `state var` with
  `get`, as every function does.
- Each test runs in isolation. The file's top level runs first, on a fresh
  stack, and then the test; nothing one test writes reaches another.

Inside a test, check with an **expectation**. Where `assert` raises and ends
the run at the first failure, an expectation records the failure, with its
file, line and both values, and carries on:

| | |
|---|---|
| `expect(condition, message?)` | `condition` is neither `false` nor `nil` |
| `expect_eq(actual, expected, message?)` | the two are `==` |
| `expect_near(actual, expected, tolerance, message?)` | two numbers differ by at most `tolerance` |

Each answers `true` or `false`, so a test can stop where going on is
pointless (`if !expect(p != nil) then return end`). An `assert` or a runtime
error inside a test ends that test and is reported as an error.

```console
$ petal test lives.ptl
lives.ptl
  FAIL  a hit costs one life
        lives.ptl:6: expected 2, got 1
        lives.ptl:7: expected 0, got -2 (never below zero)

1 test: 0 passed, 1 failed (1 file)
```

An expectation also works outside a test: `petal run` prints the ones that
failed when the run ends and exits 1. [Testing](../testing.md) covers `petal
test`, its JSON output, and how a host runs the same blocks with its own
natives, including a test that waits for frames.

## Automatic Differentiation

The `autodiff` package measures how a function's output moves when its input
moves, by calling it with the input nudged (finite differences), and solves
for the inputs that reach a goal:

```petal
import autodiff
fn f(x)
  x * x + 2.0 * x

let d = deriv(f, 3.0)
print(round(d.value, 6), d.quality)   # 8.0 smooth

# The input that makes f(x) == 15
let s = solve(fn(xs) f(xs[0]) end, [1.0], 15.0)
print(round(s.xs[0], 4))              # 3.0
```

The answer is a close approximation; `quality` says how far to trust it.
`jacobian` handles functions of several inputs and outputs, and every probe
runs inside `speculate`, so `f` may read `state` or draw. See
[features/differentiation.md](../features/differentiation.md).
