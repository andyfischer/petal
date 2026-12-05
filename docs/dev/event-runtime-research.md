# An event-driven runtime: research

Status: research and a prototype, 2026-12-03. The question was whether Petal
can have a second runtime, driven by events instead of a frame loop, for
tools like a downstream design tool (where a document rarely animates and burning
a CPU core at 60 fps is waste). This page answers it with measurements over
the example corpus, a prototype of the piece that was missing, and a plan.

The work plan that follows from it is
[tasks/event-based-runtime.md](../tasks/event-based-runtime.md).

Related: [reactive-rendering-plan.md](reactive-rendering-plan.md) (the
incremental layers this builds on), [frame-gate.md](frame-gate.md),
[memo-scopes.md](memo-scopes.md), and a downstream creative suite's
retained-mode study (the editors' frame breakdown).

- [Short answer](#short-answer)
- [Where the design tool's CPU goes today](#where-the-design-tools-cpu-goes-today)
- [What already exists](#what-already-exists)
- [Measurements](#measurements)
- [The design: one language, two drivers](#the-design-one-language-two-drivers)
- [The prototype](#the-prototype)
- [More ambitious directions](#more-ambitious-directions)
- [Pitfalls and what will not work well](#pitfalls-and-what-will-not-work-well)
- [Plan and cost](#plan-and-cost)
- [Recommendation](#recommendation)
- [Reproduce](#reproduce)

## Short answer

**Yes, and most of it is already built, but not as a separate runtime.**
Petal's frame gate already decides, exactly, whether a frame would draw
what the last one drew. An event-driven runtime is that gate, plus a host
loop that *sleeps* instead of polling, plus a way for the clock to say
*when* it will next matter. The language, the VM and the script stay the
same.

The useful way to see it: **the loop runtime is the event runtime with a
clock that fires an event every 16 ms.** Take that tick away, let each
clock question say when its answer expires, and the same script becomes
event-driven. One semantics, two drivers, and `baseline` (run every frame)
stays the oracle for both.

What the measurements say:

- **Most UI code is already event-compatible.** Under the existing gate, a
  10-second session of six clicks costs 12–18 runs instead of 600 in the
  event-friendly apps (todo, kanban, crm, paint, spreadsheet, vector-editor),
  a 30–100× cut in script time.
- **The clock is the obstacle, not the architecture.** 13 of 46 example apps
  run on every frame while drawing identical pixels: they read `time()`,
  `frame_count()`, or integrate `dt()` into `state`, and the comparison that
  matters (`now - flash < 2.2`) flips only once. A prototype of clock
  questions with a deadline (`before`, `phase`, `progress`) turned a 15-second
  typing session in `notes` from 900 runs into 22, with exact output.
- **Static slicing by event class is weak.** In the median app, code that a
  pointer event can reach is 41% of the top level. The big wins are dynamic:
  61–87% of pointer-move runs change nothing at all, so a hover cutoff is
  the next layer worth building.
- **Dynamic slicing by event is strong.** Comparing the actual traces, a
  click's instants change a median of 1.5–6.5% of a run's evaluations, and
  hover under 1%. Each state slot a click writes has one reading term, known
  statically, so the "effects return nothing" rule really does make
  programs nearly dataflow graphs. The memo already captures much of this at
  scope granularity (78% hits).
- **The design tool's CPU problem is mostly the host.** Its editor shell (from a
  downstream creative suite) runs the UI
  script, repaints and presents on every vsync, and never asks the gate. That
  is fixable in about a week, independently of everything else here.

## Where the design tool's CPU goes today

The design tool has two Petal programs, run in two ways:

| | How it runs | CPU when idle |
|---|---|---|
| The **design document** (`Live::step`) | Already event-driven: once per input event with the event bound, then once more with none. Edits re-run it once (twice when verified) | none |
| The **editor UI** (a Petal script and its studio package) in the editor's SDL shell | `lib.rs` `run`: poll events without blocking, then `Editor::frame` (run the UI script, paint the whole framebuffer, make a new texture, present) on every vsync | every frame |

The design tool's E4 benchmark (1000 nodes, 1x display) measured an idle frame at **UI 2.5 ms + paint
2.1 ms + present 3.7 ms**. At 60 Hz that is about half a core, all of it
redrawing an unchanged screen. The creative suite's retained-mode study found the
draw commands identical on 60 of 60 idle frames in every editor.

The gate would have skipped those frames, but it never could, for two
reasons: the editor shell never asks it, and petal-ui's `focus_owner()` read
`frame_count()` on every frame, so the answer would have been "run" anyway.
The prototype below fixes the second. The design tool's own UI code has only two clock
idioms to convert (`canvas.ptl`'s play-mode miss flash, `frame_count() -
play_miss`, and `canvas_text.ptl`'s caret blink integrated from `dt()`).

## What already exists

The pieces an event runtime needs, and where they are:

| Need | Exists as | Gap |
|---|---|---|
| Know whether anything a run read has changed | The frame gate: `run_deps.rs`, `Env::run_needed` | Hosts must ask it; the editor shell does not |
| Re-run only what an event touched | Memoized scopes: a call whose inputs are equal replays | Top-level code is not a scope; pull-based (walks from the root) |
| Know which code can depend on which input | `static_classify/dep_classes.rs`: a mask per term and per function (`POINTER`, `KEYBOARD`, `CLOCK`, `STATE`, `TICKS`…) | Coarse (see measurement 3) |
| Run until the state stops changing | `RunReason::StateUnsettled`: a run that changed `state` makes the next one needed | No cap or diagnostic for a script that never settles |
| Events as values, by id | The design tool's `ui_event()`, `tapped(id)`, `typed(id)`; `ui_listen(id)` records what a run listens to | Only in design documents |
| A script asking for frames | Garden's `request_frame()` / `animating()` | Not a contract every host has |
| Host data with revisions | `note_host_data_changed`, `note_class_changed` | The design tool's tool state (document version, finished tile renders) has none |
| Damage painting | `petal_ui::damage`, `PETAL_RETAINED=paint` in the editor shell | Off by default in the editor shell |
| **The clock saying when it next matters** | **nothing** | **prototyped here** |

## Measurements

All runs are headless (`garden-panel-run`, `bench_panel`), release builds,
800×600 or 1200×800, Linux, 4 cores. The tools are in [Reproduce](#reproduce).

### 1. Idle: which apps sleep when nothing happens

The whole example corpus, 46 apps, 120 frames with no input:

| Behaviour | Apps | Why |
|---|---:|---|
| Settles after 1–2 runs, then skips | 15 | already event-compatible |
| Runs every frame, draws **identical** pixels | 13 | 5 read `time()`, 3 read `frame_count()` through petal-ui, 5 integrate `dt()` into `state` (`clock += dt()`, `flash.age += dt`, `since_save += dt`) |
| Runs every frame, mostly identical | 2 | pong, tower-defense |
| Animates for real | 16 | the games, live dashboards, a typing indicator, a node editor's live scope |

The 13 are pure waste, and the pattern is the same in all of them: a clock
value flows into a comparison whose outcome changes at one known moment.
`notes`: `let now = time()` at the top, then `now - flash < 2.2` to show
"saved". `settings`: `clock += min(dt(), 0.05)` for undo grouping and
`since_save < 2.5` for a toast. In the loop model accumulating `dt` *is* how
you measure time, so the loop idiom leaks into every app.

### 2. A sparse session: what the existing gate already buys

600 frames (10 s) with six clicks on drawn labels; the `moves` variant adds
a 20-frame pointer glide to each target. Script time from `bench_panel`.
`baseline` is the loop model (every frame, every call); gate+memo is `fast`,
the default:

| App | Loop: runs / ms | Gate: runs / ms | Gate+memo: runs / ms |
|---|---|---|---|
| todo, clicks | 600 / 620 | 15 / 13 | 15 / 12 |
| todo, moves | 600 / 565 | 129 / 90 | 129 / 94 |
| kanban, clicks | 600 / 688 | 15 / 19 | 15 / 13 |
| crm-contact-manager, clicks | 600 / 680 | 12 / 13 | 12 / 12 |
| spreadsheet, clicks | 600 / 1,616 | 13 / 29 | 13 / 50 |
| spreadsheet, moves | 600 / 1,485 | 162 / 350 | 162 / 309 |
| vector-editor, moves | 600 / 1,714 | 154 / 389 | 154 / 256 |
| photo-adjust, moves | 600 / 3,448 | 132 / 799 | 132 / 344 |
| analytics-dashboard, moves | 600 / 2,500 | 188 / 528 | 188 / 234 |
| notes, clicks (reads `time()`) | 600 / 833 | 600 / 598 | 600 / 338 |
| server-monitoring (animates) | 600 / 4,790 | 600 / 3,782 | 600 / 2,028 |

Three things to read from it:

- **A click costs two or three runs**, not one: the run that sees the press,
  then the run that sees the state it wrote (immediate mode reads a change
  the run after it lands), and sometimes one more to settle.
- **Pointer moves dominate what is left**: in todo, 114 of the 129 runs were
  `mouse_x` changing.
- **The memo cuts the cost of a run** (about 2× on heavy apps), but it cannot
  cut the number of runs. For an event runtime, *when to wake* matters more
  than *how little to re-run*.

### 3. The static reaction map: can a compiler slice by event?

The idea in the question was for the compiler to read the dependencies and
work out which parts of the program an event affects. `dep_classes` already
computes that per term. The scratch tool `reaction_map` (see
[Reproduce](#reproduce)) unions the masks of every term each top-level
statement runs and weighs them by term count:

| Over 46 apps | Median | Min | Max |
|---|---:|---:|---:|
| Top-level code that is constant (already kept by the static cache) | 47% | 23% | 94% |
| …that a `POINTER` event can reach | 41% | 0% | 73% |
| …that `KEYBOARD` can reach | 41% | 1% | 69% |
| …that `STATE` can reach (what a click's writes reach next) | 51% | 6% | 75% |
| …that `CLOCK` can reach | 25% | 0% | 70% |

So "a mouse click happened" reaches, statically, roughly everything a click
could ever affect, because every widget reads the pointer (`hovered`,
`clicked`). Slicing by *class* would save about what the static cache already
saves. The precise answer ("this click on `wifi` reaches this toggle's scope
and the two places that read its state") is only available at run time, from
which ids and which state slots each scope actually read. Static analysis is
still useful, but for choosing scope boundaries, linting loop-only idioms and
showing a reaction map to a person, not for dispatch.

### 4. Pointer moves: how many runs change nothing

The `moves` sessions, every frame run, counting pointer-move frames whose
draw and state equal the frame before:

| App | Move frames | Nothing changed |
|---|---:|---:|
| d2-list | 114 | 87% |
| kanban | 114 | 82% |
| todo | 114 | 75% |
| crm-contact-manager | 114 | 75% |
| analytics-dashboard | 114 | 68% |
| calculator | 114 | 64% |
| spreadsheet | 114 | 61% |
| vector-editor | 114 | 19% (draws the pointer's coordinates) |

A pointer move that crosses no widget edge should cost a lookup, not a run.
That is the reactive plan's open "probe early cutoff at the frame level" and
P3's hit-test index; this measurement says it would remove two-thirds or more
of the runs an event-driven app still makes.

### 5. The ideal slice: how much of a run a click really touches

Measurement 3 asked what a click *could* reach. This one asks what it *did*
reach. The scratch tool `event_slice` (see [Reproduce](#reproduce)) traces
every term evaluation under the `explain` policy, through the
same six clicks per app as the sessions above. For each instant it compares
the trace with the settled run before it, matching events by term and
occurrence, and counts the events whose inputs or result changed. That count
is a lower bound on what any event runtime, however precise, has to
evaluate. Everything else in the run reproduced the run before.

Values the GC collected before the tool could print them can't be compared.
Events that touched one are counted apart ("unsure"), so each figure is a
range: changed events alone, then changed plus unsure.

Over 45 apps and 259 clicks (fractal-explorer timed out):

| Share of a run's evaluations that changed | p25 | Median | p75 | p90 |
|---|---:|---:|---:|---:|
| A click (press, release, settle), lower bound | 0.2% | 1.5% | 7.7% | 33.5% |
| …counting unsure events as changed | 1.5% | 6.5% | 12.3% | 38.0% |
| Hover: the move onto the click's target | 0.1% | 0.5% | 4.3% | 26.6% |

The tail is games and simulations, where the clock moves everything:
- particle-sandbox 59%
- network-graph 52%
- asteroids 37%
- physics-playground 31%
- photo-adjust 31% (a click re-renders the filtered image)

Productivity apps sit at 0–7%:
- todo 6.9%
- spreadsheet 7.4%
- settings 0.3%
- notes 0.3%
- kanban 0.5%

**State is narrow.** 158 of the 259 clicks changed no state slot at all; the
press only moved hover and focus. When a click did write state, each slot it
wrote has exactly one reading term in the program (median share of the
program's state-reading terms: 2%). Because effects return no values, a write
reaches its readers only through those reads, which is the dataflow property
the language was designed around. A slot's readers are known statically, so
dispatch from a write needs no runtime discovery.

**Input sites keyed statically.** These are the calls that test input:
- direct reads such as `mouse_pressed(0)`, `key_pressed("x")` and
  `clicked(id)`
- hit tests such as `point_in(px: mx, py: my, r: r)`

Each site is classified by its key, meaning the arguments that do not carry
input:

| Key of the site | Sites | Executed per run |
|---|---:|---:|
| Constants only (`mouse_pressed(0)`): one listener per input class | 762 | 786 |
| Static, computable before any event (fixed layout rects) | 160 | 617 |
| From state or data (rects of list rows) | 42 | 113 |
| From other input (the clock, the pointer) | 8 | 7 |
| Unknown | 6 | 8 |

So nearly every hit test's key is known before the event, either at compile
time or from the previous run's state. A hit-test index (C in the plan) can
therefore be built ahead of time without guessing.

Two blind spots:
- Many apps hit-test with raw comparisons (`if mx < feed_x + 48`), which no
  call-level site sees.
- The design-to-Petal apps (`d2-*`) keep their logic in imported modules, so
  they show 0 sites in the entry file.

Pushing hit tests into `hovered(r)` / `point_in` calls, or into widget ids, is
what makes them indexable.

**The memo already gets much of it.** Over the same instants under `replay`,
memoized scopes hit 193k times and re-ran 55k (78% hits). Two things are
still worth noting:
- The ideal slice is smaller again, often by 10× or more. A re-run scope
  re-evaluates its whole body, and most of that body reproduces the old
  result.
- The scope count, not the term count, is the gap that push invalidation (F)
  would close.

What this measurement adds to the plan:
- A typical click needs 1–7% of a run. Hover needs under 1% for most apps.
  The headroom beyond waking less (A–C) is real, but second-order: a
  gate-and-memo runtime that runs a few times per click already lands at
  single-digit milliseconds for these apps.
- The statically known state readers make F cheaper than it looked. A write's
  readers are a lookup, not an analysis.
- Some apps don't settle under the 6-run cap: games, plus apps with an
  animation in flight. The clock questions (B) are what let those apps
  stop.

## The design: one language, two drivers

### Instants

Borrow the synchronous languages' model (Esterel, Lustre; Petal's README
already cites Lustre): an **instant** is the program's reaction to one event,
logically instantaneous. The runtime runs the script with the event bound,
then again until `state` stops changing (a fixed point, the gate's
`StateUnsettled` going quiet), and only then presents. The design tool's `Live::step`
already does a fixed two-run version; the general one is "run until settled,
with a cap". A frame in the loop model is an instant whose event is "16 ms
passed".

An instant that never settles is either an animation (fine in loop mode) or
a bug, and the runtime can say which `state` slot keeps changing and on
which line: the gate's run reasons plus a state diff, as the idle sweep above
did by hand.

### Events

Event sources, and what each becomes:

| Source | Becomes |
|---|---|
| Pointer, key, text, scroll | Input bindings, as today; later the input-dispatch record (`docs/proposals/input-dispatch.md`), owner by id |
| Pointer motion | Ideally only the probe flips it causes (hover entered or left `id`), via a hit-test index; until then, a run per move |
| The clock | **Deadlines** the last instant asked for (below), not a tick |
| Host data (the design tool's document version, a finished tile render, an agent's message, a file watch) | `note_host_data_changed` / class revisions. Every host read needs one, or the UI freezes |
| A script asking for frames | `request_frame()`, `progress()` while an animation runs |

### Time with a validity

This is the missing piece, and the prototype. A clock read today is all or
nothing: read `time()` once and every frame is needed. But almost every UI
use of time is a question whose answer holds until a known moment:

| Question | Primitive | Wakes |
|---|---|---|
| "Is the toast still up?" | `before(t)`: `time() < t` | once, at `t` |
| "Which half-second is it?" (caret blink, a dot animation, a wall clock) | `phase(p)`: `floor(time() / p)` | once per step |
| "How far through this 0.6 s fade?" | `progress(start, d)`: 0 to 1 | every frame during the fade, then never |
| "Was this set during this run?" (focus, a drop, a menu opened this frame) | `_ui_run_mark()` / `_ui_same_run(m)` | never |
| "Where is the ball now?" | `time()` | every frame, as today |

Each primitive reads the clock binding *without* making it a dependency
(`PetalCxt::binding_untracked`) and records when its answer expires
(`PetalCxt::note_deadline`). The gate keeps the earliest deadline of the last
run and answers `RunReason::Deadline` once the clock passes it, and a host
reads `Env::next_deadline` to know how long it may sleep:

```text
loop:
  wait for an event, at most until env.next_deadline(stack)
  bind inputs and the clock
  while env.run_needed(stack) and runs < cap: run          # one instant
  paint damage, present
```

Raw `time()` keeps working everywhere. It costs a run per frame, which is the
honest price of an unbounded animation.

### What animation means in event mode

There is no need to ban animation. It just stops being free to read the
clock by accident:

- **Bounded animations** (a sheet sliding up, a fade, a spring that lands)
  run every frame while they run and stop when they land. `progress()` makes
  that explicit; `approach()` already stops reading `dt()` once it has
  landed.
- **Periodic indicators** (a caret, a spinner, typing dots) wake once per
  step with `phase()`, a few times a second instead of 60.
- **Unbounded motion** (a game, a live chart) reads `time()` and runs every
  frame, as in the loop runtime. In the design tool that would be rare, and the editor
  could show it ("this document animates: 60 runs a second").

## The prototype

On this branch:

| Where | What |
|---|---|
| `core/src/run_deps.rs` | `RunDeps::note_deadline`, `next_deadline`; `RunReason::Deadline`; checked in `run_needed` before the bindings |
| `core/src/native_fn/cxt.rs` | `PetalCxt::binding_untracked`, `PetalCxt::note_deadline` |
| `core/src/env/run.rs` | `Env::next_deadline` |
| `core-stdlib/ui/native/src/input.rs`, `src/input.ptl` | the natives `before(t)`, `phase(p)`, `progress(start, d)`; `ui_run_mark`, `ui_same_run` (private, as `_ui_run_mark`, `_ui_same_run`) |
| `core-stdlib/ui/src/interaction.ptl`, `widgets.ptl` | `focus_owner`/`focus_request`, `drag_update` and the deprecated modal use the run mark instead of `frame_count()` |
| `test/ui-corpus/tests/gating.rs` | five tests: a toast wakes twice, a blink once per step, a fade only while it runs, deadline-gated frames equal every-frame runs, focus and drop marks do not read the frame count |

Results:

| | Before | After |
|---|---|---|
| `notes`, 15 s typing session (click, type, autosave after 3 s, "saved" hint for 2.2 s, three edits to the app) | 900 runs | **22 runs** |
| `notes`, idle 5 s | 300 runs | 1 run |
| `restaurant-pos`, 10 s, six clicks (tap flash → `progress`, the ticket clock `int(time())` → `phase(1.0)`) | 600 runs | 227 runs (the rest is a pulsing card reader and toast lifetimes: real animation) |
| `bloom-gallery`, `email-client`, `timeline-explorer`, idle (no app change: the run mark in petal-ui) | 120 of 120 frames | 2 of 120 |
| A toast and a blinking caret, 5 s | 300 runs | 10 runs |

Correctness: gated runs equal every-frame runs on every frame (draw commands
and state) for the converted apps, for every app in the corpus under two
monkey seeds with the petal-ui change, and in the existing differential
(`gated_frames_reproduce_ungated_frames_across_the_corpus`). The gating,
memo, effect-audit, static-classify and static-audit suites pass.

One finding from the conversion: `restaurant-pos` matched the original app
frame for frame, but `notes` did not quite. Seven frames out of 900 differed,
each by one frame at a boundary, because `now - last_edit > 3.0` is strict
where `!before(last_edit + 3.0)` is not, and `now - flash < 2.2` rounds
differently from `now < flash + 2.2`. The gate itself was exact (the
converted app gated equals the converted app run every frame); the rewrite
moved a boundary. An `after(t)` for the strict form, and a lint that does the
rewrite, would avoid that.

## More ambitious directions

Petal is an experiment, so these are the bolder versions of the same idea,
roughly in order of how much they would change.

**Deadline inference (no new primitives).** Make `time()` return a float that
carries its derivative with respect to the clock, a dual number with
`d/dt = 1`. Arithmetic propagates it (`now - flash` is affine in t). A
comparison of two affine values knows when it will flip and registers that
as the deadline. `floor`, `int` and `%` know their next jump. Anything
non-affine (`sin`) degrades to "ticks". Then `now - flash < 2.2`, written the
obvious way, sleeps for 2.2 s with no rewrite, and the conversion boundary
problem above disappears. It fits the plan to bring exact derivatives back
into the term graph (README, "How goals get solved"). The cost is a tagged
float in the VM, perhaps only under an event-mode policy.

**Animations handed to the host.** A value from `progress()` or an affine
clock value that flows into a draw command could be emitted as an animated
command ("this rect's y goes from 800 to 300 over 0.3 s, ease-out"), and the
host would interpolate it without running the script, as Core Animation and
CSS transitions do. The script runs once per instant, and the compositor
animates. For the design tool this is more than speed: an animation declared as data
can be **exported** to SwiftUI (`.animation`, `withAnimation`) and Compose,
which a script that moves a rect every frame never can. A prototype's sheet
transition would become part of the spec an agent implements.

**Shadow ticks against frozen UIs.** In loop mode a missed dependency is one
stale frame. In event mode it is a UI that never updates, which is a much
worse bug. In debug builds the runtime could occasionally run a skipped
instant *speculatively* (Petal already isolates speculative runs), compare
its output with what is on screen, and on a difference name the native or
host read that should have declared itself. It is `PETAL_RETAINED_CHECK` for
the gate: always-on sampling instead of a test.

**Push invalidation.** Today's memo is pull-based: every run walks from the
root and validates each scope (about 0.4 µs a row). The memo records already
hold what each scope read: probes with their arguments
(`tapped("wifi")`, `hovered(rect)`), state slots, host data. Index them in
reverse (read → scopes), and an event dirties exactly the scopes that read
what it changed. Re-run those in call-path order, cut off at any scope whose
result and output did not change (early cutoff, as now), and splice their
segments into the retained output by scope id. That is self-adjusting
computation at scope granularity, the reactive plan's P5, and it needs the
top-level body cut into scopes first (each top-level statement outlined into
an implicit function, its free variables as arguments). It is the real
"compiler reads the dependencies" runtime, built from dynamic dependencies.

**The reaction map as a feature.** `dep_classes` plus the recorded reads can
answer "what does a tap on this button touch?" The design tool could show it: select a
component in play mode and see which state it writes and which nodes redraw.
That is the provenance view (`explain`) run forward in time, and it doubles
as documentation of a prototype's behaviour.

**The event log as the session.** With instants, a session is a list of
events and deadlines, not 60 frames a second. Time travel, `fork`/`restore`
and replay through an edit (the design tool's `Live` already records `steps`) get
smaller and exact: a recorded prototype walkthrough is a few dozen events,
replayable against an edited document.

## Pitfalls and what will not work well

- **Two semantics would split the language.** If event mode allowed what
  loop mode does not, or the reverse, scripts would stop being portable and
  `baseline` would stop being an oracle. Keep one semantics. "Event mode is
  loop mode minus the tick" is the contract, and the differential (event
  output at each instant equals loop output at that frame) is the test, as it
  was here.
- **A missed dependency freezes the UI.** Every native that reads outside the
  binding table must say so (`note_host_read`, revisions). The retained study
  found the gate unsound for movie playback because no tool reported its
  host data changing. The design tool has worker-thread tile renders, compiles, agent
  messages and file watches; each needs a revision or a posted event. This is
  the most likely class of bug, and the reason for shadow ticks.
- **Loop idioms are everywhere, and they are invisible.** `frame_count()` as a
  "this frame" marker, `t += dt` accumulators and raw time comparisons are
  correct in a loop and silently cost every frame. Measured: 13 of 46 apps,
  plus petal-ui's own focus code. It needs a lint (`reads the clock on every
  run: use before/phase/progress`), migration of the prelude and bloom (the
  caret blink in `bloom/fields.ptl` is `dt`-driven, the spinner reads
  `frame_count()`), and the design tool's studio package's two cases.
- **Boundary semantics change in rewrites** (above): strict against
  non-strict, `a - b < c` against `a < b + c` in floating point. Off by one
  frame, but a test that compares frames will see it.
- **A click is still two or three runs.** Immediate mode reads a press in the
  run after the one that drew the target, and reads a state write in the run
  after the write. Hit tests use the previous run's registry (and
  the editor shell adds a hover pass before a press). An instant has to run to
  quiescence, so each event costs a few runs, not one. Input dispatch would
  remove some of the reasons.
- **Pointer motion is high frequency, and nearly everything reads the
  pointer.** Without a hit-test index, every move is a full run (most runs in
  measurement 2). It is still far cheaper than 60 fps, but it is the
  difference between 15 runs and 130.
- **Scripts that never settle.** Asymptotic easing that never exactly lands,
  physics, accumulators. In event mode these must land exactly, or the
  instant hits its cap every time. `approach()` was already fixed once for
  this; expect more.
- **Static analysis is imprecise.** Closures passed around, `UNKNOWN` calls,
  and prelude summaries make class masks conservative, so they help decide
  where to put scope boundaries but cannot replace dynamic dependencies.
- **Frame pacing still matters.** Events can arrive faster than the display
  (trackpads). Coalesce them into one instant per refresh, and present on
  vsync. An event runtime should be idle-driven, not unpaced.
- **Debugging is different.** "Why did it run?" has an answer today
  (`--gate-stats`). "Why didn't it update?" needs the deadline and
  host-revision state visible too: what the last instant read, and what it is
  waiting for.

## Plan and cost

| Step | What | Cost | Gives |
|---|---|---|---|
| A | **The editor shell sleeps.** Wait for SDL events with a timeout of `next_deadline`; ask the gate; damage painting on by default (`PETAL_RETAINED=paint` is exact in the study); a host revision on `Tool` (document version, renders finished, messages) turned into `note_host_data_changed`; skip the hover pass when the pointer has not moved | ~1 week | The design tool's idle CPU from about half a core to near zero. Independent of the rest except the petal-ui run mark |
| B | **Clock questions upstream.** Land the prototype (`before`, `phase`, `progress`, the run mark), add `after`, a `petal lint` rule for loop clock idioms with a suggested rewrite, migrate bloom's caret and spinner and the design tool's two cases, and a settle cap with a diagnostic naming the slot that keeps changing | 1–2 weeks | The 13 wasteful apps idle; the design tool's text editing and play mode stop ticking |
| C | **Hover cutoff.** Probe early cutoff at the frame level, then P3's hit-test index | 3–6 weeks | 60–90% fewer runs during pointer motion |
| D | **Declared animations** to the host, and their export to SwiftUI/Compose | ~4 weeks, research | Smooth transitions at no script cost; animations in the design tool's exported spec |
| E | **Deadline inference** with clock-dual floats | 3–4 weeks, research | No rewrites; the obvious code sleeps |
| F | **Push invalidation** (P5 at scope granularity, top-level statements as scopes) | 2–3 months, research | Per-instant cost proportional to what changed. Only if profiles still need it after C |

A and B are low-risk and mostly done or small. C is on the reactive plan
already. D is the one that is specific to the design tool's pitch. E and F are the
genuinely new research.

## Recommendation

Build it, but as **an event-driven driver over the same runtime**, not as a
second runtime:

1. **Do A now.** The design tool's CPU use is a host loop problem with a known fix, and
   the gate is already exact.
2. **Do B with it.** The clock was the one thing the gate could not express.
   The prototype shows that a handful of primitives fixes it with no change
   in output, and the loop runtime gains from it too (any host that sleeps).
3. **Then C**, because pointer motion is what is left.
4. **Pursue D as the design-tool-specific bet.** Declared animation is both cheaper
   and exportable, which is the product's story.
5. **Hold E and F as research**, and decide on F only from profiles. The
   measurements say that the number of wake-ups, not per-run work, is what an
   event runtime mostly saves.

The one thing to avoid is letting event mode and loop mode drift into two
languages. Keep the rule that every policy, event-driven included, produces
what `baseline` does at the same instant.

## Reproduce

```bash
# hosts
(cd core-sdk/petal-ui-headless && cargo build --release --bin petal-ui-run)
(cd garden && cargo build --release -p garden-panel-run)
(cd core-stdlib/ui/native && cargo build --release --example bench_panel)

# 1. idle: run reasons for one app
garden/target/release/garden-panel-run examples/productivity/notes/app.ptl \
  --frames 120 --size 1200x800 --gate-stats --out /dev/null

# 2. a session: script ms and runs under a policy
core-stdlib/ui/native/target/release/examples/bench_panel \
  examples/productivity/todo/app.ptl 600 1200x800 --scenario s.json --policy baseline   # or fast

# the gate oracle: the same scenario gated and not, compare commands and state per frame
garden/target/release/garden-panel-run app.ptl --scenario monkey:1 --frames 240 --out gated.jsonl
garden/target/release/garden-panel-run app.ptl --scenario monkey:1 --frames 240 --no-gate --out every.jsonl

# the new tests
(cd test/ui-corpus && cargo test --release --test gating)
```

The scenarios were six clicks on drawn text labels spread across the
screen, at frames 40, 130, …, 490, with a 20-frame pointer glide before each
for the `moves` variant. The static reaction map came from a scratch tool
(`garden/garden-panel-run/examples/reaction_map.rs`; `cargo run --release -p garden-panel-run --example reaction_map -- app.ptl [--json]` from `garden/`) that
loads an app with petal-ui's natives and Garden's stubs, runs
`Env::static_analysis`, and for each top-level statement unions
`DepClasses::term` over every term it executes outside function bodies.

The ideal slice came from a second scratch tool,
`garden/garden-panel-run/examples/event_slice.rs`:

```bash
cd garden && cargo build --release -p garden-panel-run --example event_slice
target/release/examples/event_slice ../examples/productivity/todo/app.ptl "64,29;324,326" --json
# EVSL_SITES=1 lists every input site and its key's deps on stderr
```

The click points are drawn text labels, the same ones the sessions used.
