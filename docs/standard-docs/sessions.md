# Sessions: explore a Petal project without touching its files

A **session** is a named, copy-on-write layer over a Petal project. Every
`petal` command run in a session reads the project through it: the session's
own edits first, the files on disk for everything else. Commands that rewrite
files write into the session. Nothing reaches the working tree until you run
`petal session commit`.

Use a session when you:

- want to try a change and look at its effect before deciding to keep it;
- share the checkout with other agents or people, each working on something
  different (each takes their own session; no git worktrees needed);
- want to know what a change can affect before merging it with someone
  else's work;
- are testing code that depends on runtime `state`: a session stores state
  you can fork, freeze and replay, even with no code changes at all.

Sessions live in `<project>/.petal/sessions.db` (SQLite; keep `.petal/` out of
git). The project root is the nearest directory above you that already has
`.petal/sessions.db`, else the nearest `petal.toml`, else the current
directory.

## Quick start

```sh
petal session start speed-tune --purpose "try a faster ball"
export PETAL_SESSION=speed-tune     # or pass --session speed-tune to each command

petal session edit main.ptl --old "speed = 4" --new "speed = 6"
petal run main.ptl                  # runs the edited program; main.ptl on disk is unchanged
petal session diff                  # what the edit can change
petal session commit                # write it to disk (Petal never runs git)
git add main.ptl && git commit -m "..."   # you run git yourself
```

## 1. Choose the session for every command

A command uses a session only when you say so: `--session <name>` (on any
command, anywhere on the line) or `PETAL_SESSION=<name>` in its environment.
The flag wins. There is no "current session" stored anywhere, on purpose:
other agents in the same directory must not change which session you see.

If your shell does not keep environment variables between commands (agent
tool calls usually do not), prefix each command:

```sh
PETAL_SESSION=speed-tune petal run main.ptl
petal --session speed-tune test .
```

**Check the banner.** Every command run in a session prints
`session: <name> @ rev N, K files overlaid` on stderr, and `--json` output
gains a `"session"` object. No banner means you are working on the disk.

## 2. Start, fork, freeze

```sh
petal session start <name> [--purpose "<why>"] [--owner <who>]
petal session start <name> --from <other>   # fork: copies the other's edits, snapshot and state
petal session start <name> --freeze         # pin the whole project as it is now
petal session list                          # every session: status, files, rev, stale files
```

Without `--freeze`, a session follows the disk for every file it has not
touched, so it sees other people's committed work. The first time it touches
a file it records what was on disk, which is what makes commit and rebase a
three-way merge.

With `--freeze`, untouched files read from a snapshot taken at start (`.git`,
`.petal`, `target`, `node_modules` and git-ignored files are not in it). Use it for long experiments or reproducible
comparisons.

## 3. Edit through the session

All of these write the session, never the disk:

```sh
petal session edit <path> --old "<exact text>" --new "<text>" [--replace-all]
petal session write <path> --content "<text>"   # or --from-file <f>, or stdin
petal session rm <path>
petal session cat <path>                        # read the session's version
petal session ls [<dir>]
petal session log                               # the edits, with tool and reason
petal session undo [<n>]                        # take back the last n edits
```

Set `PETAL_AUTHOR=<who>` to record who made each edit; `session log` shows it.

`session edit` follows the same rules as an agent's exact-replace edit tool:
`--old` must occur exactly once unless `--replace-all`. Add
`--reason "<why>"` to write, edit or rm to keep the log readable.

The rewriting commands write into the session too: `petal fmt`,
`lint --fix`, `migrate`, `refactor`, `suggest --apply`,
`propose-edit --apply`.

A session can hold any file under the project root, not only `.ptl` files.
Petal's analyses treat other files as opaque.

