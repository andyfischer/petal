# Start here: writing Petal

This is a *how to write it* guide, not a reference. It assumes you already
program in something (JavaScript, Python, Rust, Lua) and want to be productive
in Petal in an afternoon. It covers the shape of a Petal program, the handful of
rules that differ from what you are used to, and — the part most guides skip —
how to use the `petal` tooling to answer questions about your own code instead
of guessing.

For the exhaustive rules, see the [Language Guide](../language-guide/index.md),
[Builtins](../builtins/index.md) and `petal help <command>`. This guide links into them
rather than repeating them.

## Finding things

`petal help <word>` looks the word up everywhere in these guides: a page
(`petal help maps`), a heading (`petal help escapes`) or a builtin
(`petal help split`, which prints just that function's entry). A word that
names nothing exactly lists the pages that use it, best first. When several
things share a name, the best match prints and the rest are listed under
`Also:` at the end. `petal help <topic> --toc` lists a topic's pages or
sections, `--brief` lists a directory's pages with a line each, and
`petal package doc <package>` documents a package or one of your own modules
(`petal package doc core` is an overview, `petal package doc core --brief` an index of the
core builtins).

## When a value is wrong

Ask Petal before you read the whole program or add prints. `petal why` runs
the program and shows how a value was made, with the real numbers, through
every call, branch and field on the way:

```
$ petal why total pay.ptl
total = 1350.0  (from pay(hours: 45, base: 20))   pay.ptl:6  let total = pay(45, 20)
  r = 1.5  (from rate(hours: 45))                 pay.ptl:3  let r = rate(hours)
    hours > 40 = true                             pay.ptl:1  fn rate(hours) if hours > 40 then 1.5 else 1.0 end
```

| You have | Ask |
|---|---|
| a wrong line of output | `petal why "Total 1350" main.ptl`, quoting what was printed |
| a wrong variable | `petal why total main.ptl`, or `petal why pay.r main.ptl` inside a function |
| a suspicious line | `petal why pay.ptl:12 main.ptl` |
| a value you want to change | `petal affects TAX main.ptl` lists the lines it reaches |
| an output you want to be something else | `petal solve main.ptl --want "moon.x = 616"` finds the numbers to edit; add `--allow ORBIT` for each number that may change |
| a bug late in a long run | `petal run --runs 400 --save s.json main.ptl`, then `petal run --from s.json main.ptl` as often as you like |

A failed `petal test` and a runtime error print the first steps of the same
trace by themselves.

## Coming from Python, JavaScript or Rust

The spellings that trip people up first. Most of them are errors whose
message names the Petal form, so `petal lint` tells you too.

| You might write | In Petal |
|---|---|
| `and`, `or`, `not` | `&&`, `\|\|`, `!` |
| `"a" + "b"` | `"a" ++ "b"`, or interpolation: `"{a}{b}"` ([Strings](../language-guide/strings.md)) |
| `for i in 0..n`, `range(n)` | `for i in range(0, n) do` (the end is excluded) |
| `for x in xs:` / `for x in xs {` | `for x in xs do`, body indented on the next lines |
| `if c:` / `if c {` | `if c then`; also `if c then a else b` as an expression |
| `elif`, `elsif` | `else if` |
| `match` / `switch` arms `1 -> …`, `case 1:` | `when 1 -> …`; the catch-all is `when _ -> …` ([Pattern matching](../language-guide/match.md)) |
| `import model`, `from model import f` | `import ./model: f` for `model.ptl` beside this file, where it is declared `pub fn f` |
| `// comment` | `# comment` |
| `## doc comment`, `/** … */` | `@doc("…")` before the declaration ([Annotations](../language-guide/annotations.md)) |
| `null`, `None`, `undefined` | `nil` |
| `try` / `catch`, `throw`, `Result<…>`'s `?` | none: return `nil` or an enum, and check it ([Errors](../language-guide/errors.md)) |
| `let [a, b] = pair`, `for (k, v) in …` | no destructuring in `let` or `for`: `match pair` / `when [a, b] -> …`, or `pair[0]` |
| `a & b`, `a \| b`, `a << n` | `bit_and(a, b)`, `bit_or(a, b)`, `bit_shl(a, n)` (also `bit_xor`, `bit_not`, `bit_shr`) |
| `a ** b` | `pow(a, b)` |
| `xs.push(x)`, `xs.pop()` | `xs = append(xs, x)`; `last(xs)` and `xs = drop_last(xs)` (`push`/`pop` are deprecated) |
| `len(xs)`, `xs.length`, `xs.len()` | all work on a list or string; `len(xs)` is usual. A map's size is `len(m)` |
| `fn(x) -> total = x` (assignment in an arrow lambda) | an arrow body is one expression; use the block form `fn(x) set total += x end` with a `var total`, or a `for` loop |
| `x.field = v` mutating a shared object | values are immutable: it rebinds `x` to a changed copy ([Values are immutable](immutable-values.md)) |
| `"${x}"` | `"{x}"`. The `$` is an ordinary character: `"${x}"` prints `$4.90`, right for money unless `x` has its `$` already |
| `7 / 2` is `3.5` | `/` on two ints drops the remainder (`3`); write `7.0 / 2` |

## Contents

- [Petal in one page](primer.md) — The least you need to change a Petal program. `petal init` puts it in a new project as `AGENTS.md`.
- [Setup, and the shape of a program](setup.md) — Installing, the edit-lint-run loop, and what a Petal program looks like.
- [Bindings: `let`, `var`, `state`](bindings.md) — `let`, `const(…)`, `var`/`set`/`get` and `state`.
- [Values are immutable](immutable-values.md) — Values are immutable: indexing, grids, helpers that write shared data.
- [Numbers and strings — the four things that bite](numbers-and-strings.md) — The four things about numbers and strings that bite.
- [Control flow you should know before you write anything](control-flow-basics.md) — `else if`, `for` as a value, `match`.
- [Data: records, classes, enums, and absent fields](data-shapes.md) — Records, classes, enums, and fields that may be absent.
- [Idioms that make Petal code read like Petal](idioms.md) — Idioms that make Petal code read like Petal.
- [The builtins you will actually use](everyday-builtins.md) — The builtins you will actually use, and determinism.
- [The tooling](tooling.md) — `petal lint`, `fmt`, `suggest`, `refactor`, `why`, dumps and editors.
- [A UI app, without a window](ui-apps.md) — `import ui`, and running and testing it with `--host ui-headless`.
- [A debugging recipe](debugging-recipe.md) — A step-by-step recipe for a bug, and common errors.
- [Where to go next](next-steps.md) — Where to go next.
