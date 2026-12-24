# State

The `state` keyword declares a persistent variable: initialized once, then
keeping its value from one run of the program to the next, and across a hot
reload. It is how a script that re-runs every frame remembers anything.

```petal
state hits = 0
hits += 1
print(hits)
```

"From one run to the next" needs something that keeps the values. A host that
runs the script every frame (a game, a UI panel, an editor) keeps them in
memory. A plain `petal run` does not: each run starts from the initial values,
and `petal run` warns that the script declares `state`. Give it a file with
`--state-storage` and it loads every state value from the file before the run
and saves them after:

```console
$ petal run counter.ptl
warning: this script declares `state` (`hits`), and 'petal run' does not keep state between runs: ...
1
$ petal run --state-storage counter.state.json counter.ptl
1
$ petal run --state-storage counter.state.json counter.ptl
2
```

The file is JSON and is created when missing. A value that cannot be stored
(a function, a host handle) is left out with a warning, and a run that fails
does not write the file. `petal help run` has the details, and
[Sessions](../sessions.md) keep named states for a project without a file.

Each call path that reaches a declaration gets its own slot, so two callsites
of a helper hold two independent values, and a function called inside a `for`
holds one per iteration, keyed by its position, or by the item with
`for t in tasks key t.id`. A top-level `state var` is
the one cell that every function shares; holding a [map](maps.md) in it gives
shared state with one value per key. The keyed form `state(key) name = …` was
removed (it is a compile error) in favour of keyed loops, that map and
[`memo`](#memo--a-cached-result).
A `map` callback holds one slot per element, like a loop body. Declaring `state`
in the callback of another higher-order builtin (`filter`, `reduce`, …) is an
error; use `map` or write the loop.

The full description is in [Inline state](inline-state.md): the
keying rules, `state var`, how long a slot lives, why a table
that never changes belongs in a [`const`](variables.md#const--a-value-that-must-be-constant)
and not in `state`, and what a hot reload keeps.

## `memo` — a cached result

`memo(key) name = init` caches a pure result by key. The initializer runs only
when the declaration has no entry for the key's value; otherwise the name is
bound to the value computed before. Unlike `state`, the entry ignores the call
path, so every caller that asks for the same key shares it.

```petal
fn glyph_width(ch)
  memo(ch) w = len(ch) * 7   # computed once per character
  w
print(glyph_width("a") + glyph_width("a"))   # 14
```

A memo cannot be reassigned, is dropped when a run does not use it, and is a
cache rather than state: host state dumps and `--state-storage` leave it out,
and a reload that changes the program clears it. See
[Cached results: `memo`](memo.md).

## `speculate` — a hypothetical call

`speculate(f, ...args)` calls `f(...args)` as if: the call sees the live
program's state and data, and when it returns every `state` write, every
`set`, every random draw and everything it emitted is put back. A native
whose effect would escape the run (a host's `save_file`) is not called. It
returns `{value, emits, places}`: what `f` returned, what it would have drawn
or pushed (`[{channel, value, at}]`), and what it recorded with
`speculate_place(key, value)`.

```petal
fn bump()
  state n = 0
  n += 1
  speculate_place("n", n)
let r = speculate(bump)
print(r.value)              # 1
print(r.places[0].value)    # 1
print(speculate(bump).value) # 1
```

`speculating()` is true inside one; a `speculate` inside another is an
error. See [Hypothetical calls: `speculate`](speculate.md).

## See also

- [Inline state](inline-state.md): `state` in full
- [Cached results: `memo`](memo.md)
- [`speculate`](speculate.md)
- [Static values](static-values.md)
