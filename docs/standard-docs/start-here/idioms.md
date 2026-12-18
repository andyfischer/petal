# Idioms that make Petal code read like Petal

**A collecting `for` is your `map`.** `for` in value position builds a list
([Control flow](control-flow-basics.md#for-in-value-position-builds-a-list)), and with `if … then new else old end` in the body it is the whole
"replace one element" idiom — three lines, no index bookkeeping:

```petal
fn put_doc(ds, id, nd)
  for d in ds do
    if d.id == id then nd else d end
```

**Pipe into the first argument.**

```petal
let tasks = [{title: "a", done: true}, {title: "b", done: false}]
let done_count = tasks |> filter(fn(t) -> t.done) |> len()
print(done_count)             # 1
```

**Lambdas are `fn(args) -> expr`, with no `end`.** The `->` introduces a
single expression body, which is why a lambda has no return-type annotation —
and why `filter(xs, fn(b) -> b.kind == "h" end)` fails with
`Expected ',' between arguments`: the arrow form takes no terminator. A
multi-statement lambda is the block form, `fn(args)` with its body indented
under it and the call's `)` on a line of its own, or `fn(args) … end` on one
line. The parameter list can be left off when there are no parameters:
`fn 42`.

**Arguments can be passed by name**: `f(x: 1)`, in any order, after any
positional ones. Reach for it when a call is a row of same-typed literals —
`pill(x: 8, y: 4, w: 120, h: 24, label: "Save")` reads at a glance where
`pill(8, 4, 120, 24, "Save")` does not — and for class constructors with more
than two or three fields. Names bind to the callee's parameter slots directly;
no record is built, so it costs nothing a positional call doesn't beyond the
name lookup. The names are the callee's own: your `fn`s, lambdas, methods,
constructors and imported functions use the names they declare, and **builtins
use the names in the [Builtins Reference](../builtins/index.md)**
(`clamp(v, lo: 0, hi: 1)`, `xs.slice(start: 1, end: 3)`). The `ui` package's
draw calls take several shapes, and the names pick the shape:
`draw_circle(center: p, radius: 6, c: red)`; see the
signature table.
A wrong name is an error `petal lint` catches. The binding rules and the
errors are in [Named Arguments](../syntax/function-overloading.md#named-arguments).

**Parameters can have defaults**: `fn button(label, w = 120, h = 24, on = false)`,
called as `button("Save")` or `button("Save", on: true)`. Use one where most
callers pass the same value, instead of a second overload that only forwards.
The default is an *expression that runs on every call that omits the argument*
— not a value computed once — so `fn add(x, into = [])` gets a fresh list each
time and `fn stamp(at = time())` reads the clock each time, and it may use the
parameters before it (`fn box(w, h = w)`). Defaulted parameters go last;
passing `nil` is passing a value, not asking for the default. See
[Default Parameter Values](../syntax/function-overloading.md#default-parameter-values).

**Method syntax reaches builtins, not your own functions.** `value.name(args)`
falls back to a **builtin** with the receiver as the first argument, which is
why `[1,2,3].len()` and `r.keys()` work. It does *not* fall back to a global you
declared: with `fn steer(b, k)` in scope, `b.steer(2)` fails with
`No method 'steer' on class B` (or `on type record`) — write `steer(b, 2)`, or
declare it as a method, `fn Boid.steer(b: Boid, k)`.

**Annotate where it buys you something.** Annotations are warnings-only, so they
cost nothing at runtime and are worth adding on public function signatures, on
`var` and `state` (where they are the *only* thing that makes those checkable),
and on parameters you want method calls pinned on. Use `num` for a slot that
takes an int or a float — that is most arithmetic.

The vocabulary is closed, and every name is a **single bare word**. The ones
you will write are `int`, `float`, `num` (int *or* float), `bool`, `string`
(alias `str`), `list`, `record`, `map`, `function`, `nil`, `vec2`, `vec3` and `any`,
plus the name of any class or enum; [Type Annotations](../language-guide/types.md#type-annotations)
lists the rest. (`k: Kind` is a variant of the enum `Kind`: passing another
enum's variant warns, and so does reading a field no `Kind` has.) There are no
parameterized types: `list<int>` and record shapes are not expressible, so
`list` and `record` are opaque and their elements are never checked. An
unknown name warns (`unknown type name \`banana\``) rather than failing. An
`int` satisfies a `float` slot; the reverse needs an explicit `int(x)`.

**Mark your tuning knobs with `tunable`.** A top-level `let X = tunable(v)`
is a *setting*. It evaluates exactly like a `let`; what changes is that the
goal-based editing tools and live-editing hosts prefer to rewrite *those*
bindings and leave the rest of the program alone
([Settings](../syntax/settings.md)).

```petal
let offset = tunable(10)
let speed = tunable(4.0, 0, 10)   # a setting with a slider range
```

A setting holds any data. Give a number a range with
`tunable(v, min, max, step)`, which hosts and drags both see
([Ranges and options](../syntax/settings.md#ranges-and-options)); anywhere but
a top-level `let`'s whole initializer, `tunable` is a preference for the
number it marks.

**State a rule between numbers with `assert`.** A drag never proposes an edit
that makes the program fail, so `assert(x1 >= x0)` in the function that
builds a patrol keeps direct manipulation from inverting it, and the report
names the assert that held it back
(Constraints between literals).

**Split files with `import`; declarations are private until marked `pub`.**

```petal ignore
# shapes.ptl
pub class Circle
  radius: num,

pub fn Circle.area(c: Circle) -> num
  3.14159 * c.radius * c.radius

# app.ptl
import ./shapes                # every export bare, plus the qualifier `shapes`
print(Circle(2).area())        # or: import ./shapes: Circle  /  import ./shapes as s
```

`import ./shapes` is `shapes.ptl` next to the importing file; a path with no
`./` or `../` in front names a *package* (`import bloom`, `import vec2`).
A package is bundled with the runtime, or is a dependency listed in the
project's `petal.toml` ([Packages](../modules/manifest.md#packages)). The rest — what happens
when two modules export the same name, what `pub` covers, how modules share
state — is in the [Module System](../modules/index.md).

**Wrap long expressions by ending the line with the operator, not starting the
next one with it.** This is the guide's one genuine footgun, because getting it
wrong is silent. Most operators (`+`, `|>`, `&&`, `??`) continue a line from
either end — but `-` does not, since a leading `-` is a valid unary minus
starting a fresh statement. So this compiles and returns the wrong number.
`petal lint` warns on the `-` line (and `check --strict` fails on it), but
`petal run` goes ahead:

```petal
fn score(a, b, c)
  1.0 * a
  - 2.0 * b
  - 3.0 * c      # only THIS line is the return value
print(score(1, 2, 3))   # -9.0, not -12.0
```

Every earlier line becomes a discarded statement. Put the operator at the end of
the line and it means what it looks like:

```petal
fn score(a, b, c)
  1.0 * a -
  2.0 * b -
  3.0 * c
print(score(1, 2, 3))   # -12.0
```

A weighted sum written down the page is exactly where this bites. When in doubt,
wrap the whole expression in parentheses, or check the value with
`petal run --report observe`.

---

Next: [The builtins you will actually use](everyday-builtins.md)
