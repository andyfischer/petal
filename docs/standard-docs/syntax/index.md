# Syntax

Pages on single points of Petal's surface syntax, each with the full rules and the
error messages. The [Language Guide](../language-guide/index.md) covers the same
ground topic by topic and links here for the details.

## Contents

- [Petal Syntax Overview](overview.md) — A compact map of the whole surface syntax.
- [Statements](statements.md) — Every statement form: `import`, `pub`, `let`, `var`, `state`, `fn`, `class`, `enum`, `test`, `return`.
- [Expressions](expressions.md) — Every expression form: blocks, `if`, `match`, loops, lambdas, calls, collections, elements.
- [Indentation and blocks](indentation.md) — Indentation and blocks: the full rules and their errors.
- [Line continuation](line-continuation.md) — When a line continues onto the next.
- [Commas](commas.md) — Where commas are needed, optional or wrong.
- [`var`: mutable cells](var.md) — `var`, `set` and `get`: mutable cells, and how they differ from `let`.
- [Sharing a cell between functions](var-sharing.md) — Containment, and mutable state shared by several functions.
- [Writing a container in place](var-in-place.md) — What `set xs[i] = v` costs, and how cells are implemented.
- [Assignment rules, capture lag, shadowing and provenance](var-rules.md) — Cross-function assignment, capture lag, lexical shadowing, and provenance.
- [Annotations: `@name` before a declaration](annotations.md) — `@const`, `@tunable`, `@rigid`, `@doc`: where they go, what they mean, their errors.
- [Settings: `let X = tunable(…)`](settings.md) — Settings: `let X = tunable(…)`, ranges and options.
- [Function overloading, named arguments and default parameters](function-overloading.md) — Overloading by argument count, named arguments, default parameters.
- [Default parameter values](default-parameters.md) — `name = expr` parameters, and how defaults meet named arguments and overloading.
- [Implicit Return Values](implicit-return-values.md) — Implicit returns, and loops that collect a list.
- [Declaration order](declaration-order.md) — Declaration order: what is hoisted and what is not.
