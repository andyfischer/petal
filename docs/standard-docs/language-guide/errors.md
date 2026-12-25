# Errors and failure

## No `try` or `catch`

Petal has no exceptions: there is no `try`, `catch`, `throw` or `raise`. A
runtime error (division by zero, an index out of range, a failed `assert`)
stops the program with a message, the source line and a stack trace, and
`petal run` exits with status 1. Nothing can catch it.

So a failure that the program expects is a **value**, and the caller checks
it. There are three idioms, from lightest to heaviest.

## `nil` and `??`

A function that may have no answer returns `nil`, and the caller supplies a
default with `??` or reads through it with `?.`:

```petal
fn find_user(users, name)
  for u in users do
    if u.name == name then return u end
  nil

let users = [{name: "Ada", age: 36}]
print(find_user(users, "Bo") ?? "nobody")       # nobody
print(find_user(users, "Ada")?.age ?? 0)        # 36
```

Many builtins work this way: `parse_int("42x")` and `parse_float` return
`nil` for text that is not a number, `json_parse` returns `nil` for text that
is not JSON, a map lookup of a missing key is `nil`, and so is a record field
that is absent (see [Records](records.md)).

```petal
print(parse_int("42x") ?? 0)   # 0
```

A list index past the end is an error, not `nil`, so `??` does not catch it
(`petal lint` warns where it knows the value is a list). `first(xs)` and `last(xs)`
are `nil` for an empty list:

```petal
let xs = []
print(first(xs) ?? "none")     # none
```

## Division by zero: `safe_div`

`/` and `%` with a zero divisor abort the program, for ints and floats alike.
Where the divisor can be zero, use `safe_div(a, b)`, which returns `nil`
instead, and pick the fallback with `??`:

```petal
let total = 10
let count = 0
print(safe_div(total, count) ?? 0)   # 0
print(safe_div(10, 4))               # 2
```

## An enum for a result with a reason

When the caller needs to know *why* something failed, return an
[enum](enums.md) with one variant for success and one for each failure, and
[`match`](match.md) on it. The match makes the caller handle both cases:

```petal
enum Parsed
  ok(value),
  err(message),

fn parse_age(text)
  let n = parse_int(text)
  if n == nil then return Parsed.err("not a number: {text}") end
  if n < 0 then return Parsed.err("negative age: {n}") end
  Parsed.ok(n)

for text in ["36", "abc", "-2"] do
  match parse_age(text)
    when Parsed.ok(n) -> print("age {n}")
    when Parsed.err(msg) -> print("error: {msg}")
```

## Bugs: `assert`

A condition that can only be false when the program itself is wrong is not a
value to return. Check it with `assert(condition, message)`, which stops the
program with that message when the condition is false. There is no separate
`panic`; `assert(false, "…")` is the way to stop on a path that should be
unreachable.

```petal
fn average(xs)
  assert(len(xs) > 0, "average of an empty list")
  sum(xs) / len(xs)

print(average([2, 4]))   # 3
```

For checks that belong in tests rather than in the program, use `test`
blocks with `expect` and `expect_eq`, which record a failure and keep going
(see [Assertions and tests](tests.md)).

## See also

- [`safe_div`](../builtins/math/arithmetic-builtins.md#safe_div), [`parse_int`](../builtins/math/arithmetic-builtins.md#parse_int)
- [Enums](enums.md) and [Pattern matching](match.md)
- [Debugging](../debugging.md): finding out why a value is wrong
