# Debugging: finding out why a Petal program does what it does

Petal compiles a program to a dataflow graph: every expression is a *term*,
and every term records the terms it was computed from. Most of the tools
below read that graph, either with the program's run values (`explain`,
`run --report`) or without running anything (`graph`, `show`). This guide is
organised by the question you are asking. The table at the end maps each
question to its command.

The examples use this program, `shop.ptl`:

```petal
let TAX = 0.2
let DISCOUNT = tunable(5)

fn line_total(price, qty)
  price * qty

fn order_total(items)
  let subtotal = sum(map(items, fn(i) -> line_total(i.price, i.qty)))
  let taxed = subtotal * (1 + TAX)
  taxed - DISCOUNT

var orders = 0
set orders = get orders + 1

state visits = 0
visits += 1

let cart = [{price: 10, qty: 2}, {price: 4, qty: 3}]
let total = order_total(cart)
print("total: {total}")
print("visits: {visits}")
```

Every command here takes `-e '<code>'` in place of a file, which is handy
for a quick experiment.

## 1. Why is this value X? `petal why`

```sh
petal why total shop.ptl           # a binding
petal why order_total.taxed shop.ptl   # one inside a function
petal why shop.ptl:9 shop.ptl      # the value a line made
petal why "total: 33.4" shop.ptl   # text the program printed
petal why error shop.ptl           # what a failed run failed on
```

It runs the program quietly, then prints how the value was made: each step is
a name, call, field or condition with the value it had at that moment, its
line, and the steps under it. It follows a call into the function, a parameter
out to the argument, a branch the way it went, and a `var` to the `set` that
last wrote it. `--steps <n>` shows more, `--json` gives the tree, and the
options of `petal run` (`--runs`, `--seed`, `--from`) select the run.

A runtime error and a failed `petal test` print the first steps unasked, by
running the program a second time. They only name the command instead when the
run took more than 3 seconds or writes outside the program.

### The same question by term: `petal explain`

`petal explain --term <name_or_id>` is the older form, by IR term. It stops at
calls. `--json` gives `{term_id, name, output, chain, complete, truncated}`;
`petal show ir` lists the term ids.

### What was everything set to? `--vars`

```sh
petal run --vars shop.ptl                     # every variable
petal run --report observe shop.ptl           # the functions too
petal run --report observe --json shop.ptl    # {output, observations}
```

Prints the last value bound to every named variable, keyed by function
(`order_total.taxed = 38.4`), even when the run fails. The prelude's
bindings are left out; a module you import yourself is listed.

## 2. What would a change reach? `petal affects` and `petal graph`

`petal affects TAX shop.ptl` lists, by file and line, everything that could
change if `TAX` did.

`graph` answers from the compiled program alone. Nothing runs.

```sh
petal graph --term total shop.ptl                        # back: what total is computed from
petal graph --term TAX --direction forward shop.ptl      # forward: everything TAX reaches
petal graph --term total --term taxed shop.ptl           # slice: the code both need
petal graph --term total --slice shop.ptl                # slice for a single term
petal graph --term total --json shop.ptl
petal graph --term total --dot shop.ptl > total.dot     # Graphviz DOT: dot -Tsvg total.dot
petal graph --dot shop.ptl > all.dot                     # the whole program (--all adds builtins)
```

The JSON shape is the same for every query: `direction`, `targets`,
`target_terms`, `terms`, `edges`, `frontier`, `complete`, `minimal`.

**The `var` caveat.** A `let` is an exact dataflow edge. A `var` is a
mutable cell, and which `set` supplied a given read is only known at run
time. So a backward walk stops at each read of a cell and lists it under
**Frontier** with every write that could have supplied it, and the answer is
`complete: false`. A forward walk crosses the cell along "may" edges to
every read, so it can over-report.

```
$ petal graph --term orders shop.ptl
...
Frontier (1):
  t579: read of var 'orders' (not traced)
    possible write: t582 [line 13, column 1]
```

When you need the actual writer, use `petal why`, which runs the program.
Code written with `let` gets exact answers from both.

## 3. What did the compiler make of my code? `petal show`

Each stage, without running anything (`--json` on all of them):

