# Importing

There are three forms:

```petal ignore
import hud                      # every export bare, plus the qualifier: draw_score(), hud.draw_score()
import hud as h                 # the same, with the qualifier renamed: draw_score(), h.draw_score()
import hud: draw_score, margin  # only these names, and no qualifier
```

A **plain import** is the default. It binds every name the module exports,
bare, and it binds the module's *qualifier* — the last segment of the path —
so both `draw_score()` and `hud.draw_score()` work. `as` renames the
qualifier. A **selective import** names exactly what it wants and binds
nothing else, the qualifier included.

Import statements must come before every other statement in the file.
Putting one later is an error, and so is putting one inside a function, a
block or a test:

```
Error: import statements must appear before any other statement
Error: an `import` is only allowed at the top of a file, before any other statement, not inside a function, a block or a test
```

An import also ends at the end of its line (or at a `;`). Whatever follows it
on the line is an error that names the usual fix: a hyphenated name must be
quoted (`import "./my-mod" as my_mod`), a path uses `/` and not `.`
(`import ui/hud`), an import names a module and not a file (no `.ptl`), and a
selective import cannot rename (`import m: v as w`).

A qualifier is only usable through `.`: writing `hud` on its own
(`let x = hud`, `print(hud)`) is an error suggesting `hud.<name>` or a
selective import — unless the name is also a value: the module exports a
name spelled like itself (`import noise` where `noise` exports `fn noise`),
or a builtin is called that. Then the bare name is the value, and
`noise.fbm(…)` still reaches the module's exports. A declaration of the
file's own (`let noise = …`, a parameter called `noise`) takes the name
back entirely, as shadowing always does.

## Which name wins

A bare name is looked up in four tiers, strongest first:

