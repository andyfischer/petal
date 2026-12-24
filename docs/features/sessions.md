# Sessions

A **session** is a named, copy-on-write overlay on a project. Every `petal`
command run in a session reads the project through it, and nothing reaches
the working tree until the session is **committed**. Several agents can
therefore explore in one checkout at once, without worktrees.

The overlay is the easy part. What makes a session worth more than a branch
is the **impact report** (`petal session diff`): which declarations, state
slots and visible output the edits can reach, which they provably cannot,
and where the analysis had to stop.

**How to use one** is the guide built into the CLI,
[Sessions](../standard-docs/sessions.md) (`petal help sessions`). Every flag is in
`petal help session`,
and the agent's procedure is the
[`petal-sessions` skill](../skills/petal-sessions.md). This page is how it
works and what to expect of it.

## Where a session lives

Sessions are rows in one SQLite database, `<root>/.petal/sessions.db`. The
root is the nearest directory above the working directory with a
`.petal/sessions.db`, else the nearest `petal.toml`, else the working
directory. (A bare `.petal/` directory does not count: `~/.petal` is the
global package cache, not a store.) A session never holds files under
`.petal/` or `.git/`, and a path that reaches outside the root through a
symlinked directory is outside the project. File contents are stored once, by hash, so
a fork costs a few rows. The store lives in its own crate,
`core-sdk/petal-session`; `core` itself has no SQLite in it. The file layer that
joins the two is `core-sdk/petal-session-fs`, which the CLI and Garden link. Add `.petal/` to
`.gitignore`: nothing does it for you yet.

Every change to a session is one transaction that bumps the session's
**rev**, so two processes writing to the same session are serialized, and
two processes in different sessions never see each other's edits.

## Reading and writing through a session

A process picks its session with `--session` or `PETAL_SESSION`. There is no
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

A **live** session (the default) reads untouched files from the disk as it is
now. The first time it touches a file it records that file's disk hash, its
**base**, which is what makes `status`, `rebase` and `commit` three-way.

A **frozen** session reads them from a snapshot taken in one transaction at
the start. That is slow on a very large project, and there is no "re-freeze".
A fork copies the parent's edits, snapshot and state; contents are shared by
hash, so it costs a few rows.

## State

Named runtime states are stored with the session as attachments of kind
`state`, in the same JSON document `--state-storage` writes, so a state moves
between a file and a session with `state save` and `state export`. Under a
session `petal run` loads the state before the run and saves it only after a
run that finished; a frozen state is never written back.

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
**caveat**, and caveats are never dropped. The
caveats are listed in the
[guide](../standard-docs/sessions.md#6-understand-what-a-session-changes).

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

The settings are `[sessions]` in `petal.toml`
([manifest](../standard-docs/modules/manifest.md#sessions)). Nothing runs `gc`
automatically.

## Limits

- petal-desktop-sdl, the C bridge and the standalone `petal-ui-run` read
  files directly, so a program running in them does not see a session. In
  Garden only panels do: editors, search and the GPP apps work on the disk.
- Nothing adds `.petal/` to `.gitignore` or warns when it is tracked.
- The commit gate does not re-check programs that import a changed module
  unless `--test` is given, and a session that changes only non-`.ptl` files
  gets no gate without `--test`.
- Impact reports are recomputed each time (no cache by rev), and storing one
  bumps the session's rev.
- No pixel diff for UI programs in `--dynamic`.