```sh
petal show tokens shop.ptl      # the lexer's tokens: when a syntax error makes no sense
petal show ast shop.ptl         # the syntax tree: how a line was parsed
petal show ir shop.ptl          # the term graph, with term ids, names and positions
petal show bytecode shop.ptl    # what the VM runs
petal show static shop.ptl      # which top-level declarations are static, and why not
```

`show ir` hides the prelude and builtin terms; `--all` shows them.
`show ir --json --user-only` is a filtered JSON view for reading.

`show static` says whether each top-level declaration is `static` (one
value for this source text, built once), a `function`, or `dynamic`, and
why.

### Why does this helper never replay? `show static --deps`

A host that runs a script every frame records function calls and replays a
call whose inputs did not change. `--deps` says what each function depends
on and which ones can never replay. For `replay.ptl`:

```petal
var hits = 0

fn label(n)
  set hits += 1
  "item {n}"

fn stamp(n)
  "{n} roll {random()}"

print(label(1), stamp(2))
```

```
$ petal show static --deps replay.ptl
stamp: may RNG | EFFECT; every call RNG | EFFECT
label: may MODULE_VAR; every call MODULE_VAR
never replays: stamp: calls `random` on every call (class EFFECT: a draw from the random stream)
never replays: label: uses var `hits` on every call (class MODULE_VAR): a top-level var is a new cell every run, so the record never validates; a `state var` is one cell for the life of the program
```

`petal lint --rules-enable=never-replays` reports the same as lint findings
with file and line.

## 4. What happened during a run? `petal run`

```sh
petal run --report observe shop.ptl          # last value of every named variable (stdout)
petal run --report emits shapes.ptl          # every emit, with the call that made it (stdout)
petal run --report profile shop.ptl          # instruction, builtin and allocation counts (stderr)
petal run --report dups shop.ptl             # copy-on-write duplications and allocations (stderr)
petal run --report static shop.ptl           # did a "static" declaration touch a dynamic input?
petal run --report effects shop.ptl          # natives that do more or less than they declare
petal run --policy fast --runs 100 --report memo shop.ptl   # what memoizing each call was worth
petal run --report observe,profile shop.ptl  # several at once
petal run --record-trace trace.json shop.ptl # every executed term and its value, as JSON
```

`--record-trace` writes `{capacity, count, events}`. Each event is one
executed term:

```json
{ "seq": 1, "term_id": 70, "name": null, "op": "Add",
  "line": 2, "column": 9, "inputs": ["10", "2"], "result": "12" }
```

`name` is the variable the result was bound to, or `null`. `inputs` and
`result` are display strings, not raw values. The buffer holds the last
200,000 events; older ones are dropped.

**Reproducible runs.** `--seed <n>` (or `PETAL_SEED=<n>`) makes `random()`
replay the same draws. `--runs <n>` runs the script n times on one stack, as
a host does every frame: state and memo records carry over, which is how to
see frame-to-frame behaviour without a host.

**State.** By default each `petal run` starts every `state` from its initial
value (and warns that it does). To keep state between runs:

```sh
petal run --runs 400 --save day400.json sim.ptl   # run to the interesting point
petal run --from day400.json --runs 5 sim.ptl     # go on from it, as often as you like
petal run --state-storage state.json shop.ptl     # load the file, then save over it
```

