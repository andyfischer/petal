# Strings

## Concatenation

Use `++` to concatenate strings:

```petal
let greeting = "hello" ++ " " ++ "world"
```

## Escapes

A backslash in a double-quoted string starts an escape:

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

```petal
print("a\tb")          # a	b
print("caf\u{e9}")     # café
print(len("a\r\n"))    # 3
```

A malformed `\u{…}` is an error. Any other escape, such as `"\d"`, keeps
the backslash and the character, and `petal run` and `petal lint` warn about
it. For a regex or any text full of backslashes, use a
[raw string](#raw-triple-quoted-strings), where backslashes are literal.

## String Interpolation

Use `{}` inside strings to embed expressions:

```petal
let name = "Petal"
print("hello, {name}!")
print("2 + 2 = {2 + 2}")
```

A nested string inside a hole may be written bare or backslash-escaped; both
spellings mean the same thing:

```petal
print("{if name == "" then "anon" else name end}")
print("{if name == \"\" then \"anon\" else name end}")
```

Such a nested string has to close on the same line it opened on. Without that
rule a stray quote silently swallows the rest of the file, and the error surfaces
far from its cause.

For a literal brace, escape it or use a raw string:

```petal
print("\{" ++ name ++ "\}")   # {Petal}
print("""{""" ++ name ++ """}""")
```

A bare `"{"` is a parse error — the brace opens a hole, so the quote that was
meant to close the string opens a nested one instead.

## Raw (triple-quoted) strings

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

## String Builtins

```petal
len("hello")          # 5
split("a,b,c", ",")   # ["a", "b", "c"]
join(["a", "b"], ",")  # "a,b"
contains("hello", "ell")  # true
reverse("hello")       # "olleh"
slice("hello", 1, 3)   # "el"
index_of("hello", "l") # 2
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
[String offsets](../builtins/collections.md#string-offsets) for every builtin that takes or
returns a position.

## See also

- [core/collections builtins](../builtins/collections.md): the string functions
- [core/format builtins](../builtins/format.md): number formatting
