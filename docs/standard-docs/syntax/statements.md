# Statements

Part of the [Syntax Overview](overview.md): every statement form the parser
accepts, each with the page that explains it. [Expressions](expressions.md)
covers blocks, `if`, `match`, loops, lambdas, calls and elements.

A program is a sequence of statements. `import` statements, if any, must come
first.

## `import`

Only valid before any other statement in a file:

```petal ignore
import ui                    # plain: every export bare, plus ui.button(...)
import ui as u               # the same, with the qualifier renamed: u.button(...)
import ui: button, clicked   # selective: only button(...) and clicked
import ./level               # a file beside this one
import ../shared/rng         # a file above it
import bloom/menu            # a module inside a package
pub import ./menu            # re-export every export of the module
```

A path is relative (`./`, or one or more `../`, then `/`-joined identifiers)
or starts with a package name. See [Modules and packages](../modules/index.md)
for name resolution, exports, `petal.toml` and dependencies.

## `pub`

`pub` before a top-level declaration makes it visible to importing files:
`pub fn`, `pub let`, `pub var`, `pub state`,
`pub enum`, `pub class`, and `pub import` to re-export. Everything else is
private to its file. See [Exporting](../modules/exporting.md).

## `let` and assignment

```petal
let x = 10
let name: string = "Petal"   # optional type annotation (see Types)
x = 20                       # reassignment
x += 5                       # compound assignment
let offset = tunable(4)      # a setting: a declared tuning knob
let TILES = const([1, 2, 3]) # a `let` that must be static (top level only)
```

`let` declares a dataflow binding and `=` rebinds it
([Variables](../language-guide/variables.md)). An `=` inside a function may
not target a name bound outside it
([Cross-function assignment](var-rules.md#cross-function-assignment)).

`let X = tunable(v)` at the top level is a *setting*: a value that tools and
hosts are meant to edit. See [Settings](settings.md).

`let NAME = const(expr)` is a `let` with a compile-time check that the value
depends on nothing dynamic. It is top level only, is never assigned, and
does not wrap a setting. See
[`const(…)`](../language-guide/variables.md#const--a-value-that-must-be-constant). The
deprecated `const NAME = expr` means the same.

`tunable`, `const` and `rigid` are [annotations](../language-guide/annotations.md):
reserved builtins that return their argument and only inform the checker or
the tools. On a declaration each can also be written before it with `@`,
which passes the declared value as the first argument:

```petal
@tunable(0, 10) let speed = 4.0   # let speed = tunable(4.0, 0, 10)
@const
let TABLE = [1, 2, 3]             # let TABLE = const([1, 2, 3])
print(speed, TABLE)
```

`@` goes before `pub`, on the declaration's line or on lines of its own, and
stacked annotations apply bottom-up. It is not an expression: inside one,
write the call (`rigid(2.0)`). See
[Writing an annotation with `@`](../language-guide/annotations.md#writing-an-annotation-with-).

Documentation is the compile-time annotation `@doc(…)`, written before any
declaration (`fn`, `native fn`, `class`, `enum`, `let`, `var`, `state`,
`memo`), and `@module_doc(…)` once at the top of a file. They hold literal
text and fields and change nothing the program does; `doc` stays an ordinary
name. A comment is never documentation. See
[Documentation](../language-guide/annotations.md#documentation).

```petal
@doc("Twice `x`.", params: {x: "A number."})
fn twice(x) x * 2

@doc("""Frames per second; a {min, max} range is fine in raw text.""") @tunable let FPS = 60
print(twice(FPS))
```

## `var`, `set` and `get`

```petal
var count = 0                 # a cell a function writes
fn add(n)
  set count += n              # `set` writes a var
for i in [1, 2, 3] do
  add(i)

fn describe()
  "count: {get count}"      # `get` is required inside a function
print(describe())             # count: 6
```

`var` declares a mutable cell instead of a dataflow binding, `set` is the only
way to write one, and `get` reads one across a function boundary. `=` on a
`var` and `set` on a `let` are both compile errors. `set` takes a name, a
field or an index as its target, and the compound forms. See
[`var`: mutable cells](var.md).

## `state`

```petal
fn counter()
  state count = 0           # initialised once, kept across runs
  count += 1
  count

state var hp = Map()          # one shared cell holding a map

fn hit(id)
  set hp[id] = (get hp[id] ?? 100) - 10
  get hp[id]
```

`state` declares a binding that keeps its value from one run of the program
to the next and across a hot reload. A slot is keyed by the call path that
reached the declaration; `state var` makes the slot a cell, and a top-level
`state var` holding a map is the way to keep one value per id. The keyed form
`state(key)` was removed. See [Inline state](../language-guide/inline-state.md).

## `fn` (function declaration)

```petal
fn add(a, b)
  a + b

fn magnitude(x: int) -> int  # optional param/return type annotations
  if x < 0 then return -x end
  x

fn box(w, h = w, label: str = "box") "{label} {w}x{h}" end   # defaults

fn show_all(xs) -> nil       # no implicit return
  for x in xs do print(x) end
```

| Feature | Doc |
|---------|-----|
| the last expression is the return value; `return` exits early; `-> nil` turns the implicit return off | [Implicit Return Values](implicit-return-values.md) |
| several declarations of one name with different parameter counts | [Overloading](function-overloading.md#overloading-by-argument-count) |
| `name = expr` parameter defaults, evaluated per call | [Default parameter values](function-overloading.md#default-parameter-values) |
| top-level `fn`s are usable above their declaration | [Declaration order](declaration-order.md) |
| `fn Class.name(receiver, …)` declares a method | [Methods](../language-guide/classes.md#methods) |
| `native fn name(params) -> type` declares a function the host implements (no body) | Native interfaces |

## `class` (declaration)

```petal
class Point
  x: int,
  y: int,

fn Point.shifted(p: Point, dx: int, dy: int) -> Point
  Point(p.x + dx, p.y + dy)

let p = Point(1, 2).shifted(10, 0)   # an instance is a record with a class tag
```

A named record type: comma-separated fields with optional annotations. The
class name is a positional constructor and a type name. A `class` is top-level
only and hoisted. `Rect` (fields `x`, `y`, `w`, `h`) is built in. See
[Classes & Methods](../language-guide/classes.md).

## `enum` (declaration)

```petal
enum Shape
  circle(radius, sides: 0),
  rect(w, h, sides: 4),
  unit(sides: 4),

print(Shape.circle(2).radius)    # 2
print(Shape.unit.sides)          # 4
print(Shape.unit.name)           # unit
print(Shape.all)                 # [Shape.unit]
print(Shape.from("unit"))        # Shape.unit
```

Named variants, written through the enum (`Shape.unit`, `Shape.circle(2)`).
Inside a variant's parens a bare identifier is a positional payload field and
`key: expr` is constant data. An `enum` is top-level only and hoisted, and its
name is a type. See [Enums](../language-guide/enums.md).

## `test` (test block)

A block `petal test` runs and an ordinary run does not. Top level only; the
name is a plain string, unique within the file. The body is a function body,
checked with `expect`, `expect_eq` and `expect_near`, which record a failure
and carry on. See [Testing](../testing.md).

```petal
test "addition" do
  expect_eq(1 + 1, 2)
  expect_near(0.1 + 0.2, 0.3, 0.000001)
```

## `break` / `continue` / `return`

Loop control and early function exit
([Break and Continue](../language-guide/control-flow.md#break-and-continue)). Inside a
value-producing `for`, `continue` leaves the element out and `break` ends
collection early.
