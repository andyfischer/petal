# `petal-ui-run` — the headless UI driver

`petal run` alone cannot run a UI app: it refuses a script that imports
`ui`, because the input/draw contract is the host's job. `petal-ui-run` is
that host, with no renderer attached.

The `petal` binary links it too: `petal run --host ui-headless app.ptl`
takes every flag below and prints the text each frame draws (with
`--json`, these same JSONL records), and `petal test --host ui-headless`
runs a ui file's test blocks with the petal-ui natives registered. That is
`cli/src/ui_host.rs`, over `run_cli::run_with_sink`; see `petal help run`. It drives `petal_ui_headless::harness::Headless` for N
frames, feeds it a scripted input scenario, and writes one JSON line per frame.

It comes in two builds of one CLI (`petal_ui_headless::run_cli`):

- `petal-ui-run` (crate `core-sdk/petal-ui-headless`) registers petal-ui's
  natives and nothing else. A script that does `import garden` does not load
  under it.
- `garden-panel-run` (crate `garden/garden-panel-run`) adds Garden's panel
  stubs (below) and `--query-fixtures`. The stubs are inert for a script that
  never calls them, so it runs everything `petal-ui-run` does, and it is what
  the tools use (`tools/verify.ts`, the MCP `DragExplain` tool,
  `tools/oracle-external.ts`): much of `examples/` imports `garden`.

`petal-ui-propose-edit` and `garden-panel-propose-edit` are the same pair for
`propose-edit`.

It exists so a UI app's behavior is comparable across a refactor: everything
that would otherwise differ run-to-run has a knob, and the driver pins all of
them (see [refactor-verification.md](refactor-verification.md)).

```
petal-ui-run <app.ptl> [--size WxH] [--frames N] [--seed N]
             [--scenario s.json|monkey:<seed>] [--host-data fixtures.json]
             [--out trace.jsonl]
             [--error-format full|bare] [-I <dir>]
             [--policy <name>] [--no-gate] [--gate-stats] [--no-memo] [--memo-stats] [--targets]
             [--effect-audit] [--static-audit] [--static-only]
             [--drag-trace] [--drag-trace-full] [--ui-debug <name>]
```

`garden-panel-run` takes the same flags plus `[--query-fixtures q.json]`.

Build `petal-ui-run` with `cd core-sdk/petal-ui-headless && cargo build`
(it lands at `core-sdk/petal-ui-headless/target/debug/petal-ui-run`), and
`garden-panel-run` with `cd garden && cargo build -p garden-panel-run`
(`garden/target/debug/garden-panel-run`).

