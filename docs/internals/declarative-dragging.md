# Declarative dragging: how `ui/drag` is implemented

For people changing the engine. The user guide is
[core-stdlib/ui/docs/drag.md](../../core-stdlib/ui/docs/drag.md), the
primitive it runs on is
[`speculate`](../standard-docs/language-guide/speculate.md). These are the
decisions that are not visible from the code.

| Piece | Code |
|---|---|
| The engine, specs and candidate helpers | `core-stdlib/ui/src/drag.ptl` |
| `speculate` | `core/src/backend/bytecode/vm/speculate.rs` |
| The numeric half of `between` and `vary` | `core/src/builtins/drag_math.rs`, `core/src/dm/lever.rs` |
| `get_in` / `set_in` | `core/src/builtins/paths.rs` |
| A drop on a literal as a source edit | `core/src/drop_edit.rs` |
| Explaining a drag from outside | `core-sdk/petal-ui-headless/src/drag_trace.rs` |

## `speculate`

- **The overlay is an undo log**, not a side table. A write inside the call
  goes to the live slot or cell after its old contents are logged, and the log
  is played back on return (an error included). Containers the optimizer edits
  in place are protected by an allocation epoch on the heap: while a call
  runs, an in-place edit of an object older than the call copies it
  (`Heap::begin_speculation`).
- **Nothing is memoized inside a call.** Records are keyed by call path, and
  every path inside runs through the `speculate` call's own site, which no
  live record has, so a replay could never hit. A scope around the call is
  marked effectful, since the call's reads are not recorded.
- **`places`** is two core natives: `speculating()` and
  `speculate_place(key, value)`, which records `{key, value}` into the running
  call's `places` and is the identity outside one. Keys are checked like
  `for … key` keys. The drag library's `place` is built on them.
- **`emits`** is `[{channel, value, at}]`, in emit order per channel and
  channels in name order (the buffers are per channel, so there is no
  cross-channel order); `at` is `{file, line, column}` of the first
  non-prelude frame that emitted.
- **Escaping natives and handle methods are not called**: they answer nil and
  warn. The warning is collected on every run (`Env::take_runtime_warnings`,
  printed by `petal run`). Resources a call starts loading and `expect`
  results are kept, not undone. `state` is allowed inside a `speculate` made
  from a higher-order builtin's callback.
- **Nesting is a runtime error.** `ui_measure` inside a script's own
  `speculate` call uses its muted-span path instead of a nested call.

## The engine and its specs

- `fixed_state` has the long name because the core builtin
  `fixed(value, places?)` formats numbers: a plain `import ui/drag` exporting
  `fixed` would take over every one-argument `fixed(x)` in the importing file
  without a warning (bundled packages do not raise the builtin-shadowing
  warning).
- A spec record's tag field is `d2` (`{d2: "closest", options, stickiness}`),
  so a model state that happens to have a `tag` field is never mistaken for a
  spec. Anywhere a spec is expected a bare state means `fixed_state(state)`,
  which is what lets `closest(moves(...))` take states directly.
- `on_drop(spec, f)` is applied when the spec is built, to every leaf's
  `drop`, so the stored spec holds no closure (hot reload drops closures in
  `state`). `between` and `vary` know their drop state only per frame, so
  theirs is kept as `{d2: "on_drop", inner, f}` and applied at the drop.
- `switch_to(state, key, spec_fn?)` calls `spec_fn` when the spec is built.
  Without it, the follow spec is read from the `draggable(key, …)` the view
  registers when `state` is speculated. `snap_radius`'s `chain` uses the same
  route, so both need `draggable` inside the view. The switch happens on the
  first frame the option is chosen.
- `snap_radius` is visual: within `px` the element stops floating and is drawn
  in its slot; further away the inner behaviour is unchanged (it does not drop
  onto nothing). "Nothing" outside a region is expressed with `when_far` and
  `drop_target`.
- The press is detected by the live `draggable` (an `interact` on
  `"drag:<key>"`), which calls `spec_fn()` there and leaves
  `{key, x, y, spec}` for `drag_session` on the next frame. The session that
  claims it is the one whose `view(model)` places the key. The speculative
  target table is built when the pointer passes the slop. `draggable` returns
  the `interact` record.
- A view that returns a list of `{key, …}` nodes instead of calling `place` is
  searched by `key`. Ambiguity is a printed warning, once per message.
- **Reloads.** There is no script-visible program generation, so the session
  reads a `memo(0)` token at the press and every frame. A reload that changes
  the program drops memo entries, the token is made again, and the stored
  states are speculated again. A memo eviction gives a harmless extra round.
