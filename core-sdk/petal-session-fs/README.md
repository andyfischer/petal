# petal-session-fs

`SessionFs`: a session in a [`petal-session`](../petal-session/README.md) store,
as the [`SourceFs`](../../core/src/source_fs.rs) that Petal's tools and hosts
read project files through. Reads answer from the session and fall through to
the disk; writes stay in the session.

It is a crate of its own because neither side can hold it: `petal` (core) must
not link SQLite, and `petal-session` knows nothing of Petal. The `petal` binary
and Garden link it. Its behaviour is tested through them
(`cli/tests/session_cli.rs`, `garden/garden-app/src/session.rs`).
