# Annotations: `@name` before a declaration

An annotation is written `@name`, or `@name(arguments)`, before a
declaration. It never changes what the program computes: it states something
for the compiler, the tools or a reader of the docs.

```petal
@tunable(0, 10) let SPEED = 4.0

@const
let KINDS = {sedan: 1200.0, van: 1800.0}

@doc("Double `n`.")
fn double(n)
  n * 2

print(SPEED, KINDS.van, double(4))   # 4.0 1800.0 8
```

This page has the syntax: where an annotation may go, what it turns into and
the errors. What each one is *for* is in
[Annotations](../language-guide/annotations.md) in the language guide, and
settings have [a page of their own](settings.md).

## The annotations

There are five, in two kinds. A program cannot define its own.

| Annotation | Kind | Goes before |
|---|---|---|
| `@const` | call | a top-level `let` |
| `@tunable`, `@tunable(min, max, step)`, `@tunable(options: […])` | call | a `let` |
| `@rigid` | call | a `let` |
| `@doc(…)` | compile-time | `fn`, `native fn`, `class`, `enum`, `let`, `var`, `state`, `memo` |
| `@module_doc(…)` | compile-time | nothing: it is a statement, the first in the file |

A **call annotation** is another spelling of a call around the declared
value. A **compile-time annotation** calls nothing: the parser stores its
arguments with the declaration, and the compiled program is the same with or
without it. The fields `@doc` and `@module_doc` take are in
[Documentation](../language-guide/annotations.md#documentation).

## What a call annotation means

`@f(a, b) let X = v` is `let X = f(v, a, b)`. The declared value goes in as
the **first** argument, before the annotation's own:

| Written | Means |
|---|---|
| `@rigid let G = 9.8` | `let G = rigid(9.8)` |
| `@tunable(0, 10) let S = 4.0` | `let S = tunable(4.0, 0, 10)` |
| `@tunable(min: 3.0, max: 12.0) let R = 7.0` | `let R = tunable(7.0, min: 3.0, max: 12.0)` |
| `@const let T = [1, 2]` | `let T = const([1, 2])` |

The parser does this rewrite, so the compiler, the tools and hosts see one
program. Neither spelling is preferred, and `petal fmt` keeps the one you
wrote.

This is not a Python decorator. `@f` passes the *value* to `f`, only the names
above are accepted, and a function cannot be wrapped. To pass a value through
a function of your own, write the call: `let X = f(v)`.

## Placement

- On the declaration's line, or on lines of its own above it. Comments and
  blank lines may sit in between.
- Before `pub`: `@tunable pub let SPEED = 4.0`.
- No space after the `@`.
- Never inside an expression. Write the call there: `apex * rigid(2.0)`.

```petal
@tunable(min: 3.0, max: 12.0)
# Metres per second.
pub let RUN = 7.0

print(RUN)   # 7.0
```

## Several on one declaration

Annotations stack, and the one nearest the declaration is innermost:
`@a @b(1) let X = v` is `let X = a(b(v, 1))`. `@doc` may go anywhere among
them, at most once:

```petal
@doc("Gravity, in px/s².") @tunable(0, 2000) let GRAVITY = 980.0
print(GRAVITY)   # 980.0
```

`@const @tunable` on literal data is an error: a setting of literals is
already static, so drop `@const`.

## Errors

| Written | Message |
|---|---|
| `@foo let X = 1` | `` `@foo` is not an annotation `` … `` write `let X = foo(1)` `` |
| `@ tunable let X = 1` | `` write the annotation `@tunable` with no space after the `@` `` |
| `pub @tunable let X = 1` | `` annotations go before `pub` `` |
| `@tunable fn f() 1` | `` `@tunable` annotates a `let`; a function takes only `@doc` `` |
| `@const var X = 1` | `` `@const` checks a top-level `let` ``: a `var` is assigned again by definition |
| `@const let X = 1` in a function, loop or block | `` `@const` checks a top-level `let`; it cannot be used inside a function, loop or block `` |
| `@const let X = random()` | `` `X` is declared `const` but is not constant ``, with the reason |
| `print(@rigid 2)` | `` `@` annotates a declaration and goes before `let` `` … `` write the call: `rigid(…)` `` |
| `@tunable` with no declaration after it | `an annotation must be followed by a declaration` |
| `@tunable(value: 3) let X = 1` | the declared value is already the first argument, so it cannot be named `value:` |
| `@doc() let X = 1` | `` `@doc` with nothing in it documents nothing `` |

On a `var` or `state`, `@tunable` runs but does nothing useful, and
`petal lint` says so (`tunable-on-var`, `dm-hint-state-init`).

`f(@x)`, which once meant `x = f(x)`, was removed. `petal migrate` rewrites
it.

## Reserved names

`const`, `tunable` and `rigid` cannot be used as the name of a function,
binding, parameter or import alias, so `const(…)` always means the
annotation. `doc` and `module_doc` are not reserved: `let doc = 1` is ordinary
code. Any of them can be a record field (`r.const`).

## See also

- [Annotations](../language-guide/annotations.md) in the language guide: what
  each one is for, and writing documentation
- [Settings: `let X = tunable(…)`](settings.md)
- [Static values and `const(…)`](../language-guide/static-values.md)