- A release with no target reports `cancelled` with `reason: "no target"`. The
  session also returns `target` (the chosen leaf's id), `gap` and `reason`.
  One drag at a time. A release and a new press in the same frame ends the
  pending press or drag.

## Views that draw

- `ui/drag` speculates with the core `speculate` call: `place` records through
  `speculate_place` when `speculating()`, and the draggables a run registers
  are read inside the call and returned as its value, since the call puts the
  cell back. So a view may draw imperatively and write widget state.
- The floating element is put on top by a three-argument
  `place(key, value, body)`, which runs `body(v)` in a `ui_overlay` on
  `UI_LAYER_DRAG` (900) while the key is dragged or settling, so a card
  dragged out of a clipped, scrolled well is not clipped to it. A two-argument
  `place` returns a value and cannot move the caller's later draw calls to
  another layer.
- `place` does not run `body` while speculating: speculation needs only
  positions. A second `place` of the value the same run already displayed for
  a key returns it unchanged, so the `place(k, place(k, r), body)` pair eases
  once.
- Inside `place_origin(origin, body)`, `place` eases relative to `origin`, so
  a container's scroll moves its elements at once while reorders still
  animate. `drag_key()` is the dragged key or nil, for styling the lifted card
  and the target lane.
- `moves_nested` reads `id`/`key` from any non-primitive (`_key_of`), so its
  items may be class instances.

## `between` and `vary`

- `vary` measures sensitivities by forward differences: one rendering per
  lever per frame, since the base point is known from the last frame's step.
  A difference column that is exactly zero is retried at ×10 up to ×1000 the
  step, so a view that snaps still moves.
- The solver is shared with direct manipulation through the `Lever` trait
  (`core/src/dm/lever.rs`): a lever's value, int-ness, `Bound` and override.
  `SolveCtx` and `jacobian` are generic over `TermLever`, with
  `LiteralLever = Param` as the default. `PathLever` implements `Lever` only,
  because its runs happen in Petal (a native cannot call a Petal closure): the
  Rust side is `lever_step` (`goal_step` + `Bound::project`) behind the native
  `drag_solve_step`, and the per-frame loop (sensitivities, the step, the
  backtrack, the constraint) is in `ui/drag`.
- Per frame, `vary` takes one Gauss-Newton step (2 goal rows, the element's
  centre; tolerance 0.5 px; lever cost `1 / max(|v|, 1)`), keeps it if the
  centre gets closer, else halves it, with at most 3 renderings for the step.
  A state the `constraint` refuses is halved again without a rendering (up to
  12 times), so a drag reaches the constraint's edge. A frame where the
  element is already within 0.5 px renders nothing. When a step was taken and
  the element is not there yet, the engine reads `dt()` so the frame gate
  keeps running frames after the pointer stops.
- `vary`'s `paths` is one path or a list of paths: a list whose items are all
  lists is several paths, anything else one (`"v"`, `["v"]`,
  `["meetings", 2, "start"]`). Two levers are `[["x"], ["y"]]`. `bounds` is
  `[lo, hi]` for one path or one entry per path. The solved numbers are
  floats.
- **The session's `state` holds only data**, because a reload drops a state
  slot that holds a function, and the whole session with it. The functions a
  running drag needs (`on_drop` around `between`/`vary`, and `vary`'s
  `constraint`) are moved at the press into `state var _fns` and replaced in
  the spec by `{d2fn: i}`; after a reload they are read again from the view's
  `draggable` in the base state. `vary` keeps its solved numbers across a
  reload and renders again where they put the element with the new view. The
  `on_drop` wrapper's `f` maps a leaf (its own `drop` transform), not a state.
- `between` takes states (or `fixed_state`); another spec inside it is an
  error naming the kind. The blend covers every key that every *active* option
  (weight > 1e-6) placed: numbers, lists and records/rects field by field,
  colours (records of only r/g/b/a) rounded to int channels, anything else the
  heaviest option's. Blended keys, and under `vary` every key, are drawn with
  no easing, so they track the pointer; after the drop they ease into the drop
  state. The preview and the drop are the heaviest option. Three or more
  collinear options have no triangles; they blend between neighbours along the
  line. Triangulation (Bowyer-Watson) and weights (clamped to the hull) are
  the natives `drag_triangulate` / `drag_weights`; `between` costs no
  speculation per frame.

## Nested values and multi-generator `for`

These are core-language features that building candidate states leans on.

- **`get_in(value, path)` and `set_in(value, path, v)`.** A step is a field
  name, a list index (negative counts from the end) or a `Map` key, and each
  step goes through the same `ops::get_index`/`ops::set_index` as `x[k]` and
  `x[k] = v`. The last step may add a field or a map key; every earlier step
  must exist. An empty path returns `value` from `get_in` and `v` from
  `set_in`. Errors name the step by position and as the path so far:
  `set_in(): path step 2 of 3 (.meetings[5]): Index 5 out of bounds (len 3)`.
  Both are `CONST`/`PURE`, not `FRESH`: they share every subtree off the path.
- **`for a in xs, b in ys do … end`** takes any number of generators, a line
  break allowed after each comma. Each may carry its own `key`, evaluated
  where the nested loop would evaluate it, so it can name the earlier
  generators but not the later ones.
  - It is exactly the nested loops: both front ends call one desugaring,
    `ast::desugar_multi_for`. In value position the result is one flat list in
    cartesian order, first generator outermost. `state` in the body gets one
    call-path `Index` (or `Key`) part per generator.
  - Flattening is a `flatten` flag on `ExprKind::For`/`StmtKind::For`, set on
    every loop except the innermost. In value position the compiler wraps the
    loop in a `BuiltinCall` of the host `flat`, so a program's own `flat`
    cannot take its place. `flat` spreads one level, so a body value that is
    itself a list stays one element. A statement-form loop flattens only in
    tail position (the only time it collects).
  - `break` directly in the body is a parse error, because in the nested loops
    it would end only the innermost generator. `continue` skips the current
    combination.
  - In the CST the first generator's tokens stay direct children of
    `ForStmt`/`ForExpr`, and each later one is a `ForGenerator` node.
  - There is no filter clause (write `continue`) and no destructuring
    generator.

## Debugging and source edits

- **The debugger** is toggled through the petal-ui input native
  `ui_debug(name) -> bool` (binding `ui_debug_flags`, `InputState::set_debug` /
  `toggle_debug`): petal-sdl flips `"drag"` on F8, Garden on Cmd/Ctrl+Shift+G
  or `:DragDebug`, `petal-ui-run` with `--ui-debug drag`. While it is on,
  `drag_session` draws `drag_debug(d)` itself, so an app needs no code. The
  drop-zone map is memoized per drag (key: dragged key, base model, home,
  grab, reload token, grid step, screen size) and skipped for a spec
  containing `vary`.
- **`drag_explain()`** returns the debugger's data: the target table with each
  target's distance, the chosen leaf, the branch (kinds down to it, e.g.
  `["floating", "closest", "fixed #3"]`) and `speculations`, the number of
  renderings the frame made. It reads a per-run cell `drag_session` fills.
