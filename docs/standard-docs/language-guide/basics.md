# Basics: hello world, comments and blocks

## Hello World

```petal
print("hello, world")
```

## Comments

A comment starts with `#` and runs to the end of the line. `/* … */` is a
block comment, which can sit inside a line and nests.

```petal
# a whole-line comment
let speed = 4      # a trailing comment
let area = 3 /* width */ * 2 /* height */
print(speed, area) # 4 6
```

`#!` on the first line is a shebang and is skipped. `//` is the old
line-comment marker: it still works, `petal lint` reports it, and
`petal migrate` rewrites it (`hash-comments`). A `#` directly
followed by a color-shaped word (`#f80`) is an error, because that was a
[color literal](colors.md) before `#` became the comment marker; put a
space after the `#` to write such a comment.

## Blocks and Indentation

Indentation delimits blocks. A block starts after its opener (`then`, `else`,
`do`, the `->` of a `match` arm, or the header of a `fn`, `class`, `enum` or
`match`) and ends at the first line indented less than its statements:

```petal
fn describe(n)
  if n > 2 then
    print("big")       # in the `if`
    print("really")    # still in the `if`
  print("done")        # after the `if`, still in the function

describe(3)
```

Every statement of a block starts at the same column. Indent with spaces (two
is the convention, and what `petal fmt` writes); a tab in indentation is an
error.

Code on the opener's own line is a one-line body, which runs to the end of the
line:

```petal
fn double(x) x * 2
let label = if double(2) > 3 then "big" else "small"
print(label)   # big
```

`end` closes a block too, and is optional. It is how a one-line body stops
before the end of its line (`if c then 1 else 2 end + 3`), how one holds two
statements (`if c then a; b end`), and how a block is piped onward
(`end |> join(", ")`). On a line of its own it must line up with the line that
opened its block. Code written with an `end` on every block is still valid, and
`petal migrate` removes the ones indentation makes redundant
(`end-lines`). The full rules, and the error messages, are in
[Indentation and Blocks](../syntax/indentation.md).

## See also

- [Indentation and blocks](../syntax/indentation.md): the full rules
- [Line continuation](../syntax/line-continuation.md): when a line continues onto the next
- [Commas](../syntax/commas.md)
