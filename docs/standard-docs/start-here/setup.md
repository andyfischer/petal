# Setup, and the shape of a program

## Setup, and the loop you will actually use

The Petal repository's `docs/Getting_Started.md` has the one-line install of the
prebuilt `petal` binary. In a checkout of this repository you can build it
instead:

```bash
make build                       # binary at cli/target/debug/petal
./tools/run-petal.ts run x.ptl  # wrapper: rebuilds if Rust source is newer
```

Hello world, and the one-liner form you will use constantly:

```bash
petal run hello.ptl
petal run -e 'print("hello, world!")'
petal hello.ptl                  # `run` is the default command
```

The inner loop that works well:

```bash
petal lint app.ptl     # fast: compiles + type-checks, never runs. Do this first.
petal run app.ptl      # then run it
```

`lint` is much cheaper than `run` and catches syntax errors, misspelled names,
arity errors, type mismatches and a few lints. Reach for it after every edit; `run` only when you
want output. More on the tooling in [§10](tooling.md).

## The 60-second shape of a program

A `.ptl` file is a sequence of statements executed top to bottom. There is no
`main`. Top-level `fn`, `class` and `enum` declarations are hoisted, so
declaration order inside a file does not matter for them.

```petal
class Task
  title: string,
  done: bool,

fn Task.label(t: Task) -> string
  let mark = if t.done then "x" else " "
  "[{mark}] {t.title}"

let tasks = [
  Task("write guide", true),
  Task("test snippets", false),
]

for t in tasks do
  print(t.label())
```

```
[x] write guide
[ ] test snippets
```

Things to notice, because each is a rule you will meet again:

- **Indentation delimits blocks.** `if … then`, `for … do`, a `fn` header and
  a `class` header open a block, and it ends at the first line indented less
  than its statements. Every statement of a block starts at the same column:
  two spaces in, no tabs. Code on the opener's own line is a one-line body
  that runs to the end of the line (`if t.done then "x" else " "`). No braces,
  and no closing keyword: `end` still closes a block, and you need it only to
  stop a one-line body before the end of its line
  (`if c then a else b end + 1`) or to give one two statements
  (`if c then a; b end`). Older code writes an `end` on every block; it is
  still valid, and `petal migrate` removes them. See
  [Indentation and blocks](../syntax/indentation.md).
- **The last expression is the return value.** `Task.label` has no `return`.
  An explicit `return expr` exists for early exit; a bare `return` returns
  `nil`. A function declared `-> nil` is the exception: it has no implicit
  return ([Implicit Return Values](../syntax/implicit-return-values.md)).
- **`{}` inside a string interpolates**, like a JS template literal but with the
  plain double quote: `"[{mark}] {t.title}"`.
- **Type annotations are optional and advisory.** `title: string` and
  `-> string` are checked at compile time and reported as *warnings*; they have
  no runtime effect. You can leave every one of them off. (The exception is
  `-> nil`, which means "this function returns nothing" and is compiled that
  way.)
- **`t.label()` is a method call**, and a method is just a function whose first
  parameter is the receiver. There is no `self`.
- **Commas are required** between list elements, and a trailing comma is fine.
- **Recursion works, including mutual recursion**, because top-level `fn`s are
  hoisted: a flood fill or a tree walk needs no forward declaration. A
  top-level `let` of literals (`let NODE_W = 140`) can be read by a hoisted
  `fn`; a `fn` that reads a value computed at run time cannot be called from
  above it, and `petal lint` warns when one is. The rules are in
  [Declaration order](../syntax/declaration-order.md).

---

Next: [Bindings: `let`, `var`, `state`](bindings.md)
