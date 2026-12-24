# Direct manipulation: how the engine works

Direct manipulation turns "this output should have been *there*" into a source
edit: drag a circle, and Petal finds the number in the program to change, and
what to change it to. This page describes the engine behind it, for people who
work on it or embed it. To use the feature, read
[direct manipulation](../features/direct-manipulation.md) first.

- [§1 Overview](#1-overview)
- [§2 How a request is answered](#2-how-a-request-is-answered): the runner,
  discovery, the Jacobian, the solver, ranking, hints, client choices, drags
- [§3 What the runtime provides](#3-what-the-runtime-provides)
- [§4 Surfaces](#4-surfaces)
- [§5 How it is tested](#5-how-it-is-tested)
- [§6 Limits](#6-limits)

Source comments cite the section numbers, so keep them when editing.

## 1. Overview

A program is treated as a function from its numeric literals to its outputs.
The engine does not invert the program's arithmetic. It runs the program again
with one literal changed, looks at how the output moved, and repeats that for
each literal that could matter. From those measurements it solves for the
change that puts the output where the user wants it. Then it runs the program
with that change, to check.

This works through function calls, records, loops, trigonometry, and code the
engine has never seen, because it only needs the program to run. It costs
runs, so most of the design is about needing few of them, and about making
two runs differ only by the literal that was changed.

```
goals: "arg 0 of this circle should be 320"
   │
   ▼
speculative session   fork the state before the frame, run a baseline      §2.1
   ▼
discovery             which literals can reach the goal?  static, 0 runs   §2.2
   ▼
screening             which of them do move it?  a few group runs          §2.2
   ▼
Jacobian              how far does each move it?  about 2 runs each        §2.3
   ▼
subsets               which 1 to 3 literals could answer together?         §2.5
   ▼
solve and verify      step, run, correct, round, run again                 §2.4
   ▼
rank                  what else moved, and how large is the edit?          §2.5
   ▼
alternatives: text edits per file, each checked by a run
```

A **goal** is an *observable* (one number the program produced, at one place
in the run) and a target: a value, or a range to stay inside. An observable is
an argument a native was called with at one emit, a part of the emitted value,
the value of a term, or a prop of an element.

| File in `core/src/dm/` | What it holds |
|---|---|
| `spec.rs` | the speculative runner: `SpecSession`, `SpecConfig`, `SpecRun` |
| `observe.rs` | recorded values (`ObsValue`) and `Observable` |
| `params.rs` | literals as parameters: discovery, screening, eligibility |
| `hints.rs` | `tunable` and `rigid` |
| `jacobian.rs` | finite differences and column quality |
| `solve.rs` | the step, the verification loop, rounding |
| `joint.rs` | solving many literals together |
| `rank.rs` | weights, subsets, collateral, the score |
| `lever.rs` | the solver for callers that bring their own parameters |
| `api/` | `DmRequest`, `propose_edits_v2`, `DmSession`, the response |

The VM side is `core/src/backend/bytecode/vm/spec.rs` (what a hooked run
records and replaces) and `core/src/env/spec_run.rs` (forks). The CLI and MCP
report is `core/src/propose_edit.rs`.

Names ending in `_v2` tell this engine apart from the older one in
`core/src/direct_manipulation.rs`, which inverts `+ - * /` in the call that
made the emit and nothing else. The older engine still answers goals that are
not numbers (a string, a bool), and requests made with `--v1`.

## 2. How a request is answered

### 2.1 The speculative runner

#### 2.1.1 Sessions and forks

`SpecSession::begin` takes a checkpoint: the program's stack as it stood
before the run being edited. For the CLI that is a fresh stack with the
request's seed. For a live host it is a fork of the stack taken before the
frame on screen ran, with that frame's inputs bound, so running it again draws
the same frame.

The session forks the checkpoint and works only on forks. The live stack is
never touched. For each run it:

1. forks the session's stack, with echo off;
2. drops everything on the fork that was derived from literals: cached static
   values, memo tables, and compiled enum, function and method values. A
   static built from a literal must not outlive an override of it;
3. swaps in idle trace, observation and profile buffers, so the live run's
   records are not disturbed;
4. runs inside `SpecHost::with_run_env`, where the host installs what it
   installs around a live frame: host data, fonts, the clipboard. Without the
   right fonts `text_width` would answer differently and the baseline would
   not match. Plain core uses `NoHost`.

An override replaces the value a literal loads. Constants are interned, so two
`10`s in a program share one constant. The session first gives each candidate
literal its own slot (`Env::slot_literals`), which costs one rebuild of the
statics. Literals found later are added with `add_params`.

`SpecSession::begin` runs the baseline twice. The first run fills the replay
tables described below. The second replays from them, and must produce
bit-identical output (§2.1.5).

Runs happen one after another. The heap is not shared between threads.

#### 2.1.2 State

State is **frozen**: each run starts from the checkpoint's `state`, and what
the run writes is dropped with the fork. So a run answers "what would this
frame look like with this literal changed, given the state it started from".

It follows that a `state` initializer (`state x = 100`) is not evaluated when
the checkpoint already holds that state. Its literal cannot move the frame,
and it is reported as such. When the checkpoint has no state, as on the first
run, the initializer runs and its literal is an ordinary candidate.

#### 2.1.3 The native gate

A speculative run must not write a file or play a sound. Every native call
goes through a gate that reads the native's
[declared effects](native-effects.md):

| The native | In a speculative run |
|---|---|
| is pure, or its effects are contained in the run (drawing, emitting) | is called |
| has an effect that escapes, including any native with no declared effects | returns `nil`, and is listed as suppressed |
| reads host data | replays the baseline's answer for the same native and arguments. A question the baseline never asked gets `nil`, so a changed literal never starts a fetch |
| reads the random generator | replays the baseline's draw (§2.1.4) |
| is `rigid` | replays its baseline answer for the same place in the run |
| is a method on a host handle | fails the run, unless the host called `Env::mark_handle_class_spec_safe` |

Time and input are ordinary bindings, so the fork already has them. A native
that reads a clock must declare `reads(CLOCK)` and take its value from the
frame.

A native's arguments are recorded as the program passed them, before the
native converts them. Draw natives may truncate coordinates to whole pixels.
Measured on the truncated values, a small change would appear to move nothing.

#### 2.1.4 Randomness

A program that scatters shapes with `random(0, 100)` must scatter them the
same way in each run, or every measurement is noise. Each draw is replayed by
the place it was made: the call chain, the loop iteration, how many times that
place was reached, and which draw it was within the call.

The replayed value is the raw uniform, before the native maps it into its
bounds. So `random(0, w)` with `w` changed gives the same fraction of a new
range, and `w` has a usable derivative.

A place the baseline never reached gets a value computed from its key and the
session's seed. It is the same in every run of the session.

Replay is a model. In a real run, an extra draw early in the frame shifts
every draw after it. So when the baseline drew random numbers, each verified
alternative gets one extra run with the generator behaving as it really will.
If that changes the output, the alternative is flagged `rng_order_changed`.

#### 2.1.5 Checking that the program repeats

Two checks run before anything is measured:

- The two baseline runs must agree exactly. If not, the request fails with
  `Nondeterministic` and names the first difference. The usual cause is a
  native that reads something it does not declare.
- In a live host, each goal's value in the baseline must match the value on
  screen, to within 1e-9. If not, the request fails with `BaselineMismatch`,
  with both values and the natives that were suppressed. The usual cause is a
  native left with no declared effects.

Failing here is deliberate. An answer computed from a frame that does not
match the screen would look plausible and be wrong.

#### 2.1.6 What a run records

A `SpecRun` holds:

- **Emits**: channel, value, and the raw arguments of the native that made it.
  Each has an `EmitKey` (call chain, loop iteration, occurrence), which finds
  the same emit in another run even if emits before it came or went. Inside
  callbacks such as `map`, which have no loop iteration, the occurrence count
  separates calls.
- **Watched values and elements**, for goals on terms and on elements.
- **A path fingerprint**: a hash of every branch, loop step, `match` arm, and
  `state` hit or miss. Two runs with the same fingerprint took the same path.
  This is how the Jacobian tells a slope from a jump.
- **Which literals were loaded**, which natives were suppressed, step count
  and time.

Values are copied out of the heap to a limited depth, and strings are kept as
hashes, so runs can be compared after their forks are gone.

A run that fails is data, not a failure of the request. It means this value
does not work.

#### 2.1.7 Budgets

A run may take ten times the baseline's steps (and at least 10,000), and two
seconds. A literal that is a loop bound can otherwise make a run very long. A
run that hits the time limit is tried once more, since the machine may have
been busy.

A request has its own budget. The defaults are 200 runs and 5 seconds.
Screening may use 30% of the runs, and screening and the Jacobian together
60%, so verification always has some left. When a limit is reached the request
answers with what it has, and `diagnostics.stopped_by` says which limit it was.

#### 2.1.8 Overriding is the same as editing

The engine measures with overrides, but the user gets a text edit. Both must
mean the same thing. `OverrideStrategy::Recompile` is a test-only mode that
writes the number into the source, compiles it, and runs that. A test compares
the two over the seed programs in `core/tests/dm/`.

### 2.2 Which literals can move the goal

Discovery is in stages, from free to expensive. Each one leaves fewer literals
for the next. A literal that drops out is still reported, with the reason.

**1. Walk the program.** Starting from the terms that produced the goal, the
walk follows data dependencies backwards, using no runs. It goes through
function calls, matching each parameter to the argument at the call it came
in by. It goes into callbacks, through `var` cells and `state` to their
writes, and through fields and list elements. Calls to functions known only at
run time use the calls the baseline made.

The walk notes how each literal was reached:

- *structural*: only through a comparison, an index, a range or loop bound, a
  branch condition or a loop key. Changing it changes what the program does,
  not where something is;
- through `var` or `state`, or only from a `state` initializer;
- through a random or hash native, or a `rigid` call;
- its distance in calls from the goal.

It does not follow control dependence: a literal used only to decide whether
the goal's code runs is not found.

A second walk follows only the part of each value the goal needs. If the goal
is `x` of a record, literals that only build `y` are not **focused**. Focused
literals are tried first.

**2. Loaded.** A literal the baseline never loaded cannot have affected it.

**3. Eligible.** Rules about which literals may be edited (§2.5.1).

**4. Order and cap.** Focused literals come first, then the nearest in calls,
then source order. At most 256 go on.

**5. Group screening.** Static analysis finds more than really matters. So all
the remaining literals are nudged at once, in one run. If the goal does not
move, none of them matters. If it does, the group is split in half and each
half is tried. For a few live literals among many, this takes far fewer runs
than one each.

Each literal is nudged by about 0.1%, by slightly different amounts and with
alternating signs, so that two literals used as `a - b` do not cancel. Whole
numbers step by 1. A group with whole numbers that moved nothing is tried
again with them all stepped up by 1, then by an eighth of their size, since an
integer division can hide a step of 1.

Literals left unscreened when the budget runs out are kept and marked, not
dropped.

### 2.3 The Jacobian

The Jacobian has a column per literal and a row per number the program
produced. The first rows are the goals. The rest are **collateral**: every
other number passed to every emit, which is how the engine knows what else an
edit moves. At most 8,192 collateral rows are kept. A row that is the goal
under another name (the same number emitted twice) is left out, so that
moving the goal is not counted against the edit.

At most 32 literals that move something are measured.

#### 2.3.1 Step size

A column is a difference between runs. The first step is 0.1% of the literal
(or 0.001 for values below 1), small enough to be a local slope and far above
floating-point noise. If nothing moves, the step grows tenfold, up to three
times, and to no more than 10% of the literal.

#### 2.3.2 Central differences

Each literal is run at `p + h` and `p - h`. This costs one run more than a
one-sided difference. It is exact for quadratics, and the two sides show when
a literal sits on a corner.

#### 2.3.3 Column quality

| Quality | What the runs showed | How the solver uses it |
|---|---|---|
| `Smooth` | both sides agree within 10%, on the same path | the slope |
| `Kink` | the sides disagree, on the same path (`max`, `abs`) | the average; the loop finds the right side |
| `BranchFlip` | one side took another path | the slope of the side that stayed, after retrying with a smaller step |
| `Step` | flat, then a jump at a larger step (`floor`) | the slope over that larger step |
| `Discrete` | a whole number, stepped by 1 or more | the slope per unit |
| `Zero` | nothing moved | not used |
| `Errored` | a run failed, or the goal disappeared | not used |

The quality is reported with each candidate, so a caller can say why a literal
was not offered.

#### 2.3.4 Whole numbers

An int literal is probed with ints. It must be, because the type changes the
arithmetic: `10/4` is `2`, and `10.001/4` is `2.50025`. The steps are ±1, ±2,
±4 and so on, until something moves.

An int stays an int unless the request allows respelling (`--allow-respell`).
Then a fractional probe is used too, if its slope is close to the whole-number
one.

#### 2.3.5 What it costs

Two runs per column, more for columns that need larger steps. With more than
eight columns, growth of the step is limited to one try. Columns are measured
in order of how likely they are to matter: those screening proved to move a
goal, then the unscreened, focused ones first. If the budget runs out, the
best candidates have been measured.

A program whose number of draws depends on a literal may give a run with rows
missing. Those rows count as gone, not as moved.

#### 2.3.5a What one run costs

A run costs what the frame costs to draw with nothing cached, plus a copy of
the program's heap, plus recording the emits. Memoized frames are therefore
slower under speculation than on screen. All statics are rebuilt, although
only those that loaded an overridden literal need to be.

The [study](direct-manipulation-study.md) has measured timings.

### 2.4 The solver

#### 2.4.1 The problem

Write `Δ` for the change to each literal, `r` for the distance each goal has
to go, `J_g` for the goal rows of the Jacobian and `J_c` for the collateral
rows. The step is

```
minimize    Σ (d_i Δ_i / s_i)²  +  ‖J_c Δ‖² / ‖r‖²
subject to  J_g Δ = r
```

`s_i` is the size of the literal, at least 1, so changes are relative. `d_i`
is its weight (§2.5.2). In words: reach the goals exactly, and among the ways
to do that, prefer small changes that disturb little else.

The goals are constraints, not another term to trade off. As a term, enough
collateral would pull the answer away from where the user dropped the shape.

When the goals cannot all be met (more goals than literals, or two goals that
move together), the step is a weighted least squares fit instead.

#### 2.4.2 The iteration

The step is exact only if the program is linear. So the solver loops:

1. Take the step. Move each value into its `tunable` range and onto its grid.
   Ints become whole.
2. Run the program with those values.
3. If the goals are closer, accept, and use the result to correct the
   Jacobian (Broyden's update). If not, try a quarter of the step.

An accepted step after a shortened one doubles the step length again, up to
the full step. After every third step, or when the path through the program
changed, the Jacobian is measured afresh if there are at most three literals
and the budget allows.

A run that fails counts as infinitely far away, so the solver backs off. This
is how `assert` acts as a constraint: a value that breaks the assertion is
never proposed. The message is kept and reported, because "blocked by `r > 0`"
is more useful than "no answer".

The default limit is six iterations. A linear program needs one.

#### 2.4.3 Tolerance and range goals

A goal is met within its tolerance. For an argument of a native that emits
whole numbers, such as a pixel coordinate, the default is half a unit. A
caller that wants pixel `P` aims at `P + 0.5`, the middle of the pixel.
Otherwise the default is one part in a million.

A goal can be a range: "stay between 0 and 400". While the value is inside,
the goal costs nothing and does not restrict the step. When a step would push
it out, it joins the constraints, aimed just inside the edge.

#### 2.4.4 Rounding

Nobody wants `147.38291` written in their source. After solving, each literal
is moved to the nicest spelling that keeps the goals within tolerance. It
tries a whole number if the literal was one, then the decimals the author
used, then the fewest decimals that work.

The rounded values are run together. If that misses, they are rounded one at a
time.

A negative number is put in parentheses where it needs them: `x - 3` becomes
`x - (-3)`. A changed literal keeps its form, so `3.50` stays at two decimals.

#### 2.4.5 What "verified" means

The text that will be written is parsed back, and that exact value is run. An
alternative is `verified` if every goal is within tolerance in that run. An
alternative that is not verified can still be returned, marked, when it is the
closest the engine got.

Edits are text replacements grouped by file, against the source of the running
program. Apply them with `apply_edits_multi`.

#### 2.4.6 Solving many literals together

`petal solve` can state more than a drag can: several outputs at once, far
from their current values. If the small subsets of §2.5.3 leave a goal unmet,
`joint.rs` moves up to eight literals together.

It uses Levenberg-Marquardt: like the loop above, but it measures the Jacobian
again at each accepted point, and shrinks its steps where the program curves.
If the code as written is a poor place to start, it tries other starting
points, chosen from a fixed seed so the answer repeats. When it has an answer,
it puts literals back one at a time while the goals still hold, to give the
smallest edit.

This can take thousands of runs, so it is off for drags.

### 2.5 Which answer is best

Usually several literals can move a shape: its own `x`, the margin it is
offset by, the scale of the whole drawing. Ranking puts first the one the
author most likely meant.

#### 2.5.1 What may be edited

Never edited: code in the standard library, bundled packages, the package
cache, `vendor` and `third_party` directories; the bounds given to `tunable`;
and anything the client denied.

Left out by default, and allowed by asking:

| Left out | Why | Allow with |
|---|---|---|
| path dependencies outside the project | someone else may use them | `AllowPathDeps` |
| structural literals | a loop bound changes how many things there are | `IncludeStructural` |
| literals reached only through random or hash natives | a new seed is not a move | `IncludeThroughRng` |
| `state` initializers when the state exists | they do not run | `IncludeStateInit` |
| `rigid` literals | the author said so | naming the literal |

A client that names a literal, by variable, line or position, gets it, unless
it is in the "never" group. Broad selectors such as "all user code" do not
lift the defaults.

#### 2.5.2 Weights

A weight says how reluctant the engine is to move a literal.

| Where the literal is | Weight |
|---|---|
| a setting or `tunable` value | 0.5 |
| written in the call that drew the shape | 0.75 |
| top level of the entry file | 1.0 |
| inside a function of the entry file | 1.5 |
| another file of the project | 2.0 |
| reached through `var` | × 1.5 |
| reached through `state` | × 4 |
| coupled to the clock | × 4 |

**Clock coupling.** In `x = cos(t * speed) * r`, changing `speed` does move the
shape to where it was dropped, on this frame only. To spot such literals, the
engine moves the clock a little and measures the strongest candidates again.
If a column changed by more than a quarter, or changed sign, and it points
along the shape's own motion, the literal is a rate and gets the penalty. This
runs only if the program reads the clock and the budget has room.

#### 2.5.3 Choosing subsets

A goal with `m` numbers that must change needs up to `m` literals. The engine
tries sets of that size from the twelve strongest columns, where strength is
how much of the goal a literal moves per unit of cost. A set is kept only if
its columns are independent, since two literals that push the same way cannot
meet two goals. It also tries:

- single literals, even for several goals, since one is often enough;
- sets made only of knobs (settings and `tunable` values);
- the literals the client named, together;
- the literals the user chose last time (§2.8).

A goal that already holds is a **pin**. It does not ask for a literal of its
own, but the answer must keep it.

A solution that spreads over many literals is thinned: those doing less than a
tenth of the work are dropped, and the rest solved again.

Each set gets a linear prediction, which costs no runs. Then the knob,
client and preferred sets are verified, with the best few of the others.

#### 2.5.4 The score

Lower is better. The score adds up:

- **The edit.** For each literal, its weight times the share of the drag it
  carries, plus a little for how large its relative change is. A literal that
  does the whole move costs its weight, whether its value is 150 or 0. With
  relative change alone, `0 → 20` would look far worse than `150 → 170`.
- **Collateral.** How many other things moved, each counted by how far it
  moved compared with the goal, up to 1. The total is compressed by a
  logarithm. If everything moves together, a few more moved shapes should not
  outweigh a simpler edit.
- **Extra edits.** 0.5 for each literal more than the leanest answer uses.
- **Flags.** 0.3 for an int that became a decimal, and 0.5 each for taking
  another path through the program and for changing the order of random draws.
- **Missing the goal**, if it was not verified.

A client can weight a channel's collateral: `--collateral solid=10` says that
moving anything in `solid` is ten times worse than usual. This affects both
the step and the score.

Alternatives are sorted by group first, then by score within each: verified
answers that use the client's preferred literals, verified answers made only
of knobs, other verified answers, then unverified ones. Two alternatives with
the same edits are merged. Three are returned by default.

The score's constants are judgement calls, checked against the examples in
[the study](direct-manipulation-study.md). They are defined together at the
top of `rank.rs`.

#### 2.5.5 Best effort

A host that shows no source, such as a drawing app whose document is a Petal
program, has nobody to choose between alternatives. `Policy::BestEffort`
gives one answer. If any knob reaches the goal, only knobs are used. Otherwise
it starts with the cheapest weights and adds dearer ones until the goal can be
reached, and splits the move evenly between literals of the same weight. It
returns one verified answer, or `Unreachable`.

### 2.6 Hints in the source

`tunable(value, min, max, step)` marks a literal as meant to be adjusted. It
is preferred, and stays in its range. `rigid(value)` marks one as not to be
touched. Both return their argument, so they do nothing in a normal run. The
reference is in [builtins/dm.md](../standard-docs/builtins/dm.md).

The engine reads them from the compiled program. The hinted literal is the one
the value resolves to directly, or through a plain binding. `tunable` on a
list or record marks each number in it, without bounds. A
[setting](../standard-docs/syntax/settings.md), `let X = tunable(…)`, counts as
a knob in the same way. If a literal has both hints, `rigid` wins.

`rigid` on a computed value marks no literal, but is a barrier: in a
speculative run the call returns what it returned in the baseline, so nothing
behind it can move the goal through it.

A host that registers its own native called `rigid` or `tunable` turns that
hint off, with a warning. `petal lint` reports hints that mark nothing
(`dm-hint-not-literal`), bounds that do not hold (`dm-hint-bounds`), and hints
on `state` initializers (`dm-hint-state-init`).

### 2.7 Client choices

A request narrows or widens the candidates with selectors: a term, a span, a
variable (or a place inside one, `MONTHS.io` or `STEPS[0]`), a field name, a
line, a position, a function, settings only, all user code, or the entry file.
Each can be in the allow set or the deny set, and deny wins.

An allow set is exact: nothing outside it is moved. An editor uses this for
"the lines I selected". A client with a softer wish uses `preferred` (§2.8) or
`Prefer::ConfigStrict`, which uses only knobs when a knob can do it.

The response lists every literal discovery found, with its column, quality,
weight, and why it was or was not eligible. A user interface can show "this
number would move it, but it is in a library" without asking again.

### 2.8 Live drags and sticky choices

A drag cannot run a full request on every mouse move. `DmSession` splits the
work:

| Step | When | Runs |
|---|---|---|
| `open` | the drag starts | baseline, screening, Jacobian |
| `preview` | each move | none: the linear prediction |
| `finish` | release | verification, rounding, ranking |
| `cancel` | escape | none |

`petal-ui`'s `edit_mode` wraps this for hosts, with limits that suit a
gesture: 96 runs or 400 ms to open, 48 runs or 400 ms to finish.

**Live preview.** `EditSession::preview_live` returns the whole source with the
predicted values, which the host can hot-reload, so the drag is seen in the
running program. Each preview is computed from the source at the start of the
drag, never from the previous preview, so errors do not build up. On release
the program is first put back to that source, then verified. If the text was
changed by anything else during the drag, the release returns `Stale` and
writes nothing. Edits to imported modules are written only on release.

**Sticky choice.** When a user picks the second alternative, the next drag of
the same shape should offer that one first. The host keeps
`DragAlternative::preference()` and passes it to the next session. It is a
preference, not a filter: if the chosen literals cannot reach the goal, the
usual ranking applies. Literals are named by binding where they have one, so
the choice survives edits elsewhere in the file. It is never written into the
source.

## 3. What the runtime provides

The engine needs these from the rest of Petal:

- **Hooks in the VM.** A hooked run replaces overridden constants, goes
  through the native gate, and records branches, calls and emits. A normal run
  pays one test of an empty option at constant loads, calls and native calls.
- **`Env::slot_literals`**, to give each literal its own constant slot.
- **`Stack::drop_derived`**, to forget everything computed from literals on a
  fork.
- **Effect rows on natives.** Beside the usual effects, two matter here:
  `contained` (the effect stays inside the run, so it is safe to call) and
  `no_feedback` (a literal that acts only through this native is not worth
  moving; `random`, `noise` and the hash natives have it). C hosts have
  `PB_FX_CONTAINED` and `PB_FX_NO_FEEDBACK`. See
  [native effects](native-effects.md).
- **A `SpecHost`** in each host that installs anything around a frame.
  `FrameCore::spec_parts` in `petal-ui` gives one.
- **Source spans on literals**, to turn a term into a text edit.

The measuring and solving parts are also used outside direct manipulation. The
`autodiff` package uses the column rules of §2.3.3, and
[declarative dragging](declarative-dragging.md) uses the step of §2.4.1 through
`lever.rs`, with positions as parameters instead of literals.

## 4. Surfaces

### 4.1 Rust

`propose_edits_v2(env, host, checkpoint, request)` answers one request. The
request and response types are in `core/src/dm/api/request.rs` and
`response.rs`. `DmSession` is for drags (§2.8).

The errors are `Spec` (the session could not start; §2.1.5), `NoGoals`,
`BadObservable` (the goal is not in the baseline), `NothingToMove`, `Edit` and
`Unreachable`. If every goal already holds, the response has no alternatives
and says so.

### 4.2 Command line

`petal propose-edit` and `petal solve`. See
`petal help solve` and [cli-json.md](cli-json.md#solve---json-and-propose-edit---json).
The `--json` shape is fixed by `cli/tests/cli_propose_edit_v2.rs`.

### 4.3 MCP

The `ProposeEdit` tool takes the same options and returns the same report. See
[mcp-server.md](../dev/mcp-server.md).

### 4.4 Garden and other live hosts

`core-stdlib/ui/native/src/edit_mode.rs` is the half of a drag that does not
depend on the host: finding the grabbed shape in a speculative run, turning it
into goals, and the session above. Garden's panels, `petal-sdl` and the web
canvas use it. A host brings the checkpoint, its `SpecHost`, and which emit was
grabbed.

Garden keeps a checkpoint by forking the panel's stack before each frame that
runs (`garden/garden-script/src/panel/dm.rs`), and holds it while a drag is in
progress.

## 5. How it is tested

| Where | What |
|---|---|
| `core/tests/all/dm_spec.rs` | the runner: repeatability, the native gate, random replay, overriding against editing |
| `core/tests/all/dm_jacobian.rs` | discovery, screening, column quality, eligibility, hints |
| `core/tests/all/dm_solve.rs` | solving, ranking, client choices, sessions. Each accepted edit is applied to the text and the edited program is run from scratch |
| `cli/tests/cli_propose_edit_v2.rs` | the command's options and its JSON shape |
| `cli/tests/dm_review.rs` | past bugs, one test each |
| `test/ui-corpus/tests/dm_*.rs` | what needs drawing: raw arguments, host data, library literals |
| `test/ui-corpus/tests/dm_study.rs` | every goal in `examples/direct-manipulation/`, checked by hot reload |
| `garden/garden-script/tests/dm_drag.rs`, `garden/tools/dm-drag-integration-test.ts` | drags in a panel, and in a headless Garden |

The examples in `examples/direct-manipulation/` are a ladder from a literal in
the call to an animated scene. Each has a `.dm` file with its goals and the
literal expected to answer. After changing a rule in `rank.rs`, run
`dm_study`.

## 6. Limits

**What it cannot see**

1. **One frame.** It answers for the frame on screen. A literal whose effect
   shows only after many frames, such as gravity in a simulation, cannot be
   solved for.
2. **State.** A position kept in `state` cannot be dragged, because the
   literal behind it is no longer read. Compute positions from settings, and
   keep in `state` only what changes.
3. **Hidden branches.** A literal in a branch the baseline did not take is not
   found, and one that shows up after the path changes is not measured.
4. **Flat steps.** A probe of 0.1% may sit inside one step of a `floor` or a
   snapped grid. The step grows to 10% before giving up, but group screening
   can drop the literal first.
5. **Exact cancellation** within a screening group hides both literals. The
   uneven steps make this rare.
6. **The pointer.** Literals coupled to the clock are found and penalized.
   Literals coupled to the pointer are not.

**What it needs from the host**

7. **Declared effects.** A native without them is suppressed. If the picture
   depends on its answer, the baseline does not match and the drag is refused.
   Mark it `contained` if its effect stays in the run.
8. **Handle classes** must be marked safe before a speculative run may call
   their methods.
9. **A native that reads a clock directly** makes the two baselines differ.
   Declare `reads(CLOCK)` and take the time from the frame.

**Where answers can surprise**

10. **Replay is a model.** A flag tells you when an edit changes the order of
    random draws. When a changed literal asks the host for data the baseline
    did not ask for, the answer in the speculative run is `nil`.
11. **The release can jump.** The preview is a linear prediction. In a strongly
    curved program the verified answer can be a different literal from the
    previewed one.
12. **`rigid` at a new place.** If a changed literal makes the program reach a
    `rigid` call the baseline never made, there is no answer to replay and its
    argument passes through.
13. **Spelling.** `1e3` becomes `2500.0`, not `2.5e3`.
14. **No links between literals.** "Keep `a` equal to `b`" cannot be stated.
    Use one binding, or an `assert`.

**Cost**

15. Each run copies the heap and rebuilds every static, so a program with a
    large heap pays for it on every run (§2.3.5a).
16. In a large application the walk finds many literals that do not matter,
    and the budget can run out before the right one is measured. Selecting the
    lines to change, or marking knobs with `tunable`, helps more than a larger
    budget.
