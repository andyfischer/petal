# Numbers and strings — the four things that bite

None of these produce an error. They produce a wrong answer, quietly, which is
why they are worth a page this early.

**`/` between two ints truncates.** There is no separate integer-division
operator; `/` is integer division when both sides are ints, and float division
as soon as either side is a float. It truncates *toward zero*, so it is not
`floor` on negatives. `%` is a remainder that follows the sign of the left
operand — not Python's always-positive modulo, so it does not wrap a negative
index for you.

```petal
print(7 / 2)          # 3     — not 3.5
print(-7 / 2)         # -3    — toward zero, not -4
print(7.0 / 2)        # 3.5   — one float is enough
print(float(7) / 2)   # 3.5   — how to force it
print(-1 % 5)         # -1    — not 4
print((-1 % 5 + 5) % 5)   # 4 — the wrap you probably meant
```

**Ints overflow loudly.** `9223372036854775807 + 1` aborts the run with
`Integer overflow when trying to add` rather than wrapping. Hand-rolling a
linear-congruential PRNG is the usual way to meet this; keep the modulus small
or work in floats.

**`floor`, `ceil` and `round` return floats** when given one, so an index has to
be cast: `xs[int(floor(t))]`, not `xs[floor(t)]`. They are int-preserving in the
other direction — `floor(7 / 2)` is the int `3`.

**Strings concatenate with `++`, never `+`.** `"a" + "b"` is a hard error (a
good one — it names `++` in the message). `++` also stringifies a number on
either side, and interpolation is usually nicer than either:

```petal
let n = 5
print("n=" ++ n)          # n=5
print("n={n}")            # n=5   — prefer this
print(str(n) ++ "!")      # 5!    — `str` converts explicitly
```

**Every `{` in a string literal opens an interpolation hole**, so hand-written
JSON or a brace-bearing format string fails with
`Expected string part in interpolation, got Colon`. Escape the brace: `"\{"`.

```petal
print("\{\"a\": 1}")     # {"a": 1}
```

(For real JSON, `import json` gives you `json_stringify` and `json_parse`; see
[The builtins you will actually use](everyday-builtins.md).)

**`nil` compares with `==` and `!=`**, and every other value is `!= nil`. So
`last(xs) == nil` and `if x != nil then …` both work; `??` is the
shorthand for the common "or a default" case, and `?.` for reading a field of
something that may be nil.

**Repeat a string with `repeat(s, n)`**, which every ASCII-rendering program
wants (there is no `"-" * 20`):

```petal
print(repeat("-", 20))
print("[" ++ repeat("#", 3) ++ repeat(".", 7) ++ "]")   # [###.......]
```

**Do not build a long string by appending in a loop.** `out = out ++ piece`
makes a new string each time, copying everything written so far, so `n` appends
cost on the order of `n²` bytes — unnoticeable for a 40-column row, seconds for
a 1 MB report. Collect the pieces in a list and `join` them once:

```petal
let rows = for i in range(0, 3) do "row {i}" end
print(join(rows, "\n"))
```

`petal lint` rewrites the plain repeat loop (`for … do out = out ++ s end`) to
`repeat` for you. `pad_start(s, width)` / `pad_end` right- and left-align a
column, and `trim(s)`, `starts_with(s, prefix)` and `ends_with(s, suffix)` cover
the usual line parsing — between them most table and board rendering is a
one-liner.

**The operator set is small, and the boolean ones are symbols.** There is no
`not` / `and` / `or`. Those parse as identifiers, and the error says which
symbol to write: ``Expected ',' between arguments — Petal spells logical not
as `!` ``.

| | |
|---|---|
| arithmetic | `+  -  *  /  %` (and `+=  -=  *=  /=  %=`) |
| string | `++` (concatenate, and `++=`), `"{expr}"` (interpolate) |
| comparison | `==  !=  <  <=  >  >=` |
| boolean | `&&  \|\|  !` — short-circuiting |
| absent fields | `??` (fallback, and `??=`), `?.` (optional read) |
| other | `\|>` (pipe into first argument) |

**Put spaces around `<`.** Petal has a JSX-like element syntax, so a `<` with no
space after it opens a tag: `a<b` fails with `Expected ',' between arguments`,
while `a < b` compares. `>` is unambiguous and needs no space, which makes this
one asymmetric and easy to misread — space both, always.

---

Next: [Control flow you should know before you write anything](control-flow-basics.md)
