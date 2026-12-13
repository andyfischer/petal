//! Garbage collection of session content.
//!
//! Small records are kept forever: session rows, the edit log (what an agent
//! explored and why) and each finished session's latest impact report. What
//! goes is content: once a committed or abandoned session has been finished
//! for [`GcPolicy::blob_days`] days, its overlay, freeze snapshot and other
//! attachments are dropped, and then every blob nothing references is
//! deleted. Open sessions are never touched, however old: the content their
//! edit log names stays too, so `undo` still works.
//!
//! The policy comes from the `[sessions]` table of `petal.toml`:
//!
//! ```toml
//! [sessions]
//! gc_blob_days = 14                 # 0 sweeps finished sessions at once
//! gc_sweep_unreferenced = true      # delete blobs nothing references
//! gc_keep_kinds = ["impact-report"] # attachment kinds kept (latest per kind)
//! ```
//!
//! Other keys in the table belong to other parts of the CLI and are ignored
//! here.

use rusqlite::params;

use crate::attach::IMPACT_REPORT_KIND;
use crate::error::{Result, SessionError};
use crate::store::{SessionStore, now};

const DAY: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GcPolicy {
    /// Days after a session is committed or abandoned before its content is
    /// swept.
    pub blob_days: u32,
    /// Delete blobs no overlay, snapshot or attachment references.
    pub sweep_unreferenced: bool,
    /// Attachment kinds a sweep keeps: the most recently updated attachment
    /// of each such kind survives per session.
    pub keep_kinds: Vec<String>,
}

impl Default for GcPolicy {
    fn default() -> Self {
        GcPolicy {
            blob_days: 14,
            sweep_unreferenced: true,
            keep_kinds: vec![IMPACT_REPORT_KIND.to_string()],
        }
    }
}

impl GcPolicy {
    /// The policy from the text of a `petal.toml`: defaults overridden by
    /// its `[sessions]` table, if any.
    pub fn from_petal_toml(text: &str) -> Result<Self> {
        let doc: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| SessionError::Config(e.to_string()))?;
        let mut policy = GcPolicy::default();
        if let Some(v) = doc.get("sessions") {
            let table = v
                .as_table()
                .ok_or_else(|| SessionError::Config("`sessions` must be a table".into()))?;
            policy.apply_table(table)?;
        }
        Ok(policy)
    }

    /// Overrides fields from an already-parsed `[sessions]` table.
    pub fn apply_table(&mut self, table: &toml::Table) -> Result<()> {
        if let Some(v) = table.get("gc_blob_days") {
            let days = v
                .as_integer()
                .filter(|d| *d >= 0 && *d <= u32::MAX as i64)
                .ok_or_else(|| {
                    SessionError::Config(
                        "gc_blob_days must be a whole number of days, 0 or more".into(),
                    )
                })?;
            self.blob_days = days as u32;
        }
        if let Some(v) = table.get("gc_sweep_unreferenced") {
            self.sweep_unreferenced = v.as_bool().ok_or_else(|| {
                SessionError::Config("gc_sweep_unreferenced must be true or false".into())
            })?;
        }
        if let Some(v) = table.get("gc_keep_kinds") {
            let bad = || SessionError::Config("gc_keep_kinds must be a list of strings".into());
            self.keep_kinds = v
                .as_array()
                .ok_or_else(bad)?
                .iter()
                .map(|k| k.as_str().map(str::to_string).ok_or_else(bad))
                .collect::<Result<_>>()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    /// Finished sessions whose content this run dropped.
    pub sessions_swept: Vec<String>,
    pub blobs_deleted: usize,
    pub bytes_freed: u64,
}

impl SessionStore {
    pub fn gc(&self, policy: &GcPolicy) -> Result<GcReport> {
        self.gc_at(policy, now())
    }

    /// [`gc`](Self::gc) as if the time were `now` (seconds since the epoch).
    pub fn gc_at(&self, policy: &GcPolicy, now: i64) -> Result<GcReport> {
        let tx = self.tx()?;
        let cutoff = now - policy.blob_days as i64 * DAY;
        let expired: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, name FROM sessions WHERE status IN ('committed', 'abandoned')
                 AND swept_at IS NULL AND COALESCE(ended_at, updated_at) <= ?1 ORDER BY id",
            )?;
            let rows = stmt.query_map([cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let mut report = GcReport::default();
        for (id, name) in expired {
            tx.execute("DELETE FROM overlay WHERE session_id = ?1", [id])?;
            tx.execute("DELETE FROM frozen WHERE session_id = ?1", [id])?;
            // Every attachment goes but the newest of each kept kind.
            let kept: Vec<String> = policy.keep_kinds.clone();
            tx.execute(
                "DELETE FROM attachments WHERE session_id = ?1 AND NOT (
                     kind IN (SELECT value FROM json_each(?2)) AND key = (
                         SELECT a2.key FROM attachments a2
                         WHERE a2.session_id = ?1 AND a2.kind = attachments.kind
                         ORDER BY a2.updated_at DESC, a2.rev DESC, a2.key DESC LIMIT 1))",
                params![id, json_list(&kept)],
            )?;
            tx.execute(
                "UPDATE sessions SET swept_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            report.sessions_swept.push(name);
        }
        if policy.sweep_unreferenced {
            let (count, bytes): (i64, i64) = tx.query_row(
                &format!("SELECT COUNT(*), COALESCE(SUM(size), 0) FROM blobs WHERE {UNREFERENCED}"),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            tx.execute(&format!("DELETE FROM blobs WHERE {UNREFERENCED}"), [])?;
            report.blobs_deleted = count as usize;
            report.bytes_freed = bytes as u64;
        }
        tx.commit()?;
        Ok(report)
    }
}

/// Blobs nothing still needs. Besides the overlay, snapshots and
/// attachments, the edit log of every session GC has not swept counts: an
/// open session's `undo` puts an earlier edit's content (and base) back, and
/// that content is referenced by nothing else.
const UNREFERENCED: &str = "hash NOT IN (
        SELECT hash FROM overlay WHERE hash IS NOT NULL
        UNION SELECT base_hash FROM overlay WHERE base_hash IS NOT NULL
        UNION SELECT hash FROM frozen
        UNION SELECT hash FROM attachments
        UNION SELECT h FROM (
            SELECT before_hash AS h, session_id FROM edits
            UNION ALL SELECT after_hash, session_id FROM edits
            UNION ALL SELECT prev_base_hash, session_id FROM edits
            UNION ALL SELECT base_hash, session_id FROM edits)
          WHERE h IS NOT NULL
            AND session_id IN (SELECT id FROM sessions WHERE swept_at IS NULL))";

fn json_list(items: &[String]) -> String {
    let quoted: Vec<String> = items
        .iter()
        .map(|s| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect();
    format!("[{}]", quoted.join(","))
}
