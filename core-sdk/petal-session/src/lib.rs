//! The store behind `petal session`: named, copy-on-write overlays on a
//! project directory, kept in `<root>/.petal/sessions.db`.
//!
//! A session lets an agent (or a person) explore a change without touching
//! the working tree. Tools read the project through the session, which
//! answers from its own edits first and falls through to disk for files it
//! hasn't touched. Several agents explore at once, each in its own session,
//! and nothing reaches disk until a session is committed. The plan is
//! `docs/proposals/sessions.html`.
//!
//! This crate is plain Rust over SQLite and knows nothing about Petal code:
//! the `SourceFs` trait lives in `petal` (core), and an adapter elsewhere
//! maps it onto a [`SessionStore`]. That keeps SQLite out of the runtime and
//! wasm builds. Core plugs in what needs Petal semantics through hooks: a
//! CST-aware merge ([`SessionStore::set_merge_hook`]) and the commit gate
//! ([`CommitOptions::gate`]).
//!
//! ```no_run
//! use petal_session::{EditReason, SessionStore, StartOptions, CommitOptions};
//!
//! let store = SessionStore::open_from(".")?;
//! store.start("speed-tune", &StartOptions { purpose: Some("halve gravity".into()), ..Default::default() })?;
//! let why = EditReason::new("session edit", "halve gravity");
//! store.edit("speed-tune", "physics.ptl", "gravity = 10", "gravity = 5", false, &why)?;
//! let text = store.read_string("speed-tune", "physics.ptl")?;  // the session's version
//! let report = store.commit("speed-tune", &CommitOptions::default())?;
//! // The agent stages report.written and runs git itself.
//! # Ok::<(), petal_session::SessionError>(())
//! ```
//!
//! Module map:
//!
//! - [`store`]: open, sessions, the overlay, the merged view, edits, undo;
//! - [`attach`]: session-scoped state and other attachments;
//! - [`commit`]: status, commit, rebase, materialize;
//! - [`merge`]: three-way merge and the merge hook;
//! - [`gc`]: retention policy and sweeping;
//! - [`paths`]: project roots and project-relative paths;
//! - [`schema`]: tables and migrations.

pub mod attach;
pub mod commit;
pub mod error;
pub mod gc;
pub mod merge;
pub mod paths;
pub mod schema;
pub mod store;
pub mod walk;

pub use attach::{Attachment, AttachmentInfo, IMPACT_REPORT_KIND, STATE_KIND};
pub use commit::{
    CommitGate, CommitOptions, CommitPlan, CommitReport, FileState, FileStatus, MaterializeReport,
    PlanAction, PlannedFile, RebaseReport, StatusReport,
};
pub use error::{Result, SessionError};
pub use gc::{GcPolicy, GcReport};
pub use merge::{MergeHook, MergeInput, MergeResult, line_merge};
pub use paths::{DB_FILE, PETAL_DIR, ProjectRoot, find_project_root};
pub use store::{
    DirEntry, EditReason, EditRecord, OverlayEntry, SessionInfo, SessionStatus, SessionStore,
    StartOptions, hash_bytes,
};

/// The environment variable that selects a session. `--session <name>`
/// wins over it; there is no implicit "current session".
pub const SESSION_ENV: &str = "PETAL_SESSION";
