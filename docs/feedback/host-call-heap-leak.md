# Host calls leak heap values until a collection that never comes

From Legends (2026-12-09), found while measuring server memory per world for M7-T1 (legends docs/plan/evidence/M7/backend-design.md, section 8).


**Host calls leak heap values until a collection that never comes.** Legends calls
`petal::Vm::call("think", args)` once per mob per tick (`runtime/ai/src/ai.cpp:360`). The arguments
are materialized into the VM heap (`petal_bridge::builder::materialize` → `Heap::alloc_map`,
`alloc_list`, `alloc_vec3`). `pb_vm_begin_frame` → `petal_ui::input::bind_input` → `hit::roll`
also allocates a list every frame.

None of it is reclaimed. That is ~4.2 KiB per tick for 4 minds, linear to 546 MiB over 144,000
ticks. `Heap::should_collect` is only polled while bytecode runs, so short host-driven calls
apparently never reach a collection.

**Wanted:** either a collection point at the host boundary (on `call` entry or exit, or at
`begin_frame`, when `alloc_charge >= gc_budget`), or an explicit `Vm::collect()` a host can call
between ticks.

**To reproduce:**

```
legends_server --world content/world/camp/main.ptl --combat content/abilities/basic.json --ai content/mobs/beasts.json --ticks 144000 --fast --worlds 1
```

Then compare `server-memory footprint_kb` with a run of `--ticks 20000`.


Impact: a hosted world grows by about 300 MiB per world-hour while mobs think, which blocks Legends' M7 memory-flat soak and hosting.
