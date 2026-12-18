# Sessions

A **session** is a named, copy-on-write overlay on a project. Every `petal`
command run in a session reads the project through it: the session's own
edits first, the disk (or a snapshot) for every file it has not touched.
Nothing reaches the working tree until the session is **committed**. Several
agents can therefore explore in one checkout at once, each in its own
session, without worktrees and without stepping on each other's files.

A session also keeps its own runtime **state**, so it is just as useful with
no code change at all: create a state, fork it, freeze it and replay it.

The overlay is the easy part. What makes a session worth more than a branch
is the **impact report** (`petal session diff`): which declarations, state
slots and visible output the edits can reach, which they provably cannot,
and where the analysis had to stop. From two reports, `petal session
interfere` says whether two sessions can be combined, and `petal session
merge` combines them into a third.

[CLI.md](../CLI.md#session--explore-changes-without-touching-the-working-tree)
has every subcommand and flag; this page explains how the pieces fit. The
design, with what was decided and why, is
[proposals/sessions.html](../proposals/sessions.html). The agent's procedure
is the [`petal-sessions` skill](../skills/petal-sessions.md).

## A first session

```sh
petal session start speed-tune --purpose "try a faster player"
export PETAL_SESSION=speed-tune        # or pass --session speed-tune to each command

petal session edit player.ptl --old 'speed: 4' --new 'speed: 6'
petal run main.ptl                     # runs the edited program; the disk is unchanged
petal session diff                     # what the edit can change
petal session commit                   # gate, then write player.ptl to disk
git add player.ptl && git commit -m "feat: faster player"   # Petal never runs git
```

## Where a session lives

Sessions are rows in one SQLite database, `<root>/.petal/sessions.db`. The
root is the nearest directory above the working directory with a
`.petal/sessions.db`, else the nearest `petal.toml`, else the working
directory. (A bare `.petal/` directory does not count: `~/.petal` is the
global package cache, not a store.) A session never holds files under
`.petal/` or `.git/`, and a path that reaches outside the root through a
symlinked directory is outside the project. File contents are stored once, by hash, so
a fork costs a few rows. The store lives in its own crate,
`core-sdk/petal-session`; `core` itself has no SQLite in it. Add `.petal/` to
`.gitignore`: nothing does it for you yet.

Every change to a session is one transaction that bumps the session's
**rev**, so two processes writing to the same session are serialized, and
two processes in different sessions never see each other's edits.

## Picking a session

A process picks its session with `--session <name>` on any command, or
`PETAL_SESSION=<name>` in its environment; the flag wins. There is no
implicit "current session" file: that would bring back exactly the shared
state collisions sessions exist to avoid. An unknown name is an error, and
nothing runs.

Under a session:

- every project file a command reads comes through the session. A module
  that exists only in the session imports like any other, and directory
  walks (`petal lint .`, `petal test .`) find files that exist only in it;
- the commands that rewrite files (`fmt`, `lint --fix`, `migrate`,
  `refactor`, `suggest --apply`, `propose-edit --apply`) write into the
  session, never the disk;
- a running program's own file reads see the session too (the runtime reads
  through the same file layer; in `petal run` that is the `--state-storage`
  file). Hosts other than the CLI still read the disk directly until they
  opt in;
- files outside the project root are read from the disk, and writing them is
  refused;
- the command prints `session: <name> @ rev N, K files overlaid` on stderr,
  and every `--json` object carries a `"session"` object.

Under the hood, `core` reads every project file through one trait,
`petal::source_fs::SourceFs` ([`core/src/source_fs.rs`](../../core/src/source_fs.rs)).
With no session that layer is the disk; the CLI swaps in a session layer at
startup. A guard test keeps new raw `std::fs` calls out of `core/src`.

## Live or frozen

A session can see the project two ways.

**Live (the default).** Files the session has not touched read from the
disk as it is now, so the session keeps up with other people's work. The
first time the session touches a file it records that file's disk hash, its
**base**. If the disk later moves away from that base, the file is **stale**,
and `status` says so.

**Frozen (`start --freeze`).** The whole project (minus `.git`, `.petal`,
`target`, `node_modules` and anything `.gitignore` ignores) is snapshotted
when the session starts, and untouched files read from the snapshot. Nothing
anybody does to the disk changes what the session sees, which is what a long
experiment or a reproducible replay wants. The cost is drift: the snapshot is
taken in one transaction, so it is slow on a very large project, and there
is no "re-freeze".

`petal session status` reports each overlaid file as one of:

| State | Meaning |
|---|---|
| `clean` | the disk still matches the file's base |
| `already-applied` | the disk already holds the session's version |
| `stale` | the disk moved since the session first touched the file, but the three-way merge works |
| `conflict` | stale, and the three-way merge fails |

`petal session rebase` merges every stale file onto the current disk and
leaves the conflicting ones as they were.

## Forks

`petal session start <new> --from <parent>` copies the parent's edits, its
snapshot (a fork of a frozen session is frozen) and its state. Content is
shared by hash, so forks are cheap: try three variants of one idea as three
forks, diff each against the parent (`session diff --against <parent>`),
and keep the winner.

