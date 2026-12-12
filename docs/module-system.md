# Module system

A Petal program can be split across files. Each file is a *module*; `import`
pulls another module's exported names into the current file. All the
modules of a program are compiled together into one program — there is no
separate compilation and no runtime linker.

This page covers the `import` forms, which name wins, how a module is
identified and found, and what a host does to offer its own modules.
[Packages](packages.md) covers the `petal.toml` manifest, dependencies, the
lockfile and the package commands.

Nothing arrives without an import except the core builtins and
[`std`](#the-standard-prelude). A UI script says `import ui`; a script that
calls `noise` says `import noise`; a host's own functions come from the
host's package.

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
([usage/ffi.md](usage/ffi.md#native-interfaces-native-fn)): `pub native fn mouse_x() -> int`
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
  [overload merging](syntax/function-overloading.md#sets-merge-across-modules);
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
tags of a module's enum: see [ffi.md](usage/ffi.md).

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
inside a function still needs [`get`](syntax/var.md#reading-a-cell-get), because it is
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

The variants of an [overloaded function](syntax/function-overloading.md) share one
name, so either all of them are `pub` or none. A mixed group is an
error:

```
Error: overloaded function 'f' has mixed `pub` markers: mark all overloads `pub` or none
```

Selectively importing `f` from two modules is a collision like any other.
Sets declared in different modules do merge by arity where one binding lands
on another in a lower tier, and where two plain imports offer different
arities — see [Which name wins](#which-name-wins) and [Sets merge across
modules](syntax/function-overloading.md#sets-merge-across-modules).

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
   [`[dependencies]`](packages.md#dependencies). The *project's* manifest — the one
   nearest the program's entry file — is asked next, which is how code with
   no manifest of its own (`-e` code run inside a project, the modules of a
   bundled or in-memory package) picks up the project's choice of a package.
   A `git` dependency is found where [the package manager](packages.md#the-package-manager)
   put it: `vendor/<name>` at the project root, else the cache, as
   `petal.lock` pins it. That takes the package manager, which the `petal`
   binary registers and an embedding host registers only if it links
   `petal-pkgman` ([install on demand](packages.md#install-on-demand)). A `vendor/<name>` directory also answers for a name
   no manifest lists.
3. **The search path**: packages under the directories given with
   `petal run -I <dir>` (repeatable, and accepted by every command that
   compiles) or `env.add_module_path`, then under the `PETAL_PATH`
   directories. A search directory offers the package it *is* (when it holds
   a `petal.toml`) and each package directly under it. It is a place to find
   packages, not loose files: `-I lib` does not make `lib/util.ptl`
   importable as `util`.
4. **The packages bundled in the `petal` binary**, which every embedding
   of the runtime carries as well: `core`, the domain builtin packages
   (`vec2`, `noise`, `color`, …), `ui`, `bloom`, `text_layout` and `glsl`.
   [Bundled packages](packages.md#bundled-packages) lists them. A bundled
   package is Petal source and `native fn` declarations only, so
   `petal lint` resolves `import ui` with no host. *Running* a script that
   uses a declared native needs a host that registers it; see
   [Host interface packages](#host-interface-packages). A package of the
   same name found at an earlier step — a host registration, a
   `[dependencies]` entry of the project — wins over the bundled copy.

Every command that compiles, and the language server, finds the manifest by
walking up from the file it is given. Inside a project nothing needs a flag.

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
[Builtins](Builtins.md#which-builtins-need-an-import)).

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

A [`state`](features/inline-state.md) slot is keyed by where it is declared,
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

## Migrating with `petal migrate`

Code written before these rules does not load: it imports sibling files by
bare name, writes `import m: *`, or uses a host's names and the domain
builtins with no import at all. Two commands fix it, in this order:

```bash
petal migrate .       # rewrite old import lines (the `old-imports` migration)
petal lint --fix .    # add the imports a file is missing (the `missing-import` rule)
```

[CLI.md](CLI.md#old-imports--imports-for-the-current-module-system) lists
every rewrite, and [the rule](CLI.md#missing-imports) says which packages it
knows about.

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
- A package registry. `path` and `git` [dependencies](packages.md#dependencies)
  resolve; a version string is the error "registries are not supported yet".
- Distributing a module as compiled IR. Programs always compile from
  source.

## Packages

A `petal.toml` at the root of a directory turns it from "some `.ptl` files"
into a package with a name. Every `.ptl` file under its module directory is
importable as `<name>/<module>`, and the module named after the package is a
bare `import <name>`. [packages.md](packages.md) is the reference: the
[manifest](packages.md#the-manifest) and its keys, the dependency forms,
`[requires]` and what a host provides, and how a library is shipped.

### The package manager

`petal init`, `add`, `remove`, `install`, `update`, `vendor`, `bundle` and
`packages` manage a project's dependencies and `petal.lock`. See
[packages.md](packages.md#the-package-manager).

## Embedding

This section is what a host must do for its scripts' imports to resolve.
The rest of the host API is in [usage/ffi.md](usage/ffi.md) (Rust),
[usage/embedding-guide.md](usage/embedding-guide.md) (host patterns) and
[usage/embedding-c.md](usage/embedding-c.md) (C and C++).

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
[usage/ffi.md](usage/ffi.md#modules-and-packages).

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
([usage/embedding-c.md](usage/embedding-c.md#modules-and-packages)).

A program loaded from a string (`load_program(source)`) has no file:
`import ./x` in it reaches a module registered in memory as `x`, and
nothing on disk unless the host opts in with `set_inline_import_dir`. A
relative import *between* in-memory modules resolves against the importer's
registered name — `register_module("bloom/menu", …)` saying
`import ./motion` finds `bloom/motion`.

`module_manifest` lists every file a program was compiled from, so a host
can watch all of them and reload when an imported file changes
([features/hot-reload.md](features/hot-reload.md)). Module functions are
addressable by qualified name
(`env.call_function(stack, "ui::button", args)`), and module `state`
appears in state JSON under `ui::scroll`-style names.

The wasm bindings expose `register_module` and `register_package` (a JSON
object of module name to source); the C bridge has `pb_vm_register_module`,
`pb_vm_register_package` and `pb_vm_add_package`. A host with no filesystem
loads a whole project from the output of
[`petal bundle`](packages.md#bundles).

### Host interface packages

A host adds no names to a script's scope by itself. A native is reachable
from a script only through a `native fn` declaration in scope
([usage/ffi.md](usage/ffi.md#native-interfaces-native-fn)), so a host ships an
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
[usage/ffi.md](usage/ffi.md#native-interfaces-native-fn), which is the
reference for each of these:

- **Register the natives first, the package after.** Registering a package
  gives the natives already registered the parameter names it declares, so
  `spawn(kind: "ball", …)` binds by name.
- **Say what you provide.** A package that needs the host says so in its
  manifest ([`[requires]`](packages.md#requires)), and the host announces the
  interface with `env.provides("game", "0.2.0")`, or
  `env.provides_package("game")` to take the version from the registered
  package's `petal.toml`. `petal_ui::register_all` provides `ui`
  ([usage/ffi.md](usage/ffi.md#modules-and-packages) has the call for a host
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
