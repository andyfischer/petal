# Memoized scopes

How a frame that runs skips the calls inside it whose inputs have not changed,
replaying what they did last time. This is the layer on top of the
[frame gate](frame-gate.md): the unit is a user-function call, the
decision is exact, and no script changes.

## The problem

The frame gate skips a frame whose inputs did not move at all. A frame where
*anything* moved (the pointer, one keystroke, a clock) runs the script. Without
scopes a long list would pay for every row on every pointer move, even though
the move changes one row's hover: the cost of a frame would track the size of
the UI, not the size of the change.

## The mechanism

Every call of a user function through a `Call` instruction is a **scope**,
addressed by the call path its frame runs on: the same
`[Call(site) | Index(i)]` chain that keys `state`
([state-call-paths.md](state-call-paths.md)). While a scope runs, the VM
records, in execution order, what it depended on and what it did
(`core/src/memo.rs` holds the model, `backend/bytecode/vm/memo.rs` the VM
half):

| Recorded | How | Validated by |
|---|---|---|
| Arguments and captures | copied at entry | structural equality: records by content, closures by function and captures, cells by identity |
| A native that read a host binding | a **probe**: the native, its arguments, its answer | calling the native again; an unchanged answer keeps the scope valid even though the binding moved |
| `state` slots read, initialized, or written | key and value | the slot holds the value that was read (writes seen earlier in the walk overlay the live value) |
| `var` cells read or written, when created outside the scope | cell and value | the cell is live and holds the value that was read |
| Host data consulted (`query` included) | a flag | the host-data revision is what it was |
| A `query` read of a revisioned class (`PHYSICS`, `NET`) | the class and its revision | that class's revision is what it was (`Env::note_class_changed` bumps it) |
| A `command` issued | the native, its arguments and the implicit key it read (`PetalCxt::call_key`) | — (re-issued on replay, in order with the writes, with that key) |
| Child scopes | path and record serial | the child's own record validates, recursively |
| Output emitted | the tail of each output buffer since entry; for a segmented buffer, a segment body | — (spliced back on replay; a segmented buffer gets one mark) |
| Observations recorded | term and value, in order with the children | — (re-recorded on replay) |
| State keys touched | the touch capture of §3.3a | — (retained on replay, so the sweep keeps them) |