## Editing

Any file under the project root can be held: code, a doc, a test fixture, an
asset. Only Petal sources take part in the analysis; everything else is
reported as **opaque**.

| Command | Does |
|---|---|
| `session cat <path>`, `session ls [<dir>]` | read through the session |
| `session write <path>` | replace a file (`--content`, `--from-file`, or stdin) |
| `session edit <path> --old … --new …` | exact replace; `--old` must occur once unless `--replace-all`, the way an agent's Edit tool works |
| `session rm <path>` | delete in the session |
| `session log`, `session undo [<n>]` | every edit with its tool and `--reason`; undo the last `n` |

The MCP server has the same operations as tools (`SessionRead`,
`SessionEdit`, `SessionWrite`, …; see
[dev/mcp-server.md](../dev/mcp-server.md#sessions)).

## State

A session keeps named runtime states (stored with the session as attachments
of kind `state`). Under a session, `petal run` loads the session's state
before the run and saves it after a run that finished, so a run in one
session never writes another session's, or the project's, state:

```sh
petal run main.ptl                     # state "default": count 1
petal run main.ptl                     # count 2
petal session state fork default checkpoint --freeze
petal run main.ptl --state checkpoint  # count 3, not saved: a frozen state replays
petal run main.ptl --state checkpoint  # count 3 again
petal run main.ptl --no-state          # from the initial values; saves nothing
```

| Flag or command | Does |
|---|---|
| `run --state <name>` | use a named state (default `default`) |
| `run --no-state` | start from the initial values and save nothing |
| `state list`, `state show <name>` | the states, and one state's document |
| `state save <name> [--from-file <f>]`, `state export <name> [--to <f>]` | move a state between the session and a file (stdin/stdout without the flag) |
| `state fork <from> <to> [--freeze]` | copy a state; `--freeze` makes the copy a checkpoint |
| `state freeze <name>`, `state unfreeze <name>`, `state rm <name>` | |

A **frozen** state is loaded but never written back, so every run replays
from exactly the same state: the way to test state-based code
deterministically, or to compare two code variants from one starting point.
The stored form is the same JSON document `--state-storage` writes, so a
state moves between a file and a session with `save` and `export`. A script
with no `state` saves nothing.

A session needs no code edits to be useful this way: create one, build up a
state, fork and freeze it, and replay it as often as you like. Forking a
session forks its states too.

## Committing

`petal session commit` writes the session to the disk, all or nothing:

1. **Plan.** Every overlaid file is checked against the disk. Clean files
   are written as they are; stale files are merged three ways (base, disk,
   session). A `.ptl` file is merged declaration by declaration first, then
   line by line. If any file conflicts, nothing is written and the
   conflicting paths are listed. Commit never writes conflict markers.
2. **Gate.** The changed `.ptl` files are compiled and linted exactly as they
   would be written (in a child process that sees the planned result laid
   over the disk). `--test` adds `petal test` over the project; `--no-gate`
   skips the gate. A failed gate writes nothing.
3. **Write.** Each file is written through a temporary file and a rename,
   under a project-wide commit lock. The bases are checked again before and
   after; if something moved the disk meanwhile, the files already written
   are rolled back.

`--dry-run` prints the plan, and `--only <path>…` commits just those paths
(the session stays open for the rest). **Petal never calls git.** The commit
prints the paths it wrote and removed (`written`/`removed` under `--json`) so
the agent stages exactly those and commits itself.

Commit is as close to atomic as a set of file renames gets: a crash in the
middle of the write can still leave part of a commit on disk.

## The impact report

`petal session diff` answers in levels. Each costs more than the one before
and says more, and `--level` stops early:

| Level | What it says |
|---|---|
| `text` | per-file hunks (`--hunks` prints them); non-Petal files are opaque; a changed `petal.toml` or `petal.lock` gets a caveat |
| `syntax` | per file: no change (layout or comments only), values only (each literal, with its declaration), constructs (declarations added, removed or changed), or a full change |
| `ir` | both sides compiled. **IR-equal** means the same program once names are set aside: a rename, an extract or a reformat is proven to change nothing |
| `flow` | a forward dataflow walk from everything the session wrote, across calls, captures, state, branches and loops, closed over declaration dependencies. The **footprint** is what the session writes; the **reach** is what that can affect; everything outside the reach is **guaranteed unchanged** |
| `state` | `state` slots added, removed or renamed; slots reached code writes; what a running program would keep or lose when it hot-transfers onto the session's program |
| `visible` | the emit (draw) call sites inside the reach. `--dynamic` also runs both versions from the session's state (`--state`, `--runs`) and diffs what each call site emits |
| `effects` (default) | natives the session newly calls, with their effect flags (new IO, host reads, randomness) |

The report starts with one paragraph meant for people and agents, then the
details. `--json` prints it in the format
[`docs/schemas/session-impact.schema.json`](../schemas/session-impact.schema.json)
describes. The latest report is stored with the session (attachment
`impact-report`/`latest`) and outlives `gc`.

The base of the diff is the disk, or the snapshot for a frozen session.
`--against <session>` compares with another session's view instead (a fork
with its parent: only the edits made since).

### Proven and suspected

The report is **sound with caveats**. What it claims as guaranteed unchanged
is proven; the reach over-approximates (a function the walk reaches marks
every call of it as reached; a reached condition reaches everything under
it). Wherever the walk had to stop, or could not see, it says so as a
**caveat**, and caveats are never dropped:

| Caveat | Why the claim weakens |
|---|---|
| `var_cell` | the walk stops at a mutable cell |
| `host_state`, `host_read` | the host holds or supplies values the analysis cannot see |
| `dynamic_dispatch` | the callee is not known statically |
| `randomness` | output depends on a random source |
| `static_only` | a declaration's dependency set is a static over-approximation |
| `opaque_file`, `manifest` | a non-Petal file, or the manifest or lockfile, changed |
| `unparsed`, `compile_error`, `not_analyzed`, `run_error` | one side could not be analysed or run |

Two limits worth knowing: emit sites need the host's natives to be
registered, so under the plain CLI a program whose drawing goes through a
host's `native fn` declarations reports no emit sites; and a renamed state
slot is paired by a heuristic (exactly one slot added and one removed in the
same file).

The report advises whoever merges; it is not a gatekeeper. Nothing refuses a
commit or a merge because of a caveat.

## Combining sessions

`petal session interfere <a> <b>` compares two sessions' reports:

| Verdict | Meaning |
|---|---|
| `independent` | neither writes anything the other's changes can reach, and the edits do not touch the same lines: merging in either order should give a program that does both |
| `textual_only` | neighbouring text, separate meaning: a declaration-level merge should combine them |
| `interacting` | one writes something the other's changes reach: build the combination and compare it with each alone |
| `conflicting` | both set one declaration or literal, differently: choose between the intents first |

With the evidence, it says whether an automatic merge is safe (independent,
and no caveat touches either footprint or reach) and gives advice. It exits 0
whatever the verdict.

`petal session merge <a> <b> [<more>…] --into <new>` builds a new session and
never touches the disk. Each source's edits are three-way merged, in order,
onto what the new session has so far, starting from the current disk (so
stale sources are rebased too); `.ptl` files merge declaration by declaration
first, then line by line. A file that does not merge keeps the earlier
version and is listed (and stored as attachment `merge`/`conflicts`), and the
command exits 1. Then come the pairwise verdicts and the new session's diff
summary. Review, test and commit the new session like any other.

## Agents

Two ways keep an agent's edits in its session:

- **Session tools.** `petal session cat|edit|write|rm`, or the MCP tools
  `SessionRead`, `SessionEdit`, `SessionWrite` and friends. Every other MCP
  tool takes an optional `session` argument.
- **The redirect hook.** An agent's built-in Read, Edit and Write go to the
  disk, around the session. `petal session install-hook` adds a Claude Code
  PreToolUse hook (to the project's `.claude/settings.json`; `--user` for
  every project). With `PETAL_SESSION` set in Claude Code's own environment
  (`PETAL_SESSION=x claude`, or the `env` block of
  `.claude/settings.local.json`; an `export` inside the agent's Bash tool
  does not reach hooks), the hook runs each Read, Edit, Write and MultiEdit
  of a project file through the session and hands the result back to the
  model. A Bash command that plainly writes a project file gets a warning,
  nothing more.

One limit comes from Claude Code itself: it checks an Edit's old text
against the disk before any hook runs, so text that exists only in the
session is edited with `petal session edit` (or the whole file rewritten with
Write). [CLI.md](../CLI.md#agents-and-the-redirect-hook) has the details and
[dev/mcp-server.md](../dev/mcp-server.md#agent-setup) the full agent setup.

## Retention and `gc`

`petal session abandon` closes a session; a commit of everything marks it
committed. Neither deletes anything. `petal session gc` frees space:

- it deletes the stored file contents (the overlay and the freeze snapshot)
  of sessions committed or abandoned more than `gc_blob_days` ago (default
  14), and, with `gc_sweep_unreferenced` (default on), contents nothing
  refers to any more;
- it never deletes a session's row or its edit log, and it keeps the latest
  attachment of each kind in `gc_keep_kinds` (default `["impact-report"]`),
  so the record of what each session explored survives.

Configure it in `petal.toml` ([Packages and the manifest](../standard-docs/modules/manifest.md#sessions)):

```toml
[sessions]
gc_blob_days = 30
gc_sweep_unreferenced = true
gc_keep_kinds = ["impact-report", "state"]
```

`petal session gc --blob-days <n>` and `--keep-unreferenced` override the
file for one run. Nothing runs `gc` automatically.

## Not there yet

- Hosts other than the CLI (petal-desktop-sdl, the C bridge, headless UI,
  Garden) still read files directly, so a program running in them does not
  see a session.
- Nothing adds `.petal/` to `.gitignore` or warns when it is tracked.
- The commit gate does not re-check programs that import a changed module
  unless `--test` is given, and a session that changes only non-`.ptl` files
  gets no gate without `--test`.
- Impact reports are recomputed each time (no cache by rev), and storing one
  bumps the session's rev.
- No pixel diff for UI programs in `--dynamic`.
