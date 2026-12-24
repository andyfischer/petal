//! Attachments: runtime context a session carries with it.
//!
//! An attachment is a blob under `(kind, key)`: a program's state storage
//! (kind [`STATE_KIND`]), recorded inputs, observations, a cached impact
//! report ([`IMPACT_REPORT_KIND`]). A run inside a session reads and writes
//! the session's state instead of the project's `--state-storage` file, so
//! two sessions running the same game do not fight over one file.
//!
//! State is first-class even with no code change: an agent can start a
//! session, run to an interesting state, freeze it, fork the session
//! (`start --from` copies attachments) and replay from the frozen state in
//! each fork. A **frozen** attachment can be read but not overwritten or
//! removed until it is unfrozen; that is what makes a replay repeatable.
//!
//! Attachments change on open and committed sessions (a committed session
//! can still get its impact report cached), not on abandoned ones. Every
//! change bumps the session's rev.

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Result, SessionError};
use crate::store::{
    Row, SessionStatus, SessionStore, bump, check_rev, get_blob, now, put_blob, row,
};

/// Program state storage (what `--state-storage` holds outside a session).
pub const STATE_KIND: &str = "state";
/// A cached impact report. GC keeps the latest one per session.
pub const IMPACT_REPORT_KIND: &str = "impact-report";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentInfo {
    pub kind: String,
    pub key: String,
    /// The session rev of the last put (0 for one copied by a fork and not
    /// written since).
    pub rev: i64,
    pub hash: String,
    pub size: i64,
    pub frozen: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub info: AttachmentInfo,
    pub value: Vec<u8>,
}

impl SessionStore {
    /// Stores `value` under `(kind, key)`. Errors if that attachment is
    /// frozen. Returns the new session rev.
    pub fn put_attachment(
        &self,
        name: &str,
        kind: &str,
        key: &str,
        value: &[u8],
        expected_rev: Option<i64>,
    ) -> Result<i64> {
        let tx = self.tx()?;
        let s = attachable(&tx, name, expected_rev)?;
        if frozen_flag(&tx, s.id, kind, key)? == Some(true) {
            return Err(SessionError::AttachmentFrozen {
                kind: kind.into(),
                key: key.into(),
            });
        }
        let hash = put_blob(&tx, value)?;
        let rev = bump(&tx, s.id)?;
        tx.execute(
            "INSERT INTO attachments (session_id, kind, key, rev, hash, frozen, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)
             ON CONFLICT (session_id, kind, key) DO UPDATE
                 SET rev = excluded.rev, hash = excluded.hash, updated_at = excluded.updated_at",
            params![s.id, kind, key, rev, hash, now()],
        )?;
        tx.commit()?;
        Ok(rev)
    }

    pub fn get_attachment(&self, name: &str, kind: &str, key: &str) -> Result<Option<Attachment>> {
        let s = row(&self.conn, name)?;
        let Some(info) = info(&self.conn, s.id, kind, key)? else {
            return Ok(None);
        };
        let value = get_blob(&self.conn, &info.hash)?;
        Ok(Some(Attachment { info, value }))
    }

