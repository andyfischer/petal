# MCP Servers

Two MCP servers give an agent Petal's tools. `.mcp.json` launches both from
the repo root:

| Server (`.mcp.json` name) | What runs | Tools |
|------|---------|---------|
| `petal-tools` | `petal mcp`, the server built into the CLI (`core/src/cli/mcp/`), started with `cargo run -q --manifest-path cli/Cargo.toml -- mcp --rebuild cli/Cargo.toml` | `TestSnippet`, `LintSnippet`, `ExplainTerm`, `ShowStage`, `TraceEmits`, `ProposeEdit`, and the session tools `SessionStart`, `SessionRead`, `SessionEdit`, `SessionWrite`, `SessionStatus`, `SessionCommit`, `SessionDiff`, `SessionInterfere` |
| `petal-garden-tools` | `tools/petal-mcp.ts` (Node, MCP SDK) | `DragExplain` |

`DragExplain` drives `garden-panel-run`, Garden's headless UI driver, and the
CLI must not depend on Garden (see
[project-organization.md](../skills/project-organization.md)), so it stays in
TypeScript.

Outside this repo, an installed `petal` serves the same tools with no build:
`{"command": "petal", "args": ["mcp"]}` in the client's server config (see
`petal help mcp`).

## Agent setup

Setting up a coding agent on a Petal project is two steps:

