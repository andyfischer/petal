# petal-session

The store behind `petal session`: named, copy-on-write overlays on a project
directory, kept in `<root>/.petal/sessions.db` (SQLite, WAL mode). The design
is in [docs/features/sessions.md](../../docs/features/sessions.md).

A session holds any file under the project root. Reading a path resolves
**overlay → freeze snapshot (for `--freeze` sessions) → live disk**. The first
time a session touches a path it stores the base (disk or snapshot content
at that moment), so commit and rebase are three-way merges, not overwrites.

This crate knows nothing about Petal code and does not depend on `petal`.
The `SourceFs` trait lives in core; an adapter maps it onto `SessionStore`.
Core supplies the Petal-aware parts through hooks: a CST merge
(`SessionStore::set_merge_hook`) and the commit gate (`CommitOptions::gate`,
compile + lint, plus tests with `--test`). Petal never calls git: a commit
writes files and reports the paths; the agent stages and commits them.

## API at a glance

| Area | Methods on `SessionStore` |
|---|---|
| Open | `open(root)`, `open_from(dir)` (finds the root), `root()`, `rel(path)` |
| Sessions | `start(name, &StartOptions { purpose, owner, from, freeze, git_head })`, `get`, `list`, `rev`, `abandon` |
| The view | `read`, `read_string`, `file_hash`, `is_file`, `is_dir`, `exists`, `list_dir`, `view_files`, `overlay` |
| Changes | `write`, `edit(old, new, replace_all)`, `remove` — each takes an `EditReason { tool, reason, expected_rev, author, meta }` (`EditReason::new(..).by(author).with_meta(json)`) |
| History | `log`, `undo(n)` |
| Disk | `status`, `preflight`, `commit(&CommitOptions { only, dry_run, expected_rev, gate })`, `rebase`, `materialize(to_dir)` |
| State | `put_attachment`/`get_attachment`/`list_attachments`/`remove_attachment`/`set_attachment_frozen`/`copy_attachment`; `put_state`, `get_state`, `list_states`, `freeze_state`, `snapshot_state` |
| GC | `gc(&GcPolicy)`, `gc_at(&GcPolicy, now)`; `GcPolicy::from_petal_toml(text)` reads `[sessions]` |

**Merging.** A file both sides changed is merged by the hook (Petal's
declaration merge, installed by the CLI), then by lines, then, where lines
conflict, record by record in each list of records with an `id` ([`keyed`](src/keyed.rs)):
two people adding records to one list, or changing neighbouring records, both
keep their change; only one record changed differently on both sides
conflicts. It reads Petal source and JSON alike.

Every mutation is one transaction that bumps the session's `rev`; pass
`expected_rev` to fail with `RevMismatch` if another process moved it.
Each process or thread opens its own `SessionStore` (one connection).

## Retention

`[sessions]` in `petal.toml`:

```toml
[sessions]
gc_blob_days = 14                 # content of committed/abandoned sessions
gc_sweep_unreferenced = true
gc_keep_kinds = ["impact-report"] # latest attachment of each kind is kept
```

Session rows and the edit log are never deleted.

## Tests

```bash
cd core-sdk/petal-session && cargo test
```
