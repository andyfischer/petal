# Open work, ranked

Status: 2026-11-21, checked against `5b28d9f5`. Each item was reproduced with
a debug build of that commit or found in the source, unless it says it could
not be checked. This file indexes what is still open across `docs/tasks/`,
the design records in `docs/dev/` and `docs/proposals/`, and the example
debriefs. The detail lives in the linked files.

**Priority: documents that agents write.** Downstream design tools keep
their documents as Petal programs that agents write and that an editor edits
through [programs-as-documents](../features/programs-as-documents.md). Work
that makes agent-written Petal correct on the first try, makes source edits
reliable, or makes renders match the platform comes first. The parser issues
found that way (`let x =` then a line break, bare text in a `{…}` hole,
interpolation in a quoted attribute) were fixed on 2026-11-19. After that,
the ranking puts silent wrong results first, then hard failures and misleading
diagnostics, then downstream drift, then performance in the live-coding loop,
then language growth.

History: the 2026-10-08 list is at `git show b0dfccc7:docs/tasks/todo.md`.
Tests cite its numbering (items 5 and 9). The 2026-11-11 list is at
`git show 5b28d9f5:docs/tasks/todo.md`. Removed on 2026-11-21 as done: the
re-vendor wave (the downstream embedders and petal-lang.org are all past
`7bad7d64`), element-child edits from C (the JSON element form exists),
a downstream creative suite's text splicing (all four of its tools use
programs-as-documents),
the `dm-mode-integration-test` failures (35 of 35 pass), loading a stored
dual, and petal-lang.org's sub-pixel switch (done 2026-11-08).
`tasks/images-followup.md` was folded into this file and deleted. Dropped on
2026-11-21 by the owner: one large game's language-growth and GC items (old §10–11)
and the one-character intern cache.

## 0. For agent-written documents

- **`ln` is missing.** Agents write `ln(x)`; Petal has
  only `log`. Add `ln` as an alias, or have the unknown-function error
  suggest `log`.
- **Agent-guessed names get no hint.** `json_encode` / `to_json` say
  "unknown function" with no pointer to `json_stringify` and `import json`.
  A table of common names from other languages behind the unknown-function
  error would cover `ln` too.
- **AST offsets count characters, not bytes, and this is not documented.**
  `SourcePosition::offset` (`core/src/source_map.rs`) has no doc comment and
  there is no `byte_offset` or `span_to_byte_range(src, span)` helper. Any
  editor slicing the source after a `café` or `→` gets the wrong text;
  one downstream image editor converts with `char_indices`. Design copy is full of these.
- **Colour channels wrap instead of clamping.** `color_of` and the
  positional draw natives (`core-stdlib/ui/native/src/draw/command.rs:563-569`,
  `:675`, `:682`) convert with `as u8`, so 260 draws as 4 and −20 as 236.
  This is a silent render mismatch; the fix is one line plus a test.
- **Kerned measurement.** petal-sdl turns kerning off
  (`integrations/petal-desktop-sdl/src/font.rs:215`) because `FontSource`
  has no whole-run width hook, so text widths differ from what iOS and the
  web draw. This feeds render parity with native platforms.
  [dev/typography-plan.md](../dev/typography-plan.md).
- **`petal.toml` cannot require a minimum Petal version.** `[requires] petal
  = ">=0.2"` is read as a host interface named `petal`. A downstream
  tool would use it to catch a stale `petal` binary.

## 1. The install one-liner is still a 404

`https://petal-lang.org/install.sh` returned 404 on 2026-11-21 (as on
2026-10-23). It is the README's first command, so every new user hits it.
Fix the hosting, then test the one-liner on a clean machine
([dev/release-checklist.md](../dev/release-checklist.md) step 8).

## 2. Silent wrong results

- **`memo` initializers that are not pure.**
  [memo-purity-check.md](memo-purity-check.md). `memo(k) v = k * scale` hands
  the first caller's `scale` to every caller: `scaled(2, 10), scaled(2, 100)`
  prints `20 20`, and `petal lint` is clean (re-checked 2026-11-21). The plan
  (a seeded mode of the static classifier) is written; nothing is built.
- **Bare names from `import bloom` override `ui`'s with no warning.**
  `clicked`, `ease_out`, `ease_in_out`, `theme`, `theme_set`, `theme_reset`,
  `popover_open`, `popover_close` and `select` change meaning when a file
  adds `import bloom`. Rename bloom's, or warn when a second plain import
  changes what a bare name resolves to.
- **`int(NaN)` is `0`.** `int(sqrt(-1.0))` prints `0` natively; the website
  reported a wasm trap (item 6 there). Either way it should be a runtime
  error with a span.

