# Petal CLI Reference

The `petal` binary runs programs, checks them without running, tidies source,
dumps each compiler stage (tokens, AST, IR, bytecode), and answers questions
about a program's dataflow.

## Usage

```
petal <command> [options] <file>
petal <command> [options] -e '<code>'
petal <file>                      # same as: petal run <file>
petal help <command>              # the manual page for one command
petal help <topic>                # a guide built into the binary (docs/standard-docs/), e.g. 'sessions', 'language'
petal --version
```

`petal --version` (also `petal version`, `-V`) says what the binary is: the
version, the git commit it was built from with that commit's date, and the
date it was built.

```
$ petal --version
petal 0.1.0 (4d1b86b0c1 2026-10-13, built 2026-10-14)
```

The commit has `-dirty` after it when the build's tree had uncommitted changes
to tracked files, and `-vendored` when the sources were a copy inside another
repository (the commit is then the one its `VENDORED.md` records). If a
`petal` on your `PATH` rejects syntax the documentation shows, check this line
first: an old binary gives no other sign. An embedder reads the same from
`petal::version` (`describe()`, `GIT_COMMIT`, `GIT_DATE`, `BUILD_DATE`).

A first word that is neither a command nor a file is reported as an unknown
command, with the nearest real one when there is one (`petal lintt x.ptl` →
`Did you mean 'petal lint'?`). A word ending in `.ptl`, or naming a file
that exists, is always the `petal <file>` shorthand.

A source-taking command takes exactly one source — one file or one `-e` —
and refuses an option it does not know, rather than reading it as the file:

```
$ petal run app.ptl --iter 3
Unknown option '--iter'
Usage: petal run [<options>] <file>
See 'petal help run'.
```

### Common options

Every command that compiles a program accepts these:

