# Enums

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

## Payload fields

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

## Constant data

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
load, not once per frame, when the data is [static](variables.md#const--a-value-that-must-be-constant)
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

## Reading a variant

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
[`match`](match.md#enum-patterns).

## `all` and `from`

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

## Methods on an enum

`fn Kind.describe(k: Kind, …)` declares a method on an enum, called as
`k.describe(…)` on any of its variants. It is a [class
method](classes.md#methods) in every respect: the receiver is the first parameter and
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

## Declaration rules

`enum` is a top-level declaration and is hoisted, like `class`: code above
the declaration can use it, and an `enum` inside a function, loop or block is
a compile error. One name can be declared as an enum only once in a file,
and may not be the name of a class of that file or a built-in type.

An enum belongs to the module that declares it. Two modules may each declare
`enum Phase`; their variants are different values even when they share a
name, and both print as `Phase.play`. Comparing variants of two different
enums with `==` is a checker warning, since it is always false. See the
[Module System](../modules/exporting.md#classes-and-methods).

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
`docs/features/hot-reload.md`.

## The enum's name as a type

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

## See also

- [Pattern matching](match.md)
- [Classes and methods](classes.md)
