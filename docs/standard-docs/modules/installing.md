# Versions, the lock file, the cache and bundles

## One version of each package

A program holds one copy of each package, so every importer of `ease` sees
the same module and the same state. When two packages depend on the same
repository at different tags, the **higher tag wins**. This is *minimal
version selection*: the version used is the highest minimum anyone in the
graph asks for. No solver runs, and nothing is ever upgraded past what some
manifest names. Tags are compared as dotted versions (`v1.2.0`, `1.10`).

What cannot be ordered is an error:

- two different `rev`s of one repository, or a tag and a `rev` that are
  different commits (the same commit under two spellings is fine);
- two tags that do not read as versions and are different commits;
- two different sources (two repositories, or a repository and a directory)
  whose packages have the same name.

```
Error: /src/ease is wanted at rev '9f3c2ab' (by 'game') and at tag 'v1.1.0' (by 'tween'),
and those are different commits that cannot be ordered — a program holds exactly one
version of each package; pin both to the same tag or rev
```

## `petal.lock`

`petal package install` writes `petal.lock` beside the project's `petal.toml`. Commit
it. Each package of the graph has an entry:

```toml
# Written by `petal package install`. Commit this file; do not edit it by hand.
version = "1"

[[package]]
name = "ease"
version = "1.1.0"
git = "https://example.org/ease"
tag = "v1.1.0"
commit = "529348c147a5b2c77021a99c3dd1d9bd92899e24"
tree = "sha256:f8701d089ee26369c95f0cbfe92925469d145634417c45b9acd1d88e9de374b1"

[[package]]
name = "util"
version = "0.2.0"
path = "../libs/util"
```

A git package is pinned to the commit its tag or rev resolved to, and to a
SHA-256 hash of its checked-out tree (every file's path and content; `.git`
is left out). Later installs use the locked commit even if the tag has since
moved, and verify what they fetch, and every cached or vendored tree already
present, against the locked hash. A mismatch is an error; `petal package update
<name>` re-pins when the change is expected.

The hash is checked by `petal package install`, `petal package update` and `petal package vendor`,
not on every load: `petal run`, `petal lint` and a host read a cached or
vendored tree as it is on disk. Run `petal package install --locked` (in CI, say) to
confirm that nothing under the cache or `vendor/` has drifted from the lock.

A `path` package is recorded by its path, relative to the project root, and
is not hashed: it is live source on your disk. A path package inside a
fetched repository is recorded with `within = "<the git package>"`.

A locked higher tag stands only while something in the graph still asks for
it. Lower the pin in every manifest and the next install follows.

## The cache and `vendor/`

Git repositories are fetched with `git` (it must be on the `PATH`) into
`~/.petal/cache`. `PETAL_HOME` replaces `~/.petal`.

| Path under the cache | Holds |
| --- | --- |
| `git/<hash of the url>` | a bare clone of each repository |
| `trees/<sha256>` | a checked-out tree, named by its content hash |
| `commits/<commit>` | which tree a commit checked out to |

The cache is content-addressed: two projects locking the same tree share
it, and a tree is never modified once written. A damaged cache entry is
fetched again by the next install.

`petal package vendor` copies each git package into `vendor/<name>` at the project
root. **`vendor/<name>` is used in preference to the cache** by every
command and every host, so a project with `vendor/` checked in builds with
no network and no cache. While `vendor/` exists, `petal package install` and
`petal package update` keep the packages in it in step with `petal.lock`. A vendored tree
edited by hand still loads, but fails `petal package install`'s verification until
`petal package vendor` rewrites it. Directories under `vendor/` that the lockfile
does not know are never deleted.

`vendor/<name>` holding a `petal.toml` also answers `import <name>` for a
name no manifest lists, ahead of the search path and the bundled copy. That
is the way to pin a patched `bloom` for one project.

## Install on demand

`petal run`, `petal lint` and the other commands that compile install on
demand. The first time a program imports a git dependency, the project's
graph is compared with `petal.lock`, and if something is missing or the
manifest has moved past the lockfile, the install runs before the package is
loaded:

```
$ petal run main.ptl
Installing the dependencies of /work/game
    Fetching https://example.org/ease
9
```

