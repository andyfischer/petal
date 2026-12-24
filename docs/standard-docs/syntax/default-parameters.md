# Default parameter values

Part of [Function overloading, named arguments and default
parameters](function-overloading.md): a parameter with `= expression`, how
defaults combine with named arguments and with overloading.

A parameter may be given a default with `= expression`. A call that leaves the
argument out gets the default instead:

```petal
fn greet(name, greeting = "Hello", punct = "!")
  "{greeting}, {name}{punct}"

print(greet("Ada"))                  # Hello, Ada!
print(greet("Ada", "Hi"))            # Hi, Ada!
print(greet("Ada", punct: "?"))      # Hello, Ada?
```

Trailing defaulted parameters can simply be left off, and *any* defaulted
parameter can be skipped by [naming](function-overloading.md#named-arguments) a later one, as
`punct: "?"` does above. A type annotation goes before the default:
`fn fade(c, amount: num = 0.5)`.

**The default is an expression, and it is evaluated on every call that omits
the argument.** It is not computed once when the function is declared, and its
result is never kept from one call to the next. It runs inside the function,
as the call starts, so it behaves exactly as if it were the first line of the
body:

```petal
fn tagged(item, tags = [])
  append(tags, item)

print(tagged("a"))   # ["a"]
print(tagged("b"))   # ["b"]    a fresh list each call — not ["a", "b"]
```

```petal
var issued = 0
fn next_id()
  set issued += 1
  get issued

fn make(label, id = next_id())
  "{id}: {label}"

print(make("first"))       # 1: first
print(make("second"))      # 2: second     next_id() ran again
print(make("third", 99))   # 99: third     an argument was passed — it did not run
print(make("fourth"))      # 3: fourth
```

So `fn stamp(at = time())` reads the clock on each call, and
`fn roll(n = random_int(1, 6))` rolls again each time.

Because it runs in the function, a default can use anything the body could:
the parameters declared **before** it, and any outer binding the function
captures.

```petal
let margin = 4

fn inset(w, h = w, pad = margin * 2)
  [w - pad, h - pad]

print(inset(20))           # [12, 12]    h defaults to w
print(inset(20, 10))       # [12, 2]
print(inset(20, pad: 0))   # [20, 20]
```

Defaults are evaluated left to right, and only for the parameters the call
left out. A default cannot read its own parameter or one declared after it —
that is a compile error, since the later parameter has no value yet:

```petal ignore
fn span(lo = hi - 10, hi = 100) lo end
# Error: The default value of parameter 'lo' refers to 'hi', which is declared
# after it — a default can only use the parameters declared before it
```

The rules:

- **Defaulted parameters come last.** A parameter without a default cannot
  follow one that has one (`fn f(a = 1, b)` is a parse error) — a call fills
  parameters left to right.
- **Passing `nil` is passing an argument.** `greet("Ada", nil)` binds
  `greeting` to `nil`; only *omitting* the argument evaluates the default.
- **A required parameter must be given.** Leaving one out names it:
  `greet()` is `greet() is missing a value for parameter 'name'`, and too many
  arguments is `greet() expects 1-3 arguments, got 4`. `petal lint` reports
  both before the program runs.
- **Lambdas and methods take defaults too**: `fn(x, step = 1) -> x + step`, and
  `fn Rect.grow(r, by = 1)` (the receiver is always supplied, so it is never
  the one with a default). A callback that is handed fewer arguments than it
  declares uses its defaults for the rest: `map(xs, fn(x, scale = 10) -> x * scale)`.
- **An annotation is checked against the default**: `fn f(n: int = "one")`
  is a `petal lint` warning.
- **Class fields and enum variant fields do not take defaults.** A constructor
  still needs every field; write a function with defaults that calls it.
- **Builtins have optional parameters rather than defaults.** A builtin is
  not written in Petal, so it has no default *expression*; the reference marks
  a parameter a call may leave off with `?` (`round(x, places?)`). It can be
  omitted or [named](function-overloading.md#named-arguments) like a defaulted one, but only from the
  end: it cannot be skipped to reach a later one.

A default is ordinary code in the function, so it costs nothing when the
argument is passed, and a call that passes every argument positionally to a
function that has no defaults is exactly as fast as it was.

## Defaults and overload selection

A variant whose trailing parameters have defaults takes a *range* of
argument counts, and its optional parameters can be skipped by naming later
ones. Selection therefore asks one question of every variant — **does it
accept this call?** — and a variant accepts when

- there are no more arguments than it has parameters,
- every written name is one of its parameters (and is not already filled by a
  positional argument or by the same name twice), and
- every parameter the call leaves unfilled has a default.

Then:

1. **An accepting variant with exactly as many parameters as arguments were
   written wins.** A call that names nothing and matches an arity exactly
   always lands here, which is the whole rule as it stood before defaults —
   every such call resolves as it always has. One thing outranks it: a single
   other accepting variant in which a written name **skips a parameter** —
   the name lands past the slots the call's own count reaches, leaving an
   earlier parameter to its default. In the exact-count variant that name
   sits where a positional argument would have gone anyway; in the other it
   is the only way to write the call, so that is the variant it was written
   for. (Two such variants, and the call is ambiguous.)
2. **Otherwise the call must be accepted by exactly one variant.**
3. **Accepted by more than one, with no exact match, it is an error** — never
   settled by declaration order.

```petal
fn box(w) "square {w}" end
fn box(w, h, depth = 1) "box {w} {h} {depth}" end

print(box(2))               # square 2      exact: the 1-parameter variant
print(box(2, 3))            # box 2 3 1     no 2-parameter variant; one accepts
print(box(2, 3, 4))         # box 2 3 4     exact
print(box(2, 3, depth: 9))  # box 2 3 9
```

Written names take part in the choice. Here two arguments are written both
times, and only the name tells the variants apart:

```petal
fn at(x, y) "point {x},{y}" end
fn at(angle, radius, turns = 1) "polar {angle} {radius} x{turns}" end

print(at(1, 2))                   # point 1,2     exact arity
print(at(radius: 2, angle: 1))    # polar 1 2 x1  the 2-parameter `at` has no `radius`
```

Two variants whose defaults both stretch to cover a call are ambiguous for
that call, and the error says which:

```petal
fn pad(s, left = 1) s end
fn pad(s, left = 1, right = 1) s end

pad("x", 2)          # fine: exact arity, the 2-parameter variant
pad("x", right: 2)   # fine: only the 3-parameter variant has `right`
pad("x")
# Error: pad() is ambiguous: pad(s, left = …) and pad(s, left = …, right = …)
# both accept this call — pass or name another argument to pick one
```

The ambiguity is reported for the call, not the declarations: such a pair is
still useful for every call that says enough to pick one. `petal lint`
reports it before the program runs wherever the callee is known. To avoid it
altogether, give each variant a distinct number of *required* parameters, or
fold the variants into one function with defaults.

Variants are still identified by their total parameter count: two
declarations with the same number of parameters do not overload, whatever
their defaults, and the later one replaces the earlier.

## Two shapes with the same count

Since one count is one variant, a function that takes two *shapes* of the same
length — a point record and a radius, or two coordinates — declares that
length once, under the names of one shape, and tells a positional call apart
by looking at an argument. The other shape gets its names from a variant of a
different length, whose defaults stretch down to the shared count; a named
call that does not fit the exact-count variant goes there by rule 2:

```petal
fn _is_num(v) type(v) == "int" || type(v) == "float" end

fn dot(center, radius)                       # also, positionally, (cx, cy)
  if _is_num(center) then "at {center},{radius} r=1"
  else "at {center.x},{center.y} r={radius}" end
fn dot(cx, cy, radius = 1) "at {cx},{cy} r={radius}" end

print(dot({x: 1, y: 2}, 5))            # at 1,2 r=5
print(dot(1, 2))                       # at 1,2 r=1    told apart by type
print(dot(cx: 1, cy: 2))               # at 1,2 r=1    told apart by name
print(dot(center: {x: 1, y: 2}, radius: 5))
```

The `ui` package's draw calls are written this way
(`petal package doc ui/draw`). Where a call passes the *second* shape's leading
arguments positionally and then skips one of its parameters with a name the
exact-count variant also has — `draw_circle_outline(cx, cy, radius, c,
width: 2)`, whose count and `width` also fit `(center, radius, c, a, width)`
— the skip sends it to the second shape's declaration, as rule 1 says.