## 3. `lint` and `show static` miss things they claim to see

- **`list + list` on a parameter passes `lint`.** `fn f(xs) xs + [1] end`
  lints clean and fails at run (re-checked 2026-11-21). `[1] + [2]` is
  caught, with "use ++". `prefer-compound-assign` was seen turning
  `segs + branch(1)` into `segs += …`; that rewrite was not re-tested.
- **`show static` reports `let`s read in an `if` expression as "not read".**
  `let c = if r > 0.5 then LIME else NAVY end` still marks `LIME` and `NAVY`
  unread (re-checked 2026-11-21). Check whether the classifier itself, and
  not only the report, misses these reads before trusting `const` folding
  near an `if`.

## 4. Differentiation rewrite: small leftovers

From [proposals/differentiation-rewrite.md](../proposals/differentiation-rewrite.md).
`autodiff`'s `_run` should use `speculate_value`
(`core/packages/autodiff/autodiff.ptl:29`). Phase 4 (computed layers) is
embedder work outside this repo.

## 5. Cut a release

Nothing has been released since `v0.1.0` (2026-10-24). Several removals are
gated on "one release after deprecation": lifecycle Phase 6 (the `const`
keyword; the `config let` half shipped on 2026-12-04;
[lifecycle-annotation-functions-refactor.md](lifecycle-annotation-functions-refactor.md)),
the `drag_solve_step` alias, `vary`'s ignored `sensitivity` key, and
eventually `ui`'s deprecated widgets. The API cleanups the owner deferred
(NaN in `==`, `value_to_json`'s `Result`, deprecated C ABI entries, the
twin draw natives, the `ui/widgets` removal, direct-manipulation and
`config` names in Rust and on the wire) are in
[api-cleanups.md](api-cleanups.md).

Removed ahead of a release, since every known consumer was migrated first:
absolute keyed state, `state(key) name = init` (deprecated 2026-10-22,
**removed 2026-11-13**). It is a parse error that names the replacements
(a keyed loop, a Map in a top-level `state var`, `memo(key)`, plain `state`),
and `petal migrate` still reads it (`state-key-deprecated`, now
`OldForm::Removed`). `memo(key)` and `for … key` are unchanged. Still to
remove from the same wave of syntax changes: the transitional `#hex` error
and `elsif` ([pythonic-syntax.md](pythonic-syntax.md), "Remaining", which
also holds the open questions on `end` after the migration and on symbol
literals).

## 6. Static-value cache: UI panels and recompile cost

Every planned stage has shipped ([proposals/static-values.md](../proposals/static-values.md),
[internals/static-values.md](../internals/static-values.md)). The work record
is `git show b0dfccc7:docs/tasks/static-value-optimization.md`.

- **Per-input-class slots** (reactive-rendering P2): values that depend only
  on the viewport or theme, kept until that input changes. This is where
  panels would gain: today the top-level cache saves them about 1%.
- **Recompiling pays for full classification:** 14 of 187 ms on the smaller of
  two downstream engine games, 47 of 488 ms on the large one. An incremental classifier was set aside (reasons in
  `core/src/static_classify/mod.rs`, "Why a recompile classifies from
  nothing"); reopen only with a new profile. A further 5 ms (smaller game) and
  13 ms (large game) of lowering overhead is uninvestigated.
- **Function-body constants** are not kept through a patched or recompiling
  reload, nor under observation, and have no per-value cut or
  `--static-audit` coverage. The large game rebuilds 4,381 after every edit.
- **Literal `Enum.variant.key` reads are not folded** (about 0.5–0.7% on
  the large game).
- **Debug views:** the `explain` per-term trace turns the cache off, and a
  recompile under observation re-runs every kept segment once.
- **Not checked under a downstream engine:** the stale-cache warning (follow-up 12).
- **Speculative, no profile asks for them:** keeping slow intermediates that
  feed several kept values; a frozen generation that can release objects;
  `state-as-constant` on tables built from host natives; proofs of the two
  equality arguments (a kept value leaving its function, in-place edits
  under observation).

## 6b. Event-based runtime: hosts that sleep

[event-based-runtime.md](event-based-runtime.md), "Status, 2026-12-03".
`time()` returns a clock value and petal-desktop-sdl sleeps between frames
([dev/clock-values.md](../dev/clock-values.md)). Open: an embedder's editor tools
opting in to their shell's sleep (step A); a lint for `x += dt()`
timers and stored `frame_count()`, and a settle cap (step B); sleeping in
Garden and web canvas (the C bridge exposes the gate since 2026-12-06:
`pb_vm_run_needed`); then the hover cutoff and hit-test
index (step C), declared animations (D) and push invalidation (F).

## 7. Declarative dragging

Shipped P0–P4 ([proposals/declarative-dragging.md](../proposals/declarative-dragging.md),
whose Implementation notes have the detail). Open, ranked:

1. **Drag-start cost grows with the square of the board:** 19 ms at 50
   kanban cards, 53 ms at 100, mostly `speculate` recording draws as `emits`
   that the engine throws away. A core option to drop emits, or spreading
   the drag start over several frames, would fix it.
2. **Memo does nothing inside `speculate`**, and a scope around a
   `speculate` call never replays, so a widget that calls `ui_measure`
   always re-runs.
3. **In-place edits of pre-existing containers copy** inside `speculate`, so
   appending to an old list in a loop there is quadratic.
4. **Runtime warnings** (`Env::take_runtime_warnings`) are printed only by
   `petal run`; petal-sdl, Garden and petal-ui-run do not read them.
5. **No nested-`speculate` lint**; nesting is a runtime error only.
6. **`vary`:** no goal but the element's centre, no step-size option, no
   drop-zone map in the debugger; `closest` over n `vary` options costs
   n×(k+1) renderings per frame.
7. **Overlapping draggables:** the first registered wins. **One drag at a
   time:** no multi-pointer.
8. **`DragExplain` drives headless runs only**; a running app needs a
   debug-protocol channel for drag state.
9. **A structural drop loses the moved element's trailing comment** (needs a
   `ShouldMove` goal).
