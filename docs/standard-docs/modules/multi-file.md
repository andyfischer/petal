# Multi-file programs

## How a multi-file program runs

- A module's top-level statements run **exactly once**, before the code of
  any file that imports it. Modules run in dependency order, then the entry
  file. So `let palette = {...}` at a module's top level is computed before
  any importer touches `palette`. Keep top-level side effects small; the
  language does not forbid them.
- The `core` builtins and `std` are visible in every file. Every other name
  is visible only in a file that imports it: an import in one module does
  not reach the files that import that module.
- Each file has its own scope. A `let x` in one module never collides with
  a `let x` in another.

### Collisions are loud, shadowing is quiet

A selective import is an explicit request, so a conflict with another
explicit request is a compile error naming both sides:

- `import ./a: draw` and `import ./b: draw` —
  `'draw' is imported from both 'a' and 'b'`.
- `import ./a: draw` plus a top-level `fn draw` in the same file —
  `'draw' is imported from 'a' but is also declared in this file`.
- `import ./a as x` and `import ./b as x` —
  `'x' is already an alias for module 'a' and cannot also alias 'b'`.

Everything else is [the tier order](importing.md#which-name-wins), and it is silent: a
declaration over a plain import, a selective import over a plain one, any
of them over the prelude. `let m1 = 5` after `import ./m1` just rebinds the
name. Two plain imports that offer one name are neither: they are an error
only where the name is used bare.

### `state` in modules

A [`state`](../language-guide/inline-state.md) slot is keyed by where it is declared,
and the module is part of that key. Two modules declaring `state scroll`
get two slots, as do two functions declaring `state row`. The entry file's
keys are unchanged by the module system, so a single-file program's
hot-reload state is unaffected.

Moving a `state` declaration to another file, or renaming a module, changes
its key and drops that state on the next reload — the same as renaming the
variable. The module half of the key is the module's [canonical
name](importing.md#module-identity), so it does not depend on how any importer spelled
the path — but a loose file's name is its path from the entry file, and
moving a directory of modules into a package (giving it a `petal.toml`)
renames them from `./level` to `<package>/level`. (Before 2026-11-03 a loose
file was named without the `./`, as `level`, so state saved by an older
build for a loose module does not carry over.)

## Errors name the file

An error in the entry file looks as it always has:

```
Cannot add int and nil [line 4, column 3]
```

An error in an imported module names it:

```
Cannot add int and nil [bad.ptl line 2, column 3]
```

Source snippets, `Caused by:` provenance and stack traces all show the
right file. A stack trace that crosses into a module names the entry file on
its own frames too, so no frame is left bare beside a named one:

```
Stack trace:
  in boom() [m.ptl line 6, column 3]
  in go() [main.ptl line 3, column 3]
  in outer() [main.ptl line 5, column 1]
```

(A trace that stays in the entry file, and `-e` code, which has no file
name, keep the bare `[line N, column M]`.)
