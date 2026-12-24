# Petal Syntax Overview

A compact map of Petal's surface syntax: every lexical form, statement, and
expression the parser accepts, each with the page that explains it. It is an
index, not a tutorial. For walkthroughs and worked examples see the
[Language Guide](../language-guide/index.md).

Petal is a hybrid functional/imperative language. **Almost everything is an
expression** — `if`, `match`, `for`, and blocks all evaluate to a value — and
the last expression of a block or function body is its implicit result
([Implicit Return Values](implicit-return-values.md)).

## Lexical structure

### Comments

A line comment starts with `#` and runs to the end of the line. A block
comment is `/* … */`; it can sit inside a line or span several, and does not
nest. Comments are ignored by the compiler and kept by `petal fmt`, which
leaves the inside of a block comment as written. A first line that starts
with `#!` (a shebang) is a comment like any other.

```petal
let x = 1   # trailing comment
# whole-line comment
let y = x /* inline */ + 2
/* a comment
   over two lines */
```

`//` is the deprecated line-comment marker. It still works, `petal lint`
reports it (`old-syntax`), and `petal migrate` rewrites it to `#`
(`hash-comments` (`petal help migrate`)).

`#` used to start a color literal (`#f80`, now `:f80`). So that
a color nobody migrated never turns into a comment, a `#` followed directly
by a color-shaped word (3, 4, 6 or 8 hex digits, then the end of the word) is
an error, not a comment: put a space after the `#` (`# fff is white`). The
error goes away once the old spelling has had time to disappear.

