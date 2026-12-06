# Proposal: handle classes through the C bridge

Status: implemented, 2026-12-06 (bridge, its tests and the docs listed below)

## Summary

A C or C++ host cannot give a script a handle today. Core has handles
(`core/src/handle.rs`: `HandleVal { class, slot, serial }`, `HandleClass`;
`Env::register_handle_class` and `Env::make_handle` in
`core/src/env/natives.rs`; the builtin `is_valid` in
`core/src/builtins/handle.rs`), and the bridge decodes a handle that reaches it
(`PB_HANDLE`: slot in `integer`, serial in `count`, class index in `number`,
class name in `str`). But there is no `pb_*` call to register a class and
`pb_builder` cannot build one (`docs/game-engine-features/handles.md`, "C
bridge"). The documented workarounds are integer ids (no staleness check) or a
Rust crate on top of the bridge.

Add three calls and their C++ wrappers, exposing what core has:

```c
/* Is (slot, serial) still a live object of this class? Called by `is_valid`
 * and before a method call. Must not call back into the VM. */
typedef bool (*pb_handle_valid_fn)(uint32_t slot, uint32_t serial, void* userdata);
/* A short description for error messages (`"rock #12"`). Write at most
 * `cap` bytes including the NUL into `out`. NULL: "<class> slot#serial". */
typedef void (*pb_handle_describe_fn)(uint32_t slot, uint32_t serial, char* out, size_t cap,
                                      void* userdata);

/* Register a handle class. `*out_class` is its index, the `number` of a
 * PB_HANDLE value of this class. Classes are per VM and permanent; names are
 * unique (PB_ERR_ARG on a repeat). Survives load and reload. */
pb_status pb_vm_register_handle_class(pb_vm* vm, const char* name, pb_handle_valid_fn is_valid,
                                      pb_handle_describe_fn describe, void* userdata,
                                      pb_free_fn free_userdata, uint32_t* out_class);

/* A handle value, for a binding (pb_vm_set_value), a native's result
 * (pb_call_result) or inside a list/map. A class index the VM does not have
 * becomes nil when the value is bound or returned, as an unknown symbol does. */
void pb_builder_handle(pb_builder* b, uint32_t class_index, uint32_t slot, uint32_t serial);
```

(As implemented: a class index the VM does not have makes a handle that is
never valid, rather than nil; core's `is_valid` already answers false for an
unregistered class, so the builder needs no VM.)

C++ (`petal.hpp`):

```cpp
uint32_t Vm::handle_class(const std::string& name,
                          std::function<bool(uint32_t slot, uint32_t serial)> is_valid,
                          std::function<std::string(uint32_t, uint32_t)> describe = {});
void Builder::handle(uint32_t class_index, uint32_t slot, uint32_t serial);
// Value already has kind() == PB_HANDLE; add slot(), serial(), handle_class().
```

## Motivation

Legends (an MMO on this bridge) gives scripts engine-owned objects: a mob,
a placed light, a physics body. The engine destroys them between runs. Its
milestone M3, task T6: "a script holds a handle, the engine destroys the
object, and `is_valid` reports false without error". With integer ids a
script cannot tell a dead object from a reused slot.

```cpp
// A slot map with generations, owned by the engine.
uint32_t mobs = vm.handle_class("Mob", [&](uint32_t s, uint32_t g) { return table.live(s, g); });
petal::Builder b;
b.handle(mobs, slot, gen);
vm.set_value("target", b);           // the script reads `binding(:target)`
// ... the engine kills the mob:
table.erase(slot);                   // generation bumps
vm.note_host_data_changed();         // a gated host must say so (handles.md, frame gate)
vm.run();                            // `is_valid(target)` is false; no error
```

## Design notes

- **Methods are left out.** Core's `HandleClass::call_method` is "a later
  chunk" there too; the C class registers a method callback that fails with
  "<class> has no methods". Natives that take a handle as an argument cover
  what Legends needs (`mob_pos(h)`), and keep their effect rows, so they can
  be memoized; a handle method never is (handles.md, "In memoized scopes").
- **Callbacks must not re-enter the VM.** They run inside a builtin. The
  header says so; the bridge does not police it (as for `pb_free_fn`).
- **Panics and unwinding.** The C callbacks are `extern "C"`; the Rust
  closure that wraps them calls them directly. A C++ wrapper catches
  exceptions in the `std::function` and reports invalid (for `is_valid`) or
  the class's default text (for `describe`).
- **Builder is heap independent.** `HostValue::Handle(class, slot, serial)`;
  `to_value` mints `Value::Handle` when the class index is below
  `handle_classes().len()`, else nil, matching how an unknown symbol becomes
  nil there. Handles are plain data (no heap), so a handle in a binding is
  compared by its triple like any other binding value.
- **Gate and memo need nothing new.** `is_valid` already records a host-data
  read; `pb_vm_note_host_data_changed` exists. Finer liveness (a revision per
  class, so killing one mob does not rerun every host-data reader) is a
  separate, later proposal, after Legends measures whether it matters.
- **Spec safety.** Not exposed yet (`mark_handle_class_spec_safe`); no host
  needs it.
- **Save state.** Unchanged: handles are not serializable and are dropped
  from saved state (handles.md, "Limits").

## Tests

- Rust (`src/vm/tests.rs`): register a class; a builder handle bound and read
  back by the script (`type_of`, equality with itself); `is_valid` true, then
  false after the host invalidates, without an error; an unknown class index
  becomes nil; a duplicate name is refused; userdata freed with the VM; a
  handle returned from a native; the decoded `PB_HANDLE` carries the class
  index and name.
- C++ (`tests/bridge_tests.cpp`): the Motivation's loop through `petal.hpp`,
  gated: the run after `note_host_data_changed` is needed (reason HOST_DATA)
  and sees the object gone; without the note, the gate skips (as documented).

## Docs to update

`handles.md` ("C bridge" section and "Limits"), `embedding-c.md` (a section on
handles), the bridge header, `CHANGELOG.md`, `docs/tasks/todo.md` if it lists
this.
