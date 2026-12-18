# Modules and packages

A Petal program can be split across files. Each file is a *module*; `import`
pulls another module's exported names into the current file. All the
modules of a program are compiled together into one program — there is no
separate compilation and no runtime linker. A **package** is a directory
with a `petal.toml` manifest: a named set of modules that other code imports
by that name. A **project** is the package your program's entry file lives
in.

This page covers modules first: the `import` forms, which name wins, how a
module is identified, and where a package name is found. Then
[packages](manifest.md#packages): the manifest, dependencies, the host interfaces a
package requires, the lockfile, the cache, vendoring, and every package
command. Last come what a host does to offer its own modules
([Embedding](embedding.md)) and how to [migrate older
code](migrating.md#migrating-with-petal-migrate).

Nothing arrives without an import except the core builtins and
[`std`](search-path.md#the-standard-prelude). A UI script says `import ui`; a script that
calls `noise` says `import noise`; a host's own functions come from the
host's package.

```bash
petal init                                               # write a petal.toml here
petal add tween --git https://example.org/tween --tag v1.2.0
petal add util --path ../libs/util
petal run main.ptl                                       # no flags: the manifest is found from the file
```

```petal ignore
# main.ptl
import tween          # a [dependencies] key
import util
import ./level        # a file beside this one
```

Every command that compiles (`run`, `lint`, `explain`, the `show-*`
commands, …) and the language server find the manifest by walking up from
the file they are given. Inside a project nothing needs a flag.

## Contents

- [Importing](importing.md) — The `import` forms, which name wins, import paths, module identity.
- [Exporting](exporting.md) — `export`, re-exporting, classes, `var`s and overloaded functions across modules.
- [Where packages are found](search-path.md) — How an import name is found: the project, dependencies, `-I`, the prelude, bundled packages.
- [Multi-file programs](multi-file.md) — Load order, collisions and shadowing, `state` in modules, errors that name the file.
- [Packages and the manifest](manifest.md) — `petal.toml`: `[package]`, `[dependencies]`, `[requires]`, `[host]`, `[sessions]`.
- [The package manager](package-manager.md) — `petal init`, `add`, `remove`, `install`, `update`, `vendor`, `bundle`, `packages`.
- [Versions, the lock file, the cache and bundles](installing.md) — One version of each package, `petal.lock`, the cache and `vendor/`, install on demand, bundles, shipping a library, environment variables.
- [Embedding](embedding.md) — What a host does so its scripts' imports resolve; host interface packages.
- [Migrating older code, and what is not supported](migrating.md) — `petal migrate` for old import forms, and the module features Petal does not have.
