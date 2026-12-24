# Packages and the manifest

## Packages

A `petal.toml` at the root of a directory turns it from "some `.ptl` files"
into a package with a name. This part is the reference for the
[manifest](#the-manifest) and its keys, the dependency forms, `[requires]`
and what a host provides, the package commands, the lockfile, and how a
library is shipped.

## The manifest

```toml
[package]
name = "marble"
version = "0.1.0"
description = "Marbles that roll."   # optional: a one-line summary
modules = "src"      # optional: where the modules are.
                     # Defaults to src/ when it exists, else the manifest's
                     # own directory.

[dependencies]
text_layout = { path = "../third_party/text-layout" }
tw          = { path = "../libs/tween" }                  # the package calls itself `tween`
shapes      = { git = "https://example.org/shapes", tag = "v1.2.0" }
pinned      = { git = "https://example.org/pinned", rev = "9f3c2ab" }

[requires]
ui = ">=0.1"
```

### `[package]`

| Key | Meaning |
| --- | --- |
| `name` | The package name: the first segment of every import of it. Required. |
| `version` | Dotted numbers (`0.1.0`). It is what `petal package list` and `petal.lock` show, and what a host announces when the package is its interface. |
| `modules` | The directory holding the modules, relative to the manifest. |
| `description` | The one-line summary of the package. The `package-description` lint warns when it disagrees with the first sentence of the root module's `@module_doc` (`petal help lint`). |

Any other key under `[package]`, and any table other than these three,
[`[host]`](#host), `[lint]` and [`[sessions]`](#sessions), is ignored, so a manifest can carry metadata
this version does not read.

`[lint] enable = ["undocumented-pub"]` turns on opt-in `petal lint` rules for
every file under the manifest, beside the default ones
(`petal help lint`).

Every `.ptl` file under the module directory is importable as
`<name>/<path>`, nested directories included: `src/widgets/button.ptl` of
`bloom` is `import bloom/widgets/button`. The module named after the package
(`src/bloom.ptl`) is a bare `import bloom`, which is where a
[facade](exporting.md#re-exporting) goes.

The **manifest name is the package name**, not the directory name: a library
keeps its name wherever it is unpacked.

A directory below a package that has its own `petal.toml` is a different
package, and its files are not modules of the one around it:
`import proj/inner/x` is an error that says to list the nested package as a
dependency (`inner = { path = "code/inner" }`) and import it by its own name.
A relative import (`import ./inner/x`) still reaches the file, as a module of
the nested package (`inner/x`), never of the outer one. `target/` and
`node_modules/` are never scanned for modules. A file under the package root
but outside the module directory (an `examples/` or `tests/` directory beside
`src/`) is a loose file that can still import the package by name.

Inside a package, modules reach each other with a relative import
(`import ./motion`) or by the package's own name (`import bloom/motion`). The
two are the same module. A relative import may not leave the package root.

### `[dependencies]`

**The key is the import name.** `tw = { … }` means this package's files write
`import tw` and `import tw/ease`, whatever the package calls itself. The
qualifier follows the key (`tw.go()`); the module's
[identity](importing.md#module-identity) is the package's own name
(`tween`, `tween/ease`), so a package reached under two keys still loads
once.

| Form | Meaning |
| --- | --- |
| `{ path = "…" }` | A package directory, relative to this manifest. |
| `{ git = "…", tag = "…" }` | A git repository with a `petal.toml` at its root, pinned to a tag. |
| `{ git = "…", rev = "…" }` | The same, pinned to a commit. |
| `"0.3"` | A registry version. Parsed, but there is no registry: installing or importing one is the error `registries are not supported yet`. |

A `[dependencies.name]` section is accepted in place of an inline table. A
malformed entry (an unknown key, `git` with neither `tag` nor `rev` or with
both, both `path` and `git`, a name listed twice) is an error naming the
line.

A manifest that does not parse stops every program under it: `petal run` and
`petal lint` report the manifest's error and exit 1, whether or not the
program imports anything. It is never taken for a missing manifest, which
would drop the package name and `[requires]`.

A dependency is declared where it is used. A package resolves its imports
from its *own* manifest, so `tween`'s `import base` is answered by
`tween/petal.toml`. The project's manifest is the fallback
([Where packages are found](search-path.md)).

A git dependency's package is the repository's root. It may have `path`
dependencies of its own as long as they stay inside the repository.

### `[requires]`

`[requires]` names the **host interfaces** a package needs: the sets of
native functions a runner provides, such as `ui` for petal-ui. They are
provided by the host, never fetched as code.

| Requirement | Accepts |
| --- | --- |
| `">=0.4"` or a bare `"0.4"` | that version or any later one |
| `"^1.2"` | 1.2 or later within major version 1 |
| `"=1.2.0"` | exactly that version |
| `"*"` | any version |

Versions are dotted numbers compared numerically; `0.4` and `0.4.0` are the
same.

A program requires what the packages of its loaded files require: the
project's own `[requires]`, plus those of every package one of whose modules
the program imports, however deep. `bloom` requires `ui`, so an app that
imports `bloom` requires it too. A dependency that is listed but never
imported adds nothing.

A host says what it provides (`Env::provides(name, version)`; see
[Host interface packages](embedding.md#host-interface-packages)). When a
program is loaded to *run*, each requirement is checked, and one the host
does not meet is a load error before any line runs:

```
Error: package 'bloom' requires the host interface `ui` >=0.1, which this host does not
provide — the program cannot run here; run it with a host that provides it
```

`petal lint` has no host, so it does not fail on requirements. It reports
them: one line on stdout, and a `requires` array with `--json`.

```
$ petal lint app.ptl
requires host interfaces: ui >=0.1 (bloom), ui >=0.1 (text_layout)
```

Every runtime provides `core` at the version of the petal crate, so a
package can ask for a new enough runtime with `core = ">=0.1"`. `petal run`
provides nothing else; petal-sdl provides `ui` and `sdl`, and Garden provides
`ui`, `garden` and `garden_config`.

### `[host]`

`[host]` describes what the host a project's scripts run in puts in scope
that a script does not import itself. A host that binds an interface as an
implicit prelude, or that joins library files ahead of each script into one
program, runs scripts that are full of unknown names when compiled alone.
This section lets a tool that compiles one file at a time see the file as
the host does.

```toml
[host]
imports = ["ui", "garden"]     # modules the host binds without an import
prelude = [                    # files the host joins ahead of each script, in order
  "host/garden.ptl",
  "lib/theme.ptl",
  "lib/widgets.ptl",
]
```

| Key | Meaning |
| --- | --- |
| `imports` | Modules bound in every script the way the core prelude `std` is: every export bare, under the script's own imports and declarations, and loaded only when the script names one of its exports. Each must resolve from the project (bundled, a dependency, or on `PETAL_PATH`). |
| `prelude` | Files, relative to the manifest, joined ahead of the script as one program. Their top-level names need no `pub`, as in the host's joined program. A file of the list sees only the files listed before it. A finding in one of them is reported by the check of that file, not of each script. |

Each value is a list of strings (one string is a list of one), and an array
may run over several lines. Any other key is an error naming the line.

`petal lsp` and `petal lint` read it, and only from the project of the
file they are compiling, never from a dependency. Nothing that runs a script
reads it: the host decides what is in scope, and this only describes that.
A relative import in a prelude file resolves beside that file, as it would on
its own. A new script should import its host's interface (`import ui`) rather
than rely on this; see [Host interface packages](embedding.md#host-interface-packages).

### `[sessions]`

```toml
[sessions]
gc_blob_days = 14                  # default
gc_sweep_unreferenced = true       # default
gc_keep_kinds = ["impact-report"]  # default
```

How `petal session gc` frees the space sessions
take in `.petal/sessions.db`:

| Key | Meaning |
| --- | --- |
| `gc_blob_days` | The file contents of a session committed or abandoned more than this many days ago are deleted. Its row and edit log are always kept. |
| `gc_sweep_unreferenced` | Also delete stored contents nothing refers to any more. |
| `gc_keep_kinds` | Attachment kinds whose latest entry per session survives the sweep (`impact-report`, `state`, `merge`, …). |

`petal session gc --blob-days <n>` and `--keep-unreferenced` override the
file for one run. The table is read by the session store with a full TOML
parser, so values are ordinary TOML numbers and booleans; other keys in it
are ignored.
