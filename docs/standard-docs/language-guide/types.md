# Types and type annotations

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
| `map` | `Map([[1, "one"], [[2, 3], "pair"]])` (keys of any type; see [Maps](maps.md)) |
| `color` | `:ff8800`, `:f80` (desugars to record) |
| an enum | `Color.red`, `Shape.circle(2)` (a variant of a declared [enum](enums.md)) |
| `vec2` | `vec2(3.0, 4.0)` (see [Vectors](operators.md#vectors)) |
| `vec3` | `vec3(1.0, 2.0, 3.0)` (see [Vectors](operators.md#vectors)) |
| a class | `Rect(0, 0, 8, 8)` (a record tagged with its [class](classes.md)) |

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
[class](classes.md), and a return type of **`-> nil`**, which turns off
the function's [implicit return](../syntax/implicit-return-values.md).
Run `petal lint <file>` to see the warnings, or `petal lint --strict` to make
them fail the exit code (see `petal help lint`).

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

The name of any [class](classes.md) — declared or built in — is a type
name too, anywhere in the file that declares it (a class declaration is
hoisted) and in any file that imports it. So is the name of any
[enum](enums.md#the-enums-name-as-a-type): `k: Kind` is a variant of `Kind`, where the
lowercase `enum` is a variant of any enum. These names are reserved: a class
or an enum may not take one of the lowercase built-in type names above.

**Nullable types.** Add `?` to any type name to also allow `nil`: `int?` is
"an `int` or `nil`", `Rect?` a `Rect` or `nil`. Write it wherever a type goes —
parameters, return types, `let`, `var`, `state` and class fields. It is the
honest annotation for the slots where `nil` means "absent":

```petal
fn count_of(n: int, one: string, many: string? = nil) -> string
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
warns (`count_of(3, "mouse", 2)` → ``expected `string?`, found `int` ``).

**Nothing checks where nil can flow yet.** A `T?` value is accepted wherever a
`T` is, without a warning, and a field read on a `Rect?` is checked as on a
`Rect` — so `-> record?` documents and constrains the *non-nil* values, but
does not make you test for `nil` before you use one. (A later phase may add
that; see `docs/proposals/nullable-types.md`.)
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

## See also

- [Classes and methods](classes.md): a class name as a type
- [Enums](enums.md): an enum name as a type