A script that imports no git dependency never triggers it.
`PETAL_OFFLINE=1` forbids fetching; the missing install is then an error:

```
Error: cannot find module 'ease' (imported by main.ptl): dependency 'ease' of package
'game' is a git dependency (https://example.org/ease) that is not installed: there is no
petal.lock in /work/game — run `petal package install`
```

`petal migrate`, `petal suggest`, `petal refactor` and the language
server never fetch. They read `petal.lock` and open the vendored or cached
tree, and report an uninstalled dependency with the error above.

The package manager is the `petal-pkgman` crate,
which the `petal` binary links and the `petal` library does not, so a
runtime embedded in another program (a wasm page, the SDL or C host) does
not carry it. Such a host resolves path dependencies and `vendor/<name>`
directories as above, but a git dependency is an error unless the host
registers the package manager, once per process, with
`petal_pkgman::register()`; `env.set_install_on_demand(true)` then lets a
missing one be fetched at load (off by default). See [Embedding](embedding.md).

A host with no filesystem uses a bundle instead.

## Bundles

`petal package bundle <entry>` prints the installed graph in the in-memory form a
host's `register_package` accepts, for a host with no filesystem (a wasm
page, an embedded device):

```json
{
  "format": 1,
  "entry": { "file": "main.ptl", "path": "<package:game>/main.ptl", "source": "…" },
  "packages": [
    { "name": "game",  "version": "0.1.0", "modules": { "petal.toml": "…", "main": "…", "level": "…" } },
    { "name": "tween", "version": "1.2.0", "modules": { "petal.toml": "…", "tween": "…" } }
  ],
  "requires": [ { "interface": "ui", "version": ">=0.1", "package": "tween" } ]
}
```

A host registers each package and loads the entry at `entry.path`, which
places it inside the project's in-memory package so its `./x` imports
resolve:

```rust
for package in &bundle.packages {
    env.register_package(&package.name, package.modules.iter())?;
}
let program = env.load_program_at(&bundle.entry.source, Path::new(&bundle.entry.path))?;
```

- `modules` is exactly what `Env::register_package`, the wasm
  `register_package(name, json)` and the C bridge's `pb_vm_register_package`
  take.
- Each package's `petal.toml` rides along as the pseudo-module `petal.toml`,
  so its `[requires]` are checked against what the host provides.
- `entry.path` is `null` when the entry file is not under the project's
  module directory. Such an entry's relative imports are not in the bundle.
- The bundled packages every host carries (`core`, `ui`, the builtin
  packages) are not repeated, and neither is anything reached only through
  `-I` or `PETAL_PATH`.
- A bundled library (`bloom`, `text_layout`, `glsl`) is in the bundle when
  the entry loads it, directly or through other modules, with no
  `[dependencies]` entry needed: the wasm runtimes are built without them.
  The libraries its manifest depends on come with it (`import bloom` brings
  `text_layout`), and its `[requires]` are in `requires`. A library the
  graph does not reach is left out. `--no-libraries` leaves them all out,
  for a host built with the `libraries` feature. A library the project
  names under `[dependencies]` is a package of the graph like any other and
  is in the bundle either way.
- A dependency whose key renames its package (`tw = …` for `tween`) cannot
  be bundled, because an in-memory package is registered under its own name.
  The error names the key and the package.

## Shipping a library

A library is a directory of modules with a `petal.toml`, usually with a
facade module named after the package that re-exports the rest
(`pub import ./button`; see [Re-exporting](exporting.md#re-exporting)).
State the host interfaces it needs under `[requires]` and the packages it
imports under `[dependencies]`.

Users reach it with a `[dependencies]` entry: a `path` for a copy on disk, or
`git` with a tag for a repository whose root holds the `petal.toml`. Tag
releases with dotted versions (`v1.2.0`) so that two dependents asking for
different tags can be ordered.

## Environment variables

`PETAL_HOME` moves `~/.petal` (the cache), `PETAL_OFFLINE=1` forbids fetching
and on-demand installs, and `PETAL_PATH` adds directories to the search
path. Each command's help names the variables it reads (`petal help run`:
also `PETAL_SEED`, `PETAL_POLICY`, `PETAL_SESSION`; `petal help bench`:
`PETAL_OPT`).