10. **Keyboard moves during a kanban drag** change the board under the
    session; the drop commits a board from before the move.
11. **Not built:** a filter clause and destructuring generators for
    multi-generator `for`; the scheduler's interval-graph view;
    script-visible program generation (the session detects a reload with a
    `memo(0)` token).

## 8. Direct manipulation: what the shipped engine leaves open

[dev/direct-manipulation-plan.md](../dev/direct-manipulation-plan.md)
§8 and §9, and [dev/direct-manipulation-study.md](../dev/direct-manipulation-study.md)
§3:

- **Cost:** every speculative run deep-copies the heap. Per-run statics
  invalidation (§2.3.5a) was not built.
- **Missing:** multi-frame horizons, for goals that depend on a literal
  through accumulated state (§8 item 4; hopper debrief ideas 1 and 6).
- **Branches and steps:** a branch flip needs a re-measure, and flat step
  functions get nothing.
- **Code review's left-open list** (§9): an unrounded best-effort value, `1e3`
  respelled `2500.0`, the `ObsValue` depth cost, a cancelling float/int
  screening pair, and `rigid` at an unreached place.
- **Docs:** `features/time-travel.md` should say that spec mode contains
  escaping effects (§4.5). The v2 study report still describes the old
  `l10b-ui-panel` goals (re-run `full_study` with `DM_STUDY_WRITE`).

## 9. Draw coordinates and the web hosts

Sub-pixel drawing shipped as an opt-in on 2026-11-08 (petal-ui, petal-web,
petal-sdl). The `i32` draw format remains the default, so hosts that do not
opt in (Garden, a downstream game UI) still truncate. petal-lang.org uses the
sub-pixel drain. The site's other per-frame costs (canvas pool,
cached layers, blend modes) are in
[website-improvement-ideas.md](website-improvement-ideas.md).

Wasm size: [wasm-size-improvements.md](wasm-size-improvements.md). Item 3
(`fn_introspect` behind a feature) has no run-time cost and should land;
serving brotli gets the transfer under 1 MB.

## Smaller

- **Web hosts** (from the facetedllc.com report):
  - petal-web-canvas has no `pixelRatio` option or `dpr` native, so
    retina strokes blur;
  - neither host is an npm package with dist JS and `.d.ts`;
  - `panic = "abort"` is not set for the wasm build.
