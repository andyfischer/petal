---
name: petal-sessions
description: Work in a Petal session — a named overlay on the project — instead of the working tree. Use when asked to explore, try or prototype a change to a Petal project without touching the files on disk, when several agents work in one checkout, when PETAL_SESSION is set, or when testing state-based code by creating, forking, freezing and replaying runtime state.
---

# Working in a Petal session

A session is a named, copy-on-write overlay on a Petal project, stored in
`<root>/.petal/sessions.db`. Every `petal` command run in the session reads
the project through it (the session's edits first, the disk for the rest),
and commands that rewrite files write into it. Nothing reaches the working
tree until `petal session commit`, so several agents can explore in one
checkout at once, each in its own session, with no worktrees.

The guide that ships in the binary is `petal help sessions`
([standard-docs/sessions.md](../standard-docs/sessions.md)), so agents in
any project can read it. The reference is
`petal help session`; [Sessions](../standard-docs/sessions.md)
(`petal help sessions`) is the guide, and
[features/sessions.md](../features/sessions.md) explains how they work. This
skill is the procedure.

## 1. Start one and select it

```sh
petal session start speed-tune --purpose "try a faster ball"   # prints: export PETAL_SESSION=speed-tune
petal session start speed-tune-b --from speed-tune               # fork another session (edits, snapshot, state)
petal session start pinned --freeze                              # untouched files read from a snapshot, not the live disk
```

A command uses a session only when told: `--session <name>` on any command,
or `PETAL_SESSION=<name>` in its environment (the flag wins). There is no
"current session" file. Your Bash tool does not keep environment variables
between calls, so either prefix every command (`PETAL_SESSION=speed-tune
petal run main.ptl`) or pass `--session speed-tune`. Every command under a
session prints `session: <name> @ rev N, K files overlaid` on stderr; if you
do not see that line, you are working on the disk.

Without `--freeze` the session follows the disk for files it has not touched,
and records each file's disk hash when it first touches it.

## 2. Edit through the session

Use any of these; all of them write the overlay, never the disk:

- `petal session edit <path> --old <text> --new <text> [--replace-all]`:
  exact-match replace, the same rules as the Edit tool.
- `petal session write <path> --content <text>` (or `--from-file <f>`, or
  stdin), `petal session rm <path>`.
- `petal session cat <path>`, `petal session ls [<dir>]` to read.
- The MCP tools `SessionEdit`, `SessionWrite`, `SessionRead`.
- `petal fmt`, `lint --fix`, `migrate`, `refactor`, `suggest --apply`,
  `propose-edit --apply` under the session.
- Your own Read/Edit/Write tools, **if the redirect hook is installed** and
  Claude Code was started with `PETAL_SESSION` set (see below).

Never edit project files with `sed -i`, `>` redirects or other shell
writes while in a session: they go straight to the working tree. The hook
warns about the obvious ones but cannot stop them.

A session can hold any file under the project root, not only `.ptl`; Petal's
analyses just treat other files as opaque. `petal session log` lists the
edits, `petal session undo [<n>]` takes the last ones back.

## 3. Run, test and inspect in the session

```sh
petal --session speed-tune run main.ptl
petal --session speed-tune test .
petal --session speed-tune lint src/
petal --session speed-tune session status        # overlaid files: clean, stale, conflict
petal --session speed-tune session diff          # impact report: what the edits can change
petal session interfere speed-tune speed-tune-b  # can two sessions be combined? advice, not a gate
petal session merge a b --into ab                # combine sessions into a new session
```

A program's own file reads see the session too. If the disk moved under a
session (`stale` in status), `petal session rebase` three-way merges it.

## 4. State without code changes

Under a session, `petal run` loads the session's runtime state before the run
and saves it after (`--state <name>`, default `default`; `--no-state` runs
from the initial values). A session is useful for state alone:

```sh
petal session start repro
PETAL_SESSION=repro petal run game.ptl                  # play to an interesting state
PETAL_SESSION=repro petal session state fork default checkpoint --freeze
PETAL_SESSION=repro petal run --state checkpoint game.ptl   # frozen: every run replays from the same state
PETAL_SESSION=repro petal session state export default --to state.json
```

`state list|show|save|export|fork|freeze|unfreeze|rm` manage the named
states; a frozen state is loaded but never written back.

A UI app's state works the same way: `petal run --host ui-headless` loads and
saves it, and `garden --session repro --state checkpoint` opens its panels there
(Garden saves only on `POST /session/state`).

## 5. Commit, then run git yourself

```sh
petal --session speed-tune session commit --dry-run   # what would be written
petal --session speed-tune session commit             # gate: compile + lint the changed .ptl files
petal --session speed-tune session commit --test      # gate also runs petal test
```

Commit writes the session to disk, all or nothing; stale files are merged and
any conflict or gate failure writes nothing. **Petal never calls git.** The
commit prints the paths it wrote and removed (`written` / `removed` with
`--json`): stage exactly those (`git add <paths>`, never `git add -A`) and
commit them yourself, following the repo's commit rules.

Done without committing? `petal session abandon`. `petal session gc` frees
the stored contents of finished sessions after 14 days (`[sessions]
gc_blob_days` in `petal.toml`, or `--blob-days`).

## The redirect hook (Claude Code)

`petal session install-hook` (once per project, or `--user`) adds a
PreToolUse hook to `.claude/settings.json`. When Claude Code itself runs with
`PETAL_SESSION` set (`PETAL_SESSION=speed-tune claude`, or `"env":
{"PETAL_SESSION": "speed-tune"}` in `.claude/settings.local.json`), the hook
runs your Read, Edit, Write and MultiEdit of project files through the
session:

- The tool call comes back **denied**, and the deny reason is the result:
  "Edit redirected into Petal session `x`: edited f.ptl in the session". That
  is success. Do not retry, and do not look for the change on disk.
- A Read of a file the session changed comes back denied with the session's
  text, numbered like a Read. Use it as the Read result. A file the session
  has not changed reads normally.
- Claude Code checks an Edit's old text against the **disk** before the hook
  runs. So once the session has changed a file, an Edit whose `old_string`
  exists only in the session fails with "String to replace not found". Use
  `petal session edit <path> --old … --new …` for that text, or rewrite the
  whole file with Write.
- NotebookEdit is refused. Files outside the project, and under `.git/`,
  `.petal/` and `.claude/`, are not redirected.

An `export PETAL_SESSION=…` inside your Bash tool does not reach the hook;
the hook only sees Claude Code's own environment. If no session is set
there, your file tools write the disk: use `petal session edit|write`.