1. a declaration in the file,
2. a name imported selectively,
3. a name from a plain import,
4. the implicit prelude — the core builtins and [`std`](search-path.md#the-standard-prelude).

A higher tier shadows a lower one silently, like any other shadowing in
Petal: a file that declares `fn draw` and imports a module exporting `draw`
gets its own.

**Two plain imports that offer the same name are not an error at the
import.** Nothing is wrong until the file uses the name bare; then it is an
error at each such use, naming both modules:

```petal ignore
import ./hud       # exports draw
import ./level     # exports draw

hud.draw()         # fine — qualified access always works
level.draw()
draw()             # Error: `draw` is ambiguous: './hud' and './level' export it — write
                   #        `hud.draw` or `level.draw`, or pin one with `import ./hud: draw`
```

So a game whose modules all export `draw`, `step` and `reset` imports them
all plainly and calls each through its qualifier, and a
module growing a new export can never break a file that does not use that
name bare. Fix an ambiguity by qualifying the use, or by pinning the name
with a selective import beside the plain ones (`import ./level: draw`).

Three refinements:

- **An importer's export shadows the export of a module it imports.** If
  `kit` (directly or through other modules) imports `base`, and both export
  `button`, a file that plainly imports both gets `kit`'s — `kit` is built on
  `base` and redeclared the name on purpose. Import order never matters.
- **The same declaration reached by two routes is one name.** Importing a
  module and a facade that re-exports it is not an ambiguity.
- **Function sets with different parameter counts merge.** If `hud` exports
  `score(points)` and `level` exports `score(points, bonus)`, both are
  callable bare — with a compile-check warning on each call through the merged
  name, since which module answers depends on how many arguments were
  written. The warning names the module the call reaches and the qualifier
  that pins it (`score(1, 2)` calls the one from `level`: write
  `level.score`). A count no set takes is an arity error instead. The same
  parameter count from two unrelated modules is the ambiguity error above,
  at the call.

A plain import that takes a name away from a builtin or a `std` function is
legal, and worth knowing about: the compile check warns once per name per file, at the
first bare use.

```
warning: `clamp` here is the one module 'tween' exports, which hides the builtin `clamp` —
write `tween.clamp` to say so, or `import ./tween: clamp` to take it on purpose
```

Qualifying the use or importing the name selectively says it was meant, and
the warning goes. First-party packages that redefine builtin names by design
(the packages bundled in the binary: `ui`, `bloom`, …) do not raise it.

The warning is about the names that are in scope with no import (`core` and
`std`). A domain builtin such as `noise` arrives through a plain import of its
own (`import noise`), so a second module exporting `noise` is two plain
imports offering one name: the ambiguity error above, at each bare use.

## Import paths

What follows `import` says where the module comes from, and there are
exactly two kinds of path:

```petal ignore
import ./level            # a file beside this one: level.ptl
import ./ui/hud           # a file below it: ui/hud.ptl
import ../shared/rng      # a file above it
import bloom              # a package
import bloom/menu         # a module of a package
```

- **A relative path** starts with `./` or one or more `../`. It names a
  `.ptl` file relative to the *importing file*, each further segment a
  directory. Inside a [package](manifest.md#packages) it may not leave the package root
  (the directory holding `petal.toml`); a loose script has no such limit.
- **Anything else starts with a package name.** A bare first segment is
  *never* a sibling file: `import level` does not find `level.ptl`, it looks
  for a package called `level`. The error says what to write instead:

  ```
  Error: cannot find module 'level' (imported by main.ptl): there is no package named
  'level' — a bare name is always a package. The file beside this one is `import ./level`
  (`petal migrate` rewrites these)
  ```

  [Where packages are found](search-path.md) lists the places a
  package name is looked up.

The **qualifier is the last segment** of either kind of path
(`import ./ui/hud` binds `hud`, `import bloom/menu` binds `menu`). Two plain
imports ending in the same segment need an `as`:

```
Error: 'menu' is already an alias for module 'bloom/menu' and cannot also alias 'petal/menu'
```

After a relative prefix every segment is an identifier, so a path cannot
wander mid-way:

```
Error: a module path segment must be an identifier ('.' and '..' are only allowed at the
start of an import path: `./name`, `../name`) — did you mean `../lib/x`? (`petal
migrate` rewrites it)
```

That is `import ./../lib/x`; the error names the path collapsed, and
`petal migrate` writes it.

### Quoted paths

A file or directory whose name is not an identifier — `my-lib.ptl`,
`shared-utils/` — is imported with the path written as a string. It means
exactly what the same path would written bare, and takes the same `as` and
selective forms:

```petal ignore
import "./my-lib" as lib            # my-lib.ptl, bound as `lib`
import "../shared-utils/rng"        # binds `rng`: the last segment is a name
import "./sub-dir/deep-mod": n      # selective: no qualifier needed
```

A quoted path keeps the shape of a bare one: an optional `./` or `../`
prefix, then non-empty segments, none of them `.` or `..`, with no `\` or
`:`, and no interpolation. A plain import binds its last segment as the
qualifier, so when that segment is not a name the import needs an `as`:

```
Error: `my-lib` is not a name, so `import "./my-lib"` cannot bind it as the module's
qualifier — write `import "./my-lib" as my_lib`, or import names from it: `import "./my-lib": a, b`
```

A package name is still always an identifier; only the segments after it, or
a relative path's, may need quoting.

## Module identity

A module is identified by *what it is*, not by how an importer spelled it:

- a file under a package's module directory is `<package>/<path>` —
  `bloom/menu`, and plain `bloom` for the module named after its package;
- a module a host registered in memory is the name it was registered under;
- any other file (a *loose* file) is its canonical path on disk, and is
  *named* (in `state` keys, qualified function names such as
  `./level::spawn`, and `module_manifest`) by its path from the entry file's
  directory, written as a relative import would be: `./level`, `./ui/hud`,
  `../shared/rng`. The `./` keeps a loose file apart from a package: a
  `color.ptl` beside an `import ui`, which loads the bundled `color`, is the
  module `./color`, and the package stays `color`. Error messages name the
  file (`color.ptl`, `ui/hud.ptl`), and the qualifier the file binds is still
  its last segment (`color.tint()`).

So `import ./motion` inside `bloom` and `import bloom/motion` from outside
it are **one module**: it loads once, its top-level code runs once, and
there is one set of its `state` and `var`s. The same holds for one loose
file reached by two different relative paths. Deduplication and cycle
detection work on that identity. Errors from a module name it the same way
(`bloom/menu.ptl line 2`).