1. The MCP server: `{"command": "petal", "args": ["mcp"]}` in the client's
   server config (this repo's `.mcp.json` builds it from source instead).
2. For Claude Code, the session redirect hook: `petal session install-hook`
   in the project (or `--user` for every project). With `PETAL_SESSION` set
   in Claude Code's environment, it runs the agent's own Read, Edit and Write
   of project files through that session instead of the working tree. See
   [the redirect hook](../standard-docs/sessions.md#9-agents-the-redirect-hook-claude-code).

The `petal-sessions` skill ([docs/skills/petal-sessions.md](../skills/petal-sessions.md))
tells the agent how to work in a session.

## `petal mcp`

The protocol is MCP's stdio transport: one JSON-RPC 2.0 message per line,
stdout carrying nothing else (logs go to stderr). It answers `initialize`
(echoing the client's protocol version when it knows it, else its newest;
capabilities `{tools: {}}`; serverInfo `petal` and the crate version),
`ping`, `tools/list` and `tools/call`, ignores notifications, and answers any
other method with -32601 and a line that is not JSON with -32700. At end of
input it waits for the calls in flight and exits 0.

Each `tools/call` writes the snippet to `snippet.ptl` in a fresh temp
directory (removed afterwards), and runs the matching `petal` subcommand on it
as a child process of the same binary. The child gets 10 s and 1 MiB of
output per stream; past either it is killed, and the call returns what it had
with a line saying why. So a snippet that loops forever, panics or overflows
its stack fails its own call, and the server carries on. Calls run
concurrently, one thread each.

A program that fails (a compile error, a non-zero exit, a timeout) is a tool
result with `isError: true`, not a protocol error. Arguments that do not
match a tool's schema (an argument it does not list included), and an unknown tool name, are protocol errors (-32602),
as the MCP SDK reports them.

`--rebuild <Cargo.toml>` runs `cargo build --quiet` on that manifest before
every call, so after an edit to the Rust code the next call runs the new code
without restarting the server (a failed build is that call's `isError`
result, `Build failed:` and cargo's stderr). `.mcp.json` passes it; the
server's start-up is a `cargo run`, which builds first, so a cold checkout
takes a while to connect.

The tool table is `core/src/cli/mcp/tools.rs`, with the schemas served by
`tools/list` in `core/src/cli/mcp/tools.json`; the child-process runner is
`core/src/cli/mcp/child.rs`. Tests: the unit tests in those files (the
protocol loop against a fake runner, the `ProposeEdit` argv, schema checks,
timeouts and the output cap) and `cli/tests/mcp_cli.rs` (the built binary
end to end, including `ProposeEdit` answers and a killed endless loop).

| Tool | Purpose |
|------|---------|
| `TestSnippet({code, trace?})` | Run a snippet (`petal run`); returns stdout, stderr, exit code. Non-fatal type-checker warnings appear on stderr. `trace: true` adds a per-term execution trace (`--record-trace`). When the snippet has `test` blocks and runs cleanly, `petal test` runs them too, in a `tests` section; a failing one makes the result an error. |
| `LintSnippet({code})` | `petal lint --json --single-file` on a snippet: compile and check without running, then the lint rules. Returns `{ok, warnings: [...], findings: [...]}` (each warning `{message, severity, line, column, file}`, each finding `{rule, message, line, column, fixable}`) or a structured error. Cheaper than `TestSnippet` for validating syntax and type annotations. |
| `ExplainTerm({code, term})` | `petal explain --json --term`: run with tracing, then walk the dataflow graph backward from `term` to answer "why does X have value Y?". One JSON object; `output` is what the program printed. |
| `ShowStage({code, stage, json?, all?})` | Dump one compilation stage: `stage` is `"tokens"`, `"ast"`, `"ir"`, or `"bytecode"`. JSON by default; `json: false` returns the CLI's text form. For `ir` the default is the user-only view: builtin phantom terms, the std prelude, and imported-module internals are filtered out (ids preserved; in JSON `constants.values` becomes an id-keyed object; not loadable by `run --ir`). `all: true` returns the complete Program, which in JSON is the `run --ir` interchange format. |
| `TraceEmits({code, seed?})` | `petal run --report emits --json`: `{output, channels}`, what the program printed and, per output channel, every emitted value with the call that produced it, per-argument edit info, the emitting native's raw arguments (`native_args`) and the emit's `key`. The observation half of direct manipulation (see [direct-manipulation.md](../features/direct-manipulation.md)). Pass the `seed` you give `ProposeEdit` when the script draws random numbers. |
| `ProposeEdit({code, channel, emit, engine?, arg?, nativeArg?, value?, field?, to?, by?, goals?, allow?, deny?, configurable?, static?, knobStrict?, configStrict?, policy?, alternatives?, explain?, tol?, maxRuns?, seed?})` | `petal propose-edit --json`: propose source edits that put an emitted value at a goal. `policy: "best_effort"` answers with one verified edit or an error (`--best-effort`). The default engine, `"v2"`, re-runs the program speculatively and solves through function calls; `engine: "v1"` (legacy, only when passed; `--v1`) inverts the call's own arithmetic and accepts only `arg` + `to` goals on one emit (`configurable` / `static` are its filters; under v2 they mean `allow` / `deny`). `goals: [{channel?, emit?, arg? \| nativeArg? \| value?, field?, to? \| by?}, ...]` states several goals at once. The result is the CLI's `propose-edit --json` output, unchanged (see below). |
| `DragExplain({code? \| path?, drag?: {target, to, frames?, at?}, scenario?, frame?, size?, seed?})` | (`petal-garden-tools`.) Run a `ui/drag` app headlessly (`garden-panel-run --drag-trace-full`, petal-ui-run with Garden's panel stubs), perform the drag, and return what the drag engine holds at one frame (the last drag frame unless `frame` says): `sessions[]` with the `spec` as built, the target table `targets[]` (`{id, kind, at, zone, gap, active, drop}`), `choice`, `gap` and `branch`; plus `timeline` (`[frame, chosen]` per drag frame), `all_drops`, `final_state` and `error`. `target` is the dragged element's place key; `to` is `[x, y]` or another key. For tuning a drag: why it snaps where it does, ambiguous targets (same `at`), an over-large candidate set. Its engine is `tools/petal-mcp-drag.ts` (tested by `test/vitest/petal-mcp-drag.test.ts`); it builds `garden/garden-panel-run` on first use. A *running* app is not reached: drive it with a scenario instead. |

`ProposeEdit`'s v2 result is the object documented under
[cli-json.md](../internals/cli-json.md#solve---json-and-propose-edit---json):
`alternatives[]` (ranked; each with `verified`, `description`, `changes`
(per literal: `old_text`, `new_text`, `binding`, `function`, `line`), `edits`
(file, span, `new_text`), `achieved`, `misses`, `max_error`, `collateral`
and `score`), `candidates[]` (every literal considered: why it was excluded,
its measured sensitivity `column`, its cost `weight`), `diagnostics` and,
with `explain`, the pipeline log. The v1 result (`engine: "v1"`) has the
shape `{goals, proposals, ...}`; a client that reads `proposals` must
pass `engine: "v1"`.

An agent's loop for a change request ("move the third circle right by 25"):
`TraceEmits` to find the channel and emit, `ProposeEdit` with
the goal and `explain: true`; if the top alternative moves the wrong thing,
ask again with `allow` naming the literals to move (`"gap"`, `"fn:place"`,
`"line:12"`, `"config"`) or `deny`; then apply a verified alternative's
`edits`.

`ShowStage` returns exactly what the CLI's dumps emit (`show tokens` /
`show ast` / `show ir` / `show bytecode`, with `--json` unless `json: false`).
Span encoding, id
conventions, and the omit-defaults rule are documented in
[cli-json.md's shared conventions](../internals/cli-json.md#shared-conventions).

```
TestSnippet({ code: 'print("hello")' })
```

### Sessions

Every tool above takes an optional `session`: the child runs with
`--session <name>`, so it reads the project through that session's overlay
(see [Sessions](../standard-docs/sessions.md)),
and its `--json` output carries a `"session"` object. Without the argument
a child inherits the server's own `PETAL_SESSION`, if any. Snippets are
still written to a temp directory outside the project, so the session is
what the snippet's project imports see.

The session tools have no snippet; each runs one `petal session`
subcommand in the server's working directory, and a failure (a missing
session, an edit whose `old` text is absent or not unique, a conflict or a
failed gate at commit) is an `isError` result with the CLI's message.

| Tool | Runs |
|------|------|
| `SessionStart({name, from?, freeze?, purpose?})` | `session start --owner mcp --json`: the session as JSON |
| `SessionRead({session, path, list?})` | `session cat <path>`, or with `list: true` `session ls <path> --json` |
| `SessionEdit({session, path, old, new, replaceAll?, reason?})` | `session edit`: exact-match replace in the session |
| `SessionWrite({session, path, content, reason?})` | `session write --content` |
| `SessionStatus({session})` | `session status --json` |
| `SessionCommit({session, dryRun?, only?, test?})` | `session commit --json`: `written` and `removed` are the paths to stage; Petal never runs git |
| `SessionDiff({session, level?, against?, dynamic?, state?})` | `session diff --json`: the impact report (`docs/schemas/session-impact.schema.json`), also stored with the session |
| `SessionInterfere({a, b, level?})` | `session interfere <a> <b> --json`: verdict, evidence and advice; advice, not a gate |

## `tools/petal-mcp.ts`

The `DragExplain` server imports the MCP SDK and zod from
`tools/node_modules`, so run `npm install` in `tools/` once; without it the
server exits at start-up and the client reports the connection closed.

## `petal-diagram`

`petal-diagram` (`examples/custom-apps/diagram-canvas/petal-diagram-mcp.ts`) is a frame-by-frame
debugger for a running diagram canvas. It connects over WebSocket
(`ws://localhost:4012/debug`, override with `PETAL_DEBUG_URL`). Every
response has the shape `{ok, paused, frame, ...extras}`.

| Tool | Extras | Use |
|------|--------|-----|
| `DiagramPause` / `DiagramResume` | — | Freeze or resume the frame loop. |
| `DiagramStep(n)` | `draw_commands[]` | Advance N frames at fixed `dt = 1/60`. |
| `DiagramState` | `state{}` | Dump every runtime `state` variable as JSON. See [debug-protocol.md](../internals/debug-protocol.md) for how in-function state is keyed. |
| `DiagramSetState(name, value)` | updated `state{}` | Set a **top-level** state var. |
| `DiagramCaptureDrawCommands` | `draw_commands[]` | Speculative run with no side effects. |
| `DiagramScreenshot` | `screenshot` (PNG data URL), `file` | PNG saved under `./temp/`. |
| `DiagramInput({keys_down, mouse})` | — | Inject keyboard and mouse state. |

Agents can validate visuals structurally, by asserting on the exact draw
commands, without pixel diffs. The command shape is in
[debug-protocol.md](../internals/debug-protocol.md#drawcommand).

It is not in `.mcp.json`; add it when you work on the canvas.
