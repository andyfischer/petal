# Proposal: the frame gate through the C bridge

Status: implemented, 2026-12-06 (bridge, its tests and the docs listed below)

## Summary

A C or C++ host cannot skip a frame today. `pb_vm_run` always clears the output
buffers and runs the whole program (`integrations/petal-c-bridge/src/vm.rs`,
`Vm::run`), and the frame contract says so: "The C bridge always runs"
(`docs/game-engine-features/frame-contract.md`). The gate itself is finished in
core: `Env::run_needed_reason`, `Env::next_deadline`, `Env::last_run_read`,
`Env::invalidate_run` and `Env::unsettled_report` (`core/src/env/run.rs`), and
petal-ui's frame core and `wake::next_wake` already sleep with it. Only the
bridge does not expose it ("sleeping in Garden, web canvas and the C bridge",
`docs/tasks/todo.md`).

Add five calls that expose what core has, nothing new in the runtime:

```c
typedef enum pb_run_reason {
    PB_RUN_NOT_NEEDED = 0,   /* running again would reproduce the last run */
    PB_RUN_NO_RECORD = 1,    /* no completed run yet */
    PB_RUN_FORCED = 2,       /* pb_vm_invalidate_run, set_state, load_state, reload, set_seed */
    PB_RUN_BINDING = 3,      /* a binding the last run read changed (its name in out_binding) */
    PB_RUN_HOST_DATA = 4,    /* host data or a revisioned class the last run read changed */
    PB_RUN_STATE = 5,        /* the last run left a `state` slot different */
    PB_RUN_RANDOM = 6,       /* the last run drew from the random stream */
    PB_RUN_DEADLINE = 7,     /* a clock question's answer stopped holding */
} pb_run_reason;

pb_status pb_vm_run_needed(pb_vm* vm, pb_run_reason* out_reason, const char** out_binding);
pb_status pb_vm_invalidate_run(pb_vm* vm);
pb_status pb_vm_next_deadline(pb_vm* vm, bool* out_has, double* out_time);
pb_status pb_vm_last_run_read(pb_vm* vm, const char* binding, bool* out_read);
const char* pb_vm_unsettled_report(pb_vm* vm);   /* NULL when the last run settled */
```

## Motivation

Legends (an MMO on this bridge) runs the same world script in the client and in
a headless server on a fixed tick (its milestone M3, item P1 of its Petal
workstream). The server should sleep while nothing changed: idle CPU near zero,
and a test that gated ticks give exactly the output of running every tick.

```cpp
// A tick host: 20 ticks per second, a run only when the gate says so.
for (int64_t tick = 0;; ++tick) {
    vm.set_int("tick", tick);                    // bound every tick
    pb_run_reason why;
    vm.run_needed(&why, nullptr);
    bool read_tick = false;
    pb_vm_last_run_read(vm.raw(), "tick", &read_tick);
    if (why != PB_RUN_NOT_NEEDED) {
        vm.run();
        store.apply(vm.drain_segments("world"));  // drained only after a run
    }
    sleep_until_next_tick_or(vm.next_deadline(), network_input);
}
```

A skipped tick neither runs nor drains: the last run's output stays the
host's, exactly as petal-ui's frame core keeps its last picture.

## Design notes

- **Watched counters first.** `pb_vm_watch_class` counters are applied before
  every run and call (`Vm::note_watched_changes`). `pb_vm_run_needed` applies
  them too, before it asks, or a watched class that moved would be missed.
  Applying them is idempotent: the run that follows sees no further change.
- **Binding name.** `PB_RUN_BINDING` names the binding (`tick`, `dt`, a host
  `set_*`) through `out_binding`, valid until the next call on the VM. A host
  uses it to explain why it is awake.
- **Which bindings change every frame is the host's to say.** petal-ui's
  `next_wake` treats a read of `time`, `dt` or `frame_count` as "next frame".
  A tick host binds its own names and a constant `dt` that never changes, so
  the bridge does not hard-code a list: `pb_vm_last_run_read` answers for any
  binding, and the host decides.
- **Revisioned classes** (`pb_vm_note_class_changed`, `set_class_revision`) feed
  the gate in core already; they report as `PB_RUN_HOST_DATA`.
- **Not loaded** is `PB_ERR_NOT_LOADED`, as for every call that needs a program.
- **Nothing about `pb_vm_run` changes.** A host that never asks keeps running
  every frame.

## Tests

In the bridge's own suites:

- Rust (`src/vm/tests.rs`): each reason, the binding's name, invalidate,
  deadline, last_run_read, the unsettled report, and a watched counter caught
  by the gate.
- C++ (`tests/bridge_tests.cpp`): a tick loop over a script that reads a tick
  only sometimes, uses `before(t)` and settles a `state`: the gated loop's
  per-tick output and saved state equal running every tick, and it skips most
  ticks.

## Docs to update

`frame-contract.md` (the C bridge row and "always runs"), `embedding-c.md` (a
section on sleeping), `docs/tasks/todo.md` (the C bridge part of the sleeping
item), the bridge header's comments and `CHANGELOG.md`.

## Observed while testing

At a clock question's boundary core errs early: the run at exactly the
deadline's time records a deadline a hair before that time, so the next frame
runs once more and finds nothing new (the C++ test counts it). One extra run,
never a missed one.
