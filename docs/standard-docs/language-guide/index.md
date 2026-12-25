# Petal Language Guide

This is a user-facing reference for the Petal programming language. It covers all syntax,
types, operators, and features with examples.

For a compact, reference-style map of the whole surface syntax, see
[Syntax Overview](../syntax/overview.md). A few topics have their own pages, and
this guide only summarises them: [`var`, `set` and `get`](../syntax/var.md),
[overloading, named arguments and default parameters](../syntax/function-overloading.md),
[implicit returns and collecting loops](../syntax/implicit-return-values.md), and
the [`state` keyword](inline-state.md). For built-in functions (math,
collections, color, vectors, autodiff, etc.) see [Builtins Reference](../builtins/index.md);
the everyday ones are in scope everywhere and the domain sets are one
`import` away ([Modules and imports](imports.md)). For
the `petal` CLI, see `petal help` and `petal help <command>`.

Coming from another language? [Start here](../start-here/index.md#coming-from-python-javascript-or-rust)
has a table of the spellings that differ (`&&` for `and`, `++` for string
`+`, `range(a, b)` for `a..b`, `else if`, `when` in match arms, no
`try`/`catch`).

## Contents

- [Basics: hello world, comments and blocks](basics.md) — A first program, comments, and how indentation makes blocks.
- [Variables](variables.md) — `let`, `var`/`set`/`get`, settings with `tunable(…)`, and `const(…)`.
- [Annotations](annotations.md) — `@const`, `@tunable`, `@rigid` and doc comments on declarations.
- [Types and type annotations](types.md) — The built-in types and the optional `: type` annotations.
- [Operators](operators.md) — Arithmetic, vectors, compound assignment, comparison and logic.
- [Strings](strings.md) — Concatenation, interpolation, raw strings, string builtins, characters.
- [Control Flow](control-flow.md) — `if`/`else`, `for` loops (and loops that build lists), `while`, `break`.
- [Functions](functions.md) — `fn`, named and default arguments, lambdas, closures, pipes, method syntax, overloading.
- [Lists](lists.md) — List literals, list builtins, higher-order functions, sorting.
- [Records](records.md) — Records, field assignment, paths as data, spread, computed keys, absent fields.
- [Maps](maps.md) — `Map()`: lookup tables keyed by any value.
- [Color Literals](colors.md) — `#rgb` / `#rrggbb` color literals.
- [Enums](enums.md) — `enum` declarations, payload fields, constant data, methods on enums.
- [Classes and methods](classes.md) — `class`, methods, how a method call is resolved, the built-in `Rect`.
- [Pattern matching](match.md) — `match`, patterns, guards, exhaustiveness.
- [Errors and failure](errors.md) — No exceptions: `nil` and `??`, `safe_div`, a result enum, `assert`.
- [State](state.md) — `state`, `memo` and `speculate` in brief.
- [JSX-like Elements](elements.md) — JSX-like element syntax for UI trees.
- [Modules and imports](imports.md) — `import` and `export` in brief.
- [Assertions and tests](tests.md) — `assert`, `test` blocks and expectations in brief.
- [Automatic Differentiation](autodiff.md) — Automatic differentiation in brief.

## In depth

- [Inline state: the `state` keyword](inline-state.md) — The `state` keyword in full: nesting, loops, keys, callbacks, hot reload.
- [Static values and `const(…)`](static-values.md) — Static values and `const(…)`: what is static, what is kept between runs.
- [Static values: hot reload, limits and host natives](static-values-reload.md) — What an edit under a running program does to kept values, values that cannot be kept, constant natives.
- [Cached results: the `memo` keyword](memo.md) — The `memo` keyword: cached results by key.
- [Undo, rewind and snapshots](undo.md) — Keeping an earlier state and going back to it.
- [`speculate`: a hypothetical call](speculate.md) — `speculate`: a hypothetical call whose effects are put back.
- [Differentiation and solving: the `autodiff` package](differentiation.md) — The `autodiff` package: `deriv`, `jacobian`, `solve`.
- [Function Introspection (experimental)](function-introspection.md) — `fn_info`, `code_hash`, `fn_ast` (experimental).
