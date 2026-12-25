# Performance

How to find out why a Petal program is slow, what the runtime already does
about it, and where the remaining headroom is.

The figures on this page were measured in October 2026 unless one gives
another date, with release builds on an Apple M4 (10 cores). Each comes with
the command that prints it. Read them as ratios and run the command for your
machine.

## The measurement loop

Three tools, in the order you should reach for them.

**1. Count what ran.** `petal run --report profile <file>` prints an opcode histogram,
a builtin histogram, user-call and collection totals, and an instructions/second
rate, then two attribution tables: **top functions** (instructions retired in
each function's own body, labelled `name file:line`, plus the wall time of the
natives it called directly) and **natives by time** (calls, total and per-call
wall time; host callbacks included). Counting is a runtime switch, so a release
binary profiles without a rebuild. Embedders get the same report through
`Env::profile_report` (C: `pb_vm_set_profiling` / `pb_vm_profile_report`, which
adds the memo counters for the measured runs); timing every native call has
overhead of its own (~40 ns a call), so read cheap natives' times as upper
bounds. Start here: it is exact, it is cheap, and a surprising count (half of
all instructions being `Move`; 83% of builtin calls being `slice`) points at the
problem far more directly than a time profile does.

Three more sections say *where*, by source line:

- **Natives by calling line.** The same native time, per `(native, file:line)`
  of the call. `text_width  hud.ptl:412  38.2 ms  12,000 calls` is a different
  finding from "`text_width` took 40 ms": it is the one call to fix.
- **Native calls of 1 µs or longer, by calling line.** For each call site, how
  many of its calls reached the threshold, the time those took and the
  longest. A native that only computes costs some tens of nanoseconds, so a
  site listed here is doing real work per call (measuring text, building a
  mesh, touching a file) and is worth hoisting out of a loop or caching.
  `--report profile:<us>` moves the threshold; an embedder sets
  `env.profile_mut().slow_native` before turning the profiler on.
- **Allocations by line.** Heap objects created, per line, by kind (`list
  4,000, string 4,001, map 2,000`). A native's allocations are its calling
  line's, and a callback's are the callback's own lines, not the `map` that
  drove it. The total is exact — it is the heap's own count, which the
  profiler turns on for the run — and what no line can be charged (a frame
  being set up, a builtin between two callbacks) is the last row. This is the
  table that answers "the collector is 10% of the frame: who allocates?", and
  it shows a quadratic `append` at once: the line allocates a list per pass.

The data behind them is `VmProfile::native_sites()`, `slow_native_sites()` and
`alloc_sites()` (`petal::profile`), keyed by `SourceLine { file, line }`;
`Env::profile_file_name(pid, file)` names a file. A program loaded from one
unnamed source has no file table; its lines read `<entry>:N` unless the host
sets `VmProfile::entry_name` (`env.profile_mut().entry_name =
Some("main.ptl".into())`), as `petal run --report profile` does with the file it
was given.

**The first run is covered if the profiler is on before it.** The report
describes everything since `set_enabled(true)`: turn it on before
`load_program` and the boot run — where a game builds its tables — is in it.
A host that only switches it on after a warm-up will not see that run; that is
the host's choice, not the profiler's (`petal run --report profile` profiles from the
first instruction).

**2. Attribute the time.** A count is not a cost. Build with symbols —
`cd cli && cargo build --profile profiling` — and sample the binary:

```bash
./cli/target/profiling/petal run test/benchmarks/spreadsheet.ptl & \
  sleep 0.3 && sample $(pgrep -n petal) 2 -mayDie -f /tmp/prof.txt
```

The "Sort by top of stack" section of the output is self time per function.

