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
sort([3, 1, 2])                # [1, 2, 3]
reverse([1, 2, 3])             # [3, 2, 1]
slice([1, 2, 3, 4], 1, 3)     # [2, 3]
flat([[1, 2], [3, 4]])         # [1, 2, 3, 4]
contains([1, 2, 3], 2)         # true
enumerate(["a", "b"])           # [[0, "a"], [1, "b"]]
zip([1, 2], ["a", "b"])        # [[1, "a"], [2, "b"]]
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

A key must be a number or a string, and `petal lint` reports any other key
ahead of time when it can see what the key function returns. A comparator is
called about `n log n` times where a key function is called `n` times, so
prefer `sort_by` when a key will do. See
[`sort_by`](../builtins/collections.md#sort_by) and
[`sort`](../builtins/collections.md#sort) in the Builtins Reference.

## See also

- [core/collections builtins](../builtins/collections.md)
- [Records](records.md)
- [Maps](maps.md)
