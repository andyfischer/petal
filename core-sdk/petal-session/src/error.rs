//! The one error type of the store. Every variant is something a CLI can
//! print as-is and an agent can act on, so the messages name the session,
//! the path and what to do next where there is a next step.

use std::fmt;
use std::io;

pub type Result<T> = std::result::Result<T, SessionError>;

#[derive(Debug)]
pub enum SessionError {
    /// No session has this name.
    NoSuchSession(String),
    /// `start` with a name that is already taken (names are unique per
    /// project, whatever the old session's status).
    SessionExists(String),
    /// A change to a session that is committed or abandoned.
    NotOpen {
        session: String,
        status: String,
    },
    /// The caller passed an `expected_rev` and the session moved on.
    RevMismatch {
        session: String,
        expected: i64,
        actual: i64,
    },
    /// A path that resolves outside the project root, or names the root.
    PathOutsideRoot(String),
    /// A path under `.petal/` or `.git/`, which a session never holds
    /// ([`crate::paths::RESERVED_DIRS`]).
    ReservedPath(String),
    /// The path does not exist in the session's view.
    NoSuchFile(String),
    /// The path's content is not UTF-8 (an `edit` on a binary file).
    NotText(String),
    /// `edit`: `old` does not occur in the file.
    EditNotFound {
        path: String,
    },
    /// `edit`: `old` occurs more than once and `replace_all` was not set.
    EditNotUnique {
        path: String,
        count: usize,
    },
    /// `edit` with an empty `old`, or `old == new`.
    EditInvalid(String),
    /// `undo` past the start of the log.
    NothingToUndo,
    /// A put or remove of an attachment that is frozen.
    AttachmentFrozen {
        kind: String,
        key: String,
    },
    /// No attachment under this kind and key.
    NoSuchAttachment {
        kind: String,
        key: String,
    },
    /// Another process holds the project's commit lock.
    Locked {
        holder: String,
    },
    /// Commit preflight found files that do not merge. Nothing was written.
    Conflicts(Vec<String>),
    /// The commit gate (compile, lint, tests) failed. Nothing was written.
    GateFailed(String),
    /// A disk file changed between the preflight and the write. Every file
    /// the commit had written was put back, so the tree is as it was.
    DiskMoved(String),
    /// The `[sessions]` table of petal.toml has a bad value.
    Config(String),
    Io(io::Error),
    Sql(rusqlite::Error),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use SessionError::*;
        match self {
            NoSuchSession(s) => write!(f, "no session named `{s}`"),
            SessionExists(s) => write!(f, "a session named `{s}` already exists"),
            NotOpen { session, status } => {
                write!(
                    f,
                    "session `{session}` is {status}; only an open session can change"
                )
            }
            RevMismatch {
                session,
                expected,
                actual,
            } => write!(
                f,
                "session `{session}` is at rev {actual}, not the expected rev {expected}; re-read and retry"
            ),
            PathOutsideRoot(p) => write!(f, "`{p}` is outside the project root"),
            ReservedPath(p) => write!(
                f,
                "`{p}` is under .petal/ or .git/, which a session never holds (the session \
                 store's and git's own data)"
            ),
            NoSuchFile(p) => write!(f, "`{p}` does not exist in this session"),
            NotText(p) => write!(f, "`{p}` is not UTF-8 text"),
            EditNotFound { path } => write!(f, "the text to replace was not found in `{path}`"),
            EditNotUnique { path, count } => write!(
                f,
                "the text to replace occurs {count} times in `{path}`; add context to make it unique or replace all"
            ),
            EditInvalid(why) => write!(f, "invalid edit: {why}"),
            NothingToUndo => write!(f, "nothing to undo"),
            AttachmentFrozen { kind, key } => {
                write!(
                    f,
                    "attachment {kind}/{key} is frozen; unfreeze it or write a new key"
                )
            }
            NoSuchAttachment { kind, key } => write!(f, "no attachment {kind}/{key}"),
            Locked { holder } => write!(f, "the commit lock is held by session `{holder}`"),
            Conflicts(paths) => write!(
                f,
                "commit stopped, nothing written: {} file(s) do not merge: {}",
                paths.len(),
                paths.join(", ")
            ),
            GateFailed(why) => write!(f, "commit gate failed, nothing written: {why}"),
            DiskMoved(p) => write!(
                f,
                "`{p}` changed on disk during the commit; the commit was rolled back"
            ),
            Config(why) => write!(f, "[sessions] config: {why}"),
            Io(e) => write!(f, "{e}"),
            Sql(e) => write!(f, "sessions.db: {e}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<io::Error> for SessionError {
    fn from(e: io::Error) -> Self {
        SessionError::Io(e)
    }
}

impl From<rusqlite::Error> for SessionError {
    fn from(e: rusqlite::Error) -> Self {
        SessionError::Sql(e)
    }
}

impl From<SessionError> for io::Error {
    /// For the `SourceFs` adapter, whose methods return `io::Result`.
    fn from(e: SessionError) -> Self {
        match e {
            SessionError::Io(e) => e,
            SessionError::NoSuchFile(_) => io::Error::new(io::ErrorKind::NotFound, e.to_string()),
            SessionError::PathOutsideRoot(_) => {
                io::Error::new(io::ErrorKind::InvalidInput, e.to_string())
            }
            SessionError::ReservedPath(_) => {
                io::Error::new(io::ErrorKind::PermissionDenied, e.to_string())
            }
            other => io::Error::other(other.to_string()),
        }
    }
}
