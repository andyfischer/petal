# Clock values

How a script reads the time without being run on every frame, and how a host
knows when to wake up. This is what makes Petal's event-based execution work
for the clock; the plan it belongs to is
[event-based-runtime.md](../tasks/event-based-runtime.md), and the gate it
feeds is described in [frame-gate.md](frame-gate.md).

## The problem

The frame gate skips a run when nothing the last run read has changed. The
clock changes on every frame. So a script that reads `time()` for any reason
runs on every frame, and most reasons are not animation:

```petal
if time() - shown < 2.0 then draw_toast() end     # true for 2 s, then false
if int(time() * 2) % 2 == 0 then draw_caret() end  # flips twice a second
```

Neither of those needs sixty runs a second. The first needs one run when the
two seconds are up. The second needs two runs a second.

## The idea

`time()` returns a number that knows it is moving. A *clock value* is a float
with a rate: its exact value now, and how fast it changes per second of the
clock. `time()` has rate 1.

- **Arithmetic with ordinary numbers keeps it a clock value.**
  `time() - shown` has rate 1; `(time() - start) / duration` has rate
  `1 / duration`; `-time()` has rate -1.
- **A question is answered now, with an expiry.** A comparison (`<`, `<=`,
  `>`, `>=`, `==`, `!=`) or a rounding (`floor`, `ceil`, `int`, `round`)
  gives an ordinary value, computed from the exact value. The runtime works
  out how long that answer will hold and registers a *deadline* with the
  frame gate for that moment.
- **Piecewise-linear functions stay clock values, piece by piece.** `%`,
  `fract`, `abs`, `min`, `max` and `clamp` give a clock value while the
  result is moving linearly, with a deadline at the kink (the wrap, the zero
  crossing, the bound). So `fract(age * 1.1) < 0.55` is a question about a
  sawtooth: it costs two runs a cycle.
- **Anything else uses it up.** Drawing it, storing it, passing it to a
  native, calling `sin` on it, formatting it: the value becomes an ordinary
  float and the run is recorded as having read the clock, exactly as before.
  That run is needed again on the next frame.

So the two lines above cost what they should, with no change to how they are
written. A script that shows a moving thing (`draw_circle(x + sin(time()))`)
still runs every frame, because it must.

The values a script computes are bit for bit the values it computed before:
the clock value carries the exact float, and every question is answered from
it. Only *when the script runs* changes.

## What is a clock value and what is not

| Expression | Result |
|---|---|
| `time()` | clock value, rate 1 |
| `time() - t0`, `time() + 3`, `2 * time()`, `time() / d` | clock value |
| `time() < t`, `time() - t0 >= 2.0` | bool; deadline when it flips |
| `floor(time() / p)`, `int(time())`, `round(x)` | number; deadline at the next step |
| `time() % p`, `fract(time())` | clock value (a sawtooth: linear until it wraps), with a deadline at the wrap |
| `abs(x)` | clock value, with a deadline where `x` crosses zero |
| `clamp(p, 0.0, 1.0)`, `min(p, 1.0)`, `max(p, 0.0)` | between the bounds, a clock value with a deadline where it lands; at a bound, a plain float with a deadline where it leaves (none if it never will) |
| `time() - time()`, `a / time()`, `time() * time()` | used up: plain float, the run reads the clock |
| `sin(time())`, `"{time()}"`, `draw_text(time(), …)` | used up |
| `state t0 = time()`, `rec.at = time()`, `[time()]` | the store holds a plain float; the run reads the clock |

Clock values live in registers, arguments, return values and closure
captures, so helper functions pass them through:

```petal
fn age() -> float
  state start = time()
  time() - start          # returned as a clock value

if fract(age() * 1.1) < 0.55 then draw_caret() end
```

Everything that leaves the VM gets the plain float: `state`, `var` cells,
lists and records, natives, the run's result. `type(time())` is `"float"`.
There is no way to observe that a value is a clock value except by the
script being run less often.

The petal-ui helpers are one-liners on top of this (`ui/_base.ptl`):
`before(t)`, `after(t)`, `phase(period)`, `progress(start, duration)`. They
exist for readability. `elapsed()` and bloom's `age()` return clock values.

## Storing a time

The run that stores `time()` reads the clock, so one more run follows it.
That next run does not store, so it reads nothing, and the script settles.
This is the idiom to use for anything that measures time:

```petal
state shown = -10.0
if clicked then shown = time() end        # one extra run
if time() - shown < 2.0 then … end         # then asleep until the deadline
```

The idiom to avoid is summing `dt()`:

```petal
state age = 0.0
age += dt()                # writes state on every frame: never settles
```

`dt()` is right for integrating motion (a velocity, a spring). It is wrong
for measuring time, because the sum changes `state` on every run and the gate
can never skip. `petal lint` reports it (`dt-timer`), and `--gate-stats` names
such a line in a running script (see below).

## Deadlines

A deadline is a record on the stack's `RunDeps`: the clock binding, the time
the question was asked, and the time its answer expires. `Env::run_needed`
reports `RunReason::Deadline` when the clock binding reads at or past the
earliest expiry, or reads *before* the time the question was asked (a clock
that went backwards, as a timeline rewind does). A question whose answer will
never change going forward (`time() > t` once true) still registers an
infinite deadline, so that a rewind is caught.

`Env::next_deadline(stack)` is the earliest finite expiry. A host that sleeps
uses it as its wake-up time.

Deadlines are set a hair early (`ramp::margin`: a millionth of the wait, plus
a relative and an absolute epsilon), never late. A frame that lands in that
margin runs once more than strictly needed and gets the old answer again;
it never misses a flip. The cost is a few extra runs around each boundary,
which is why `phase(0.5)` over ten seconds costs a few more than twenty runs.

