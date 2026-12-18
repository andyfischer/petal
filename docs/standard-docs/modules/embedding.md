# Embedding

This section is what a host must do for its scripts' imports to resolve.
The rest of the host API is in `docs/usage/ffi.md` (Rust),
`docs/usage/embedding-guide.md` (host patterns) and
`docs/usage/embedding-c.md` (C and C++).

A host manages modules through `Env`:

```rust
env.register_module("ui", include_str!("ui.ptl")); // in-memory module: the package name `ui`
env.add_module_path(dir);                          // a directory of packages (or a package)
env.add_package("core-stdlib/bloom")?;              // a whole petal.toml library, one call
env.register_package("bloom", modules)?;           // the same, from in-memory sources; a source named
                                                   // "petal.toml" is the package's manifest
env.register_embedded_package(&KIT)?;              // the same, for a directory compiled in with
                                                   // `static KIT: EmbeddedPackage = petal::embed_package!("kit");`
env.provide_embedded_package(&GAME)?;              // ... and announced as an interface the host provides
petal_pkgman::register();                          // resolve git dependencies (once per process;
                                                   // the petal-pkgman crate, which the library leaves out)
env.set_install_on_demand(true);                   // fetch a missing git dependency at load (off by default)
env.set_inline_import_dir(Some(dir));              // where `./x` leads for a program with no path
env.override_file_source(&path, &text);            // compile as if the file at `path` held `text`
env.load_program_at(&source, &path)?;              // entry file: `./x` resolves against `path`
env.module_manifest(pid);                          // every source file: name, origin, content hash
```

The calls that ask what is registered and how an import would resolve
(`packages`, `project_of`, `project_dependencies`, `resolve_import`) are in
`docs/usage/ffi.md`.

`add_module_path(dir)` offers any package it finds in `dir` or one level
under it. It takes packages only: a loose `.ptl` file is imported
relatively, never through a search directory. The discovery is best-effort
and returns nothing: a `petal.toml` that would not load is collected into
`env.package_errors()` (a `LoadError` naming the manifest) and the other
packages register anyway. Manifests on `PETAL_PATH` that fail the same way
are in `env.ambient_package_errors()`, which `petal packages` prints.
`add_package` and `register_package` return their error instead.

