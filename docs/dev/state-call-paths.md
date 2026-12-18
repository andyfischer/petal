# Call-path keyed `state`

How `state` slots are identified at runtime, and the design decisions behind
it. The user-facing description is
[Inline state: the `state` keyword](../standard-docs/language-guide/inline-state.md); the runtime overview is
[Architecture.md](Architecture.md#keying).

## 1. The rule

A `state` declaration allocates a slot *per use*, the way a React component
instance gets its own hook slots. **Each call path gets its own slot**: a
helper with a `state` in it, called from three places, holds three
independent values. Code that wants one shared value declares a top-level
`state var` and reads/writes it with `get`/`set`.

## 2. Semantics

### 2.1 The call path

Every runtime frame chain from the program root down to a `state` declaration
defines a **path**: an ordered list of parts, one per dynamic step.

- **Call part** — pushed when a function/lambda/method is called; identifies
  the callsite (§3.1).
- **Index part** — pushed per loop iteration (`for`/range/`while`), at *every*
  level of the live frame stack, not just the declaring function's.
- **Key part** — a keyed loop (`for x in xs key k`) puts `Key(hash(k))` where
  its `Index` part would be, once the key is evaluated at the head of each
  iteration. Only that one part changes, so the key is relative: it names an
  item among the iterations of this loop at this call path (§2.2a).
- The declaration itself contributes its **declaration id** (§3.1).

A slot is `(decl_id, path)`. Two executions reach the same slot iff they
arrive at the same declaration through the same chain of callsites and loop
iterations:

- Multiple callsites → independent slots.
- Recursion → one slot per depth, like nested React components.
- A widget function called inside a `for` gets per-iteration slots
  automatically (React's positional list keying), so reordering the list
  moves the values — unless the loop has a `key`, which makes the slots follow
  the items (React's `key=`, but relative).
- Same-named `state` in two functions cannot collide: distinct decl ids by
  construction.

### 2.2 `state(key)` was absolute, and is removed

`state(expr) name` keyed the slot by `(decl_id, hash(key value))` and ignored
the call path. It was the escape hatch for "same entity ⇒ same slot, no matter
who asks" — React's `key=` prop, but absolute. That made a keyed slot a
global hidden inside a function: two calls of stateful code that passed the same
key interfered, which broke the rule that state is nested per path and that
stateful code is safe to duplicate. It was deprecated on 2026-10-22 (compile
warning `state-key-deprecated`) and removed on 2026-11-13: the parser rejects
it with an error that names the replacements, and `petal migrate`
still reads it (`core/src/migrate/state_key.rs`). Its
uses split three ways:

- **A pure cache** (`nes.ptl`'s `_font_rows`, one build per ink for every
  caller) is a [`memo(key)`](../standard-docs/language-guide/memo.md). Sharing a pure result is
  unobservable, so an absolute key is acceptable there. `petal migrate`
  makes this rewrite when the slot is never written and the initializer is
  plainly a pure function of the key (no calls).
- **Sharing on purpose** (`nes.ptl`'s `btn_repeat`, where two widgets asking
  about one button share one repeat phase) and **identity that outlives a
  position** (`garden/examples/panels/plant.ptl`'s lineage keying, where the
  same leaf is reached one recursion level deeper each growth step) become a
  top-level `state var` holding a `Map` keyed by that identity, written with
  `set m[k] = v`. The sharing is then visible at every `get` and `set`. A map
  entry is not swept like an untouched slot, so such code removes entries
  itself when their entity goes away.
- **Per-instance state** where position is a fine identity is plain `state`.

Values that must follow an item through a reorder use a keyed loop (§2.2a),
which is relative and so has none of these problems.

### 2.2a Keyed loops

`for x in xs key k do` (user docs: [Inline state: the `state` keyword, Keyed loops](../standard-docs/language-guide/inline-state.md#loops)).
The decisions:

- **Relative, not absolute.** The key replaces the loop's own path part and
  nothing else, so the prefix (the callsites above the loop) and the suffix
  (the calls below it) are as they would be. A function running a keyed loop,
  called from two places, holds two sets of slots.
- **Duplicates are an error.** Two iterations with an equal key in one run of
  the loop would silently share every slot below them. The cursor keeps the
  run's key hashes and the second one raises `Duplicate loop key …`. A loud
  error over React's warn-and-misbehave: a duplicate is always a bug in the
  data or the key expression.
- **Equality is the Map key hash** (`dict::key_hash`, `value::hash_value`,
  consistent with `==`), and the same values are refused: functions, cells,
  NaN.
- **`for` only.** A `while` has no item; it stays positional. A
  higher-order builtin has no keyed form: `state` in its callback is an error
  (§3.3), and the error points at `for`.
- **`path_pop` needs no change.** The key is one part where the index was one
  part, so the count of loop steps between a declaration and its access is
  the same.
- **Lifecycle needs no change.** A removed item is not reached, so its
  subtree of slots is swept (§3.3a). This is what replaces the hand-written
  pruning that Map-held per-row state needed.
- **Hot reload needs no change.** The key is a value, not a source position,
  so its slots survive edits the way positional slots do (§3.5).

### 2.3 Top-level `state` / `state var`

Module-scope declarations run on the root path (empty), so a top-level
declaration is exactly one slot.

### 2.4 The sharing idiom

Intentionally shared, cross-function state is a top-level cell:

```petal
state var theme = default_theme()   # top level: one cell, one path

fn ui_theme()      get theme end
fn theme_set(t)    set theme = t end
```

`get` is required for a bare cell read inside a function, which keeps the
sharing visible at the read site. `set` goes through the cell and emits no
`StateWrite`.

The same idiom covers the *cache* shape: `fn table() state var t = build() …
end` reads as a memo, but its initializer runs once per path, so a caller
inside a loop rebuilds it every iteration and never hits. Hoist it to a
top-level cell. (A cell whose builder reads a value the file computes at run
time cannot be hoisted above that value; the compiler reports "cannot be
hoisted: its body reads a value the file computes at run time".)

### 2.5 Host entry points

`Env::call_function` runs with no caller frame, so a host-invoked function
gets a root path of one call part derived from the function's qualified name
(`hash("host " ‖ name)`). Repeated host calls of one function share slots with
each other, matching embedder expectations for event handlers, but not with
in-program calls of the same function. For sharing, use a top-level
`state var`.

## 3. Design

### 3.1 Stable identity

The hot-reload contract is "the name hash survives the edit". Nothing
positional survives a reload: `TermId`/`BlockId`/`ClosureId` are dense indexes
rebuilt per compile, source spans shift on any edit above them, and CST nodes
have no persistent ids. So both identity components are derived from names
and structure. Both live in `core/src/compiler/state_ids.rs`.

**Declaration id** (`Compiler::state_key_for`; a `u64` in the `StateKey`
newtype):

- Top level: `hash(name)` for the entry file, `hash("module::name")` for
  modules.
- In a function: `hash(module ‖ enclosing-fn-name-chain ‖ var name ‖ shadow
  ordinal)`. The fn-name chain handles lexical nesting; lambdas contribute
  their binding name when bound (`let f = fn(x) -> …`) and a per-function
  lambda ordinal otherwise. The shadow ordinal disambiguates re-declarations
  of one name in one function.

**Callsite id** (`Compiler::call_site_for`): `hash(canonical callee text ‖
ordinal among identically-spelled callees within the enclosing function)`,
qualified by the same lexical prefix. "Canonical callee text" is the callee
expression with trivia stripped (`f`, `obj.method`, `m::f`). Stability:

- Edits anywhere else in the file: path unchanged.
- Renaming the callee, or adding/removing an *earlier* call to the same callee
  in the same function: that callsite's id changes and its subtree of state
  drops on reload. This is the same class of event as renaming a state
  variable, already the documented contract
  ([program-modification.md](../features/program-modification.md)).

A **dynamic callee** (`f(x)` where `f` is a parameter) is keyed by the *text*
`f`, so two different closures passed to one callsite share the callsite
part; their state diverges only below, via their own decl ids. Hashing
closure identity instead would be reload-unstable.

**State belongs to the call site, never to the closure** (decided
2026-11-20). A closure's `state` is keyed by the path of the code that runs
it (the call sites, loop iterations and element parts on the stack at the
call), not by the closure value or where it was created. One lambda run from
two places has two sets of slots, and a closure stored and run later (bloom's
`defer_paint`, a command registry) keeps its state where it is run. Two
different lambdas run from the same place (a `map` whose callback is chosen
at runtime) get separate slots too, because the slot key includes the
`state` declaration's own id. A closure is recreated each run, so state keyed
by closure identity would be lost or would leak.

### 3.2 Runtime key shape

```rust
enum PathPart { Call(u64), Index(usize), Key(u64), Memo(u64) }
struct RuntimeStateKey { base: StateKey /* decl id */, path: SmallVec<[PathPart; 4]> }
```

(`core/src/stack.rs`.) Top-level slots have an empty path. A keyed loop's
`Key` part sits mid-path, where the loop's `Index` would be (§2.2a). A
`memo(key)` entry is `{base, path: [Memo(h)]}`: absolute, the one slot that
ignores the call path ([Cached results: the `memo` keyword](../standard-docs/language-guide/memo.md)); until 2026-11-13 the
removed `state(key)` was the same shape with a `Key` part (§2.2).

Recursion makes paths grow with depth; `SmallVec<[_; 4]>` covers typical UI
trees without allocating. A rolling per-frame hash would bound the per-call
copy; it is designed but not built (§4).

### 3.3 VM

- `VmFrame` carries the **whole path**, not a parent pointer: `frame_from_pool`
  extends the caller's parts into the pooled vector, so a warm pool copies
  without allocating per call.
- Loop instructions push/bump/pop `Index` parts into the frame's path
  unconditionally. `LoopKey` (the head of a keyed loop's body) overwrites the
  innermost one with `Key(h)`; the next iteration's `*Next` overwrites it back
  with an `Index`, and `LoopPop` pops either. The guards that keep unbalanced
  IR from rewriting a `Call` part accept both loop shapes.
- `Vm::state_key` is: a memo's key ⇒ `[Memo(h)]`; else the frame's own path,
  minus `path_pop` innermost parts. There is no walk of the frame stack; the
  composition happened incrementally at push time.
- **Element parts on callback frames.** `map`, `forEach` and `sort_by`'s
  key function run their callback once per element, in element order, and
  push each call's frame with `Vm::call_closure_sync_at(func, args, site,
  &[part])`: after the frame's `Call(site)` (the builtin's call) it adds
  `Index(i)`, or `Key(h)` when `key:` is given, so the callback's path is
  `[…, Call(site), Index(i)]` and its `state` is kept per element exactly as
  in a `for` iteration. The callee's own loops push and pop above that part;
  `pop_loop_idx` only pops what a balanced `LoopPop` pushed, and the fast
  path's `set_loop_idx` only rewrites an active loop's part, so the element
  part stays for the whole call. A memo scope opened by a call from the
  callback builds its path from the callback frame's, so it sees the element
  part too, and so do native call keys (`call_key_here`).
  `key:` is resolved first, for every element, by `Vm::element_parts`
  (`vm/intrinsics.rs`): a string reads the field off each record or `Map`
  with no Petal call; a function is called under the callback record (so it
  may not declare `state`). Each key is hashed with `dict::key_hash`, as
  `Inst::LoopKey` hashes it, labelled in `Stack::loop_key_labels`, and
  checked for duplicates before any callback runs.
- **`state` in the other builtins' callbacks is an error.** A callback of
  `filter`, `reduce`, `sort` with a comparator, `any`, `all` or `find` runs
  with no path part per element, so its `state` would be one slot shared by
  every call: a hidden accumulator. `Vm::call_native_or_intrinsic` sets
  `Stack::callback` (a `BuiltinCallback`: the builtin's name, its call term
  and the live frame count) around each of these drivers (the ones
  `callback_intrinsic` in `vm/native.rs` lists as not per element), saving
  the outer value and restoring it on every return, an error included, so
  nesting needs no separate depth count. The per-element builtins leave the
  record **as they found it**: a `map` inside a `filter` predicate still
  errors, because the outer callback has no element part and the inner
  `map`'s slots would be shared across the outer calls. `StateInit`,
  `StateRead` and non-`memo` `StateWrite` (`vm/dispatch.rs`) fail while the
  record is set, through `Vm::state_in_callback` (`vm/intrinsics.rs`). That
  builds the error at the declaration, with a note at the builtin's call, or
  at the user's call into an implicitly imported prelude when the builtin is
  called from one (`count` → `filter`). `memo` is exempt (keyed by value),
  and so are top-level `state` reads and `set` on a top-level cell, which
  reach a callback as captures and cells, not as state instructions. The host
  path (`Env::call_function`) never sets the record (§2.5), and neither does
  a callback called by Petal code (petal-ui's `body()` closures): its call is
  a callsite like any other. Any new native that drives a Petal callback must
  be listed in `callback_intrinsic`. `petal lint` reports the provable cases
  at compile time (`compiler/callback_state.rs`, rule `state-in-callback`).
  Decision record: [proposals/state-in-callbacks.md](../proposals/state-in-callbacks.md).
  Since 2026-11-20 `map`, `forEach` and `sort_by`'s key push an element part
  (`Index(i)`, or `Key(h)` with `key:`) on the callback frame after its
  `Call(site)` (`Vm::call_closure_sync_at`), so their callbacks keep `state`
  per element and leave the callback record as it was; the other callbacks
  above keep the error.

### 3.3a Sweep and skipped sections

`Env::run` sweeps every slot the run did not touch
(`Stack::sweep_untouched_state`). Anything that makes a run *not execute* a
section whose results it still uses would therefore delete that section's
state. Memoized scopes ([memo-scopes.md](memo-scopes.md)) are the case: a
scope that replays last frame's output instead of running.

`Stack` provides the bracket that such a section uses:

- `begin_touch_capture` / `end_touch_capture` record the distinct
  `RuntimeStateKey`s touched in between. Captures nest, so an enclosing capture
  also sees its children's touches, and they must end in LIFO order within one
  run. `start_run_tracking` drops any capture left open.
- `retain_touches(&StateTouches)` re-marks those keys on a run that skips the
  section. It also feeds any open capture, so a parent that is executing records
  the state of a child it skipped.

Every state instruction goes through `Stack::touch_state`. It journals only
while a capture is open (an ordinary run pays nothing), and clones a key only
the first time the key is touched in a run.

What a caller must still get right:

- A retained set is what the section touched **the last time it executed**. It
  is correct only while the section's body is not running. It is refreshed
  whenever the section runs again under a capture.
- `memo(key)` entries are included like any other key, because the
  journal records whole keys rather than path prefixes.

### 3.4 Compiler / IR / bytecode

- `Term::call_site: Option<u64>` holds the callsite hash. It is a `Term` field
  because `Program.terms` is already the `TermId`-indexed table on the hot
  call path, and the field rides the IR serialization and `ir_equiv`
  comparison. `Compiler::emit_call_term` is the single construction site, so
  no call reaches the runtime without a path part.
- `Term::path_pop: u32` — the count of loop bodies between a `state`
  declaration and a later access to it, which the VM drops from the live
  path. Without it a top-level accumulator breaks: `state xs = []` with
  `xs = append(xs, i)` inside a `for` would write `{xs,[Index(i)]}` while the
  `StateInit` and every reader address `{xs,[]}`. It is always well-defined,
  because assigning to a captured binding is a compile error, so a
  declaration and its writes are always in one function.
- `state_inits` collisions are a compile error rather than a silent
  overwrite: decl ids are unique by construction, so a duplicate means one
  declaration would be silently unreachable.
- `ir_equiv` compares `call_site` and `path_pop`. Extracting a helper or
  moving a call is a *semantic* difference, and `ir-equal` reporting it is
  correct ([refactor-verification.md](refactor-verification.md)).
- **Hand-written IR degrades rather than fails.** A call term with no
  `call_site` contributes id 0, so every such call shares one part: one slot
  per declaration. See [ir-as-target.md](ir-as-target.md#state-keying).

### 3.5 Hot reload

`transfer_stack_state` (`core/src/transfer_state.rs`) matches on `base` only
and treats the rest of the key as opaque.

- Decl survives the edit ⇒ entries retained. Paths that no longer occur are
  swept by the untouched-key GC after the next full run.
- Call-structure edits (§3.1) silently orphan the old path and init a fresh
  slot. Same failure mode as a rename.

### 3.6 Host surfaces

- `get_state_json` renders top-level slots as bare (module-qualified) names.
  Pathed slots render through one renderer for every part shape: the parts
  root-to-leaf, `/`-separated, variable name last (`counter/count`,
  `[3]/row/hovered`, `[key=42]/row/hovered`, `k1234…/leaf`). A pathed name
  always contains a `/`, which no bare name can.
- A `Key` part renders the value it was hashed from (`[key="a"]`) when the
  stack has seen it: `LoopKey` records a display string per new hash in
  `Stack::loop_key_labels`. Display-only, like the `Call` labels; the table
  is pruned to live slots' hashes once it passes a few thousand entries. A
  stack loaded from `--state-storage` has no labels until the loop runs.
- `Call` parts render as the callee's spelling recovered from the term graph.
  These labels are display-only: the `#n` suffix is assigned per identical
  callee spelling in *term* order across the program, not per enclosing
  function as the compiler numbers ordinals. The slot is keyed by the hash,
  never by the string.
- `set_state_from_json` / `set_state_map_from_json` are top-level-only; pathed
  entries are not addressable.
- `Env::get_state`/`set_state` synthesize empty-path keys, which is correct
  for top-level state, which is all hosts touch.
- **Implicit keys.** A native call can read the path it is made on, with its
  own call site as a last `Call` part, hashed like a memo scope's id
  (`PetalCxt::call_key`, `pb_call_key`; `frame::call_key_of`). A host keys a
  declaration the script gave no id by it, which inherits everything above:
  stable across frames and reloads that keep the path, per iteration,
  following the item under a keyed loop. In a higher-order builtin's
  callback (§3.3) there is none. Design and measurements:
  [retained-scene-output.md](retained-scene-output.md#l8-implicit-keys-and-keyed-loops-as-built-b5).

### 3.7 Optimizer (escape.rs)

State-rooted copy elision applies only where the `StateInit`'s path is
statically empty (top-level state outside every loop), because that is the
only case where a base key names one runtime slot. A `StateWrite` nested
deeper in loops than its declaration is fine, since `path_pop` drops exactly
those `Index` parts, which keeps the top-level accumulator idiom eligible.

## 4. Measured cost

Release binaries, before vs after call-path keying on identical sources: deep
recursion (depth 300, 6M calls) 3.62 s → 5.06 s (1.40×, the O(depth) path
copy per call); `fib(27)` within noise; a 3M-iteration top-level state loop
~6%; a shallow call-heavy widget tree with no state ~5%. The rolling-hash
mitigation (§3.2) is not built.

## 5. Open

- **Structural path repair in `transfer_state`**: remapping old paths onto new
  ones when a single callsite ordinal shifted. Worth revisiting if the
  accepted loss (deleting the first of two `f()` calls hands the survivor the
  first one's state) causes pain in the Garden live-editing workflow.
- **Per-element keying for the remaining intrinsic callbacks** (§3.3):
  `map`, `forEach` and `sort_by`'s key have it; `reduce`, `any`, `all`,
  `find` and `filter` still make `state` an error
  ([proposals/state-in-callbacks.md](../proposals/state-in-callbacks.md);
  open in [tasks/todo.md](../tasks/todo.md)).