## Memoized scopes

A memoized scope ([memo-scopes.md](memo-scopes.md)) that asks a clock
question records a `Dep::Deadline`: it replays until the deadline, then
re-records. A scope that uses a clock value up, or returns one, records a
`Dep::Clock` valid only at the same clock reading. Validating either
re-registers the read or the deadline with the frame gate, so a replayed
scope still wakes the host on time.

## The run policy

Clock values are a `RunPolicy` switch (`clock`): on in `fast` and `replay`,
off in `baseline` and `explain`, and off for traced and speculative runs.
With it off, `time()` returns a plain float and every clock read is a tracked
read. `baseline` is the oracle: `core/tests/all/clock_values.rs` and
`test/ui-corpus/tests/gating.rs` run the same frames under `baseline` and
under the gated policies and require the same output on every frame.

## Hosts that sleep

`petal_ui::wake::next_wake(env, stack)` answers, after a frame, when the next
one has to run:

| `Wake` | Meaning |
|---|---|
| `NextFrame` | The last run left `state` unsettled, drew random numbers, or used a clock value up (it shows something moving). |
| `At(t)` | Nothing until `time()` reaches `t`, unless an event comes first. |
| `OnEvent` | Nothing until input, or a change the host reports (`Env::note_host_data_changed`, `Env::invalidate_run`). |

The loop is the same for every host:

```text
match next_wake(env, stack):
  NextFrame → poll events, wait for vsync
  At(t)     → wait for an event, at most until the clock reads t
  OnEvent   → wait for an event
bind the clock and the inputs
if env.run_needed(stack): run, paint, present
```

Two rules for the clock a sleeping host binds:

- `time()` advances by what really passed, sleep included.
- `dt()` on the first frame after a sleep is one frame's worth, not the
  length of the sleep. To the script the slept frames were skipped; a spring
  must not take a quarter-second step.

Who sleeps today:

| Host | State |
|---|---|
| `petal-desktop-sdl` (`game_loop.rs`, windowed, timeline off) | Sleeps in `SDL_WaitEventTimeout`. `PETAL_EVERY_FRAME=1` turns it off. An idle app wakes four times a second to look at its file watcher. |
| A downstream creative suite's editor shell (a design tool's window) | Sleeps when the tool answers `Activity::Idle` from `Tool::activity`; one tool does so far. An idle window still runs its UI once a second (a heartbeat), and the shell can log why each frame ran. An environment variable of that shell turns sleeping off. |
| Garden, web canvas, the C bridge | Gate each frame as before; they do not sleep on deadlines yet. `next_wake` is what they would ask. |

In a frame loop, a dependency the gate cannot see costs one stale frame. In a
sleeping host it is a frozen window until the next event. Every native that
reads something outside the binding table must declare it
(`NativeEffects`, `note_host_read`), and the host must report its changes.

## Finding what keeps a script awake

`petal-ui-run --gate-stats` (and `garden-panel-run --gate-stats`) prints, when
a run ends unsettled, the write responsible (`Env::unsettled_report`):

```text
not settled: this `state` write leaves a different value on every run [line 534]
    clock += step
not settled: `state var idle` holds a different value after every run
```

The usual causes, and their fixes:

| Cause | Fix |
|---|---|
| `x += dt()` used as a timer (`petal lint`: `dt-timer`) | store `time()` when it starts, subtract |
| `frame_count()` stored as "this frame" | a module `var` (it starts over on every run), or two flags (`bloom/interact.ptl`'s capture claim) |
| an animation helper that reads `dt()` after it has landed | return early when the value equals its target (`approach`, `ease_to`, `enter`, `spring`, `impulse` do) |
| easing that never reaches its target exactly | snap when within an epsilon |

## Where the code is

| What | Where |
|---|---|
| `Value::Ramp`, `Ramp` (16-byte `Value` kept) | `core/src/value.rs` |
| The arithmetic, the questions, the margins | `core/src/ramp.rs` |
| VM: consuming reads, ramp-aware `binop`/`cmp`, natives | `core/src/backend/bytecode/vm/ramp.rs`, `dispatch.rs`, `fast.rs`, `native.rs` |
| Deadlines, the clock binding, the unsettled write | `core/src/run_deps.rs` |
| `PetalCxt::clock_value` (how a native returns one) | `core/src/native_fn/cxt.rs` |
| Which builtins are questions | `ramp::RampOp::NAMED`, filled into `NativeFnTable.ramp_ops` |
| Memo dependencies | `core/src/memo.rs`, `vm/memo.rs` |
| `time()` | `core-stdlib/ui/native/src/input.rs` |
| `next_wake` | `core-stdlib/ui/native/src/wake.rs` |

## Limits

- **One clock.** A clock value is tied to the binding the native named
  (`time`). Two clock values meeting in one operation are used up.
- **Linear only.** `sin(time())` and `time() * time()` are used up. An easing
  curve applied to a clamped progress is fine: `ease_out(progress(t0, d))`
  runs every frame while it moves and stops when it saturates.
- **Captures stored in `state` can hold a stale clock value.** A closure that
  captured one and was stored keeps the old value and rate. Its questions
  still register deadlines from the stale value, so the worst case is a wake
  that was not needed.
- **`dt()` and `frame_count()` are ordinary reads.** A run that reads either
  is needed on the next frame.
- **Pointer moves still run the script.** Hover cutoff (running only when the
  pointer crosses a boundary something asked about) is the next step; the
  same "question with an expiry" shape applies.
