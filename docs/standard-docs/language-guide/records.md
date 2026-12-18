# Records

Records are key-value structures with string keys:

```petal
let person = {name: "Alice", age: 30}
print(person.name)      # "Alice"
person.age = 31          # mutation
```

## Nested Records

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

## Field assignment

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
record between writers, declare it [`var`](variables.md#var-and-set) and write it with
`set r.a = ...`.

## Paths as data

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

## Spread

Use `...expr` inside a record literal to copy all fields from another record.
Fields that follow the spread override the copied values.

```petal
let defaults = {x: 0, y: 0, color: "gray"}
let moved = {...defaults, x: 100}    # {x: 100, y: 0, color: "gray"}
```

Spread and field assignment both produce an updated record — spread names the
fields it keeps, field assignment names the fields it changes. Use whichever
reads better at the call site.

## Computed keys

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

## Ragged records — reading a field that may not be there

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

## Record Builtins

```petal
keys({a: 1, b: 2})     # ["a", "b"]
values({a: 1, b: 2})   # [1, 2]
```

## See also

- [Lists](lists.md)
- [Maps](maps.md)
- [Classes and methods](classes.md)
