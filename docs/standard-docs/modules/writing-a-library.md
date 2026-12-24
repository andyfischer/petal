# Writing a library

How to write a package other programs import: how to lay it out, what to
export, and the few edges that are easy to trip on. The examples come from
`bloom`, the UI component library bundled with `petal` (`petal package doc bloom`).

## One package, one facade

```text
bloom/petal.toml
bloom/src/bloom.ptl      the facade: what a bare `import bloom` loads
bloom/src/button.ptl     `import bloom/button`
bloom/src/menu.ptl       `import bloom/menu`
```

```toml
[package]
name = "bloom"
version = "0.1.0"
modules = "src"

[dependencies]
text_layout = { path = "../text-layout" }

[requires]
ui = ">=0.1"
```

- The manifest's `name` is the package's name, wherever its directory is. It
  is the first segment of an import path, so it must be an identifier.
- `[dependencies]` lists the packages your modules import, and `[requires]`
  the interfaces the host has to provide ([Manifest](manifest.md)).
- Inside the package, reach a sibling with `import ./motion`. That and
  `import bloom/motion` are the same module, with one set of module-level
  `var`s and `state` ([Module identity](importing.md#module-identity)).

The facade is a module named like the package that re-exports the rest:

```petal ignore
# src/bloom.ptl
pub import ./button           # every export, with whole overload sets
pub import ./menu
pub import ./theme: accent    # or a selection; a missing name is an error
```

A name you add to `button.ptl` is published without an edit to the facade.
See [Re-exporting](exporting.md#re-exporting).

## Import what you use, in every file

An import reaches only the file it is written in. Each module that draws
says `import ui`, and each that calls `noise` says `import noise`; only the
`core` builtins and `std` are in scope everywhere.

If your library is built on a package and exports a name that package also
has, a program that imports both gets yours, and the other stays reachable
by its qualifier (`ui.button`).
[Which name wins](importing.md#which-name-wins) has the full order.

## Components keep their own state

`state` inside a library function is keyed by the call path, so each place
that calls it has its own slot. This is a complete, reusable animated value:

```petal
pub fn ease_flag(on, rate)
  state v = 0.0               # one per call site, not one per function
  let goal = if on then 1.0 else 0.0
  v += (goal - v) * rate
  v
```

Two buttons never share a hover fade, and a button in a `for` loop gets one
per iteration. Callers pass no ids and no state record. For facts the whole
library shares (which menu is open, who has focus), use a `state` or `var`
at the top level of a module. See
[Inline state](../language-guide/inline-state.md).

Immediate-mode drawing has no layers. To put a menu above what is drawn
after it, keep a list of closures in a module-level `var` and have the app
call one function at the end of its frame that runs them.

## Overloads across modules

When a name you define is already in scope from an import, your function
joins its overload set: you add the arities you define and win the ones you
both have ([Function overloading](../syntax/function-overloading.md#sets-merge-across-modules)).

- **Arity is the only thing that tells variants apart.** If `ui` already has
  a four-argument `draw_text`, your four-argument `draw_text` replaces it
  for your importers instead of adding a meaning. Pick another name, or take
  an options record.
- **A `let`, a record or a builtin native does not merge.** It shadows the
  whole name.

## Document and test it

- Give every `pub` item a `@doc(…)` and the facade a `@module_doc(…)`
  ([Annotations](../language-guide/annotations.md)). `petal package doc <package>`
  prints them, and `petal lint --rules-enable=undocumented-pub` lists what
  is missing.
- Put `test` blocks beside the code. They never run in an importer's program
  ([Testing](../testing.md)).

## Share it

Users add the package to their own `petal.toml`, as a path or as a git
repository pinned to a tag: `petal package add bloom --path ../bloom`. See
[Package manager](package-manager.md) and, for what a host does to ship a
library of its own, [Embedding](embedding.md).
