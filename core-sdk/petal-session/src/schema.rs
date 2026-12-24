//! The `sessions.db` schema and its migrations.
//!
//! The database is a cache of explorations, not a record, but an old CLI and
//! a new one may open the same file while a user upgrades, so the schema is
//! versioned. [`MIGRATIONS`] is append-only: entry `i` takes the schema from
//! version `i` to `i + 1`. A future change adds a step here and never edits
//! an old one. Opening runs the pending steps in one `BEGIN IMMEDIATE`
//! transaction, so two processes opening a fresh project at once do not both
//! create the tables.
//!
//! Content lives once in `blobs`, keyed by its SHA-256. Every other table
//! holds hashes, which is what makes `start --from` and `--freeze` cheap:
//! forking copies rows of hashes, never content.

use rusqlite::{Connection, TransactionBehavior};

use crate::error::Result;

pub const MIGRATIONS: &[&str] = &[
    // 0 -> 1: the tables of the original plan, plus
    // what freeze, commit and GC need.
    r#"
    CREATE TABLE sessions (
        id INTEGER PRIMARY KEY,
        name TEXT UNIQUE NOT NULL,
        parent_id INTEGER REFERENCES sessions(id),
        status TEXT NOT NULL DEFAULT 'open',      -- open | committed | abandoned
        purpose TEXT,
        owner TEXT,
        rev INTEGER NOT NULL DEFAULT 0,
        git_head TEXT,                             -- informational only
        frozen INTEGER NOT NULL DEFAULT 0,         -- untouched files read from `frozen`
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL,
        ended_at INTEGER,                          -- when committed or abandoned
        swept_at INTEGER                           -- when GC dropped its content
    );
    CREATE TABLE blobs (
        hash TEXT PRIMARY KEY,
        content BLOB NOT NULL,
        size INTEGER NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE overlay (
        session_id INTEGER NOT NULL REFERENCES sessions(id),
        path TEXT NOT NULL,
        hash TEXT,                                 -- NULL = deleted in the session
        base_hash TEXT,                            -- the base at first touch; NULL = did not exist
        PRIMARY KEY (session_id, path)
    );
    CREATE TABLE frozen (                          -- the --freeze snapshot
        session_id INTEGER NOT NULL REFERENCES sessions(id),
        path TEXT NOT NULL,
        hash TEXT NOT NULL,
        PRIMARY KEY (session_id, path)
    );
    CREATE TABLE edits (
        session_id INTEGER NOT NULL REFERENCES sessions(id),
        seq INTEGER NOT NULL,
        path TEXT NOT NULL,
        before_hash TEXT,                          -- the view before; NULL = did not exist
        after_hash TEXT,                           -- NULL = deleted
        first_touch INTEGER NOT NULL,              -- this edit created the overlay row
        prev_base_hash TEXT,                       -- overlay base before (a rebase moves it)
        base_hash TEXT,                            -- overlay base after
        tool TEXT,
        reason TEXT,
        at INTEGER NOT NULL,
        undone INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (session_id, seq)
    );
    CREATE TABLE attachments (
        session_id INTEGER NOT NULL REFERENCES sessions(id),
        kind TEXT NOT NULL,
        key TEXT NOT NULL,
        rev INTEGER NOT NULL,                      -- the session rev of the last put
        hash TEXT NOT NULL,
        frozen INTEGER NOT NULL DEFAULT 0,
        updated_at INTEGER NOT NULL,
        PRIMARY KEY (session_id, kind, key)
    );
    CREATE TABLE commits (                         -- what a commit wrote to disk
        session_id INTEGER NOT NULL REFERENCES sessions(id),
        path TEXT NOT NULL,
        disk_hash TEXT,                            -- NULL = the commit removed the file
        at INTEGER NOT NULL,
        PRIMARY KEY (session_id, path, at)
    );
    CREATE TABLE commit_lock (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        session_id INTEGER NOT NULL,
        acquired_at INTEGER NOT NULL
    );
    "#,
    // 1 -> 2: who made each edit, and the caller's own JSON for it.
    r#"
    ALTER TABLE edits ADD COLUMN author TEXT;
    ALTER TABLE edits ADD COLUMN meta TEXT;
    "#,
];

/// Brings a connection's database up to the latest schema.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)")?;
    let current: Option<i64> =
        tx.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?;
    let current = current.unwrap_or(0) as usize;
    for (i, step) in MIGRATIONS.iter().enumerate().skip(current) {
        tx.execute_batch(step)?;
        tx.execute(
            "INSERT INTO schema_version (version) VALUES (?1)",
            [(i + 1) as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn schema_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT MAX(version) FROM schema_version", [], |r| r.get(0))?)
}