- **Hosts read the engine from outside without a hook.**
  `petal_ui_headless::drag_trace` explains a drag from the state dump (the
  session state holds the resolved spec, home, grab and choice as values) and
  recomputes distances and the branch in Rust. A drop is announced on the
  output channel `drag_drops` (`DRAG_DROPS_CHANNEL`), as `{key, model, drop}`;
  it is not part of the trace or the goldens. The flags are in
  [headless-ui-run.md](../dev/headless-ui-run.md#tracing-a-drag).
- **Scenario sugar** resolves `target` / `to` as a target id, then
  `"drag:<name>"` (what `draggable` registers), then a key in the engine's
  `_anim` map (where `place` last drew it). Both ends are fixed on the press
  frame so the path does not chase the preview's reflow.
- **`DragExplain`** drives a *headless* run only (code or path plus a `drag` or
  a scenario): neither petal-sdl's protocol nor Garden's debug server has a
  channel for the drag state. The engine lives in `tools/petal-mcp-drag.ts`.
- **A drop as a source edit** is `petal::drop_edit`: `diff_goals` matches list
  elements by identity (`id`, then `key`, then the value) with an LCS, so a
  move is one `should_remove` + one `should_insert`; records diff by field;
  other changes are `should_set_path` (`should_set_value` at the root).
  `propose_drop` targets the single top-level `let` whose literal equals the
  model (colour literals equal their `{r, g, b}` record); `state` initializers
  and ambiguous models are refused. Comments and layout outside the moved
  element survive; the moved element is rendered again from its value, so a
  comment trailing it on its line is lost.
- **Garden**: in drag mode a press on a `drag:` target goes to the sketch for
  the gesture (its pointer is not suspended), and on release the last
  announced drop is proposed through `propose_model_drop` as one
  `SourceRewrite` (the minimal changed span) into the paired editor's buffer.
  Outside drag mode a drop on a literal changes nothing (the app cannot commit
  a `let`), so the element settles home.
