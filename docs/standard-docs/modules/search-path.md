# Where packages are found

A [relative path](importing.md#import-paths) needs no search: it is a file, relative to
the importing one. A path that starts with a package name is looked up in
this order, and the first place that has a package of that name wins:

1. **What the host registered in memory**: a module registered under the
   full path (`env.register_module("bloom/menu", …)` is what
   `import bloom/menu` finds; `register_module("ui", …)` is the one-module
   package `ui`), then the packages it registered (`env.add_package`,
   `env.register_package`). This is how an embedding app ships a Petal
   prelude, and how a browser host with no filesystem works.
2. **The manifest.** The package the importing file belongs to — the one
   whose `petal.toml` is nearest at or above the file — answers for its own
   name (a library's modules and its examples can say `import bloom/menu`
   with nothing configured) and for every key of its
   [`[dependencies]`](manifest.md#dependencies). The *project's* manifest — the one
   nearest the program's entry file — is asked next, which is how code with
   no manifest of its own (`-e` code run inside a project, the modules of a
   bundled or in-memory package) picks up the project's choice of a package.
   A `git` dependency is found where [the package manager](package-manager.md)
   put it: `vendor/<name>` at the project root, else the cache, as
   `petal.lock` pins it. That takes the package manager, which the `petal`
   binary registers and an embedding host registers only if it links
   `petal-pkgman` ([install on demand](installing.md#install-on-demand)). A `vendor/<name>` directory also answers for a name
   no manifest lists.
3. **The search path**: packages under the directories given with
   `petal run -I <dir>` (repeatable, and accepted by every command that
   compiles) or `env.add_module_path`, then under the `PETAL_PATH`
   directories. A search directory offers the package it *is* (when it holds
   a `petal.toml`) and each package directly under it. It is a place to find
   packages, not loose files: `-I lib` does not make `lib/util.ptl`
   importable as `util`. Prefer a `[dependencies]` entry: the search path
   is for ad-hoc use, such as checking a loose script against a host's
   interface package.
4. **The packages bundled in the `petal` binary**, which every embedding
   of the runtime carries as well: `core`, the domain builtin packages
   (`vec2`, `noise`, `color`, …), `ui`, `bloom`, `text_layout` and `glsl`.
   [Bundled packages](#bundled-packages) lists them. A bundled
   package is Petal source and `native fn` declarations only, so
   `petal lint` resolves `import ui` with no host. *Running* a script that
   uses a declared native needs a host that registers it; see
   [Host interface packages](embedding.md#host-interface-packages).

Within the package, the rest of the path names the module:
`import bloom/widgets/button` is `widgets/button.ptl` under the package's
module directory, and a bare `import bloom` is the module named after the
package (`bloom.ptl`).

`petal run -e '...'` and code piped on stdin have no importing file;
`import ./x` there means `x.ptl` in the current directory.

A missing module is an error naming the importer and why:

```
Error: cannot find module 'geom' (imported by g.ptl): there is no package named 'geom':
not registered by the host, not the importing file's own package or a [dependencies]
entry of its petal.toml, not on a search path (-I, PETAL_PATH), and not bundled. A file
beside this one is imported as `./geom`
```

Each module is loaded at most once per program, [whatever it was imported
as](importing.md#module-identity). If `a` and `b` both import `base`, there is one
`base`, and its top-level code runs once. Import cycles are an error that
shows the path, and so is importing the program's entry file:

```
Error: import cycle: cyc1 -> cyc2 -> cyc1
```

## The standard prelude

Every program implicitly imports `std`, the part of the standard library
written in Petal (`sum`, `first`, `count`, `min_by`, `take`, `mean`,
`clamp01`, ...). Its names are available bare, with no `import`. They are
weak bindings: a declaration of your own with the same name shadows them
silently. `std` is only merged into a program that uses one of its names,
so it costs nothing otherwise.

`std` and the `core` builtins are the only names in scope with no import. A
script that uses a host's names imports the host's package (`import ui`),
like any other library, and the domain builtins are behind imports too
(`import vec2`, `import noise`, …; see
[Builtins](../builtins/index.md#which-builtins-need-an-import)).

## Bundled packages

The `petal` binary carries all of these. An embedding of the runtime
always carries `core`, the domain builtins and `ui`; `bloom`, `text_layout`
and `glsl` are cargo features of the `petal` crate, off by default
(`libraries` turns on all three; `bloom` turns on `text_layout`), so a wasm
build carries only what it asks for. An import of a library a build leaves
out fails with `package `glsl` is not in this build of Petal: enable the
`glsl` feature of the `petal` crate, or register it with `register_package`
(see `petal bundle`)`. The list lives in `core/Cargo.toml` under
`[package.metadata.petal.bundled]`.

| Package | What it is |
| --- | --- |
| `core` | The declarations of the global builtins. Always in scope; `import core` only adds the qualifier `core`, so `core.len(xs)` reaches a builtin a declaration of yours has shadowed. |
| `noise`, `color`, `vec2`, `json`, `io` | The domain builtins. Every runtime implements them; a script imports the package to use its names. See [Builtins](../builtins/index.md#which-builtins-need-an-import). |
| `autodiff` | Derivatives and solving by finite differences (`deriv`, `jacobian`, `solve_step`, `solve`), written in Petal over core natives. See [Differentiation](../language-guide/differentiation.md). |
| `ui` | The petal-ui interface (`core-stdlib/ui`): the `native fn` declarations of every petal-ui native, and the widget library written over them. A native package: its natives are the Rust crate `petal-ui` in `core-stdlib/ui/native`. `ui/input` is its input, timing and frame half alone. Needs a petal-ui host to run. |
| `bloom` | The component library (`core-stdlib/bloom`). Requires `ui`. Feature `bloom`. |
| `text_layout` | Text placement (`core-stdlib/text-layout`). Requires `ui`. Feature `text_layout`. |
| `glsl` | Petal to GLSL, experimental (`core-stdlib/glsl`). Feature `glsl`. |

A package of the same name found at an earlier step wins over the bundled
copy: a host registration, a `[dependencies]` entry, a `vendor/<name>`
directory, or a package on `-I`.
