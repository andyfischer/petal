# Color Literals

A color literal is a `:` followed by hex digits, as in CSS but with `:` for the
`#`. It desugars into a record with `r`, `g`, `b` (and `a`) fields. Values are
integers 0–255.

```petal
let red = :ff0000        # {r: 255, g: 0, b: 0}
let coral = :ff7f50      # {r: 255, g: 127, b: 80}
print(coral.r)           # 255
```

Four formats are supported:

| Format | Example | Expansion |
|--------|---------|-----------|
| `:rgb` | `:f80` | `{r: 255, g: 136, b: 0}` |
| `:rgba` | `:f80a` | `{r: 255, g: 136, b: 0, a: 170}` |
| `:rrggbb` | `:ff8800` | `{r: 255, g: 136, b: 0}` |
| `:rrggbbaa` | `:ff8800aa` | `{r: 255, g: 136, b: 0, a: 170}` |

In the short 3/4-digit forms, each digit is doubled (e.g. `f` → `ff` = 255).

`:` is also the separator of record fields, named arguments and type
annotations. It starts a color only where a value can start: directly followed
by 3, 4, 6 or 8 hex digits, and not directly after a name or a value. The rule
looks at the token before the `:`, not at spaces:

```petal
let theme = {tint: :000, edge: :ff8800aa}   # colors, after the field's own `:`
let tint = :f80                             # a color
let size = {w:100, h:200}                   # separators: `w` and `h` are names
print(theme.edge.a, tint.g, size.w)         # 170 136 100
```

A color cannot follow a value or a name directly, so the body of a one-line
function takes parentheses: `fn ink() (:fff)`.

`#ff8800` is the old spelling, removed when `#` became the comment marker: it
is an error that says to write `:ff8800`. `petal migrate` rewrites it
(the `colour-literals` migration). A `"#ff8800"` inside a string was never a
literal and stays as it is.
