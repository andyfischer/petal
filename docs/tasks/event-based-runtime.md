# Event-based runtime: tasks

Status, 2026-12-03 (later the same day): **the clock half is implemented on
`main`, by a different design than this plan proposed.** See
[Status](#status-2026-12-03) just below, which overrides the steps where they
disagree, and [clock-values.md](../dev/clock-values.md) for the design. The
rest of this file is the original hand-off: what was found, what was decided, and the work in order, with
enough detail to start each step without redoing the research. The full
evidence (tables, method, pitfalls) is in
[event-runtime-research.md](../dev/event-runtime-research.md). Read its
"Short answer" and "Measurements" first.

- [The goal](#the-goal)
- [Conclusions](#conclusions)
- [What is already done](#what-is-already-done)
- [Rules for all of this work](#rules-for-all-of-this-work)
- [Step A: creative-editor sleeps](#step-a-creative-editor-sleeps)
- [Step B: clock questions upstream](#step-b-clock-questions-upstream)
- [Step C: hover cutoff and a hit-test index](#step-c-hover-cutoff-and-a-hit-test-index)
- [Step D: declared animations](#step-d-declared-animations)
- [Step E: deadline inference](#step-e-deadline-inference)
- [Step F: push invalidation](#step-f-push-invalidation)
- [Smaller follow-ups](#smaller-follow-ups)
- [Tools](#tools)

## Status, 2026-12-04

**The design changed: `time()` returns a clock value.** Steps B and E
proposed new functions for clock questions (`before`, `phase`, `progress`),
a lint to push code toward them, and later a compiler pass to infer
deadlines. Instead the runtime now tracks the clock through ordinary
arithmetic: `time()` is a float with a rate, comparisons and roundings of it
register their own deadlines, and anything else reads the clock as before.
Existing code (`time() - shown < 2.0`, `int(time() * 2) % 2`) gets deadlines
with no rewrite, so the lint and the migration are mostly unnecessary, and
Step E is done dynamically and exactly rather than by static inference.
`before`/`after`/`phase`/`progress` remain as one-line Petal functions.

| Step | State |
|---|---|
| A: creative-editor sleeps | **Done for Spot** (2026-12-04). `Tool::activity`; with `Idle` the window skips run, paint and present and waits in SDL until an event or the next deadline. Spot answers it from `gui/app/src/wake.rs`: every effect native reports a change (and tells the UI's gate the run has not settled), worker threads count as work in flight, the per-frame housekeeping is compared by a stamp of the studio's state, a control-port request wakes the window, and the frame-counted polls go by the clock. Its two `.ptl` idioms are clock questions now. The shell keeps an account of why each frame ran (`CREATIVE_EDITOR_WAKE_LOG`, the debug port's `wake`) and an idle window runs once a second as a heartbeat, reporting any change nothing announced. `CREATIVE_EDITOR_EVERY_FRAME=1` to compare. **Open:** damage painting on by default (item 5); the other tools (they run every frame until they implement `activity`). |
| B: clock questions | **Done differently** (clock values). `after` added. bloom migrated: capture claim, menu open mark, spinner glyph, `age()` (now a clock value, so the caret blink is a question), tooltip dwell, toasts, and `ease_to`/`spring`/`enter`/`impulse` read no `dt()` once landed. Converted apps: file-browser, settings, command-palette, restaurant-pos. The "won't settle" diagnostic is `Env::unsettled_report` / `--gate-stats`. `petal lint` reports a `state` that sums `dt()` (`dt-timer`). **Open:** a lint for a stored `frame_count()`; a settle *cap*; the simulation apps (chat, node-editor, music-sequencer, stock-trading) still tick by design while their transport runs. |
| C: hover cutoff | Open. The same shape applies: a pointer question (`hovered(r)`) with a validity region instead of a deadline. |
| D: declared animations | Open, and less urgent: a `clamp`ed progress is already a clock value that stops costing runs when it saturates. |
| E: deadline inference | **Done**, dynamically (clock values). |
| F: push invalidation | Open. |
| Hosts that sleep | `petal-desktop-sdl` sleeps (`petal_ui::wake::next_wake`, `PETAL_EVERY_FRAME=1` to compare): idle `notes` used 0.10 s of CPU in 5 s against 1.48 s polling (debug build, macOS). Garden, web canvas and the C bridge still gate per frame. |

## The goal

Petal runs scripts in a game-style loop: every frame, about 60 a second. For
Spot (the design tool) that wastes a CPU core redrawing a screen that has not
changed. The goal is an event-driven mode:
- Render once.
- On an event (a click, a key, a host data change, a deadline), re-run only
  what the event affects, until the state settles.
- Then sleep.

Self-driven animation may be limited.

## Conclusions

1. **It does not need a second runtime.** The loop runtime is the event
   runtime plus a clock that fires every 16 ms. The frame gate
   (`core/src/run_deps.rs`, `Env::run_needed`) already knows, exactly,
   whether a run would reproduce the last one. An event-driven mode needs
   three things:
   - a host loop that sleeps and asks the gate;
   - clock reads that say when their answer expires;
   - later, cheaper re-runs.

   Keep one semantics. The test for every new policy: at each instant it
   produces what `baseline` (run every frame) produces at that frame.
2. **Spot's idle CPU is mostly the host, not the language.**
   - Spot's design document is already event-driven (`Live::step`).
   - The editor UI shell (petal-creative's `creative-editor`) runs the
     script, paints and presents on every vsync, and never asks the gate.
   - An idle frame costs about 2.5 ms of UI, 2.1 ms of paint and 3.7 ms of
     present, which is about half a core at 60 Hz.
3. **The clock was the one thing the gate could not express.** 13 of 46
   example apps run every frame while drawing identical pixels, because they
   read `time()`, `frame_count()` or accumulate `dt()`, only to compare once
   ("is the toast still up?"). Clock *questions* with deadlines fix this:
   - The prototype primitives are `before`, `phase`, `progress` and a run
     mark.
   - `notes` dropped from 900 runs to 22, with exact output.
4. **Static analysis by event class is weak; dynamic dependencies are
   strong.**
   - Statically, a pointer event can reach a median 41% of top-level code.
   - In actual traces, a click changes a median 1.5–6.5% of a run's
     evaluations, and a hover under 1%.
   - Each state slot a click writes has exactly one reading term, known
     statically, because effects return no values. This is the dataflow
     property of the language.
   - The memo already gets much of this at scope granularity (78% hits over
     the same clicks).
5. **Waking less matters more than re-running less.** Pointer moves are the
   biggest remaining cost: 61–87% of move runs change nothing at all.
6. **The main risk is a frozen UI.** In loop mode a missed dependency is one
   stale frame. In event mode the screen never updates. Every host read
   (Spot's document version, finished tile renders, agent messages, file
   watches) needs a revision.

## What is already done

On branch `claude/vibrant-lamport-us1us5` (5 commits over `main`):

| Commit | What |
|---|---|
| `c79b17c` feat(ui) | Clock questions that tell the frame gate when they expire (details below) |
| `4000eb5` docs | `docs/dev/event-runtime-research.md`, linked from `docs/README.md`, `reactive-rendering-plan.md`, `frame-gate.md`; CHANGELOG entry |
| `0f9d084` | `garden/garden-panel-run/examples/reaction_map.rs`: the static reaction map tool |
| `192e777` | `garden/garden-panel-run/examples/event_slice.rs`: the per-click ideal slice tool |
| `d1ff74d` docs | Measurement 5 (the ideal slice) in the research doc |

The prototype in `c79b17c`:
- `RunDeps::note_deadline` / `next_deadline` and `RunReason::Deadline` in
  `core/src/run_deps.rs`; the deadline check runs in `run_needed`, after
  `RngConsumed`.
- `PetalCxt::binding_untracked` and `PetalCxt::note_deadline` in
  `core/src/native_fn.rs`.
- `Env::next_deadline(stack)` in `core/src/env/run.rs`.
- The natives `before(t)`, `phase(p)` and `progress(start, d)`, plus the
  private `_ui_run_mark()` / `_ui_same_run(m)`, in
  `core-stdlib/ui/native/src/input.rs` and `core-stdlib/ui/src/input.ptl` /
  `_native.ptl`.
- petal-ui's `focus_owner` / `focus_request`, `drag_update` and the
  deprecated modal use the run mark instead of `frame_count()`.
- Five tests in `test/ui-corpus/tests/gating.rs`: a toast wakes twice, a
  blink once per step, a fade only while it runs, deadline-gated frames
  equal every-frame frames, and focus/drop marks do not read the frame
  count.

The gating, memo, effect_audit, static_classify, static_audit, static_cache
and petal-ui suites passed at `c79b17c`.

Not done: no app was converted in the repo (the `notes` and `restaurant-pos`
conversions were scratch copies), and no host sleeps yet.

## Rules for all of this work

- **`baseline` is the oracle.** Any change to when the script runs must keep
  the differential green: gated output equals every-frame output, draw
  commands and state, per frame. The existing tests are
  `gated_frames_reproduce_ungated_frames_across_the_corpus` and
  `deadline_gated_frames_reproduce_every_frame_runs` in `gating.rs`. Add
  converted apps to them.
- **A native that reads anything outside the binding table must declare
  it**, through `note_host_read`, `note_host_data_changed`, a class revision
  or a deadline. Otherwise event mode freezes.
- **Raw `time()`, `dt()` and `frame_count()` keep working.** They cost a run
  per frame, which is the honest price of unbounded animation. Do not ban
  them; lint and offer rewrites.
- Follow `AGENTS.md`: commit after each chunk, stage specific files, use
  conventional commits, and keep `docs/` current (the research doc's tables,
  `frame-gate.md`, `CHANGELOG.md`).

## Step A: creative-editor sleeps

**Cost ~1 week. Gives:** Spot's idle CPU drops from about half a core to near
zero. This is the biggest user-visible win and does not depend on C–F.

The repo is `petal-creative` (`crates/creative-editor`). Spot uses it through
`spot/gui/app/Cargo.toml`, a path dependency to the developer's checkout.

Where:
- The main loop is `crates/creative-editor/src/lib.rs`, `run` (~line 172,
  loop at ~255). It drains `shell::next_event()` without blocking, then calls
  `Editor::frame()` unconditionally. The window uses `present_vsync()`.
- `Editor::frame` is in `crates/creative-editor/src/editor/mod.rs`, which
  also prints the `[profile]` line under `SPOT_PROFILE=1`.
- Damage painting is in `src/retained_frame.rs`, behind `PETAL_RETAINED`.
- The SDL host in `petal/integrations/petal-desktop-sdl/src/game_loop.rs` is
  a reference for event pumping; it does not sleep either.

Work:
1. **Ask the gate.** Before running the UI script, check
   `env.run_needed(stack)`. If it says no, skip the run *and* the paint
   *and* the present.
2. **Sleep.** When nothing is needed, block on the next SDL event with a
   timeout:
   - Use `SDL_WaitEventTimeout`, with a timeout of
     `env.next_deadline(stack) - now`, or forever if there is no deadline.
   - Keep the live-resize path (`ResizeWatch`) working. It paints from inside
     SDL's event pump.
3. **One instant per event batch.** Bind the inputs, then run while
   `run_needed` and `runs < cap`, then paint and present.
   - Coalesce events that arrive faster than the display refresh into one
     instant.
   - Present on vsync.
4. **Host revisions.** Every piece of tool state the UI reads must bump a
   revision that is turned into `note_host_data_changed` (or a class
   revision): the document version, tile renders finished on worker threads,
   compile results, agent messages, file watches, and anything
   `Tool::before_frame` returns. Audit `Tool` (`lib.rs`, ~line 83) and Spot's
   implementation for every read.
   - A missed one shows up as a UI that does not update until the mouse
     moves.
5. **Damage painting on by default.** The retained-mode study found
   `PETAL_RETAINED=paint` exact, so turn it on and keep the env var as an off
   switch.
6. **Skip the hover pass** when the pointer has not moved
   (`core.hover_passes`).
7. **Wake on clock questions only.** Before this pays off in Spot, convert
   Spot's two clock idioms (step B, item 5). Otherwise a caret blink keeps
   the editor at 60 fps whenever a text field is focused.

Done when:
- With `SPOT_PROFILE=1` on an idle document, the profile shows no frames
  after the first.
- A focused text field wakes about twice a second.
- Every interaction in Spot's own test plan (`spot/gui/TESTING.md`) still
  updates the screen.
- Add a debug env var (for example `CREATIVE_EDITOR_EVERY_FRAME=1`) that
  forces the old behaviour, for A/B comparisons.

Risks:
- **Frozen UI from an undeclared host read.** Mitigate with the shadow
  check: in debug builds, run a skipped frame occasionally and compare its
  draw commands. See [Smaller follow-ups](#smaller-follow-ups).
- **macOS live resize and the main loop.** Test on the Mac, since this
  container cannot run SDL with a display.

## Step B: clock questions upstream

**Cost 1–2 weeks. Gives:** the 13 wasteful apps go idle; Spot's text editing
and play mode stop ticking; the loop runtime benefits too.

Work, in this order:
1. **Review and land the prototype** (`c79b17c`). Check the API names
   (`before`, `phase`, `progress`) against the docs style, and regenerate
   `core-stdlib/ui/docs/reference.md` with
   `PATH=cli/target/release:$PATH npm run reference`.
2. **Add `after(t)`**: `time() > t`, strict, with a deadline at `t`.
   - The `notes` conversion moved seven boundary frames out of 900, because
     `now - last_edit > 3.0` is strict and `!before(...)` is not, and because
     `now - flash < 2.2` rounds differently from `now < flash + 2.2`.
   - `after` removes the strictness difference. Document the
     floating-point one.
3. **Migrate the standard library's frame-count idioms to the run mark:**
   - `core-stdlib/bloom/src/interact.ptl:66,71,86` (`_owner_frame`, the same
     pattern petal-ui's focus code had)
   - `core-stdlib/bloom/src/menu.ptl:51,236` (`_open_frame`)
   - the spinners: `core-stdlib/bloom/src/display.ptl:284` and
     `core-stdlib/ui/src/widgets.ptl:845` (`(frame_count() / 6) % 4` becomes
     `phase(0.1) % 4`, with the same cadence at 60 Hz)
   - `core-stdlib/bloom/src/motion.ptl`, which integrates `dt()`: check that
     every motion helper stops reading `dt()` once it has landed, as
     `approach()` does
   - the caret blink in `core-stdlib/bloom/src/fields.ptl` (`dt`-driven):
     use `phase`
4. **A `petal lint` rule** in `core/src/lint/` (see `never_replays.rs` for a
   similar run-cost lint). It should flag a clock read that flows only into
   a comparison or `floor`/`int`/`%`, and suggest the rewrite:

   | Loop idiom | Rewrite |
   |---|---|
   | `now - t < d` | `before(t + d)` |
   | `now - t > d` | `after(t + d)` |
   | `int(time())`, `floor(time() / p)` | `phase(p)` |
   | `x += dt()` used only in a threshold | store the start time, then `before` / `after` |
   | `frame_count()` stored as "this frame" | the run mark |

   A migration in `petal migrate-old-code` is the wrong place, since these
   are not deprecated forms. Make it a lint with an auto-fix where the
   rewrite is exact.
5. **Convert the apps:**
   - the 13 idle-wasteful examples (listed by the idle sweep in
     measurement 1; rerun it to get the list)
   - Spot's two cases: `spot/gui/app/packages/studio/canvas.ptl`, the
     play-mode miss flash `frame_count() - play_miss`, which becomes the run
     mark or `before`
   - `spot/gui/app/packages/studio/canvas_text.ptl`, the caret blink
     integrated from `dt()`, which becomes `phase`

   Add each converted app to the differential test.
6. **A settle cap with a diagnostic.** An instant that keeps changing state
   (`RunReason::StateUnsettled` for N runs) should stop at a cap and report
   which slot keeps changing and on which line. Use the gate's run reasons
   plus a state diff. This catches easing that never lands exactly.

Done when:
- The idle sweep (measurement 1) shows only real animators running every
  frame.
- The lint fires on the remaining idioms in the corpus.
- The differential passes for every converted app.

## Step C: hover cutoff and a hit-test index

**Cost 3–6 weeks. Gives:** 60–90% fewer runs during pointer motion, which is
the largest remaining cost once A and B are done.

This is already planned in
[reactive-rendering-plan.md](../dev/reactive-rendering-plan.md): the open
"probe early cutoff at the frame level", then P3's hit-test index.

What the research adds:
- **The keys are known ahead of time.** A "site" here is a call that tests
  input, keyed by its arguments that are not themselves input. Over the
  corpus, the sites are:
  - 762 keyed only by constants (`mouse_pressed(0)`), one listener per input
    class
  - 160 keyed statically (fixed layout rects)
  - 42 keyed by state (list rows)
  - 14 keyed by other input, or unknown

  So an index of "which rects does a run test the pointer against" can be
  built from the previous run's probe records without guessing.
- **The blind spot is hit tests written as raw comparisons**
  (`if mx < feed_x + 48` in todo). No call-level index sees them. Pair the
  index with a lint that suggests `hovered(r)` / `point_in(...)`, or widget
  ids, and with input dispatch (`docs/proposals/input-dispatch.md`).
- A pointer move that crosses no recorded edge should cost a lookup, not a
  run.

Done when the `moves` sessions from measurement 2 run close to the `clicks`
sessions: todo at about 15 runs, not 129.

## Step D: declared animations

**Cost ~4 weeks, research. Gives:** smooth transitions at no script cost,
and animations in Spot's exported spec.

A value from `progress()` (or, after E, any affine clock value) that flows
into a draw command is emitted as an animated command. For example: "this
rect's `y` goes from 800 to 300 over 0.3 s, ease-out". The host interpolates
it without running the script, as Core Animation and CSS transitions do.

For Spot this is the product story: an animation declared as data can be
exported to SwiftUI (`withAnimation`, `.animation`) and to Compose.

Start with `progress()` only, one command kind (rect position and opacity),
and the retained table in `petal-creative/crates/retained`. The oracle is
that the host-interpolated frames equal the frames from running the script
every frame.

## Step E: deadline inference

**Cost 3–4 weeks, research. Gives:** no rewrites; the obvious code sleeps.

Make `time()` return a float that carries its derivative with respect to the
clock (a dual number, `d/dt = 1`). Arithmetic propagates it. A comparison of
two affine values knows when it flips and registers that as the deadline;
`floor`, `int` and `%` know their next jump. Anything non-affine (`sin`)
degrades to "ticks every frame".

Then `now - flash < 2.2` sleeps for 2.2 s with no rewrite, and the boundary
problem in B.2 disappears. This would make most of B's lint unnecessary, so
decide after B whether it is worth it.

The cost is a tagged float in the VM, possibly only under an event-mode
policy. It fits the README's plan to bring exact derivatives into the term
graph.

## Step F: push invalidation

**Cost 2–3 months, research. Only if profiles still need it after C.**

Today's memo is pull-based: every run walks from the root and validates each
scope. The memo records already hold each scope's reads (probes with their
arguments, state slots, host data). The plan:
1. Index the reads in reverse (read → scopes).
2. Let an event dirty exactly the scopes that read what it changed.
3. Re-run those in call-path order with early cutoff.
4. Splice their output into the retained draw list by scope id.

This needs top-level code cut into scopes first: each top-level statement
outlined into an implicit function, with its free variables as arguments.

What the research says about it:
- The ideal slice per click is a median 1.5–6.5% of a run.
- A state write's readers are a static lookup: one reading term per slot in
  every click measured.
- F is cheaper than it first looked, but it is second-order. A gate-and-memo
  runtime that runs a few times per click is already at single-digit
  milliseconds for these apps.

## Smaller follow-ups

- **Shadow check for frozen UIs.** In debug builds, sometimes run a frame the
  gate skipped, compare its draw commands with the screen, and on a
  difference name the read that should have declared itself. Petal already
  isolates speculative runs. Do this alongside A.
- **"Why didn't it update?"** `--gate-stats` answers "why did it run?". Event
  mode also needs the last instant's reads, pending deadlines and host
  revisions visible, in the debug server or MCP tools.
- **The reaction map as a Spot feature.** Select a component in play mode and
  show which state a tap writes and which nodes redraw. Use `dep_classes`
  plus the recorded reads. This is the `explain` provenance view run forward.
- **The event log as the session.** With instants, a recorded walkthrough is
  a few dozen events and deadlines, so Spot's `Live` steps, replay and time
  travel get smaller and exact.
- **The `event_slice` tool's GC caveat.** Values collected mid-trace are
  counted as "unsure". A test-only way to raise the heap's GC budget
  (`gc_budget` in `core/src/heap.rs` is private) would make it exact.

## Tools

All are in [event-runtime-research.md § Reproduce](../dev/event-runtime-research.md#reproduce):
- `garden-panel-run --gate-stats` (run reasons)
- `bench_panel --policy` (script time under a policy)
- the gated vs `--no-gate` differential
- `reaction_map` and `event_slice`, scratch examples in
  `garden/garden-panel-run/examples/`
- `cd test/ui-corpus && cargo test --release --test gating`