    /// The session's attachments, of one kind or all, sorted by kind and key.
    pub fn list_attachments(&self, name: &str, kind: Option<&str>) -> Result<Vec<AttachmentInfo>> {
        let s = row(&self.conn, name)?;
        let mut stmt = self.conn.prepare(
            "SELECT a.kind, a.key, a.rev, a.hash, COALESCE(b.size, 0), a.frozen, a.updated_at
             FROM attachments a LEFT JOIN blobs b ON b.hash = a.hash
             WHERE a.session_id = ?1 AND (?2 IS NULL OR a.kind = ?2) ORDER BY a.kind, a.key",
        )?;
        let rows = stmt.query_map(params![s.id, kind], info_from_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Removes an attachment. Errors if it is frozen or missing.
    pub fn remove_attachment(
        &self,
        name: &str,
        kind: &str,
        key: &str,
        expected_rev: Option<i64>,
    ) -> Result<i64> {
        let tx = self.tx()?;
        let s = attachable(&tx, name, expected_rev)?;
        match frozen_flag(&tx, s.id, kind, key)? {
            None => {
                return Err(SessionError::NoSuchAttachment {
                    kind: kind.into(),
                    key: key.into(),
                });
            }
            Some(true) => {
                return Err(SessionError::AttachmentFrozen {
                    kind: kind.into(),
                    key: key.into(),
                });
            }
            Some(false) => {}
        }
        tx.execute(
            "DELETE FROM attachments WHERE session_id = ?1 AND kind = ?2 AND key = ?3",
            params![s.id, kind, key],
        )?;
        let rev = bump(&tx, s.id)?;
        tx.commit()?;
        Ok(rev)
    }

    /// Freezes or unfreezes an attachment.
    pub fn set_attachment_frozen(
        &self,
        name: &str,
        kind: &str,
        key: &str,
        frozen: bool,
        expected_rev: Option<i64>,
    ) -> Result<i64> {
        let tx = self.tx()?;
        let s = attachable(&tx, name, expected_rev)?;
        let n = tx.execute(
            "UPDATE attachments SET frozen = ?4 WHERE session_id = ?1 AND kind = ?2 AND key = ?3",
            params![s.id, kind, key, frozen],
        )?;
        if n == 0 {
            return Err(SessionError::NoSuchAttachment {
                kind: kind.into(),
                key: key.into(),
            });
        }
        let rev = bump(&tx, s.id)?;
        tx.commit()?;
        Ok(rev)
    }

    /// Copies `(kind, from_key)` to `(kind, to_key)` in the same session,
    /// optionally frozen: "snapshot the current state as `checkpoint-1`".
    /// Errors if the target exists and is frozen.
    pub fn copy_attachment(
        &self,
        name: &str,
        kind: &str,
        from_key: &str,
        to_key: &str,
        freeze: bool,
        expected_rev: Option<i64>,
    ) -> Result<i64> {
        let tx = self.tx()?;
        let s = attachable(&tx, name, expected_rev)?;
        let src =
            info(&tx, s.id, kind, from_key)?.ok_or_else(|| SessionError::NoSuchAttachment {
                kind: kind.into(),
                key: from_key.into(),
            })?;
        if frozen_flag(&tx, s.id, kind, to_key)? == Some(true) {
            return Err(SessionError::AttachmentFrozen {
                kind: kind.into(),
                key: to_key.into(),
            });
        }
        let rev = bump(&tx, s.id)?;
        tx.execute(
            "INSERT OR REPLACE INTO attachments (session_id, kind, key, rev, hash, frozen, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![s.id, kind, to_key, rev, src.hash, freeze, now()],
        )?;
        tx.commit()?;
        Ok(rev)
    }

    // ----- state convenience ---------------------------------------------

    pub fn put_state(&self, name: &str, key: &str, value: &[u8]) -> Result<i64> {
        self.put_attachment(name, STATE_KIND, key, value, None)
    }

    pub fn get_state(&self, name: &str, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.get_attachment(name, STATE_KIND, key)?.map(|a| a.value))
    }

    pub fn list_states(&self, name: &str) -> Result<Vec<AttachmentInfo>> {
        self.list_attachments(name, Some(STATE_KIND))
    }

    pub fn freeze_state(&self, name: &str, key: &str) -> Result<i64> {
        self.set_attachment_frozen(name, STATE_KIND, key, true, None)
    }

    /// Saves the state under `from_key` as a frozen `to_key`, for replay.
    pub fn snapshot_state(&self, name: &str, from_key: &str, to_key: &str) -> Result<i64> {
        self.copy_attachment(name, STATE_KIND, from_key, to_key, true, None)
    }
}

/// The session row, checked not abandoned and at `expected_rev`.
fn attachable(conn: &Connection, name: &str, expected_rev: Option<i64>) -> Result<Row> {
    let s = row(conn, name)?;
    if s.status == SessionStatus::Abandoned {
        return Err(SessionError::NotOpen {
            session: name.into(),
            status: s.status.as_str().into(),
        });
    }
    check_rev(&s, expected_rev)?;
    Ok(s)
}

fn frozen_flag(conn: &Connection, id: i64, kind: &str, key: &str) -> Result<Option<bool>> {
    Ok(conn
        .query_row(
            "SELECT frozen FROM attachments WHERE session_id = ?1 AND kind = ?2 AND key = ?3",
            params![id, kind, key],
            |r| r.get(0),
        )
        .optional()?)
}

fn info(conn: &Connection, id: i64, kind: &str, key: &str) -> Result<Option<AttachmentInfo>> {
    Ok(conn
        .query_row(
            "SELECT a.kind, a.key, a.rev, a.hash, COALESCE(b.size, 0), a.frozen, a.updated_at
             FROM attachments a LEFT JOIN blobs b ON b.hash = a.hash
             WHERE a.session_id = ?1 AND a.kind = ?2 AND a.key = ?3",
            params![id, kind, key],
            info_from_row,
        )
        .optional()?)
}

fn info_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AttachmentInfo> {
    Ok(AttachmentInfo {
        kind: r.get(0)?,
        key: r.get(1)?,
        rev: r.get(2)?,
        hash: r.get(3)?,
        size: r.get(4)?,
        frozen: r.get(5)?,
        updated_at: r.get(6)?,
    })
}
