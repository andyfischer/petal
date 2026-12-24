# Lists

```petal
let nums = [1, 2, 3]
print(nums[0])        # 1 (zero-indexed)
nums = append(nums, 4)   # append returns a new list — rebind to keep it
print(len(nums))      # 4
```

Lists are immutable values: `append` produces a new list rather than changing
the original, so `let b = append(a, x)` leaves `a` untouched. Grow an
accumulator by rebinding the variable (`xs = append(xs, x)`).

**Commas are required** between elements — here and in every other
comma-separated construct (call arguments, parameters, record literals, enum
declarations, and the matching patterns). Neither whitespace nor a newline
separates elements: `[1 2]` is a parse error. A trailing comma before the
closing delimiter is always allowed, so a list may be written one element per
line:

```petal
let xs = [
    1,
    2,
    3,
]
print(len(xs))    # 3
```

See [Commas](../syntax/commas.md) for the full rule.

## List Builtins

```petal
print(sort([3, 1, 2]))         # [1, 2, 3]
print(reverse([1, 2, 3]))      # [3, 2, 1]
print(slice([1, 2, 3, 4], 1, 3)) # [2, 3]
print(flat([[1, 2], [3, 4]]))  # [1, 2, 3, 4]
print(contains([1, 2, 3], 2))  # true
print(enumerate(["a", "b"]))    # [[0, "a"], [1, "b"]]
print(zip([1, 2], ["a", "b"])) # [[1, "a"], [2, "b"]]
```

## Higher-Order Functions

```petal
map([1, 2, 3], fn(x) -> x * 2)              # [2, 4, 6]
filter([1, 2, 3, 4], fn(x) -> x > 2)        # [3, 4]
reduce([1, 2, 3], 0, fn(acc, x) -> acc + x) # 6
```

## Sorting

`sort(list)` orders numbers and strings. For records, a descending order or an
order of your own, `sort_by(list, key, descending?)` sorts by a key read off
each element; reach for it first. `sort(list, compare)` takes a comparator of
two elements, for an order a single key cannot express. All three return a new
list, and the sorts are stable.

```petal
let rows = [{name: "Ada", score: 3}, {name: "Bo", score: 9}, {name: "Cy", score: 3}]

sort_by(rows, fn(r) -> r.score)           # Ada, Cy, Bo
sort_by(rows, fn(r) -> r.score, "desc")   # Bo, Ada, Cy
sort(rows, fn(a, b) -> a.score < b.score) # lowest score first
```

A `sort_by` key must be a number or a string. A list, a record, a bool or
`nil` is an error, and `petal lint` reports it ahead of time when it can see
what the key function returns. To sort by several keys, chain `sort_by`
calls, least significant key first; the sorts are stable, so the earlier order
survives among ties:

```petal
let rows = [{name: "Cy", score: 3}, {name: "Bo", score: 9}, {name: "Ada", score: 3}]
let ranked = sort_by(sort_by(rows, fn(r) -> r.name), fn(r) -> r.score, "desc")
print(map(ranked, fn(r) -> r.name))   # ["Bo", "Ada", "Cy"]
```

### The comparator contract

`sort(list, compare)` calls `compare(a, b)` with two elements, and it returns
either:

- a **number**: negative when `a` comes first, positive when `b` comes first,
  zero for a tie (which keeps the original order); or
- a **bool**: `true` when `a` comes first.

`b.score - a.score` sorts numbers descending. Strings cannot be subtracted, so
compare them with `<` and `>`. The same two-key sort as above, as one
comparator:

```petal
let rows = [{name: "Cy", score: 3}, {name: "Bo", score: 9}, {name: "Ada", score: 3}]

# Highest score first; ties by name.
let ranked = sort(rows, fn(a, b)
  if a.score != b.score then b.score - a.score
  else if a.name < b.name then -1
  else if a.name > b.name then 1
  else 0
)
print(map(ranked, fn(r) -> r.name))   # ["Bo", "Ada", "Cy"]
```

A comparator is called about `n log n` times where a key function is called
`n` times, so prefer `sort_by` when a key will do. See
[`sort_by`](../builtins/collections/higher-order-builtins.md#sort_by) and
[`sort`](../builtins/collections/higher-order-builtins.md#sort) in the Builtins Reference.

## See also

- [core/collections builtins](../builtins/collections/index.md)
- [Records](records.md)
- [Maps](maps.md)
