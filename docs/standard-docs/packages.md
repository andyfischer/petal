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
[packages](#packages): the manifest, dependencies, the host interfaces a
package requires, the lockfile, the cache, vendoring, and every package
command. Last come what a host does to offer its own modules
([Embedding](#embedding)) and how to [migrate older
code](#migrating-with-petal-migrate).

Nothing arrives without an import except the core builtins and
[`std`](#the-standard-prelude). A UI script says `import ui`; a script that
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

## Importing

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

### Which name wins

A bare name is looked up in four tiers, strongest first:

1. a declaration in the file,
2. a name imported selectively,
3. a name from a plain import,
4. the implicit prelude — the core builtins and [`std`](#the-standard-prelude).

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

### Import paths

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
  directory. Inside a [package](#packages) it may not leave the package root
  (the directory holding `petal.toml`); a loose script has no such limit.
- **Anything else starts with a package name.** A bare first segment is
  *never* a sibling file: `import level` does not find `level.ptl`, it looks
  for a package called `level`. The error says what to write instead:

  ```
  Error: cannot find module 'level' (imported by main.ptl): there is no package named
  'level' — a bare name is always a package. The file beside this one is `import ./level`
  (`petal migrate` rewrites these)
  ```

  [Where packages are found](#where-packages-are-found) lists the places a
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

#### Quoted paths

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

### Module identity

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

## Exporting

A module's top-level declarations are private unless marked `pub`. That
includes a `native fn` — the declaration of a function the host implements
([usage/ffi.md](../usage/ffi.md#native-interfaces-native-fn)): `pub native fn mouse_x() -> int`
exports `mouse_x` like any other name, which is how a host's interface module
(petal-ui's `ui`) hands its natives to scripts.

```petal ignore
# ui.ptl
pub fn button(label)         # importable: button, ui.button, `import ui: button`
  "[" ++ label ++ "]"

fn helper(x)                 # private to ui.ptl
  x + 1
```

`pub` goes directly before the declaration keyword: `pub fn`, `pub let`,
`pub const`, `pub var`, `pub state`, `pub enum`, `pub class`. A `pub enum` exports its
name, and its variants are members of that name, in expressions and in `match`
patterns alike: `palette.Color.red` after `import ./palette`, or `Color.red`
after `import ./palette: Color`. A variant is not an export of its own, so
`import ./palette: red` is an error. A `pub class` exports its constructor and its type name. `pub` in
the entry file is allowed but does nothing, since nothing imports the entry
file.

`pub` used to be spelled `export`. The old word still works everywhere `pub`
does, with no removal planned, and means exactly the same thing; `petal lint`
reports it (rule `old-syntax`), and `petal migrate` rewrites it
(migration `export-to-pub`). Both words are reserved.

A leading underscore carries no meaning: `fn _helper` is private because it
lacks `pub`, not because of the name.

Naming something that is not exported is an error. A selective import
fails at compile time and lists what the module does export:

```
Error: module 'ui' has no export 'helper' (exports: button, palette, twice)
```

A qualified access, read (`ui.helper`) or called (`ui.helper()`), compiles
to a line that fails when it runs. `petal lint` reports it as an error at
its position, whether or not the line would ever run, and `petal run`
does not start a program that has one:

```
error: module 'ui' has no export 'helper' (declarations are private unless marked `pub`)
 --> [line 4, column 7]
```

### Re-exporting

A **facade** module presents one import surface over a library's several
implementation modules. `pub import` builds it declaratively — the
facade names the modules, not each of their exports, so a name added to an
implementation module needs no edit here:

```petal ignore
# bloom.ptl — the whole facade
pub import ./button               # every export of bloom/button
pub import ./menu
pub import ./theme: accent        # just these
```

An importer of `bloom` sees those names as if `bloom` had declared them:

```petal ignore
import bloom
button("ok")        # bloom/button's, whole overload set and all
bloom.open()        # bloom/menu's
```

The two forms:

- **`pub import m`** re-exports every export of `m` under its own name,
  *and* binds it locally like any plain import, so the facade can use what
  it passes on. Whole overload sets travel: a `button` with two arities
  arrives with both.
- **`pub import m: a, b`** re-exports exactly those names. Naming
  something `m` does not export is the usual compile error —
  `module 'bloom/menu' has no export 'nope' (exports: close, open)` — which
  is the check a hand-written facade could not give you.

What a facade passes on is names, never the module itself: the qualifier a
plain `pub import` binds is local to the facade, so `bloom.menu.open()` does
not work. Import `bloom/menu` when you want the `menu` qualifier.

The facade's own imports follow [the usual tiers](#which-name-wins):

- a top-level declaration in the facade wins over a re-exported name,
  silently — a `pub fn` of its own is what gets exported, and a private
  declaration keeps the name out of the facade's surface;
- a re-export over a name a lower tier already provides composes with
  [overload merging](../syntax/function-overloading.md#sets-merge-across-modules);
- **two `pub import`s offering the same name** follow the plain-import
  rules. Function sets with different parameter counts merge. Otherwise the
  name is ambiguous — which is *not* an error in the facade, where nobody
  used it. The error belongs to the file that finally uses the name, bare or
  as `facade.name`. It names the facade and the two original modules, and
  spells an import of one of them from the file that used the name:

```
Error: `shared` is ambiguous: './kit/bloomx' re-exports it from both './kit/a' and './kit/b' —
import it from one of them directly, as `import ./kit/a: shared`
```

  Inside the facade itself, the usual message applies, with the facade's own
  qualifiers (`write a.shared or b.shared`).

Chains work — a facade over a facade re-exports what it received — and a
re-export cycle is caught by the ordinary cycle check
(`import cycle: a -> b -> a`) rather than hanging. Re-exporting does not
widen privacy: a `pub import` only ever carries names the target marked
`pub`.

### Classes and methods

Methods are program-wide. A module that declares `fn Rect.area(r: Rect)`
gives every `Rect` in the program that method, and an importer can add its
own methods to a class it imported.

Enum methods (`fn Kind.describe(k: Kind)`) are program-wide too, but only
the file that declares the enum may declare them: a method on an imported
enum is a compile error, so two importers cannot both add `describe`. A
variant reaches its enum's method through the identity in its tag, so a
module's `Phase.label` and the entry file's `Phase.label` stay apart.

The class *name* follows `pub`, and it is one name for both uses: the
constructor `Circle(...)` and the type in an annotation `c: Circle`. An
unexported class is private in both positions; using it as a type elsewhere
is the usual `unknown type name` warning.

```petal ignore
# shapes.ptl
class Hidden          # no `pub`
  a: int

pub class Circle
  radius: int

# app.ptl
import ./shapes
fn f(c: Circle) c.radius end   # fine — `Circle` is exported
fn g(h: Hidden) h.a end        # warning: unknown type name `Hidden`
```

An imported class or enum can also be named through its module qualifier,
in any type position, like its constructor and its variants are:

```petal ignore
import ./shapes as sh
fn area(c: sh.Circle) -> float 3.14159 * c.radius * c.radius end
fn first(cs: list) -> sh.Circle? cs[0] end   # `?` after the whole name
```

`sh.Circle` names the module's own `Circle`, the same type a bare `Circle`
is when nothing else claims that name. The qualifier is one that a
plain import, an `as` import or an implicit import binds; a selective import
(`import ./shapes: Circle`) binds none. A name the module does not export, or
a qualifier no import binds, is the `unknown type name` warning, saying which:

```
warning: unknown type name `sh.Hidden`: module './shapes' has no export `Hidden`
```

A class or enum belongs to the module that declares it. Two files may each
declare `class Dup` or `enum Phase`, exported or not, and they are two
different types: a `Dup` built by one is not the other's, and `a.Phase.play
== b.Phase.play` is false. A file may also declare a class an import exports:
the file's own declaration wins the bare name, and the qualifier still
reaches the other (in an annotation too, as `shapes.Circle`):

```petal ignore
import ./shapes          # exports class Circle
class Circle
  r: int
Circle(1)                # this file's Circle
shapes.Circle(2)         # the module's
```

Two plain imports that both export `Kind`, used bare, are the usual
ambiguity error; `a.Kind` or a selective import picks one.

**Identity and display.** A type's identity is its name in the entry file
and `<module>::Name` in any other module, under the module's
[canonical name](#module-identity): `./level::Phase`, `ui::Align`. A variant's
tag is built from it (`./level::Phase.play`), and so is the tag a class
instance carries. `print`, `str`, `.name` and `type()` leave the module out
(`Phase.play`, `"play"`, `"Phase"`), so two same-named types from different
modules print alike; runtime error messages and `petal show ir` show the full
identity, and a type warning spells it out when two types share a name
(`expected \`Circle\`, found \`./shapes::Circle\``). Comparing variants of two
different enums with `==` is a checker warning. A host that builds or reads
tags of a module's enum: see [ffi.md](../usage/ffi.md).

Methods attach to the class their declaration names where it is written
(`fn Circle.area` in `app.ptl` means `app.ptl`'s `Circle`), and stay
program-wide for that class.

### An exported `var` is read-only to importers

Importers can read an exported `var` but not write it. The cell belongs to
the module that declared it:

```petal ignore
import ./tally: hits
set hits = 5     # Error: `hits` is a `var` exported by module `./tally`;
                 #        only `./tally` can write it — call a function it exports instead
```

Export a function that does the write instead. Reading an imported `var`
inside a function still needs [`get`](../syntax/var.md#reading-a-cell-get), because it is
still a cell read and the importer sees the owner's writes as they happen:

```petal ignore
import ./tally: hits, bump

bump()
bump()
print(hits)              # 2

fn describe()
  "hits: {get hits}"     # live: reflects whatever `tally` has written
```

The qualified form `tally.hits` needs no `get`; it reads the current value
where it is written.

### Overloaded functions

The variants of an [overloaded function](../syntax/function-overloading.md) share one
name, so either all of them are `pub` or none. A mixed group is an
error:

```
Error: overloaded function 'f' has mixed `pub` markers: mark all overloads `pub` or none
```

Selectively importing `f` from two modules is a collision like any other.
Sets declared in different modules do merge by arity where one binding lands
on another in a lower tier, and where two plain imports offer different
arities — see [Which name wins](#which-name-wins) and [Sets merge across
modules](../syntax/function-overloading.md#sets-merge-across-modules).

## Where packages are found

A [relative path](#import-paths) needs no search: it is a file, relative to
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
   [`[dependencies]`](#dependencies). The *project's* manifest — the one
   nearest the program's entry file — is asked next, which is how code with
   no manifest of its own (`-e` code run inside a project, the modules of a
   bundled or in-memory package) picks up the project's choice of a package.
   A `git` dependency is found where [the package manager](#the-package-manager)
   put it: `vendor/<name>` at the project root, else the cache, as
   `petal.lock` pins it. That takes the package manager, which the `petal`
   binary registers and an embedding host registers only if it links
   `petal-pkgman` ([install on demand](#install-on-demand)). A `vendor/<name>` directory also answers for a name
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
   [Host interface packages](#host-interface-packages).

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
as](#module-identity). If `a` and `b` both import `base`, there is one
`base`, and its top-level code runs once. Import cycles are an error that
shows the path, and so is importing the program's entry file:

```
Error: import cycle: cyc1 -> cyc2 -> cyc1
```

### The standard prelude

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
[Builtins](builtins.md#which-builtins-need-an-import)).

### Bundled packages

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
| `noise`, `color`, `vec2`, `json`, `io` | The domain builtins. Every runtime implements them; a script imports the package to use its names. See [Builtins](builtins.md#which-builtins-need-an-import). |
| `autodiff` | Derivatives and solving by finite differences (`deriv`, `jacobian`, `solve_step`, `solve`), written in Petal over core natives. See [Differentiation](../features/differentiation.md). |
| `ui` | The petal-ui interface ([core-stdlib/ui](../../core-stdlib/ui)): the `native fn` declarations of every petal-ui native, and the widget library written over them. A native package: its natives are the Rust crate `petal-ui` in `core-stdlib/ui/native`. `ui/input` is its input, timing and frame half alone. Needs a petal-ui host to run. |
| `bloom` | The component library ([core-stdlib/bloom](../../core-stdlib/bloom)). Requires `ui`. Feature `bloom`. |
| `text_layout` | Text placement ([core-stdlib/text-layout](../../core-stdlib/text-layout)). Requires `ui`. Feature `text_layout`. |
| `glsl` | Petal to GLSL, experimental ([core-stdlib/glsl](../../core-stdlib/glsl)). Feature `glsl`. |

A package of the same name found at an earlier step wins over the bundled
copy: a host registration, a `[dependencies]` entry, a `vendor/<name>`
directory, or a package on `-I`.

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

Everything else is [the tier order](#which-name-wins), and it is silent: a
declaration over a plain import, a selective import over a plain one, any
of them over the prelude. `let m1 = 5` after `import ./m1` just rebinds the
name. Two plain imports that offer one name are neither: they are an error
only where the name is used bare.

### `state` in modules

A [`state`](../features/inline-state.md) slot is keyed by where it is declared,
and the module is part of that key. Two modules declaring `state scroll`
get two slots, as do two functions declaring `state row`. The entry file's
keys are unchanged by the module system, so a single-file program's
hot-reload state is unaffected.

Moving a `state` declaration to another file, or renaming a module, changes
its key and drops that state on the next reload — the same as renaming the
variable. The module half of the key is the module's [canonical
name](#module-identity), so it does not depend on how any importer spelled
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
| `version` | Dotted numbers (`0.1.0`). It is what `petal packages` and `petal.lock` show, and what a host announces when the package is its interface. |
| `modules` | The directory holding the modules, relative to the manifest. |
| `description` | The one-line summary of the package. The `package-description` lint warns when it disagrees with the first sentence of the root module's `@module_doc` ([CLI.md](../CLI.md#rules)). |

Any other key under `[package]`, and any table other than these three,
[`[host]`](#host), `[lint]` and [`[sessions]`](#sessions), is ignored, so a manifest can carry metadata
this version does not read.

`[lint] enable = ["undocumented-pub"]` turns on opt-in `petal lint` rules for
every file under the manifest, beside the default ones
([CLI.md](../CLI.md#lint--check-programs-without-running-them)).

Every `.ptl` file under the module directory is importable as
`<name>/<path>`, nested directories included: `src/widgets/button.ptl` of
`bloom` is `import bloom/widgets/button`. The module named after the package
(`src/bloom.ptl`) is a bare `import bloom`, which is where a
[facade](#re-exporting) goes.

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
[identity](#module-identity) is the package's own name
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
([Where packages are found](#where-packages-are-found)).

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
[Host interface packages](#host-interface-packages)). When a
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
than rely on this; see [Host interface packages](#host-interface-packages).

### `[sessions]`

```toml
[sessions]
gc_blob_days = 14                  # default
gc_sweep_unreferenced = true       # default
gc_keep_kinds = ["impact-report"]  # default
```

How `petal session gc` frees the space [sessions](../features/sessions.md)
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

## The package manager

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

### `petal init`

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
[Module identity](#module-identity).

### `petal add`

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

### `petal remove`

```
petal remove <name>...
```

Deletes each named entry from `[dependencies]` and installs again, which
drops from `petal.lock` every package nothing depends on any more. A
`vendor/<name>` directory is left for you to delete.

### `petal install`

```
petal install [--locked]
```

Resolves the dependency graph into exactly one version of each package,
fetches what is missing, verifies every tree against the lockfile, and
writes `petal.lock` beside `petal.toml`. `--locked` fails instead of
changing `petal.lock`, for CI.

You rarely need to run it by hand: `petal add` installs, and the commands
that compile [install on demand](#install-on-demand).

### `petal update`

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

### `petal vendor`

```
petal vendor
```

Installs, then copies each git package of the locked graph into
`vendor/<name>` at the project root. Path dependencies are already on disk
and are not copied. See [The cache and `vendor/`](#the-cache-and-vendor).

### `petal bundle`

```
petal bundle <entry> [-o <file> | --output <file>] [--no-libraries]
```

Prints every module of the installed graph, the project's own package
included, as one JSON document, on stdout or into `<file>`, plus each
bundled library the entry imports. Installs first if something is missing.
`--no-libraries` leaves the bundled libraries out, for a host built with
them. See [Bundles](#bundles).

### `petal packages`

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
[CLI.md](../CLI.md#packages--show-the-project-and-the-libraries-available)
lists the fields of each.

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

`petal install` writes `petal.lock` beside the project's `petal.toml`. Commit
it. Each package of the graph has an entry:

```toml
# Written by `petal install`. Commit this file; do not edit it by hand.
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
present, against the locked hash. A mismatch is an error; `petal update
<name>` re-pins when the change is expected.

The hash is checked by `petal install`, `petal update` and `petal vendor`,
not on every load: `petal run`, `petal lint` and a host read a cached or
vendored tree as it is on disk. Run `petal install --locked` (in CI, say) to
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

`petal vendor` copies each git package into `vendor/<name>` at the project
root. **`vendor/<name>` is used in preference to the cache** by every
command and every host, so a project with `vendor/` checked in builds with
no network and no cache. While `vendor/` exists, `petal install` and `petal
update` keep the packages in it in step with `petal.lock`. A vendored tree
edited by hand still loads, but fails `petal install`'s verification until
`petal vendor` rewrites it. Directories under `vendor/` that the lockfile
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
petal.lock in /work/game — run `petal install`
```

`petal migrate`, `petal suggest`, `petal refactor` and the language
server never fetch. They read `petal.lock` and open the vendored or cached
tree, and report an uninstalled dependency with the error above.

The package manager is the `petal-pkgman` crate (`core-sdk/petal-pkgman`),
which the `petal` binary links and the `petal` library does not, so a
runtime embedded in another program (a wasm page, the SDL or C host) does
not carry it. Such a host resolves path dependencies and `vendor/<name>`
directories as above, but a git dependency is an error unless the host
registers the package manager, once per process, with
`petal_pkgman::register()`; `env.set_install_on_demand(true)` then lets a
missing one be fetched at load (off by default). See [Embedding](#embedding).

A host with no filesystem uses a bundle instead.

## Bundles

`petal bundle <entry>` prints the installed graph in the in-memory form a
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
(`pub import ./button`; see [Re-exporting](#re-exporting)).
State the host interfaces it needs under `[requires]` and the packages it
imports under `[dependencies]`.

Users reach it with a `[dependencies]` entry: a `path` for a copy on disk, or
`git` with a tag for a repository whose root holds the `petal.toml`. Tag
releases with dotted versions (`v1.2.0`) so that two dependents asking for
different tags can be ordered.

## Embedding

This section is what a host must do for its scripts' imports to resolve.
The rest of the host API is in [usage/ffi.md](../usage/ffi.md) (Rust),
[usage/embedding-guide.md](../usage/embedding-guide.md) (host patterns) and
[usage/embedding-c.md](../usage/embedding-c.md) (C and C++).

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
[usage/ffi.md](../usage/ffi.md#modules-and-packages).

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
([usage/embedding-c.md](../usage/embedding-c.md#modules-and-packages)).

A program loaded from a string (`load_program(source)`) has no file:
`import ./x` in it reaches a module registered in memory as `x`, and
nothing on disk unless the host opts in with `set_inline_import_dir`. A
relative import *between* in-memory modules resolves against the importer's
registered name — `register_module("bloom/menu", …)` saying
`import ./motion` finds `bloom/motion`.

`module_manifest` lists every file a program was compiled from, so a host
can watch all of them and reload when an imported file changes
([features/hot-reload.md](../features/hot-reload.md)). Module functions are
addressable by qualified name
(`env.call_function(stack, "ui::button", args)`), and module `state`
appears in state JSON under `ui::scroll`-style names.

The wasm bindings expose `register_module` and `register_package` (a JSON
object of module name to source); the C bridge has `pb_vm_register_module`,
`pb_vm_register_package` and `pb_vm_add_package`. A host with no filesystem
loads a whole project from the output of
[`petal bundle`](#bundles).

### Host interface packages

A host adds no names to a script's scope by itself. A native is reachable
from a script only through a `native fn` declaration in scope
([usage/ffi.md](../usage/ffi.md#native-interfaces-native-fn)), so a host ships an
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

Only `ui` is bundled in the `petal` binary. The others are found by the stock
CLI as path dependencies of the script's project (the example trees in this
repository carry a `petal.toml` that lists them) or with `-I`.

What the host owes the package is described in
[usage/ffi.md](../usage/ffi.md#native-interfaces-native-fn), which is the
reference for each of these:

- **Register the natives first, the package after.** Registering a package
  gives the natives already registered the parameter names it declares, so
  `spawn(kind: "ball", …)` binds by name.
- **Say what you provide.** A package that needs the host says so in its
  manifest ([`[requires]`](#requires)), and the host announces the
  interface with `env.provides("game", "0.2.0")`, or
  `env.provides_package("game")` to take the version from the registered
  package's `petal.toml`. `petal_ui::register_all` provides `ui`
  ([usage/ffi.md](../usage/ffi.md#modules-and-packages) has the call for a host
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

## Environment variables

`PETAL_HOME` moves `~/.petal` (the cache), `PETAL_OFFLINE=1` forbids fetching
and on-demand installs, and `PETAL_PATH` adds directories to the search
path. [CLI.md](../CLI.md#environment-variables) lists every variable the
`petal` binary reads.

## Migrating with `petal migrate`

Code written before these rules does not load: it imports sibling files by
a bare name, writes `import m: *`, or uses names that used to be in scope
with no import (a host's natives and widgets, and the domain builtins that
now live in packages). `petal migrate` rewrites the import lines, and `petal
lint --fix` adds the missing ones, in this order:

```bash
petal migrate --check .     # print what would change
petal migrate .             # rewrite old import lines (the `old-imports` migration)
petal lint --fix .          # then add the imports a file is missing (the `missing-import` rule)
```

They know the bundled packages, the `[dependencies]` of the file's project,
and the packages under `-I` and `PETAL_PATH`; for a host whose interface
package is not a dependency yet, pass it with `-I`.
[CLI.md](../CLI.md#old-imports--imports-for-the-current-module-system) lists
every rewrite, and [Missing imports](../CLI.md#missing-imports) says which
packages the rule knows about and what is left for you to decide.

What they cannot do for you is decide an [ambiguity](#which-name-wins) the
new bare binding introduced: qualify the use, or pin the name with a
selective import.

## Not supported

- Dotted module names (`import lib.geom`). Nesting is spelled with `/`, and
  a file is reached with `./` or `../`. A quoted path is only for a name that
  is not an identifier ([Quoted paths](#quoted-paths)).
- Renaming a name in a selective import (`import m: v as w`).
- Absolute paths, and a bare name for a sibling file.
- A star import (`import m: *`). A plain `import m` binds every export.
- Imports anywhere but the top of a file, including conditional imports
  (an error).
- Reaching a module through a facade's qualifier
  (`bloom.menu.open()`); module names are not values, and a facade passes on
  names, not qualifiers.
- A package registry: there is no index and no `publish`. `path` and `git`
  [dependencies](#dependencies) resolve; a version string in
  `[dependencies]` is the error "registries are not supported yet".
- Distributing a module as compiled IR. Programs always compile from
  source.
- A `subdir` for a git dependency: the package is the repository root.
- Overriding a transitive dependency's source from the project manifest. Two
  sources for one package name are an error.
- Bundling a project that renames a dependency, and bundling loose files
  outside the module directory.
- `--json` output for the package-manager commands other than `packages`.