| Flag | Default | Meaning |
|---|---|---|
| `--size WxH` | `800x600` (or the scenario's `size`) | Drawable size bound as `screen_width()`/`screen_height()`. |
| `--frames N` | `60` (or the scenario's `frames`) | How many frames to run. |
| `--seed N` | unseeded (wall clock) | `Env::set_seed` before the first frame — pins `random`, `random_int`, `choose`, and Perlin noise. |
| `--scenario` | none | A scenario file (below) or `monkey:<seed>`. |
| `--host-data` | none | Fixture answers for the `host_data(kind, arg)` native. |
| `--query-fixtures` | none | Ready answers for the stubbed `query(kind, arg)` native: a JSON array in the `--host-data` shape. A `(kind, arg)` with no entry stays loading. |
| `--out` | stdout | Where the JSONL trace goes. `-` also means stdout. Safe even for a printing app: `print` does not echo. |
| `--error-format` | `full` | `bare` strips positions and echoed source lines from runtime errors. |
| `-I <dir>` (or `--include <dir>`) | none | A directory to search for packages, repeatable — the CLI's `-I`. For an app that imports a package which is neither bundled nor a dependency in its project's `petal.toml`. |
| `--policy <name>` | `fast` (or `PETAL_POLICY`) | The [run policy](../internals/run-policies.md): `fast`, `baseline` (the reference trace), `explain` or `replay`, optionally with modifiers such as `fast-memo`. Every policy must produce the same trace, so a differential is the same command with two names. |
| `--no-gate` | gated | Run the script on every frame. By default frames run under the [frame gate](../internals/frame-gate.md), as in every real host: a frame whose inputs are what the last run read is skipped, and its record carries the retained `commands` and `state` with empty `prints`. |
| `--gate-stats` | off | Report frames run vs skipped, and a histogram of run reasons, on stderr. |
| `--no-memo` | memoized | Run every user-function call. Like `--no-gate`, it switches one layer off in whichever policy is in effect. By default calls whose inputs are unchanged are replayed from their record ([memo-scopes.md](../internals/memo-scopes.md)); the trace is identical either way, which `test/ui-corpus/tests/memo.rs` checks. |
| `--memo-stats` | off | Report the memo's counters (hits, misses, records, inlined, effectful, re-executions, cutoffs, cold sites, evictions) on stderr. |
| `--targets` | off | Add a `targets` list to every record: the rects the script registered on that frame, with their ids (see "Clicking a widget by name"). |
| `--inputs` | off | Add to every record the scenario events the frame got as written (`input`), who has the keyboard at its end (`focus`, `""` for nobody) and whether the script ran or the frame gate skipped the frame (`ran`). `petal run --host ui-headless` always passes it. |
| `--effect-audit` | off | Bracket every native call with activity snapshots and report, on stderr, each native whose observed behavior differs from its declared effect row (`petal::effect_audit`). Exit 3 if a declared native did more than it declared. |
| `--static-audit` | off | Watch the dynamic inputs (bindings, host data, output, effects, the random stream, `state`, any native not registered constant) on every frame while each top-level term `petal show static` calls static is evaluated, and report each one touched on stderr with the declaration, the input and the call (`petal::static_audit`). |
| `--drag-trace` | off | Add a `drag` record to every frame: each `ui/drag` drag in flight, explained, and the drops announced that frame (see "Tracing a drag"); a line per drag frame on stderr. `null` on a frame with neither. |
| `--drag-trace-full` | off | The same, with the spec as built, the base model and each target's drop state. Larger; what the `DragExplain` MCP tool reads. |
| `--ui-debug <name>` | none | Switch on the host debug overlay `name`, as a host's debug key would (`ui_debug(name)` answers true). `drag` draws `ui/drag`'s `drag_debug` into the trace. Repeatable. |
| `--static-only` | off | Evaluate only the static top-level statements, under the same audit. The frames draw nothing; a frame that raises is a failed build. |

A relative import (`import ./level`) resolves against the importing file, so
an app that imports a sibling module runs from any working directory. A
package is found as it is by the `petal` CLI: `ui`, `bloom`, `text_layout`
and the builtin packages are bundled, a dependency comes from the nearest
`petal.toml` above the app, and `-I` adds a directory of packages ad hoc. The
driver provides the `ui` interface, so packages that require it load:

```
petal-ui-run examples/ui/bloom-gallery/app.ptl --frames 120
```

Exit codes: **0** clean, **1** a runtime error in some frame (its record is
written first, with `error` set, and the run stops there), **2** a compile or
usage error (message on stderr, no trace), **3** a clean run in which
`--effect-audit` found a declared native doing more than it declared, **4** a
clean run in which `--static-audit` or `--static-only` found a static term
touching a dynamic input.

## The JSONL record

One object per line, one line per frame, frames numbered from 0:

```json
{"frame": 12,
 "commands": [{"op": "rect", "x": 10, "y": 10, "w": 100, "h": 40, "r": 255, "g": 255, "b": 255}],
 "state": {"score": 3, "dir": "left"},
 "prints": ["spawned at 4,7"],
 "result": null,
 "error": null}
```

- `commands` — the frame's `DrawCommand`s, serialized as the draw protocol
  spells them (`op`-tagged, defaults omitted).
- `state` — every `state` variable, keyed by module-qualified name
  (`Headless::state()`). A slot reached through a call path is keyed by that
  path instead, name last (`counter#1/count`, `[3]/row/hovered`,
  `k1234…/leaf`); top-level names are unchanged. Those key strings are derived
  from names and structure, never from spans, so they are stable run to run and
  across platforms — but an edit that adds, removes or *moves* a call around a
  `state` changes which slots exist and what they are called, so the app's
  `test/ui-golden` hash rotates. That rotation is a real behavior change to
  eyeball, not formatting noise; see
  [refactor-verification.md](refactor-verification.md).
- `prints` — what *this frame* printed, drained per frame.
- `result` — the value the script's top level returned.
- `error` — `null`, or the runtime error message on the frame that failed.
- `cursor` — the pointer's shape, `"pointer"` for one, on a frame that asked
  for one with `set_cursor` (or repeats one that did). Left out when it is the
  default one and on a failed frame.

Object keys are emitted in sorted order, which is what makes two traces
byte-comparable with `cmp`.

`print` output appears *only* here. The driver leaves `Env` echo off (the
default for an embedder; only the `petal` CLI turns it on), so a script's
prints do not also go to the process's stdout — a trace written to stdout is nothing but JSONL, even for a chatty app.

## Scenario files

A scenario is a declarative list of input events keyed by frame — no scripting
language, so a human can read one, hand-edit it, and check it in beside the app
it drives. `--size`/`--frames` on the command line override the file's.

```json
{ "size": [1280, 850], "frames": 120,
  "events": [
    {"at": 5,  "mouse_move": [640, 400]},
    {"at": 6,  "mouse_down": 0}, {"at": 7, "mouse_up": 0},
    {"at": 9,  "click": [100, 200]},
    {"at": 12, "click_target": "Save"},
    {"at": 20, "key": "left"},
    {"at": 25, "key_down": "a"}, {"at": 30, "key_up": "a"},
    {"at": 40, "text": "hello"},
    {"at": 50, "scroll": [0, -3]},
    {"at": 60, "modifiers": {"shift": true}} ] }
```

`at: N` delivers the event to frame N — it is fed to the harness before that
frame runs, so frame N sees its edge. Key names must be canonical
(`petal_ui::input::KEY_NAMES`: `"left"`, not `"ArrowLeft"`); a non-canonical
name is a usage error rather than an event that silently drives nothing. Mouse
buttons are `0`/`1`/`2` or `"left"`/`"right"`/`"middle"`.

Two spellings are shorthand and expand at parse time, matching what
`Headless::click` / `Headless::key` do:

- `click: [x, y]` → `mouse_move` + `mouse_down` at N, `mouse_up` at N+1.
- `key: "name"` → `key_down` + `key_up`, both at N.

`key_down` / `key_up` of `"shift"`, `"ctrl"`, `"alt"` or `"cmd"` also sets or
clears that modifier, so Cmd+Z is `{"at": 5, "key_down": "cmd"}`,
`{"at": 5, "key": "z"}`, `{"at": 5, "key_up": "cmd"}`. `modifiers` sets all
four at once; one it leaves out is up.

### Clicking a widget by name

`click_target: "id"` clicks the middle of the rect the script registered
under `id`: a `button` or `checkbox` by its label, anything passed to
`interact(r, id)` or `ui_target(id, r)`, a widget given `{id: ...}` in its
style (see [the `ui` reference](../../core-stdlib/ui/docs/reference.md#named-targets)). It is the
same press at N and release at N+1 as `click`, but the position is looked up
when frame N is about to run, in what frame N-1 registered. So a scenario
survives a layout change, and a widget has to have been on screen for a frame
before it can be clicked.

Naming a target that is not there fails the run on that frame: the record
carries `error: "scenario: no ui target named ..."` and the exit code is 1.

`--targets` prints what can be named, frame by frame:

```
petal-ui-run app.ptl --frames 2 --targets | tail -1 | jq -c '.targets[]'
{"id":"Save","x":16,"y":16,"w":80,"h":24,"layer":0,"blocks":true}
```

### Dragging by name

`drag: {target, to, frames}` is a held drag between named things: a press on
the middle of `target` at N, `frames` even steps of pointer movement to `to`
on N+1 … N+frames with the button held, and the release on N+frames+1
(`frames` defaults to 10).

```json
{"at": 3, "drag": {"target": "card:7", "to": "col:done", "frames": 8}}
{"at": 30, "drag": {"target": "A", "to": [160, 240]}}
```

A name is looked up as a target id (as `click_target` does), then as
`drag:<name>` — the id `ui/drag`'s `draggable(key, …)` registers, so a
draggable is named by its place key — then as a key `ui/drag` has placed
(where it was last drawn, read from the engine's state). `to` is a name or
`[x, y]`. Both ends are looked up once, on frame N, so the path does not
chase a target the drag's own preview moves. A name that resolves to
nothing fails the run at frame N like an unknown `click_target`.

### Tracing a drag

`--drag-trace` reads the `ui/drag` engine out of each frame's state (its
session state holds the resolved spec and target table as plain values; no
hook in the app) and adds:

```json
"drag": {"sessions": [{"key": "A", "choice": 3, "gap": 12.0,
           "branch": ["floating", "closest", "fixed #3"],
           "pointer": [160, 186], "element": {"x": 160.0, "y": 186.0},
           "home": {...}, "grab": {...},
           "targets": [{"id": 1, "kind": "fixed", "at": {"x": 40, "y": 60, "w": 240, "h": 44},
                        "zone": null, "gap": 104.0, "active": false}, ...]}],
         "drops": [{"key": "A", "model": [...], "drop": [...]}]}
```

`targets` is the target table: where the dragged element lands in each
target's state, and its distance from the element at the pointer. `branch`
is the spec's kinds down to the chosen target. A spec with `between` or
`vary` lists them under `per_frame`, since their targets are computed each
frame rather than tabled. stderr gets one line per drag frame:

```
petal-ui-run: frame 7: drag "A": #3 of 5 (floating > closest > fixed #3), gap 0.0
petal-ui-run: frame 10: drop "A" -> ["B","C","D","A","E"]
```

The reader is `petal_ui_headless::drag_trace`; a host can call it on its own
state dump. Draining the drops is the host contract's
(`petal_ui::drag::take_drops`), so Garden does it with no headless tooling.

### Monkey scenarios

`--scenario monkey:<seed>` generates one instead: pseudo-random clicks inside
the window, keys from the canonical list, and short typed text, spread over the
frame count. It is a plain xorshift over integers, so the same seed gives the
same events on every platform, and a failing run is replayable from
`(app, --seed, monkey seed)` alone.

The generator is `Scenario::monkey(seed, frames, size)` in
`core-sdk/petal-ui-headless/src/scenario.rs`; `Scenario::to_json` writes a generated scenario back
out in the format above, for a repro bundle.

## Determinism

```sh
petal-ui-run examples/games/snake/app.ptl --seed 3 --scenario monkey:7 \
  --frames 120 --size 1280x850 --out /tmp/a.jsonl
```

Run twice, `cmp /tmp/a.jsonl /tmp/b.jsonl` — identical. What is pinned: the
per-frame `dt` and clock (the harness's fixed 1/60 s), input (the scenario),
the RNG (`--seed`), and `host_data` (`--host-data`, which answers nil for any
question a fixture does not cover). `--error-format bare` removes the last
position-dependent text from the trace, so a re-indenting refactor cannot
change an error message.

### The clock

The harness clock is deterministic but not frozen. It starts at `t0 = 0.0`
and advances by the fixed `dt` after every frame, so frame *N* is published to
`time()` as `N / 60` seconds and the clock is exactly what a script summing
`dt()` would hold — a pure function of the frame count, never the system
clock. Two runs of the same script therefore still compare byte-for-byte,
while animation written against the clock (the `ui` prelude's `spinner` and
`elapsed`, a blinking caret spelled `int(time() * 2) % 2`) actually *runs* in
a trace instead of holding one value for 60 frames.

A frame that failed still advances the clock, so a run's timeline depends only
on how many frames were attempted. Embedders driving `Headless` directly can
still assign `ui.time` to jump the clock (a tooltip delay, a long fade); the
assignment is what the next frame publishes, and the automatic advance resumes
from there.

## host_data fixtures

A JSON array of answers; a `(kind, arg)` with no entry answers nil.

```json
[ {"kind": "commit", "arg": "abc", "value": {"title": "first", "n": 42}},
  {"kind": "branches", "arg": "", "value": ["main", "dev"]} ]
```

JSON numbers keep their int/float distinction (`42` is an `Int`, `0.42` a
`Float`) — a truncated fraction is unrecoverable downstream.

## Garden panel natives are stubbed (`garden-panel-run`)

A Garden panel drawer calls host natives beyond the petal-ui contract —
`palette()`, `query`/`invalidate`, `emit`/`mutate`/`claim_key`, the
`navigate` family, `panel_store_get/set`, and the `text_view`/`edit_view`
regions. `garden-panel-run` registers inert, deterministic stand-ins for all of
them (`garden_script::headless::register_panel_stubs`, which any `Headless`
can take as its setup hook: `Headless::from_file_with_setup`), so the drawers under `garden/examples/panels/` and
`garden/gpp-apps/*/src/` run headlessly. It registers the `garden` interface
package with them, so a drawer's `import garden` resolves and links:

| Native | Stubbed answer |
|---|---|
| `palette()` | Garden's fallback palette — the same colors a themeless Garden resolves |
| `panel_theme()` | `{}` |
| `query(kind, arg)` | a loading pending answer, forever — a headless run exercises the drawer's loading/spinner path. `--query-fixtures` supplies ready answers instead |
| `invalidate`, `emit`, `claim_key`, `navigate`/`navigate_replace`/`navigate_back`/`navigate_forward`, `panel_store_set` | arguments validated, then dropped |
| `mutate(name, arg)` | a unique handle (1, 2, …); `mutate_result(handle)` answers nil |
| `nav_arg()`, `panel_store_get(key)` | nil |
| `text_view`, `edit_view`, `edit_view_projection`, `text_view_line_styles`, `text_view_scroll_to`, `text_view_wrap` | the same `Host` draw commands Garden's natives emit, so the regions appear in the trace |
| `edit_view_text(id)`, `edit_view_edits(id)` | `""` / `[]` |

Every stub's answer is a pure function of the script's own calls, so traces
stay byte-identical run to run, and an app that never touches these natives is
unaffected. A drawer whose whole UI hides behind a ready `query` shows its
loading state here — deterministic and intended; give it its model with
`--query-fixtures`, or drive real data through the garden integration tests.

## What runs under it

Every UI app under `examples/dashboards`, `examples/explorables`,
`examples/games`, and `examples/productivity` runs clean under `garden-panel-run`, as do
`examples/custom-apps/diagram-canvas/examples/*` and, through the
panel-native stubs above, the drawers under `garden/examples/panels/` and
`garden/gpp-apps/*/src/`.

What does not, and why. Each fails as a *runtime* error on the frame that
first reaches a name nothing declares (`Unknown function: <name>`), so
the frame record carries the name; the driver writes that record and exits 1.
A script that *imports* an interface whose natives the driver lacks
(`import garden_config`, `import sdl`) is refused earlier, at load, with the
link error naming them.

| Corpus | Missing |
|---|---|
| `examples/custom-apps/petal-fps/examples/*` | `sky_gradient` and the rest of the petal-fps renderer's natives |
| `examples/custom-apps/petal-fantasy-nes/carts/*` | `set_backdrop` and the cart palette bindings the fantasy-NES host installs |
| `examples/custom-apps/side-scroller/editor.ptl` | `load_text_file` (a host filesystem native) |

Those need their own embedder, not this one.
