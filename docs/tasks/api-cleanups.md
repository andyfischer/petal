# API cleanups the owner deferred

Status: 2026-12-04, each item checked against the source at that date. These
are cleanups to public or semi-public API that were looked at and put off:
most change something downstream embedders compile against, so each waits
for a release or for a coordinated change. Line numbers drift; search for
the names.

## `==` and NaN differ by container

`values_equal` (`core/src/value.rs`) treats a NaN inside a container
differently depending on the container:

- `Vec2` (line ~809) compares componentwise with no same-id shortcut, so a
  vec2 holding a NaN is not `==` to itself (the comment says this keeps the
  behaviour from when vec2 was inline).
- `Vec3` (line ~810) has the shortcut, `a == b || …`, so a vec3 holding a NaN
  is `==` to itself.
- `Dict` (line ~785) short-circuits on the same id.
- `List` and `Map` (lines ~761–783) do not: a list holding a NaN is not `==`
  to itself.

The property-test helper `contains_nan` (line ~992), which excuses NaN from
the reflexivity check, has no `Vec2`, `Vec3` or `F64Array` arm, so the test
does not generate the cases where the rules differ.

Wanted: one rule (either "a value is always `==` to itself, by id" or "NaN
anywhere makes `==` false"), applied to every container, plus a test that
pins it.

## `value_to_json` returns a `Result` that cannot fail

`value_to_json` (`core/src/value.rs` ~390) returns
`Result<serde_json::Value, Infallible>`; the `Result` is a compatibility
shim so callers that `.ok()` or `.map_err(..)` it needed no change.
`value_to_json_lossy` (~395) is the same function without the `Result`.

Proposed: `value_to_json` returns `serde_json::Value`, and `_lossy` is
deleted. This is source-breaking for embedders: about seven one-line
call-site edits are known downstream.

## Deprecated C ABI entries with no known caller

In `integrations/petal-c-bridge`:

- `pb_vm_set_config` (`include/petal_bridge.h` ~1335, `src/vm.rs` ~2539),
  the old name of `pb_vm_set_tunable`;
- `Vm::set_config` (`include/petal.hpp` ~1055), marked `[[deprecated]]`;
- `PB_FX_PENDING_EFFECTFUL` / `PB_FX_PENDING_ALLOW` (`petal_bridge.h` ~501,
  `petal.hpp` ~101, `src/natives.rs` ~41, and a test in `src/vm.rs` ~3096
  that checks they are accepted and ignored).

No known caller uses any of these; they can go at the next release.
`fx::ReadsResources` (`petal.hpp` ~117, also deprecated) still has a
downstream user, which must be migrated before it is removed.

## The draw natives exist twice

`core-stdlib/ui/native/src/subpixel.rs` (~1252–1603) registers 20 sub-pixel
twins of the geometry natives (`draw_rect`, `draw_line`, `draw_image`, …)
over the whole-pixel ones in `draw.rs` (~1591–2488). Each pair differs only
in how it reads geometry (whole pixels or floats).

Proposed: one set of natives parameterized by the geometry reader. Needs
the golden corpus to show the output unchanged, and a performance check:
the draw buffer would hold floats on hosts that have not opted in to
sub-pixel drawing.

## Deprecated `ui/widgets`

The 15 widget names that only `ui` exports (not shared with
`ui/interaction` or bloom) have no call site left in this repo outside
`core-stdlib/ui`. Deleting them removes `core-stdlib/ui/src/widgets.ptl`,
`core-stdlib/ui/native/tests/widgets.rs`, `core-stdlib/ui/docs/widgets.md`
and `core/src/compiler/moved_widgets.rs`. The vitest fixture
`test/vitest/fixtures/implicit-imports/late_app.ptl` then needs another
colliding `ui` name.

Release-gated: it breaks the `ui` package API. The real check is a
downstream build with no `[ui-widget-moved]` warning.

## Direct-manipulation naming

The examples and docs are being renamed to drop "v2". The Rust identifiers
and wire names that embedders and the editor consume are left for one
coordinated rename: `DragOutcomeV2` (`core-stdlib/ui/native/src/edit_mode.rs`),
the `propose-edit --v2` flag, Garden's `manip_v2` module
(`garden/garden-app/src/app/manip_v2.rs`) and the
`garden/examples/panels/dm-v2` example.

## `config` names left after the `config let` removal

Phase 6, "Bridge", of
[lifecycle-annotation-functions-refactor.md](lifecycle-annotation-functions-refactor.md):
the C bridge still emits `"config"` (a mirror of `"tunable"`) and `"range"`
keys (`src/source.rs` ~236, `src/vm.rs` ~2417), accepts the `config` /
`config_strict` selector aliases (`petal_bridge.h` ~1745–1751), and
`Env::set_config_value` (`core/src/env/reload.rs` ~588) keeps its name
(Phase 6 renames it `set_setting_value`).