- `-e '<code>'` — read the program from the command line instead of a file.
- `-I <dir>` — add a directory of *packages*. Repeatable. A directory
  holding a `petal.toml`, and each directory directly under one, becomes
  importable by its manifest name (`import bloom/menu`); the directories in
  the `PETAL_PATH` environment variable are searched the same way. It is not
  a place loose files are found: a file is imported relative to the importer
  (`import ./util`), and a bare name is always a package. A file inside a
  package reaches that package by name with no `-I`, and so does a file in
  a project whose `petal.toml` lists the package under `[dependencies]`: the
  nearest `petal.toml` is found by walking up from the file. See
  [Modules and packages](standard-docs/modules/index.md) and
  [`packages`](#packages--show-the-project-and-the-libraries-available).
- With `-e` or stdin there is no importing file, so `import ./x` means
  `x.ptl` in the current directory.

Every command, compiling or not, also takes `--session <name>` (or
`PETAL_SESSION=<name>`): it reads and writes the project through that
[session](#session--explore-changes-without-touching-the-working-tree).

### Environment variables

| Variable | Effect |
|---|---|
| `PETAL_PATH` | Directories to search for packages, as with `-I` |
| `PETAL_HOME` | Replaces `~/.petal`, which holds the package cache (`cache/`) |
| `PETAL_OFFLINE` | `1` forbids fetching git dependencies and on-demand installs |
| `PETAL_SEED` | Seeds the random-number generator, as `run --seed <n>` does. The flag wins |
| `PETAL_POLICY` | The run policy, as `run --policy <name>` does, for every command and every embedder. The flag wins. A value that does not parse is reported on stderr and ignored |
| `PETAL_OPT` | `off`, `none` or `0` is `PETAL_POLICY=baseline` (what `run --no-opt` does). Read only when `PETAL_POLICY` is not set |
| `PETAL_STATIC_AUDIT` | `watch` (or `1`) starts every `Env` of the process under the [static audit](#checking-the-answer---report-static) and prints each finding on stderr |
| `PETAL_STATIC_CHECK` | `1` makes every `Env` check the static values it keeps for function bodies instead of trusting them: each is rebuilt and compared, and a mismatch is printed on stderr as a `static check` line. See [dev/performance.md](dev/performance.md#static-values) |
| `PETAL_SESSION` | Runs every command in the named [session](#session--explore-changes-without-touching-the-working-tree), as `--session <name>` does. The flag wins |
| `PETAL_OPT_STATS` | Set to anything: when a program is lowered, print what the copy-propagation pass changed and the static-value cache's layout on stderr |

The options below name the variable that does the same thing; this table is
the whole list.

### Commands at a glance

| Command | Purpose |
|---------|---------|
| `run` | Execute a program |
| `test` | Run the `test` blocks of files and directories |
| `bench` | Measure what a call of a named function costs |
| `lsp` | Serve the language server over stdio |
| `mcp` | Serve the language tools to coding agents over MCP (stdio) |
| `packages` | Show the project's dependencies and required host interfaces, and the libraries available |
| `doc` | Show the documented public surface of a package, module or file |
| `init` | Start a project: write a `petal.toml` |
| `add` / `remove` | Add or remove a dependency, then install |
| `install` | Fetch the project's dependencies and write `petal.lock` |
| `update` | Re-resolve locked dependencies from their sources |
| `vendor` | Copy the project's git dependencies into `vendor/` |
| `bundle` | Emit a program's packages as one JSON document |
| `fmt` | Rewrite files in the canonical layout |
| `lint` | Check programs without running them, and report code with a better spelling; `--fix` applies it |
| `migrate` | Rewrite old syntax and old imports into the current form |
| `suggest` | Suggest safe refactors for a file |
| `refactor` | Carry out a refactor that changes behaviour |
| `ir-equal` | Compare two files' compiled IR |
| `show <stage>` | Display one stage: `tokens`, `ast`, `ir`, `bytecode`, or `static` (which top-level declarations are static, and why the others are not) |
| `explain` | Run, then show the value chain that produced a term |
| `graph` | Dataflow walk back or forward from one or more terms, or the whole graph as Graphviz DOT |
| `propose-edit` | Propose source edits that change an emitted value |
| `session` | Work in a named overlay of the project instead of the working tree; commit it when ready |

Every command except `lsp`, `mcp`, `fmt`, `migrate`, `refactor` and the package-manager
commands (`init` … `bundle`) accepts `--json` for machine-readable output.

Commands that were renamed say so: `petal show-ir` answers `'petal show-ir' is
now 'petal show ir'` and exits 1.

## Commands

### `run` — Execute a program

```
petal run [options] <file.ptl>
petal run [options] -e '<code>'
petal <file.ptl>
```

Checks the program, then runs it. Output goes to stdout. Exits 1 on error.

`run` starts with the compile check [`lint`](#lint--check-programs-without-running-them) does, and
prints the same findings to stderr. A program with a check **error** is not
run: no line of it executes, whether or not the line at fault would have been
reached, and the command exits 1. Warnings are printed and the program runs.

```
$ petal run -e 'print(1 + 2)'
3
```

`run` provides the core builtins and the builtin packages (`vec2`, `noise`,
`color`, `json`, `io`, `autodiff`) and nothing else. A script that
imports a host's interface — `import ui`, or a package that requires it such
as `bloom` — is refused when it loads, before any line runs, with a message
naming what this host lacks; run it with that host's runner (petal-sdl,
`petal-ui-run`, Garden). [`lint`](#lint--check-programs-without-running-them) checks
such a script without running it.

The nearest `petal.toml` above the file is the script's project: its
`[dependencies]` are importable by their keys with no flag, and a git
dependency the script imports is [installed on
demand](standard-docs/modules/installing.md#install-on-demand).

Options:

- `--json` — stdout is one JSON object and nothing else. What the program
  printed is its `output` field; a failed run adds the error's fields
  `{message, line, column, caused_by[], stack[], phase}`, plus an `errors[]`
  array for front-end failures (see [Error phases](#error-phases)). An error
  found before the run starts is the error object alone. The `observe` and
  `emits` reports add their fields; see [Reports](#reports).
- `--error-format full|bare` — how errors print on stderr. `full` (the
  default) is `Error: <message> [line N, column M]` followed by the source line
  and a caret. `bare` prints only the message, so two sources that differ only
  in layout fail identically (see
  [refactor verification](dev/refactor-verification.md)). Type-checker
  warnings lose their position line and snippet too. A line number quoted
  inside a message's own prose (`written on line 775`) is part of the
  message and stays. `--json` output is unaffected.
- `--ir` — load `<file>` as JSON IR (the output of `show ir --json`) instead of
  source. Use `-` to read from stdin:
  `petal show ir --json -e 'print(42)' | petal run --ir -`.
- `--seed <n>` — seed the random-number generator, so `random`, `random_int`
  and `choose` replay identically. Decimal or `0x`-hex. Without it the seed
  comes from the clock, so even two runs of the same file differ.
  `PETAL_SEED=<n>` does the same for every command; the flag wins when both
  are set. An embedder calls `Env::set_seed(n)` once before the first run; the
  stream then advances across runs, and a fork copies it.
- `--policy <name>` — run under a named run policy: `fast`, `baseline`,
  `explain` or `replay`, optionally followed by modifiers: `+` or `-` and one
  of `memo`, `gate`, `opt`, `static`, `fnstatic`, `intrinsics` (`fast-memo`,
  `replay-static`). Without the flag (and without `PETAL_POLICY`), `run` uses
  `fast-memo-static`, because a script that runs once has no later run to
  replay a memoized call or reuse a kept value in. Output must be identical
  under every policy. `PETAL_POLICY=<name>` does the same for every command
  and embedder; the flag wins. What each name and modifier switches is in
  [Run policies](internals/run-policies.md).
- `--no-opt` — same as `--policy baseline`. `PETAL_OPT=off` does the same.
- `--runs <n>` — run the script `n` times on one stack, each from the top, the
  way a host runs it every frame: `state`, memo records and static values
  carry from one run to the next, and the default policy is then the host's
  `fast`. The first run that fails ends the session. `petal run --runs 2
  --policy replay f.ptl` against `--policy replay-static` is the static-value
  cache on against off, and against `--policy replay-fnstatic` it is the
  cache with and without the values it keeps inside function bodies. A static value the cache could not keep (one that
  holds a function, a `var` cell or a host handle) is
  rebuilt on every run, and `petal run` says which on stderr, once:
  `warning: const ICONS (app.ptl:12) holds a host handle, which cannot be
  kept between runs, so it is rebuilt on every run`.
- `--state-storage <file>` — keep `state` between runs in `<file>`. See
  [State between runs](#state-between-runs).

#### State between runs

A `state` value lasts as long as the host that runs the script keeps it
([Inline state: the `state` keyword](standard-docs/language-guide/inline-state.md#interaction-with-control-flow)). A
frame-loop host (petal-sdl, Garden) runs the script again every frame and keeps
its state from frame to frame. `petal run` is one run in one process, so by
default every invocation starts from the initial values:

```
$ cat counter.ptl
state hits = 0
hits += 1
print(hits)
$ petal run counter.ptl
warning: this script declares `state` (`hits`), and 'petal run' does not keep state between runs: every run starts from the initial values. Re-run with --state-storage <file> to save state to a file and load it on the next run.
1
```

The warning goes to stderr, whenever the script declares any `state` and
`--state-storage` was not given. With the flag, every state value is loaded
from the file before the run and saved to it after:

```
$ petal run --state-storage counter.json counter.ptl
1
$ petal run --state-storage counter.json counter.ptl
2
```

The file is created if it does not exist, and a missing or empty file is a
first run. It holds every slot: top-level state, and the slots a declaration
inside a function or a loop owns (one per call path). It
is JSON:

```json
{
  "format": "petal-state",
  "slots": [
    {
      "key": "28008301391528919",
      "name": "hits",
      "value": 2
    }
  ],
  "version": 1
}
```

`key` is the declaration's id and identifies the slot; `name` is for reading. A
slot reached through calls or loops also has a `path`. A top-level slot may be
written by hand with only `name` and `value`. Values that JSON has no spelling
for are objects tagged `"$petal"`: enum variants, class instances, records
whose fields are not in sorted order, `vec2`/`vec3`, f64 arrays, and
non-finite floats.

- **A value that cannot be stored** — a function, a host handle (a `query`
  pending answer is one), a UI element, or a list or record holding one — is
  left out with a warning naming the `state`. That declaration starts from its initial value on
  the next run.
- **A file that cannot be used** stops the command before the script runs
  (exit 1, phase `state-storage` under `--json`) and is left as it was: it is
  not valid JSON, not a state storage file, a version this `petal` does not
  read, or none of the state in it is declared by this script (it was written
  by a different script).
- **State the script no longer declares** — a renamed or deleted `state` —
  is not loaded and is dropped from the file on save, with a warning, as long
  as some other slot in the file still belongs to the script.
- **A run that fails** does not write the file, so it keeps what the last
  successful run left.

A slot is matched by the same ids a hot reload uses, so the edits that keep
state across a reload keep it across runs, and the ones that drop it there
(renaming the variable, its enclosing function or its module) drop it here.

Under a [session](#session--explore-changes-without-touching-the-working-tree)
state carries without `--state-storage`: the run loads the session's state
called `--state <name>` (`default` when absent) and saves it after a run that
finished. A frozen state is loaded and never saved, so every run replays
from it. `--no-state` runs from the initial values and saves nothing, and
`--state-storage <file>` still names a file, which is read and written
through the session. A script with no `state` saves nothing.

Tracing and inspection options:

- `--record-trace <path>` — write the full execution trace to `<path>` as JSON
  after the run.
- `--report <name>[,<name>…]` — report on the run after it ends. Repeatable.
  The reports are `observe`, `emits`, `profile`, `profile:<us>`, `dups`,
  `effects` and `static`: see [Reports](#reports).
- `--static-only` — evaluate only the top-level statements that are static,
  under the `static` report's audit. See
  [Checking the answer](#checking-the-answer---report-static).

#### Reports

`--report` takes one name or a comma-separated list. `observe` and `emits`
print to stdout, after the program's own output; the others print to stderr.

With `--json`, stdout is one JSON object, and what the program printed goes in
its `output` field instead of ahead of it:

```
$ petal run --json --report observe -e 'print("hi"); let a = 2'
{
  "output": "hi\n",
  "observations": {
    "a": 2
  }
}
```

`observations` is the `observe` report and `channels` the `emits` one, each
present when asked for. A failed run adds the fields of its
[error object](#error-phases) (`"error": true`, `message`, …).

**`observe`** dumps the last value bound to every named
variable. Names are function-qualified: a `b` inside `fn f` is `f.b`, so it
does not collide with a top-level `b`. One slot per binding, last write wins,
so a loop variable reports its final value, and a function's local reports
its last call. Nesting composes (`outer.inner.x`), and an anonymous function
contributes `fn<id>`. Only function bodies qualify a name: a `let` inside a
top-level `if` reads as its bare name. A binding that never executed is
absent, not `nil`, so "the `else` arm did not run" and "the `else` arm bound
nil" stay different. The prelude's bindings (the core prelude's and a host's)
are left out; a module the program imports itself is listed.

```
$ petal run --report observe -e 'let a = 1
fn f(y)
  let b = y * 2
  b
end
print(f(a))'
2

Observed values (3):
  a   = 1
  f   = "<function>"
  f.b = 2
```

The dump is printed even when the run fails, since the values bound before
the error are the point. A failing run still exits 1. Where observation sits among the other provenance tools is
in [features/provenance.md](features/provenance.md#reading-values-without-a-query-observation).

**`emits`** attributes every buffered emit (`push_output`, draw
commands) to the call that produced it, and dump the values with their call
sites and per-argument edit info after the run. With `--json` the report is
`channels`, `{<name>: [emit, ...]}`, each emit
`{index, value, term, callee, span, args}` and each argument
`{index, kind, value, span, editable_span}`, where `kind` is `literal` (the
argument is a literal in the call), `binding` (a name that resolves to a
literal elsewhere, which other calls may read) or `computed`, and `value` is
the literal's value or `null`. `index` within a channel is the emit address
`propose-edit --emit` takes. For a single run (no `--runs`, no
`--state-storage`), each emit also carries `key` (the
`{chain_hash, path_hash, occurrence}` that `propose-edit` matches
emits by) and `native_args` (the raw arguments the emitting native was
handed), taken from a speculative baseline run that changes nothing; the
text form prints them as `native args: [...]`. This is the observing half of
[`propose-edit`](#propose-edit--propose-source-edits-that-change-an-emitted-value);
see [features/direct-manipulation.md](features/direct-manipulation.md).

**`profile`** counts instructions, builtin calls and collections during the
run, from its first instruction: the opcode and builtin histograms,
instructions per function, native time by native and **by calling line**, the
**native calls of a microsecond or longer** by calling line, and **heap
allocations by line**. `profile:<us>` moves the threshold of the slow-call
list to `<us>` microseconds. See
[performance.md](dev/performance.md#the-measurement-loop).

**`dups`** counts copy-on-write duplications and heap allocations. Works in
any build.

**`effects`** watches what every native does during the run and reports each
one whose behaviour differs from the effect row it declared when it was
registered: under-declared (a bug) or over-declared. See
[Catching it with the effect audit](usage/ffi.md#catching-it-with-the-effect-audit),
and [dev/native-effects.md](dev/native-effects.md) for the rows and the other
tools that check them.

**`static`** watches the dynamic inputs while each top-level term that
[`show static`](#show-static--static-declarations) calls static is evaluated,
reports every one touched, and exits 1 if there was one. See
[Checking the answer](#checking-the-answer---report-static).

Until 2026-12-12 these were separate flags: `--observe`, `--trace-emits`,
`--profile`, `--profile-slow <us>`, `--dup-stats`, `--effect-audit` and
`--static-audit`. Each now names its replacement and exits 1.

### `bench` — What a call of a function costs

```
petal bench --fn <name> [--fn <name>]... [--iters <n>] [--seed <n>] [--json] <file.ptl>
```

Runs the file the way `run` does, repeatedly, and reports what one call of
each named function cost, over the calls the script itself makes. Where
`run --report profile` describes a whole run, `bench` answers "how expensive is
`step`?".

```
$ petal bench test/benchmarks/life.ptl --fn step
bench test/benchmarks/life.ptl
  opt       44 runs      20.146 ms/run       3,913,944 instructions/run   0.861042 ms to lower  (policy fast)
  no-opt    36 runs      25.991 ms/run       6,393,899 instructions/run   0.055416 ms to lower  (policy baseline+memo+gate)
  timing costs about 48 ns per timed call (each call of a benched function, and each
  user function it calls directly); that is inside the times below, not subtracted

fn step  line 26
                                    opt         no-opt   opt vs no-opt
  calls/run                          40             40
  instructions/call            97,663.6      159,557.6   -38.8%
    self                          5,403         10,345   -47.8%
  ms/call                      0.501205       0.645980   -22.4%
    min                        0.428584       0.558084   -23.2%
    median                     0.471666       0.603958   -21.9%
    p95                        0.645833       0.888792   -27.3%
    self                       0.143209       0.192124   -25.5%
  allocations/call                   17            289   -94.1%
  copies/call                         0            272   -100.0%
    bytes copied/call                 0         48,960   -100.0%
  collections/call                    0         0.0500
    gc ms/call                 0.000000       0.009922
```

How to read it:

- **Two measurements.** Everything is measured with the optimizer on (`opt`,
  the `fast` policy a host that runs a script every frame uses; a plain `run`
  uses `fast-memo-static`, so its calls are never memoized where these may be) and
  again with it off (`no-opt`); the last
  column is the optimized figure relative to the unoptimized one. Only the
  optimizer differs between the two: memoization and the rest of the
  [run policy](internals/run-policies.md) are the same on both sides, which is why
  the second policy reads `baseline+memo+gate` rather than `baseline`. The
  rest of the policy follows `PETAL_POLICY` as it does for `run`, except that
  an environment that turns the optimizer off (`PETAL_OPT=off`,
  `PETAL_POLICY=baseline`) still gets an optimized `opt` side.
- **Inclusive and self.** The headline figure of each pair is *inclusive*: the
  function and everything it calls. `self` leaves out the user functions it
  calls; builtins it calls stay in. Allocations, copies and collections are
  inclusive.
- **Recursion.** For a recursive function the inclusive figures are per
  *outermost* call (a call made while no other call of the same function is on
  the stack), so the calls underneath are counted once, and an extra
  `outermost/run` row appears. The self figures are per call, recursive ones
  included.
- **ms/call** is the mean; `min`, `median` and `p95` are over individual calls
  (over a random sample of 65,536 of them once there are more, which the report
  says).
- **copies/call** counts copy-on-write duplications of a list, record or f64
  array: the cost of a value being immutable, and what the optimizer's in-place
  updates remove. **allocations/call** counts new heap objects of every kind.
  **collections/call** and **gc ms/call** are the garbage collections that ran
  during a call; their time is inside `ms/call`.
- **ms to lower** is the time spent lowering the program to bytecode, which is
  where the optimizer's passes run. It is a one-time cost per program, kept out
  of `ms/run`.

The file is run once as a warm-up and then until about one second has passed,
for each of the two measurements; `--iters <n>` runs it exactly `n` times
instead. Every run starts from scratch, with empty `state`, as a separate
`petal run` would. The script's own output is not printed. A run that fails
ends the command with the error (exit 1) and no report. `--seed <n>` seeds
every run's PRNG, for a script whose calls depend on `random()`.

`--fn` takes a function's name as written in the source, wherever it is
declared: at the top level, nested in another function, or in an imported
module (reported with its `file:line`). A bare method name selects that method
on every class (`--fn area`); `--fn Rect.area` selects one. Functions that
share a name are reported separately. A name that matches nothing is an error
that lists the functions there are; a function that exists and is never called
gets a `never called` row.

Timing is not free: each call of a benched function, and each user function it
calls directly, costs two clock reads (about 50 ns together on an Apple
M-series machine; the report prints the figure it measured). That time is
inside the reported milliseconds, so a function a few instructions long reads
as mostly overhead, and the clock's own resolution (about 42 ns on macOS)
shows as a `min` of zero. The instruction, allocation and copy counts are
exact regardless, and the instructions do not change: a benched run executes
on the same dispatch loop as an ordinary one.

`bench` runs what `run` runs, which is the core host. A script written for
another host (a petal-ui panel, a Garden pane) needs that host's own runner:
see `bench_panel` in [dev/performance.md](dev/performance.md). To bench a
library such a script uses, write a small console driver that imports it and
calls the function.

With `--json` the report is one object (this one is from a separate run of
the same command, so its timings differ a little from the text above):

```json
{
  "file": "test/benchmarks/life.ptl",
  "host": "core",
  "runs": {
    "opt":    { "policy": "fast", "runs": 40,
                "ms_per_run": { "min": 19.459542, "median": 19.89675 },
                "lower_ms": 0.857792, "instructions_per_run": 3913944 },
    "no_opt": { "policy": "baseline+memo+gate", "runs": 37,
                "ms_per_run": { "min": 24.884959, "median": 25.342167 },
                "lower_ms": 0.052, "instructions_per_run": 6393899 }
  },
  "timer_overhead_ns": 48.2,
  "functions": [
    {
      "name": "step", "query": "step", "file": null, "line": 26,
      "opt": {
        "calls": 1600, "calls_per_run": 40.0, "outermost_calls": 1600, "replayed_calls": 0,
        "instructions_per_call": { "inclusive": 97663.6, "self": 5403.0,
                                   "min": 97343, "max": 100855 },
        "ms_per_call": { "inclusive": 0.548808, "self": 0.14145, "min": 0.45125,
                         "median": 0.470334, "p95": 0.818083, "max": 11.928625,
                         "percentiles_sampled": false },
        "allocations_per_call": 17.0, "copies_per_call": 0.0, "copied_bytes_per_call": 0.0,
        "gc_collections_per_call": 0.0, "gc_ms_per_call": 0.0
      },
      "no_opt": { "...": "the same fields" },
      "delta_pct": { "instructions_per_call": -38.791, "ms_per_call": -13.785,
                     "allocations_per_call": -94.118, "copies_per_call": -100.0 }
    }
  ]
}
```

The 11.9 ms `max` against a 0.47 ms median is one call the OS interrupted: it
is why the report leads with min, median and p95 rather than the mean alone.

`line` is the line the function is declared on, and `file` is null for a
function in the entry file. `calls` is the total over all
measured runs. Every per-call value is null for a function that was never
called, and a `delta_pct` entry is null when either side is missing or the
unoptimized figure is zero. `replayed_calls` counts calls the memo replayed
from a record instead of running; they are in no other figure. Errors are the
usual JSON error object, with `"phase": "bench"` for a bad `--fn`.

### `lint` — Check programs without running them

```
petal lint [<options>] [<path>...]          # walk the paths (default .)
petal lint --single-file [<options>] <file> # one file, as its own program
petal lint [<options>] -e '<code>'          # one snippet
petal lint --ir [--json] <file.json>        # JSON IR: the compile check only
petal lint --rules                          # list the rules

<options>: [--fix [--verify[=ir|strict]]] [--json] [--strict | --lenient]
           [--rules-include=<r,...>] [--rules-exclude=<r,...>]
           [--error-format full|bare] [-I <dir>]...
```

The one command that asks whether code is right without running it. Every
`.ptl` file under the given paths (dot-directories, `node_modules` and `target`
skipped) is linted in two stages:

1. **The compile check.** The program is lexed, parsed, compiled, type-checked
   and lowered to bytecode, exactly as [`run`](#run--execute-a-program) does
   before it starts, and stops there. An **error** is a line that fails
   whenever it runs; anything else the compile finds is a **warning** (see
   [Errors and warnings](#errors-and-warnings)). They print to stderr with a
   source caret.
2. **The rules.** Named rules over the file's text, each a spelling with a
   better one, most with a fix (see [Rules](#rules)). One line per finding on
   stdout: `file:line:column: rule: message`.

**Exit status.** 1 when any program does not compile or lower, has a check
error, or a file cannot be read or linted; 0 otherwise. Warnings and rule
findings are reported and pass, so plain `petal lint` is the cheap gate for
editors and CI; `--strict` fails on them too. `--fix --verify` that cannot
prove a rewrite exits 3.

```
$ petal lint
==> ./bad.ptl <==
error: undefined variable `nope`
 --> [line 2, column 7]
  |
2 | print(nope + y)
  |       ^^^^
1 error found by check
./bad.ptl:1:1: prefer-let: `var y` is never shared with a nested function; declare it with `let`
==> ./main.ptl <==
warning: type mismatch: `x` declared `int` but assigned `string`
 --> [level.ptl line 2, column 16]
  |
2 |   let x: int = "s"
  |                ^^^
found 1 problem(s) in 1 file(s); run `petal lint --fix` to fix them
check failed for 1 of 2 program(s): ./bad.ptl
```

**Modules.** A walked file that another walked file imports is a module: it is
checked as part of the programs that import it — whose report includes what
is found in it, as `main.ptl`'s report above includes `level.ptl`'s warning —
and not again on its own. The rules still run over it. A walk heads each
file's compile-check output `==> <file> <==` (a file with nothing to say
prints nothing) and ends with a line naming the programs that failed.

**One file.** `--single-file <file>` lints exactly that file as its own
program, whether or not something imports it: no walk, no headers, and the
`--json` shape of a single file. `-` (stdin) and `-e` are linted the same way.
A passing single-file lint also prints which host interfaces the program
needs (below).

Options:

- `--json` — print one object. For one file: `{"ok", "warnings", "findings"}`,
  plus `requires` when the packages state any. Each `warnings` entry is a
  compile-check finding, `{message, severity, line, column, file}`, where
  `severity` is `"warning"` or `"error"` and `file` is `null` for the file
  itself; each `findings` entry is a rule's, `{file, line, column, rule,
  message, fixable, fixed}`. `ok` is `false` when the program has an error.
  A program that does not compile or lower is the error object
  `{error, phase, message, line, column, errors, ...}` (see
  [Error phases](#error-phases)) with `ok: false` and `findings` added. Over a
  walk: `{"ok", "files": [...]}`, each entry one file's object plus its
  `"file"`; a module's entry has `"module": true` and no `warnings`.
- `--strict` — exit 1 on warnings and rule findings too. After `--fix`, a
  finding that was fixed no longer counts.
- `--lenient` — report check errors but exit 0 unless a program fails to
  compile or lower. For a sweep that only asks "does this compile?" over
  scripts written for several hosts.
- `--single-file` — lint one file as its own program (above).
- `--ir` — check `<file>` as JSON IR instead of source; `-` reads stdin, as
  with `run --ir`. The IR is validated, then lowered, so a third-party IR
  emitter can be checked without running its output:
  `emit-my-ir | petal lint --json --ir -`. A load failure is reported with
  `"phase": "parse"`; IR that loads but cannot be lowered gets
  `"phase": "lower"`. Only the compile check runs: there is no source for the
  rules. Implies `--single-file`.
- `--fix` — apply the rules' fixes in place (with `-e`, print the fixed
  code). See [Rules](#rules).
- `--verify[=ir|strict]` — prove a rewrite before writing it; see
  [`--verify`](#--verify--prove-the-rewrite).
- `--rules-include=<rule>,...` / `--rules-exclude=<rule>,...` — run only these
  rules, or all but these. An empty list (`--rules-include=`) runs none: the
  compile check alone.
- `--rules-enable=<rule>,...` — run these opt-in rules as well as the others
  (`--rules-enable=undocumented-pub`). A project can do the same in its
  `petal.toml`, for every file under it:

  ```toml
  [lint]
  enable = ["undocumented-pub"]
  ```

  The manifest's list is not read when `--rules-include` names the rules.
- `--error-format full|bare` — as on [`run`](#run--execute-a-program).

#### Which names exist

No host is consulted. A name exists
because the file declares it, an import binds it, or it is a `core`/`std`
builtin. The domain builtins (`noise`, `vec2`, `hsv`, `json_parse`, …)
are behind imports of their own (`import noise`, `import vec2`, …; see
[Builtins](standard-docs/builtins/index.md#which-builtins-need-an-import)); an unimported one is
an error that names the import to add. A script written for a host imports the host's **interface package**,
whose `native fn` declarations ([usage/ffi.md](usage/ffi.md#native-interfaces-native-fn))
make each native known, with its parameters, whether or not this process
registers it:

| The script is for | It writes | `lint` finds the package |
| --- | --- | --- |
| any petal-ui host | `import ui` | bundled in the binary |
| a host with only petal-ui's input half | `import ui/input` | bundled |
| the bloom / text_layout / glsl libraries | `import bloom`, … | bundled |
| a Garden panel | `import ui`, `import garden` | a path dependency in the project's `petal.toml`, or `-I garden/garden-script/packages` |
| Garden's config host (`init.ptl`) | `import garden_config` | the same |
| petal-desktop-sdl's extras | `import sdl` | a path dependency, or `-I integrations/petal-desktop-sdl/packages` |
| your own host | `import <its package>` | `<name> = { path = "…" }` under `[dependencies]`, or `-I <the directory holding it>` |

`lint` finds the nearest `petal.toml` by walking up from the script, as every
command that compiles does, so inside a project no flag is needed. The
example trees in this repository carry such a manifest (`examples/petal.toml`
and others), which is why `petal lint examples/games/flappy/app.ptl` resolves
`import garden` by itself.

A script written for a host that puts names in scope without an import (it
binds its interface as an implicit prelude, or joins library files ahead of
each script into one program) is checked as that host compiles it when its
project's `petal.toml` has a [`[host]`](standard-docs/modules/manifest.md#host) section, the same
way `petal lsp` analyzes it: `imports` are bound like the core prelude `std`,
and the `prelude` files are joined ahead of the script (a script that is one
of them sees only the files listed before it). Findings keep the script's own
lines and snippets; one in a prelude file is left to the check of that file,
and a prelude file that does not compile is named in the error
(`lib/theme.ptl: … [line 4, column 3]`). A prelude file that cannot be read
is a `warning:` line. `-e`, stdin and `--ir` read no `[host]`.

When the packages a script loads state `[requires]`, a passing single-file `lint` ends
with one line naming them — `requires host interfaces: ui >=0.1 (bloom)` —
and `--json` carries a `requires` array of `{interface, version, package}`.
`lint` never fails on them; a run in a host that does not provide one does
([Packages and the manifest](standard-docs/modules/manifest.md#requires)).

`lint` and `run` agree on every script: `run` begins with the same check and
does not start a program that fails it (`run` reads no `[host]`: a host
script runs in its host). The one thing `run` adds is linking.
`lint` never links, so a script that imports `ui` checks clean; `petal run`
of it stops after the check, before any line runs, because `run` registers the
core builtins only:

```
$ petal run -e 'import ui
clear(0, 0, 0)'
Error: module 'ui/input' needs native fns this host does not register: mouse_x, mouse_y, hovered, mouse_down, +14 more; module 'ui/_base' needs native fns this host does not register: clear, draw_rect, text_width, text_metrics, +7 more; module 'ui/_native' needs native fns this host does not register: draw_image, draw_rect_rounded, draw_rect_outline, draw_line, +39 more — the program cannot run here; run it with a host that provides them (`ui` is the petal-ui interface: use a petal-ui runner such as petal-sdl; `petal run` provides the core builtins only)
```

A UI script runs in a petal-ui runner such as `petal-sdl`
([usage/building-apps.md](usage/building-apps.md)). A script that uses petal-ui names with
no `import ui` gets the line from
[`petal migrate`](#migrate--rewrite-old-syntax) (its `old-imports` migration).

#### Errors and warnings

Compiling runs the optional type checker (see
[Type Annotations](standard-docs/language-guide/types.md#type-annotations)) and a few lints. Their
findings never stop the program from compiling or running; they print to
stderr with a source caret, or appear in the `warnings` array with `--json`.
Each has a severity.

An **error** is a line that fails whenever it runs, so `lint` exits 1 on it:

- a call to, or read of, a name that nothing defines
  (`unknown function \`frob\``, `undefined variable \`nope\``) — it would
  fail with `Unknown function` or `Undefined variable`;
- a qualifier read as a value, or a member a module does not export
  (`'hud' is a module, not a value`, `module './hud' has no export 'nope'`);
- a call whose argument count no overload accepts (`f(1)` where every `f`
  takes two arguments) — for a function a plain import bound, counted
  against the module the name resolved to;
- a call to a builtin or a host native with a count its `native fn`
  declaration does not take (`len(1, 2)`, `mouse_x(3)`); a native declared
  with a rest parameter takes any count above its fixed ones;
- method syntax on a plain value (a number, a string, a list, a vector)
  that needs a packaged builtin the file has not imported (`v.normalize()` with no
  `import vec2`);
- a named argument no parameter has, or one that fills a slot twice — on a
  `fn`, or on a builtin, which is checked against the parameter names it
  declares (`clamp(v, low: 0, hi: 1)` is `clamp() has no parameter named
  'low'`);
- a required parameter left without a value, and a call that more than one
  overload's default parameter values could accept;
- a named argument to a builtin that declares none (`print(1, sep: 2)`);
- a `state` declaration that a callback of `filter`, `reduce`, `sort`,
  `any`, `all` or `find`, or the `key:` function of `map` or `forEach`, is
  sure to reach: a lambda or a named function passed to one that declares
  `state`, itself or through the functions it calls, also through a std
  helper such as `count`
  (`` `state n` cannot be used inside a callback of `filter` … [state-in-callback] ``).
  It would fail when the callback runs
  ([Inline state: the `state` keyword](standard-docs/language-guide/inline-state.md#callbacks-of-map-and-friends)).
  A callback of `map`, `forEach` or `sort_by` keeps its state per element
  and is not reported.
  A callback passed through a parameter or a `var`, and `state` reached only
  under an `if`, a `match`, a loop or after an early `return`, are left to
  that runtime error.

A host native is held to the parameter names and counts its interface
package declares, like a builtin.

`petal run` refuses every one of these before the first line runs, whether or
not the line would have been reached: it prints what `lint`'s compile check prints, then
`N errors found by check; the program was not run`, and exits 1. With `--json`
the error object has `"phase": "check"` and one `errors` entry per finding.

```
$ petal lint -e 'print(nope)'
error: undefined variable `nope`
 --> [line 1, column 7]
  |
1 | print(nope)
  |       ^^^^
1 error found by check
$ echo $?
1
```

An unknown-name error on a host's name means the script does not import the
host's interface package (or `lint` was not given the `-I` that finds it).
`run` reports these the same way and does not start the program.

Everything else is a **warning**, and does not change the exit code unless
`--strict` is set:

```
$ petal lint -e 'let x: int = "s"'
warning: type mismatch: `x` declared `int` but assigned `string`
 --> [line 1, column 14]
  |
1 | let x: int = "s"
  |              ^^^
$ echo $?
0
```

The same channel carries a few warnings that are not about types: a discarded
pure call (`push(xs, x)` whose result is thrown away), a function that captures
a module `state` rebound below it, a call to a declaration further down the
file that could not be hoisted (the rules are in
[Declaration order](standard-docs/syntax/declaration-order.md#when-a-fn-is-not-hoisted)), and a key name written as a literal that is
not one (`key_pressed("enter")`, which is always false: `did you mean
"return"?`; the names are in [the `ui` reference](../core-stdlib/ui/docs/reference.md#key_down)).

#### Error phases

Every `--json` error object carries a `phase` naming the stage that rejected
the program:

| `phase` | Meaning |
| --- | --- |
| `lex` | Tokenizing failed — an unterminated string, an unexpected character, a bad color literal. |
| `parse` | The tokens are not a valid program — a missing `=`, an unclosed construct, an unexpected token. |
| `module` | An `import` could not be resolved, or the imports form a cycle. |
| `compile` | The program parses but is not well-formed — writing a `var` with `=`, assigning to a binding from an outer function, importing a name a module does not export. |
| `check` | The program compiled, and the check found an error: a line that fails whenever it runs (`run` only; `lint` reports these in `warnings` with `"ok": false`). |
| `lower` | The term graph could not be lowered to bytecode. |
| `link` | The program needs a host interface or a native this host does not provide (`run` only). |
| `runtime` | The program compiled and ran, and failed during execution (`run` only). |
| `state-storage` | The `--state-storage` file could not be loaded or written (`run` only). |

`message` is the whole human-readable error and `line`/`column` locate its last
diagnostic. Front-end failures also carry `errors`, one entry per diagnostic;
the compiler reports every error it finds, not only the last:

```
$ petal lint --json -e 'var x = 1
x = 2'
{
  "ok": false,
  "error": true,
  "phase": "compile",
  "message": "`x` is a `var`; use `set x = ...` to write it",
  "line": 2,
  "column": 1,
  "errors": [
    {
      "message": "`x` is a `var`; use `set x = ...` to write it",
      "line": 2,
      "column": 1,
      "file": null
    }
  ],
  "findings": []
}
```

Each entry's `message` has no position suffix; `file` is the module's display
name, or `null` for the entry file.

#### Rules

```
$ petal lint app.ptl
app.ptl:12:3: prefer-let: `var n` is never shared with a nested function; declare it with `let`
app.ptl:14:5: prefer-compound-assign: `n = n + …` can be written `n += …`
found 2 problem(s) in 1 file(s); run `petal lint --fix` to fix them
```

Shaped like `deno lint`: each finding names its rule, and most rules have a
fix. A rule that cannot show its rewrite to be the same program reports the
site and leaves it (the "Fix" column says when), and some rules only report.
`--fix` applies what has a fix and prints what is left; `--json` gives each
finding a `fixable` field. `petal lint --rules` lists them.

| Rule | Finds | Fix |
|---|---|---|
| `missing-import` | a name nothing in the file provides, which exactly one available package exports ([Missing imports](#missing-imports)) | adds `import <package>` after the imports already there |
| `prefer-let` | a `var` whose every read and write stays in its function | `var` → `let`, `set x = …` → `x = …`, `get x` → `x` |
| `no-redundant-cast` | `int(n)` where `n` is provably an `int` (likewise `float`, `str`); and `float(n)` on a proven `int` or `num` that is an operand of `+ - * / %` whose other operand is a proven `float`, since that arithmetic converts `n` the same way (`float(i) * 0.5`) | delete the call; parentheses follow the slot (`2 * int(a + 1)` → `2 * (a + 1)`). Of `float(a) / float(b)` only the left cast goes, and a cast beside an `int` operand always stays: `/` on two ints truncates |
| `prefer-match` | an `if`/`else if` chain testing one subject against string, bool or nil literals | rewrite as a `match` |
| `prefer-repeat` | a `for` over `range(n)` / `range(0, n)` whose whole body appends one string literal (or `string` parameter) to an accumulator that starts as a string | `x ++= repeat(s, n)` — the loop copies `x` on every pass |
| `prefer-field-set` | `set X = {...get X, f: v}` (or `X = {...X, f: v}`): the whole record is copied to change a field | `set X.f = v`, one write per field. Applied where the file shows `X` to hold a plain record (declared once, with a record literal, and only ever assigned record literals): spreading `nil` gives a record where a field write to `nil` fails. Several fields are split only when no value calls anything or reads `X`. Otherwise reported |
| `prefer-compound-assign` | `x = x op e` for an operator with a compound form; also a field or element written twice, `set xs[i] = get xs[i] + d`, `r.n = r.n * 2`, where the place is names, literals and operators only | `x op= e`, `set xs[i] += d` |
| `neg-zero-sub` | `0 - x` and `0.0 - x` | `-x` where the zero is `0` and `x` is a proven `int`. Otherwise reported: `0.0 - 0.0` is `0.0` and `-0.0` is not (`atan2` and a division tell them apart), and `0.0 - n` makes a float of an int |
| `prefer-any` | `len(filter(xs, p)) > 0` (also `!= 0`, `>= 1`; and `== 0`, `< 1`, `<= 0` for `!any`) | `any(xs, p)`, which stops at the first match. Applied where `p` is a lambda written in place whose body is one expression with no call but to pure builtins; otherwise reported, since `any` does not call `p` on the rest. (A pure body can still raise on a later element, such as `x.v` of an int: the fixed program then finishes where the old one raised, never the reverse.) |
| `prefer-color-arg` | a `ui` draw call with its flat colour form spelled `E.r, E.g, E.b` of one expression `E` that is names, literals and field or index reads (`clear(BG.r, BG.g, BG.b)`, `draw_line(x1, y1, x2, y2, c.r, c.g, c.b, 200)`). Covers `clear`, `draw_rect`, `draw_rect_rounded`, `draw_rect_outline`, `draw_rect_rounded_outline`, `draw_line`, `draw_circle`, `draw_circle_outline`, `draw_ellipse`, `draw_ellipse_outline`, `fill_arc`, `fill_triangle`, `fill_poly`, `fill_polygon`, `fill_fan`, `draw_polyline`, `draw_polygon_outline` and `draw_text`; not in a file that declares or imports its own function of that name | `clear(BG)`, `draw_line(x1, y1, x2, y2, c, 200)`: each call's colour form reads the same three channels |
| `vary-sensitivity` | `vary(st, paths, {…, sensitivity: …})` in a file that imports `ui/drag` or `ui`: the option was removed and the key is ignored | delete the key, and the options argument when it was the only field |
| `dead-alias` | `let a = v` in a function, where `v` is a parameter or a local of that function that is not written from there on (nor in a loop around the alias, nor by any nested function) and `a` is only read | delete the `let` and read `v` (`get v` for a `var` read from a nested function). Reported only, when the `let` shares its line |
| `shadows-builtin` | a `fn` with the name of a core builtin, a standard-prelude function, or a function of a bundled package the file imports whole, taking an argument count the existing one takes. Every call in the file reaches the new one | none (callers may be in other files) |
| `reimplements-builtin` | a `fn` whose whole body calls one builtin with its own parameters in order, or is `if r == nil then d else field(r, k, d) end` (`field` already answers the fallback for `nil`) | none |
| `import-overload-merge` (opt-in) | a top-level `fn` whose name a plain import (`import m`, `import m as q`) also exports as a function, where the two were joined into one overload set by argument count instead of the file's declaration replacing the import (`import ui` then `fn toggle(label, x, y)` keeps ui's two-argument `toggle`). A call's argument count picks which runs, so an arity the module adds later can take over calls to the file's function. Not reported when the declaration takes every argument count the module's did (it replaces it), for a host prelude, or for a file's own several arities of one name. Compiles the file. Opt-in: the corpus has well over a hundred deliberate merges (a game's modules each offering `draw`, `update`) | none: rename the function, or call the module's qualified (`ui.toggle(…)`) |
| `quantifier-hole` | an interpolation hole that holds only a whole number written tight against its braces, `"\\d{4}"`: it inserts the number and the braces are gone, which is a regex quantifier that lost its braces (`{1,2}` and `{2,}` do not parse, and the parse error says the same) | none: write the pattern as a raw string, `"""\d{4}"""`, or the number without braces |
| `dm-hint-not-literal` | `tunable(e)` where `e` is computed (`tunable(a + b)`): the hint marks a literal or a name bound to one, so this marks nothing. On a string, bool, record or list the message says so and points to a setting ([Builtins](standard-docs/builtins/dm.md)) | none: wrap the literal itself (`tunable(a) + b`), or declare a non-number setting, `let X = tunable(v)` at the top level |
| `dm-hint-bounds` | a `tunable` bound (`min`, `max`, `step`) that is not a number literal, or a `min` above the `max` | none |
| `dm-hint-state-init` | `state x = tunable(…)`: a running program keeps its state across a reload, so a drag cannot move a state's initial value | none: declare the start value as a setting, `let START = tunable(…)`, and initialise the state from it |
| `config-not-data` | a setting, `let X = tunable(e)`, where `e` needs evaluating (`level.SPAWN`, `2 * W`): hosts read a setting without running the program ([Settings: `let X = tunable(…)`](standard-docs/syntax/settings.md#what-a-setting-can-hold)), so they see none | none: write the value as data, or make it a plain `let` |
| `int-division` (opt-in) | `a / b` on two proven ints, whose truncated quotient is then an operand of float arithmetic or the argument of `float(...)` | none: either reading can be meant |
| `dt-timer` | a `state` that measures time by summing `dt()`: `age += dt()`, `left -= dt()`, `row.age += dt() * 2.0` (the step may be scaled by a literal). The sum changes `state` on every run, so the script never settles and a host that sleeps between events runs it every frame ([clock-values.md](dev/clock-values.md#storing-a-time)). Motion (`x += vel * dt()`) is left alone. A program that draws every frame anyway (a game) can say `# petal-lint-ignore-file dt-timer` | none: store `time()` when it starts and subtract, or store when it ends and ask `time() < until` |
| `never-replays` (opt-in) | a function whose calls are never replayed from the memo table, and why: an effect on every call (`print`, a random draw, a host write), itself or through a function it calls on every call; a read whose answer changes every run (a native declared `ticks`, such as `time`); a top-level plain `var`, a new cell every run. A read of a revisioned class (`PHYSICS`, `NET`) on every call is reported as *rarely* replayed. The same analysis as [`show static --deps`](#--deps--dependency-classes-and-why-a-helper-never-replays) | none |
| `old-syntax` | a deprecated form the compiler accepts without a warning: the `export` spelling of `pub`, `//` comments, the `elsif` spelling of `else if` | none: [`petal migrate`](#migrate--rewrite-old-syntax) rewrites it |
| `const-of-literal` (opt-in) | `const X = v` or `let X = const(v)` where `v` is literal data (a literal, a colour, a list or record of them): `const` checks nothing a reader cannot see | none: dropping the check is the author's call |
| `doc-params` | a `@doc` `params:` key that no form of the overload set takes (`` `@doc` describes `lo`, which `clamp` does not take ``, with a did-you-mean), and a `see:` entry (on `@doc` or `@module_doc`) that names nothing reachable: not a declaration of the file, a name its imports bring in, a builtin, or a module or package and its export (`"ui/drag"`, `"ui.button"`, `"Rect.inset"`) | none |
| `deprecated` | a use of an item whose `@doc` has `deprecated:`, declared in the file, in a module it imports (or one that module re-exports with `pub import`, or reached as `q.name`), or a builtin. The message carries the doc's text: `` `old_clamp` is deprecated: use `clamp` instead ``. A use inside a declaration that is itself deprecated is not reported | none |
| `package-description` | a package root module (`src/<name>.ptl`) whose `@module_doc`'s first sentence disagrees with the `description` in the package's `petal.toml`. Case, spacing, backticks and the closing stop do not count | none |
| `undocumented-pub` (opt-in) | a `pub` item (`fn`, `native fn`, `class`, `enum`, `let`, `state`, …) with no `@doc` on any form of its overload set, reported once at its first form; and a package's root module with no `@module_doc` | none |
| `state-as-constant` (opt-in) | a plain top-level `state` (no key, not `state var`; `pub state` included, since importers cannot write an export) that nothing in the program assigns and whose initializer is static | `state X = e` → `let X = const(e)` |

##### Missing imports

`missing-import` adds the import for:

- a bare name that no declaration or import in the file provides and that
  exactly one available package exports: a builtin that lives in a bundled
  package (`vec2`, `noise`, `hsv`, `json_parse`, `symbol`, …;
  [the list](standard-docs/builtins/index.md#which-builtins-need-an-import)), or a host's name (a
  script that used petal-ui names gets its `import ui`);
- a packaged builtin called with method syntax (`v.normalize()`), when nothing
  in the program defines a function, class method or record field of that name.

"Available" is the packages bundled in the binary, the `[dependencies]` of the
project the file is in (the nearest `petal.toml` above it, or above the
working directory for `-e` and stdin), and the packages under `-I` and
`PETAL_PATH`. When several packages export the name and all but one are built
on that one (bloom's `button` over ui's), the one underneath is imported;
otherwise the choice is yours and nothing is added. Nor is anything added to a
file that also uses a name no package here exports, since it is written for a
host this run cannot see: pass that host's packages with `-I`.

A name with no import is also an error of the compile check. `--fix` adds the
imports before that check, so a file whose only errors were missing imports
passes. A file with the comment `# petal-fix-imports-ignore` on a line of its
own is left alone, as with `# petal-lint-ignore-file missing-import`: a shader
written as Petal lambdas, whose `step` is GLSL's and not bloom's.

Layout is not a finding: that is `fmt`. A file `--fix` changes is formatted
afterwards, because a rewritten chain moves code between lines. Every fix is
compile-gated: if the original compiled, the fixed file must too, or nothing is
written.

`int-division` is **opt-in** because the shape it finds is usually meant:
over the fifteen games of a downstream engine all seven of its findings were a row or
column index scaled by a float (`float(k / 2) * 3.0`). What authors cast
defensively against is a literal fraction, and that is a compile-check
warning with no rule to enable: `` `1 / 2` is 0: `/` on two ints drops the
remainder ``.

`never-replays` is **opt-in** (`--rules-include never-replays`): a console
script that prints from a helper is not wrong, and the rule compiles the
file. It is for a script a host runs every frame with memoization on, where
it says which helpers re-run every frame and what to change.

The four documentation rules read [`@doc` and
`@module_doc`](standard-docs/language-guide/annotations.md#documentation). An overload set's `params:`
may name a parameter of any of its forms. When one form of a set has a
`@doc`, it describes the set, so its `deprecated:` covers every form; when
several do, a call is deprecated when every form its argument count reaches
is. `undocumented-pub` is **opt-in** (`--rules-enable=undocumented-pub`, or
`[lint] enable` in `petal.toml`): a script or an app has no reference to fill.
Petal's own libraries are checked with it and `doc-params` in CI, which fails
on any finding (`npm run lint:docs`, which runs `petal lint --strict`).

**Old syntax is not lint's.** Rewriting a deprecated or removed form into
the current one is [`petal migrate`](#migrate--rewrite-old-syntax),
and `--fix` leaves such forms alone. The compile check warns about most of
them (`const X = e`) and its warning says to run
that command; `old-syntax` reports the one it does not. A removed form
(`state(key)`, `config let`, an `@` rebind) is an error that names the command. Before 2026-11-09
these were the lint rules `prefer-pub`, `const-decl-deprecated`,
`config-let-deprecated` and `state-key-deprecated`; naming one in
`--rules-include` or `--rules-exclude` now says where it went.
`const-of-literal` stays **opt-in** and report only: dropping a check is the
author's call.

`state-as-constant` is **opt-in**: it runs only when `--rules-include` names
it (`petal lint --rules-include=state-as-constant`, alone or with other
rules), and `petal lint --rules` marks it so. Every other rule's fix is
another spelling of the same program; this one is a judgement. A
never-assigned `state` is a constant as far as the program can tell, but a
host can write a `state` by name, saved state can be restored into it, its
value survives a hot reload where a `const(…)` is rebuilt, and its initializer
runs once in every host where a `const(…)` is built once only if the host's run
keeps static values. Where any of that matters, leave the `state` and put
`# petal-lint-ignore state-as-constant` on its line.

`state-as-constant` also asks the compiler rather than the text: it
compiles the file, classifies it as [`show static`](#show-static--static-declarations)
does, and compiles its own rewrite, keeping only the declarations that are
accepted as `const`. A `state` built from a host's natives is therefore left
alone (lint has no host). Converting one `state` can make the next one's
initializer static (`state SORTED = sort(RAW)`), and the rule repeats until
nothing changes, so one `--fix` is enough.

Silence a rule with `# petal-lint-ignore <rule> [<rule>…]` on the line before
the finding or at the end of its line (no names silences every rule), or for a
whole file with `# petal-lint-ignore-file [<rule>…]`. Text after `--` is a
reason. A silenced finding's fix is not applied.

#### `--verify` — prove the rewrite

`--verify` compiles the original and the rewritten text and compares their IR
(the same comparison as [`ir-equal`](#ir-equal--are-two-files-the-same-program)).
Nothing is written unless the comparison is acceptable; a rewrite that cannot
be accepted exits **3**, distinct from the plain "problems found" exit 1. It
works with and without `--fix`.

| Mode | Demands | When a semantic pass fired |
|---|---|---|
| `--verify` (= `--verify=ir`, the default) | Formatting and the IR-invisible rules must not change the IR | Allowed: reported as an expected IR change, file still written |
| `--verify=strict` | The whole rewrite must be IR-equal | Refused: exit 3, file untouched |

Formatting and `prefer-compound-assign` are meant to leave the IR unchanged.
The cast, `match`, `var`, `repeat`, `prefer-field-set`, `neg-zero-sub`, `prefer-any`, `prefer-color-arg`,
`vary-sensitivity`, `dead-alias`, `missing-import` and `state-as-constant` rules change it by design. On such a file the default mode proves
the part it can, prints the first difference, and says that a run diff is what
would prove the rest:

```
$ petal lint --fix --verify app.ptl
verify: app.ptl: rewrite changed IR (1 prefer-match); formatting was proven IR-equal.
        First difference:
function `label` body: statement count differs (at 2:6)
  original: 4
  rewritten: 2
verify: run-diff verification needed for the semantic rules
```

If formatting ever moves the IR, that is a bug: `--verify` reports it as one
and refuses to write, whatever the mode.

### `test` — Run test blocks

```bash
petal test                          # every .ptl file under the current directory
petal test src/sim.ptl tests/       # files and directories
petal test --filter spawn           # only the tests whose name contains "spawn"
petal test --list                   # name the tests, run nothing
petal test --json                   # one JSON document instead of the report
petal test -e 'test "sum" do expect_eq(1 + 1, 2) end'
```

Finds the `test "name" do … end` blocks of every `.ptl` file under the given
paths and runs each one in isolation: the file's top level on a fresh stack,
then the test's body. A file with no test block is passed over without being
loaded. Each file is the entry of its own program, with its imports and its
project's `petal.toml` resolved as `run` resolves them, and only the tests
written in that file are run.

```console
$ petal test examples/console
examples/console/fibonacci.ptl
  ok    the two definitions agree
  ok    known values
examples/console/text_utils.ptl
  ok    truncate leaves a short string alone
  ok    truncate cuts a long string and marks the cut
  ok    shout

5 tests: 5 passed (2 files)
```

A test is `ok`, `FAIL` (an `expect`, `expect_eq` or `expect_near` did not
hold; each failure is listed with its file and line and both values) or
`ERROR` (it raised, or ran past the time limit). The exit status is 1 when a
test fails or errors, when a file with tests cannot be loaded, checked or
linked here, or when an expectation at a file's top level fails; otherwise 0.

| Flag | |
|------|---|
| `--filter <text>` | Run only the tests whose name contains `<text>` |
| `--list` | Print the tests that would run and run nothing |
| `--show-output` | Show what every test printed, not only the failing ones |
| `--timeout <seconds>` | Stop a test that runs longer, the file's top level included (default 60; 0 is no limit) |
| `--json` | Print a JSON document: `ok`, `summary`, and per file its `tests` with `status` (`passed`, `failed`, `error`), `failures`, `error`, `checks`, `output` and `duration_ms` |

The language, the JSON shape and running tests from a host are described in
[Testing](standard-docs/testing.md).

### `fmt` — Canonical layout

```
petal fmt [<path>...]          # rewrite in place; directories recurse; default "."
petal fmt --check [<path>...]  # write nothing; list files that would change; exit 1 if any
petal fmt --diff [<path>...]   # write nothing; print a unified diff (also -d)
petal fmt -e '<code>'          # print the formatted code
petal fmt -                    # stdin to stdout
```

Shaped like `gofmt`/`deno fmt`: in-place by default, no style options, `.ptl`
files found by walking directories (dot-directories, `node_modules` and
`target` are skipped). A file that does not parse is reported and left alone;
the rest still run.

fmt touches whitespace only (see [dev/linter-plan.md](dev/linter-plan.md)):

- **Indentation** — 2 spaces per open construct. Indentation delimits blocks
  ([Indentation and blocks](standard-docs/syntax/indentation.md)), so fmt keeps the block
  structure the file parses to and only normalises how deep each level sits:
  a block closed by an `end` and one closed by its indentation are laid out
  the same, and a file may mix them. fmt adds and removes no `end`. Tabs in
  indentation become spaces.
- **Spacing within a line** — one space around binary and assignment operators,
  `->` and `|>`, and after `,` and `:`; none inside `()` `[]` `{}` or a string's
  `{…}` hole, none before `,` `:` `;`, none around `.` `?.` `..`, none after a
  unary `-` `!`, an `@` or a spread `...`, and none between a callee and its `(`.
  Any other run of blanks becomes one space.
- **Blank lines** — at most one in a row, none at the start or end of the file,
  exactly one final newline. Trailing whitespace goes.

An old spelling (the `export` modifier) is laid out as written: rewriting it
is [`migrate`](#migrate--rewrite-old-syntax)'s.

A [declaration annotation](standard-docs/language-guide/annotations.md#writing-an-annotation-with-)
stays where it was written: `@tunable(0, 10) let x = 4` on one line, `@const`
on a line of its own above a table. fmt neither joins nor splits them, and
does not prefer the `@` form or the call form.

It keeps what the author aligned. A run of spaces that lines a token up with a
token on the line above or below (a table of records, a column of `=`), a
double space repeated after commas to group arguments, a trailing comment's
column, and a continuation line lined up under its open bracket or its `if` all
survive, moving only as far as the line they hang from moves.

It never wraps lines, reorders anything, or edits strings, raw strings or JSX
text, and it checks every result: the output must lex to exactly the input's
tokens and parse to the same program (the same AST, positions aside), or the
file is refused with a `fmt bug` error.

A file from before indentation delimited blocks, indented in a way that
disagrees with its `end`s, is read by its `end`s and indented by them. A file
with no reading at all (a block with no `end` whose lines do not line up) is
reported with the parser's error and left alone.

Opt out with `# petal-fmt-ignore` (the next line stays as written),
`# petal-fmt-off` … `# petal-fmt-on` (a region), or `# petal-fmt-ignore-file`.

### `migrate` — Rewrite old syntax

```
petal migrate [-I <dir>]... [<path>...]     # rewrite in place; directories recurse; default "."
petal migrate --check [<path>...]           # write nothing; print a unified diff; exit 1 if anything would change (also --diff, -d, --dry-run)
petal migrate --only <name>[,<name>] ...    # run just these migrations (repeatable)
petal migrate --except <name>[,<name>] ...  # run every migration but these (repeatable)
petal migrate --markdown [<path>...]        # the ```petal fences of Markdown files instead of .ptl files
petal migrate --list                        # the migrations, with the date each was added
petal migrate -e '<code>'                   # print the migrated code
petal migrate -                             # stdin to stdout
petal migrate --only comment-to-doc [--private] [--settings] <path>...   # comments to @doc / @module_doc (opt-in)
```

When the language changes a form, the rewrite from the old form to the new
one lives here, as a named **migration**. The other commands carry logic for
the current syntax only (`fmt` lays an old spelling out as written, `lint
--fix` leaves it, `refactor` plans against the current forms), so code in
an old form is migrated first. A deprecated form the compiler still accepts
draws a warning ending `run `petal migrate` [<migration>]`; a removed
one is an error that names the command.

| Migration | Rewrites | Old form |
|---|---|---|
| `colour-literals` | a color literal's sigil: `#f80` → `:f80`, for each color *token* (a `"#f80"` in a string, a `#define` in a `"""` GLSL block and a `#hex` word in a comment are not tokens and stay). The migrated text must lex to the same tokens as the original, or nothing is written. A `#` color directly after a value or a name (`fn bg() #fff end`), where a `:` would be a separator, is listed for a hand edit: write `(:fff)`. It runs first, reading the file with a legacy lexer: the file does not lex until it has | removed 2026-11-12 (`#` is the comment marker, [plan](tasks/pythonic-syntax.md)): `#` followed directly by a color-shaped hex word is an error that names the command, never a comment |
| `hash-comments` | the line-comment marker: `// note` → `# note`, for each comment (a `//` in a string or in a `"""` GLSL block is part of a token and stays; `/* … */` comments stay). A space is added when the text followed the marker directly (`//note` → `# note`), a longer run keeps its look (`/// doc` → `## doc`), and `// petal-lint-ignore …` and the other `petal-` directives follow. A `//` comment line in element children becomes `{/* … */}`, since a `#` line there is text; one between two lines of text, which a hole would split into two children, is listed for a hand edit. A `//` after an element on its line (`<image /> // small`) never was a comment: it is a text child, stays as written, and is listed once, in the run that respells the file's comments. The migrated text must lex to the same tokens on the same lines, comments aside, or nothing is written | accepted without a warning; `petal lint` reports it (`old-syntax`, once per file) |
| `else-if-nesting` | the old nesting reading of `else if`: `else if c then … end end` (an `if` nested in an `else`, each with its `end`) → `else if c then … end`, one chain with one `end`, where the nested `if` is the `else`'s only statement (the nested `if`'s own `end` is deleted: its line, or the word in a one-liner). Where the `else` holds more than the `if`, the `if` moves to the line after `else`, where it is not merged and stays nested. The sites are read from tokens and a parse in which `else if` is still two tokens, so GLSL `else if` in a `"""` block, strings and comments stay. The migrated text must compile to the same IR as the original read the old way (and parse to the same AST, a one-`if` block read as a chain), or nothing is written | removed: `else if` is one token that continues the chain, so the second `end` is an error that names this migration |
| `elsif-to-else-if` | `elsif` → `else if`, for each keyword token (a field or record key named `elsif`, strings and comments stay; a trailing comment keeps a column it shares with other lines). Same tokens but for the keyword, same AST, or nothing is written | accepted without a warning; `petal lint` reports it (`old-syntax`) |
| `at-rebind` | the `@` rebind operator, exactly as it desugared: `f(@x)` → `x = f(x)`; an `@x` deeper in a statement lifts its nearest enclosing call into an assignment on the line before (`let r = g(f(@x))` → `x = f(x)` then `let r = g(x)`). An `@` the operator could not lift (two in one call, a `while` condition, a `match` arm, a `memo` initializer), or one whose statement shares its line with other code (`if c then g(f(@x)) end`), is listed for a hand edit. It runs before every migration that needs a parse: the file does not parse until it has | removed 2026-11-09 (`@` is kept for [annotations](proposals/annotation-syntax.md)): a parse error that names the command |
| `export-to-pub` | `export fn f` → `pub fn f`, on any declaration or `import` (trailing comments kept in their column) | accepted without a warning; `petal lint` reports it (`old-syntax`) |
| `const-decl-deprecated` | `const X = e` → `let X = const(e)`, literals included, with a closing `)` after a multi-line initializer and trailing comments kept in their column ([plan](tasks/lifecycle-annotation-functions-refactor.md)) | warns (Phase 5); removed in Phase 6 |
| `config-let-deprecated` | `config let X = v` → `let X = tunable(v)`, or only `config` dropped when `v` is already a `tunable(…)` call. The parser no longer reads the form, so the migration finds each `config` + `let` itself, and the other migrations plan on the file with each read as `let` | removed 2026-12-04 (Phase 6; deprecated in Phase 5): a parse error that names the command |
| `state-key-deprecated` | `state(k) x = e` → `memo(k) x = e` where the slot is never written and `e` is plainly a pure function of the key (no calls, no `get`, nothing the key does not hold: with the key `[g.id]`, `g.id` and what is read through it, but not `g.name` or `g`): not `state(k) var`, not `pub state(k)`, and only when the rewrite compiles, since a `memo` rejects every write. Any other `state(key)` is listed for a hand edit ([Removed: `state(key)`](standard-docs/language-guide/inline-state.md#removed-statekey)): a keyed loop (`for t in xs key t.id do`) for state per item, a top-level `state var` Map for state shared on purpose, plain `state` for per-instance state. The parser no longer reads the form, so the migration finds each `state` + `(` itself, and the migrations before it plan on the file with each key group read as nothing: a site left for a hand edit does not hold the other rewrites back (only `end-lines`, which formats the file, waits for it) | removed 2026-11-13 (deprecated 2026-10-22): a parse error that names the command |
| `comment-to-doc` | **opt-in** (see [Comments to docs](#comments-to-docs-comment-to-doc) below): the comment block directly above a `pub` declaration becomes its `@doc(…)`, and a file's opening comment block its `@module_doc(…)` | not a form: [a comment is never documentation](proposals/doc-annotation.md#decisions), so nothing reports one |
| `end-lines` | the `end` on a line of its own: [indentation closes the block](standard-docs/syntax/indentation.md). The file is formatted first (`petal fmt`: a file whose indentation disagrees with its `end`s is indented by them), then each `end` alone on its line is deleted and `end)` / `end]` / `end}` keep the bracket, at the same column. A comment after a deleted `end` stays, on a line of its own at the block's column. What stays: an `end` on the line of the block it closes (`if c then a else b end`); `end,` (the next argument follows: two block lambdas in one call); `end \|> f` and `end.len()`; the `end` of a block with no statement; an `end` before a line that starts with an operator, which would otherwise continue the block's last statement; and any other `end` the parse needs (`if c then a; b` / `end`). The migrated text must parse to the same AST as the original, or the file keeps what the other migrations wrote and is listed as skipped. A file with no `end` at the start of a line is not reformatted. `# petal-lint-ignore-file end-lines` keeps a file's `end`s | still the language: `end` is optional, with no warning and no lint report |
| `old-imports` | import lines for the current module system: see [below](#old-imports--imports-for-the-current-module-system) | removed: an error |

They run in that order, each over the text the one before left; `old-imports`
runs last over the whole batch, so it sees every sibling already migrated.
A file whose imports it changed gets a second pass of the text migrations,
because `state-key-deprecated` only rewrites a file that compiles, and an old
import (an error now) kept it from compiling the first time.
Each migration edits its old form and nothing else, and the output is not
reformatted; `end-lines` is the exception, since it formats the file before
it removes the `end`s. Running the command again changes nothing. If a file
compiles before, it must compile after, or nothing is written for it and the
error is reported (a migration bug). It prints each file it rewrote, with one
line per site, and ends with a summary: per migration, how many sites in how
many files.

```
$ petal migrate game/
game/main.ptl
  1:1: export-to-pub: `export` is deprecated; write `pub`
  4:1: const-decl-deprecated: `const N = e` is deprecated; write `let N = const(e)`
  9:1: end-lines: 3 `end` line(s) removed: indentation closes the block
  old-imports: line 2: `import level` -> `import ./level`
game/hp.ptl:2:3: state-key-deprecated: `state(…) h` was removed: … (left for a hand edit)
1 site(s) in an old form are left for a hand edit
migrated 1 of 2 file(s)
  export-to-pub          1 site(s) in 1 file(s)
  const-decl-deprecated  1 site(s) in 1 file(s)
  end-lines              3 `end`(s) in 1 file(s)
  old-imports            1 site(s) in 1 file(s)
```

**A whole project in one run.** `petal migrate .` at the project
root migrates code that has run none of the migrations: old `#f80` colors,
`//` comments, `elsif`, `else if … end end` and `end` lines are read with a
lexer and a parser for the old forms, in the order of the table. Directories
are searched recursively for `.ptl` files, skipping dot-directories (`.git`,
`.temp`) and `node_modules`, `target`, `temp`, `out` and `dist`; a skipped
directory named on the command line is searched. `--check` (or `--dry-run`)
shows the diff and the summary and writes nothing. `--only` and `--except`
select migrations, so `--except end-lines` rewrites the old forms and leaves
the layout alone.

**Gates.** A file that a gate keeps a migration from is listed again after
the summary, under "skipped by a gate", with the migration and the reason,
and the run exits 1. For every migration but `end-lines` nothing is written
for that file; for `end-lines` the file is written as the other migrations
left it, with its `end`s. A file that does not parse is listed under "could
not be read" and exits 1 too. If it lexes, it still gets the migrations that
read tokens alone (`colour-literals`, `hash-comments`, `elsif-to-else-if`),
as a Markdown fence does, and is listed under "do not parse" instead: a
`#f80` left in it would be one more error. The other files are migrated
either way.

**Imports and the host.** `old-imports` adds an import only for a name that
nothing in reach provides. A project whose `petal.toml` says what its host
puts in scope ([`[host]`](standard-docs/modules/manifest.md#host): packages bound as implicit
imports, files joined ahead of each script) is read that way, as `petal
lint` reads it, so a screen that calls the host's `draw_rect` gets no
`import ui`. A script that also calls names no package here exports is
written for a host this run cannot see, and gets no import at all: a package
that happens to export one of its other names would be a guess (`row` in a
Garden config script is `garden_config`'s, not `ui`'s). The note names them;
pass the host's packages with `-I` (`-I garden/garden-script/packages` for a
Garden script). `--except old-imports` leaves imports alone, which is what a
fragment on stdin usually wants (Petal cut from a host-language string,
whose host is not this tool's to guess). Text on stdin keeps the blank lines
it starts with.

**Markdown.** `--markdown` walks the same directories for `.md` files (a
`.md` file named on the command line is read as Markdown without the flag)
and runs the migrations over each ```` ```petal ```` fence, as a source of
its own. A fence that parses gets every selected migration. A fence that
only lexes (it elides code with `...`, or shows half a construct) gets the
migrations that read tokens: `colour-literals`, `hash-comments` and
`elsif-to-else-if`. A fence that does not lex (pseudo-code) is left as
written and counted. The `ignore` tag does not decide this: an `ignore`
fence that lexes is migrated like any other. Since the `print(x) // expected`
convention of the documentation tests is a trailing comment, `hash-comments`
respells it `print(x) # expected`. Tag a fence `no-migrate`
(```` ```petal ignore no-migrate ````) to keep an example of an old form as
written. A fence indented with its list item keeps that indentation.
`old-imports` does not run on Markdown.

A site left for a hand edit goes to stderr and does not change the exit
status. To keep one site in its old form (a fixture of the deprecated form,
say), put `# petal-lint-ignore <migration>` on the line before it or at the
end of its line, or `# petal-lint-ignore-file <migration>` anywhere: the
same comment silences the compiler's warning there.
`# petal-lint-ignore-file old-imports` keeps a file's imports as written (a
fixture of an import that must not resolve).

#### Comments to docs (`comment-to-doc`)

```
petal migrate --only comment-to-doc lib/              # pub declarations, and each file's header
petal migrate --only comment-to-doc --private lib/    # every declaration
petal migrate --only comment-to-doc --settings app.ptl # also: a tunable's trailing comment is its @doc
```

A comment is never documentation: only [`@doc(…)` and
`@module_doc(…)`](standard-docs/language-guide/annotations.md#documentation) are. This migration moves
what was written as documentation by convention into them. It is not run by
a plain `petal migrate`: `--only` must name it, and it takes the
files and directories given (`-` or `-e` for stdin and inline code), never
`.` by default. Every file it changes is printed as a diff, in a run that
writes as in `--check`, because the result is prose to review by hand: a
file header often mixes text for users with notes for maintainers, which
stay comments.

- **Declarations.** For each top-level `pub` declaration with no `@doc`
  (`fn`, `fn T.m`, `native fn`, `class`, `enum`, `let`, `var`, `state`,
  `memo`; every one, `pub` or not, with `--private`), the whole-line comment
  block directly above it, with no blank line between and at its
  indentation, becomes `@doc(…)` in its place, above any other annotation.
  Declarations nested in a body and their comments are left alone.
- **The file.** The file's opening comment block, when a blank line
  separates it from the first statement, becomes `@module_doc(…)`, whether
  or not anything is `pub`. A shebang line and a licence block (a line naming
  a copyright, `SPDX-License-Identifier` or a licence) are passed over, so the
  block after them is the opening one. A block directly above the first
  statement is that statement's, and a file that has a `@module_doc` is left
  alone.
- **What stays a comment.** Section rulers (`# ── Switch ──`, `# =====`): a
  block's doc is what follows its last ruler, and rulers framing a file
  header stay above and below the `@module_doc`. A block of `TODO`, `NOTE`,
  `FIXME`, `XXX` or `HACK` lines, or a licence. A block that holds one of
  those *and* other text, a header with a ruler inside it, and a block with a
  `# petal-lint-ignore` line among its text are listed for a hand edit (split
  the note from the doc). A `# petal-lint-ignore` directly above the
  declaration stays there, below the new `@doc`. Trailing comments and
  comments in bodies.
- **`--settings`.** The trailing comment of a top-level `tunable` let
  (`let g = tunable(980.0)   # px/s^2 at 1.0 g`, or `@tunable let …`) that
  gets no doc from above becomes its `@doc`, written before it on its line
  (`@doc("px/s^2 at 1.0 g") let g = tunable(980.0)`), `pub` or not, so a
  settings panel can label it.

The text: each line loses its `#`s and the indentation every line shares
(relative indentation, as in a code sample, is kept), and blank comment lines
at the ends go. One line with no `{`, `}`, `"` or `\` is a plain string
(`@doc("Sum of a list.")`); anything else is a raw string, on lines of its
own when the text has several (`@doc("""` … `""")`), so a `{x, y}` in the
prose is never an interpolation. Everything else in the file is left as
written. The gate: the output parses to the input's program, docs aside, and
when the input compiles, the output compiles to IR that `petal ir-equal`
reports as equivalent; otherwise nothing is written for the file. Running it
again changes nothing (a documented declaration is passed over).
`# petal-lint-ignore comment-to-doc` on the line before a declaration (or
`-file` anywhere) keeps its comment.

Adding a migration for a future syntax change: see
[dev/migrations.md](dev/migrations.md).

#### `old-imports` — Imports for the current module system

Rewrites code from before the current module system, where a bare name could be
a sibling file and `import m: *` existed. It edits import lines and nothing
else:

| Before | After | When |
|---|---|---|
| `import level` | `import ./level` | `level.ptl` sits beside the file and no package is called `level` |
| `import color` (with `color.ptl` beside the file) | `import ./color` | a package is *also* called that (the bundled `color`), and the file takes a name from it that the package does not export, or writes `: *` — it was written for the sibling. When every name it takes is the package's the line is left alone; when it takes nothing by name, a note says both exist |
| `import rng` (found through `-I shared`) | `import ../shared/rng` | the same `-I` is passed here |
| `import m: *`, `pub import m: *` | `import m`, `pub import m` | always |
| `import ./../lib/x`, `import "./a/../b"` | `import ../lib/x`, `import "./b"` | always: a `.` or `..` past the start of a relative path is a parse error, so this is done on the tokens before the other migrations read the file |
| `import m: a` … `m.b` | adds `import m` | the file reaches through `m.`, which a selective import no longer binds |
| `import creative` | *(deleted)* | always: `lerp`, `map_range`, `distance`, `mag`, `smoothstep` and `choose` are declared by `core` now |

A path that already resolves as a package is never rewritten. The import
lines are read against the bundled packages, the project's `[dependencies]`
and the packages under `-I` and `PETAL_PATH`. The rewrite does not resolve an
[ambiguity](standard-docs/modules/importing.md#which-name-wins) that the new bare binding of
plain imports introduces; the compiler reports those where the name is used.

A host's names and every builtin were once in scope with no import. Adding
those imports is not a migration: it is what
[`petal lint --fix`](#missing-imports) does, on any file. Run it after
`migrate`.

### `suggest` — Suggest safe refactors for a file

```
petal suggest [--only <kind>[,<kind>]] [--apply | --verify]
              [--json] [--from <file>]... <file>
petal suggest [<options>] -e <code>
```

Proposes changes to a file that make it say more, each with the reason behind
it. A **suggestion channel**, not a check: nothing here runs during an ordinary
compile, nothing can fail a build, and nothing is written without `--apply`.
See [suggestions-plan.md](dev/suggestions-plan.md).

There are four kinds, and `--only` picks between them:

| Kind | What it proposes | The proof `--apply` holds it to |
|---|---|---|
| `types` | A type annotation the program already implies | Still compiles, and gains no type-checker warning |
| `named-args` | Named arguments for a call that passes three or more by position | Compiles to the same IR ([`ir-equal --named-args`](#ir-equal--are-two-files-the-same-program)), and gains no warning |
| `return-types` | `-> list` or `-> nil` for an un-annotated function that ends in a loop | `-> list`: compiles to the same IR, and gains no warning. `-> nil`: compiles and gains no warning — **the IR changes, by design** |
| `advice` | Nothing — a comment on code that looks like it could be simpler | None: there is no rewrite, so `--apply` never acts on it |

**Not every suggestion preserves the compiled program.** Three of the four
kinds leave the IR alone or have no edit at all. `return-types` is the
exception: `-> nil` turns off a function's implicit return, so the function
stops building a list — which is the point of suggesting it. It is offered only
where no call in view reads that list; see [Return types](#return-types).

```
$ petal suggest app.ptl

app.ptl:22  fn step
  suggest: -> float
  because: the body's tail expression is `float`

app.ptl:41  fn scale_rect
  suggest: r: record
  because: read with .h, .w, .x, .y (all fields of `Rect` — narrow it by hand
           if a plain record is never passed)

app.ptl:58:3  call draw_rect
  suggest: draw_rect(x: 0, y: 0, w: 320, h: 48, c: PANEL)
  because: `draw_rect` is `draw_rect(x, y, w, h, c, a = …)`

app.ptl:61:11  call clamp
  suggest: clamp(t, lo: 0, hi: 1)
  because: `clamp` is the builtin `clamp(value, lo, hi)`; `value` stays positional

app.ptl:70  fn draw_all
  suggest: -> nil
  because: ends in a `for` loop, which collects a list as its implicit return,
           but none of its 3 calls uses it — `-> nil` turns the implicit
           return off, so the loop builds no list

2 type annotations across 24 functions; 2 calls that could name their arguments;
1 return type for a loop's implicit return.
Re-run with --apply to write them.
```

#### Type annotations

Reads what a program's own call sites and function bodies already say about
types nobody wrote down.

Evidence, for a parameter: the types callers actually pass, the declared type
of a slot the parameter is forwarded into, and a field read (which proves
record-shaped — a plain record has the same fields a class does, so the
matching class is named as a hint rather than written). For a return type: the
body's tail expression and every explicit `return`.

Numbers are treated differently in the two slots. A parameter is a
precondition, so numeric evidence always proposes `num`: the callers this
compile can see are not the callers there are. A return type is a promise the
body keeps, so it stays precise.

Suggestions **compound** — an applied annotation is evidence for the next pass
— so re-running until it reports nothing is the intended workflow.

#### Return types

A `for` in tail position collects a list, and that list is the function's
[implicit return](standard-docs/syntax/implicit-return-values.md). An un-annotated function that
ends in a loop therefore does not say which of two things it is: a mapping
whose callers want the list, or a side-effect loop that builds one on every
call for nobody. Declaring it settles that — `-> list` documents the first,
and `-> nil` turns the implicit return off so the second allocates nothing.

Which one a function is shows in how it is called:

| The calls in view | Reported as | `--apply` |
|---|---|---|
| some call uses the result | `suggest: -> list` | writes it, proven IR-equal |
| called, and no call uses the result | `suggest: -> nil` | writes it; the IR changes |
| never called, or `pub` | `choose: -> list or -> nil` | skips it |

A call's result is *used* when the call is bound, passed, returned, collected
by a loop, or assigned; it
is unused when the call is a statement. A call that is the tail of another
un-annotated function is used exactly when *that* function's result is, and the
analysis follows such chains. Doubt resolves toward leaving the choice to the
author: a function that is read as a value (`map(xs, f)`) rather than called
is reported with both options, as is one whose only caller is itself
undetermined, and one whose name a local binding (a `let`, a parameter, a
nested `fn`) shadows somewhere — calls are matched by name, so a statement call
through that name may not be a call to it. A use anywhere wins over `pub`.

"Never called" usually means "called by the host" — a UI app's `draw`, an
embedding's callback — and those callers cannot be seen, which is why that
case is never written. For a `pub` function, `--from <app>` supplies the
callers a library module lacks.

The kind covers **loop tails only**. A function with a branch whose tail is a
loop and another whose tail is not (`if n > 0 then for … end else 0 end`) is
offered `-> nil` when its result is unused and nothing otherwise — there is no
one type to name. A function with a `return <value>` of its own is left alone.

```
app.ptl:9  fn orphan
  choose: -> list or -> nil
  because: ends in a `for` loop, which collects a list as its implicit return;
           nothing in view calls it. Declare `-> list` if callers read the
           list, or `-> nil` if the loop is run for its side effects (no list
           is built)
```

In `--json` this is an item with `"kind": "return-type"`: `function`, `arity`,
`line`, `usage` (`used`, `unused` or `unknown`), `type` (`"list"`, `"nil"`, or
`null` when the choice is the author's), `options` (always `["list", "nil"]`),
`preserves_ir` (false for `-> nil`), and `edits` — empty when `type` is null.

#### Advice

Some things can be noticed but not rewritten: the detection is a heuristic, the
right replacement depends on what the code was meant to do, and nothing could
prove the two alike. Advice says so and stops there — a place, a comment, and
the rule that produced it. It has no `suggest:` line, `--apply` writes nothing
for it, and `--verify` does not count it.

```
app.ptl:266:3  fn sort_tasks
  advice: this looks like a hand-written insertion sort, which rebuilds the
          list once per element. `sort(list, compare)` takes a comparator …
          The test here is `task_less(t, x)`, so `sort(list, task_less)` is
          likely the whole loop.
  rule: hand-written-sort
```

| Rule | What it notices |
|---|---|
| `hand-written-sort` | A loop that inserts each element into place by rebuilding the list, where [`sort(list, compare)` or `sort_by(list, key)`](standard-docs/builtins/collections/higher-order-builtins.md#sort) is one call |

In `--json`, advice is an item with `"kind": "advice"`, a `rule`, a `message`,
and an `edits` list that is always empty.

#### Named arguments

`draw_rect(0, 0, 320, 48, panel)` says nothing about which number is which;
`draw_rect(x: 0, y: 0, w: 320, h: 48, c: panel)` does. Every call that writes
**three or more** arguments, at least one of them by position, is a candidate.

**The callee must be known for certain, and accept names.** It is read from the
compiled program, not guessed from the text: the call is followed back to the
function it must run, so a name that was rebound or shadowed on the way is
followed too.

| Rewritten | Left alone |
|---|---|
| a `fn`, each overload variant by itself | a parameter, or any value that merely holds a function |
| a lambda held in a `let` | a function read out of a record or a list |
| a class constructor | a name rebound under a branch or in a loop |
| a function of an imported module (`shapes.area(…)`) or of a host's interface package (`ui`) | a method dispatched on its receiver at runtime (`xs.slice(…)`) |
| a method call the checker pinned to one class | a variadic builtin (`print`) |
| a builtin that declares its parameter names ([Builtins Reference](standard-docs/builtins/index.md)) | a native declared with a rest parameter (`...args`), which has no parameter names |

**The rewritten call must be the same call.** It selects the same overload
variant under the [name-aware rule](standard-docs/syntax/function-overloading.md), every argument
fills the parameter it filled before, and the arguments stay in the order they
were written — so they are evaluated in the same order.

**Two shapes on one count are left alone.** Proving the rewrite changes nothing
is not the same as proving the names are true. When two variants of an overload
set both take a call of that many arguments and call them different things,
only one of the two readings could be written down, so neither is. The `ui`
package's `draw_line` takes seven arguments as the flat `(x1, y1, x2, y2, r, g,
b)` and as `(x1, y1, x2, y2, c, a, width)`; a seven-argument `draw_line` gets
no suggestion, an eight-argument one (flat only) does. Variants that agree on
the names — one shape declared at several lengths — are named. A *single*
function that serves two shapes from one parameter list cannot be told apart
this way: its parameter names are all it declares, and they are what is
suggested.

**Which arguments get a name.** Positional arguments must come before named
ones, so the only choice is where the names start. They start as early as they
can, after:

- the **receiver** of a method call or the **piped value** of `x |> f(…)`,
  which is not written between the parentheses;
- **placeholder parameters**, whose names say nothing about the role: a name
  starting with `_`; neighbouring parameters that only count through the
  alphabet from `a` (`a, b`, `a, b, c`); and neighbouring parameters numbered
  in sequence on one stem (`p1, p2`, `c0, c1`). Everything up to the last
  placeholder stays positional — `lerp(0, 10, t: 0.5)`. Coordinates such as
  `x1, y1, x2, y2` are not a run (the stems alternate), and a lone `a` is
  alpha, not a placeholder;
- the **subject**, when the first parameter is the thing being operated on —
  `self`, `this`, `value`, `list`, `collection`, `string`, `record`, `array`,
  `text` or `rect`, or one of the short forms scripts write for those roles
  (`s`, `str`, `txt`, `v`, `val`, `xs`, `lst`, `arr`, `items`, and a leading `r`
  — a rect — unless a `g` follows it): `slice(xs, start: 1, end: 3)`,
  `tx(title, x: 12, y: 8, style: S_TITLE)`, `pill(r, label: "Fit", active: on)`;
- arguments **already spelled like their parameter**, for as long as the run
  lasts: `box(x, y, w: 3, h: 4)`, not `box(x: x, y: y, …)`. Once a name has
  been written every later argument needs one, so `box(x: 1, y: y, w: 3, h: h)`.

Arguments already named are kept exactly as written, and a call with nothing
left to name gets no suggestion — so applying is idempotent: a second run
reports nothing.

**Calls not worth naming.** A rewrite can be safe and still read worse than
what it replaces. Three shapes are left alone, each because the names would
only repeat what the call already says:

- a **bare colour** — a call whose arguments are colour channels and nothing
  else, `(r, g, b)` or `(r, g, b, a)`: `clear(18, 20, 28)` stays as it is. The
  channels at the end of a longer call are named with the rest of it:
  `draw_rect(x: 0, y: 0, w: 320, h: 48, r: 20, g: 25, b: 45)`;
- a **function literal under a one-letter name** — `reduce(xs, 0, fn(a, b) ->
  a + b)` is not rewritten to `reduce(xs, initial: 0, f: fn(a, b) -> a + b)`:
  the literal is visibly the function. A parameter with a real name
  (`on_click: fn() -> …`) is still written;
- **mostly echoes** — a call where more of the names would repeat their own
  argument than add to it: `hash(ix: ix + 1, iy: iy, seed: seed)`.

A host's functions are named like any other imported module's: with
`import ui` in the file, a bare `draw_rect` is the `ui` package's function.

#### Options

- `--only <kind>[,<kind>]` — look for these kinds only: `types`, `named-args`,
  `return-types`, `advice`. All four by default.
- `--apply` — write the suggestions into the file, each kind behind its proof
  (the table above). Annotations are proven first, return types on top of them,
  and named arguments on top of both, so no kind vouches for another. A
  `-> nil` return type is the one edit that changes what the file compiles to;
  use `--only types,named-args` for a run that must leave the IR alone. A
  suggestion
  that fails is dropped and named on stderr, and the rest are written; exit 3,
  with no write, when none passes. Edits are insertions only — comments,
  layout and everything outside the touched arguments are left as they were.

  ```
  $ petal suggest --only named-args --apply app.ptl
  verify: app.ptl: 2 named-argument rewrites proven IR-equal — the same program
  Applied 2 of 2 to app.ptl.
  ```
- `--verify` — run the `--apply` proofs and report, writing nothing. Exit 3 if
  any suggestion fails its proof.
- `--from <file>` — also compile `<file>` for its call sites. A library module
  compiled on its own has no callers, so its parameters have no call-site
  evidence; point this at an app that uses the library. Repeatable. Type
  annotations and return types (which read it for calls to the target's
  functions, by name).
- `--json` — the suggestions as JSON, in source order. Each carries its `kind`
  (`type-annotation`, `named-args`, `return-type` or `advice`), its `because`,
  and its `edits` — a list
  of `{insert_at, insert_text}`, offsets in characters into the original text.
  A type annotation also has `function`, `arity`, `slot`, `param`, `type`,
  `evidence` (and `insert_at` / `insert_text`, its one edit); a named-argument
  suggestion has `callee`, `line`, `column`, `names`, `call` and `rewrite`.

### `refactor` — Refactors that change behaviour

```
petal refactor <operation> <file> [<options>]
petal refactor convert-to-var <file> --target <path> [--from <file>]...
                   [--dry-run]
petal refactor                      # list the operations
```

Carries out a change the author has decided on, everywhere it has to be made,
across every file it reaches. [`lint --fix`](#rules) and
[`suggest --apply`](#suggest--suggest-safe-refactors-for-a-file) are held to
leaving the program the same; an operation here changes what the program does,
and that is its purpose. What it promises instead:

- **It edits only what resolves to the target.** The target is named on the
  command line, and a mention of the same name that belongs to another binding
  is left alone.
- **It refuses rather than guesses.** A use it has no faithful rewrite for
  stops the whole change, with the lines responsible.
- **Nothing is written unless the result compiles** ([the gate](#the-gate)).

Edits are splices over the original text, so comments and layout survive. A
file that was `petal fmt`-clean before is formatted again afterwards; a file
that was not is left exactly as edited.

Exit status is 0 when the change was written (or, with `--dry-run`, would have
been) and 1 when it was refused or failed. On 1 no file has been touched.

#### `convert-to-var`

Turns a `let` into a `var`, or a `state` into a `state var`: the change from a
dataflow binding to a [mutable cell](standard-docs/syntax/var.md) that a
function can write. It is the fix for "`score` is bound outside this function".

```
$ petal refactor convert-to-var game.ptl --target /score --dry-run
convert-to-var: /score: `state` -> `state var` (game.ptl line 1)
  game.ptl: 1 write -> set, 2 reads -> get, 1 read left bare
  importers: none considered, the binding is not exported
--- game.ptl
+++ game.ptl (convert-to-var)
@@ -1,6 +1,6 @@
-state score = 0
+state var score = 0
 fn award(n)
-  score = score + n
+  set score = get score + n
 end
-let label = fn() "score: {score}" end
+let label = fn() "score: {get score}" end
 print(score)
dry run: 1 file(s) would change; nothing was written
```

The rewrite, over the mentions that resolve to the target:

| Where | Before | After |
|---|---|---|
| The declaration | `let x = e`, `state x = e` | `var x = e`, `state var x = e` |
| Every `=` write, in any function | `x = e`, `x += e`, `x.f = e`, `x[i] = e` | `set x = e`, `set x += e`, `set x.f = e`, `set x[i] = e` |
| A read inside a nested `fn` or lambda (a default parameter value included) | `x` | `get x` |
| A read in the declaring function | `x` | `x` |

`pub` and a type annotation stay where they are. The root
of a `set` target and the read a compound `set x += 1` implies are not given a
`get`; neither has a place to write one.

**This changes behaviour.** A function that mentions the binding stops reading
the value captured where the function was written and reads the live cell, and
a write from inside a function now lands in the binding everyone else sees.
A program that relied on the snapshot behaves differently afterwards. When no
function mentions the binding, the program does the same thing as before.

**Scoping.** The binding is visible from the statement after its declaration to
the end of the block that declares it, less every stretch where the name is
bound again: by another `let`/`var`/`state`, a parameter, a `for` variable, a
match-pattern binding, or a `fn` of that name. Mentions in those stretches
belong to the other binding and are not touched.

**Refused:**

- a file that imports the target and writes it (see [importers](#importers));
- a setting, `let X = tunable(…)` (a `var` cannot be one), a binding that is already a
  `var`, and a path that names a function.

#### Target paths

`--target` names one binding by the declarations it is written inside,
outermost first, joined by `/`:

```
step/vx                 `vx`, declared in the function `step`
build_view/row/out[2]   the second `out` declared in `row`, inside `build_view`
/score                  the module-level `score`
```

```
path    := ["/"] segment ("/" segment)*
segment := name ["[" n "]"]        n counts from 1
name    := an identifier, or Class.method for a method declaration
```

- **A segment names a declaration:** a named `fn`, or a `let`, `var`, `state`
  or `state var` binding. A parameter, a `for` variable, a match-pattern
  binding and a name first bound by a bare `x = …` are not declarations and
  cannot be named.
- **A declaration encloses what is written inside its text.** A function
  encloses its body and its default parameter values; a binding encloses its
  initializer, so `let row = fn(i) … end` encloses the lambda's body.
- **Control flow and anonymous functions are transparent.** A `let` inside an
  `if`, a loop, or a callback passed straight to a call belongs to the nearest
  declaration around it.
- **A leading `/` starts at module level.** Without one, the path matches any
  binding whose full path *ends* with it: `vx` alone is enough when the file
  has one `vx`, and `step/vx` finds `/physics/step/vx`.
- **`name[n]` is the n-th declaration called `name` directly inside its
  parent,** in source order, counting every kind of declaration, so an index
  does not move when one of them is converted. A segment without an index
  matches all of them.

The path has to match exactly one binding. Otherwise the error lists the full
path of each candidate, with its line and keyword:

```
$ petal refactor convert-to-var game.ptl --target out
convert-to-var: the target `out` is ambiguous: it matches 2 bindings
name one of them by its full path:
  /build_view/row/out[1]  (line 3, `let`)
  /build_view/row/out[2]  (line 6, `let`)
```

#### Importers

A module-level binding declared `pub` is visible to other files, so the change
follows it into them. An importer may read an exported `var` and
[never write it](standard-docs/modules/exporting.md#an-exported-var-is-read-only-to-importers):

| In the importing file | What happens |
|---|---|
| A bare read inside a function (`import m: x`, or a plain `import m`) | gains `get` |
| A bare read at the file's top level | left alone |
| A qualified read, `m.x` | left alone: it reads the current value wherever it is written |
| A write: `x = …` or `m.x = …` through the module's name | **the whole change is refused** |

Importers are looked for in one of two places. The report says which, and
names every importer it found:

- **`--from <file>`** (repeatable) — the entry file of a program that uses the
  module. Its imports are followed and every file reached is considered. The
  same flag, with the same meaning, as [`suggest --from`](#options).
- **Otherwise, a directory scan** — every `.ptl` file under the target's
  project root: the nearest directory at or above the target that holds a
  [`petal.toml`](#packages--show-the-project-and-the-libraries-available), or the target's own
  directory when there is none. An importer that lives outside that directory
  is not found, and is not rewritten; name its program with `--from`.

Either way each candidate's imports are resolved the way a compile resolves
them, so a file is an importer only if its `import` really lands on the target
file. A file that re-exports the name (`pub import m: x`) passes it on, and
the files that import *it* are importers too.

#### The gate

Before anything is written, every file that would change, and every `--from`
file, is compiled with all the edits in place. Each must compile, or nothing
is written.

One allowance, because the commonest reason to run an operation is a file
that does not compile yet: a file that already failed may keep the compile
errors it had, and gain none. A file with three bindings to convert gets there
one conversion at a time, and each run names it in a `note:`. A file that
failed for another reason (an import that does not resolve here, say) is a
refusal; pass `-I <dir>` so it can be compiled.

#### Options

- `--target <path>` — the binding to change ([target paths](#target-paths)).
  Required by `convert-to-var`.
- `--from <file>` — see [importers](#importers). Repeatable.
- `--dry-run` — print the change as a unified diff on stdout and write
  nothing. Everything else, the gate included, runs as usual.

### `ir-equal` — Are two files the same program?

```
petal ir-equal <a.ptl> <b.ptl>          # exit 0 equal, 1 different, 2 can't tell
petal ir-equal --json <a.ptl> <b.ptl>   # {"equal": bool, "diff"?: {...}}
petal ir-equal --named-args <a.ptl> <b.ptl>
```

Compiles both files and compares their IR, ignoring everything positional:
spans, comments, whitespace, and the numeric ids of terms, blocks and constants
(constants are compared by value). `<a.ptl>` is the original; reported
differences point at its line and column.

The exit code is a three-way answer: **0** equivalent, **1** different (the
first difference is printed), **2** a side failed to compile. Exit 2 means
"can't tell" and must not be read as "not equal". `--json` mirrors this:
`{"equal": true}`, `{"equal": false, "diff": {location, what, left, right,
line, column, position}}` (`position` is `"line:column"` as one string), or
`{"equal": false, "error": "..."}`.

Two things are deliberately treated as semantic, so a difference in them is
reported:

- **Variable names.** Petal keeps binding names in the IR and hashes them into
  `state` keys, so a rename is a difference.
- **Call structure.** A `state` slot is keyed by the call path that reaches
  it, so extracting a helper, inlining one, moving a call to another function,
  or adding an earlier call to the same callee in the same function all change
  which state slots the callees reach. `ir-equal` reports these as different
  even in a program with no `state` — it compares the IR, not reachability.
  Reformatting, renaming a local that is not a callee, and reordering unrelated
  statements stay IR-equal.

- **Argument names.** A call records the name each argument was written with,
  so `f(1, 2)` and `f(x: 1, y: 2)` differ: whether they mean the same thing
  depends on what `f` is. `--named-args` answers that instead of refusing. Two
  calls that differ only in how their arguments are written are accepted when
  the callee is known for certain on both sides — followed back through
  bindings, captures and imports to the `fn`, overload set, lambda or
  constructor it must be — and both calls select the same overload variant and
  put every argument in the same parameter. Arguments are still paired in the
  order written, so a rewrite that reorders them is a difference however they
  are named; and a callee that cannot be pinned down (a parameter, a method
  dispatched at runtime) is a difference as before. This is
  the proof [`suggest --apply`](#suggest--suggest-safe-refactors-for-a-file)
  holds its named-argument rewrites to.

When a refactor is meant to move calls, prove it with a run diff
(`tools/verify.ts`, see [dev/refactor-verification.md](dev/refactor-verification.md))
rather than `ir-equal`.

### `lsp` — Serve the language server

```
petal lsp
```

Speaks the Language Server Protocol over stdio (Content-Length-framed
JSON-RPC). It takes no file and no options: documents arrive over the
protocol. Editors spawn this as a child process.

It provides full-text document sync, diagnostics on open and change, hover,
go-to-definition, completion, and document symbols (the file's outline: its
functions, bindings, classes with their fields, and enums with their
variants). The loop exits on an `exit` notification or at EOF.

Completion, hover and go-to-definition follow imports into other files and
know the members of an enum (`Kind.` offers its variants, a variant value
offers its fields and data), and completion works while the line being typed
does not parse yet. It does not format, rename or offer code actions; use
`petal fmt`, `petal migrate` and `petal refactor` for those.
Columns are UTF-16 code units unless the client offers UTF-8 or UTF-32 alone
(`positionEncoding`). A script written for a host that puts names in scope
without an import is analyzed as that host compiles it when its project's
`petal.toml` says so ([`[host]`](standard-docs/modules/manifest.md#host)). The
exact requests, how a document is analyzed and how positions are counted are
in [The language server](internals/lsp.md).

### `mcp` — Serve the language tools to coding agents

```
petal mcp [--rebuild <Cargo.toml>]
```

A [Model Context Protocol](https://modelcontextprotocol.io) server over stdio,
for AI coding agents: one JSON-RPC 2.0 message per line, nothing but protocol
messages on stdout. It takes no file: snippets arrive as tool arguments. To
use it, add it to the agent's MCP config, for example:

```json
{
  "mcpServers": {
    "petal": {"command": "petal", "args": ["mcp"]}
  }
}
```

It offers six tools, each a wrapper of a command on this page run on a
snippet:

| Tool | Runs |
|------|------|
| `TestSnippet({code, trace?})` | `run` (stdout, stderr and exit code; `trace: true` adds `--record-trace`'s per-term trace), then `test` when the snippet has `test` blocks |
| `LintSnippet({code})` | `lint --json --single-file` |
| `ExplainTerm({code, term})` | `explain --json --term <term>` |
| `ShowStage({code, stage, json?, all?})` | `show <stage>`, JSON unless `json: false` |
| `TraceEmits({code, seed?})` | `run --report emits --json` |
| `ProposeEdit({code, channel, emit, ...goal})` | `propose-edit --json` |

Each call writes the snippet to a temporary file and runs the command as a
child process of the same binary, killed after 10 seconds or once it prints
more than 1 MiB, so a snippet that loops or crashes fails only its own call.
A program that fails is a tool result marked `isError`, not a protocol error.
The server exits at end of input.

`--rebuild <Cargo.toml>` runs `cargo build --quiet` on that manifest before
every call, for a server started from a Petal checkout with `cargo run`: each
call then runs the code as it is now. The full tool reference, and how this
repository's `.mcp.json` starts it, are in
[dev/mcp-server.md](dev/mcp-server.md).

### `packages` — Show the project and the libraries available

```
petal packages [--json] [-I <dir>]... [path]
```

A Petal package is a directory with a `petal.toml` manifest, which names the
package, its `[dependencies]` and the host interfaces it `[requires]`;
[Packages and the manifest](standard-docs/modules/manifest.md#the-manifest) describes it. This
command prints what a script here can reach:

- **the project** — the nearest `petal.toml` at or above `path` (a file or a
  directory; the working directory when absent) — with its dependency graph
  as it resolves and the host interfaces the project and its dependencies
  require;
- **the search path**: the libraries under each `-I` directory (the
  directory itself, and each directory directly under it) and under the
  `PETAL_PATH` directories;
- **the packages bundled in the binary**, with the builtin ones marked.

```
$ petal packages app
project marble 0.1.0  /Users/me/marble/app
    tween 1.2.0  (path ../libs/tween)
        requires: audio ^1.0
        base  (path ../base)
    shapes 1.2.0  (git https://example.org/shapes tag v1.2.0 @ 9f3c2ab41d)
requires host interfaces:
    audio ^1.0  (package tween)
    ui >=0.1  (package marble)

No packages found on the search path. Point -I at a directory holding a
petal.toml, or at a directory of such libraries.

bundled in this binary:
    core 0.1.0  (builtins)
    …
    bloom 0.1.0  (requires ui >=0.1)
```

A dependency whose key differs from the package's own name is shown as
`key = name`. A package reached twice is expanded once.

`--json` emits `{ "project": …, "packages": [ … ], "bundled": [ … ],
"errors": [ … ] }`. `project` is `null` outside a project; otherwise it has
`name`, `version`, `root`, `module_dir`, `modules`, `locked`, `requires`,
`dependencies` (each with `name`, `source`, and either `package`, `version`,
`root`, `requires`, `repeated`, `dependencies` — plus `commit`, `tree` and
`vendored` for a git package — or an `error`) and
`required_interfaces` (`{interface, version, package}` across the graph).
Each `packages` entry has `name`, `version`, `root`, `module_dir`, `modules`
and `requires`; each `bundled` entry `name`, `version`, `modules`, `builtin`
and `requires`.

A `petal.toml` that will not parse is an error naming the file and the line —
here and in every command that takes `-I`, because a library the user pointed
at should say why it failed rather than go quietly missing:

```
Error: core-stdlib/bloom/petal.toml: line 2: the value of 'name' must be a quoted string or an inline table of them ({ path = "…" }), found 'bloom'
```

This command takes no source file.

### `doc` — The documented surface of a package, module or file

```
petal doc [--json | --brief] [--private] [-I <dir>]... <target>
```

Lists every `pub` item of `<target>` with its signature and its
[`@doc(…)`](standard-docs/language-guide/annotations.md#documentation): functions (an overload set is
one item, with every call form), `native fn`s, classes, enums and `pub`
`let`/`var`/`state`/`memo` bindings. For each: its kind, name, call forms
(each parameter's name, type, whether a call may leave it out, its default),
return type, file and line, and the doc. Each module's `@module_doc(…)`
comes with it, and for a package its root module's `@module_doc` (the
package's doc) and the `description` in its `petal.toml`.

Only the parser runs: nothing is compiled, so a library that needs a host
(`ui`, `bloom`) is documented without one. A comment is never
documentation, so an item with no `@doc` has no doc (`doc: null`) — which is
most of Petal's own libraries until they move their comments into `@doc`
(docs/proposals/doc-annotation.md, step 5).

`<target>` is, in this order:

- a `.ptl` file: a module of the package it is in (reported with the
  package's facts), or a loose file;
- a package directory, one holding a `petal.toml`;
- a package name (`ui`, `core`, `bloom`), found the way an import written in
  the working directory finds it: the project's own package and its
  dependencies, the `-I` and `PETAL_PATH` packages, then the bundled ones;
- one module of a package (`ui/input`, `core/math`);
- a module registered in memory: the core prelude, `std`.

A directory that is not a package (`core/` at the repository root) does not
hide the package of that name.

| Option | Effect |
|---|---|
| *(none)* | Markdown: each module's doc, then each item's signatures, body, parameters, options, examples and `file:line`. |
| `--brief` | One line per item: its signature (call forms joined by ` \| `) and its doc's summary. |
| `--json` | The report as JSON (below). |
| `--private` | Items written without `pub` too. |

An item (or a module) whose doc says `hidden: true` is left out of the text
and `--brief` forms and kept, flagged `"hidden": true`, in `--json`.

```
$ petal doc --brief doc_pkg
package doc_pkg 0.3.0 — Shapes and sums, documented.
doc_pkg (src/doc_pkg.ptl) — Shapes and sums, documented.
  fn total(xs)
  fn scale(xs, k = 2) — Scale every element by `k`.
  fn sum_all(xs) — An old name. [deprecated]
  state drawn: int = 0 — How many shapes have been drawn.
  let PHI = 1.618 — The golden ratio.
doc_pkg/shapes (src/shapes.ptl) — Classes, enums and overloads.
  class Box(x: num, y: num, w: num, h: num) — An axis-aligned box.
  fn Box.area(b: Box) -> num — The area of a box.
  enum Shape { circle(r), square(side), dot } — A shape to draw.
  fn outline(b: Box) -> nil | (b: Box, style: record) -> nil — Draw a box.
  native fn measure(text: string, size?: num, ...rest) -> float — Measure text with the host.
```

**The JSON report** is described by
[`docs/schemas/petal-doc.schema.json`](schemas/petal-doc.schema.json) and is
tagged `"schema": "petal-doc/1"`:

```
{ "schema": "petal-doc/1", "target": "doc_pkg",
  "package": { "name", "version", "description", "root", "root_module", "doc", "modules": [names] } | null,
  "modules": [ { "name", "file", "doc", "reexports": [ {"module", "canonical", "names"} ],
                 "items": [ <item> ], "error"? } ] }

<item>: { "kind": "fn" | "native_fn" | "class" | "enum" | "let" | "const" | "var" | "state" | "state_var" | "memo",
          "name", "exported", "hidden", "line", "doc",
          "receiver"?,                        # a method's class
          "forms"?: [ { "params": [ {"name", "type", "optional", "default"?, "rest"?} ],
                        "returns", "native", "host"?, "line", "doc" } ],
          "fields"?, "variants"?,             # class / enum
          "type"?, "value"? }                 # bindings

<doc>:  { "body", "summary", "params": {name: text}, "returns", "options": {key: text},
          "example": [source], "see": [names], "deprecated", "hidden", "extra": {…} }
```

- `package` is `null` for a loose file and for `std`. Its `doc` is the root
  module's `@module_doc`; `root` is a directory, or `<bundled:NAME>` for a
  package compiled into the binary.
- A module's `file` is relative to the package root (`src/menu.ptl`), the
  path given for a loose file, or `<memory:std>`.
- An item's `line` is the line of its declaration keyword (past its
  annotations); an overload set's is its first form's.
- **Overloads**: `doc` on the item is the doc of the set's first documented
  form; each form also carries its own `doc`. One `@doc` on one form
  describes the whole set; several each describe their own form.
- A **class** has one form, its constructor (the fields, returning the
  class), and its `fields`. A **method** (`fn Rect.area`) is its own item
  named `Rect.area`, with `receiver`. An **enum** lists `variants`, each
  with its payload `fields` and constant-`data` keys.
- A binding's `value` is its initializer as written, when that fits on one
  line (an `@tunable(…)` binding shows the value written, not the lowered
  call).
- In a doc, `body` and each `example` have a raw string's shared
  indentation and blank first and last lines removed; `summary` is the
  body's first sentence. `extra` is passed through as JSON.
- A module that does not parse has an `error` and no items; the command
  then exits 1 after printing the rest.

The command exits 1 when the target names nothing. It takes no `-e`.

**Consumers of the JSON** in this repo: `tools/extract-stdlib.ts`
(`docs/stdlib.json`, `npm run stdlib:json`) and `tools/gen-reference.ts`
(the generated Markdown references, `npm run reference`; see
[docs/dev/scripts.md](dev/scripts.md)). Both run it on package directories
and files rather than package names, so a `.ptl` edit is seen without
rebuilding the binary that embeds the bundled copies. The website's API
pages (petal-lang.org, `pnpm import:api`) read the same report.

### `init`, `add`, `remove`, `install`, `update`, `vendor`, `bundle` — The package manager

```
petal init [<dir>] [--name <name>]
petal add <name> (--path <dir> | --git <url> (--tag <tag> | --rev <rev>))
petal remove <name>...
petal install [--locked]
petal update [<name>...]
petal vendor
petal bundle <entry> [-o <file> | --output <file>] [--no-libraries]
```

These work on the project of the working directory (the nearest `petal.toml`
at or above it). [The package manager](standard-docs/modules/package-manager.md) is the
reference for each command, the lockfile, the cache and `vendor/`. In short:

| Command | What it does |
|---|---|
| `init [<dir>] [--name <name>]` | Writes a `petal.toml`. Never overwrites one |
| `add <name> --path <dir>` \| `--git <url> (--tag <tag> \| --rev <rev>)` | Sets a `[dependencies]` entry (`<name>` is the import name) and installs |
| `remove <name>...` | Deletes entries and installs again |
| `install [--locked]` | Resolves the graph, fetches git dependencies, verifies them and writes `petal.lock`. `--locked` fails instead of changing the lockfile |
| `update [<name>...]` | As `install`, with the named packages (or all) resolved from their sources again |
| `vendor` | Installs, and copies each git package into `vendor/<name>` |
| `bundle <entry> [-o <file>] [--no-libraries]` | Prints the graph, plus the bundled libraries the program imports (unless `--no-libraries`), as one JSON document for a host with no filesystem ([Bundles](standard-docs/modules/installing.md#bundles)) |

None of them takes `--json`. `lint`, `run` and the other compiling commands
[install on demand](standard-docs/modules/installing.md#install-on-demand); `PETAL_OFFLINE=1`
forbids fetching. `petal packages` never fetches.

### `session` — Explore changes without touching the working tree

```
petal session start <name> [--from <session>] [--freeze] [--purpose <text>] [--owner <text>] [--json]
petal session list [--json]
petal session show|status [<name>] [--json]
petal session cat <path>
petal session ls [<dir>] [--json]
petal session write <path> [--content <text> | --from-file <file>] [--reason <text>]
petal session edit <path> --old <text> --new <text> [--replace-all] [--reason <text>]
petal session rm <path> [--reason <text>]
petal session log [--json]
petal session undo [<n>]
petal session rebase [--json]
petal session commit [--dry-run] [--only <path>...] [--test] [--no-gate] [--json]
petal session materialize [--to <dir>]
petal session abandon [<name>]
petal session gc [--blob-days <n>] [--keep-unreferenced] [--json]
petal session state list [--json] | show <name> | save <name> [--from-file <f>]
                    | export <name> [--to <f>] | fork <from> <to> [--freeze]
                    | freeze <name> | unfreeze <name> | rm <name>
petal session hook
petal session install-hook [--project | --user | --settings <file>]
```

A session is a named, copy-on-write overlay on the project, kept in
`<root>/.petal/sessions.db` (the root is the nearest directory with a
`.petal/`, else the nearest `petal.toml`, else the working directory; not the
global `~/.petal` package cache). [features/sessions.md](features/sessions.md)
explains the model (live and frozen sessions, forks, state, the impact
report); the plan and its decisions are
[proposals/sessions.html](proposals/sessions.html).

A process picks its session with `--session <name>` on any command or
`PETAL_SESSION=<name>`; the flag wins, and there is no implicit current
session. An unknown name is an error. Under a session:

- every project file a command reads comes from the session's edits first,
  then from the disk (or, for a session started with `--freeze`, from the
  snapshot taken then). A module that exists only in the session imports
  like any other; files outside the project root read from the disk, and
  writing them is refused;
- the rewriting commands (`fmt`, `lint --fix`, `migrate`, `refactor`,
  `suggest --apply`, `propose-edit --apply`) write into the session, never
  the disk;
- a program's own file reads see the session too (in `petal run`, the
  `--state-storage` file), and `run` keeps `state` in the session (see
  [State between runs](#state-between-runs));
- the command prints `session: <name> @ rev N, K files overlaid` on stderr,
  and every `--json` object it prints carries a `"session"` object
  (`name`, `rev`, `status`, `frozen`, `files_overlaid`).

The subcommands (all but `start`, `list` and `gc` work on the selected
session; `show` and `abandon` also take a name):

| Subcommand | What it does |
|---|---|
| `start <name>` | Creates the session and prints `export PETAL_SESSION=<name>`. `--from` forks another session (edits, snapshot, state); `--freeze` snapshots the project so untouched files stop following the disk |
| `show`, `status` | The session, and each overlaid file: `clean`, `already-applied`, `stale` (the disk moved since the session first touched the file) or `conflict` (stale, and the three-way merge fails); `--json` adds `stale`, `conflicts` and `states` |
| `cat`, `ls` | Read a file or list a directory through the session |
| `write`, `edit`, `rm` | Change the session. `edit` replaces `--old` with `--new`, which must occur exactly once unless `--replace-all`, the way an agent's Edit tool does. Any file under the project root can be held; Petal's tools only analyse what they read |
| `log`, `undo [<n>]` | The edit history (tool and reason per edit); undo the last `<n>` |
| `rebase` | Three-way merges each stale file onto the current disk; a file that conflicts is listed and left as it was (exit 1) |
| `commit` | Writes the session to disk, all or nothing. Stale files are merged; any conflict writes nothing. First a gate compiles and lints the changed `.ptl` files as they would be written (`--test` adds `petal test` over the project; `--no-gate` skips it). `--only` commits just those paths. Petal never runs git: the paths written and removed are printed (`written`/`removed` under `--json`) for the agent to stage |
| `materialize` | Writes the session's whole view to `--to <dir>` (a fresh temp directory without it) and prints the directory; the directory must be outside the project (or under its `.petal/`) |
| `abandon`, `gc` | `abandon` closes a session. `gc` deletes the stored contents of sessions committed or abandoned more than 14 days ago, and contents nothing refers to; the edit log and the last impact report are kept. `[sessions]` in `petal.toml` sets `gc_blob_days`, `gc_sweep_unreferenced` and `gc_keep_kinds`; `--blob-days` and `--keep-unreferenced` override them ([Packages and the manifest](standard-docs/modules/manifest.md#sessions)) |
| `state …` | Named runtime state kept with the session, in the document `--state-storage` writes: list, show, save (from a file or stdin), export (to a file or stdout), fork (`--freeze` makes the copy a checkpoint), freeze, unfreeze, rm. A session needs no code change to be useful for its state alone |
| `diff [<name>]` | The impact report: a one-paragraph summary, then per file the values and declarations changed (`--hunks` adds the line diff), whether the IR changed, the footprint (what the session writes) and reach (what that can affect), what is guaranteed unchanged, state slots and emit sites reached, natives newly called, and caveats where the analysis is not exact. The base is the disk, or the snapshot of a frozen session; `--against <session>` compares with another session's view (a fork with its parent). `--level text\|syntax\|ir\|flow\|state\|visible\|effects` stops early; `--dynamic [--state <name>] [--runs <n>]` also runs both versions from the session's state and diffs what each call site emits. `--json` prints the report ([`docs/schemas/session-impact.schema.json`](schemas/session-impact.schema.json)). The latest report is stored with the session (attachment `impact-report`/`latest`) and survives `gc` |
| `interfere <a> <b>` | Whether two sessions can be combined: `independent`, `textual_only`, `interacting` (one writes what the other's changes reach) or `conflicting` (both set one declaration or literal differently), with evidence and advice (`--json`). Advice for whoever merges, not a gate: it exits 0 whatever the verdict |
| `merge <a> <b> [<more>…] --into <new>` | Builds a new session, never touching the disk: each source's edits are three-way merged in order onto what the new session has so far (starting from the disk, so stale sources are rebased). `.ptl` files merge declaration by declaration first, then line by line; `commit` and `rebase` use the same merge for stale `.ptl` files. A file that does not merge keeps the earlier version, is reported and stored with the new session (attachment `merge`/`conflicts`), and the exit status is 1. Then the pairwise interference verdicts and the new session's diff summary. Test and commit the new session like any other |
| `hook`, `install-hook` | The Claude Code redirect hook, and installing it; see [Agents and the redirect hook](#agents-and-the-redirect-hook) |

#### Agents and the redirect hook

An agent's built-in Read, Edit and Write tools go to the disk, around the
session. `petal session install-hook` closes that hole for Claude Code: it
adds a PreToolUse hook to the project's `.claude/settings.json` (the nearest
directory with a `.claude/`, else the git root; `--user` writes
`~/.claude/settings.json`, `--settings <file>` any file). Running it again
changes nothing, and an older entry of its own is brought up to date. The
entry is

```json
{ "matcher": "Read|Edit|Write|MultiEdit|NotebookEdit|Bash",
  "hooks": [{ "type": "command", "command": "petal session hook || true" }] }
```

(`|| true`: an old `petal` without the subcommand exits 2, which would block
every tool call.)

`petal session hook` reads the PreToolUse payload on stdin. It does nothing
unless `PETAL_SESSION` (or `--session`) is set **in Claude Code's own
environment** (`PETAL_SESSION=x claude`, or `"env": {"PETAL_SESSION": "x"}`
in `.claude/settings.local.json`; an `export` inside the agent's Bash tool
does not reach hooks) and the project has a session store. Then, for a file
inside the project root:

| Tool | What the hook does |
|---|---|
| Read | Allowed as is when the session's view equals the disk. Otherwise denied, with the session's text, numbered like Read (`offset`/`limit` honoured), as the reason |
| Edit, MultiEdit | Applied to the session (exact unique match, or `replace_all`; a MultiEdit is all or nothing) and denied, the reason saying so, or giving the edit error |
| Write | Written to the session and denied, the reason saying so |
| NotebookEdit | Denied: notebooks are not redirected |
| Bash | Allowed. A command that plainly writes a project file (`sed -i`, `perl -i`, `> file`, `tee`, `cp`/`mv` into, `rm`, `touch`) gets a warning (`additionalContext` and `systemMessage`); the shell is not parsed, so `cd sub && echo > x` or a script goes unseen |

Files outside the root, and under `.git/`, `.petal/` or `.claude/`, are left
alone. An unknown session name denies the call rather than letting it write
the disk. Every change lands in the edit log as `hook:<Tool>`.

One limit comes from Claude Code: it checks an Edit's `old_string` against
the disk file (and that the file was read) before any hook runs, and a call
that fails that check never reaches the hook. An Edit therefore works while
its old text is still on disk; text that exists only in the session is
edited with `petal session edit` or the MCP `SessionEdit` tool, or the file
is rewritten with Write. The redirected results say so to the model.

### `explain` — Show the value chain that produced a term

```
petal explain [--json] --term <name|id> <file.ptl>
petal explain [--json] --term <name|id> -e '<code>'
```

Runs the program with tracing on, then walks backward from the target term
and prints every recorded value along the chain of ancestors. It answers "why
does `x` have this value?". [features/provenance.md](features/provenance.md)
shows how `explain`, [`graph`](#graph--one-query-one-result-shape) and emit
tracing answer different questions about one value.

```
$ petal explain --term total -e 'let a = 2
let b = 3
let total = a * b'
Explain t142 (total):
  Provenance chain:
    => t142 total [line 3, column 13] = 6
     . t140 - [line 3, column 13] = 2
     . t141 - [line 3, column 17] = 3
     . t138 a [line 1, column 9] = 2
     . t139 b [line 2, column 9] = 3
```

`--term` accepts a variable name (`--term total`), a bare term id
(`--term 142`), or the `t`-prefixed form (`--term t142`). A name resolves to the
last term bound to it.

With `--json`, returns
`{name, term_id, output, chain: [{term_id, op, name, value, line, column, boundary}, ...], complete, truncated}`,
where `output` is what the program printed. An error is the JSON error object.

### `propose-edit` — Propose source edits that change an emitted value

```
petal propose-edit [--v1] --channel <name> --emit <n>
                   ((--arg <k> | --native-arg <k> | --value) [--field <path>]
                    (--to <value> | --by <delta> | --at-most <v> | --at-least <v>
                     | --within <lo>..<hi>))...
                   [--allow <sel>]... [--deny <sel>]...
                   [--configurable <var>]... [--static <var>]...
                   [--alternatives N] [--explain] [--config-strict]
                   [--tol T] [--max-runs N] [--max-wall S] [--max-screen N] [--allow-respell]
                   [--seed N] [--frames N] [--collateral CHANNEL=W[,CHANNEL=W...]]...
                   [--apply [--pick N]] [--json] <file.ptl>
```

Works backwards from an emitted value: given where the user dragged
something, it proposes the source edits that would put it there. This is the
writing half of direct manipulation. See
[features/direct-manipulation.md](features/direct-manipulation.md).

By default it runs the program again speculatively, with each candidate
literal nudged, effects suppressed and random draws replayed, and measures how
the goal moves. It solves through function calls, loops, records and math,
verifies each answer by running it, and ranks the alternatives. The plan is
[dev/direct-manipulation-plan.md](dev/direct-manipulation-plan.md).

**The v1 engine** (the legacy literal-only engine, `--v1` only) runs the
program once with emit tracing and inverts the arguments of the call that made
the emit: a literal, a binding, or `+ - * /` arithmetic. It proposes nothing
for a value that comes out of a function call, takes only `--arg … --to` goals
on one emit, and refuses the flags marked (not `--v1`) below. Its text and
JSON output are unchanged.

The current engine (first shipped as "v2") became the default after the
examples study (plan §5, M5). Before that, a request with only v1-shaped flags
(`--arg … --to`, `--configurable`, `--static`) got the v1 engine; it now gets
the default engine, whose text and `--json` output have a different shape
(below; the header still reads `engine v2` and the JSON `engine: "v2"`). A
script that parses v1's output must pass `--v1`. `--configurable` /
`--static` without `--v1` mean `--allow` / `--deny`, which are stricter than
v1's preferences: an `--allow` naming literals is exact. The default engine
keeps an int literal an int unless `--allow-respell` is given, so `--to 42.5`
on `let x = 20` misses by 0.5 where v1 proposed `32.5`.

#### The default engine

Use `run --report emits` first to find the emit's address. For this file,
where the position comes out of a helper:

```petal
import io
let gap = tunable(30.0)
fn place(i)
  return 20 + i * gap
for i in range(0, 4) do
  push_output(symbol("shapes"), place(i))
```

```
$ petal propose-edit --channel shapes --emit 2 --native-arg 1 --by 25 sketch.ptl
engine v2 · seed 0 · 32 runs
goal: shapes[2] native-arg 1 (push_output, line 7): 80 -> 105
3 alternatives:
  1. [verified, config] set `gap` to 42.5 (line 2); also moves 2 other emits
       line 2 `gap`: 30.0 -> 42.5
       reaches 105 · moves 2 other values (norm 1.5811) · score 1.7895
  2. [verified] change `20` to 45 in `place` (line 4); also moves 3 other emits
       line 4 in fn place: 20 -> 45
       reaches 105 · moves 3 other values (norm 1.7321) · score 3.6071
  3. ...
Apply one with --apply --pick N; narrow with --allow/--deny; see why with --explain.

$ petal propose-edit --channel shapes --emit 2 --native-arg 1 --by 25 --allow fn:place --apply sketch.ptl
```

#### v1 (legacy, `--v1`)

For this file:

```petal
import io
let x = 10
let offset = 5
push_output(symbol("shapes"), x + offset)
```

```
$ petal run --report emits sketch.ptl

Channel 'shapes' (1 emit):
  [0] push_output [line 4] <- 15
      native args: [0, 15]
      arg 0: computed
      arg 1: computed

$ petal propose-edit --v1 --channel shapes --emit 0 --arg 1 --to 42.5 sketch.ptl
2 proposals:
  1. set `x` to 37.5 (line 2)
  2. set `offset` to 32.5 (line 3)
Narrow with --configurable <var> / --static <var>, or apply one by hand.

$ petal propose-edit --v1 --channel shapes --emit 0 --arg 1 --to 42.5 --static x --apply sketch.ptl
1 proposal:
  1. set `offset` to 32.5 (line 3)
Applied.
```

Goals:

- `--channel <name> --emit <n>` — which emit: the output channel and the
  0-based index in it (the `index` of `run --report emits`). A goal binds to
  the channel and emit given last before it, so goals can address several
  emits (a `--v1` request has one).
- `--arg <k>` — argument `<k>` (0-based) of the user-file call that made the
  emit.
- `--native-arg <k>` (not `--v1`) — raw argument `<k>` of the native that made
  the emit, before any conversion: a draw native truncates its coordinates to
  ints in the command it emits, and this is the value it was handed.
- `--value` (not `--v1`) — the emitted value itself.
- `--field <path>` (not `--v1`) — a path into the addressed value, dot-separated,
  numbers indexing lists: `center.0`, `points.2.x`.
- `--to <value>` — the goal, written as source text: `55`, `2.5`, `true`,
  `hello`. The default engine answers numbers; a non-number goes to the v1
  engine (and comes back unverified).
- `--by <delta>` (not `--v1`) — the goal is the baseline value plus `<delta>`.
- `--at-most <v>`, `--at-least <v>`, `--within <lo>..<hi>` (not `--v1`) — a range
  goal: anywhere up to `v`, from `v` up, or from `lo` to `hi` (inclusive;
  `--within 0..1280`, `--within -1.5..2`). A goal takes exactly one of
  `--to`, `--by` and these; for both bounds use `--within`. A range that
  already holds at the baseline asks for no edit: alone, the report says
  `the goal already holds at the baseline (coins[0].y = 2.5 ≤ 3)` and
  proposes nothing; beside other goals, it is left free unless a step would
  push the value out, and then it is held inside. A range that does not hold
  is solved to one tolerance inside the bound it is past, and verified by
  the bound itself: `--tol` is that margin, not slack (`--at-most 3` is not
  met by `3.0001`). The description says how it went: `…; coins[0].y ≤ 3
  (was 3.4, now 3)`, or `keeps p[0].y ≤ 3.5 (was 3, now 3.5)` for one that
  held already.

Which literals may move (not `--v1`):

- `--allow <sel>` / `--deny <sel>` — selectors: a binding name, `line:N`,
  `fn:NAME` (literals in that function's body), `knob` (alias `config`: every
  setting's literals and every `tunable` literal, one tier), `user` (all user code). One
  literal: `at:FILE:LINE:COL` (1-based, any column inside the literal's text;
  `FILE` is a path suffix like `core/level.ptl`, or the file's display name)
  or `at:LINE:COL` in the entry file, and `term:N`, the `term` that `--json`
  reports for each candidate and change (valid for the same source only).
  So a number in level data can be chosen without a `tunable` marker:
  `--allow at:core/level.ptl:41:12`. These lift a default
  exclusion: `state-init`, `structural` (a literal that only picks a branch or
  a loop bound), `rng` (one that only feeds a random draw), `path-deps`, and
  `lib` (library literals are screened for the report, never edited).
  Repeatable. An `--allow` naming literals is exact: only those move.
- `--configurable <var>` / `--static <var>` — the v1 engine's spellings: by
  default, `--allow <var>` / `--deny <var>`; under `--v1`, a variable to
  prefer / never edit.
- `--knob-strict` (alias `--config-strict`) — v1's rule: once the program has
  a setting (`let X = tunable(…)`) or a
  `tunable` that marks a literal, only knobs (settings and `tunable`
  literals) move when they can. Without it, knobs are preferred by cost (one
  weight for both marks, or both together), and the rest are still offered.
- `--best-effort` (not `--v1`) — one answer or an error, for a host that
  cannot show alternatives or let the author select lines (petal-sdl's edit
  mode, a C embedder). Knobs move alone when they can reach the goal; a
  `rigid` literal, or one that reaches the goal only through a `const`
  binding, never moves; of the rest, the cheapest tier (the same cost weight)
  moves, and when several literals tie each is moved by the amount that
  produces an equal share of the change on its own. The answer is verified by
  a re-run like any other. A goal no edit reaches (`no edit reaches the goals:
  …; misses the goal by 57.926`), or one no literal can move (`nothing can
  move the goals: …`), is an error, and with `--apply` nothing is written. The
  `--json` report says `"policy": "best_effort"`; a JSON request asks for it
  with `"policy": "best_effort"` (or `"best_effort": true`). See
  [direct-manipulation.md, "Best
  effort"](features/direct-manipulation.md#best-effort).

Other options:

- `--alternatives N` (not `--v1`) — up to `N` alternatives (default 3).
- `--explain` (not `--v1`) — add the pipeline log and the candidate table: every
  literal found, whether it was excluded and why, its measured sensitivity
  and its cost weight.
- `--tol T` (not `--v1`) — how close is close enough, for every goal. The
  default is half a pixel for the raw argument of a native that emits ints,
  else `1e-6 · max(|target|, 1)`.
- `--max-runs N`, `--max-screen N` (not `--v1`) — the speculative-run budget
  (default 200) and the most literals screened (default 256).
- `--max-wall S` (not `--v1`) — the session's wall-clock budget in seconds
  (default 5). Whichever budget runs out first ends the session; the text
  header says which (`stopped: run budget (200 runs; raise --max-runs)`,
  `stopped: wall clock (5 s; raise --max-wall)`, or `converged within
  budget`), and `--json` has it as `diagnostics.stopped_by`: `"runs"`,
  `"wall"` or `"converged"`, next to the budgets it ran with (`max_runs`,
  `max_wall_ms`).
- `--allow-respell` (not `--v1`) — let an int literal become a float (`10` →
  `10.5`).
- `--collateral CHANNEL=W[,CHANNEL=W...]` (not `--v1`, repeatable) — how much
  what moves on a channel counts, so "platforms matter more than coins" is
  `--collateral solid=10` rather than a `--by 0` pin on every platform. A
  channel not named weighs 1; the last weight given for a channel wins. The
  collateral score counts each other emit by its share (how far it moved
  relative to the drag, at most 1) and compresses the sum above 1
  logarithmically, so ten coins moving cost little more than five. A weight
  `W` above 1 adds `(W - 1) × share` on top of that, *uncompressed*: one
  platform moved as far as the drag costs 10 at weight 10 and 100 at weight
  100, against about 2.4 for four coins at weight 1. A weight below 1 scales
  the channel's share down inside the compressed count, and 0 leaves the
  channel out. The solver's step weighs the channel's rows by `W` too, so it
  steers away from moving that channel rather than only ranking such edits
  lower. A named channel with no emit gets a warning. The report echoes
  `collateral_weights` and each collateral item's `weight`; the text header
  lists them.
- `--seed N` (not `--v1`) — the random seed, default `PETAL_SEED`, else 0. It is
  echoed. Pass the same `--seed` to `run --report emits` so both agree on which
  emit is which when the script draws random numbers.
- `--frames N` (not `--v1`) — run `N` frames for real first (each from the top
  with `state` carrying, as `run --runs N` does; the script's prints are not
  echoed), then solve frame `N + 1` against the state frame `N` left, frozen.
  A goal can then address a value that lives in state, or an emit that only
  appears after a few frames; `--emit` indexes frame `N + 1`'s emits. Literals
  that only initialize `state` are excluded then (the running program has
  already used them; `--allow state-init` lifts that). The report echoes
  `frames` (the text header says `after N frames`). Default 0, a fresh stack.
- `--apply` — write the edit. Under `--v1`: only when every goal resolves to
  exactly one proposal. Otherwise the one `--pick N` names (1-based); without
  `--pick`, the only alternative, or the only verified one when the others are
  unverified (`Applied alternative 2, the only verified one, (set `y` to 23.0
  (line 3)) to sketch.ptl.`); with several verified ones it refuses. What it
  writes must be verified. Every file it touches is written (an edit can land
  in an imported file).
- `--json` — the result as JSON.

The default engine's `--json` is one object (frozen by
`cli/tests/cli_propose_edit_v2.rs`;
fields are only ever added):

```
{ engine: "v2" | "v1", seed, frames, collateral_weights: {CHANNEL: W, ...},
  goals: [{ channel, emit, kind: "arg"|"native_arg"|"value", index, path,
            key: {chain_hash, path_hash, occurrence}, callee, line,
            to, by, at_most, at_least, within: [lo, hi] | null,
            baseline, target, tolerance, holds_at_baseline }],
  alternatives: [{ rank, engine, verified, description, kind, score,
                   score_parts: {edit, collateral, count, respelled, regime, rng, error},
                   max_error, misses, achieved, predicted, iterations,
                   config_only, stateful, regime_changed, rng_order_changed, rng_difference,
                   changes: [{ term, file, path, line, span, binding, function, site, config,
                               old, new, old_text, new_text, respelled }],
                   edits: [{ file, path, span, new_text }],
                   collateral: { norm, items: [{ channel, callee, line, max_move, key,
                                                  emit, arg, path, moved, label, weight }] },
                   rejections: [rejection] }],
  candidates: [{ term, file, line, span, value, is_int, binding, function, site, config,
                 hint, origin, distance, focus, in_goal_frame,
                 flags: {through_var, through_state, state_init, through_rng, structural, hint_bound},
                 loaded, eligible, ineligible_reason, quality, column, weight, clock_coupled }],
  diagnostics: { runs, wall_ms, suppressed, budget_exhausted,
                 stopped_by: "runs"|"wall"|"converged", max_runs, max_wall_ms, warnings, discovered,
                 eligible, screened, measured, truncated, subsets_predicted, subsets_verified,
                 rejected_runs, rejections: [rejection] },
  explain: [line, ...] | null,
  applied: { pick, picked_by: "pick"|"only_verified", description, files } | null }

rejection = { summary, message, file, path, line, column, condition, runs,
              tried: [{ term, line, old_text, value }] }
```

A speculative run that raises an error (a failing `assert`, usually) is not
taken: the solver shortens its step and tries again. So an `assert` between
two literals is a constraint DM respects (see
[features/direct-manipulation.md](features/direct-manipulation.md#constraints-between-literals-assert)).
An alternative's `rejections` say which errors ruled out the runs its solve
tried, one entry per error: `summary` for people
(`assertion failed at level.ptl:41 (x1 >= x0)`, then the assert's message
if it has one), the `message` without its
position, where it was raised, the `assert`'s `condition` as written, how many
`runs` raised it, and the literals the first of them had moved (`tried`). The
text output prints each under its alternative:

```
  1. [unverified] change `5.5` to 3.55 (line 6); moves nothing else; misses the goal by 1.050; rejected beyond it: assertion failed at beetle.ptl:3 (x1 >= x0)
       line 6 beetle(x1:): 5.5 -> 3.55
       reaches 3.55 · off by 1.05 · score 210.6855
       rejected: assertion failed at beetle.ptl:3 (x1 >= x0) · 3 runs, first at `5.5` -> 2.5 (line 6)
```

`diagnostics.rejected_runs` counts every rejected run of the request, and
`diagnostics.rejections` groups them the same way (the text output prints
those when no alternative shows one: a subset whose every step failed).
Probing runs that fail are reported on the candidate instead (`quality` is
`errored`).

A change's or a candidate's `site` says where in its expression the literal
is written, or is `null` when it is a binding's whole value or an operand:
the argument of a call (`thorns(x:)`, by the written argument name, else the
callee's parameter name, else `push_output(arg 1)`), a record field
(`spawn(cfg:).speed`) or a list element under the binding that holds it
(`rows[3].x`). The text output prints it after the line
(`core/level.ptl:41 rows[3].x: 40 -> 43`), and the candidate table of
`--explain` shows it too, so rows of level data are told apart.

`config_only` and a change's `config` mean a knob: a setting's literal or a
`tunable` literal, which direct manipulation treats as one tier (the text
output tags such an alternative `[config]`). A candidate's `config` is the
setting marker (`let X = tunable(…)`) and its `hint` says whether a `tunable`
hint marks it, so a client can show which marker a number carries; its
`weight` is the same for either.

A candidate's `distance` counts the call, definition and cell edges from
the goals; `focus` is the same along only the parts of values the goals read
(the field, the list element), or `null` when only other parts depend on the
literal. Focused literals are screened and measured first. A `--by 0` goal
holds its value: what moves only held goals is screened after what moves the
others, and held goals do not count toward the size of the subsets tried
(three goals and a pin still get the single literals and three-literal
tuples that three goals get; the pin is checked by verification).

`max_error` is in units of each goal's tolerance (at most 1 means the goal
is met; a range goal counts 0 inside and `1 + distance / tolerance`
outside); `misses` is each goal's distance in its own units (a range's: how
far outside it the value is). A range goal has `target: null` and its bound
in `at_most`, `at_least` or `within`; `holds_at_baseline` says the baseline
already meets a goal. `verified`
means the rounded edit was re-run and met the goals. `collateral` lists the
other emits the edit moves, one item per emit; numbers inside containers
count (a list of records, a record in a record). An item's `emit` is the
`--emit` index on its channel, `arg` and `path` (a `--field` path) the number
that moved most, `moved` how many of its numbers moved, and `label` all of
that for people (`lives[0].2.x +2`); the text output lists the labels. Spans carry 1-based line/column and
character offsets. The EmitKey hashes are 64-bit hex strings.

v1 (`--v1`) `--json` is unchanged: one entry per goal under `goals`
(`{arg, goal, proposals}`), plus the flat `arg`/`goal`/`proposals` keys when
there is exactly one goal; each proposal is
`{description, variable, shared, config, span, new_text}`.

Declaring knobs in the source as settings (`let X = tunable(…)`) narrows v1
proposals without flags: settings are treated as configurable and every other
binding as static. The default engine reads settings,
`tunable(x, min, max, step)` and
`rigid(x)`
(see [core/dm builtins](standard-docs/builtins/dm.md)).

### `show` — One stage of the compiler's work

```
petal show tokens|ast|ir|bytecode|static [options] <file.ptl>
```

Each stage has a section below, after what they share.

### Dump format conventions

The four stage dumps — [`show tokens`](#show-tokens--lexer-token-stream),
[`show ast`](#show-ast--parsed-ast),
[`show ir`](#show-ir--compiled-ir-term-graph), and
[`show bytecode`](#show-bytecode--bytecode-lowering) — share these
conventions, documented once here and referenced from each section.

**Spans.** Lines and columns are 1-based; span ends are exclusive (one past
the last character); byte offsets, where present, are 0-based.

- *Text dumps* print spans as `@line:col-line:col`, collapsed to `@line:col`
  when the end adds nothing (a single-character AST span; IR term lines,
  which print only the start). A location in a non-entry file is prefixed
  with the file's display name: `@std:21:1`.
- *JSON dumps* use compact arrays. Token rows carry a 4-element
  `[startLine, startCol, endLine, endCol]`. The AST and IR dumps share the
  lossless **SourceSpan** encoding
  `[startLine, startCol, startOffset, endLine, endCol, endOffset]`, with a
  seventh element — the `source_map.files` index — appended only when
  nonzero (non-entry file).

**Id prefixes.** In text dumps every id kind gets a prefix; in JSON the same
ids are bare integers (see the schema sections below for which field is
which):

| Prefix | Names | Appears as |
|--------|-------|------------|
| `tN` | TermId — a node in the IR term graph | `t117` |
| `rN` | register index in a frame / function register file | `r0` |
| `cN` | ConstantId — index into the constant table | `c3` |
| `fnN` | FunctionId (`fn0`); the bytecode text abbreviates it to `fN` (`closure f0`) | `fn0`, `f0` |
| `blockN` | BlockId | `block1` |
| `kN` | state key (a `u64`) — bytecode text, decimal; the IR text prints the same key as `key=0x…` hex | `k677…`, `key=0x5dff…` |
| `slotN` | loop-cursor slot (bytecode only) | `slot0` |

A state key names the *declaration*; the slot it selects at runtime is that key
plus the call path that reached it (see
[state-call-paths.md](dev/state-call-paths.md) §2). The path
is a runtime value, so no static dump prints one — what the dumps carry is its
static half: a call term's `call_site` id in `show ir --json`, and `popN` on a
`state_read`/`state_write` in the bytecode text (the number of enclosing loop
steps the access drops to land on its declaration's slot, omitted when zero). A
live path appears only in host state dumps (as `counter#1/[3]/count`).

**Defaults are omitted in JSON.** Every JSON dump skips a field whose value
is its default — a `null` option, a `false` boolean, an empty
array/string/map — and readers must treat absence as the default. (Token
rows omit `value` on unit tokens; the AST omits `exported`/`is_var`/`ty`/…;
the IR omits `name`/`inputs`/`child_blocks`/… .) The one exception is the
structured `inst` object in the bytecode JSON, whose operands keep explicit
`null`s so each opcode has a fixed field set.

**Contract vs. debug view.** Exactly one dump is a stable interchange
format: the unfiltered IR JSON (`show ir --json`), which `run --ir` /
`check --ir` load back and foreign front-ends emit (see
[ir-as-target.md](dev/ir-as-target.md)). Everything else — all four text
forms, the tokens/AST/bytecode JSON, and the filtered `--user-only` IR view
— is a debug view: kept accurate here, but versionless and subject to
change, and not loadable by anything.

### `show tokens` — Lexer token stream

```
petal show tokens <file.ptl>
petal show tokens -e '<code>'
petal show tokens --json <file.ptl>
petal show tokens --json -e '<code>'
```

Outputs the flat token stream produced by the lexer, with source spans. Useful for debugging tokenization and verifying operator/keyword recognition.

**Text output** (default) — one token per line: index, kind, quoted value
(when the token carries one), and compact span:

```
0: Let @1:1-1:4
1: Ident "x" @1:5-1:6
2: Assign @1:7-1:8
3: Int 1 @1:9-1:10
4: Plus @1:11-1:12
5: Int 2 @1:13-1:14
6: Eof @1:14-1:14
```

**JSON output** (`--json`) — array of uniform rows:

```json
[
  {"kind": "Let", "span": [1, 1, 1, 4]},
  {"kind": "Ident", "value": "x", "span": [1, 5, 1, 6]},
  {"kind": "Assign", "span": [1, 7, 1, 8]},
  {"kind": "Int", "value": 1, "span": [1, 9, 1, 10]},
  {"kind": "Plus", "span": [1, 11, 1, 12]},
  {"kind": "Int", "value": 2, "span": [1, 13, 1, 14]},
  {"kind": "Eof", "span": [1, 14, 1, 14]}
]
```

#### Token JSON Encoding

Every row has the same shape — `{"kind", "value"?, "span"}`:

- `kind` — the token's variant name (see the table below).
- `value` — present only on value-carrying tokens. `Int`/`Float` values are
  JSON numbers; `String`/`Ident` (and `JsxTagName`/`JsxText`/`Color`) values
  are JSON strings. Unit tokens omit the field entirely.
- `span` — `[startLine, startCol, endLine, endCol]` per the shared span
  rules ([Dump format conventions](#dump-format-conventions)); token rows
  are the one 4-element span form — no byte offsets. The text form prints
  the same span as `@startLine:startCol-endLine:endCol`.

Kind names:

| Category | Examples |
|----------|---------|
| Keywords | `"Let"`, `"Var"`, `"Set"`, `"Fn"`, `"If"`, `"Else"`, `"For"`, `"In"`, `"While"`, `"Match"`, `"Return"`, `"Break"`, `"Continue"`, `"State"`, `"Memo"`, `"Enum"`, `"Const"`, `"Get"`, `"Import"`, `"Pub"`, `"Export"`, `"End"`, `"Then"`, `"Do"`, `"ElseIf"` (`else if` on one line, as one token), `"Elsif"`, `"When"`, `"True"`, `"False"`, `"Nil"` |
| Operators | `"Plus"`, `"Minus"`, `"Star"`, `"Slash"`, `"Percent"`, `"PlusPlus"`, `"Eq"`, `"Ne"`, `"Lt"`, `"Le"`, `"Gt"`, `"Ge"`, `"And"`, `"Or"`, `"Bang"`, `"Assign"`, `"PlusAssign"` (and `MinusAssign`, `StarAssign`, `SlashAssign`, `PercentAssign`, `ConcatAssign`, `CoalesceAssign`), `"DoubleQuestion"`, `"QuestionDot"`, `"Pipe"`, `"Bar"`, `"At"` |
| Delimiters | `"LParen"`, `"RParen"`, `"LBrace"`, `"RBrace"`, `"LBracket"`, `"RBracket"`, `"Comma"`, `"Dot"`, `"Colon"`, `"Arrow"`, `"DotDot"`, `"DotDotDot"` |
| Special | `"Newline"`, `"Eof"` |
| Value-carrying | `{"kind": "Int", "value": 42, …}`, `{"kind": "Float", "value": 3.14, …}`, `{"kind": "String", "value": "hello", …}`, `{"kind": "Ident", "value": "myVar", …}` |

### `show ast` — Parsed AST

```
petal show ast <file.ptl>
petal show ast -e '<code>'
petal show ast --json <file.ptl>
petal show ast --json -e '<code>'
```

Outputs the parsed abstract syntax tree — an array of `Stmt` nodes. Useful for verifying parser behavior and understanding the tree structure before compilation.

A declaration's `@doc(…)` ([Documentation](standard-docs/language-guide/annotations.md#documentation))
shows as a `Doc` line above it in the text dump, one line per field under it
(strings with their shared indentation removed), and as the statement's `doc`
object in JSON (absent when there is none). A file's `@module_doc(…)` is not
a statement: the text dump opens with a `ModuleDoc` line, and the JSON
becomes `{"module_doc": {…}, "stmts": [ … ]}` for such a file only.

**Text output** (default) — a compact tree, one node per line: the node kind
plus its key facts inline (names, operators, literal values), children
indented two spaces, spans as `@line:col-line:col` (end-exclusive, collapsed
to `@line:col` for single-character spans). Patterns and type annotations are
rendered source-like; default facts (`exported: false`, `is_var: false`, an
absent type annotation) are elided, and modifiers show as words after the
kind (`Let var c`, `FnDecl pub f`). For this source:

```petal ignore
fn square(x: number) -> number
  x * x

let m = match n
  when 0 -> "zero"
  when k if k > 1 -> "big"
```

the dump is:

```
FnDecl square (x: number) -> number @1:1-3:4
  Expr @2:3-2:8
    BinaryOp Mul @2:3-2:8
      Ident x @2:3
      Ident x @2:7
Let m @5:1-8:4
  Match @5:9-8:4
    Ident n @5:15
    Arm 0
      Expr @6:13-6:19
        Literal "zero" @6:13-6:19
    Arm k
      Guard
        BinaryOp Gt @7:13-7:18
          Ident k @7:13
          Literal 1 @7:17
      Expr @7:22-7:27
        Literal "big" @7:22-7:27
```

Structural sub-parts that are not themselves nodes get label lines without
spans: `Then`/`Else` under an `If`, `Arm <pattern>` and `Guard` under a
`Match`, `Key` under every `Memo`, `Part`/`Prop`/`Text` inside
string interpolations and elements, `Field`/`Spread` inside records. Both
forms are debug views (see
[Dump format conventions](#dump-format-conventions)); `--json` is the
machine-readable one.

**JSON output** (`--json`) — array of `Stmt` nodes. For `let x = 1 + 2`:

```json
[
  {
    "kind": {
      "Let": {
        "name": "x",
        "value": {
          "kind": {
            "BinaryOp": {
              "op": "Add",
              "left": { "kind": { "Literal": { "Int": 1 } }, "span": [1, 9, 8, 1, 10, 9] },
              "right": { "kind": { "Literal": { "Int": 2 } }, "span": [1, 13, 12, 1, 14, 13] }
            }
          },
          "span": [1, 9, 8, 1, 14, 13]
        }
      }
    },
    "span": [1, 1, 0, 1, 14, 13]
  }
]
```

Note the absent `ty`/`is_var`/`exported` fields on the `Let`:
default-valued fields are omitted (see below).

#### AST JSON Schema

All AST enum types use serde's externally-tagged representation. `Stmt` and
`Expr` are serialized as `{kind: <variant>, span: SourceSpan}` (a `Stmt` also
carries `"exported": true` when declared with the `pub` modifier) —
`SourceSpan`
is the same compact array encoding the IR uses
(`[startLine, startCol, startOffset, endLine, endCol, endOffset, file?]`, see
[Dump format conventions](#dump-format-conventions)), and the `<variant>`
shapes are listed in the `StmtKind` and `ExprKind` tables below.
The canonical definitions live in `core/src/ast.rs`; the tables below cover
the common variants but are not exhaustive.

**Defaults are omitted** (the shared rule — see
[Dump format conventions](#dump-format-conventions)). A field holding its
default value is left out of
the JSON rather than written explicitly: `false` flags (`exported`, `is_var`,
`is_const`), absent options (`ty`, `ret`, `resolved`, `class`, `key`,
`guard`, `else_body`, `alias`, `names`, a list pattern's `rest`), and empty
variant field lists (`EnumVariant.fields`, a `Variant` pattern's `fields`).
Read a missing field as its default. The tables below write these as
`Type (omitted when …)`.

Consumers should treat the single key of the `kind` object as the node type
(serde's externally-tagged enum encoding).

**StmtKind** (top-level statements):

| Variant | Shape |
|---------|-------|
| `Let` | `{"Let": {"name": string, "ty": TypeAnn (omitted when un-annotated), "value": Expr, "is_var": bool (omitted when false), "is_const": bool (omitted when false)}}` — `ty` is the optional declared type annotation; `is_var` is true for `var x = …`; `is_const` for `const X = …` |
| `Assign` | `{"Assign": {"target": AssignTarget, "value": Expr}}` |
| `Set` | `{"Set": {"target": AssignTarget, "value": Expr}}` — a write to a `var` cell, `set x = …` |
| `Expr` | `{"Expr": Expr}` |
| `FnDecl` | `{"FnDecl": {"name": string, "class": string (omitted for ordinary functions), "params": Param[], "ret": TypeAnn (omitted when un-annotated), "body": Stmt[]}}` — `ret` is the optional declared return-type annotation; `class` is set for a method declaration (`fn Rect.center_x(…)` → `class: "Rect"`, `name: "Rect.center_x"`, receiver as `params[0]`) |
| `EnumDecl` | `{"EnumDecl": {"name": string, "variants": EnumVariant[]}}` |
| `ClassDecl` | `{"ClassDecl": {"name": string, "fields": ClassField[]}}` — a `class Name … end` declaration; fields are in declaration (and constructor-argument) order |
| `For` | `{"For": {"var": string, "iter": Expr, "key"?: Expr, "body": Stmt[]}}` — `key` only on a keyed loop (`for x in xs key k do`) |
| `While` | `{"While": {"condition": Expr, "body": Stmt[]}}` |
| `Return` | `{"Return": Expr \| null}` |
| `Break` | `"Break"` |
| `Continue` | `"Continue"` |
| `State` | `{"State": {"name": string, "ty": TypeAnn (omitted when un-annotated), "init": Expr, "is_var": bool (omitted when false)}}` — `ty` is the optional declared type annotation; `is_var` for `state var` |
| `Memo` | `{"Memo": {"name": string, "ty": TypeAnn (omitted when un-annotated), "key": Expr, "init": Expr}}` — `memo(key) name = init`, a content-keyed cache ([Cached results: the `memo` keyword](standard-docs/language-guide/memo.md)). `key` is required, and there is no `var` form |
| `NativeFn` | `{"NativeFn": {"name": string, "class": string (omitted for a plain function), "params": Param[], "rest": string (omitted when there is no `...rest`), "ret": TypeAnn (omitted when un-annotated)}}` — a `native fn` declaration in an interface package |
| `Import` | `{"Import": {"module": string, "alias": string (omitted when there is no `as`), "names": string[] (omitted for a plain import)}}` — `import json: json_parse` is `{"module": "json", "names": ["json_parse"]}` |

**ExprKind** (expressions):

| Variant | Shape |
|---------|-------|
| `Literal` | `{"Literal": Literal}` |
| `Ident` | `{"Ident": string}` |
| `CellGet` | `{"CellGet": string}` — `get x`, an explicit read of a `var` |
| `BinaryOp` | `{"BinaryOp": {"op": BinOp, "left": Expr, "right": Expr}}` |
| `UnaryOp` | `{"UnaryOp": {"op": UnaryOp, "operand": Expr}}` |
| `Call` | `{"Call": {"function": Expr, "args": Expr[], "arg_names": (string \| null)[] (omitted when no argument is named)}}` — `arg_names` is parallel to `args`: `f(1, y: 2)` has `[null, "y"]` |
| `If` | `{"If": {"condition": Expr, "then_body": Stmt[], "else_body": ElseBranch (omitted when there is no else)}}` |
| `Match` | `{"Match": {"subject": Expr, "arms": MatchArm[]}}` |
| `List` | `{"List": Expr[]}` |
| `Record` | `{"Record": RecordField[]}` |
| `FieldAccess` | `{"FieldAccess": {"object": Expr, "field": string}}` |
| `IndexAccess` | `{"IndexAccess": {"object": Expr, "index": Expr}}` |
| `For` | `{"For": {"var": string, "iter": Expr, "key"?: Expr, "body": Stmt[]}}` — a `for` in value position, which collects a list |
| `OptionalAccess` | `{"OptionalAccess": Expr}` — wraps the `FieldAccess` or `IndexAccess` written with `?.` |
| `Lambda` | `{"Lambda": {"params": Param[], "body": Stmt[]}}` |
| `StringInterp` | `{"StringInterp": {"parts": string[], "exprs": Expr[]}}` — `parts` has one more element than `exprs` |
| `Element` | `{"Element": {"tag": string, "props": [string, Expr][], "children": JsxChild[]}}` |

**Param**: `{"name": string, "ty": TypeAnn (omitted when un-annotated), "default": Expr (omitted when the parameter has none)}` — a function/lambda parameter with its optional declared type annotation and its optional [default value](standard-docs/syntax/function-overloading.md#default-parameter-values). `default` is the expression as written; it is evaluated in the callee on every call that omits the argument, so it is an `Expr`, never a value. In the text output a defaulted parameter shows as `name = …` in the parameter list, with the expression printed as a `Default name` child node ahead of the body.

**ClassField**: one field of a `ClassDecl`, as `{"name": string, "ty": TypeAnn (omitted when un-annotated)}` — the same optional-annotation shape as a **Param**.

**TypeAnn**: a written type annotation as an object `{"name": string, "resolved": Type (omitted when unrecognized)}` — `name` is the type name exactly as written in the source (`"int"`, `"str"`, `"banana"`), and `resolved` is the recognized static type (omitted for an unrecognized name, e.g. `{"name": "banana"}`). An absent annotation omits the `ty`/`ret` field entirely. Annotations appear on `Let`, `State`, `Memo`, `Param`, `ClassField`, and `FnDecl.ret`; a class name resolves to a static type too, but only against the compilation's class table, so a `TypeAnn` naming one carries no `resolved` in the AST dump; they are type-checked (warnings only — see [`lint`](#lint--check-programs-without-running-them)) and dropped before codegen, so they never appear in the IR.

**Type**: a string naming the recognized static type — one of `"Any"`, `"Nil"`, `"Bool"`, `"Int"`, `"Float"`, `"Num"`, `"String"`, `"List"`, `"Record"`, `"Function"`, `"Enum"`, `"Vec2"`, `"Vec3"`, `"F64Array"`, `"Element"`, `"Symbol"`, `"Handle"`. Appears as the `resolved` field of a **TypeAnn**.

**RecordField**: `{"Named": [string, Expr]}` or `{"Spread": Expr}`.

**JsxChild**: `{"Text": string}` or `{"Expr": Expr}`.

**Literal**: `"Nil"`, `{"Bool": bool}`, `{"Int": number}`, `{"Float": number}`, `{"String": string}`

**BinOp**: `"Add"`, `"Sub"`, `"Mul"`, `"Div"`, `"Mod"`, `"Eq"`, `"Ne"`, `"Lt"`, `"Le"`, `"Gt"`, `"Ge"`, `"And"`, `"Or"`, `"Coalesce"`, `"Concat"`

**UnaryOp**: `"Neg"`, `"Not"`

**AssignTarget**: `{"Name": string}`, `{"Field": [Expr, string]}`, `{"Index": [Expr, Expr]}`

**ElseBranch**: `{"Block": Stmt[]}`, `{"ElseIf": Expr}`

**MatchArm**: `{"pattern": Pattern, "guard": Expr (omitted when unguarded), "body": Stmt[]}` — `body` is a statement list, like an `if` branch; its last expression is the arm's value

**Pattern**: `"Wildcard"`, `{"Literal": Literal}`, `{"Variable": string}`, `{"Variant": {"name": string, "fields": Pattern[] (omitted when empty)}}`, `{"List": {"elements": Pattern[], "rest": string (omitted when there is no `...rest`)}}`, `{"Record": [string, Pattern][]}`, `{"Or": Pattern[]}` — the same encoding the IR JSON's `match_arms` uses (see [ir-as-target.md](dev/ir-as-target.md))

**EnumVariant**: `{"name": string, "fields": string[] (omitted when empty), "data": {"key": string, "value": Expr}[] (omitted when empty)}` — `fields` are the payload field names, `data` the `key: expr` constant-data entries

### `show ir` — Compiled IR (term graph)

```
petal show ir [--json] [--all] [--user-only] <file.ptl>
petal show ir [--json] [--all] [--user-only] -e '<code>'
```

Outputs the compiled intermediate representation: the term graph the compiler produces, which is then lowered to the bytecode the VM runs ([`show bytecode`](#show-bytecode--bytecode-lowering)). This is the primary command for GUI and tooling integration.

By default the **text output hides compiler noise**: builtin "phantom" terms
(one per registered native function, see below) and everything that belongs
to a non-entry file — the auto-loaded `std` prelude and imported modules.
Ids are never renumbered by hiding; the lines are simply omitted. Pass
`--all` to include everything.

**Text output** (default). For this program:

```petal
fn double(x)
  x * 2
let msg = match double(4)
  when 0 -> "zero"
  when n if n > 5 -> "big"
  when _ -> "small"
print(msg)
```

`show ir` prints:

```
=== Constants ===
  c0: 2
  c1: 4
  c2: "zero"
  c3: 5
  c4: "big"
  c5: "small"
  c6: "print"

=== Functions ===
  fn0: double params=["x"] body=block1 captures=[]

=== Blocks ===
block0 [root] regs=146
  t144 r139 = MakeClosure(fn0) [] ; double @1:1
  t145 r140 = Copy [t144] @4:17
  t146 r141 = Constant(4) [] @4:24
  t147 r142 = Call [t145, t146] @4:17
  t156 r143 = Match [t147] -> block2, block3, block5 ; msg @4:11
    arm0: when 0 -> block2
    arm1: when n if block4 -> block3
    arm2: when _ -> block5
  t157 r144 = Copy [t156] @9:7
  t158 r145 = BuiltinCall("print") [t157] @9:1

block2 (parent: t156) regs=1
  t148 r0 = Constant("zero") [] @5:13

block4 (guard for t156 arm1) regs=4
  binds: n=t149:r0
  t150 r1 = Copy [t149] @6:13
  t151 r2 = Constant(5) [] @6:17
  t152 r3 = Gt [t150, t151] @6:13

...

block1 (body of fn0 double) regs=5
  params: x=t139:r0  self: double=t140:r1
  t141 r2 = Copy [t139] @2:3
  t142 r3 = Constant(2) [] @2:7
  t143 r4 = Mul [t141, t142] @2:3
```

Each term line: `t{id} r{register} = {op} [{inputs}] -> {child_blocks} ; {name} @{line}:{col}`
(id prefixes and span form per
[Dump format conventions](#dump-format-conventions)).

The text form is designed to be read without cross-referencing:

- **Constants are resolved inline** in ops, following the bytecode
  disassembler's convention: `Constant(1)`, `Constant("zero")`,
  `BuiltinCall("print")`, `Error("message")`, `GetField(.x)` /
  `GetFieldOpt(.x)` / `SetField(.x)`, `MethodCall(.dist2)` (plus
  `, hint=Rect` when a class hint is present), `MakeEnumVariant(Shape.circle)`,
  `AllocMap{x, y}` (plus ` class=Rect` for class constructors), and
  `AllocElement(div, props=[width])`.
- **Match arms** print under their `Match` term, one line per arm, with the
  pattern rendered source-like (`0`, `n`, `_`, `[a, ...rest]`, `{x: xx}`,
  `Shape.circle(r)`, `"a" | "b"`), the guard block if any (`if block4`), and
  the body block. Guard blocks are labeled in their own header:
  `(guard for t156 arm1)`.
- **Enums** get a section of their own between Constants and Functions when
  the program declares any, one line per enum: each variant with its payload
  fields in parentheses and its data keys in braces
  (`Op: fight(place, won) {tone} | rest {tone}`).
- **Blocks are listed as a tree**: the root block first, then its descendant
  child blocks depth-first in term order (a match arm's guard block just
  before its body); each function's body-block tree follows as its own
  top-level section, labeled `(body of fn0 double)`.
- **Block headers name their bindings** — params, captures, the self
  reference, and match-pattern variables — with term id and register
  (`params: x=t139:r0  self: double=t140:r1`, `binds: n=t149:r0`). A function
  with [default parameter values](standard-docs/syntax/function-overloading.md#default-parameter-values)
  adds a `given:` segment — one hidden *was-it-passed* flag per optional
  parameter (`given: b#given=t128:r2`), which the body's first terms branch on
  to decide whether to evaluate the default — and its line in the Functions
  section gains `optional=N`. These
  binding terms are hidden phantoms, so the header is what ties `Copy [t139]`
  to the `x` parameter. A reference to any *other* hidden term is annotated
  inline with its name: `Copy [t162(std::sum)]`.
- **State ops show their identity**: `StateInit(count, key=0x5dff…)` /
  `StateRead(...)` / `StateWrite(...)` carry the state's name and key, so a
  write visibly links to its init. The key identifies the *declaration*; which
  slot it lands in also depends on the runtime call path, which no static dump
  can show (see [Dump format conventions](#dump-format-conventions)).
  A `memo(key)` declaration prints as `StateInit memo(name, key=…)`, and its
  bytecode as `state_init memo` / `state_write init memo`.
- **Phi carry-outs** print as a block footer: `phi-out: t126 -> t120 (x)`
  means "when this block's frame pops, copy `t126`'s value into `t120`'s
  register" (the `Phi` term for `x` in the parent block; see `Block.phi_outs`).
- Every term line with a source span ends with a compact `@line:col`
  location (prefixed with the file's display name for non-entry files, e.g.
  `@std:21:1`).

**JSON output** (`--json`) — the full `Program` object, always complete
(phantoms and prelude included): this is the interchange format that
`run --ir` / `check --ir` load, so it is never filtered by default.

```json
{
  "schema": "0.2",
  "id": 0,
  "source": "...",
  "terms": [...],
  "blocks": [...],
  "root_block": 0,
  "constants": {"values": [...]},
  "source_map": {"term_spans": {...}},
  "functions": [...],
  "match_arms": {...},
  "class_names": ["Rect"]
}
```

**Filtered JSON view** (`--json --user-only`) — the same Program JSON shape
with the noise filtered out of the arrays: builtin phantom terms, prelude /
imported-module terms, blocks, and functions, and constants referenced only
by them. Ids are preserved as-is (nothing is renumbered), which is why
`constants.values` becomes an **id-keyed object** here
(`{"0": {"Int": 2}, "6": {"String": "print"}}`) instead of an array;
`source_map.term_spans` and `match_arms` are filtered to the kept terms. The
param/capture/self binding phantoms of user blocks are kept so no kept term
references a missing id. A float constant reads as a number
(`{"Float": 1.7}`, or the string `"NaN"`, `"inf"` or `"-inf"`) rather than the
bit pattern the interchange format carries. One key is added at the top
level: `natives`, every native the entry file's code can reach (directly, or
through a module or prelude function it uses), by name, with its effect row
as the CLI registers it:

```json
"natives": {
  "random": {"kind": "read", "reads": ["rng"], "emits": false, "effect": false,
             "declares": false, "command": false, "probe": false,
             "constant": false, "ticks": false, "contained": false,
             "registered": true, "direct": true}
}
```

`reads` lists input classes (`pointer`, `keyboard`, `clock`, `viewport`,
`host_data`, `rng`, `bindings`, `physics`, `net`, `camera`);
`direct` is false for a native reached only through a module function;
`registered: false` (and no flags) marks a called native no host here
provides. This is a debugging **view**, not an interchange format — it is
**not loadable** by `run --ir`.

#### Program JSON Schema

The IR JSON is the complete compiled `Program` struct — **schema 0.2** (see
[docs/dev/ir-as-target.md](dev/ir-as-target.md) for the full emit-target
contract and the legacy-v0 tolerance rules). All ID newtypes serialize as
their inner integer (e.g. `TermId(5)` becomes `5`). **Defaults are omitted on
the wire**: any field whose value is its default — a `null` option, an empty
array/string/map, a `false` boolean — is simply absent, and loaders treat
absence as the default (the shared rule — see
[Dump format conventions](#dump-format-conventions)).

**Top-level Program**:

| Field | Type | Description |
|-------|------|-------------|
| `schema` | `string` | Wire-format version, `"0.2"`. The loader also accepts documents with no `schema` field (legacy v0 shapes) |
| `id` | `number` | Program ID (always 0 for CLI) |
| `source` | `string` | Original source code (omitted when empty) |
| `terms` | `Term[]` | All terms in the program |
| `blocks` | `Block[]` | All blocks in the program |
| `root_block` | `number` | BlockId of the root/entry block |
| `constants` | `{"values": ConstantValue[]}` | Constant table |
| `source_map` | `{"term_spans": {}, "files": []}` | `term_spans`: TermId → SourceSpan mapping (string keys). `files`: file table for multi-file programs — entry file at index 0, imported modules after (omitted for single-file programs). The whole `source_map` is omitted when empty |
| `has_errors` | `boolean` | Whether the program has parse errors (omitted when `false`) |
| `functions` | `FunctionDef[]` | All function definitions (omitted when empty) |
| `match_arms` | `{[termId: string]: MatchArmMeta[]}` | Match term → arm metadata (string keys); omitted when empty |
| `enums` | `{[name: string]: {"variants": {"name": string, "fields": string[], "data": string[]}[]}}` | Every enum the program declares: each variant's payload field names and constant-data keys (both omitted when empty). Where a field read on a variant finds its payload index. Omitted when empty |
| `class_names` | `string[]` | Sorted names of every class the program declares, built-ins included (the prelude's `Rect` makes it non-empty for any CLI compile). The runtime's answer to "is this value's class label a live class here?" — it gates `MethodCall` hint dispatch. Omitted when empty |

**Term**:

| Field | Type | Description |
|-------|------|-------------|
| `id` | `number` | Unique term ID |
| `op` | `TermOp` | The operation (see TermOp table below) |
| `inputs` | `number[]` | TermIds of input dataflow edges (omitted when empty) |
| `block_id` | `number` | BlockId this term belongs to |
| `name` | `string` | Variable name if this is a binding (omitted when none) |
| `register` | `number` | Register index for evaluation. Optional for imports — when any term omits it, the loader recomputes the whole assignment |
| `state_key` | `number` | State key for StateInit/StateRead/StateWrite (omitted otherwise) |
| `child_blocks` | `number[]` | BlockIds of child blocks, for control flow (omitted when empty) |
| `path_pop` | `number` | Omitted when `0`. On a `StateRead`/`StateWrite`: how many enclosing loop steps the access drops from the live call path to address the slot its declaration owns (a `state` declared outside a loop and reassigned inside one). Always `0` on a `StateInit`, which *is* the declaration. |
| `call_site` | `number` | Omitted when absent. On a `Call`/`MethodCall`/`BuiltinCall`: the callsite id (a `u64`) the callee's frame pushes onto its call path, which is what gives each callsite of a function its own `state` slots. Derived from the callee's spelling, its ordinal among identically-spelled callees in the enclosing function, and that function's module/name chain — never from term ids or spans, so it survives a hot reload. Hand-written IR may omit it; a call with no id contributes a shared id of `0`, i.e. one slot per declaration as before call-path keying. |
| `collect` | `boolean` | Omitted when `false`. On a `ForLoop`/`NumericForLoop` term, marks a value-position loop (`x = for …`) that collects each iteration's body result into a list. |
| `is_memo` | `boolean` | Omitted when `false`. On a `StateInit`: the declaration is a `memo(key)`, not a `state`. The slot is addressed by the key value alone, and it is a cache: never named by state dumps, `--state-storage` or a reload. Valid only on a `StateInit` with exactly one input (the key), and no `StateRead`/`StateWrite` may name its `state_key`. |

Execution order within a block is the block's ordered `terms` array (below).
Legacy documents that carry an `entry`/`block_next`/`block_prev` linked list
instead (and no block `terms` arrays) still load.

**TermOp** — serde's externally-tagged encoding:

| Op | JSON | Inputs | Child Blocks | Notes |
|----|------|--------|-------------|-------|
| Constant | `{"Constant": cid}` | none | none | Load constant by ConstantId |
| Error | `{"Error": cid}` | none | none | Parse error |
| Add | `"Add"` | [left, right] | none | |
| Sub | `"Sub"` | [left, right] | none | |
| Mul | `"Mul"` | [left, right] | none | |
| Div | `"Div"` | [left, right] | none | |
| Mod | `"Mod"` | [left, right] | none | |
| Neg | `"Neg"` | [operand] | none | Unary minus |
| Eq | `"Eq"` | [left, right] | none | |
| Ne | `"Ne"` | [left, right] | none | |
| Lt | `"Lt"` | [left, right] | none | |
| Le | `"Le"` | [left, right] | none | |
| Gt | `"Gt"` | [left, right] | none | |
| Ge | `"Ge"` | [left, right] | none | |
| Not | `"Not"` | [operand] | none | Logical not |
| And | `"And"` | [left] | [rhs_block] | Short-circuit; rhs_block evaluates right operand |
| Or | `"Or"` | [left] | [rhs_block] | Short-circuit; rhs_block evaluates right operand |
| Coalesce | `"Coalesce"` | [left] | [rhs_block] | `??` — yields the RHS when the left is Nil |
| Concat | `"Concat"` | [left, right] | none | String concatenation (`++`) |
| Copy | `"Copy"` | [source] or [] | none | Variable reference. No inputs + a `name` = binding phantom (builtin/param/capture/self) — never listed in a block's `terms` array |
| Phi | `"Phi"` | [init] | none | Pure-dataflow join for names rebound inside child blocks. Sits in the parent block before the control-flow term; child frames overwrite via `Block.phi_outs`. |
| Branch | `"Branch"` | [condition] | [then_block, else_block] | if/else |
| ForLoop | `"ForLoop"` | [iterable] | [body_block] | for-in loop. Yields a list of each iteration's body result when `collect` is set (value-position `x = for …`). |
| NumericForLoop | `"NumericForLoop"` | [start, end] | [body_block] | non-allocating `for x in range(a, b)` integer loop. Collects like `ForLoop` when `collect` is set. |
| WhileLoop | `"WhileLoop"` | none | [cond_block, body_block] | while loop |
| Break | `"Break"` | none | none | |
| Continue | `"Continue"` | none | none | |
| Return | `"Return"` | [value] or [] | none | |
| MakeClosure | `{"MakeClosure": fid}` | [captured_values...] | none | Create closure for FunctionId |
| MakeOverloadSet | `"MakeOverloadSet"` | [closure0, closure1, ...] | none | Bundle arity-overloaded closures. See [Function overloading, named arguments and default parameters](standard-docs/syntax/function-overloading.md). |
| Call | `"Call"` | [callable, arg0, arg1, ...] | none | |
| MethodCall | `{"MethodCall": {"name": cid, "hint": cid?}}` | [object, arg0, arg1, ...] | none | Method name as ConstantId; tries record field first, then the receiver's class, then a builtin with `object` prepended. `hint` (omitted when absent) names a class for live-edit dispatch. |
| BuiltinCall | `{"BuiltinCall": cid}` | [arg0, arg1, ...] | none | Direct builtin call; `cid` is a String constant holding the builtin's name, resolved by name at lower time. |
| StateInit | `"StateInit"` | [] or [memo_key] | [init_block] | `state_key` set. Init expression lives in `child_blocks[0]` for lazy evaluation — only entered when the runtime key isn't yet in the persistent state map. With `is_memo` set it is a `memo(expr) name` declaration, and its one input is the key's value; a `state` has no inputs. |
| StateRead | `"StateRead"` | none | none | `state_key` set |
| StateWrite | `"StateWrite"` | [value] | none | `state_key` set: the slot is the matching `StateInit`'s, at the live call path less `path_pop`. |
| CellNew | `"CellNew"` | [init] | none | Allocate the cell behind a `var`. The one op that produces a `Value::Cell`. |
| CellRead | `"CellRead"` | [cell] | none | Dereference a cell — every source-level read of a `var`. |
| CellWrite | `"CellWrite"` | [cell, value] | none | Write through a cell (`set x = …`). Yields the written value. |
| AllocList | `"AllocList"` | [elem0, elem1, ...] | none | |
| AllocMap | `{"AllocMap": {"fields": [cid, ...], "class": cid?}}` | [val0, val1, ...] | none | Field names as ConstantIds. `class` is present only for a class constructor's allocation, naming the class the record is tagged with (see [Classes and methods](standard-docs/language-guide/classes.md)); it is omitted for a plain record literal. |
| AllocMapSpread | `{"AllocMapSpread": {"entries": [...]}}` | [spread_src..., named_value...] | none | Record literal with `...spread`. Each entry is `Spread(idx)` or `Named{key, idx}` referencing positions in `inputs`. |
| GetField | `{"GetField": cid}` | [object] | none | |
| GetFieldOpt | `{"GetFieldOpt": cid}` | [object] | none | Tolerant read: missing field / Nil object yields Nil (left side of `??`) |
| SetField | `{"SetField": cid}` | [object, value] | none | |
| GetIndex | `"GetIndex"` | [object, index] | none | |
| GetIndexOpt | `"GetIndexOpt"` | [object, index] | none | Tolerant read: missing key / Nil object yields Nil |
| SetIndex | `"SetIndex"` | [object, index, value] | none | |
| AllocElement | `{"AllocElement": {"tag": cid, "prop_keys": [cid, ...]}}` | [prop_val0, ..., child0, ...] | none | JSX-like element. `prop_keys.len()` separates prop values from children in `inputs`. |
| MakeEnumVariant | `{"MakeEnumVariant": cid}` | [field_values...] | none | The variant's tag (`Enum.variant`) as ConstantId; one input per payload field the variant declares in `enums` |
| Match | `"Match"` | [subject] | [arm_body_blocks...] | Arm metadata in `match_arms` |

**Block**:

| Field | Type | Description |
|-------|------|-------------|
| `id` | `number` | Unique block ID |
| `parent_term_id` | `number` | TermId that created this block (omitted for root and function bodies) |
| `terms` | `number[]` | The block's TermIds in execution order (omitted when empty). Binding phantoms are not listed. |
| `param_names` | `string[]` | Parameter names (function params, for-loop variable); omitted when empty. These are the block's first registers, in order. For the body of a function with default parameter values the list continues past the parameters with one `name#given` flag per optional parameter (see `FunctionDef.optional_params`) |
| `register_count` | `number` | Total registers needed for this block's frame. Optional for imports — recomputed/filled by the loader |
| `phi_outs` | `PhiOut[]` | Carry-outs: when this block's frame pops, copy each `src_term`'s register into the parent block's `Phi` term register. Drives the rebinding-as-pure-dataflow model. Omitted when empty. |

**FunctionDef**:

| Field | Type | Description |
|-------|------|-------------|
| `id` | `number` | FunctionId |
| `name` | `string` | Function name (omitted for lambdas) |
| `params` | `string[]` | Parameter names (omitted when empty) |
| `optional_params` | `number` | How many of `params` — always the trailing ones — have a default value and may be omitted by a call (omitted when 0). The default *expressions* are not stored here: they are ordinary terms at the head of the body block. Each optional parameter owns a was-it-passed flag, a binding phantom named `name#given` seated in the body block's registers straight after the parameters (so the body block's `param_names` has `params.length + optional_params` entries). A call writes `true`/`false` into each flag, and a placeholder `nil` into the register of a parameter it omitted; the body opens with `name = if name#given then name else <default> end` for each one, in order |
| `body_block` | `number` | BlockId of the function body |
| `capture_names` | `string[]` | Names of captured variables (omitted when empty) |
| `capture_registers` | `number[]` | Which body registers receive captured values (parallel to `capture_names`). Optional for imports — re-derived from the body block's binding phantoms when registers are omitted |
| `self_ref_register` | `number` | Body register for self-reference (enables recursion). Optional for imports, like `capture_registers` |
| `register_count` | `number` | Total registers for function frame. Optional for imports |

**MatchArmMeta**:

| Field | Type | Description |
|-------|------|-------------|
| `pattern` | `Pattern` | The pattern to match (same AST Pattern type) |
| `guard_block` | `number` | BlockId for guard expression (omitted when none) |
| `body_block` | `number` | BlockId for the arm body |

**ConstantValue**: `"Nil"`, `{"Bool": true}`, `{"Int": 42}`, `{"Float": 12345678901234}` (u64 bits), `{"String": "hello"}`

**SourceSpan** — the compact lossless array shared by the IR `source_map`
and the AST JSON, defined in
[Dump format conventions](#dump-format-conventions):
`[startLine, startCol, startOffset, endLine, endCol, endOffset, file?]`. On
input, the loader also accepts the legacy object form
`{"start": {"line", "column", "offset"}, "end": {…}, "file"?}`.

### `show bytecode` — Bytecode lowering

```
petal show bytecode [--json] <file.ptl>
petal show bytecode [--json] -e '<code>'
```

Displays the bytecode the VM executes: the compiled IR lowered — through the
same optimization pipeline a `run` uses — to linear, register-based
instructions. One section per function; the program's top level is the
implicit root function. See [Architecture.md](dev/Architecture.md) for how
the compiler and the VM divide the work.

For `let xs = map([1, 2, 3], fn(x) x * 2 end)`:

```
fn <root>  (144 regs, 0 loop slots)
     0  r138 = const 1
     1  r139 = const 2
     2  r140 = const 3
     3  r141 = list [r138, r139, r140]
     4  r142 = closure f0 caps=[]
     5  r143 = builtin "map" [r141, r142]

fn f0  (4 regs, 0 loop slots)
  params:   r0
     0  r2 = const 2
     1  r3 = r0 * r2
```

Text-form conventions (see
[Dump format conventions](#dump-format-conventions) for the shared prefixes):
`rN` is a register in the function's flat register file, `fN` a FunctionId,
`slotN` a loop-cursor slot, `kN` a state key.
Constant-table operands are resolved inline (`const 1`, `builtin "map"`).
Jump targets (`jump -> 5`) are instruction indexes within the same function —
the left-hand column.

Like `run`, `show bytecode` shows what a script that runs once executes. A
host that runs a script every frame also keeps its static values between
runs (the `fast` policy's static-value cache), which adds a `static_skip`
in front of each run of static instructions and a `static_store` behind it.
Name the policy to see them: `PETAL_POLICY=fast petal show bytecode f.ptl`.

#### Bytecode JSON Encoding

`--json` emits `{"functions": [Function]}`, root function first.

**Function**:

| Field | Type | Description |
|-------|------|-------------|
| `fn` | `number \| null` | FunctionId (null for the implicit root function) |
| `name` | `string \| null` | Function name (null for the root and for lambdas) |
| `reg_count` | `number` | Size of the function's flat register file |
| `loop_slots` | `number` | Number of loop-cursor slots the function needs |
| `param_regs` | `number[]` | Registers that receive the parameters, in order, followed by the was-it-passed flag register of each parameter that has a default value |
| `optional_params` | `number` | How many trailing parameters have a default value — the last `optional_params` entries of `param_regs` are their flags (`0` for most functions). The text form prints those registers on a separate `given:` line |
| `capture_regs` | `number[]` | Registers that receive captured values, in capture order |
| `self_ref_reg` | `number \| null` | Register holding the self-reference (recursion), if any |
| `code` | `InstRow[]` | The instruction stream |

**InstRow** — each instruction appears twice, structured for tooling and
rendered for reading:

| Field | Type | Description |
|-------|------|-------------|
| `ip` | `number` | Instruction index within this function (what jump targets refer to) |
| `inst` | `object` | Structured instruction: `{"<Opcode>": {operands}}` |
| `text` | `string` | The disassembled text form of the same instruction |

`inst` is the externally tagged encoding of the instruction enum — one key,
the opcode name, mapping to an object of named operands (the same convention
as a term's `op` in the [IR JSON](#program-json-schema)):

```json
{
  "ip": 5,
  "inst": { "BuiltinCall": { "dst": 143, "name": 3, "args": [141, 142], "in_place": false } },
  "text": "r143 = builtin \"map\" [r141, r142]"
}
```

Operand encoding:

- Registers are plain numbers (`dst`, `a`, `b`, `src`, `args`, …).
- Constant-table operands (`k`, `name`, `field`, `tag`, `class`, `msg`, …)
  are ConstantId indexes into the program's constant table — the same table
  `show ir --json` emits as `constants`. The `text` form resolves them inline.
- Jump-target operands (`to`, `exit`, `next`, `after`) are `ip` indexes
  within the same function.
- Function operands (`func`) are FunctionIds; state operands (`base`) are
  state keys.
- Optional operands are present as `null` rather than omitted, so each opcode
  has a fixed field set — the one exception to the shared
  [omit-defaults rule](#dump-format-conventions).

The full instruction set is documented in `core/src/backend/bytecode/isa.rs`.

### `show static` — Static declarations

```
petal show static [--json] [--all] <file.ptl>
petal show static [--json] [--all] -e '<code>'
petal show static --deps [--json] [--all] <file.ptl>
```

Reports, for every top-level declaration, whether its value is **static**:
whether its initializer can only ever produce one value for this source text.
It compiles the program and never runs it. This is the classification the
static-value cache works from: a host that runs a script every frame (the
`fast` and `replay` [policies](#run--execute-a-program)) builds a static
value on the first run and keeps it for the next ones, and this command shows
what is kept and what is not. See
[Static values](standard-docs/language-guide/static-values.md) for what is static and how it is
kept, and
[features/hot-reload.md](features/hot-reload.md#static-values-across-a-reload)
for what a reload does to the values it holds.

```petal
let SCALE = tunable(2)
let W = SCALE * 3
fn hd(a, b)
  {a: a, b: b, w: W}
let ROWS = [hd(1, 2), hd(3, 4)]
state counter = 0
let next = counter + 1
let by_sec = [0, 0, 0]
by_sec[1] = 5
print(ROWS, next)
```

```
static    tunable let SCALE  line 1    read only by static code (W)
static    let W              line 2    read by dynamic code (captured by hd)
function  fn hd              line 3    static-pure
static    let ROWS           line 6    read by dynamic code (line 11)
dynamic   state counter      line 7    its initializer is static
dynamic   let next           line 8
            = next reads counter at line 8
            = counter is state, which changes between runs at line 7
dynamic   let by_sec         line 9
            = by_sec is assigned again (a value that is mutated is never kept) at line 10

7 declarations: 3 static (2 read by dynamic code), 1 function (1 static-pure), 3 dynamic
```

Each declaration is one of three classes.

- **static** — data that depends on nothing dynamic. A literal, a list or
  record of static parts, an operator on static operands, another static
  declaration (a setting included, when its own initializer is static
  and it is never reassigned), a call of a constant builtin, or a call of a
  static-pure function with static arguments. The line says who reads it:
  *dynamic code* (an operand of a dynamic term, a closure capture, or a
  free-standing top-level statement such as an `assert`, all of which run on
  every run), only other static declarations, or nothing. Only a static
  declaration that dynamic code reads is kept; one that only feeds
  other static declarations is built and dropped.
- **function** — a function value. It is **static-pure** when its body reads
  no `state`, no `var` but its own, and no dynamic native, prints nothing, and
  calls only static-pure functions. A call of a static-pure function with
  static arguments is static.
- **dynamic** — everything else, including anything the classifier cannot
  resolve. The lines under it are the chain of reasons, one link per
  declaration or function crossed, down to the term that makes it dynamic.
  A `state` or a `var` is dynamic by being one and gets no chain; a `state`
  whose initializer is static says so, since it may be a constant that was
  parked in `state` to avoid rebuilding it.

The rules that most often decide an answer:

| Rule | Example |
|---|---|
| A loop, a branch or a `match` is static only as a whole: its inputs and every term inside it. | `let D = if N > 2 then live else 0 end` is dynamic whichever way `N` points. |
| A name that is assigned again is dynamic at every definition. | `xs[i] = v`, `xs = append(xs, v)`, a rebind inside a top-level `if` or loop. |
| A value that would hold a function is dynamic. | `let HANDLERS = {open: open_file}` |
| A function argument is static only for `map`, `filter`, `reduce`, `sort` and `sort_by`, and only if the function is static-pure. | `apply(double, 2)` is dynamic; `map(XS, double)` is not. |
| A method call is static only if every method of that name is, and every builtin the name can fall back to. | One `fn Square.area` that reads `state` makes every `.area()` dynamic. |
| A field read whose name is a constant-data key of some enum is static only if that enum's data is. | `enum Col name(w: text_width("name")) end` makes every `.w` dynamic. |
| A top-level `var` or `state`, and anything that reads one, is dynamic. | |
| One arity of an overloaded function that is not static-pure makes the whole name not static-pure. | |

A declaration written
[`let X = const(…)`](standard-docs/language-guide/variables.md#const--a-value-that-must-be-constant)
(or the deprecated `const X = …`) is listed as `const`, and is expected to be
static. A setting (`let X = tunable(…)`) is listed as `tunable let`. When
it is not, a
`!` line under it says which of two things is the case: `declared const but
not constant: a compile error` (the reason chain that follows is what the
error prints), or `declared const: cannot be verified without its host's
natives` when the only thing in the way is a native this command does not
register. In `--json` the same answer is the declaration's `const_check`:
`constant`, `not_constant` or `unverified`.

A static declaration can also carry a `! not kept` line: its value is handed
to something that may update a container in place (`let MORE = append(BASE,
4)`, an indexed write through another name). The value is still static and so
is what is built from it, but the declaration itself would not be kept.

**Host natives.** A native is static only if its host registered it as a
constant function ([usage/ffi.md](usage/ffi.md#constant-natives)). This command knows the
natives the `petal` CLI registers and no host's, so a `native fn` of a host
(`screen_width`, `text_width`, a game engine's) is dynamic here and its line
reads `a native that is not registered here`. A host asking the same question
of its own `Env` (`Env::static_report`) may report more as static than this
command does, never less.

**The classification never reads a literal's value.** It reads the shape of
the program and the names in it, so editing a literal cannot change any
answer here, including a literal that decides a branch.

#### Checking the answer: `--report static`

```
petal run --report static <file.ptl>
petal run --static-only <file.ptl>
```

`show static` is an analysis; `petal run --report static` holds it against a
run. It runs the script as usual, and while any top-level term the classifier
called static is being evaluated (however deep the calls it makes) it watches
everything a static value may not depend on:

- a host binding read (`mouse_x`, `time`, the screen size, a font), a
  host-data read, output, any effect;
- the random stream;
- `state` being declared, read or written;
- a call of a native that is not registered as a constant function.

Each one touched is reported on stderr with the declaration whose initializer
was running, the input, and the call that touched it, and the command exits
with status 1:

```text
static audit: 14 static declarations, 310 native calls under static terms, 1 failure
  LAB_W (app.ptl:784) read the binding `font`: text_width at app.ptl:382
```

A failure is a bug in the classifier or, far more often, a native registered
`CONST` that is not one ([usage/ffi.md](usage/ffi.md#constant-natives)). A clean run is
evidence for the calls the run made, not a proof.

`--static-only` evaluates **only** the top-level statements that are static
and skips every other one, under the same audit. Static code may call only
constant natives, so the script does not need its host: this builds the
constant tables of a game or a panel from the plain CLI, prints nothing the
script would have printed, and fails if the build raises. `--report observe` shows
the values it built.

What the audit cannot see: a read of a `var`, or of a value some other
statement updates in place, moves no counter. And a call the memo replays is
never made, so audit with memoization off (the `petal run` default).

Under a UI host the same flags are on `petal-ui-run`
([headless-ui-run.md](dev/headless-ui-run.md)), which audits every frame of a
scenario; `test/ui-corpus/tests/static_audit.rs` does that for the whole
panel corpus.

`PETAL_STATIC_AUDIT=watch` in the environment starts every `Env` of the
process with the audit on and prints each finding on stderr as
`static audit failure: …` when the run that made it ends. That is how a whole
test suite is audited without touching a test: `PETAL_STATIC_AUDIT=watch
cargo test -- --nocapture`, then search the output.

`--all` includes the declarations of imported modules and of the prelude,
under their module-qualified names (`ui::button`). `--json` emits:

```json
{
  "summary": {"declarations": 7, "static": 3, "static_read_by_dynamic": 2,
              "static_mutated": 0, "functions": 1, "functions_static_pure": 1,
              "dynamic": 3},
  "declarations": [
    {"name": "ROWS", "qualified": "ROWS", "kind": "let", "line": 6, "column": 12,
     "class": "static", "read_by_dynamic": true,
     "readers": [{"kind": "dynamic", "line": 11}],
     "direct_depends_on": ["hd"], "depends_on": ["SCALE", "W", "hd"]},
    {"name": "next", "qualified": "next", "kind": "let", "line": 8, "column": 12,
     "class": "dynamic",
     "reason": [{"subject": "next", "text": "reads counter", "line": 8, "column": 12},
                {"subject": "counter", "text": "is state, which changes between runs",
                 "line": 7, "column": 17}],
     "direct_depends_on": ["counter"], "depends_on": ["counter"]}
  ]
}
```

| Field | Meaning |
|---|---|
| `kind` | `let`, `tunable let` (a setting), `const`, `var`, `state`, `fn`, `class` or `enum` |
| `qualified`, `module` | The module-qualified name (`lib::BASE`; the bare name in the entry file) and the module, absent for the entry file |
| `class` | `static`, `function` or `dynamic` |
| `static_pure` | Functions only |
| `reason` | The chain for a dynamic declaration, or for a function that is not static-pure: `{subject, text, file, line, column}` per link |
| `read_by_dynamic`, `readers` | Static data only. A reader's `kind` is `dynamic`, `capture`, `statement` or `static`. A read by name from a host or a tool is not visible to the compiler and is not counted |
| `mutated_by` | Static data only, present when its value reaches an in-place update |
| `initializer_static` | Plain `state` only: whether the initializer is static (a `state` holding what is really a constant) |
| `depends_on`, `direct_depends_on` | Every declaration the value can depend on, by qualified name, closed transitively, and the direct ones. A method call depends on every method of that name |

#### `--deps` — dependency classes and why a helper never replays

```
petal show static --deps [--json] [--all] <file.ptl>
```

Prints, for every function of the entry file (`--all`: every module), its
**dependency classes**: what a call may depend on (`may`) and what it does on
every call that returns normally (`every call`), by input class (`CLOCK`,
`INPUT`, `VIEWPORT`, `HOST_DATA`, `PHYSICS`, `NET`, `RNG`, …), by the
program's own sources of change (`STATE`, `VAR`, `MODULE_VAR`, `ENUM`) and
by what it does (`EFFECT`, `COMMAND`, `EMIT`, `DECLARE`, `TICKS`); `CONST`
when there is nothing, and `(constant)` for a function whose calls with
static arguments are retained once. Then the **never-replays** findings:
the functions whose own memo record can never validate, and why, down to the
native. Nothing runs. `--json` gives `{functions: [{name, file, line, may, every,
constant}], findings: [{name, severity, reason, file, line}]}`.

```petal
var log = []
fn shout(x)
  print("x {x}")
fn noisy(x)
  shout(x)
  x + 1
fn roll()
  random()
fn logs(x)
  set log = append(get log, x)
fn twice(x)
  x * 2
```

```
shout: may EFFECT; every call EFFECT
noisy: may EFFECT; every call EFFECT
roll: may RNG | EFFECT; every call RNG | EFFECT
logs: may MODULE_VAR; every call MODULE_VAR
twice: may CONST; every call CONST (constant)
never replays: shout: calls `print` on every call (class EFFECT: an effect a replay cannot reproduce)
never replays: noisy: calls `shout` on every call, which never replays: shout calls `print` on every call (an effect a replay cannot reproduce)
never replays: roll: calls `random` on every call (class EFFECT: a draw from the random stream)
never replays: logs: uses var `log` on every call (class MODULE_VAR): a top-level var is a new cell every run, so the record never validates; a `state var` is one cell for the life of the program
```

The natives are the CLI's own: a host's natives are unknown here and claim
nothing. A host asks with its natives registered (`Env::dep_classes_report`,
`pb_vm_dep_classes_report`), which is where `time` (`CLOCK`, ticking) or a
physics query (`PHYSICS`) show up. The same findings are the opt-in lint rule
[`never-replays`](#lint--check-programs-without-running-them). How the classes are worked
out and what the runtime does with them is in
[docs/dev/retained-scene-output.md](dev/retained-scene-output.md#l5-dependency-classes-and-effect-kinds-as-built-b3).

## Dataflow query commands

`graph` queries the compiled dataflow graph without running the program. It takes `--term <name|id>` with the same resolution rules as
`explain`. [features/provenance.md](features/provenance.md#what-depends-on-what-graph)
is the walkthrough; this section is the reference.

`graph` stops at (or, forward, crosses) every `var` cell. See
[Cells and the frontier](#cells-and-the-frontier): it does not promise an
unqualified "minimal" answer on a program that uses `var`, and it says so in
its output.

### `graph` — One query, one result shape

```
petal graph [--json] --term <t> [--term <t2> ...] [--direction back|forward] [--slice] <file.ptl>
petal graph --dot [--all | --term <t> ...] <file.ptl>
```

| Invocation | Query | Question |
| --- | --- | --- |
| `--direction back` (the default), one `--term` | provenance: the backward slice | What does this value depend on? |
| `--direction back`, several `--term`s, or `--slice` | slice: the subgraph that still produces every target | What part of the program do these need? |
| `--direction forward` | dependents: the forward slice; several `--term`s give the union of their walks | What would a change to this value reach? |

Every query returns the same JSON:

```
{direction: "back"|"forward", targets: TermId[], target_terms: Term[],
 terms: Term[], edges: [{from, to, kind}, ...], frontier: [...],
 complete: bool, minimal: bool}
```

`target_terms` are the terms `--term` named, in order; `terms` is the answer.
`complete` and `minimal` are `false` exactly when `frontier` is non-empty: a
backward walk stopped at a cell, or a forward walk crossed a cell may-edge.

**Provenance** prints the terms that feed into the target, with the edges
connecting them:

```
$ petal graph --term total -e 'let a = 2
let total = a * 3'
Provenance of t141 (total):
  op: Mul
  inputs: [139, 140]

Ancestors (3):
  t139: Copy
  t140: Constant(ConstantId(1))
  t138: Constant(ConstantId(0)) a

Edges (3):
  t139 -> t141
  t140 -> t141
  t138 -> t139
```

`kind` is always `"dataflow"` here: a backward walk answers a *must* question,
so it only crosses value edges.

**Dependents** (`--direction forward`) is the mirror: everything downstream of
the target. This direction answers a *may* question, so it also carries
`"kind": "may"` edges from a `var` declaration and from every `set` to every
read of that cell (`t96 ~> t97 (cell 'x', may)` in text mode). Which write
actually supplied a given read is a runtime fact; over-approximating it is
correct, while under-approximating it would report that a `set` affects
nothing. Each read reached that way is also listed in `frontier`, with
`complete: false`, so a client can tell an exact answer from an
over-approximated one.

**Slice** prints the smallest subgraph that still produces every target.
Useful for focused visualizations and for extracting the interesting part of a
larger program. `edges` are the edges of the subgraph induced on `terms`
(value, dispatch, and cell may-edges whose two ends are both in the slice).
One `--term` gives its provenance unless `--slice` is passed.

On a cell-free program this is the smallest such subgraph. On a program that
reads a `var` it is deliberately **not** minimal: it also pulls in the
declaration and every `set` site, transitively, and reports
`"minimal": false` with a `Not minimal — N cell reads crossed:` block. Too
small would silently compute a different value; too big only loses precision.

### Cells and the frontier

A `var` binds a mutable heap cell (see
[`var` and `set`](standard-docs/syntax/var.md)). The cell operand of a
`CellRead`, a `CellWrite` or a closure capture is an *identity* edge — it names
which box, not which value — so a backward walk never crosses one. Every stop
is reported as a **frontier** entry naming the var, its declaration, and the
complete set of writes that could have supplied the value:

```
Frontier (1):
  t97: read of var 'x' (not traced)
    possible write: t96 [line 2, column 1]
```

In `--json` output each entry is
`{read_term, decl_term, var, summary, captured, host_writable, resolution,
writes: [{term_id, line, column}, ...]}`: `captured` when the read is a
closure capture, `host_writable` for a `state var`, and `resolution`
`"not_traced"` from `graph`. `explain` resolves the boundary to the exact write
(matched on the cell, so one declaration that makes several cells, such as a
`var` in a loop body, does not confuse two of them), lists every recorded write
in order, and reports `truncated` when `max_depth` cuts the chain short.

The write set is complete because no expression evaluates to a cell, so the
only way to reach one is a name lexically bound to its declaration. The
exception is a `state var`, whose slot the host can also write through
`set_state`; that case is printed rather than glossed.

`graph` never runs the program, so it always gives this static
answer (`"resolution": "not_traced"`). `explain` does run it, and so resolves
the boundary to the exact write and continues the chain through it.

`--term x` on a `var` resolves to the *last* `CellWrite` on that name, since
name lookup is last-wins. `explain` from the write shows that write's own
chain, and `graph --direction forward` from it shows every read the write may reach.
Pass an explicit `--term tNN` to start somewhere else.

### `graph --dot` — Graphviz DOT export

```
petal graph --dot [--all] <file.ptl>
petal graph --dot [--all] -e '<code>'
```

Prints the dataflow graph in DOT format, ready to pipe into `dot -Tpng`.
With no `--term` it is the whole graph, and phantom builtin terms are hidden
unless `--all` is given. With one or more, it is the targets and the terms the
query reached. `--dot` and `--json` are two output forms: pick one.

Nodes are colored by role (constants light blue, state pink, user bindings
white) so the output stays readable on mid-sized programs.

## Builtin Phantom Terms

Every compiled program starts with one phantom term per registered native
function (`t0`, `t1`, …) in the root block: a `Copy` with no inputs whose
`name` is the native's name. They exist for name resolution and for using a
builtin as a value, they are not listed in any block's `terms` array, and
they do not execute. User terms are numbered after them, so the first user
term's id is the number of natives registered, and it moves when a host
registers natives of its own.

In `show ir --json` output (and `show ir --all` text) everything before the
first non-phantom term is a phantom; the default text output and the
`--user-only` JSON view hide them.

[dev/Architecture.md](dev/Architecture.md#native-functions) says how natives
are registered and numbered, and
[dev/ir-as-target.md](dev/ir-as-target.md#binding-phantoms-and-builtins) what
an imported IR document needs of them (nothing, unless it wants a builtin as
a value).

## Traversing the IR

JavaScript helpers for walking a `show ir --json` document (a block's terms,
dataflow inputs, the block tree, constants) are in
[Reading a document](dev/ir-as-target.md#reading-a-document) in
dev/ir-as-target.md.
