# Pattern matching

`match` tests a value against patterns, top to bottom, and runs the first arm
whose pattern matches. It is an expression, and it is also the statement for
branching on a value:

```petal
fn describe(x)
  match x
    when 0 -> "zero"
    when 1 -> "one"
    when n -> "other: {n}"

print(describe(0))    # zero
print(describe(7))    # other: 7
```

Each arm is `when pattern -> body`. A pattern is one of:

| Pattern | Example | Matches |
|---------|---------|---------|
| literal | `0`, `-1`, `2.5`, `"hi"`, `true`, `nil` | that value, as `==` would (`when 1` matches `1.0`) |
| binding | `n` | anything, and names it `n` in the arm |
| wildcard | `_` | anything, naming nothing |
| enum variant | `Shape.unit`, `Shape.circle(r)` | that variant; sub-patterns match its payload |
| list | `[]`, `[a, b]`, `[head, ...tail]` | a list of that shape |
| record | `{x: 0, y: y}` | a record with those fields; other fields are ignored |
| alternatives | `"a" \| "b"` | what either pattern matches |

Patterns nest: a list, record or variant pattern holds a pattern in each
position. A bare identifier in a pattern is always a binding, whatever its
case, so a variant must be written through its enum to be matched.

## Arm bodies

After `->` an arm's body is a statement list, like an `if` branch. It runs
until the next `when` of the same match, or the end of the match (the line
where its indentation ends, or its `end`), and its last expression is the
arm's value. A one-expression arm is the short form of the
same thing.

```petal
enum Cmd
  quit,
  move(dx, dy),
  say(text),

var x = 0
var y = 0

fn step(cmd)
  match cmd
    when Cmd.quit -> "bye"
    when Cmd.move(dx, dy) ->
      set x += dx
      set y += dy
      "moved to {get x}, {get y}"
    when Cmd.say(text) ->
      let loud = text ++ "!"
      loud

print(step(Cmd.move(2, 3)))    # moved to 2, 3
print(step(Cmd.say("hi")))     # hi!
print(step(Cmd.quit))          # bye
```

A name bound by a pattern or in a body is local to its arm. `break`,
`continue` and `return` inside a body do what they do inside an `if` branch,
so a match can steer the loop it sits in:

```petal
enum Kind
  park,
  plaza,
  road(lanes),

var lanes = 0
for k in [Kind.park, Kind.road(3), Kind.plaza, Kind.road(2)] do
  match k
    when Kind.park | Kind.plaza -> continue
    when Kind.road(n) -> set lanes += n
print(get lanes)    # 5
```

A `match` may be nested in a body: the inner one's `when`s are indented under
it, and it ends where they do.

An arm must have a body. One that does nothing is written `when _ -> nil`.
There is no `else` arm; the arm for everything else is `when _ ->`. The older
`when pattern do … end` form is still accepted.

## Enum Patterns

A variant pattern is written through its enum, like the variant itself. Its
sub-patterns match the payload fields in order.

```petal
enum Shape
  circle(radius),
  rect(w, h),
  unit,

fn area(shape)
  match shape
    when Shape.circle(r)  -> 3 * r * r
    when Shape.rect(w, h) -> w * h
    when Shape.unit       -> 1

print(area(Shape.circle(2)))    # 12
print(area(Shape.rect(2, 5)))   # 10
print(area(Shape.unit))         # 1
```

A pattern lists every payload field of its variant, with `_` for the ones it
ignores: `when Shape.rect(w, _)`. A sub-pattern can be any pattern, so
`when Shape.rect(0, _)` matches only a rect of no width, and a payload that
holds another variant or a list can be taken apart in place
(`when Event.hit(Shape.circle(r), [x, y])`).

Through a module the pattern is qualified the same way the value is:
`when shapes.Shape.unit`.

`when unit ->` is not a variant pattern. It is a binding: it matches every
value and names it `unit`.

## Or-patterns

`a | b` matches what either alternative matches. Alternatives may be
literals, variants or any other pattern, and may be nested inside one.

