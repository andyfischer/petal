# Classes and methods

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

A class name may not be a [built-in type name](types.md#type-annotations): `class int`
and `class list` are errors. The built-in vocabulary wins in type position, so
such a class could never be named in an annotation — `x: int` would keep meaning
the primitive while `int(…)` built a record. A class or enum named like a
[built-in class](#the-built-in-rect) (`Rect`) is allowed, with a warning.

A class or enum another module exports can be named through that module's
qualifier, `c: sh.Circle` after `import ./shapes as sh` (see
[Exporting](../modules/exporting.md#classes-and-methods)).

An instance **is a record** — it carries a tag naming its class, and nothing
else changes. `keys(r)`, `values(r)`, `r.x`, `r.x = 5` and printing all behave
as they do for `{x: …, y: …}`, and any function that takes a plain rect-shaped
record accepts one. Values stay immutable: `r.x = 5` produces a *new* instance
(still a `Box`) rather than mutating this one. A spread, though, builds a plain
record — `{...r, label: "hi"}` is no longer that class's shape, so it loses the
tag.

## The class name as a type

The name works in every type position ([Type Annotations](types.md#type-annotations)),
and checking follows the same warning-only rules:

```petal
fn center_x(r: Rect) -> int
  r.x + r.w / 2

center_x("nope")   # warning: argument 1 to `center_x`: expected `Rect`, found `string`
```

A field read is typed by its declaration, so with `class Point x: int`,
`Point(4).x` is an `int`. An un-annotated field is `any` and reads as `any`. The
built-in `Rect`'s edges are declared [`num`](types.md#type-annotations), since an edge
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

## Methods

`fn <Class>.<name>(receiver, ...)` declares a method. The receiver is an
ordinary first parameter — the call site supplies it:

```petal
fn Rect.center_x(rect: Rect) -> num
  rect.x + rect.w / 2

fn Rect.shifted(rect: Rect, dx: int, dy: int) -> Rect
  Rect(rect.x + dx, rect.y + dy, rect.w, rect.h)

let r = Rect(0, 0, 100, 40)
print(r.center_x())            # 50
print(r.shifted(10, 0).center_x())   # 60
```

**A method cannot change its receiver.** Instances are immutable values, so a
method that "updates" one returns a new instance, and the caller rebinds to
keep it. Assigning a field inside the method changes the method's own copy:

```petal
class Counter
  n: int,

fn Counter.bumped(c: Counter) -> Counter
  c.n += 1          # a new Counter, bound to the local c
  c

let c = Counter(0)
let d = c.bumped()
print(c.n, d.n)     # 0 1
c = c.bumped()      # rebind to keep the change
print(c.n)          # 1
```

For an object that several functions update in place, hold it in a
[`var`](../syntax/var.md) and write it with `set`.

Methods may be declared on your own classes and on the built-in ones alike.
A method is a top-level `fn`, so it is
[hoisted](functions.md#declaration-order-top-level-fns-are-hoisted) like one and can be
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

## Resolution order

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
   is the [method syntax](functions.md#method-syntax) that makes `[1,2,3].len()` work.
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

## When the call is resolved at compile time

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

## When a label outlives its class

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
`docs/features/hot-reload.md`.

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

## The built-in `Rect`

`Rect` is built into the language — no declaration and no import. Writing
`class Rect` yourself in the entry file is allowed and *replaces* it for
that program, the same way a user binding shadows a builtin anywhere else.
Because every library method and annotation that meant the built-in then meets
yours, the compile check warns: ``class `Rect` replaces the built-in `Rect` in
this program``. In an imported module the declaration is that module's own
type and only hides the built-in there, which warns too (``hides the built-in
`Rect` in this module``). Its fields are
`x`, `y`, `w`, `h`, and it carries the geometry that layout code otherwise
rewrites by hand. See [core/classes builtins](../builtins/class-builtins.md) for the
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

## Classes across files

Method dispatch spans the whole program rather than one file: a module can
declare `fn Rect.area(…)` and every file's rects gain it, and a file can extend
a class it imported.

The class *name* is an ordinary binding governed by `pub`, and it is one
name covering both positions — exporting a class exports the constructor
`Point(…)` **and** the type `Point` in an annotation. A class its module does
not export is private in both. A class belongs to the module that declares
it, so two modules may each declare `class Point`: they are two classes that
print alike (`type(p)` is `"Point"` for both). See the
[Module System](../modules/exporting.md#classes-and-methods).

## Errors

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
enums](enums.md#methods-on-an-enum), which are otherwise held to the class rules.

The two receiver rows are the receiver rule. A method's first parameter *is* the
receiver, and the call site supplies it, so a method must declare one. `p.f(…)`
then only ever dispatches on a `Point`, so annotating that receiver with
anything a `Point` cannot fill describes a call that can never happen. `Point`,
`record`, `any` and no annotation at all are all fine.

## Not supported

There is no inheritance, no `self`/`this` (the receiver is a named parameter),
no private fields, no static methods, no constructor body, and no
`Rect{x: 0, …}` literal form — construct with the positional call. Classes are
a naming and dispatch feature over records, not an object system.

## See also

- [Records](records.md)
- [Enums](enums.md)
- [Exporting](../modules/exporting.md): classes across modules