- **Repository layout**
  ([skills/project-organization.md](../skills/project-organization.md#current-misplacements-audit-of-2026-11-04-updated-2026-11-08)):
  - `glsl` is bundled though experimental; a downstream engine imports the
    bundled copy, so unbundling waits on its script host registering its own;
  - `petal-fps` and `petal-fantasy-nes` wait on a small in-repo example of
    petal-sdl's `Host` trait before they can leave;
  - `core/prelude/std.ptl` into `core/packages/std/` needs `std` registered
    as a package;
  - the `petal-sdl` crate and binary rename waits on downstream references.
- **Headless UI from the CLI:** `petal run` refuses `ui` scripts. Today the
  answer is `petal-sdl --headless --frames N`, or `petal-ui-run` from
  core-sdk. A one-command way to report draw counts and frame times is still
  missing.
- **bloom and `ui`:**
  - bloom's `probe` reads the mouse directly, so bloom controls are not
    `interact` targets: `click_target` and `--targets` cannot find them, they
    ignore `with_layer`, `ui_block` and `ui_modal`, and `bloom.dialog` does
    not set `pointer_captured()`. Building `probe` on `interact` (with an
    implicit `stable_id()` identity, which `state` in `map` callbacks now
    allows) fixes it; the dialog's content must draw on the dialog's layer;
  - style options the ports had to drop: `menu` / `context_menu` colours,
    `row_h`, `radius` and font; `slider` track and knob colours; `progress`
    track and radius; `spinner` width.
- **`state` in callbacks, second round:** `reduce`, `any`, `all`, `find` and
  `filter` (so `count`) still make `state` an error; `key:` on them and on
  `sort_by` (whose `key` parameter is taken) only if asked for;
  `PetalCxt::call_at` for natives that take a callback; whether the C bridge
  needs the `call_function_at` / `StatePart` host API.
- **Modules** (re-checked 2026-11-21):
  - a compile error inside an imported module has no source snippet and
    another format (`Error: badsyn.ptl: … [line 2, column 3]`);
  - `set tally.hits = 5` says `` `tally` is not defined `` rather than the
    read-only-`var` message;
  - `petal fmt` does not normalise `pub   import ./m`;
  - `migrate --only old-imports` logs `` `import level: *` -> `import level` `` for what it
    writes as `./level`;
  - a failed selective import lists methods among the exports
    (`exports: Circle, Circle.area, …`).
- **Text:** rich spans and flow layout, the rest of typography phase 2
  ([dev/typography-plan.md](../dev/typography-plan.md)). Kerning is in §0.
- **Stdlib:**
  - a builtin from the wall clock to a calendar date;
  - `split("", " ")` returns `[""]` (side-scroller debrief; still so).
- **`petal test`:** catching an expected runtime error, setup and teardown,
  and the call chain for an `expect` that fails inside a helper (a runtime
  error already shows one).
- **Examples:** in `examples/productivity/spreadsheet`, `digit_val` and
  `letter_val` scan with `slice`. A record lookup would cut the
  formula-commit frame, where `slice` is 71% of builtin calls.
- **Type declarations:** `run --json` has no `warnings[]` on success, and
  there is no `// @strict` pragma
  ([dev/type-declarations-plan.md](../dev/type-declarations-plan.md) §4).
- **Reactive rendering, the rest of P0 and P1:**
  - damage rects in petal-web-canvas (petal-sdl has them since 2026-11-20), and
    fed by segmented output rather than a diff of the draw commands;
  - LIS moves in petal-web-html;
  - loop-body and top-level memo scopes;
  - hot-reload invalidation by body hash
  ([dev/reactive-rendering-plan.md](../dev/reactive-rendering-plan.md)).
- **Async data:** move `host_data` onto the `query` package and petal-query
  (`core-stdlib/query`, `core-sdk/petal-query`).
- **Migrations:** `push`/`pop` (deprecated aliases of `append`/`drop_last`)
  have no migration; a rename rule would need name resolution to avoid a
  user's own `push`.
- **Tests and docs hygiene:**
  - `test/vitest/doc-snippets.test.ts` covers only `docs/`, with
    `check --lenient`; fences in `examples/**/README.md`, `garden/docs`,
    `core-stdlib` and `integrations` are untested;
  - `editor-support/tree-sitter-petal/grammar.js` comments still say
    `rust/src/…` (10 places);
  - source comments cite task files that were deleted or moved on
    2026-12-04 (`docs/tasks/static-value-optimization.md`, `ui-refactor.md`,
    `declarative-dragging.md`, `state-in-map.md`,
    `module-system-followup.md`, `differentiation-rewrite.md`); read them
    with `git show 257c1b55:<path>`.
- **Testbed:** 8 of the 50 target apps are unbuilt
  ([dev/testbed-challenge-plan.md](../dev/testbed-challenge-plan.md)).
- **Could not be checked here** (needs a downstream game UI, the large
  downstream game or a quiet machine):
  - the `test/ui-golden/index.json` hashes for apps the driver skips as
    unsupported, and the 63 apps whose goldens were already stale before D2;
  - the large game's recompile time (488 ms then about 800 ms);
  - the dated figures in `dev/performance.md`;
  - SDL sub-pixel in a live or HiDPI window.