`--from` never writes its file, so every run starts at the same point, with
edited code too. The files are plain JSON. A run that fails saves nothing.
For named, forkable states see
[Debugging stateful code with sessions](#9-debugging-stateful-code-with-sessions).

**Is it the optimizer?** Output must be the same under every run policy.
`--policy baseline` (or `--no-opt`) turns off the optimizer and
memoization. If the output changes, that is a Petal bug, not yours: report
it with the program.

## 5. Which code drew this, and which literal moves it?

For programs that emit values (draw commands, `push_output`), such as
`shapes.ptl`:

```petal
import io

let gap = 40
let left = tunable(20)

fn place(i)
  left + i * gap

for i in range(3) do
  push_output(symbol("shapes"), place(i))
```

```sh
petal run --report emits shapes.ptl
```

```
Channel 'shapes' (3 emits):
  [0] push_output [line 10] <- 20
      native args: [0, 20]
      arg 0: computed
      arg 1: computed
  ...
```

Each emit is numbered per channel and names the call that produced it, with
per-argument edit info (`literal`, `binding` or `computed`; `--json` adds
spans and term ids). Then ask which source literal would put an emit where
you want it. `petal solve main.ptl --want "moon.x = 616" --allow ORBIT` does
that by name, for several goals at once (`petal help solve`). For one emit by
number, use `propose-edit`:

```sh
petal propose-edit --channel shapes --emit 2 --value --to 130 shapes.ptl
petal propose-edit --channel shapes --emit 2 --value --to 130 --allow gap shapes.ptl
petal propose-edit --channel shapes --emit 2 --value --to 130 --explain shapes.ptl
petal propose-edit --channel shapes --emit 2 --value --to 130 --apply --pick 2 shapes.ptl
```

```
goal: shapes[2] value (push_output, line 10): 100 -> 130
2 alternatives:
  1. [verified, config] set `left` to 50 (line 4); also moves 2 other emits (shapes[0], shapes[1])
  2. [verified] set `gap` to 55 (line 3); also moves 1 other emit (shapes[1])
```

It re-runs the program with each candidate literal nudged, so it solves
through function calls and loops, and verifies every answer by running it.
`--explain` lists every literal it considered and why it was left out, which
is also a good answer to "what does this value depend on, at run time?".
Without `--apply` nothing is written. Goals, filters and budgets:
`petal help propose-edit`. If the script uses `random()`, pass the same
`--seed` to `run --report emits` and `propose-edit`.

## 6. Is this slow, and where?

```sh
petal run --report profile shop.ptl          # where the instructions and native time go
petal run --report profile:100 shop.ptl      # only native calls of 100 µs or more
petal bench --fn order_total shop.ptl        # cost of one call, optimizer on vs off
petal bench --fn order_total --fn line_total --iters 200 --json shop.ptl
```

`--report profile` breaks down instructions by opcode and function, native
time by native and by calling line, and allocations by line. `bench` reports
per call: instructions, milliseconds (mean, min, median, p95), allocations,
copies and collections, inclusive and `self`. `--report dups` counts list
and record copies: many in a loop usually mean a value is shared where you
expected an in-place update.

For a script a host reruns every frame, slowness is often a call that
should replay and does not: `petal show static --deps`
([`petal show`](#3-what-did-the-compiler-make-of-my-code-petal-show)).

## 7. Reading errors

**Check errors** are found before anything runs. `petal run` refuses a
program with one, even if the bad line would never be reached:

```
error: undefined variable `totl`
 --> [line 1, column 7]
  |
1 | print(totl)
  |       ^^^^
1 error found by check; the program was not run
```

The message often says the fix (`push_output` is a builtin of the `io`
package: add `import io`). Warnings (a type mismatch against an annotation,
a discarded result) print and the program runs.

**Runtime errors** happen during the run and carry a stack:

```
Error: Index 0 out of bounds (len 0) [line 5, column 3]
  |
5 |   items[0].price
  |   ^^^^^^^^
Stack trace:
  in first_price() [line 8, column 7]
```

**Check first.** `petal lint` runs the same compile check as `run` without
running anything, plus style rules. It is the cheap gate after every edit:

```sh
petal lint                              # every .ptl under the current directory
petal lint --single-file shop.ptl
petal lint --single-file --json shop.ptl  # {ok, warnings: [...], findings: [...]}
```

**Errors as data.** With `--json`, a failing `run` (and `lint`, `explain`,
`graph`, `bench`) prints an error object: `error`, `phase`, `message`,
`line`, `column`, `caused_by`, `stack`, and for front-end failures an
`errors` list with every diagnostic. `phase` says which stage failed:
`lex`, `parse`, `module` (an import), `compile`, `check`, `lower`, `link`
(a native or host interface this runner lacks), `runtime`, or
`state-storage` (and `term` for an `explain` term that does not exist).
Under `run --json` stdout is always one JSON object: what the program
printed is in its `output` field, beside the error's fields.

A script that imports a host's interface (`import ui`) checks clean but is
refused by `petal run` at the `link` phase: run it with that host's runner.

## 8. Debugging with tests

Pin a bug down as a `test` block in the file, next to the code:

```petal
test "small orders get nothing" do
  expect_eq(discount(100), 0, "100 is not big")
```

```sh
petal test                              # every test under the current directory
petal test checkout.ptl --filter small  # only tests whose name contains "small"
petal test --list .                     # what would run
petal test --show-output checkout.ptl   # print what passing tests printed too
```

`expect`, `expect_eq` and `expect_near` record a failure with both values
and carry on; `assert` stops the test. A failing test shows what it
printed. `petal run` never runs tests. More: `petal help testing`.

## 9. Debugging stateful code with sessions

A bug that only shows after some runs of a stateful script needs the state
it happened in. A session stores named states you can fork, freeze and
replay:

```sh
petal session start repro
export PETAL_SESSION=repro               # or --session repro on each command
petal run shop.ptl; petal run shop.ptl  # state `default` now holds visits = 2
petal session state fork default before-bug --freeze
petal run --state before-bug shop.ptl    # replays from the same state every time
petal session state show before-bug      # the state as JSON
petal session state save crash --from-file state.json   # import a --state-storage file
petal run --no-state shop.ptl            # from the initial values, saving nothing
```

A UI app works the same way with `--host ui-headless`: play to the screen you
want with a scenario, freeze that state, and start every later run from it.
To reach a state no scenario gets to easily, `export` one, edit the JSON and
`save` it under a new name. `frame_count()` and `time()` start from 0 each run.

A frozen state is loaded and never written back, so every run of a fix
starts from exactly the state that showed the bug. Edit inside the session
and compare the two versions on that state:

```sh
petal session edit shop.ptl --old "visits += 1" --new "visits += 10"
petal session diff --dynamic --state before-bug
petal session abandon repro              # when done
```

More: `petal help sessions`.

## 10. MCP tools, for agents

`petal mcp` serves the same tools to an agent over MCP (client config:
command `petal`, args `["mcp"]`). Each runs a snippet in a temp directory,
killed after 10 seconds:

| Tool | Same as |
|---|---|
| `TestSnippet` | `petal run`, then `petal test` if the snippet has tests; `trace: true` adds the run's trace |
| `LintSnippet` | `petal lint --json --single-file` |
| `ShowStage` | `petal show tokens\|ast\|ir\|bytecode` |
| `ExplainTerm` | `petal explain --json --term` |
| `TraceEmits` | `petal run --report emits --json` |
| `ProposeEdit` | `petal propose-edit --json` |
| `SessionStart`, `SessionRead`, `SessionEdit`, `SessionWrite`, `SessionStatus`, `SessionDiff`, `SessionInterfere`, `SessionCommit` | `petal session ...` |

The snippet tools take an optional `session`.

## Question → command

| Question | Command |
|---|---|
| Why is `x` this value? | `petal why x file.ptl` |
| What was every variable at the end (or at the crash)? | `petal run --report observe file.ptl` |
| Everything that executed | `petal run --record-trace t.json file.ptl` |
| What is `x` computed from? | `petal graph --term x file.ptl` |
| What would changing `x` reach? | `petal affects x file.ptl` |
| Smallest code computing these values | `petal graph --term a --term b file.ptl` |
| Picture of the graph | `petal graph --dot file.ptl > g.dot` (then Graphviz) |
| How was this line lexed / parsed / compiled? | `petal show tokens\|ast\|ir\|bytecode file.ptl` |
| Is this declaration static? | `petal show static file.ptl` |
| Why does this function never replay? | `petal show static --deps file.ptl` |
| What did the program emit, from which call? | `petal run --report emits file.ptl` |
| Which numbers make the output what I want? | `petal solve file.ptl --want "moon.x = 616" --allow NAME` |
| Where does the time go? | `petal run --report profile file.ptl` |
| What does one call of `f` cost? | `petal bench --fn f file.ptl` |
| Does it compile? | `petal lint --single-file file.ptl` |
| Same random draws every run | `petal run --seed 1 file.ptl` |
| Keep state between runs | `petal run --state-storage s.json file.ptl` |
| Many frames in one process | `petal run --runs 60 file.ptl` |
| Replay a frozen state | `petal session state fork default s --freeze`, then `petal run --state s file.ptl` |
| Is the optimizer to blame? | `petal run --policy baseline file.ptl` |
| Run one test | `petal test --filter name file.ptl` |
