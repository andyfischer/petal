# Data: records, classes, enums, and absent fields

```petal
let person = {name: "Alice", age: 30}
let moved  = {...person, age: 31}     # spread; later fields win
```

There are **no tuples** and no destructuring `let`: `let [a, b] = pair` is a
parse error (list patterns exist only inside `match`). A function that returns
two things returns a record, and the caller reads its fields — this is the
idiom, not a workaround:

```petal
fn slide(row)
  let shifted = filter(row, fn(x) -> x != 0)
  {row: shifted, gained: len(row) - len(shifted)}

let res = slide([2, 0, 0, 4])
print(res.row, res.gained)    # [2, 4] 2
```

**Reading a field a record does not carry is a hard error** — a typo'd field
name fails where it is written rather than reading as nil. Data that is
legitimately ragged (decoded JSON, a partial style record) says so:

```petal
let cfg = {}
print(cfg.window.width ?? 800)   # 800 — `??` makes its whole left side tolerant
print(cfg?.window.width)         # nil — `?.` when there's no fallback to write
```

Both soften *absent keys only*. A wrong-typed base (`3.width`) and an
out-of-bounds index stay hard errors, which is what you want.

`class` names a record shape, gives it a constructor and a type name, and lets
you hang methods on it — but an instance is still a plain record. No
inheritance, no `self`, no static methods, no private fields.

One caveat follows from that, and it is easy to trip over: **a spread drops the
class tag**. `{...c, radius: 3}` is a plain `record`, so it no longer dispatches
`c`'s methods (`No method 'area' on type record`). Field assignment keeps the
tag — `c.radius = 3` still yields a `Circle` — so prefer it, or rebuild through
the constructor.

```petal
class Circle
  radius: num,

fn Circle.area(c: Circle) -> num
  3.14159 * c.radius * c.radius

print(Circle(2).area())   # 12.56636
```

`enum` declares variants, with or without payloads, and pairs with `match`.
A variant is a member of its enum, in expressions and in patterns:

```petal
enum Shape
  circle(radius),
  rect(w, h),

fn area(s)
  match s
    when Shape.circle(r) -> 3.14159 * r * r
    when Shape.rect(w, h) -> w * h

print(area(Shape.rect(2, 3)))   # 6
```

Reach for an enum whenever a value is one of a fixed set of names — a stage,
a kind, a command. Compared with a bare string, a misspelt variant does not
compile, and a `match` over the variants is checked to cover them all.

A variant can also carry constant data, which replaces a lookup table kept
beside the enum, and an enum lists and looks up its payload-free variants:

```petal
enum Kind
  parkway(shape: "route", lanes: 4),
  park(shape: "area", lanes: 0),

print(Kind.park.shape)           # area
print(Kind.park.name)            # park
print(Kind.all)                  # [Kind.parkway, Kind.park]
print(Kind.from("parkway"))      # Kind.parkway
print(Kind.from("lake"))         # nil
```

Payload fields are read by name as well (`Shape.rect(2, 3).w`). See
[Enums](../language-guide/enums.md).

---

Next: [Idioms that make Petal code read like Petal](idioms.md)
