# Exporting

A module's top-level declarations are private unless marked `pub`. That
includes a `native fn` — the declaration of a function the host implements
([Embedding](embedding.md#host-interface-packages)): `pub native fn mouse_x() -> int`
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
Error: module 'ui' has no export 'nope' (exports: button, palette, twice)
```

When the module declares the name without `pub`, the error says so:

```
Error: module './model' has no export 'f': it is declared there without `pub` (write `pub fn f`); exports: g
```

So does the error for a bare `f(...)` after `import ./model`. For a package's
module it says only that the name is private to it.

A qualified access, read (`ui.helper`) or called (`ui.helper()`), compiles
to a line that fails when it runs. `petal lint` reports it as an error at
its position, whether or not the line would ever run, and `petal run`
does not start a program that has one:

```
error: module 'ui' has no export 'helper' (declarations are private unless marked `pub`)
 --> [line 4, column 7]
```

## Re-exporting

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

The facade's own imports follow [the usual tiers](importing.md#which-name-wins):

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

## Classes and methods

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
[canonical name](importing.md#module-identity): `./level::Phase`, `ui::Align`. A variant's
tag is built from it (`./level::Phase.play`), and so is the tag a class
instance carries. `print`, `str`, `.name` and `type()` leave the module out
(`Phase.play`, `"play"`, `"Phase"`), so two same-named types from different
modules print alike; runtime error messages and `petal show ir` show the full
identity, and a type warning spells it out when two types share a name
(`expected \`Circle\`, found \`./shapes::Circle\``). Comparing variants of two
different enums with `==` is a checker warning.

Methods attach to the class their declaration names where it is written
(`fn Circle.area` in `app.ptl` means `app.ptl`'s `Circle`), and stay
program-wide for that class.

## An exported `var` is read-only to importers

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

## Overloaded functions

The variants of an [overloaded function](../syntax/function-overloading.md) share one
name, so either all of them are `pub` or none. A mixed group is an
error:

```
Error: overloaded function 'f' has mixed `pub` markers: mark all overloads `pub` or none
```

Selectively importing `f` from two modules is a collision like any other.
Sets declared in different modules do merge by arity where one binding lands
on another in a lower tier, and where two plain imports offer different
arities — see [Which name wins](importing.md#which-name-wins) and [Sets merge across
modules](../syntax/function-overloading.md#sets-merge-across-modules).
