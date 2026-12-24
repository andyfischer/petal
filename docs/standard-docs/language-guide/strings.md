# Strings

## Concatenation

Use `++` to concatenate strings:

```petal
let greeting = "hello" ++ " " ++ "world"
```

`+` on strings is an error; the message names `++`. `++` turns a number on
either side into text (`"n=" ++ 5` is `"n=5"`), and
[interpolation](#string-interpolation) is usually nicer than either.

### Building a long string: collect, then `join`

Strings are immutable values, so `s ++= x` copies all of `s` to make the
longer string. In a loop that makes the whole build quadratic: 400,000
appends of a short line take about 30 seconds this way and half a second the
way below. Collect the pieces in a list and `join` them once:

```petal
let lines = for i in range(0, 3) do
  "row {i}"
let text = join(lines, "\n")
print(len(lines))   # 3
```

A few appends are fine; the cost only shows when the loop runs thousands of
times.

## Escapes

A backslash in a double-quoted string starts an escape. A
[raw string](#multi-line-strings-raw-triple-quoted) has no escapes at all.

| Escape | Means |
|---|---|
| `\n` | newline |
| `\t` | tab |
| `\r` | carriage return |
| `\0` | NUL character |
| `\\` | backslash |
| `\"` | double quote |
| `\{` `\}` | literal brace (not an interpolation hole) |
| `\u{hex}` | the Unicode character with that code point, 1 to 6 hex digits: `"\u{e9}"` is `é` |
| any other, e.g. `\d` | kept as written, backslash and all, with a warning |

```petal
print("a\tb")          # a	b
print("caf\u{e9}")     # café
print(len("a\r\n"))    # 3
```

A malformed `\u{…}` is an error. Any other escape, such as `"\d"`, keeps
the backslash and the character, and `petal run` and `petal lint` warn about
it. For a regex or any text full of backslashes, use a
[raw string](#multi-line-strings-raw-triple-quoted), where backslashes are literal.

## String Interpolation

Use `{}` inside strings to embed expressions:

```petal
let name = "Petal"
print("hello, {name}!")
print("2 + 2 = {2 + 2}")
```

A `$` before the brace is an ordinary character, not part of the
interpolation as in JavaScript: `"${price}"` prints a dollar sign and then the
price.

A nested string inside a hole may be written bare or backslash-escaped; both
spellings mean the same thing:

```petal
let name = "Petal"
print("{if name == "" then "anon" else name end}")
print("{if name == \"\" then \"anon\" else name end}")
```

Such a nested string has to close on the same line it opened on. Without that
rule a stray quote silently swallows the rest of the file, and the error surfaces
far from its cause.

For a literal brace, escape it or use a raw string:

```petal
let name = "Petal"
print("\{" ++ name ++ "\}")   # {Petal}
print("""{""" ++ name ++ """}""")
```

A bare `"{"` is a parse error — the brace opens a hole, so the quote that was
meant to close the string opens a nested one instead.

## Multi-line strings (raw, triple-quoted)

Use `"""..."""` for a raw, multi-line string. The contents are captured
verbatim: `{` and `}` are literal (no interpolation), backslashes are not
treated as escapes, and raw newlines are allowed. This is handy for embedding
source code or any text full of braces and quotes:

```petal
let src = """
    fn step(input)
        str(input) ++ "!"
    step
"""
```

Everything between the quotes is kept, including the newline right after the
opening `"""` and the indentation of each line. So `src` above starts with
`"\n"`. Start the text on the same line as the quotes when you don't want it:

```petal
let a = """
one"""
let b = """one"""
print(len(a), len(b))   # 4 3
```

Ordinary double-quoted strings may also span multiple lines, but a `{` inside
them starts an interpolation hole — use a raw string when you want braces to be
literal. (A string nested *inside* a hole is the one exception: it must close on
the line it opened on.)

Write a regular expression as a raw string. In a double-quoted string a
quantifier opens a hole (`"\\d{1,2}"` is a parse error, and `"\\d{4}"`
silently inserts the number 4), and every backslash has to be doubled. In a raw
string the pattern reads as it does everywhere else:

```petal
let date = """^\d{4}-\d{1,2}-\d{1,2}$"""
```

`petal lint` reports a hole that holds only a number (`quantifier-hole`).

## Embedding JSON

JSON is full of braces, and every `{` in a double-quoted string opens an
interpolation hole. Write fixed JSON as a raw string. To build JSON from
values, use `json_stringify` from the `json` package rather than gluing text;
if you must write it by hand in a double-quoted string, escape each brace as
`\{` and `\}`:

```petal
import json

let fixed = """{"name": "Ada", "tags": ["x", "y"]}"""
print(json_parse(fixed).tags[1])                 # y

let name = "Ada"
print(json_stringify({name: name, age: 36}))     # {"name":"Ada","age":36}
print("\{\"name\": \"{name}\"\}")                # {"name": "Ada"}
```

See [json builtins](../builtins/json.md).

## String Builtins

```petal
print(len("hello"))   # 5
print(split("a,b,c", ",")) # ["a", "b", "c"]
print(join(["a", "b"], ",")) # a,b
print(contains("hello", "ell")) # true
print(reverse("hello")) # olleh
print(slice("hello", 1, 3)) # el
print(index_of("hello", "l")) # 2
```

## Characters and Offsets

A string position counts **characters** (Unicode code points), never bytes.
`len`, `slice`, `index_of` and indexing all use that one unit, so they compose:

```petal
let name = "Óscar Delgado"
print(len(name))                         # 13
print(name[0])                           # Ó
print(name[-1])                          # o
print(slice(name, 0, index_of(name, " ")))  # Óscar
```

`s[i]` gives a one-character string. As with a list, a negative index counts
from the end and an index out of range is an error; `char_at(s, i)` gives `""`
instead. `for c in chars(s)` visits each character in turn.

These are constant-time on ASCII text. On a string with non-ASCII characters
they walk to the position, resuming from the previous one, so reading a string
front to back stays linear.

When you do need the encoded size, for a wire format or a storage limit,
`byte_len(s)` and `byte_slice(s, start, end)` count UTF-8 bytes. See
[String offsets](../builtins/collections/index.md#string-offsets) for every builtin that takes or
returns a position.

## See also

- [core/collections builtins](../builtins/collections/index.md): the string functions
- [core/format builtins](../builtins/format.md): number formatting
