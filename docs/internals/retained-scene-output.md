# Retained scene output

How a host that re-declares its whole world every frame (a game scene, a
panel) pays for what changed rather than for the size of the world. Four
mechanisms, each usable on its own:

| Section | What it gives a host |
|---|---|
| [L3](#l3-segmented-output-from-the-vm) | A replayed scope's output arrives as one reference instead of a copy of its values |
| [L4](#l4-shape-plans-at-the-bridge) | A C host reads option records by position, and learns which options changed |
| [L5](#l5-dependency-classes-and-effect-kinds) | The compiler knows what each call can depend on, and natives say what kind of effect they have |
| [L6](#l6-binding-time-split-of-option-records) | The fields of a record literal that never change are decoded and compared once |
| [L8](#l8-implicit-keys-and-keyed-loops) | A declaration without an id gets a stable key from its call path |

The labels are the ones source comments use. The benchmark behind the
section commands is `test/benchmarks/harness/scene_frame`.

## L3: segmented output from the VM

**The problem.** With memoization on, a helper whose inputs did not change
is replayed instead of run ([memo-scopes.md](memo-scopes.md)). In a flat
output buffer a replay appends every value the scope emitted again, and the
host walks them all, so a static world still costs its size every frame.

**The mechanism** (`core/src/output_segments.rs`, VM half in
`core/src/backend/bytecode/vm/memo.rs`). A host opts a buffer in with
`Env::set_output_segmented(sym, true)` (C: `pb_vm_set_segmented`). For such
a buffer:

- When a memo scope is **recorded**, the values it emitted into the buffer
  are moved out of the buffer (`split_off` at the scope's start, so nothing
  is copied) into a `SegmentBody`, together with the marks its child scopes
  left, and the buffer keeps one `SegMark` (position + `Arc<SegmentBody>`)
  in their place. A parent's body therefore holds its own values and its
  children's bodies by reference, never their values.
- When a scope is **replayed**, the VM pushes one mark for its body and
  appends nothing. (This is also why the script time drops: a replay no
  longer copies the scope's values.)
- The host **drains** a `SegmentedFrame` (`Env::take_output_segments`, C:
  `pb_vm_drain_segments`): the frame's fresh values and segment references
  in order; the definition of every segment it has not been given yet,
  children before parents; and the serials no record or buffer refers to any
  more. The channel holds every body it defined until it lists the serial
  as dropped (the first drain after nothing else holds the body), so the
  values a host was given stay live until it is told to forget them.
- A **cutoff** (a child re-executed during its parent's validation that
  produced the same output) keeps the previous record's bodies, so the host
  is never handed an equal segment under a new serial.

Identity: a segment's **serial** is process-unique (an atomic counter), so a
host cache keyed by serial is never stale, across stacks and reloads. Its
**id** is a SipHash of the call path that ran the scope, stable across
frames and runs of the same program: a new serial with a known id is that
scope's new contents. A host can
reuse a changed segment's resources (a GPU range, say) by its id.

A buffer is not segmented while emit tracing is on (a
body does not carry origins); scopes that get no record (effectful, folded as
too small, past the table's bounds, cold call sites) leave their values in
the buffer as fresh items; `take_output_buffer` on a segmented buffer
returns it expanded, so a host that has not been taught segments keeps
working; turning segmentation off expands what is undrained, and records
made while it was on replay flat. Bodies are GC roots through the memo
records, the undrained marks and the channel's delivered set; a host may keep
the `Value`s of a definition until its serial is reported dropped
(`kept_definitions_stay_live_until_dropped` checks this with the
record replaced and the collector run before that drain).

**The host contract**, in full: keep a map serial → what you made of the
segment; for each definition build its entry (its child references are
already defined); walk the items, splicing a kept segment wherever one is
referenced; after the walk, forget the dropped serials. `SegmentCache` in
`output_segments.rs` is the reference implementation (it expands back to the
flat buffer), and `VmSegHost` in `scene_frame` the realistic one: a frame is
a list of chunks (a fresh draw, or a kept segment), and bodies are reference
counted by the live segments that declare them, so reaping walks segments
that came or went, not bodies.

**The bridge.** `pb_vm_set_segmented`, `pb_vm_drain_segments` (filling a
`pb_segments`: `pb_seg_entry` items, `pb_segment` definitions with `scope`
and `serial`, and the dropped serials) and `pb_vm_reset_segments` (a host
that lost its cache; the next drain defines everything again), documented in
`petal_bridge.h` ("Segmented output buffers") and in
[embedding-c.md](../usage/embedding-c.md#segmented-buffers-a-static-world-costs-per-scope-not-per-value);
`petal::Vm::set_segmented` / `drain_segments` / `reset_segments` in
`petal.hpp`. Values decode into one view arena per drain, valid until the
next run, as for `pb_vm_drain`.

**Measuring it.** `scene_frame` runs one world under each kind of host (flat,
retained by position, VM segments), prints median µs per frame, and hashes
every mode's world every frame to check that they agree. Its `skipped/fr`
column counts, for the VM-segments mode, the segment references spliced per
frame. The arguments are frames, city meshes, crate bodies and ships:

```sh
cd core
cargo run --release --example scene_frame -- 150 20000 4000 0
MODES="emit + memo + retained,emit + memo + VM" cargo run --release --example scene_frame
```

On a static world the VM-segments host handles a couple of references a frame
whatever the size of the world; with moving objects it pays for their fresh
declarations.

A host that keeps `Value`s between frames must compare by contents only while
the kept value is live: a fresh value is not rooted after the drain, and its
heap slot can be reused. A definition's values are rooted until its serial is
dropped.

**Checked by** `core/tests/all/output_segments.rs` (each script under memo off
with a flat buffer, memo on flat, and memo on segmented drained both through
a `SegmentCache` and flat, equal frame for frame through collections,
re-recordings, effectful scopes, cutoffs and a reload, and also runs that
fail inside a scope, a scope emitting into a segmented and a flat buffer, and
recursion past the memo depth bound; plus the identity, drop, liveness and
reset rules) and
`segmented_draw_buffers_reproduce_unmemoized_frames_across_the_corpus` in
`test/ui-corpus/tests/memo.rs` (every panel app, its draw buffer
segmented, against the unmemoized run). The bridge has
`segmented_buffer_hands_a_replayed_scope_over_as_one_entry` in
`integrations/petal-c-bridge/tests/bridge_tests.cpp`.

**Limits:**

- petal-ui and the canvas hosts drain their draw buffer flat.
- A scope id is a 64-bit hash and may in principle collide; content is
  always looked up by serial, so a collision could only mislead a host that
  reuses resources by id.
- A body is kept per buffer per record; a scope that emits into several
  segmented buffers has one body (and one serial) per buffer.
- `pb_vm_restart` leaves the old stack (and its memo records) alive, so its
  segments are not reported dropped until the VM is destroyed. A reload that
  recompiles drops them.

## L4: shape plans at the bridge

**The problem.** A C host that reads an options record
(`body(id, {shape: "box", pos: p})`) by name checks every field against an
allow-list and then scans the record once per option it supports, mostly for
options that are absent. Every record of one literal has the same keys in the
same order, so that work can be done once per shape.

**The mechanism** (all in `integrations/petal-c-bridge`):

- **Shape ids in views.** A decoded `PB_MAP` carries its record shape id in
  `integer` (never 0; `petal::Value::shape()` in C++). Every record a literal
  makes shares the literal's shape (`core/src/record.rs`), so the id says
  "same keys, same order" without looking at them.
- **Option plans** (`src/plan.rs`, `pb_plan_*`, `petal::Plan`). A plan lists
  the options a native understands. The first time it binds a record of a
  shape, it maps each option to the field holding it and notes the first
  field that is not an option; after that, binding is a one-entry cache check
  (or a hash lookup by shape id) and a pointer per present option. The host
  reads values by position (`o[MASS]`), and an unknown field is reported
  with its key, so the host keeps its own error text. Keys are only ever
  appended under a shape id (`Shape::push` keeps the id for a uniquely held
  shape), so an entry is checked against the record's field count and a
  grown shape is planned again.
- **Snapshots** (`pb_snapshot_*`, `petal::Snapshot`). A keyed declaration
  keeps one; `update` compares the bound options with the ones held, exactly
  (scalars inline by bits, strings by bytes, records and lists element by
  element; a closure never compares equal) and returns the
  changed options as a bit set. An option that stays absent costs one
  compare. The comparison is on contents, not heap ids, so it does not
  depend on values staying live between frames. A handle compares by slot, serial and class index
  (`PB_HANDLE` carries the class index in `number`), since slots and
  serials are per class: the first object of two classes are both (0, 1).
- **One key copy per shape.** The view arena keeps a key cache (shape id →
  NUL-terminated key text) that survives `reset`, so the per-call argument
  arena of a native copies a shape's keys once in its life and every record
  of the shape points at them. Heap strings and class names are copied
  straight into the arena once.
- **Host-built records share a shape** (`src/builder.rs`, a per-thread
  `ShapeCache` keyed by the key list). A native's state record, a binding or
  a call argument with the same keys gets the same shape: its cost is its
  value vector, and a script's `st.pos` hits the VM's inline cache. The cache
  holds the shape, so a script that adds a field copies it with a fresh id.

**Measuring it.** `examples/scene_frame.cpp` (CMake target
`petal_bridge_scene_frame`) runs `test/benchmarks/harness/scene_frame/scene.ptl`
through the bridge, with the scene natives either as host callbacks applied
in the call (`callback.*`) or as emitters drained after the run (`emit.*`),
reading options by name (`lookup`), by plan, or by plan and snapshot
(`diff`). Every mode's world is hashed every frame and must be identical.
A plan speeds up the reads. A snapshot costs about as much as it saves when
applying an option is an assignment, and pays where applying is costly
(rebuilding a collider or a material).

Run it from the repository root. Configure with `CMAKE_BUILD_TYPE=Release`: without it the
Rust library is still optimized but the C++ host is not, and its reads come
out several times slower:

```sh
cmake -S integrations/petal-c-bridge -B <build> -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build <build> --target petal_bridge_scene_frame
<build>/petal_bridge_scene_frame [frames] [city] [crates] [ships]
MODES=emit.lookup,emit.plan <build>/petal_bridge_scene_frame
```

**Checked by** `plan::tests` in the bridge's Rust unit tests (binding by
position across one literal's records, the first unknown field, a grown
shape planned again, a snapshot's changed bits through a spread, a nested
record, an option going absent and a closure; key text shared per shape and
kept across a reset; host-built records sharing a shape, a repeated key, and
a script append not touching the cached shape), and in `bridge_tests.cpp`
`a_plan_reads_options_by_position_and_names_an_unknown_field`,
`a_snapshot_reports_which_options_changed` and
`host_built_return_records_share_a_shape`; `c_smoke.c` binds and diffs a
hand-made view from C.

**Limits:**

- A record built by a spread that adds a field (`{...base, pos: p}` where
  `base` has no `pos`) gets a fresh shape id on every evaluation, because
  the shared shape is copied before it is extended (`RecordMap::insert`). A
  plan then checks it every call (correct, no saving), and the VM's own
  `GetField` inline caches miss on it too.
- The bridge decodes every value of a drained record, including the ones no
  plan reads. L3 segments remove that cost for replayed scopes.
- A plan's cache is per plan, not per (native, VM); a host that shares one
  plan across threads must lock it.

## L5: dependency classes and effect kinds

**The problem.** Memoization on its own decides everything at run time. It
records every scope it opens and finds out on the next frame whether the
record was worth it, and it checks a static call such as `draw_city(CITY)`
every frame. And a host native that could only say `effect` would make every
helper above it unreplayable, whether it is a draw, a keyed declaration, a
one-shot impulse or a raycast.

**The analysis** (`core/src/static_classify/dep_classes.rs`). It runs at the
end of the static-value classifier (`analyze`, so it is computed once per
program and kept with it) and reuses what that pass resolved: which user
function or native each call can reach, captures, phis, cells and blocks.
Its result is `StaticAnalysis::dep_classes()`.

- A **`Deps` bit set per term**: the native rows' input classes (`POINTER`,
  `KEYBOARD`, `CLOCK`, `VIEWPORT`, `HOST_DATA`, `RNG`,
  `BINDINGS`, `PHYSICS`, `NET`; `INPUT` names pointer and keyboard
  together), the program's own sources (`STATE`, `VAR`, `MODULE_VAR` for a
  top-level plain `var`, `ENUM` for dynamic enum data, `UNKNOWN` for a call
  it cannot resolve, `ARG` for a parameter), and what a call does
  (`EFFECT`, which also covers a random draw and a read nothing validates;
  `COMMAND`; `EMIT`; `DECLARE`; `TICKS`). `CONST` is the empty set. A term's
  mask is its own bits, its value inputs' masks, the `CellMay` edges of a
  `var` (every write reaches every read), phi sources, captures at every
  place the closure is made, the control terms it runs under, and for a
  call the summary of every function it can reach: `trace_dependents` run
  forward from every source at once and carried across calls. A function's
  `may` set is its body's union without `ARG`. The program is iterated to
  a fixed point (the lattice is finite and only grows). A summary reaches
  its callers one round later, so a call chain costs a round per level; the
  walk runs until nothing changes, and the guard of 4,096 rounds, if ever hit,
  marks everything `UNKNOWN`.
- An **every-call set per function**, a must-analysis: the terms of its body
  block in order, up to the first control term that can return from inside
  (a loop body may not run, a branch may not be taken). An `EFFECT` carries
  through a function called on every path (an effect makes every enclosing
  scope effectful, so no cutoff saves the caller). `TICKS`, `MODULE_VAR` and
  the input classes count only directly: a callee's failing record can still
  be re-executed to the same output and keep its caller valid.
- **Witnesses**: the first term that gave each bit, with the callee it came
  through and, for a native, why its row gives it. They are the lint's
  reasons.

**The native vocabulary** (`NativeEffects`, `core/src/native_fn/effects.rs`;
[native-effects.md](native-effects.md#the-four-kinds-of-engine-native)). The
four kinds of engine native are row flags with their replay rules:

| Kind | Row | Replay rule |
|---|---|---|
| declare (`body`, `point_light`) | `DECLARES` (`PB_FX_DECLARE` on an emitter) | as an emit: spliced back, or one segment; the host reaps what no visited scope repeats |
| emit (`draw_mesh`) | `EMITS` | spliced back, or one segment |
| command (`apply_impulse`, `sfx`) | `COMMAND` (`PB_FX_COMMAND`) | recorded with its arguments (`Dep::Command`) and **re-issued** on replay. Not `pure`, so never re-executed speculatively; inside a re-execution it is recorded and not issued, so the parent's replay or run issues it exactly once. Arguments a record cannot hold, or a non-nil result, make the scope effectful |
| query (`raycast`, `body_state`) | `query(PHYSICS)` (`PB_FX_READS_PHYSICS`) | `Dep::ClassRead`: valid while that class's revision holds. `Env::note_class_changed` / `pb_vm_note_class_changed` bumps it; each revisioned class has its own counter, so a physics step does not invalidate a `HOST_DATA` read. The frame gate treats a changed class as host data changed |

plus `ticks` (`PB_FX_TICKS`) for a read whose answer changes every run
(`time`, `frame_count` in petal-ui; not a fixed `dt`). From C:
`pb_vm_register_emitter_fx`, `pb_vm_note_host_data_changed`,
`pb_vm_note_class_changed` and `pb_vm_dep_classes_report`;
`Env::set_native_effects` replaces a registered row. The effect audit
accepts a command's effect and a revisioned read's host-read counter.

**What the runtime does with it** (`backend/bytecode/memo_hints.rs` writes
`BytecodeFn::memo_hint` and `Inst::Call::static_args` after lowering;
`push_closure_frame` and `memo_try` read them; details in
[memo-scopes.md](memo-scopes.md#the-mechanism), "Compile-time hints"):

- **Effect on every call**: never opens a scope (it would be given up at its
  close; its effect lands in the enclosing scope either way).
- **Ticks on every call**: opens no scope unless a recording scope encloses
  the call, which keeps the cutoff a parent can get through it (a `blink()`
  that reads the clock but answers the same bool most frames). This is the
  compile-time form of the cold-site guard for such scopes.
- **Static arguments** (top-level static data, or in a function a literal of
  literals and static captures): the replay check does not compare them.
  When the callee is also **constant** (its `may` set is only output, and
  it captures only static values, its one closure being made once per run:
  in top-level code outside any loop) the record
  holds for the life of the program: captures and dependencies are not
  checked either (when the record's own entries are only children and
  observations), so `draw_city(CITY)` is retained once and spliced every
  frame.
- `Env::set_memo_hints(stack, false)` ignores all three. A memoized run
  lowers against the analysis even with the static-value cache off.

**The lint.** `never-replays` (`petal lint --rules-include never-replays`,
opt-in, report only; `core/src/lint/never_replays.rs`) and
`petal show static --deps` name every function whose own record can never
validate, and why, down to the native: an effect on every call (through the
chain of calls on every path), a ticking read, a top-level `var` (a new cell
every run). A `PHYSICS` or `NET` query on every call is reported as *rarely*
replayed. A host gets the same with its natives:
`Env::dep_classes_report` / `Env::replay_findings`,
`pb_vm_dep_classes_report`.

```
never replays: bob: reads `now` on every call (class CLOCK), whose answer changes every run; its calls are not recorded unless a caller is
rarely replays: hit_test: reads `ray` on every call (class PHYSICS): it replays only on runs where the host did not revise PHYSICS
never replays: noisy: calls `shout` on every call, which never replays: shout calls `print` on every call (an effect a replay cannot reproduce)
```

**Measuring it.** `cd core && cargo run --release --example
dep_classes_frame` runs a static city, ships that read a ticking clock and a
HUD with a spinner, with the hints and without, and compares the two runs'
output every frame. The hints pay for a scope that would have been recorded
and thrown away, and for a static argument that is rebuilt every run;
elsewhere they change little.

**Checked by** `core/tests/all/dep_classes.rs`: a game-shaped script (a constant
city, ticking ships, declarations, commands, a `PHYSICS` query, a pure child
whose command depends on the pointer, a literal argument, a printing helper)
run frame by frame with memo off, memo on with hints and memo on without,
which must agree on every draw, declaration, printed line and issued command;
plus the classes and findings of the script, the every-call rules through
call chains, branches and early returns, a module `var` against a `state
var`, a query's revision against general host data, and the gate on a class
change.
Two more cases are a call chain deeper than 64 levels, and a lambda made in
a top-level loop whose closure a later call picks by input (both as a
constant callee and as a capture passed as a static argument). The bridge has
`commands_reissue_queries_follow_their_class_and_declares_replay` in
`bridge_tests.cpp`; `lint_state_const.rs` pins the opt-in rules.

**Limits:**

- The root frame is not a scope, so top-level code is not guarded by class.
- The mask has one `STATE` bit for every `state` declaration.
- `PHYSICS` is one revision: a `raycast` against level geometry that never
  moves is still invalidated by a physics step.
- The kinds are runtime rows. Nothing checks that a `command` returns nil or
  that a `declare` is keyed.
- The static-argument rule inside functions accepts only literals and static
  captures.

## L6: binding-time split of option records

**The problem.** In `body(1000 + i, {shape: "box", size: 2.0, mass: 5.0,
kinematic: true, color: #ff8800, roughness: 0.4, metallic: 0.2, pos: p})`
seven of the eight fields are the same on every call, but nothing said so:
each record reached the host as eight values to decode (a string copied each
time), and a keyed declaration compared all eight with last frame's to find
that only `pos` moved. L4's plans and snapshots make both cheaper per field;
the compiler knows which fields cannot change and can take them out.

**The mechanism** (`core/src/record_template.rs`).

- **At lowering** (with the static-value cache, after it): a plain record
  literal (no class, no repeated key) with at least as many static fields as
  holes gets a `TemplatePlan` on its `Inst::AllocMap`: its holes and a site
  index. A field is static when its value is a constant, a top-level value
  the cache may keep (`StaticPlan::roots`), or a term in a function body that
  is invariant across calls (`FnPlan::invariant`, the expression-level
  classifier behind `static_in_functions`; `FnPlan` is computed once in
  `static_cache::apply` and shared). Where observations are preserved (no
  `FnPlan`) only constants and top-level values count. `show bytecode`
  prints `template N holes [...]` after the map.
- **At run time** each stack keeps, per site (beside its static slots, so
  stamped by the lowering and emptied with them, and rooted for the
  collector), the static fields of the first record the literal built and a
  `record::Template`: `id`, `holes`, `len`. The record is built exactly as
  before, from the same registers; if its static fields are the site's, it
  carries the template (`RecordMap::template`, an `Arc` beside the values).
  A constant field is not compared (it is the same by construction; a
  patched literal bumps the constant revision, which empties the sites); a
  classifier-static field is compared, the same heap object first and then
  by contents (`static_cache::identical`). One that differs starts the site
  over under a new id; a site that starts over more than 8 times, or holds
  a value with no contents to name (a closure, a cell, a handle), stops tagging. The kept values are made immutable, as the cache's
  are, so what an id names cannot change under it.
- **The id** is a SipHash (fixed keys) of the keys, the hole positions and
  the static values' exact contents (kind and bits, so `1` is not `1.0`;
  strings by bytes; lists, records with keys and class, enums, dicts).
  The same literal with the same static values has the same id on every
  frame, after a reload that does not change them (including a recompile),
  in a fresh `Env` and in another process of the same build; editing one of
  them gives a new id. (A symbol is hashed by its id in the VM's table,
  stable within a process. The hash is std's `DefaultHasher`, which a Rust
  release may change, so ids are not to be kept across Petal builds.)
- **Invisible to scripts.** Equality, printing, field reads, spreads and
  copies ignore the tag, and every `&mut` method of `RecordMap` drops it,
  so a record that was written to (`set b.size = 3.0`, or `b.pos`) or
  rebuilt by a spread is untagged. `Env::set_record_templates(false)` (or
  `PETAL_RECORD_TEMPLATES=0`) builds every record untagged, the oracle.

**The bridge** (`integrations/petal-c-bridge`). A decoded `PB_MAP` carries
`pb_value::tmpl`, a `pb_template` (id, field count, hole positions, an
`is_hole` byte per field); `Value::record_template()` /
`template_id()` in C++. The view arena decodes a template's static fields
once into an arena of its own and copies those nodes into each record's
children (their text and nested children stay in the template's arena), so
only the holes are decoded. A VM's drains share one template cache
(`view::TemplateCache`), trimmed only when the views are cleared, so a
template is decoded once per VM rather than once per drain; a native's
argument arena keeps its own. `pb_snapshot_update_record(snap, record,
values, n, changed)` (`Snapshot::update(record, options)`) compares only the
options bound to holes when the record has the template the snapshot last
held (it finds the field an option is bound to by its position in the
record's children). `pb_vm_set_record_templates` switches tagging.

**Measuring it.** Both benchmarks can switch tagging off, so the two sides
come from one build:

```sh
cd core
TEMPLATES=off MODES="emit + memo + VM segments" cargo run --release --example scene_frame
cd ..
cmake -S integrations/petal-c-bridge -B <build> -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build <build> --target petal_bridge_scene_frame
MODES=emit.plan.untagged,emit.plan,emit.diff.untagged,emit.tmpl <build>/petal_bridge_scene_frame
```

Templates save decoding at the bridge and field compares in the host; script
time is the same with tagging on and off. A host in Rust that reads values
off the heap never decodes, so it only saves the compares.

**Checked by** `core/tests/all/record_templates.rs`: each script run frame by
frame with tagging on, off, with no static-value cache, with the cache
checking itself, and with memoization, which must print and emit the same;
and every pair of records with one id must agree on everything but their
holes. It covers which literals are tagged and their holes, writes and
spreads dropping the tag, ids across reloads (text moved, another literal
changed, a patched setting) and a fresh `Env`, `1` against `1.0` and
nested values, a closure in a static field, and tags through memo replays.
`record_template::tests` holds a site to its rules (a static field that
changes starts it over under another id and back again; a site that keeps
changing gives up; kept values become immutable; off tags nothing). The
static-value fuzzers (`static_fuzz`, `static_fn_fuzz`) run with tagging on.
The bridge has `plan::tests::a_templated_record_decodes_as_an_untagged_one_from_one_decode_of_its_template`
(the views equal, the static text shared), `a_snapshot_compares_only_the_holes_of_the_template_it_holds`,
and `a_templated_record_carries_its_template_and_a_snapshot_compares_its_holes`
in `bridge_tests.cpp` (on against off through a VM).

**Limits:**

- The record is still allocated whole on each evaluation.
- Spreads and writes drop the tag, also for `{...base, pos: p}` with a static
  `base`.
- Class instances and literals with fewer static fields than holes are not
  templated. Inside a top-level loop body only constants and top-level
  values count as static (`FnPlan` covers function bodies).
- The id is 64 bits; a collision could mislead a host that caches by id.

## L8: implicit keys and keyed loops

**The problem.** A declaration needs a key the host reconciles it by, and a
script had to make one up: `body("crate{i}", {...})` formats a string per
call, the host hashes it, and two helpers that happen to format the same
string collide. The runtime already has the right identity for "this
declaration, at this place in the program": the call path that keys `state`
and memo scopes, `[Call(site) | Index(i) | Key(h)]`
([state-call-paths.md](state-call-paths.md)).

**The key** (`frame::call_key_of`, `core/src/backend/bytecode/vm/frame.rs`).
A native call's implicit key is `scope_id(path ++ [Call(site)])`: the live
frame stack's full path (the same walk `state` and memo use) with the
native's own call site appended, hashed by the SipHash with fixed keys that
names memo scopes and segments. So it is the id a memo scope would have if
the native were a user function called there, and it inherits everything
the path guarantees:

- the same on every frame and every run while the call path is; call-site
  ids are derived from callee text and ordinals, so an edit elsewhere and a
  reload keep it (adding an earlier call of the same callee in the same
  function moves it, exactly as for a `state` slot);
- one per loop iteration (`for` and `while`), one per recursion depth, one
  per call site of a helper;
- under `for e in ents key e.id` it follows the entity, because the loop's
  part is `Key(hash(e.id))`, not the index;
- unique within a run wherever a `state` slot is.

A call made in a callback of `map`, `forEach` or `sort_by`'s key runs under
the element's own path part, as `state` does there, so it has a key per
element. In the callback of any other higher-order builtin (`filter`,
`reduce`, …, while `Stack::callback` is set, nested calls included) it has
**no** key: every element runs on the same path, which is why `state` is an
error there. A call with no call term (a probe re-evaluated by memo
validation) has none either.

**The API.** `PetalCxt::call_key() -> Option<u64>`, computed on request from
the borrowed frame stack (`CallKeySource::Frames`), so a native that never
asks pays nothing; no effect-row flag is involved. The bridge exposes it
twice (`integrations/petal-c-bridge`): `pb_call_key(call, &key)` for a
callback native (`petal::Call::key()`), and `PB_FX_KEYED` on
`pb_vm_register_emitter_fx`, which makes the emitter push `tag(key,
args...)` with the key as an int (nil where there is none). `PB_FX_KEYED` is
bridge-only and does not reach the effect row. A host that already gets an
explicit id keeps using it; the key is there for calls without one.

**Memoization.** A record is keyed by its scope's path, so a replay at that
path hands back emitted values whose keys are the ones a run would compute;
segments carry them the same way. Two natives are re-called outside their
call path, and both are handled:

- a **command** re-issued by a replay runs on the parent's path with no call
  term. `Dep::Command` holds the key the call read and the replay sets
  `MemoTable::reissue_key` around the re-issue, so the native gets
  `CallKeySource::Fixed`. A command deferred by a re-execution (it is not
  called then) stores the key computed at the child's own path.
- a **probe** is re-evaluated by validation with no call term, so a probe
  whose answer read its key cannot be checked: the scope is given up as
  effectful (`memo_note_native`, the probe branch).

**Keyed loops: scopes follow their entity.** Memo
records, segment ids and declaration keys are all keyed by the path,
and a keyed loop puts `Key(h)` where the index was. When the entities of
`for e in ents key e.id do ent(e) end` change order, every `ent` scope is at
the same path as last frame with the same argument and replays; a segmented
host is handed no new segment. In a positional loop the same reorder makes
every moved entity's scope miss (its position now holds another argument)
and re-record, and its declarations change keys.

**Measuring it.** `cd core && cargo run --release --example
implicit_keys_frame` prints the script and host time per frame of
declarations keyed by a string id built per call, by an int id and by the
implicit key.

**Checked by** `core/tests/all/implicit_keys.rs`. Each script runs frame by frame
with memoization off, on with a flat buffer and on with the buffer segmented
(drained through a `SegmentCache`), and all three must declare the same
values under the same keys and issue the same commands with the same keys:
call sites, loop iterations, recursion, `while`, top level, callbacks of
`forEach`/`map` (one per element) and calls nested in them; a keyed loop whose entities
reorder (keys and segments follow the entity; positional keys stay with the
position; every `ent` replays); commands re-issued by replays and deferred by
re-executions; a probe that reads its key (never replayed); and reloads that
keep the call path (same keys) or add an earlier call of the same callee
(that one key moves). The bridge has
`implicit_keys_reach_keyed_emitters_and_callbacks` in `bridge_tests.cpp`
(keyed emitter payloads, a callback's `Call::key()`, a command's key across
a replay).

**Limits:**

- A keyed loop over `n` unchanged entities still visits all `n` and
  validates one memo record each.
- A callback of `filter`, `reduce` and the like has no key, for the reason
  `state` is an error there ([state-call-paths.md](state-call-paths.md)).
- A probe that reads its key gives its scope up.
- Two calls with one implicit key in one run are not detected by the VM (it
  takes a host that calls one Petal function twice per run); a host that
  reconciles by key sees the second as a duplicate.
- The key is 64 bits; a collision would make a host merge two declarations.