**3. Time the change.** `./tools/bench-opts.ts` for whole programs;
`cd core-stdlib/ui/native && cargo run --release --example bench_panel -- <file.ptl>` for
per-frame cost of a panel script. Take the **minimum** of several runs, not the
mean: on a loaded machine the minimum is much the more stable estimator. The
bench runs under the frame gate: a quiet script is skipped after its first
frame, so pass `--wiggle` (move the pointer every frame) to measure an
interactive frame, `--scenario s.json|monkey:<seed>` to time a realistic
session (the [petal-ui-run scenario format](headless-ui-run.md#scenario-files)),
or `--policy replay` (or `--no-gate`) to measure the script itself.
`--no-memo` turns off memoized scopes. `--policy baseline` also turns off the optimizer
(the names are in [Run policies](../internals/run-policies.md)).
Under a scenario the bench also reports the frames that ran on their own and
the session's total script time, which is the number to compare.

For one function rather than a whole program, `petal bench <file> --fn <name>`
re-runs the file and reports what a call of that function costs, over the
calls the script makes: instructions and milliseconds per call (min, median,
p95; inclusive of its callees, and self), heap allocations, copy-on-write
copies and collections per call, with the optimizer on and off in adjacent
columns. It is the tool for "did this change make `step` cheaper": the
instruction and copy counts are exact and repeat to the digit, so a change of
a few percent that wall time cannot resolve still shows. Three things to know
when reading it:

- It is not a per-instruction hook. The VM consults the bench only where a
  user-function frame is pushed and popped (`CallBench` in
  `core/src/profile.rs`), so a benched run stays on the fast dispatch loop and
  retires exactly the instructions a plain run does — unlike `--report profile`,
  which takes the general path for every instruction and so is no use for
  timing.
- Timing a frame costs two clock reads, about 40 to 55 ns together (the
  report prints the figure measured on the spot). Each call of a benched
  function pays it, and so does each user function it calls directly, which
  is timed so the caller's self time can leave it out. On
  `test/benchmarks/calls.ptl` (300,000 calls a run of a four-instruction
  function) benching `mix` takes a run from about 26 ms to 37 ms, ~37 ns a
  call, and its reported 40 ns a call is mostly that. A function that
  takes microseconds is unaffected; one that takes tens of nanoseconds reads as
  mostly overhead, and should be judged by its instruction count.
- `ms to lower` in the header is the optimizer's own cost, paid once per
  program and again on each hot reload that recompiles. It is usually well
  under a millisecond, but grows with the program: the physics playground's
  solver (`physics.ptl`, 752 lines) takes 3.9 ms to lower optimized against
  0.19 ms unoptimized (figures from `lower_passes`, below). See [Lowering cost](#lowering-cost).

`bench` runs core-host scripts, like `petal run`. For a library used by a
panel, write a console driver that imports it and calls the function in a
loop; for the panel itself, `bench_panel` above.

The allocation and copy counters behind `bench` and `run --report dups`
(`core/src/stats.rs`) are a runtime switch on the heap, off until one of those
turns it on, so a release binary has them without the `dup-stats` cargo
feature (which only sets the default, as a debug build does). Off, each
recording site is one branch on a flag in the heap, which does not measurably
move the programs in `test/benchmarks/`.

For the specific question "did the optimizer help", `PETAL_OPT_STATS=1` reports
what it did to the program, and `PETAL_POLICY=baseline` (or `--policy
baseline`, or `--no-opt`) gives the unoptimized baseline for a same-binary A/B.

## Lowering cost

Lowering a program to bytecode runs the optimizer passes, and a hot reload
that recompiles pays for it before the next frame. `test/benchmarks/harness/lower_passes.rs`
(an example of the `core/` crate) lowers a real program with no passes, with each pass alone and
with all of them, without running it; `test/benchmarks/harness/reload_timing.rs` times each
reload path, lowering included:

```bash
cd core && cargo run --release --example lower_passes -- path/to/game.ptl
cd core && cargo run --release --example reload_timing -- path/to/game.ptl
```

The program is loaded without linking, so a game whose host is not here still
loads. Escape analysis, copy propagation and the static-value classification
([Static values](#static-values)) are the expensive parts; match dispatch and
the intrinsics cost next to nothing.

A program's top level is a single
function, which can be tens of thousands of instructions long, so a pass must
be close to linear in a function's length. Copy propagation solves available
copies and liveness per basic block over bit sets and replays each block once
(`core/src/backend/bytecode/copyprop.rs`). The per-instruction solver is kept
in that file's tests as the oracle (it keeps a fact per `Move`, which is
quadratic in straight-line code); `cargo test --release --lib copyprop --
--ignored` compares the two on every `.ptl` file in the repository.

## What a program costs

A Petal program is interpreted: there is no JIT, and every instruction pays a
dispatch. So the first-order model is **runtime ≈ instructions retired ÷
~150 M/s** (release build, this machine: about 100 M/s for code heavy in
calls and natives, up to about 400 M/s for plain number arithmetic), and the way to make a program faster is to make it execute
fewer instructions — either by lowering it to fewer, or by writing less work
into the script.

The benchmark programs, as whole `petal run --seed 1` processes, minimum of
20 runs. The rate leaves out the 3.1 ms a
process takes to start and run an empty file. (`--report profile` reports a lower
rate, about 40 to 55 M/s, because it takes the general path for every
instruction.)

| Program | Time | Instructions | Rate |
|---|---|---|---|
| `test/benchmarks/append.ptl` | 5.7 ms | 240,569 | ~90 M/s |
| `test/benchmarks/arith.ptl` | 11.5 ms | 3,600,011 | 430 M/s |
| `test/benchmarks/audio_synth.ptl` | 92.3 ms | 20,397,532 | 230 M/s |
| `test/benchmarks/calls.ptl` | 28.9 ms | 3,900,012 | 150 M/s |
| `test/benchmarks/life.ptl` | 14.4 ms | 3,913,951 | 350 M/s |
| `test/benchmarks/match_dispatch.ptl` | 318.6 ms | 43,000,066 | 140 M/s |
| `test/benchmarks/particles.ptl` | 10.3 ms | 1,152,917 | 160 M/s |
| `test/benchmarks/spreadsheet.ptl` | 188.1 ms | 20,449,658 | 110 M/s |

Two consequences:

- **An unoptimized build is ~10× slower.** A `cargo build` (dev profile)
  `petal` runs `spreadsheet.ptl` in 2.27 s, `calls.ptl` in 307 ms and
  `audio_synth.ptl` in 751 ms, against 188, 29 and 92 ms for the release
  build: 8 to 12 times slower once the start-up is taken out.
  A host that embeds Petal and cares about frame rate should build the `petal`
  dependency optimized even in its own debug builds; Garden's workspace does
  this with a `[profile.dev.package.petal] opt-level = 3` override.
- **A frame that runs replays the calls whose inputs did not change.** Every
  user-function call is a memoized scope: a call whose arguments, captures and
  recorded reads (`hovered(r)`, a `state` slot, a `var`) are what they were
  last frame is replayed from its record — output spliced back, writes
  re-applied — instead of run. A pointer move re-runs the rows it crossed and
  the top-level code that calls them, not the whole list. See
  [memo-scopes.md](../internals/memo-scopes.md), and `petal-ui-run --memo-stats` for why a
  widget keeps running (something in it prints, draws randomness, or hands out
  a closure over its own `var`). The top-level script body is not a scope, so
  anything expensive there that does not change per frame still belongs
  behind a `state` variable with a revision check — which is what
  `examples/productivity/spreadsheet` does for its formula recompute — or in a
  function.
- **A frame whose inputs have not changed does not run at all.** Every host
  consults the runtime's frame gate (`Env::run_needed`) before a run: if
  nothing the last run read has moved and the run settled, the last frame's
  output is kept. A quiet panel costs a few microseconds a frame; one that
  reads `time()` or animates costs a full run. See
  [frame-gate.md](../internals/frame-gate.md), and `petal-ui-run --gate-stats` for why a
  panel keeps running.

## What the optimizer does

Lowering (`backend::bytecode::lower`) gives every IR term its own register, so
the raw instruction stream is roughly half register-to-register copies. Six
passes then shape it, each individually switchable through
[`OptFlags`](../../core/src/backend/mod.rs) so any one can be turned off to
isolate a bug. `OptFlags` is the lowering half of a run's
[run policy](../internals/run-policies.md), which also carries memoization and
frame gating:

| Pass | What it does |
|---|---|
| `escape` (route B) | Proves loop-carried accumulators unique, so mutations lower to in-place heap writes instead of clone-and-alloc. |
| `lastuse` (route A) | The same for straight-line mutation of a freshly allocated, dead-after container. |
| `cells` | Lets a write through a `var` cell (`set xs[i] = v`, including from a function that did not declare the cell) mutate the cell's container whenever the cell is its only holder, which the heap tracks per cell at run time. See [`var`: mutable cells](../standard-docs/syntax/var-in-place.md#writing-a-container-in-place). |
| `copyprop` | Copy propagation, dead-move elimination, and jump threading. Removes about a third of the instruction stream (33% of `spreadsheet.ptl`'s, counted by `lower_passes`). |
| `match_dispatch` | Enters a run of `match` arms keyed on string literals, int literals or enum variants through a jump table (`MatchSwitch`) instead of testing each arm in turn. See below. |
| `intrinsics` | Runs calls of the trivial builtins (`float`, `int`, `min`, `max`, `clamp`, `abs`, `floor`, `len`, `type`) as `Intrinsic` instructions, which the straight-line loop computes without a native call. See [Inline builtins](#inline-builtins). |

`copyprop` has two deliberate limitations, both of them "do not delete what
something is reading".

The observation buffer records a value per *named* term, and a host reads a
run's bindings out of it (`--report observe`, Garden's `panel.values`, the debug
server's `/state`). Deleting the instruction that writes a named register would
silently drop that binding — so when observation or the `explain` trace is on,
`OptFlags::preserve_observations` holds those moves back.

The execution trace is read per *term*, named or not — provenance, `explain`,
and direct manipulation all key on term ids, and solving `x0 + i * spacing` for
`spacing` needs the value the anonymous read of the loop counter `i` took. A
dead move is exactly what that read lowers to, so the observation guard is too
narrow for it: `OptFlags::preserve_trace` keeps *every* instruction carrying an
origin term (including self-moves, whose trace event is the only record of that
term) and is set whenever the trace buffer is enabled.

Both are part of the bytecode cache key, so switching a facility on re-lowers
rather than reusing code compiled without the guard. Observation costs about 15%
on top of its own recording overhead, and the trace guard more, since it saves
strictly more instructions. Toggle them between runs, never inside one.


### Match dispatch

A `match` lowers to one `MatchArm` test per arm, tried in order. For a run of
consecutive arms whose every alternative is a string literal, an int literal
or an enum variant, lowering puts a `MatchSwitch` in front of the run: a hash
table from each key to the first arm of the run that names it. A string, int
or variant subject jumps straight there, or past the run when no arm names it.
An arm that still has something to decide (a guard, a payload pattern) is
entered at its own test, which falls through to the following arms as before.
Any other subject (a float that an int literal may equal, say) skips the table
and takes the arms in order. An arm with any other pattern ends the run. The
chain of tests stays in the code, so the table changes where a match starts
and never what it finds: first match wins either way. With the optimizer off
there is no table, which is what the differential tests compare against.

`test/benchmarks/match_dispatch.ptl` runs a 40-arm match a million times on
each kind of key. Each row below is a copy of the file keeping one of its
three loops; the chain is `--no-opt`, the table the default (whole `petal
run`, minimum of 7; the whole file minimum of 5):

| | chain of tests | jump table |
|---|---|---|
| 40 string arms, 1M matches | 0.56 s | 0.11 s |
| 40 int arms, 1M matches | 0.54 s | 0.10 s |
| 40 payload-free variant arms, 1M matches | 0.57 s | 0.12 s |
| the same loop and call with no match | 0.08 s | 0.08 s |
| `match_dispatch.ptl` (all three) | 1.67 s | 0.32 s |

Per match that is about 470 ns for the chain and 30 ns for the table, which
does not grow with the number of arms.

### Inline builtins

A builtin call gathers its arguments into a vector, builds a `PetalCxt`, runs
the native, and takes the result off the native's result stack: about 50 ns,
whatever the native does (`sqrt` below). For `float(i)` that is fifty times the
conversion, and a game makes such calls thousands of times a frame.

So a positional call of `float`, `int`, `min`, `max`, `clamp`, `abs`, `floor`,
`len` or `type` with the right number of arguments is lowered to
`Inst::Intrinsic` (`r3 = intrinsic "float" [r1]` in `show bytecode`), and
`run_straight` computes it in place for the arguments that need no native:
ints and floats for the numeric ones, a list, string or float array for
`len`, any value for `type`. Everything else stops the loop at
the instruction, and the general executor runs it as the builtin call it was
lowered from: a string to convert (`float("3.5")`), a wrong
type, an overflow (`abs` of the smallest int). The
results, the error text and its source position are therefore the native's.
`core/tests/all/intrinsics.rs` holds the inline arms to the natives over a matrix
of values (`--policy fast-intrinsics` is the same code with the rewrite off).

What it does not change:

- **Which function a name means.** The compiler decides that: a call of a
  user function, a parameter, a local or an imported function named `float`
  was never a builtin call. A host native registered over one of the names
  is called as before, because the rewrite asks the native table whether the
  name still resolves to the core builtin (`BytecodeProgram::select_intrinsics`,
  run from `Env::lower_with` after every other pass). The builtin as a value
  (`let f = float`, `apply(abs, x)`) is a native in a register and is called
  as one.
- **What a profile shows.** `--report profile`, the trace and observation take the
  general path for every instruction, so each of these is the builtin call
  there: `float` has the same count and time in the builtin tables. Only the
  opcode histogram differs, reading `Intrinsic` where it read `BuiltinCall`.
  Profiled totals overstate these calls for that reason, as they overstate
  everything else the fast loop retires. The effect audit and the static
  audit bracket native calls, so the inline arms stand down while either is
  on.
- **Memoization and the frame gate.** All nine are pure, so neither had
  anything to record for them.

`test/benchmarks/micro/intrinsics.ptl` (the command is in the file), minimum
of three runs, nanoseconds per call over the empty loop:

| Call | ns |
|---|---|
| `float(i)` | 1.1 |
| `int(x)` | 0.7 |
| `min(i, 100)` | 4.9 |
| `max(x, 0.25)` | 5.4 |
| `clamp(i, 10, 1000)` | 5.0 |
| `abs(i)` | 2.8 |
| `floor(x)` | 2.6 |
| `len(xs)` | 3.1 |
| `if type(r) == "record"` | 31.8 |
| `sqrt(x)` (a native call, for comparison) | 50.6 |

The constant arguments of `min`, `max` and `clamp` are a `LoadConst` each,
inside those figures; the `type` row is the call, the load of the string it
is compared with, the comparison and the branch.

**Calls inside a write through a cell.** A write through a `var` cell stays in
place only if nothing between the read and the write could run script code
or reach a cell (`bytecode::cells`, condition 1). The nine builtins above can
do neither, so a call of one may sit in the written value:
`set xs = append(xs, float(i))` is linear. In a *private* cell (a `var` that
no closure captures and that is no `state var`, which no callee can reach;
see "Private cells" in `bytecode::cells`) any call may: `set xs = append(xs,
str(i))`. On a captured or `state` cell any other call closes the window and
the write copies the container; bind the call's result first.

## Frozen data and collection pauses

The collector is a full mark-and-sweep paced by allocation: a collection runs
when the work allocated since the last one reaches twice what a collection
costs (`Heap::should_collect`, `collection_cost`). Two things follow. A
collection's pause is the mark over everything rooted, plus the sweep's walk
over every slot, plus freeing the garbage; and the more live data there is,
the more garbage is allowed to pile up before the next one. A big rooted table
therefore makes every pause longer twice over.

`freeze(v)` ([core/collections builtins](../standard-docs/builtins/collections/typed-and-frozen-builtins.md#freeze)) moves a value into a
frozen generation, and a collection then does no work for it at all:

- the marker stops at a frozen object;
- the sweep does not read a frozen slot. Each slab keeps one bit per slot
  (`Slab::permanent_bits`) and the sweep reads a 64-slot word of it before
  touching the slots, skipping the frozen ones;
- `collection_cost` skips them the same way, so the budget goes back to what
  the rest of the program needs;
- `freeze` itself takes the frozen objects' share out of the budget in force,
  so a table that was built, collected and then frozen does not leave the
  collector waiting for a table's worth of garbage before it runs again.

**One collection, nothing to free** (`cd core && cargo run --release --example
gc_pause`; the table is the only root, three heap objects a record; median
of 31):

| Records | Rooted | Frozen |
|---|---|---|
| 10,000 | 0.18 ms | 0.001 ms |
| 100,000 | 2.28 ms | 0.009 ms |
| 400,000 | 10.15 ms | 0.034 ms |

What is left of the frozen figure is the scan of the bit index, one word for
64 slots: 1/200 to 1/300 of the rooted cost.

**Under allocation** (`./tools/bench-gc-pause.ts`, which runs
`test/benchmarks/micro/gc_rooted_table.ptl`: the same table in a top-level
`let`, then 2,000,000 short-lived records; the collections the build triggers
are subtracted; median of 5):

| Records | Table | Collections | GC total | Pause per collection |
|---|---|---|---|---|
| 10,000 | rooted | 42 | 46 ms | 1.10 ms |
| 10,000 | frozen | 385 | 41 ms | 0.11 ms |
| 100,000 | rooted | 5 | 67 ms | 13.3 ms |
| 100,000 | frozen | 385 | 74 ms | 0.19 ms |

The pause with 100,000 records drops from 13.3 ms to 0.19 ms, and the frozen
runs collect on the same schedule at both sizes (385 collections: the budget
is the floor, as it would be with no table at all).

The frozen pause is not quite the same at the two sizes, and the difference
is not the frozen data. Building each row's name (`"row " ++ str(i)`) leaves
one dead temporary string per row, so the string slab ends up with 100,000
free slots between the frozen ones, and the sweep walks free slots on every
collection (it rebuilds the free list from them). With the name a literal
the 100,000-record frozen run measures 0.12 ms a collection, the same as
10,000. Nothing in this benchmark allocates strings afterwards; a program
that does reuses those slots. Total collection time is about what the
garbage costs to free either way: freezing shortens pauses and does not buy
throughput.

`collection_cost` charges live, unfrozen objects plus a small per-slot walk
cost (`SLOT_WALK_COST`), so the garbage a large budget lets pile up does not
raise the next budget. `heap::tests::steady_garbage_keeps_a_steady_heap` holds
that a steady allocator reaches a steady slot count.

## Enum data reads

A variant value is its tag (`"Kind.park"`, an interned string) and its
payload. What the enum declares about the variant, including its constant
data, is looked up when a field is read, which is what lets a variant kept in
`state` outlive an edit of its enum. That lookup is integer work:

- Lowering numbers every declared variant (`enum_table::EnumLayout`): a
  dense slot, enum by enum in declaration order.
- The stack keeps a table by slot (`enum_table::EnumTable`, `Stack::enums`):
  the tag's interned id, the data record this run's declaration published,
  and per enum the `Kind.all` list. The table roots the tag strings, so a
  tag id found in its index is that variant. The index is an exact
  open-addressing map from id to slot, built when the table is.
- `k.code` probes the index with the tag's id, loads the slot's record and
  reads the field through the `GetField` site's inline cache. The variants
  of one enum declare the same keys and so share a record shape; a site
  that sees every variant still hits.
- A tag the index does not hold is resolved by its text: a variant a host built with a free-form tag, a variant of an enum
  the program no longer declares, a tag longer than the interning limit.
- `Kind.variant` with no payload is built from its slot, with no string
  interned. `Kind.all` is one list per stack, built on the first read. It
  comes from a builtin (`__enum_all`) that is not on the list of builtins
  returning a fresh container, so no in-place rewrite will write through
  it, and a `var` cell does not own a value it was handed: `append(K.all, x)`
  copies.
- One read does get a list of its own: a `K.all` that starts a variable a
  loop or a branch rebinds (`let bag = Piece.all`, then `bag[i] = …` or
  `bag = append(bag, …)` in a loop). The escape analysis marks the read
  (`copies_enum_all`: the builtin call is the init of a phi), the lowering
  sets the call's `in_place` flag, and the VM answers with a copy of the
  shared list. That copy is a fresh root, so the loop rewrites it in place,
  with one allocation for the loop.
  Without this the shared list, not being fresh, would make every iteration
  copy (the Fisher-Yates bag in `examples/games/tetris` is such a loop). The
  mark is a property of the term alone and the lowering copies
  for exactly the marked terms, so the analysis cannot treat a read as
  fresh that runs shared.
- Inside a recording memo scope a read is a dependency on the stack's
  enum-data revision. The first read of a run of reads notes it on the
  general path and the rest stay in the straight-line loop.

`petal bench --iters 30 test/benchmarks/micro/enum_reads.ptl --fn …` (the
command is in the file), minimum of three runs, nanoseconds per read over
the empty loop, optimizer on:

| Read | ns |
|---|---|
| record field `r.code` | 2.2 |
| `k.code`, `k` in a local | 3.8 |
| `K.v.code` | 6.0 |
| payload field `op.dy` | 11.6 |
| `K.all` (eight variants) | 17.1 |
| `k.code` for each `k` in `K.all` | 13.7 |

`K.all` allocates nothing after the first read. It still costs more than a
field read because the builtin's argument, the enum's name, is a string
constant that is interned on every load, as every string literal is.

**Declaring the data.** Where an enum's constant data is static, the
static-value cache keeps it and a run only loads the slots
([Static values](#static-values)). Data that is not static is evaluated by
every run: one record built and one `__enum_data` call per variant. A run that
publishes what the run before published, value for value, swaps the new record
into the slot in the straight-line loop. Data that differs, or that builds an
equal list or record afresh, is compared in depth and moves the revision only
if it changed. To time it, with the cache on and off (`fast-static`):

```bash
cd core && cargo run --release --example rerun_timing -- \
  ../test/benchmarks/micro/enum_decl_data.ptl ../test/benchmarks/micro/enum_decl_plain.ptl
```

A run of the 50-variant enum with three data keys costs 7.6 µs with the cache
off and 2.8 µs with it on, against 2.4 µs for the same enum without data.

**Kept out of line.** The enum cases in the straight-line loop
(`backend/bytecode/vm/fast.rs`) call `#[inline(never)]` helpers. Inlined, they
make every other instruction slower (`life.ptl` and `audio_synth.ptl` by about
20%). Time `test/benchmarks/` after adding a case to that loop.

## A state hit

A `state` declaration whose slot already exists is a hit: the `StateInit`
instruction finds the slot and jumps over the init block. A hit hashes its
key (declaration id plus call path) four times in a run: the probe and the
insert of the per-run touched set, the lookup in the state table, and the
end-of-run sweep that drops untouched slots. Under the standard library's
SipHash those four would be most of the cost, so the state table and the
touched set use their own hasher (`StateHasher` in `core/src/stack.rs`: one
multiply per word and a fold at the end).

`cd core && cargo run --release --example rerun_timing --
../test/benchmarks/micro/state_hit_top.ptl
../test/benchmarks/micro/state_hit_fn.ptl
../test/benchmarks/micro/state_hit_none.ptl` runs each file 20,000 times on
one kept stack. Median, at 200 hits a run: about 49 ns a top-level hit and
144 ns one inside a function. A hit inside a function costs three times
a top-level one because its key has a path: the path is assembled from the
frames on every hit, the key is three words longer to hash and compare, and
it is copied into the touched set.

A top-level slot is not resolved to an index, because the table is a public map
that hosts, `--state-storage`, hot reload's state transfer, `restore_state`, a
fork and the sweep all read and write by key; an index beside it would have to
be kept true through each of them.

## Static values

A host runs the whole script every frame. The static-value cache
(`OptFlags::static_cache`, part of `fast` and `replay`) keeps the values that
depend on no dynamic data on the stack and jumps over the code that builds
them. What is kept and what a reload does to it is in
[Static values and `const(…)`](../standard-docs/language-guide/static-values.md); the classifier,
the lowering, the rules for when the cache is on, and what is not kept are in
[internals/static-values.md](../internals/static-values.md). This section is
about what it saves, what it costs and how to measure both.

**Top-level values.** `cd test/ui-corpus && cargo test --release --test
static_cache -- --ignored --nocapture measure` prints every app of the panel
corpus with the cache off and on (60 frames of the monkey scenario, every
frame run). A frame runs up to 26% fewer instructions, median 5%, and makes
up to 46% fewer allocations, median 22%. Four of its rows:

| App | Top-level slots | Instructions per frame, off | On | Allocations per frame, off | On |
|---|---|---|---|---|---|
| games/snake | 69 | 3,074 | 2,833 (−7.8%) | 152 | 96 (−36.4%) |
| games/memory | 99 | 33,422 | 24,640 (−26.3%) | 1,541 | 894 (−42.0%) |
| productivity/kanban | 45 | 4,031 | 3,815 (−5.4%) | 191 | 139 (−26.9%) |
| dashboards/network-graph | 105 | 655,291 | 653,788 (−0.2%) | 1,145 | 977 (−14.7%) |

The saving is a fixed amount per frame (the tables), so it is a large share
of a small panel and noise in one that simulates or draws a lot. Where a
panel's tables are derived from the screen size, the theme or text
measurement, nothing is kept: those are not static.

A second effect: the memo compares a call's arguments structurally within
a budget of 512 nodes, so a larger table rebuilt every frame makes the call
miss every frame. A kept table is the same object and compares equal at once.

**Values inside function bodies.** A function that builds the same value on
every call builds it once: the `{kind: "none", ml: 0}` a scanner returns for
"nothing here", or a palette entry made by `rgb(0.9, 0.93, 0.96)` once per
pixel. `cd test/ui-corpus && cargo test --release --test static_in_functions --
--ignored --nocapture measure_what` compares the cache without these slots
(`replay-fnstatic`) and with them: about 6% fewer allocations over the corpus,
and about a quarter where a function builds a table per element of something
(`dashboards/server-monitoring`, `productivity/photo-adjust`).

**Under observation.** A host that observes (every Garden panel) keeps the
top-level cache; a skip then costs one hash insert per logged name. Function
bodies keep nothing. `cd garden && cargo test -p garden-script --lib --
--ignored --nocapture measure_static` prints Garden's own panels under
Garden's host, and `measure_observed` in the corpus test above the corpus with
observations on.

**Costs.**

- A recompile classifies the program once and runs the pass
  (`test/benchmarks/harness/reload_timing.rs` prints the time). A reload that
  only moves positions or changes literals classifies nothing.
- A frame pays one test per stretch of static code plus one register write per
  slot that something outside the stretch reads.
- The frame that builds everything (the first, and the one after a reload that
  cleared the table) pays two instructions more per stored value.
- With the cache off the cost is two comparisons per dispatch into the VM and
  one more bit tested in the in-place heap operations, which does not
  measurably move `test/benchmarks/`.

**A script whose host is not here.** A game written for an engine cannot run
under this repository's binary: its dynamic code calls natives nothing here
registers. Its static declarations can, since static code calls only
constant natives. `cd core && cargo run --release --example static_frame --
game.ptl [frames]` runs the static-only build (`petal run --static-only`:
every statement that is not static is jumped over) on one stack with the
cache off and then on, and prints the instructions and allocations of the
first frame and of a later one. The difference between the two later frames
is what the cache takes out of every frame of the real program. What is left
on a later frame is the function declarations (a closure is made on every run)
and the stretches that allocate nothing. `static_survey` counts, without
running anything, the invariant expressions inside function bodies and the
slots they would get.

**What a script would keep.** `PETAL_OPT_STATS=1 PETAL_POLICY=fast petal show
bytecode app.ptl >/dev/null` prints the stretches and the segments they are
cut into, the slots by declaration (and, as `(in NAME)` with a line, the ones
for values inside function bodies), and the root instructions a frame leaves
out. Tables that are written to are never kept (`let by_sec = [0, 0, 0]`
followed by `by_sec[i] = v`). Numbers standing alone are not either: loading
one costs what the check does.

**What a program can tell.** One builtin: `frozen` answers about the heap
object, not the value, so a kept table passed to `freeze` stays frozen
([Static values and `const(…)`](../standard-docs/language-guide/static-values.md#built-once-kept-between-runs)).
A constant string and a payload-free variant behave
the same way. The tests are `freezing_a_kept_value_freezes_it_once`
in `cli/tests/static_cache.rs` and
`freezing_what_a_function_returned_freezes_the_kept_value` in
`core/tests/all/static_in_functions.rs`.

**Record templates.** With the cache on, a record literal whose fields
are mostly static (`{shape: "box", size: 2.0, mass: 5.0, pos: p}`) is
marked at lowering with its holes (`core/src/record_template.rs`; `show bytecode`
prints `template N holes [...]` after the map). The VM keeps the static
fields of the first record a literal builds and tags every record whose
static fields are still those with a template naming them; a field that is
a constant of the program is not compared. Nothing a program can do reads the tag. It
is for hosts: the C bridge decodes a template's static fields once
([retained-scene-output.md](../internals/retained-scene-output.md#l6-binding-time-split-of-option-records)).
`Env::set_record_templates(false)` or `PETAL_RECORD_TEMPLATES=0` builds every
record untagged.

## Text wrap: native vs Petal

Whether `text_wrap` / `wrap_rows` (`core-stdlib/ui/native/src/text.rs`) could be
Petal instead of Rust. Harness: `core-stdlib/ui/native/examples/bench_text_wrap.rs`
(`cargo run --release --example bench_text_wrap` in `core-stdlib/ui/native`); the
Petal side is `wrap_rows_reference` (`core-stdlib/text-layout/src/wrap_reference.ptl`),
which makes one `text_advance` call per word and per run of blanks. Milliseconds,
p50 per frame, gate off, pointer moving, 548 px wrap, a proportional advance
table (November 2026, on a loaded machine; the ratios held across runs):

| chars (rows) | case | `text_area` (native) | wrap native | wrap Petal |
|---|---|---|---|---|
| 1k (15) | no memo / typing | 0.10 | 0.07 | 0.29–0.47 (4–7×) |
| 10k (153) | no memo / typing | 0.21–0.24 | 0.16–0.21 | 11–14 (55–85×) |
| 100k (1500) | no memo / typing | 1.6–1.9 | 1.4–1.6 | 95–101 (60–70×) |

- **The native stays.** A `text_area` on the Petal wrap would cost about
  11 ms a frame at 10k chars and 100 ms at 100k, against 0.2 ms and 1.8 ms.
  Petal is fine for a label or a short field (under 0.5 ms at 1k chars). The
  Petal version is the specification instead, and
  `core-stdlib/ui/native/tests/text_wrap_reference.rs` holds the two to the same
  rows over ~900 cases. Two native quirks it keeps: a paragraph's leading
  blanks make an over-wide first word overflow instead of breaking, and a tab
  is measured as one glyph advance.
- **The memo does not rescue a Petal wrap.** It makes one probe per
  `text_advance` call; past `MAX_SCOPE_DEPS` (8,192) the scope is given up as
  effectful (1,380 such scopes at 10k, 19,500 at 100k).
- **The memo compares a probe's answer under its own budget**
  (`PROBE_COMPARE_BUDGET`), because a long `text_wrap` answer has one record
  per row and would run out of the argument budget every frame.
- **Kerned pairs cost a wrap next to nothing.** Every letter looks up its
  pair with the one before it, in a flat table per face (`PairTable`).
  `--pairs` attaches a font source that answers pairs, and `--native` skips
  the Petal side.
- `text-layout` has no wrap, elision or caret code of its own: it calls
  `text_wrap`, `text_ellipsize` and `text_index_at`, so `ui/text` and it share
  one (native) implementation already.

## Where the remaining headroom is

Measured on `test/benchmarks/spreadsheet.ptl`, which is the formula engine from
`examples/productivity/spreadsheet` recomputing its whole grid:

- **Interpreter dispatch is the dominant cost.** `run_batch` hands each frame
  to `run_straight` (`vm/fast.rs`) first: a
  loop that keeps `ip` and the register file in locals and retires the happy
  path of the hot instructions (constants, moves, jumps, loop steps, number
  arithmetic and comparisons, field and index reads, in-place index writes,
  and `var` cell reads and writes), checking the GC budget only at
  back-edges. Anything else — a call, an allocation, an
  error — stops the loop at that instruction and `step_in` runs it as before.
  A cell access stays in the loop unless an open memo scope has to record it
  (a cell the scope did not create) or the frame gate wants a fingerprint of a
  `state var` before its first mutation of the run. Cutting
  further means retiring fewer instructions (or a JIT), not cheaper dispatch.
- **`Move` is ~20% of instructions** (`petal run --report profile` on
  `spreadsheet.ptl`). They are live phi copies
  around loops — the copy in and the carry out. Register coalescing (giving a
  phi and its sources one register when their live ranges do not interfere)
  is the pass that would remove them.
- **Native calls cost more than their bodies** for cheap builtins: a `PetalCxt`
  is built per call, and arguments are gathered into a vector first, about
  45 to 50 ns in all. The nine trivial builtins do not pay it
  ([Inline builtins](#inline-builtins)); `sqrt`, `sin`, `str`, `slice` and
  every host native do.
- **Memo scopes cost every call.** Opening a scope clones the frame path and
  snapshots the output buffers; most calls in a game loop are small and get
  folded into their parent anyway. So each call site keeps a ledger of what
  replays saved and what scopes cost, and one that does not pay sleeps, with a
  try now and then
  ([memo-scopes.md](../internals/memo-scopes.md), "When it kicks in"). A
  program whose calls never replay runs within a percent or two of
  `--no-memo`: Haven, a simulation of 100 call sites, takes 0.70 s for 30,000
  runs against 0.69 s. `petal run --policy fast --report memo` prints the
  ledger.
- **Memo scopes cost a recursive program most of all.** A record is as large
  as its call path is long, and none of a recursion's records is replayed
  within the run that made them. `petal run` therefore leaves memoization off
  unless a policy is named, and a host that keeps it on is bounded: no scope
  past 96 frames deep, and a table of at most 96 MB of records
  ([memo-scopes.md](../internals/memo-scopes.md), "Bounds"). `fib(30)` peaks at
  6 MB under `petal run` and 129 MB under `--policy fast` (`/usr/bin/time -l`).
  `test/vitest/recursion-memory.test.ts` holds `fib(30)` and the depth-10,000
  case under a memory ceiling.
- **`state` inside a deep recursion is quadratic.** A slot is keyed by its
  call path, so a function that declares `state` and recurses `d` deep keeps
  `d` keys of up to `d` parts, hundreds of megabytes at depth 5,000. `MAX_STATE_CALL_DEPTH` stops path-keyed state at 5,000
  frames for that reason, while calls without it may nest to
  `MAX_CALL_DEPTH` (20,000). Interning paths would fix both this and the size
  of a memo record.

And one that is not the runtime's to fix: the spreadsheet's own `digit_val`
classifies a character by slicing a 10-character string ten times, which is why
`slice` accounts for 83% of its builtin calls. A script's algorithm is still the
biggest lever it has.