On the next entry at the same path with equal arguments and captures, the
record is validated entry by entry. A valid record is **replayed**: the
cached output is appended to the buffers, the writes are re-applied in order
(children's included), the touched keys are marked live, the observations are
re-recorded, and the cached result is returned without pushing a frame. An
invalid record makes the call run normally, and the run replaces the record.

**Segmented output.** A host can put an output buffer in segmented mode
(`Env::set_output_segmented`, `core/src/output_segments.rs`). Then a scope
that is recorded moves what it emitted into the buffer, its own values and
the marks its children left, into a `SegmentBody` shared by `Arc`, and
leaves one mark in its place; a replay pushes one mark and appends nothing.
The host drains references and gets each body's definition once, by a
process-unique serial, so a replayed world costs it O(scopes) instead of
O(values). A cutoff keeps the previous record's bodies, since the output is
the same, so the host is not handed an equal segment under a new serial. A
buffer is not segmented while emit tracing is on. Bodies are GC roots
through the records, the undrained marks and the bodies defined to the host
(held until a drain reports them dropped).

**Early cutoff.** A child whose record fails validation is not necessarily a
changed child. If the child's subtree wrote no state and no cell, the VM
re-executes it alone, at its own path, with its recorded arguments; if the
result, output, touched keys, writes and children come out the same, the
parent's dependency on it is satisfied and the parent stays valid. This
re-execution is a **trial** (next section). A child that wrote something last
time is not tried, since a trial would stop at the write.
This is why `hovered(r)` is a native rather than a prelude function: as a
native it is a single probe whose answer rarely changes, so a row re-runs
only when the pointer crosses its edge; written in Petal it would be two
pointer reads, and every row would re-run on every move.

**A trial leaves no trace.** A trial is a speculative run: the parent may turn
out invalid, run normally, and call the child again or not at all. What the
child did last time says nothing about what it does now (it may take the
branch that writes), so the rule is enforced as it runs, not predicted from the
record:

| What the child does | What happens |
|---|---|
| writes a `var` it did not create, writes or creates a `state` slot, edits either in place | the trial **stops** before the write |
| calls a native with an effect, a command, or a draw from the random stream; a handle method; `speculate`; publishes a method or enum data | the trial stops before the call |
| reads a slot or cell that an earlier write of the walk is pending for | the trial stops before the read: the live value is not the one the child would find |
| edits a container older than the trial in place | it edits a copy (`Heap::begin_speculation`) |
| emits, touches `state` keys, binds observed names, appears in the trace | taken back when the trial ends |
| raises an error | unwound, and memoization is off for the rest of the run; the parent meets the same error |

A stopped trial (`Vm::trial_stop`) unwinds and reports the child as changed,
and the parent runs, doing the effect once, in its place.
`core/tests/all/memo_trials.rs` has a case for each row, and compares random
programs with memoization on and off; `PETAL_MEMO_FUZZ=<n>` sets how many and
`PETAL_MEMO_FUZZ_FROM=<n>` where to start.

**Implicit keys.** A native may ask for its call's implicit key
(`PetalCxt::call_key`, [retained-scene-output.md](retained-scene-output.md#l8-implicit-keys-and-keyed-loops)),
a hash of the scope path it is called on plus its call site. A record is
keyed by that path, so whatever a scope emitted with keys in it is right to
replay as it is. A command keeps its key in its `Dep::Command` and is
re-issued with it (`MemoTable::reissue_key`), since a replay runs on the
parent's path. A probe that read its key gives the scope
up: validation re-evaluates a probe with no call term and so no key.

**What is not recorded.** A scope that did something a replay could not
reproduce is *effectful*, and so is every scope enclosing it: it printed
(`PetalCxt::print`), advanced a counter,
reseeded noise, consumed randomness, called a handle method, or let a `var` cell it created escape through its result
or a write (a closure over a local `var`, handed out, would be replayed with
the same box still holding last frame's increments). A scope with more than
`MAX_SCOPE_DEPS` entries is treated the same way: validating it would cost
about what running it does.

**How a native is classified.** From the effect row it registered with
(`Env::register_native` takes one; `NativeEffects` in `core/src/native_fn/effects.rs`):
`effect` makes the scope effectful, a `HOST_DATA` read becomes
the host-data flag, any other read is a probe when the row says
the call is re-evaluable. The row is taken at its word — the VM does not
look at the activity counters around the call — so a row that says less than
the native does is a silent staleness bug. What checks the rows is the effect
audit: `petal-ui-run --effect-audit` (and `test/ui-corpus/tests/effect_audit.rs`
over the corpus) brackets every call with activity snapshots and reports
each native seen doing a facet its row lacks, and on which facet
(`core/src/effect_audit.rs`). See
[Declaring native effects honestly](../usage/ffi.md#declaring-native-effects-honestly).

**What is not worth recording.** A scope that recorded nothing and retired
fewer than `MIN_SCOPE_INSTS` instructions is folded into its parent, whose
output range and record already cover it (`_get(style, "radius", 0)`,
`point_in`, a `draw_rect` wrapper in the prelude). A parent-less emitting
scope is recorded regardless: it is the unit a top-level loop would
otherwise re-run.

**Aliasing.** A replayed result is the record's own value, so a caller must
not mutate it in place. The escape analysis reports the user calls whose
result roots an in-place web in the caller (`InPlaceSet::memoizes_call`), and
lowering marks those `Inst::Call { no_memo: true }`: such a call is never a
scope, and its reads land in the enclosing one. Every other call's result is
still a fresh container the caller may mutate. In-place mutation
of a `state` slot inside a scope (`StateWrite.mutated`) makes the scope
effectful, since the slot already holds the edited object and no comparison
could tell. The same goes for a `var` cell written in place
(`set xs[i] = v`, see [`var`: mutable cells](../standard-docs/syntax/var-in-place.md#writing-a-container-in-place)) by a
scope that did not create it: there is no before-value for a replay to
re-apply. A scope that only *reads* such a cell keeps its record, but the
value it recorded may be the very container a later write edits, so the record
also keeps the cell's mutation count and is invalid once that has moved.

**Compile-time hints.** The dependency classes
(`core/src/static_classify/dep_classes.rs`, design in
[retained-scene-output.md](retained-scene-output.md#l5-dependency-classes-and-effect-kinds))
decide three things when the program is lowered, written into the bytecode
(`backend/bytecode/memo_hints.rs`):

- A function with an effect on every path (directly, or through a function
  it calls on every path) never opens a scope: it would be given up as
  effectful at its close anyway, and its effect lands in the enclosing scope
  either way.
- A function that calls a native declared `ticks` (its answer changes every
  run, like `time`) on every path cannot validate its own record. Its calls
  open no scope **unless a recording scope encloses the call**: there the
  record still serves the parent, whose validation may re-execute it to the
  same output (a `blink()` that reads the clock but answers the same bool
  most frames). The ledger below would get there too, some frames later.
- A call whose arguments are all static (top-level static data, or in a
  function a literal of literals and static captures) skips comparing its
  arguments. If the callee is a **constant** function (it reads nothing
  dynamic, has no effect or command, and captures only static values) the
  record holds for the life of the program, so the replay check skips the
  captures and the dependency walk too, when the record's own entries are
  only children and observations. That is `draw_city(CITY)` retained once
  and spliced every frame. A capture counts as static only when the
  function's one closure is made once per run: in top-level code outside any
  loop. A closure made in a loop is a different closure on each iteration
  (`for k in KS do set pick = fn(x) x + k end end`), and which of them a call
  reaches can change from run to run, so its captures are compared.

`Env::set_memo_hints(stack, false)` ignores them all: the reference run the
hinted one is held to (`core/tests/all/dep_classes.rs`). `static_skips`,
`static_args` and `commands` (re-issued) are counted in `MemoStats`.

**When it kicks in.** Recording is not free, and a record only pays when it is
replayed. Whether a call is worth it is decided per call site (function and
callsite) by a ledger kept in instructions (`MemoTable::admit`, weights in
`core/src/memo.rs`):

| Entry | Amount |
|---|---|
| **Earned** by a replay | the work the recorded run did (its instructions, plus a weight for each allocation, native call and call), less the check |
| **Earned** by any scope that runs | 1/64 of its work (`WORK_PER_COST`) |
| **Spent** on a record that dies before it earned its cost | the scope, the record, and each dependency and output value in it |
| **Spent** on a check that failed | the lookup, each dependency checked, and the work of a trial that was stopped |
| **Spent** on a scope that turned out effectful, or too small to keep | the scope, and the dependencies noted in vain |

A site starts with a small credit. Once it is spent the site **sleeps**: its
calls just run, and their reads land in the enclosing scope, as a folded
scope's do. After a nap it is tried again with one record in one run and one
check in the next. A failed try doubles the nap (2, 4, 8, ... 64 runs); a hit
wakes the site in full. What follows from the rule:

- A call that never replays costs less and less. A program whose every call
  sees new data each run (a simulation under `petal run --runs`) runs within
  a percent or two of `--policy fast-memo`.
- A call that starts to replay (the drag ended, the argument settled) is
  noticed after about as many runs as it had been useless for, 64 at most.
- A call that is heavy next to its record is always watched: missing one
  replay of it would cost more than years of records.
- A replay that takes longer to check than the call takes to run counts as a
  loss, so small calls that read many cells are left alone.

A site that has not replayed yet makes at most `UNPROVEN_RECORDS_PER_RUN` (512)
records in a run. The recompute behind a revision check (a spreadsheet's
formula evaluator, 30k calls on the frame that commits an edit) makes records
that the next run throws away; a long list records the rest of its rows after
its first replay.

The ledger counts and never times, so a program makes the same decisions on
every machine, and a decision never changes what a run does, only how long it
takes. `petal run --policy fast --report memo --runs <n>` prints it, per call
site: saved, spent, and which sites are asleep. In `MemoStats`, `cold` counts
the calls that ran with their site asleep and `tiny` those whose last scope was
too small.

**Bounds.** A record is keyed by its whole call path and names each child by
the child's, so it costs the depth it was made at, and three limits keep the
table from growing with the program instead of with the UI (`core/src/memo.rs`):

- No scope opens deeper than `MAX_SCOPE_FRAME_DEPTH` (96) frames. A deeper
  call runs normally and its reads land in the enclosing scope, as a folded
  scope's do. Without it, recursion `d` deep kept `d` records of `d` parts
  each: 479 MB at depth 4,900, now 8 MB.
- The table holds at most `MAX_SLOTS` (200,000) records and `MAX_TABLE_BYTES`
  (96 MB by its own estimate; the process sees about 130 MB) of them. Past
  either it records nothing more for the run; a call with no record to replay
  then opens no scope at all. Records already there still validate and
  replay. Naive `fib(27)` filled the table by count alone at 541 MB.
- A scope stops collecting dependencies at `MAX_SCOPE_DEPS` rather than at its
  close, and a scope that will not be recorded does not copy out the state
  keys it touched.

What this gives up: a call nested more than 96 frames deep is never replayed
on its own, only as part of the scope 96 frames up, and a script that makes
more than about 40,000 records in one run memoizes only the first of them.
No UI in `examples/` comes near either.

**Lifecycle.** Records are evicted when a run completes without visiting
them, the rule the state sweep applies. A program transfer (hot reload)
clears the table, since records name the old program's functions. Forcing a
run, setting state from the host, and restoring a snapshot need nothing
special: the validation reads the live slots.

## Two things a library author runs into

Met while moving petal-ui's widgets onto shared per-run cells (the layer, the
clip and the pointer's floor in `core-stdlib/ui/src/_frame.ptl`). Each is
the mechanism above doing what it says, with a consequence that is easy to
miss. `core-stdlib/ui/native/tests/hit.rs` has the test that pins the outcome.

**A plain module `var` is a new cell on every run.** A scope that read it
recorded *that* cell, which is dead by the next run, so the scope never
validates: every function that touches a module `var` runs every frame. Shared
per-run context that widgets read belongs in a `state var`, one cell for the
life of the program, reset by a `set` at module scope. The frame gate is not
disturbed: it compares a `state var` at the end of a run with what it held at
the start.

**A child is checked against what will have been written before it.** The
writes of a validation walk are pending until the replay applies them, and the
whole walk shares them: a child that reads a cell its parent or an earlier
sibling wrote (`clip_push` then `clip_pop`) is compared with that write, not
with what the cell holds before the parent has run. What cannot be followed is
a `var` the parent *created*: the record keeps no history of it, so a stale
child that read one is not tried, and the parent runs.

## Where it is wired

| | |
|---|---|
| Switch | `RunPolicy::memo` (on under `fast` and `replay`, the default being `fast`; off under `baseline` and `explain`), set with `Env::set_policy`, `Headless::set_policy`, `PETAL_POLICY` or `--policy`. |
| `petal run` | off unless `--policy` or `PETAL_POLICY` names a policy: the script runs once and exits, so no record would ever be replayed, and recording cost a recursive program 10x in time (`fib(27)`: 0.45 s against 0.04 s) |
| Off regardless | while the `explain` trace is on (`Env::memo_enabled`): a trace of a replayed scope would have no instructions in it |
| Host calls | `Env::call_function` runs outside any frame's run and is never a scope |
| Counters | `Env::memo_stats` / `memo_slots`; `petal-ui-run --memo-stats`; `bench_panel` prints them |
| Reference | `--policy replay-memo` or `--no-memo` on `petal-ui-run` and `bench_panel`: every call runs |

Observation (`panel.values`, the debug server) works with memoization on: a
replayed scope re-records the bindings its run recorded, so a host reading
them sees what a run would have left. Garden leaves observation on, and
benefits.

## Checking it

`test/ui-corpus/tests/memo.rs` pins the semantics on small scripts and runs the
differential oracle: every panel app in `examples/`, driven by a monkey
scenario with the frame gate off, must produce identical commands, state and
observations frame for frame with memoization on and off. `core/src/memo.rs`
has the model's unit tests and end-to-end checks through `Env::run`.
`petal-ui-run --memo-stats` prints hits, misses, records, inlined, effectful,
re-executions, cutoffs, calls at sleeping sites, evictions, and the compile-time
hints' static skips, static-argument checks and re-issued commands — the first thing to
look at when a widget that
should replay keeps running (an `effectful` count that grows every frame
means something in it prints or draws randomness).

Measured with `bench_panel` (`cd core-stdlib/ui/native && cargo run --release
--example bench_panel -- <app.ptl> --wiggle`, with and without `--no-memo`;
1200×800, p50 over 60 frames):

| Script | Every call runs | Memoized |
|---|---|---|
| examples/dashboards/analytics-dashboard | 2.3 ms | 0.64 ms |
| examples/dashboards/server-monitoring | 4.9 ms | 1.3 ms |
| examples/productivity/photo-adjust | 3.3 ms | 0.68 ms |
| examples/productivity/notes | 0.88 ms | 0.26 ms |
| examples/productivity/spreadsheet | 1.32 ms | 1.15 ms |

What remains in a long list is the top-level loop that calls the rows (it is
not a scope: the root frame has no record) and one validation per row, most of
it the `hovered` probe.
