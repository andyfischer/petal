# Modules and packages

A Petal program can be split across files. Each file is a *module*; `import`
pulls another module's exported names into the current file. All the
modules of a program are compiled together into one program — there is no
separate compilation and no runtime linker. A **package** is a directory
with a `petal.toml` manifest: a named set of modules that other code imports
by that name. A **project** is the package your program's entry file lives
in.

## Recipe: a library and an app that uses it

```text
libs/geom/petal.toml        [package] name = "geom"
libs/geom/geom.ptl          the root module: what a bare `import geom` loads
libs/geom/shapes.ptl        `import geom/shapes`
app/petal.toml              [package] name = "app", plus the dependency
app/main.ptl
```

`petal init` writes `petal.toml` and nothing else: it makes no directories
and no `.ptl` files. Create the modules yourself, beside `petal.toml`.

```bash
mkdir -p libs/geom app
cd libs/geom && petal init          # writes libs/geom/petal.toml only
# now write geom.ptl and shapes.ptl here (below)
cd ../../app && petal init          # writes app/petal.toml
petal package add geom --path ../libs/geom  # adds geom = { path = "../libs/geom" } to app/petal.toml,
                                    # and writes app/petal.lock
# now write main.ptl (below)
petal run main.ptl
petal package doc geom                      # the library's docs; run it inside app/
```

`--path` is relative to the directory holding the project's `petal.toml`
(here `app/`), not to where you type the command.

```petal ignore
# libs/geom/geom.ptl
@module_doc("Small 2D geometry helpers.")

@doc("The distance between two points.")
pub fn dist(a, b)
  let dx = a.x - b.x
  let dy = a.y - b.y
  sqrt(dx * dx + dy * dy)
```

```petal ignore
# libs/geom/shapes.ptl
@doc("The area of a w by h rectangle.")
pub fn rect_area(w, h)
  w * h
```

```petal ignore
# app/main.ptl
import geom             # loads libs/geom/geom.ptl
import geom/shapes      # loads libs/geom/shapes.ptl

print(dist({x: 0, y: 0}, {x: 3, y: 4}))        # 5.0
print(geom.dist({x: 0, y: 0}, {x: 3, y: 4}))   # the same, qualified
print(shapes.rect_area(2, 3))                  # 6 (bare rect_area works too)
```

The rules the recipe relies on:

- A bare `import geom` loads the module named after the package, `geom.ptl`,
  from the package's module directory. That directory is the one holding
  `petal.toml`, unless the package has a `src/` directory: then it is `src/`
  (and a `geom.ptl` beside `petal.toml` is not seen). `modules = "…"` in the
  manifest names another one. Any other file is `import geom/<path>`, its path
  inside the module directory without `.ptl`.
- Only `pub` declarations are visible to importers. They arrive bare
  (`dist`) and qualified (`geom.dist`, `shapes.rect_area`).
- The name in `import` is the key under `[dependencies]`, not the directory
  name.
- `petal run`, `petal lint` and `petal package doc` find `app/petal.toml` by walking
  up from the current file or directory, so `petal package doc geom` works from
  anywhere inside `app/` and fails outside it.

## What this guide covers

This page covers modules first: the `import` forms, which name wins, how a
module is identified, and where a package name is found. Then
[packages](manifest.md#packages): the manifest, dependencies, the host interfaces a
package requires, the lockfile, the cache, vendoring, and every package
command. Last come what a host does to offer its own modules
([Embedding](embedding.md)) and how to [migrate older
code](migrating.md#migrating-with-petal-migrate).

To publish modules of your own, read [Writing a library](writing-a-library.md).
For the channels between a script and its host (`binding`, `push_output`),
read [Host I/O from a script](host-io.md).

Nothing arrives without an import except the core builtins and
[`std`](search-path.md#the-standard-prelude). A UI script says `import ui`; a script that
calls `noise` says `import noise`; a host's own functions come from the
host's package.

```bash
petal init                                               # write a petal.toml here
petal package add tween --git https://example.org/tween --tag v1.2.0
petal package add util --path ../libs/util
petal run main.ptl                                       # no flags: the manifest is found from the file
```

```petal ignore
# main.ptl
import tween          # a [dependencies] key
import util
import ./level        # a file beside this one
```

Every command that compiles (`run`, `lint`, `test`, `explain`, `show`,
…) and the language server find the manifest by walking up from
the file they are given. Inside a project nothing needs a flag.

## Contents

- [Importing](importing.md) — The `import` forms, which name wins, import paths, module identity.
- [Exporting](exporting.md) — `export`, re-exporting, classes, `var`s and overloaded functions across modules.
- [Where packages are found](search-path.md) — How an import name is found: the project, dependencies, `-I`, the prelude, bundled packages.
- [Multi-file programs](multi-file.md) — Load order, collisions and shadowing, `state` in modules, errors that name the file.
- [Packages and the manifest](manifest.md) — `petal.toml`: `[package]`, `[dependencies]`, `[requires]`, `[host]`, `[sessions]`.
- [The package manager](package-manager.md) — `petal init`, and `petal package` `list`, `add`, `remove`, `install`, `update`, `vendor`, `bundle`.
- [Versions, the lock file, the cache and bundles](installing.md) — One version of each package, `petal.lock`, the cache and `vendor/`, install on demand, bundles, shipping a library, environment variables.
- [Embedding](embedding.md) — What a host does so its scripts' imports resolve; host interface packages.
- [Migrating older code, and what is not supported](migrating.md) — `petal migrate` for old import forms, and the module features Petal does not have.
