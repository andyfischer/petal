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

## Contents

- [Setup, and the shape of a program](setup.md) — Installing, the edit-lint-run loop, and what a Petal program looks like.
- [Bindings: `let`, `var`, `state`](bindings.md) — `let`, `const(…)`, `var`/`set`/`get` and `state`.
- [Values are immutable](immutable-values.md) — Values are immutable: indexing, grids, helpers that write shared data.
- [Numbers and strings — the four things that bite](numbers-and-strings.md) — The four things about numbers and strings that bite.
- [Control flow you should know before you write anything](control-flow-basics.md) — `else if`, `for` as a value, `match`.
- [Data: records, classes, enums, and absent fields](data-shapes.md) — Records, classes, enums, and fields that may be absent.
- [Idioms that make Petal code read like Petal](idioms.md) — Idioms that make Petal code read like Petal.
- [The builtins you will actually use](everyday-builtins.md) — The builtins you will actually use, and determinism.
- [The tooling](tooling.md) — `petal lint`, `fmt`, `suggest`, `refactor`, `explain`, dumps and editors.
- [A debugging recipe](debugging-recipe.md) — A step-by-step recipe for a bug, and common errors.
- [Where to go next](next-steps.md) — Where to go next.
