# Function overloading, named arguments and default parameters

Three features decide how a call's arguments reach a function's parameters:
a name may be declared [more than once](#overloading-by-argument-count) with
different parameter counts, an argument may be passed
[by name](#named-arguments), and a parameter may have a
[default](default-parameters.md). They interact; this page covers the first
two and [Default parameter values](default-parameters.md) the third.

## Overloading by argument count

A top-level `fn` name can be declared more than once with different numbers
of parameters. Each call picks the variant whose parameter count matches the
number of arguments. (A variant with
[default parameter values](default-parameters.md#default-parameter-values) accepts a range of
counts; the rule for that case is in [Defaults and overload selection](default-parameters.md#defaults-and-overload-selection).)

```petal
fn greet() print("hi") end
fn greet(name) print("hi", name) end
fn greet(a, b) print("hi", a, b) end

greet()           # hi
greet("world")    # hi world
greet("a", "b")   # hi a b
```

### The rules

- **Argument count is what matters** (with defaults, the names written too —
  see [Defaults and overload selection](default-parameters.md#defaults-and-overload-selection)). Types play no part:
  `fn f(x: int)` and `fn f(x: string)` have the same count, so the second
  simply replaces the first. Annotations are checked, not dispatched on.
- **Same count, same function.** Two declarations with the same number of
  parameters do not overload; the later one wins.
- **Top level only.** Overloading works for `fn` declarations at the top of a
  file. Inside a function body, a second `fn g(...)` with a different count
  replaces the first rather than joining it. Lambdas never overload.
  A nested `fn` that reuses a top-level name *shadows* the whole set for the
  rest of its enclosing function, and never becomes a variant of it — the set
  keeps its own arities everywhere else:

  ```petal
  fn box(w) w * w end
  fn box(w, h) w * h end

  fn outer()
    fn box(x) 10 end   # shadows both variants, only inside outer()
    box(3)             # 10

  print(outer())    # 10
  print(box(3))     # 9
  print(box(3, 4))  # 12
  ```
- **Declaration order does not matter.** Top-level `fn`s are hoisted, so a
  call can appear above every variant.
- **The set is one value.** `let k = greet` binds all variants; `k("x")` and
  `map(names, greet)` dispatch the same way a direct call does.

### Variants can call each other

A common pattern is a short variant that fills in defaults and delegates:

```petal
fn tally(n) tally(n, 0) end
fn tally(n, acc)
  if n <= 0 then acc
  else tally(n - 1, acc + 1) end

print(tally(5))      # 5
print(tally(3, 10))  # 13
```

Variants capture outer variables like any other function:

```petal
let prefix = "Dr."
fn title(name) title(prefix, name) end
fn title(pre, name) "{pre} {name}" end

print(title("Smith"))        # Dr. Smith
print(title("Mr.", "Jones")) # Mr. Jones
```

### Methods overload too

A [method](../language-guide/classes.md#methods) is a named `fn`, so it overloads by
the same rule. The receiver is an ordinary first parameter and counts:

```petal
class Point
  x: int,
  y: int,

fn Point.shifted(p: Point, d: int)           # 2 parameters
  Point(p.x + d, p.y + d)
fn Point.shifted(p: Point, dx: int, dy: int) # 3 parameters
  Point(p.x + dx, p.y + dy)

print(Point(1, 2).shifted(5))     # { x: 6, y: 7 }
print(Point(1, 2).shifted(5, 6))  # { x: 6, y: 8 }
```

Each qualified name is its own set: `Point.shifted`, `Other.shifted` and a
plain `shifted` never mix. An arity error names the method. `petal lint`
counts the arguments written at the call site:

```petal ignore
Point(1, 2).shifted(1, 2, 3)
# error: method `Point.shifted` expects 1 or 2 arguments, got 3
```

Where the checker cannot see which class the receiver is, the same mistake is
a runtime error, and for an overloaded method that one counts the receiver:
`Point.shifted() expects 2 or 3 arguments, got 4`.

## Named arguments

An argument may be written `name: value`, binding it to the parameter of that
name rather than to its position:

```petal
fn scale(value, by, offset)
  value * by + offset

print(scale(2, by: 10, offset: 1))    # 21
print(scale(by: 10, offset: 1, value: 2))  # 21
```

Every positional argument must come before every named one; going back to
positional is a parse error:

```petal ignore
scale(value: 2, 10, 1)
# Error: A positional argument after a named argument: once an argument is
# named, every later argument must be named too
```

For a function without defaults every parameter needs a value, so a slot left
unfilled shows up as the ordinary arity error (`scale() expects 3 arguments,
got 2`). The two failures that are specific to names are an unknown parameter
and a slot filled twice:

```petal
scale(2, 10, nudge: 1)     # error: scale() has no parameter named 'nudge'
scale(2, value: 3, by: 1)  # error: scale() got multiple values for parameter 'value'
```

Wherever the callee is known before the program runs — a function or a
constructor named at the call site, or a binding that holds one — `petal lint`
reports both of these as errors too, whether or not the line ever executes,
and lists the detail the runtime error has no room for:

```
error: scale() has no parameter named 'nudge' (parameters: 'value', 'by', 'offset')
error: scale() got multiple values for parameter 'value' (argument 1 already fills it)
```

`petal lint` exits non-zero on them, so a bad name fails CI without the
branch ever being taken. The runtime error is still the only report for a
method call and for a callee this pass cannot see (a function passed in as a
parameter).

Lambdas take named arguments too, since they have parameter names like any
other function:

```petal
let sub = fn(a, b) -> a - b
print(sub(b: 1, a: 10))  # 9
```

A method's receiver occupies the first parameter, so `p.shift(dx: 2)` names the
parameters after it — and naming the receiver's own parameter is the
double-bind error above (`Point.shift() got multiple values for parameter
'p'`).

**Builtins take names too**, under the parameter names the
[Builtins Reference](../builtins/index.md) gives them:

```petal
print(clamp(15, lo: 0, hi: 10))              # 10
print(pow(exp: 3, base: 2))                  # 8.0
print([1, 2, 3, 4].slice(start: 1, end: 3))  # [2, 3]
print(15 |> clamp(lo: 0, hi: 10))            # 10
```

The names are put in the builtin's own argument order before it runs, so a
named call does exactly what the positional one does, at the same cost. Method
syntax and `|>` supply the first parameter, and the names bind against the
rest. A builtin's parameter list reads like a `fn`'s, with these differences:

- Where a `fn` has [default values](default-parameters.md#default-parameter-values), a builtin has
  **optional trailing parameters** — written `end?` in the reference
  (`slice(collection, start, end?)`, `round(x, places?)`). A call may leave
  them off, just as it may leave off a defaulted parameter. Unlike a default,
  one cannot be skipped to reach a later one — the builtin has no expression
  to fill the gap with — so `noise(x: 1, z: 2)` is `noise() is missing a
  value for parameter 'y'`.
- A builtin that reads its arguments differently by count declares each form
  (`distance(x1, y1, x2, y2)` and `distance(v1, v2)`), the way a `fn` declares
  overloads, and the names take part in picking
  the form. A call no form takes is reported as it is for an overloaded `fn`:
  `range(start: 1, stop: 5)` is `range() has no variant that accepts 2
  arguments with some named 'start', 'stop' (variants: range(end),
  range(start, end, step?))`.
- A parameter may be named with a keyword, which an argument label is free to
  be: `range(start: 0, end: 5)`.

The errors are the ones above (`clamp() has no parameter named 'low'`), and
`petal lint` reports them the same way. The variadic builtins, `print` and
`format`, have no parameter names and refuse one outright:
`builtin 'print' does not accept named arguments`. So does a host native whose
embedder declared no names for it (see
Native functions).

A function the standard prelude or a library writes in Petal
(`sum(xs: [1, 2])`, petal-ui's `draw_rect(x: 0, y: 0, …)`) is an ordinary `fn`
and takes the names its declaration gives.

### Named arguments and overload selection

Named arguments are bound *after* the
variant is chosen. The count (positional plus named) picks the variant; the
names then map onto that variant's parameters. (Names help *choose* the
variant only when no variant has exactly that many parameters, or the one that
does lacks the name — see [Defaults and overload selection](default-parameters.md#defaults-and-overload-selection).)

```petal
fn box(w) box(w, w) end
fn box(w, h) [w, h] end

print(box(w: 3))          # [3, 3]
print(box(h: 2, w: 5))    # [5, 2]
```

So a name the chosen variant does not declare is caught only after
selection: `box(depth: 1)` picks the one-parameter `box`, then fails with
`box() has no parameter named 'depth'`. `petal lint` reports it ahead of the
run in the same words, plus the parameters the chosen variant does have
(`box() has no parameter named 'depth' (parameters: 'w')`).

Note that the message names `box`, not the `box#1` the compiler calls the
one-argument variant internally. That internal name never appears in output —
not in an error, not in `show ir`, `show bytecode`, `graph --dot`, `explain`, a
recorded trace, or the function table a host calls through.

## Wrong argument count

A call that matches no variant is an error listing the counts on offer:

```petal
fn add(a, b) a + b end
fn add(a, b, c) a + b + c end

add(1)  # Error: add() expects 2 or 3 arguments, got 1
```

A variant with defaults is listed as a range — `box() expects 1 or 2-3
arguments, got 0` for the `box` of
[Defaults and overload selection](default-parameters.md#defaults-and-overload-selection). Ranges that share a count are listed as
the one range they cover (`3-5` and `5-7` read `3-7`). When the count fits a variant but the
written names fit none, the error lists the variants instead:
`box() has no variant that accepts 2 arguments with one named 'nope'
(variants: box(w), box(w, h, depth = …))`.

`petal lint` reports the same thing as an error before the program runs
(`` `add` expects 2 or 3 arguments, got 1 ``) and exits non-zero on it.
Constructors and methods are checked the same way; for a method the error
counts the arguments written at the call site, without the receiver.

## Across files

An overloaded name is one binding, so either every variant is `pub` or
none is; a mixed group is a compile error. Importing `f` from two modules by
name is still a collision — a selective import is an explicit request, and two
of them for one name are ambiguous. Two *plain* imports that both export `f`
are not a collision at the import: see [Which name
wins](../modules/importing.md#which-name-wins) and the merge rules below.

### Sets merge across modules

A binding that lands on a name **another module** already put in scope *joins*
its overload set instead of replacing it. So a library can add an arity to a
name it does not own — the thing a component library wants when the `ui`
package's `draw_rect` takes a record and a color and the library wants a
one-argument default-colored form:

```petal ignore
# lib.ptl
import ui

pub fn draw_rect(r)
  ui.draw_rect(r, {r: 9, g: 9, b: 9})

# every arity is callable here: the one this file added, and every
# form `ui` declares
pub fn paint()
  draw_rect({x: 0, y: 0, w: 10, h: 10})
  draw_rect({x: 20, y: 0, w: 10, h: 10}, {r: 1, g: 2, b: 3})
```

The rules:

- **Both sides must be function sets.** A binding that is not one — a `let`, a
  `var`, a record, a builtin native — shadows the whole set as it always did.
- **An arity both sides define goes to the higher-precedence binding**, and the
  lower one is simply unreachable at that arity. It is not an error. The
  precedence order is [the tier order](../modules/importing.md#which-name-wins): the
  core prelude (`std`) < the file's plain imports
  < its selective imports < its own declarations.
- **A variant with defaults counts at every argument count it takes.**
  `fn dropdown(r, label, id, opts = {})` takes 3 and 4 arguments, so it wins
  both counts over an imported `dropdown(r, options, current)` and
  `dropdown(r, options, current, style)`, not only the 4.
- **Two plain imports are the same tier**, so neither outranks the other.
  Their sets merge when no argument count reaches both (a default counts) — with a compile-check warning
  at each call through the merged name — and a shared arity makes the bare
  name ambiguous, an error where it is called. A module that itself imports
  the other one wins outright instead: its set already merged the other's
  arities where it was declared.
- **Only across module boundaries.** Two declarations of the same arity in one
  file still replace each other, and a nested `fn` still shadows the whole set
  inside its enclosing function.
- **A variant's own name still means that variant inside its own body**, the
  self-recursion binding. To reach another arity from inside an added variant,
  call it through the module (`ui.draw_rect(r, c)`), as above.
- **A file that declares several arities itself** reaches its own set from
  inside any of them: bloom's `dropdown(r, label, items)` forwards to its own
  `dropdown(r, label, items, {})` although `import ui` has a 4-argument
  `dropdown` too. The set the file builds still joins the imported one, so an
  arity only `ui` defines stays callable from those bodies.

Merging reaches the weak bindings too — that is the point of it — so a module
that declares `fn count(xs)` keeps `std`'s `count(xs, pred)` callable. One
wrinkle there: `std` is only merged into a program that *references* one of its
exports, and the gate ignores a name the file itself declares. A file whose only
mention of `count` is its own declaration does not pull `std` in, so there is
nothing to merge with; naming any other `std` export brings it back.