Inside element children a line that starts with `#` is text, not a comment
(`# of items`): write a comment there as `{/* … */}`, or as a line whose
first non-blank characters are `/*`. See
[JSX-like elements](expressions.md#jsx-like-elements).

### Identifiers and keywords

Identifiers are letters, digits and underscores, not starting with a digit. A
leading `_` has no special meaning (visibility across files is controlled by
`pub`; see the [Module System](../modules/exporting.md)). By convention
it marks an unused or internal name. A lone `_` is the wildcard pattern in
`match`.

Reserved keywords:

```
let  const  var  set  get  fn  if  else  elsif  then  for  in  while  match
when  do  end  return  break  continue  state  enum  import  pub  export
true  false  nil
```

`else if`, written on one line, is a single keyword: it continues an `if`
chain. `elsif` is its deprecated spelling; it stays reserved and keeps
working. `export` is the deprecated spelling of `pub`; it stays reserved and keeps
working. `const` is reserved too: `let X = const(e)` is an
[annotation](../language-guide/annotations.md), and the declaration
`const X = e` is its deprecated spelling.

`as` (in `import ui as u`), `class` (in `class Rect`), `native` (in
`native fn sqrt(x: num) -> float`) and
`test` (in `test "name" do`) are **contextual**: recognised only in
those positions, not globally reserved. `class` in particular stays usable as
an ordinary identifier and as the JSX attribute `<div class="…">`.

A reserved keyword is still usable as a **member name**, where nothing else
could be meant: `{when: 3, end: 10}`, `r.when`, and the same names in record
patterns.

### Literals

| Kind | Examples | Doc |
|------|----------|-----|
| int | `42`, `-3`, `0` | [Types](../language-guide/types.md#types) |
| float | `3.14`, `-0.5`, `1.0`, `.001` (leading zero optional), `1e9`, `1.5e-3`, `2E+4` (scientific) | |
| bool | `true`, `false` | |
| nil | `nil` | |
| string | `"hello"`, `"line\n"`, `"2 + 2 = {2 + 2}"` (interpolation) | [Strings](../language-guide/strings.md), [Escapes](../language-guide/strings.md#escapes) |
| raw string | `"""...multi-line, no escapes or interpolation..."""` | [Raw strings](../language-guide/strings.md#multi-line-strings-raw-triple-quoted) |
| color | `:f80`, `:ff8800`, `:f80a`, `:ff8800aa` (desugar to `{r,g,b[,a]}` records). A `:` starts a color when 3, 4, 6 or 8 hex digits follow it and the token before it is not a name or a value, so `{x:100}` and `f(a:fff)` keep their separator. `#f80` is the removed spelling (an error: `#` starts a [comment](#comments)) | [Color Literals](../language-guide/colors.md) |
| list | `[1, 2, 3]` | [Lists](../language-guide/lists.md) |
| record | `{name: "Alice", age: 30}` | [Records](../language-guide/records.md) |
| enum variant | `Color.red`, `Color.custom(255, 0, 0)` | [Enums](../language-guide/enums.md) |

In an ordinary string `{expr}` is an interpolation hole, so a literal brace is
written `"\{"` or put in a raw string. See
[String Interpolation](../language-guide/strings.md#string-interpolation).

### Separators

Statements are separated by newlines; a `;` also separates two statements on
one line. A binary operator at the end of a line, or at the start of the next
one, continues the expression ([Line Continuation](line-continuation.md)).

### Blocks

Indentation delimits blocks: the body of an `if`, a loop, a `fn`, a `match`
arm, a `class` or an `enum` is the lines indented under it, or the rest of
the opener's own line. Statements of one block start at the same column, and
a tab in indentation is an error. `end` closes a block too and is optional; on
a line of its own it must line up with the line that opened the block. See
[Indentation and Blocks](indentation.md).

**Commas are required** between adjacent elements of every comma-separated
construct. Whitespace and newlines are not separators (`[1 2]` is a parse
error); a trailing comma is always allowed. See [Commas](commas.md).

## Operators

Listed loosest to tightest binding (the parser's precedence ladder):

| Level | Operators | Notes |
|-------|-----------|-------|
| pipe | `\|>` | `x \|> f` ≡ `f(x)` (value becomes first arg) |
| logical or | `\|\|` | short-circuit |
| logical and | `&&` | short-circuit |
| nil-coalescing | `??` | `a ?? b` → `b` when `a` is `nil` or an absent record field; RHS short-circuits |
| equality | `==` `!=` | by value; see [Comparison](../language-guide/operators.md#comparison-and-logical-operators) |
| comparison | `<` `<=` `>` `>=` | |
| concat | `++` | strings and lists |
| additive | `+` `-` | scalar; also broadcasts a scalar over a list (`[1,2,3] + 10`) |
| multiplicative | `*` `/` `%` | scalar; `*` and `/` also broadcast a scalar over a list |
| unary | `-` `!` | negation, logical not (`-3` is a literal, not a negation: `-3.abs()` is `(-3).abs()`) |
| postfix | `f(...)` `x[i]` `a.b` `a?.b` `a?.[i]` | call, index, field access, optional access |

`??` binds tighter than comparison but looser than `++`, so `count ?? 0 > 5`
parses as `(count ?? 0) > 5`. On its left side, and after `?.`, a missing
record field is nil rather than an error. See
[Ragged records](../language-guide/records.md#ragged-records--reading-a-field-that-may-not-be-there).

**Assignment** is a statement, not an operator: `x = e`, plus the compound forms
`+=` `-=` `*=` `/=` `%=` `++=` `??=`
([Compound Assignment](../language-guide/operators.md#compound-assignment)). Assignment
targets may be a variable, an index (`xs[0] = v`), or a field (`p.x = v`,
including nested `a.b.c = v`; see
[Field assignment](../language-guide/records.md#field-assignment)). `set x = e` takes
the same target and compound forms; which keyword a name accepts is fixed by
its declaration (see [`var`, `set` and `get`](statements.md#var-set-and-get)).

### Sugar that desugars to calls

| Form | Desugars to | Doc |
|------|-------------|-----|
| `x \|> f(a)` | `f(x, a)` | [Pipe Operator](../language-guide/functions.md#pipe-operator) |
| `obj.method(a)` | `method(obj, a)` | [Method Syntax](../language-guide/functions.md#method-syntax), [resolution order](../language-guide/classes.md#resolution-order) |
| `:ff8800` | `{r: 255, g: 136, b: 0}` | [Color Literals](../language-guide/colors.md) |
| `@tunable(a) let X = v` | `let X = tunable(v, a)` | [Annotations](../language-guide/annotations.md#writing-an-annotation-with-) |

## Statements and expressions

The statement and expression forms have pages of their own:

- [Statements](statements.md) — `import`, `pub`, `let` and assignment, `var`, `state`, `fn`, `class`, `enum`, `test`, `break` / `continue` / `return`.
- [Expressions](expressions.md) — blocks, `if`, `match`, `for`, `while`, lambdas, calls and named arguments, collection and access forms, JSX-like elements.

## Types (optional annotations)

```petal
let n: int = 0
var total: float = 0.0
state count: int = 0
state var seen: list = []          # the annotation follows the name, before `=`

fn scale(v: float, k: float) -> float
  v * k

let double = fn(n: int) -> n * 2   # lambda params, but no lambda return type
```

`:` annotates a binding (`let`, `var`, or `state`), a parameter or a class
field; `->` annotates a named function's return type. Annotations are optional
and checked by `petal lint` as warnings, with no effect at runtime except
`-> nil`, which turns off the function's
[implicit return](implicit-return-values.md#--nil-turns-the-implicit-return-off).

A type is a single bare name: `int`, `float`, `num` (either of the two),
`bool`, `string` (alias `str`), `list`, `record`, `map`, `function`, `enum`, `nil`,
`any`, host types such as `vec2`, `vec3`, `f64_array`, `element`, `symbol`,
`handle`, `pending`, and the name of any class or enum in scope. There
are no parameterized, arrow, or structural forms. See
[Type Annotations](../language-guide/types.md#type-annotations) for the
assignability rules.

## See also

- [Language Guide](../language-guide/index.md) — the full tour with worked examples.
- [`var`: mutable cells](var.md) — `var`, `set`, `get`.
- [Function overloading, named arguments and default parameters](function-overloading.md).
- [Implicit Return Values](implicit-return-values.md) — function tails, collecting loops, `-> nil`.
- [Commas](commas.md) — where commas are required, and how `-` is disambiguated.
- [Indentation and Blocks](indentation.md) — blocks closed by indentation, the optional `end`, one-line bodies.
- [Line Continuation](line-continuation.md) — breaking a long expression across lines.
- [Inline state](../language-guide/inline-state.md) — the `state` keyword.
- [Modules and packages](../modules/index.md) — `import`, exports, resolution, `petal.toml`.
- [Builtins Reference](../builtins/index.md) — built-in functions.
