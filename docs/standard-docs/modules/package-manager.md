# The package manager

All of these work on the project of the working directory: the nearest
`petal.toml` at or above it.

| Command | What it does |
| --- | --- |
| [`petal init`](#petal-init) | Write a `petal.toml`. |
| [`petal add`](#petal-add) | Add a dependency and install it. |
| [`petal remove`](#petal-remove) | Remove a dependency. |
| [`petal install`](#petal-install) | Resolve the graph, fetch what is missing, verify, write `petal.lock`. |
| [`petal update`](#petal-update) | Resolve packages afresh instead of from `petal.lock`. |
| [`petal vendor`](#petal-vendor) | Copy the git packages into `vendor/`. |
| [`petal bundle`](#petal-bundle) | Emit the whole graph as one JSON document for a host with no filesystem. |
| [`petal packages`](#petal-packages) | Show the resolved graph, the required interfaces and what else is available. |

## `petal init`

```
petal init [<dir>] [--name <name>]
```

Writes a `petal.toml` with a `[package]` section into `<dir>` (the working
directory when absent), creating the directory if needed:

```toml
[package]
name = "game"
version = "0.1.0"
```

The name is `--name`, or the directory's name with every character that is
not a letter or digit turned into `_`. An existing `petal.toml` is never
overwritten.

Giving a directory of scripts a `petal.toml` makes its files modules of the
package, which renames them: a sibling module that was `level` becomes
`game/level` in diagnostics, `state` keys and qualified function names. See
[Module identity](importing.md#module-identity).

## `petal add`

```
petal add <name> --path <dir>
petal add <name> --git <url> --tag <tag>
petal add <name> --git <url> --rev <rev>
```

Sets the dependency `<name>` in `[dependencies]`, replacing an entry of the
same name, then installs. `<name>` is the import name. If the install fails,
`petal.toml` is put back as it was.

```
$ petal add ease --git https://example.org/ease --tag v1.0.0
    Fetching https://example.org/ease
Added ease to petal.toml
Locked 1 package in petal.lock
    ease 1.0.0  git https://example.org/ease tag v1.0.0 @ d9b1d92b16
```

## `petal remove`

```
petal remove <name>...
```

Deletes each named entry from `[dependencies]` and installs again, which
drops from `petal.lock` every package nothing depends on any more. A
`vendor/<name>` directory is left for you to delete.

## `petal install`

```
petal install [--locked]
```

Resolves the dependency graph into exactly one version of each package,
fetches what is missing, verifies every tree against the lockfile, and
writes `petal.lock` beside `petal.toml`. `--locked` fails instead of
changing `petal.lock`, for CI.

You rarely need to run it by hand: `petal add` installs, and the commands
that compile [install on demand](installing.md#install-on-demand).

## `petal update`

```
petal update [<name>...]
```

Like `install`, but the named packages (every package when none is named)
are resolved afresh instead of from `petal.lock`: a tag is looked up again in
the repository and the lockfile takes the commit and tree hash found now.
Use it when a tag was moved upstream, or when a locked tree no longer
verifies and the change is expected. A name the lockfile does not pin is an
error.

Changing a `tag` in `petal.toml` does not need `update`; the next install
follows the manifest.

## `petal vendor`

```
petal vendor
```

Installs, then copies each git package of the locked graph into
`vendor/<name>` at the project root. Path dependencies are already on disk
and are not copied. See [The cache and `vendor/`](installing.md#the-cache-and-vendor).

## `petal bundle`

```
petal bundle <entry> [-o <file> | --output <file>] [--no-libraries]
```

Prints every module of the installed graph, the project's own package
included, as one JSON document, on stdout or into `<file>`, plus each
bundled library the entry imports. Installs first if something is missing.
`--no-libraries` leaves the bundled libraries out, for a host built with
them. See [Bundles](installing.md#bundles).

## `petal packages`

```
petal packages [--json] [-I <dir>]... [path]
```

Prints the project (the nearest `petal.toml` above `path`, or above the
working directory), its dependency graph as it resolves, the host interfaces
the graph requires, the packages on the search path, and the packages
bundled in the binary. It never fetches and never installs.

```
$ petal packages
project game 0.1.0  /work/game
    ease 1.1.0  (git https://example.org/ease tag v1.1.0 @ 529348c147 (vendored))
    tw = util 0.2.0  (path ../libs/util)
requires host interfaces:
    audio ^1.0  (package game)
    ui >=0.1  (package game)

No packages found on the search path. Point -I at a directory holding a
petal.toml, or at a directory of such libraries.

bundled in this binary:
    core 0.1.0  (builtins)
    noise 0.1.0  (builtins)
    ...
    ui 0.1.0
    bloom 0.1.0  (requires ui >=0.1)
    text_layout 0.1.0  (requires ui >=0.1)
    glsl 0.1.0
```

A dependency whose key renames its package is shown as `key = name`. A git
dependency that is not installed, or a registry version, is listed as
`UNRESOLVED` with the reason, after a warning that the graph does not
resolve. A `petal.toml` that will not parse is an error naming the file and
the line.

`--json` emits an object with `project` (`null` outside a project),
`packages` (the search path), `bundled` and `errors`.
`petal help packages`
lists the fields of each.