**Do not write project files any other way while in a session.** Your editor,
`sed -i`, `>` redirects and an agent's own file-writing tools go straight to
the disk (unless the redirect hook is installed; see
[the redirect hook](#9-agents-the-redirect-hook-claude-code)).

## 4. Run, test and inspect

Every command sees the session: `run`, `test`, `lint`, `show`, `explain`,
`graph`, `doc`, `bench`, `propose-edit`, and the `petal mcp` tools (each takes
an optional `session` argument). A file that exists only in the session can be
imported, and files a program reads while it runs come from the session too.

```sh
petal session status    # each touched file: clean, stale (disk moved), conflict
petal session rebase    # three-way merge stale files onto the current disk
```

`status` gives each touched file one of four states:

| State | Meaning |
|---|---|
| `clean` | the disk is as it was when the session first touched the file |
| `already-applied` | the disk already holds the session's version |
| `stale` | the disk moved since, and a three-way merge works |
| `conflict` | the disk moved since, and the merge fails; `rebase` leaves the file as it was |

## 5. State: create, fork, freeze, replay

In a session, `petal run` loads the session's saved runtime state before the
run and saves it after, instead of using a `--state-storage` file. State has a
name: `--state <name>`, default `default`. `--no-state` starts from the
initial values.

```sh
petal session start repro
PETAL_SESSION=repro petal run game.ptl                      # play to an interesting state
PETAL_SESSION=repro petal session state fork default checkpoint --freeze
PETAL_SESSION=repro petal run --state checkpoint game.ptl   # every run replays from the same state
PETAL_SESSION=repro petal session state show checkpoint
PETAL_SESSION=repro petal session state export default --to state.json
```

All of this works for a UI app under `--host ui-headless`: its `state` is
loaded before frame 0 and saved after the last frame, so one scenario can play
to a screen and others can start there.

Garden runs its panels in a session too: `garden --session <name>` (or
`PETAL_SESSION`) reads each panel's script and imports from the session and
reloads them when the session changes, and `--state <name>` starts the panels
from a saved state. Start it in the project's folder. Three things differ from
`petal run`:

- Garden loads a state only when `--state` names one, and an unknown name is an
  error.
- It never saves one by itself. `POST /session/state {"save": "<name>"}` on its
  debug server does.
- Its editors still open and save the files on disk.

`petal session state list|show|save|export|fork|freeze|unfreeze|rm` manage
named states. A **frozen** state is loaded but never written back, so each run
starts from exactly the same place. A forked session copies its parent's
states. None of this touches the project's own state files.

## 6. Understand what a session changes

```sh
petal session diff [--level text|syntax|ir|flow|state|visible|effects] [--json]
petal session diff --against <other-session>
petal session diff --dynamic [--state <name>]     # also run both versions and compare output
```

The report starts with a one-paragraph summary, then goes level by level:

| Level | Answers |
|---|---|
| text | The changed lines, with the edit that made each |
| syntax | Per file: layout-only (no behaviour change), literal values only, or which declarations changed |
| ir | Whether the compiled program is the same (a pure refactor) |
| flow | What the edits write, and everything that can depend on it |
| state | State slots added, removed or written, and whether a running program keeps its state |
| visible | Which draw and emit sites may change, and which cannot |
| effects | Native functions newly called, with their effects (new I/O, randomness) |

Everything outside "may change" is **proven** unchanged, but read the
**caveats**: they list where the analysis had to stop (for example a `var`
cell, a host read or randomness). The report advises; it does not block
anything.

"May change" is an over-approximation: a function the analysis reaches marks
every call of it. Each caveat weakens the "unchanged" claim for one reason:

| Caveat | Why the claim weakens |
|---|---|
| `var_cell` | the walk stops at a mutable cell |
| `host_state`, `host_read` | the host holds or supplies values the analysis cannot see |
| `dynamic_dispatch` | the callee is not known statically |
| `randomness` | output depends on a random source |
| `static_only` | a declaration's dependency set is a static over-approximation |
| `opaque_file`, `manifest` | a non-Petal file, or the manifest or lockfile, changed |
| `unparsed`, `compile_error`, `not_analyzed`, `run_error` | one side could not be analysed or run |

A program that draws through a host's own functions reports no emit sites
under the plain `petal` command, which does not have those functions.

## 7. Combine sessions

```sh
petal session interfere <a> <b>        # can these two be combined safely?
petal session merge <a> <b> --into <c> # build a NEW session holding both
```

`interfere` answers with one verdict and its evidence:

- **independent**: neither touches what the other can affect. Merge in either
  order.
- **textual_only**: they edit the same text but don't interact. A merge that
  understands Petal declarations settles it.
- **interacting**: one changes something the other depends on. Merge, then
  check the merged session with `session diff --dynamic` or tests.
- **conflicting**: both set the same thing to different values. Someone has
  to choose.

`merge` never writes to disk. It creates session `<c>`, records any conflict
there, and prints the verdict and `<c>`'s diff summary. Inspect `<c>` like any
other session, then commit it.

## 8. Commit, then run git

```sh
petal session commit --dry-run    # what would be written
petal session commit              # gate: compile + lint the changed .ptl files
petal session commit --test       # the gate also runs `petal test`
petal session commit --only <path>...   # just these; the session stays open
petal session commit --no-gate          # skip the gate
```

Commit is all or nothing. Files whose disk version moved are merged three
ways, `.ptl` files declaration by declaration first, then line by line, then
record by record in lists of records with an `id` (in `.ptl` and JSON alike), so
two sessions that each add or move things in one list both keep their change. A
conflict or a failed gate writes nothing, and commit never writes conflict
markers. The gate checks the changed `.ptl` files only: use `--test` when
other files import them. **Petal never calls git.**
The commit prints the paths it wrote and removed (`written` / `removed` in
`--json`). Stage exactly those paths and commit them yourself.

Finished without committing? `petal session abandon <name>`.

## 9. Agents: the redirect hook (Claude Code)

An agent's own Read/Edit/Write tools write the disk, not the session.
`petal session install-hook` (run once in a project; `--user` for every
project) adds a Claude Code PreToolUse hook. When **Claude Code itself** is
started with `PETAL_SESSION` set (`PETAL_SESSION=x claude`, or an `env` entry
in `.claude/settings.local.json`), the hook sends Read, Edit, Write and
MultiEdit of project files through the session:

- The call comes back **denied**, and the deny message is the result
  ("Edit redirected into Petal session `x`: …"). That means it worked. Do not
  retry it, and do not expect the change on disk.
- A Read of a file the session changed is denied with the session's text,
  numbered like a Read result. Use it as the file's contents.
- Claude Code checks an Edit's `old_string` against the disk before the hook
  runs. Text that exists only in the session therefore fails with "String to
  replace not found". Use `petal session edit` (or rewrite the whole file with
  Write) for that text.
- `export PETAL_SESSION=…` inside a Bash tool call does not reach the hook.
  Without a session in Claude Code's own environment, use
  `petal session edit|write` directly.

## 10. Housekeeping

`petal session gc` frees the stored file contents of committed and abandoned
sessions after 14 days. Edit logs and the latest impact report are kept. Set
the retention in `petal.toml`:

```toml
[sessions]
gc_blob_days = 14
gc_sweep_unreferenced = true              # also drop contents nothing refers to
gc_keep_kinds = ["impact-report"]         # attachments kept; add "state" to keep states
```

or pass `--blob-days <n>` to `gc`. `petal session materialize --to <dir>`
writes a session's whole view of the project to a directory, for tools that
are not Petal.

## Command summary

| Command | Does |
|---|---|
| `session start <name> [--from s] [--freeze]` | Create (or fork) a session |
| `session list` / `status` | All sessions / this one's touched files |
| `session cat` / `ls` / `write` / `edit` / `rm` | Read and change files in the session |
| `session log` / `undo [n]` | Edit history / take edits back |
| `session state …` | Named runtime states: save, fork, freeze, replay, export |
| `session diff` | What the session can change, level by level |
| `session interfere a b` / `merge a b --into c` | Compare / combine sessions |
| `session rebase` | Catch up with the disk |
| `session commit` | Write to disk (then run git yourself) |
| `session abandon` / `gc` / `materialize` | Clean up / free space / export |
| `session install-hook` / `hook` | Claude Code redirect hook |

`petal help session` lists every flag.
