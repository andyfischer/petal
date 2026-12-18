# Agent eval: learning Petal from the CLI

Can a coding agent that has never seen Petal learn it from the `petal`
command alone, and write working programs? This directory holds the tasks;
[`tools/agent-eval.ts`](../../tools/agent-eval.ts) runs them with `claude`
and `codex`, grades the results, and collects the agents' pain points. The
point is to find what to fix in the standard docs (`petal help <guide>`,
`petal doc`), the error messages and the CLI.

## What the agent gets

The prompt is [prompt.md](prompt.md) with one task's `task.md` in it. It
says that Petal is new, that `petal` is on the PATH, and nothing else about
where the docs are: finding them is part of what is measured. At the end the
agent writes `FEEDBACK.json`: how it learned, pain points (category,
severity, detail, suggestion), what worked, and which guesses from other
languages were wrong.

The sandbox:

- **Can:** run `petal` (a copy of `cli/target/release/petal` in `<out>/bin`)
  and the system tools, and read and write its own working directory.
- **Cannot:** read `$HOME` (so not this repo and not the other projects),
  the other runs' working directories, the logs, or the network. There are
  no web tools.
- `claude` runs as `claude -p --restricted --safe-mode` with a `--settings`
  file that turns on the sandbox (`denyRead`, `strictAllowlist`,
  `allowUnsandboxedCommands: false`) and denies `Read` on the same paths.
  It runs with no CLAUDE.md, skills, plugins or MCP servers.
- `codex` runs as `codex exec --ignore-user-config --ignore-rules
  --ephemeral` with an inline `permissions.eval` profile: `:minimal` read,
  the workspace writable, `<out>/bin` readable, and the other paths `deny`.
  Network is off and web search is disabled.

So `<out>` must be outside `$HOME`, for example `$TMPDIR/petal-agent-eval/<run>`.

## Tasks

Each `tasks/<NN-name>/` has:

| File | What it is |
|---|---|
| `task.md` | The task as the agent reads it |
| `files/` | Starting files copied into the working directory (optional) |
| `grade.json` | The checks |
| `hidden/` | What the checks compare against: `expected.txt`, hidden test files |
| `reference/` | A solution that passes every check |

The check types:

| Type | Passes when |
|---|---|
| `stdout` | `petal run <file>` prints `hidden/expected.txt` (trailing spaces ignored) |
| `stdout-json` | the same, compared as JSON |
| `stdout-runs` | the command the agent wrote in `command_file`, run `runs` times, prints `expected.txt` in all |
| `hidden-tests` | test files from `hidden/` that `import` the agent's module, copied beside it (or into `dir`), pass under `petal test` |
| `own-tests` | the agent's own `test` blocks pass, and there are at least `min` of them |
| `file-check` | the files in `exists` exist, and match `must_match` and not `must_not_match` |
| `ui-clicks` | a `ui` app run with `petal run --host ui-headless --json`, its buttons clicked where their labels are drawn, draws the expected text after each click |
| `ui-scenario` | a `ui` app fed a fixed input scenario draws the expected text on the given frames |

After changing a task, check that its reference still passes: make a run
directory whose `work/<task>__ref/` holds the reference, with a
`logs/<task>__ref.meta.json`, and run `grade` on it.

## Running

```sh
(cd cli && cargo build --release)
(cd core-sdk/petal-ui-headless && cargo build --release)    # for ui-clicks
OUT=$TMPDIR/petal-agent-eval/$(date +%Y%m%d-%H%M)
node tools/agent-eval.ts run --out $OUT --parallel 6 --timeout-min 30
node tools/agent-eval.ts grade $OUT
node tools/agent-eval.ts summary $OUT        # writes $OUT/results.json
```

`run` skips a task and agent pair that already has a `logs/<id>.meta.json`,
so an interrupted run resumes where it stopped. `--tasks 01,08` picks tasks.
`--agents claude` picks agents. `--claude-model`, `--codex-model` and
`--codex-effort` pick models. `--deadline <unix seconds>` starts no run after
that time.

`<out>/logs/<id>.jsonl` is the agent's event stream (`stream-json` for
claude, `--json` for codex). `results.json` has each run's checks, time,
tokens, the `petal` subcommands it ran (`petalUses`, and in particular
`learning`: its `help` and `doc` calls), and its `FEEDBACK.json`.