`override_file_source(path, text)` makes every later import that resolves to
the file at `path` read `text` instead of the disk. The path is
canonicalised, so any spelling of the same file matches, and the override
stands for the life of the `Env`: calling it again replaces the text, and
there is no call that removes it. A reload compiles the override again, so
edits to the file on disk do not reach the program while it stands. A
relative import is a file, so a module registered in memory cannot stand in
for it; this can. Tools use it to prove an edit before writing it
(`petal refactor`, the language server's other open documents) and an
engine to apply a `--set NAME=VALUE` to a setting in an imported module.
The entry file is not an import, so overriding it does nothing to the
program loaded from it: load or reload the other text in its place. The C
bridge's `vm.override_file` (`pb_vm_override_file`) is this call
(`docs/usage/embedding-c.md`).

A program loaded from a string (`load_program(source)`) has no file:
`import ./x` in it reaches a module registered in memory as `x`, and
nothing on disk unless the host opts in with `set_inline_import_dir`. A
relative import *between* in-memory modules resolves against the importer's
registered name — `register_module("bloom/menu", …)` saying
`import ./motion` finds `bloom/motion`.

`module_manifest` lists every file a program was compiled from, so a host
can watch all of them and reload when an imported file changes
(`docs/features/hot-reload.md`). Module functions are
addressable by qualified name
(`env.call_function(stack, "ui::button", args)`), and module `state`
appears in state JSON under `ui::scroll`-style names.

The wasm bindings expose `register_module` and `register_package` (a JSON
object of module name to source); the C bridge has `pb_vm_register_module`,
`pb_vm_register_package` and `pb_vm_add_package`. A host with no filesystem
loads a whole project from the output of
[`petal bundle`](installing.md#bundles).

## Host interface packages

A host adds no names to a script's scope by itself. A native is reachable
from a script only through a `native fn` declaration in scope
(`docs/usage/ffi.md`), so a host ships an
**interface package** — the declarations of its natives, plus whatever it
writes in Petal over them — registers it, and its scripts import it:

```rust
static GAME: EmbeddedPackage = petal::embed_package!("../packages/game");

env.register_native("spawn", native_spawn, NativeEffects::EMITS);
env.provide_embedded_package(&GAME)?;
// game.ptl:   pub native fn spawn(kind: string, props: record)
// a script:   import game
//             spawn("ball", {x: 1})
```

Keep the package in a directory with a `petal.toml` beside the Rust
code. `embed_package!` compiles that directory into the binary (the manifest
and every module, the same files `core/build.rs` embeds for Petal's own
packages), and `provide_embedded_package` registers it and announces the
interface at the manifest's version, so a script's `[requires] game` is
met. A project whose manifest lists it as a path dependency
(`game = { path = "../host/packages/game" }`) is then checked by the stock
CLI and the language server with no flag and no knowledge of the host;
`petal lint -I <that directory>` does the same for a loose script.

| Host | Package | Where it lives |
| --- | --- | --- |
| petal-ui (`petal_ui::register_all`) | `ui`, `ui/input` | `core-stdlib/ui/src/` (bundled) |
| Garden panels | `garden` | `garden/garden-script/packages/garden/` |
| Garden's config host | `garden_config` | `garden/garden-script/packages/garden_config/` |
| petal-desktop-sdl | `sdl` | `integrations/petal-desktop-sdl/packages/sdl/` |
| the wasm element-tree runtime | `web` | `integrations/petal-web-html/packages/web/` |
| the `petal-fps` example host | `fps` | `examples/custom-apps/petal-fps/packages/fps/` |
| the `petal-fantasy-nes` example host | `nes`, `nes/nes_host`, `nes/nes_sound` | `examples/custom-apps/petal-fantasy-nes/prelude/` |

Only `ui` is bundled in the `petal` binary, and the `petal` command can
provide it itself: `petal run --host ui-headless app.ptl` and
`petal test --host ui-headless` run a `ui` (or `bloom`) script under the
headless petal-ui host, with no window (`petal help run`). The others are
found by the stock CLI as path dependencies of the script's project (the
example trees in this repository carry a `petal.toml` that lists them) or
with `-I`.

What the host owes the package is described in
`docs/usage/ffi.md`, which is the
reference for each of these:

- **Register the natives first, the package after.** Registering a package
  gives the natives already registered the parameter names it declares, so
  `spawn(kind: "ball", …)` binds by name.
- **Say what you provide.** A package that needs the host says so in its
  manifest ([`[requires]`](manifest.md#requires)), and the host announces the
  interface with `env.provides("game", "0.2.0")`, or
  `env.provides_package("game")` to take the version from the registered
  package's `petal.toml`. `petal_ui::register_all` provides `ui`
  (`docs/usage/ffi.md` has the call for a host
  that registers petal-ui's pieces itself). A host that registers only part
  of an interface (the input half, for `import ui/input`) does not provide
  it.
- **Loading a program to run links it.** Every declared native the program's
  code refers to must be registered, or the load fails before any line runs,
  naming the module and the missing natives. A check
  (`env.set_check_only(true)`, `petal lint`, the language server) does not
  link. A program loaded from serialized IR is linked too, by the natives its
  calls name.
- **`Env::verify_interface(packages)` is the drift test**: every native the
  named packages declare is registered, and every native registered beyond
  the builtins is declared by one of them. A name may be a package, one
  module of a package (`ui/input`), or a module registered in memory.

The C bridge has `pb_vm_provides`, `pb_vm_provides_package` and
`pb_vm_verify_interface`; the wasm bindings have `provides`,
`provided_interfaces` and `verify_interface`.

Method-call syntax follows the import rule: `x.name(…)` falls back to the
native `name(x, …)` for a builtin, or for a host native declared (under its
own name) in the file that writes the call — that file, not some other file
of the program.
