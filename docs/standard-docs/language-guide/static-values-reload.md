# Static values: hot reload, limits and host natives

Part of [Static values and `const(…)`](static-values.md): what happens to kept
values when the source is edited under a running program, which values cannot
be kept, and how a host marks a native as constant.

## Following edits on hot reload

A static value follows its source. A hot reload keeps the
values the edit cannot have changed, and the next run rebuilds the rest. This
is the difference from a table parked in `state`, which is built once and
never again.

A value is **rebuilt** when the edit touched:

- the statement that declares it;
- anything it depends on: a table it is built from, a function it calls
  (a literal edited inside a function body changes the function), every
  method of a name it calls, an enum whose data it reads;
- what one of the names it uses means. A new import, a declaration that
  shadows a builtin or a module's export, an added overload and an added
  method all rebuild the values that could now resolve differently.

Everything else is **kept**. Editing a draw function, a comment, or one table
out of forty rebuilds at most what reads the edited thing. `petal show static
--json` lists each declaration's dependencies under `depends_on`.

A rebuilt value that comes out the same as it was keeps the old heap value.
An edit to a helper function that leaves a table unchanged costs the rebuild
and changes nothing else.

Every value is rebuilt, as if nothing were followed, when the diff cannot say
what changed: top-level statements changed order, the set of source files
changed (an import added or removed), a source file could not be read, or the
new text is an edit the diff does not classify.

Three limits:

- Values kept inside function bodies are not followed. Any reload that
  changes a value or recompiles empties all of them, and each is built again
  by the next call that reaches it. A reload that only moves text (a comment,
  whitespace) leaves them.
- Only the stack the reload was asked of keeps anything. Every other stack of
  the program, and a fork, rebuilds its static values on its next run.
- A reload does not change which objects are shared. A rebuilt value holds
  the kept values it is built from themselves (`let C = [B, 1]`, with `B`
  kept and `C` rebuilt, holds the kept `B`, so `freeze(B)` is seen through
  `C[0]`), and a value is kept only together with the values it was built
  from: when `B` is rebuilt, `C` is too, whatever the edit was. A table
  frozen before the reload stays frozen when it is kept, and is a new,
  unfrozen one when it is rebuilt.

The unit of rebuilding is the value. Each value that something outside its
own statement reads is built and stored on its own, so a rebuilt table leaves
the tables written around it kept. What is rebuilt together is what cannot be
told apart: a table that only one other value reads and that value, and the
values one statement binds.

### The reload report

A host prints what happened after each reload. The SDL host and Garden print:

```text
[hot-reload] constants: 2 rebuilt (TILES, WIDTHS), 41 kept
[hot-reload] stale seed: state grid was initialized from TILES, which changed; it keeps its value
[hot-reload] stale cache: state DEFS is filled from GENERIC, which changed, behind a test; it keeps what it built
```

Nothing is printed for a reload that reached no constant and left no stale
seed. When everything was rebuilt the line ends with the reason (`(all of
them: …)`).

A **stale seed** is a top-level `state` that kept its value although its
initializer reads something the edit changed, or was itself edited. That is
how `state` has always behaved: an initializer runs once. The line makes it
visible when a table reloads and a `state` built from it does not. If the
`state` should have followed, it is a constant: see
[`const(…)`, `let` or `state`](static-values.md#const-let-or-state).

A **stale cache** (`StaticReload::stale_caches`) is the same thing one step
removed: a top-level `state` that code fills behind a test of a cell the
same branch writes. That is the cell itself, as in `if get DEFS == nil then
set DEFS = build() end`, or a key remembered beside it, as in `if k != get
KEY then set KEY = k; set BAKED = bake(k) end`; at the top level or inside a
function. Its initializer reads nothing, so it is never a stale seed, and it
keeps what it built from the old constant until its test passes again. The
line names the cell and the first changed declaration its cached value is
built from (a constant, or a function that builds it), found through the
functions the written value calls. A cell that is written on every run is
assigned again on the next one and is not named; neither is a cache that
holds `nil`. The fix is usually to make the cached value a `const(…)`, which is
rebuilt when what it reads changes.

From Rust the report is `ReloadReport::statics` (counts, the rebuilt names,
the stale seeds, the stale caches) and `ReloadReport::static_lines()` gives
the lines above. From C it is under `statics` in `pb_vm_last_reload_json`
(`stale_seeds`, `stale_caches`). The report is absent when the
program does not run with values kept (the `baseline` and `explain`
policies, or a host with the per-term trace on, such as a Garden panel being
traced by the Petal IDE) or has not run yet.

`Env::set_static_follow(false)` (`pb_vm_set_static_follow`) makes every
reload rebuild every static value.

### Dragging a value

A host that sets a literal continuously (a slider drag, through
`Env::set_config_value`) rebuilds the static values built from it on each
tick. A value that is slow to build waits until the drag pauses; the dragged
value itself never waits. The report line is described in
[The reload report](#the-reload-report).

## Values that cannot be kept

A value that holds a function, a `var` cell or a host handle (a `query`
pending answer is one) is never kept, however it was built. The code that
builds it runs on every run, which is correct and slow, and the host is told
once per load (and once more after a reload):

```text
warning: TABLE (app.ptl:12) holds a host handle, so it is rebuilt on every run
warning: const TABLE (app.ptl:12) holds a host handle, which cannot be kept between runs, so it is rebuilt on every run
warning: a constant in lookup (app.ptl:30) holds a host handle, so it is rebuilt on every call
```

The second form is for a `const(…)`, whose author asked for a constant. The
third is for a value inside a function body.

In practice this means a host native that was declared constant and returns
a handle. A script cannot get there by itself: a value
that holds a function or reads a `var` is already dynamic, and a `const(…)` of
one is a compile error.

`petal run` and the SDL host print the warnings. An embedding host collects
them with `Env::take_static_warnings(stack)` after a run, or reads them from
`pb_vm_static_values_json` in C; the cache prints nothing by itself.
`Env::static_values(stack)` lists every slot and what it holds.

## Host natives: constant or not

A native function is dynamic unless its host registered it as a **constant
function**: the same arguments give the same result for as long as the
program lives, whatever the host is doing. Only then is a call of it with
static arguments static.

```rust
// A lookup into a table compiled into the host: constant.
env.register_native("tile_code", native_tile_code, NativeEffects::CONST);
// Pure for the memo, but the host's fonts decide the answer: not constant.
env.register_native("font", native_font, NativeEffects::PURE);
```

`CONST` is opt-in and separate from `PURE`. A native that answers from
anything the host loads, configures or simulates (fonts, themes, assets, a
seed, the clock, a handle) is not constant. A wrong `CONST` is a stale value
that stays until an edit reaches the declaration that holds it; no frame
recomputes it. `Env::clear_static_values(stack)`
(`pb_vm_clear_static_values`) drops everything a stack holds, for a host that
changed something such a native answers from. From C the flag is `PB_FX_CONST`.

**A `const(…)` built from host natives is checked by the host.** `petal lint`,
`petal lint` and the language server run without any host, so they do not
know which of its natives are constant. For a `const(…)` whose only obstacle is
such a native they report nothing, and `show static` says `declared const:
cannot be verified without its host's natives`. The host reports the error
when it loads the script, if the value is not constant there. A `const(…)` that
is dynamic for a reason no host could change (it reads `state`, say) is an
error everywhere.

A host should therefore print the compile's diagnostics after a load and
after a reload: `Env::error_diagnostics_text(pid)` in Rust (or
`diagnostics_text`, which includes the warnings), `pb_vm_diagnostics_text`
from C. The program still loads and runs, with that
binding built on every run as a `let` is.
