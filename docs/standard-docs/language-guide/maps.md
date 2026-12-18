# Maps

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
[higher-order builtin](lists.md#higher-order-functions).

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
[`var`](variables.md#var-and-set) or `state var` and is written with `set`:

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

## Map builtins

The record and list builtins take a map:

```petal
let m = Map([[1, "one"], ["k", true]])
print(len(m))      # 2
print(keys(m))     # [1, "k"]
print(values(m))   # ["one", true]
print(entries(m))  # [[1, "one"], ["k", true]]
print(contains(m, "k"))   # true
print(remove(m, 1))       # Map([["k", true]])
```

`contains` asks about keys, `Map(entries(m))` rebuilds `m`, and `remove`
returns a new map.

A map prints as the call that rebuilds it (`Map([[1, "one"]])`, or `Map()`
when empty). It crosses JSON as `{"type": "map", "entries": [[key, value],
...]}`, which `json_parse` and state restore read back as a map, so a map in
`state` survives `--state-storage` and a hot reload.

## See also

- [Records](records.md)
- [core/collections builtins](../builtins/collections/index.md)