```petal
enum Kind
  park,
  plaza,
  road(lanes),
  lane(lanes),

fn surface(kind)
  match kind
    when Kind.park | Kind.plaza -> "open"
    when Kind.road(n) | Kind.lane(n) -> "paved, {n} wide"

fn is_vowel(ch)
  match ch
    when "a" | "e" | "i" | "o" | "u" -> true
    when _ -> false

print(surface(Kind.plaza))      # open
print(surface(Kind.lane(2)))    # paved, 2 wide
print(is_vowel("e"))            # true
```

Every alternative must bind the same names, so the body can use them
whichever one matched. `when Kind.road(n) | Kind.park` is a compile error.
A long pattern may continue on the next line, which then begins with `|`.

## Exhaustiveness

A match whose arms are all variants of one enum must have an arm for every
variant of that enum, or an arm that takes everything else (`when _ ->` or
`when name ->`). Leaving one out is a compile error that lists the missing
variants. With the `Kind` above, a match with arms for `park`, `plaza` and
`road` only is refused:

```text
this match does not cover every variant of `Kind`: no arm for `Kind.lane`
(add the missing arm, or a `when _ ->` arm for everything else)
```

So when a variant is added to an enum, every match that has to learn about it
stops compiling until it does. A catch-all arm gives that up: prefer listing
the variants when the match should handle each one.

Two kinds of arm do not count towards covering a variant: an arm with an `if`
guard, and an arm whose payload patterns can fail (`when Kind.road(2)`).
A payload of bindings and `_` cannot fail, so `when Kind.road(n)` covers
`Kind.road`.

Only such a match is checked. A match on strings, numbers or lists, or one
mixing variants with other patterns, is not held to covering anything.

`petal lint` also warns about an arm that can never run: one that repeats a
literal or a variant an earlier arm already matched, and any arm after one
that matches every value.

## When no arm matches

A match that reaches its end without any arm matching is a runtime error
naming the value and the match's position. It does not evaluate to `nil`.

```petal
fn rank(name)
  match name
    when "gold" -> 1
    when "silver" -> 2

print(rank("gold"))    # 1
```

Here `rank("tin")` stops the program with

```text
No matching pattern for value: "tin" [line 2, column 5]
```

For a match that should yield `nil` for everything else, say so with a last
arm `when _ -> nil`.

## List Destructuring

A list pattern matches a list of exactly its length, or, with `...rest` last,
of at least that length.

```petal
fn first(list)
  match list
    when [head, ...tail] -> head
    when []              -> nil

print(first([4, 5, 6]))    # 4
print(first([]))           # nil
```

## Record Patterns

A record pattern matches a record that has every field it names, each written
`field: pattern`. Fields the pattern does not name are ignored.

```petal
fn where(p)
  match p
    when {x: 0, y: 0} -> "origin"
    when {x: 0, y: y} -> "on the y axis at {y}"
    when {x: x, y: y} -> "{x}, {y}"
    when _            -> "not a point"

print(where({x: 0, y: 0}))          # origin
print(where({x: 0, y: 4}))          # on the y axis at 4
print(where({x: 2, y: 4, z: 9}))    # 2, 4
print(where({x: 2}))                # not a point
```

## Guards

A guard adds a condition to an arm. The arm is taken when its pattern matches
and the guard is true; the guard can use the names the pattern binds.

```petal
fn classify(n)
  match n
    when x if x < 0 -> "negative"
    when 0 -> "zero"
    when x if x > 100 -> "big"
    when x -> "small positive"

print(classify(-3))     # negative
print(classify(500))    # big
print(classify(7))      # small positive
```

A guard applies to the whole pattern, so with an or-pattern it is tested
whichever alternative matched.

## How a match is compiled

Arms are tried in order, and the first match wins. Consecutive arms whose
patterns are string literals, int literals or enum variants are entered
through a jump table: one hash of the value instead of a comparison per arm,
so a forty-arm match on a command name costs the same as a four-arm one. The
result is the same as trying the arms in order. `--no-opt` turns the table
off.

## See also

- [Enums](enums.md)
- [Control Flow](control-flow.md)
