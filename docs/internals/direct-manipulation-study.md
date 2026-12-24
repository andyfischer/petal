# Direct manipulation: complexity study

How complex can a program get while dragging one of its shapes still finds the
right source edit? This page measures it, to show where
[the engine](direct-manipulation-design.md) works well and where it does not.

Three sets of programs are used:

- a **ladder** of 27 [examples](../../examples/direct-manipulation/), from a
  literal in a draw call to a full dashboard, with 105 drags whose intended
  edit is written down;
- a **scaling sweep** of generated programs, each growing in one dimension;
- the **example apps** in `examples/`, with 258 drags generated automatically
  over the 43 that run headless.

The harness is `test/ui-corpus/tests/dm_study.rs`.

1. [Summary](#1-summary)
2. [Method](#2-method)
3. [What breaks it, and why](#3-what-breaks-it-and-why)
4. [What does not break it](#4-what-does-not-break-it)
5. [How complex a program can get](#5-how-complex-a-program-can-get)
6. [Results](#6-results) (generated)
7. [Running it](#7-running-it)

## 1. Summary

- **Finding an edit works.** The top answer is verified on 94% of the ladder
  and 93% of the drags on apps, which have up to 2,700 lines and 6,400 emits.
- **Function calls, loops, records, recursion and trigonometry cost nothing
  extra.** The engine re-runs the code and does not need to understand it.
- **Finding the edit you *meant* is harder.** 91 of the 105 ladder drags
  give the intended edit. The other 14 are known limits: 5 are choices only a
  hint or the user can make, 6 are jumps in the program's output, 2 are
  `tunable` ranges doing their job, and 1 is a tie.
- **The cost is the cost of a frame**, times 20 to 60 runs.

## 2. Method

**The examples.** Each one is a script that draws with `ui`. Its header lists
drags as `dm-goal` lines:

- a target, such as `circle#2.0 += 25`: move argument 0 of the third circle
  by 25;
- optionally a client filter (`allow=`, `deny=`);
- `expect=`: the literals the top answer may change;
- for a known limit, `xfail=` and the reason.

The format is in the
[examples README](../../examples/direct-manipulation/README.md). Where the
plain version of an example is ambiguous, a second file adds settings,
`tunable` or `rigid`, to show what each kind of help gives.

**One drag.** The harness loads the example, runs some frames, and asks for
edits. Then it applies the top answer twice: as overrides to the running
program, and as a text edit to a copy, which it hot-reloads. The drag succeeds
when:

- the top answer is verified;
- the reloaded program draws exactly what the override run drew;
- the goal is within tolerance there (half a pixel by default);
- the changed literals are among those in `expect=`.

To find a shape again after an edit, compare the draw lists or use the source
position. Its place in the draw list can shift when the edit changes how many
shapes are drawn, and an `EmitKey` does not carry over to the edited program,
whose terms are numbered anew.

**The scaling sweep:**

| Family | What grows | The drag |
|---|---|---|
| row | rects in a `for` row (5 to 1,600) | the last rect, first fixed |
| tree-depth | recursion depth of a fractal tree (2 to 12) | the last leaf |
| sim-steps | steps of a simulated projectile (10 to 100,000) | the landing point |
| shared-sum | literals summed into one number (4 to 1,024) | that number |
| map-items | items placed by a helper under `map` (10 to 1,000) | item 3, item 0 fixed |

**The apps.** Each app that runs headless gets six drags of the form "move this
shape 10 to the right", over shapes sampled across the draw list. There is no
`expect=`, so success means only that the edit is verified and holds after a
hot reload.

## 3. What breaks it, and why

### Meaning the numbers cannot show

The edit is verified but is not the one meant. A hint or a choice fixes these.

- **A cosmetic offset.** `draw_circle(20 + r.x * scale, …)` draws a landing
  marker. Changing the `20` moves only the marker, so it looks like the
  cleanest edit, but it detaches the marker from the trajectory (l09, l09b).
  With `rigid` on the drawing constants (l09c), the drag reaches the launch
  speed or angle through 200 steps of simulation.
- **Physics constants.** "A higher arc with the same landing point" is solved
  by moving the ground, or by changing the size of the time step (l09).
  `rigid` fixes both.
- **Counts.** `(right_w - 3 * tile_gap) / 4` contains the number of gaps, and
  changing the `3` moves a tile. Only literals that decide control flow are
  treated as structural, so a count used in arithmetic is fair game. Write
  `rigid(3)`.
- **Axes that scale themselves.** A bar's height barely changes with its own
  value when the axis is computed from the largest value. The engine changes
  the axis rounding instead (l10).
- **Move or reshape.** Dragging a tree's leaf can reshape the tree or move all
  of it, and both disturb the other leaves about equally (l07). Naming the
  shape literals, or `tunable` on them (l07b), settles it.

### Jumps

- **A hidden branch.** `if x > wall - r then wall - r else x`: while the puck
  is left of the wall, `wall` has no effect, so only `x` is measured. Once the
  puck reaches the wall, `x` stops working, and `wall` is not measured again.
  The answer stops at the wall, unverified (a04).
- **A step wider than the probe.** `round(x / grid) * grid` does not move for a
  0.1% change of `x`, so screening drops `x` (a05).
- **No exact answer.** A 4 px drag on a 20 px grid, or a bar that moves 4 px
  per whole unit, cannot be met within half a pixel. The nearest is reported,
  unverified (a05, l10).

### Ranges

`tunable(100, 50, 150)` stops a drag at 150 (a07). In l07b the range on
`shrink` stops the tree from growing, so the engine moves the root instead.

### On the apps

18 of the 258 drags did not succeed:

- **The budget ran out** (6 drags: settings, video-timeline, solar-system,
  finance-dashboard and tower-defense). These have up to 530 eligible literals
  per drag. Screening works out some literals from their group without
  running them alone, and here that is often wrong, so the measured columns
  are wasted.
- **Positions in `state`** (4 drags in diagram-canvas). The literals behind them are no
  longer read (design doc, [§2.1.2](direct-manipulation-design.md#212-state)).
- **Nothing editable reaches the goal** (4 drags): the position comes from text
  widths, library layout code or structural literals.
- **Whole numbers that miss** by more than half a pixel (2 drags in
  calculator).
- **No answer from the few literals there were** (flappy, pong).

## 4. What does not break it

- **`random()`.** Draws are replayed by call site. Dragging a star edits the
  scatter's center or spread (a01).
- **`var`.** Six `var`s in a simulation (l09) give the same answers as the
  version written as a fold (l09b).
- **`state`.** It is frozen, and hot reload agrees with the prediction (a02).
  Restarting the edited program can differ, correctly, since the state then
  evolves from the start.
- **Size.** 1,600 rects in a row, 100,000 simulation steps, 1,024 literals
  summed into one number, and 1,000 items under `map` all solve.

## 5. How complex a program can get

A literal 200 simulation steps, five recursion levels or three helper calls
away from the shape is found and solved for like one in the call. The limits
are elsewhere.

**The cost of a run** follows the frame's work:

| Emits per frame | Median ms per run |
|---|---:|
| under 200 | 0.9 |
| 200 to 1,000 | 2.5 |
| 1,000 to 3,000 | 5.7 |
| 3,000 to 10,000 | 30 |

At 20 to 60 runs per drag, a frame of up to about 3,000 emits answers within
half a second. Heavier ones take seconds, unless given a smaller budget. What a
run spends its time on is in the design doc,
[§2.3.5a](direct-manipulation-design.md#235a-what-one-run-costs).

**The number of candidates.** A drag in a large app can reach hundreds of
literals. Screening finds the few that matter in few runs when their effects
add up, and can run out of budget when they do not (§3).

**Sharing, not size, makes a drag ambiguous.** The more shapes a literal feeds,
the more equally good edits there are. A second goal ("keep this one fixed")
settles most cases on the ladder. A hint or the user's choice settles the
rest. In a tree of 12,288 emits, dragging a leaf moves the whole tree: every
literal moves nearly every shape, so collateral no longer tells them apart.

Programs that mark their knobs with `tunable` and their constants with `rigid`
are the easiest to edit this way.

**Jumps.** Branches, `round`, `floor` and whole-number division leave columns
flat or one-sided. No unverified answer is ranked above a verified one, but a
literal behind a branch may not be found.

## 6. Results

In the tables, "Cands d/e/s/m" counts the literals discovered, eligible,
screened and measured. "Aids" are the settings, hints or client filters the
goal used. "Error" is the distance from the goal after the reload. Times depend
on the machine; run counts do not.

<!-- study:begin -->
<!-- Generated by test/ui-corpus/tests/dm_study.rs; do not edit by hand. -->

Build: release. Ladder: 105 goals over 27 examples; 91 succeed (87%), top alternative verified on 99 (94%), some alternative verified on 99. Goals not marked as expected failures: 91/91 succeed. Median 20.0 runs and 5 ms per goal, at most 66 runs.

#### Examples

| Example | Level | Lines | Fns | Loops | var | state | config | hints | Emits | Clock | RNG |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---|
| `a01-rand` | A1 | 12 | 0 | 1 | 0 | 0 | 2 | 0 | 15 |  | yes |
| `a02-state` | A2 | 7 | 0 | 0 | 0 | 1 | 0 | 0 | 4 |  |  |
| `a02b-state-fresh` | A2 | 6 | 0 | 0 | 0 | 1 | 0 | 0 | 3 |  |  |
| `a03-var` | A3 | 10 | 0 | 1 | 1 | 0 | 0 | 0 | 6 |  |  |
| `a04-branch-flip` | A4 | 10 | 0 | 0 | 0 | 0 | 0 | 0 | 5 |  |  |
| `a05-integer` | A5 | 17 | 0 | 2 | 0 | 0 | 0 | 0 | 14 |  |  |
| `a06-shared-literals` | A6 | 15 | 1 | 1 | 0 | 0 | 0 | 0 | 26 |  |  |
| `a07-hints` | A7 | 7 | 0 | 0 | 0 | 0 | 0 | 3 | 3 |  |  |
| `big-server-monitoring` | BIG | 711 | 27 | 31 | 0 | 12 | 0 | 0 | 1503 | yes | yes |
| `l00-literal` | L0 | 3 | 0 | 0 | 0 | 0 | 0 | 0 | 3 |  |  |
| `l01-binding` | L1 | 6 | 0 | 0 | 0 | 0 | 0 | 0 | 4 |  |  |
| `l01b-binding-config` | L1 | 6 | 0 | 0 | 0 | 0 | 2 | 0 | 4 |  |  |
| `l02-helper` | L2 | 11 | 1 | 0 | 0 | 0 | 0 | 0 | 5 |  |  |
| `l03-nested` | L3 | 23 | 4 | 2 | 0 | 0 | 0 | 0 | 8 |  |  |
| `l04-clock-hand` | L4 | 17 | 2 | 0 | 0 | 0 | 0 | 0 | 5 |  |  |
| `l04b-orbit-time` | L4 | 10 | 0 | 0 | 0 | 0 | 0 | 0 | 4 | yes |  |
| `l05-loop-row` | L5 | 8 | 0 | 1 | 0 | 0 | 0 | 0 | 8 |  |  |
| `l05b-map-running-sum` | L5 | 11 | 0 | 1 | 0 | 0 | 0 | 0 | 6 |  |  |
| `l06-records` | L6 | 20 | 1 | 1 | 0 | 0 | 0 | 0 | 5 |  |  |
| `l07-fractal-tree` | L7 | 17 | 1 | 0 | 0 | 0 | 0 | 0 | 97 |  |  |
| `l07b-fractal-tree-hints` | L7 | 17 | 1 | 0 | 0 | 0 | 1 | 2 | 97 |  |  |
| `l08-flex-row` | L8 | 26 | 2 | 2 | 0 | 0 | 0 | 0 | 12 |  |  |
| `l09-projectile` | L9 | 36 | 1 | 2 | 6 | 0 | 0 | 0 | 13 |  |  |
| `l09b-projectile-pure` | L9 | 26 | 1 | 1 | 0 | 0 | 0 | 0 | 13 |  |  |
| `l09c-projectile-hints` | L9 | 37 | 1 | 2 | 6 | 0 | 0 | 5 | 13 |  |  |
| `l10-bar-chart` | L10 | 29 | 2 | 2 | 0 | 0 | 0 | 0 | 22 |  |  |
| `l10b-ui-panel` | L10 | 15 | 0 | 0 | 0 | 0 | 0 | 0 | 17 |  |  |

#### Goals

| Example | Goal | Status | Top edit | Runs | ms | Cands d/e/s/m | Alts (verified) | Aids | Error |
|---|---|---|---|---:|---:|---|---|---|---|
| `a01-rand` | star-right | ok | `160→183` | 23 | 5 | 3/3/3/3 | 3 (3) | config | 0.10 |
| `a01-rand` | center-marker | ok | `200→220` | 5 | 3 | 1/1/1/1 | 1 (1) | config | 0.00 |
| `a01-rand` | star-bigger | ok | `4→7` | 5 | 3 | 3/1/1/1 | 1 (1) | — | 0.00 |
| `a01-rand` | star-pair | ok | `160→183` | 20 | 5 | 3/3/3/3 | 3 (3) | config | 0.10 |
| `a02-state` | ball | ok | `2.0→8.0` | 5 | 4 | 2/1/1/1 | 1 (1) | — | 0.00 |
| `a02-state` | ball-y | ok | `100→120` | 4 | 4 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `a02-state` | shadow | ok | `4→(-1)` | 10 | 5 | 3/2/2/2 | 2 (2) | — | 0.00 |
| `a02b-state-fresh` | ball | ok | `40.0→46.0` | 11 | 4 | 2/2/2/2 | 2 (2) | — | 0.00 |
| `a03-var` | widen-box1 | ok | `60→80` | 8 | 3 | 4/4/4/1 | 1 (1) | — | 0.00 |
| `a03-var` | box3-gap | ok | `10→15` | 27 | 5 | 6/6/6/5 | 3 (3) | — | 0.00 |
| `a03-var` | first | ok | `20→30` | 10 | 3 | 6/6/6/1 | 1 (1) | — | 0.00 |
| `a04-branch-flip` | small | ok | `180→185` | 7 | 3 | 3/3/3/1 | 1 (1) | — | 0.00 |
| `a04-branch-flip` | into-wall | **xfail** (expected: at the baseline the puck is left of the wall, so `wall`'s column is zero and only `x` is measured; past the flip `x` stops working and the Jacobian is not re-measured for the other literals (best effort stops at the wall)) | `180→220` | 19 | 4 | 3/3/3/1 | 1 (0) | — | 2.00 |
| `a04-branch-flip` | into-wall-client | **xfail** (expected: same: the client names `wall`, but its column is still zero at the baseline) | `180→220` | 18 | 4 | 3/2/2/1 | 1 (0) | client | 2.00 |
| `a04-branch-flip` | bar-step | ok | `60→90` | 4 | 3 | 4/1/1/1 | 1 (1) | — | 0.00 |
| `a05-integer` | snap-next | **xfail** (expected: screening nudges `x` by 0.1% and sees nothing move (the grid is flat there), so `x` is dropped before the Jacobian could escalate its step; `grid` alone cannot reach 140) | `20→22` | 10 | 3 | 2/2/2/1 | 1 (0) | — | 8.00 |
| `a05-integer` | snap-next-client | **xfail** (expected: same: with only `x` allowed, screening still drops it as inert) | — | 0 | 2 | 0/0/0/0 | 0 (0) | client | — |
| `a05-integer` | snap-small | **xfail** (expected: a 4 px drag on a 20 px grid has no exact answer (best effort leaves it where it was)) | `20→21` | 5 | 3 | 2/2/2/1 | 1 (0) | — | 2.00 |
| `a05-integer` | tile-row | ok | `30→40` | 31 | 6 | 5/4/4/3 | 2 (1) | — | 0.00 |
| `a05-integer` | int-bar | ok | `30→34` | 21 | 5 | 8/7/7/3 | 3 (2) | — | 0.00 |
| `a06-shared-literals` | one-key | ok | `8→10` | 31 | 7 | 11/10/10/5 | 3 (2) | — | 0.00 |
| `a06-shared-literals` | spread | ok | `8→10` | 30 | 7 | 11/10/10/5 | 2 (1) | — | 0.00 |
| `a06-shared-literals` | spread-client | ok | `8→10` | 4 | 3 | 11/1/1/1 | 1 (1) | client | 0.00 |
| `a06-shared-literals` | key-size | ok | `5→6` | 29 | 6 | 11/10/10/3 | 2 (1) | — | 0.00 |
| `a07-hints` | x-in-range | ok | `100→130` | 4 | 2 | 3/1/1/1 | 1 (1) | config, hint | 0.00 |
| `a07-hints` | x-out-of-range | **xfail** (expected: the range stops x at 150: best effort ends 30 px short, not within tolerance) | `100→150` | 4 | 3 | 3/1/1/1 | 1 (0) | config, hint | 30.00 |
| `a07-hints` | radius-step | ok | `10→16` | 4 | 3 | 4/1/1/1 | 1 (1) | config, hint | 1.00 |
| `a07-hints` | y-rigid | ok | `0→10` | 4 | 3 | 2/1/1/1 | 1 (1) | — | 0.00 |
| `big-server-monitoring` | header-taller | ok | `76→86` | 4 | 90 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `big-server-monitoring` | fleet-wider | ok | `316→336` | 12 | 149 | 12/12/12/1 | 1 (1) | — | 0.00 |
| `big-server-monitoring` | kpi-taller | ok | `104→120` | 33 | 373 | 374/11/11/3 | 1 (1) | — | 0.00 |
| `big-server-monitoring` | kpi-gap | **xfail** (expected: the tiles split the row equally, so tile 2 moves with tile 1 fixed only if tile 1 widens: the cheapest edit is the gap count `3` in `(right_w - 3 * tile_gap) / 4` (3→0), a count no hint marks rigid) | `3→0` | 62 | 581 | 374/11/11/8 | 3 (3) | — | 0.00 |
| `big-server-monitoring` | chart-down | ok | `104→114` | 29 | 324 | 11/11/11/4 | 3 (3) | — | 0.00 |
| `big-server-monitoring` | host-dot | ok | `20.0→26.0` | 34 | 342 | 379/16/16/3 | 2 (2) | — | 0.00 |
| `big-server-monitoring` | hero-dot | ok | `4.5→6.5` | 9 | 130 | 5/5/5/1 | 1 (1) | — | 0.00 |
| `l00-literal` | right | ok | `120→150` | 4 | 3 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `l00-literal` | diagonal | ok | `120→135`, `80→100` | 10 | 3 | 2/2/2/2 | 3 (1) | — | 0.00 |
| `l00-literal` | radius | ok | `20→32` | 4 | 3 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `l01-binding` | circle-x | ok | `140→160` | 4 | 3 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `l01-binding` | circle-y | ok | `90→75` | 4 | 3 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `l01-binding` | bar-x | ok | `30→10` | 10 | 3 | 2/2/2/2 | 3 (3) | — | 0.00 |
| `l01-binding` | bar-both | ok | `140→160` | 9 | 3 | 2/2/2/2 | 2 (1) | — | 0.00 |
| `l01b-binding-config` | bar-x | ok | `140→160` | 10 | 3 | 2/2/2/2 | 3 (3) | config | 0.00 |
| `l01b-binding-config` | bar-x-strict | ok | `140→160` | 8 | 3 | 2/2/2/2 | 1 (1) | strict, config | 0.00 |
| `l01b-binding-config` | circle-y | ok | `90→75` | 4 | 3 | 1/1/1/1 | 1 (1) | config | 0.00 |
| `l02-helper` | right-circle | ok | `60→90` | 14 | 4 | 4/4/4/2 | 3 (3) | — | 0.00 |
| `l02-helper` | left-circle-up | ok | `0→-20` | 11 | 4 | 4/4/4/2 | 2 (2) | — | 0.00 |
| `l02-helper` | center-dot | ok | `200→225` | 6 | 3 | 2/2/2/1 | 1 (1) | — | 0.00 |
| `l02-helper` | all-three | ok | `200→225` | 18 | 4 | 6/6/6/3 | 3 (1) | — | 0.00 |
| `l03-nested` | one-dot | ok | `8→20` | 44 | 7 | 10/8/8/6 | 3 (2) | — | 0.00 |
| `l03-nested` | spread-row | ok | `8→16` | 39 | 6 | 10/8/8/6 | 3 (2) | — | 0.00 |
| `l03-nested` | top | ok | `30→40` | 30 | 5 | 10/8/8/4 | 1 (1) | — | 0.00 |
| `l03-nested` | radius | ok | `0.4→0.5` | 10 | 4 | 2/2/2/2 | 2 (2) | — | 0.00 |
| `l04-clock-hand` | to-4-oclock | ok | `2.0→4.0` | 57 | 8 | 7/7/7/7 | 3 (3) | — | 0.00 |
| `l04-clock-hand` | to-5-oclock | ok | `2.0→5.0` | 51 | 7 | 7/7/7/7 | 3 (3) | — | 0.00 |
| `l04-clock-hand` | longer | ok | `80→100` | 60 | 8 | 7/7/7/7 | 3 (3) | — | 0.02 |
| `l04-clock-hand` | tip-x-only | ok | `80→89` | 31 | 6 | 7/7/7/6 | 3 (3) | — | 0.21 |
| `l04-clock-hand` | to-3-oclock-client | ok | `2.0→3.0` | 6 | 3 | 7/1/1/1 | 1 (1) | client | 0.00 |
| `l04b-orbit-time` | along-orbit | ok | `0.0→0.41` | 42 | 11 | 5/5/5/5 | 3 (3) | — | 0.30 |
| `l04b-orbit-time` | outward | ok | `90→110` | 40 | 11 | 5/5/5/5 | 3 (3) | — | 0.25 |
| `l04b-orbit-time` | along-speed-only | ok | `0.8→1.08` | 6 | 4 | 5/1/1/1 | 1 (1) | client | 0.18 |
| `l05-loop-row` | one | ok | `12→22` | 24 | 5 | 5/4/4/4 | 3 (2) | — | 0.00 |
| `l05-loop-row` | first | ok | `40→55` | 11 | 3 | 5/4/4/2 | 1 (1) | — | 0.00 |
| `l05-loop-row` | spread-client | ok | `12→22` | 4 | 3 | 5/1/1/1 | 1 (1) | client | 0.00 |
| `l05-loop-row` | alone | ok | `12→22` | 28 | 5 | 5/4/4/4 | 3 (3) | — | 0.00 |
| `l05-loop-row` | height | ok | `30→40` | 4 | 3 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `l05b-map-running-sum` | widen-box1 | ok | `60→80` | 9 | 3 | 6/6/6/1 | 1 (1) | — | 0.00 |
| `l05b-map-running-sum` | box3-gap | ok | `30→45` | 26 | 5 | 6/6/6/5 | 3 (3) | — | 0.00 |
| `l05b-map-running-sum` | first | ok | `20→30` | 10 | 3 | 6/6/6/1 | 1 (1) | — | 0.00 |
| `l06-records` | move-rect | ok | `160→185` | 19 | 4 | 12/12/12/2 | 2 (2) | — | 0.00 |
| `l06-records` | move-second-circle | ok | `200→220` | 21 | 4 | 12/12/12/2 | 2 (2) | — | 0.00 |
| `l06-records` | grow-circle | ok | `20→30` | 12 | 3 | 10/10/10/1 | 1 (1) | — | 0.00 |
| `l06-records` | all | ok | `0→10` | 28 | 5 | 12/12/12/4 | 3 (2) | — | 0.00 |
| `l07-fractal-tree` | rightmost-out | ok | `0.7→0.734` | 38 | 16 | 5/5/5/5 | 3 (3) | — | 0.04 |
| `l07-fractal-tree` | taller | ok | `0.7→0.75` | 32 | 15 | 5/5/5/5 | 3 (3) | — | 0.09 |
| `l07-fractal-tree` | leaf-xy | **xfail** (expected: `shrink` with the root's `380` ties with the shape-only pairs: reshaping the tree moves the other leaves about as much as translating it does, so nothing in the score prefers the shape) | `0.7→0.724`, `380→392` | 55 | 23 | 6/6/6/6 | 3 (3) | — | 0.45 |
| `l07-fractal-tree` | leaf-xy-client | ok | `0.7→0.72`, `0.45→0.487` | 30 | 13 | 6/2/2/2 | 3 (1) | client | 0.20 |
| `l07b-fractal-tree-hints` | rightmost-out | ok | `0.7→0.734` | 49 | 19 | 7/4/4/4 | 3 (3) | config, hint | 0.04 |
| `l07b-fractal-tree-hints` | taller | ok | `0.7→0.75` | 30 | 14 | 7/4/4/4 | 3 (3) | config, hint | 0.09 |
| `l07b-fractal-tree-hints` | shrink-clamped | **xfail** (expected: the goal needs shrink > 0.8, past its tunable range, so the engine moves the tree's root (`380`, unhinted) instead) | `380→260` | 54 | 20 | 7/4/4/4 | 3 (1) | — | 0.00 |
| `l08-flex-row` | widen-first | ok | `8→13` | 27 | 22 | 9/6/6/4 | 3 (1) | — | 0.00 |
| `l08-flex-row` | last-right | ok | `6→11` | 33 | 23 | 9/6/6/6 | 3 (2) | — | 0.00 |
| `l08-flex-row` | last-right-client | ok | `6→11` | 29 | 21 | 9/5/5/5 | 3 (1) | — | 0.00 |
| `l08-flex-row` | label-x | ok | `6→12` | 30 | 17 | 9/6/6/6 | 3 (2) | — | 0.00 |
| `l08-flex-row` | bar-down | ok | `10→20` | 4 | 4 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `l09-projectile` | land-further | **xfail** (expected: the `20` in the marker's own draw call moves only the marker (no collateral), so it wins; see l09c for the hints that rule it out) | `20→60` | 38 | 11 | 8/8/8/6 | 3 (3) | — | 0.00 |
| `l09-projectile` | land-further-client | ok | `0.9→0.83` | 6 | 4 | 8/1/1/1 | 1 (1) | client | 0.27 |
| `l09-projectile` | higher-arc | **xfail** (expected: the physics and drawing constants (`dt_sim`, `ground`) are as editable as the launch and win (moving the ground line raises the whole arc), unless marked `rigid` (l09c)) | `380→350` | 66 | 17 | 9/9/9/9 | 3 (3) | — | 0.00 |
| `l09b-projectile-pure` | land-further | **xfail** (expected: as in l09: the marker's own `20` offset wins) | `20→60` | 36 | 20 | 13/8/8/6 | 3 (3) | — | 0.00 |
| `l09b-projectile-pure` | land-further-client | ok | `0.9→0.83` | 6 | 5 | 13/1/1/1 | 1 (1) | client | 0.27 |
| `l09c-projectile-hints` | land-further | ok | `0.9→0.83` | 22 | 8 | 8/4/4/3 | 3 (3) | — | 0.27 |
| `l09c-projectile-hints` | higher-arc | ok | `0.0→10.0` | 45 | 12 | 9/4/4/4 | 3 (3) | — | 0.00 |
| `l09c-projectile-hints` | land-closer | ok | `0.9→0.998` | 41 | 11 | 8/4/4/3 | 3 (3) | — | 0.20 |
| `l10-bar-chart` | bar2-up | ok | `22→26` | 39 | 7 | 14/14/14/5 | 3 (3) | — | 0.00 |
| `l10-bar-chart` | bar2-up-exact | **xfail** (expected: an int data literal moves the bar 4 px per unit, so 10 px is out of reach within ±0.5 px; the exact answer found instead rescales the axis (`10` → 9)) | `10→9` | 34 | 17 | 14/14/14/5 | 3 (3) | — | 0.22 |
| `l10-bar-chart` | bar2-up-snap | ok | `22→25` | 34 | 7 | 14/14/14/5 | 3 (3) | — | 2.00 |
| `l10-bar-chart` | wider-bars | ok | `36→42` | 25 | 6 | 14/14/14/2 | 1 (1) | — | 0.00 |
| `l10-bar-chart` | plot-right | ok | `50→70` | 4 | 3 | 1/1/1/1 | 1 (1) | — | 0.00 |
| `l10-bar-chart` | tallest-up | **xfail** (expected: the axis is scaled to the data, so the tallest bar's height relative to it barely moves: 48→50 gains 8 px and 51 rescales the axis. The engine finds the `10` that axis_max rounds to (it rescales every bar)) | `10→9` | 45 | 8 | 14/14/14/5 | 3 (3) | — | 1.33 |
| `l10-bar-chart` | tallest-up-deny | ok | `30→10` | 38 | 8 | 14/11/11/4 | 3 (2) | — | 0.00 |
| `l10b-ui-panel` | card-right | ok | `20→40` | 9 | 4 | 4/4/4/1 | 1 (1) | — | 0.00 |
| `l10b-ui-panel` | taller-header | ok | `28→38` | 25 | 21 | 14/8/8/4 | 3 (3) | — | 0.00 |
| `l10b-ui-panel` | more-padding | ok | `12→18` | 21 | 14 | 14/8/8/3 | 2 (1) | — | 0.00 |
| `l10b-ui-panel` | row-gap | ok | `240→272` | 43 | 14 | 15/8/8/5 | 3 (3) | — | 0.00 |
| `l10b-ui-panel` | face-x | ok | `12→22` | 22 | 84 | 51/8/8/3 | 3 (3) | — | 0.00 |

#### Scaling sweep

| Family | Size | Emits | Status | Top edit | Runs | ms | Cands d/e/s/m | Note |
|---|---:|---:|---|---|---:|---:|---|---|
| row | 5 | 6 | ok | `2.5→5.0` | 22 | 10 | 5/4/4/4 |  |
| row | 20 | 21 | ok | `2.5→3.03` | 19 | 5 | 5/4/4/4 |  |
| row | 100 | 101 | ok | `2.5→2.6` | 18 | 11 | 5/4/4/4 |  |
| row | 400 | 401 | ok | `2.5→2.524` | 18 | 28 | 5/4/4/4 |  |
| row | 1600 | 1601 | ok | `2.5→2.506` | 18 | 166 | 5/4/4/4 |  |
| tree-depth | 2 | 12 | ok | `0.72→0.88` | 33 | 19 | 5/5/5/5 |  |
| tree-depth | 4 | 48 | ok | `0.72→0.773` | 36 | 29 | 5/5/5/5 |  |
| tree-depth | 6 | 192 | ok | `0.72→0.756` | 38 | 121 | 5/5/5/5 |  |
| tree-depth | 8 | 768 | ok | `0.72→0.755` | 39 | 437 | 5/5/5/5 |  |
| tree-depth | 10 | 3072 | ok | `0.72→0.76` | 32 | 821 | 5/5/5/5 |  |
| tree-depth | 12 | 12288 | fail | `400→415` | 31 | 2733 | 5/5/5/5 | top alternative edits ["400→415"], expected ⊆ ["spread", "shrink", "trunk"] |
| sim-steps | 10 | 2 | ok | `0.9→0.79` | 40 | 9 | 8/7/7/5 |  |
| sim-steps | 100 | 2 | ok | `0.9→0.79` | 40 | 7 | 8/7/7/5 |  |
| sim-steps | 1000 | 2 | ok | `0.9→0.79` | 40 | 20 | 8/7/7/5 |  |
| sim-steps | 10000 | 2 | ok | `0.9→0.79` | 40 | 163 | 8/7/7/5 |  |
| sim-steps | 100000 | 2 | ok | `0.9→0.79` | 39 | 1123 | 8/7/7/5 |  |
| shared-sum | 4 | 2 | ok | `3.5→13.5` | 25 | 5 | 5/4/4/4 |  |
| shared-sum | 16 | 2 | ok | `6.5→16.5` | 73 | 8 | 17/16/16/16 |  |
| shared-sum | 64 | 2 | ok | `6.5→16.5` | 130 | 13 | 65/64/64/32 |  |
| shared-sum | 256 | 2 | ok | `6.5→16.5` | 130 | 16 | 257/256/256/32 |  |
| shared-sum | 1024 | 2 | ok | `6.5→16.5` | 130 | 26 | 1025/1024/256/32 |  |
| map-items | 10 | 11 | ok | `7.5→9.5` | 13 | 4 | 7/5/5/2 |  |
| map-items | 100 | 101 | ok | `7.5→9.5` | 13 | 7 | 7/5/5/2 |  |
| map-items | 1000 | 1001 | ok | `7.5→9.5` | 13 | 37 | 7/5/5/2 |  |

#### Apps (auto-generated goals)

Directories: `examples/games`, `examples/productivity`, `examples/dashboards`, `examples/custom-apps`, `examples/ui`.

54 entry files, 43 runnable headless. 258 auto goals ("move emit k's x by +10"): top alternative verified on 240 (93%), and the edit re-run within tolerance on 240; median 56.0 runs, 118 ms.

| Project | Lines | Emits | Goals | Verified | Re-run ok | Median runs | Median ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| `asteroids/app.ptl` | 612 | 228 | 6 | 6 | 6 | 45.0 | 51 |
| `breakout/app.ptl` | 681 | 410 | 6 | 6 | 6 | 83.0 | 133 |
| `flappy/app.ptl` | 458 | 186 | 6 | 5 | 5 | 32.0 | 27 |
| `fractal-explorer/app.ptl` | 1427 | 3227 | 6 | 6 | 6 | 52.0 | 2770 |
| `hopper/game.ptl` | 203 | 62 | 6 | 6 | 6 | 35.0 | 11 |
| `memory/app.ptl` | 1002 | 161 | 6 | 6 | 6 | 61.0 | 101 |
| `particle-sandbox/app.ptl` | 815 | 6213 | 6 | 6 | 6 | 77.0 | 2296 |
| `physics-playground/app.ptl` | 1925 | 282 | 6 | 6 | 6 | 48.0 | 69 |
| `pong/app.ptl` | 449 | 100 | 6 | 5 | 5 | 41.0 | 18 |
| `snake/app.ptl` | 433 | 134 | 6 | 6 | 6 | 44.0 | 23 |
| `solar-system/app.ptl` | 528 | 402 | 6 | 5 | 5 | 123.0 | 172 |
| `tower-defense/app.ptl` | 1199 | 386 | 6 | 5 | 5 | 50.0 | 72 |
| `calculator/app.ptl` | 605 | 116 | 6 | 4 | 4 | 44.0 | 28 |
| `calendar/app.ptl` | 1554 | 452 | 6 | 6 | 6 | 122.0 | 382 |
| `chat/app.ptl` | 1221 | 150 | 6 | 6 | 6 | 122.0 | 266 |
| `command-palette/app.ptl` | 938 | 102 | 6 | 6 | 6 | 50.0 | 28 |
| `crm-contact-manager/app.ptl` | 681 | 287 | 6 | 4 | 4 | 33.0 | 42 |
| `email-client/app.ptl` | 2213 | 244 | 6 | 6 | 6 | 39.0 | 112 |
| `file-browser/app.ptl` | 2688 | 255 | 6 | 6 | 6 | 126.0 | 292 |
| `kanban/app.ptl` | 501 | 180 | 6 | 6 | 6 | 121.0 | 151 |
| `markdown-editor/app.ptl` | 1515 | 309 | 6 | 5 | 5 | 122.0 | 4704 |
| `music-sequencer/app.ptl` | 1255 | 590 | 6 | 6 | 6 | 40.0 | 104 |
| `node-editor/app.ptl` | 1369 | 1216 | 6 | 6 | 6 | 88.0 | 407 |
| `notes/app.ptl` | 1157 | 166 | 6 | 6 | 6 | 56.0 | 94 |
| `paint/app.ptl` | 681 | 440 | 6 | 5 | 5 | 78.0 | 133 |
| `photo-adjust/app.ptl` | 826 | 6426 | 6 | 6 | 6 | 63.0 | 617 |
| `restaurant-pos/app.ptl` | 1814 | 438 | 6 | 6 | 6 | 121.0 | 340 |
| `settings/app.ptl` | 2032 | 380 | 6 | 4 | 4 | 122.0 | 448 |
| `spreadsheet/app.ptl` | 1060 | 272 | 6 | 6 | 6 | 96.0 | 260 |
| `stock-trading/app.ptl` | 1835 | 1014 | 6 | 6 | 6 | 125.0 | 782 |
| `todo/app.ptl` | 923 | 193 | 6 | 6 | 6 | 65.0 | 62 |
| `vector-editor/app.ptl` | 1368 | 1378 | 6 | 6 | 6 | 40.0 | 133 |
| `video-timeline/app.ptl` | 1606 | 2161 | 6 | 5 | 5 | 120.0 | 915 |
| `analytics-dashboard/app.ptl` | 790 | 1476 | 6 | 6 | 6 | 83.0 | 388 |
| `finance-dashboard/app.ptl` | 918 | 535 | 6 | 5 | 5 | 101.0 | 178 |
| `network-graph/app.ptl` | 1760 | 790 | 6 | 6 | 6 | 135.0 | 994 |
| `server-monitoring/app.ptl` | 711 | 1503 | 6 | 6 | 6 | 123.0 | 1009 |
| `timeline-explorer/app.ptl` | 1743 | 1060 | 6 | 6 | 6 | 153.0 | 763 |
| `diagram-canvas/examples/flowchart.ptl` | 95 | 48 | 6 | 6 | 6 | 16.0 | 6 |
| `diagram-canvas/examples/interactive.ptl` | 111 | 25 | 6 | 2 | 2 | 0.0 | 3 |
| `diagram-canvas/examples/org-chart.ptl` | 109 | 72 | 6 | 6 | 6 | 23.0 | 8 |
| `bloom-gallery/app.ptl` | 276 | 77 | 6 | 6 | 6 | 54.0 | 115 |
| `layers/app.ptl` | 101 | 40 | 6 | 6 | 6 | 53.0 | 51 |

<!-- study:end -->

## 7. Running it

From `test/ui-corpus`:

```sh
# The ladder. Asserts that every goal not marked xfail succeeds.
# It is part of this crate's `cargo test`, and is slow in a debug build.
cargo test --release --test dm_study ladder -- --nocapture

# The whole study. Rewrites the generated section of this file, and writes
# every detail to direct-manipulation-study.json under target/tmp/.
R=$(cd ../../examples && pwd -P)
DM_STUDY_WRITE=1 \
DM_STUDY_EXTRA=$R/games:$R/productivity:$R/dashboards:$R/custom-apps:$R/ui \
  cargo test --release --test dm_study full_study -- --ignored --nocapture
```

`DM_STUDY_EXTRA` is a list of directories of apps to drag automatically; leave
it out to skip them. It can name programs outside this repository.

| Variable | Effect |
|---|---|
| `DM_STUDY_ONLY=l07,a0` | only the examples whose names contain one of these |
| `DM_STUDY_GOAL=<name>` | only that goal |
| `DM_STUDY_DIR=<dir>` | a ladder from another directory |
| `DM_STUDY_DUMP=1` | print the draw list |
| `DM_STUDY_VERBOSE=1` | print every answer with its score parts, and the columns |
| `DM_STUDY_EXPLAIN=1` | print the solver's log |
| `DM_STUDY_BEST_EFFORT=1` | use the best-effort policy |
| `DM_STUDY_PROBE=<file>:<line>:<literal>:<value>` | with the ignored test `probe_override`: compare an override with recompiled source |
