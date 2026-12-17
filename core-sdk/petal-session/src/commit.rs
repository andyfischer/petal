//! Status, commit, rebase and materialize: where a session meets the disk.
//!
//! Each overlay file is in one of four states, from its base (disk at first
//! touch, or the freeze snapshot), the disk now and the session's content:
//!
//! | state | condition | commit does |
//! |---|---|---|
//! | clean | disk = base | writes the session's version |
//! | already applied | disk = session | nothing |
//! | stale | disk moved, and the three-way merge resolves | writes the merge |
//! | conflict | disk moved, and the merge does not resolve | stops the commit |
//!
//! Commit is all-or-nothing: a preflight decides every file before the
//! first write, a conflict or a failed gate writes nothing, and a disk file
//! that moves during the write rolls every written file back. Files are
//! written temp-file-then-rename. Petal never calls git: the agent stages
//! the paths [`CommitReport::written`] lists and commits them itself.

use std::fs;
use std::path::Path;

use rusqlite::{OptionalExtension, params};

use crate::error::{Result, SessionError};
use crate::merge::merge_file;
use crate::store::{
    self, EditReason, OverlayEntry, SessionStore, bump, disk_bytes, get_blob, hash_bytes, log_edit,
    overlay_entries, put_blob, row, writable,
};

/// A commit lock older than this is taken over: its holder crashed.
const LOCK_STALE_SECS: i64 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Clean,
    AlreadyApplied,
    Stale,
    Conflict,
}

impl FileState {
    pub fn as_str(self) -> &'static str {
        match self {
            FileState::Clean => "clean",
            FileState::AlreadyApplied => "already-applied",
            FileState::Stale => "stale",
            FileState::Conflict => "conflict",
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileStatus {
    pub path: String,
    pub state: FileState,
    pub base_hash: Option<String>,
    pub disk_hash: Option<String>,
    /// `None`: the session deletes the file.
    pub session_hash: Option<String>,
    /// For a conflict, why it does not merge.
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StatusReport {
    pub session: String,
    pub rev: i64,
    pub files: Vec<FileStatus>,
}

impl StatusReport {
    pub fn conflicts(&self) -> Vec<&FileStatus> {
        self.files
            .iter()
            .filter(|f| f.state == FileState::Conflict)
            .collect()
    }

    /// Files whose base moved on disk (stale or conflicting).
    pub fn stale(&self) -> Vec<&FileStatus> {
        self.files
            .iter()
            .filter(|f| matches!(f.state, FileState::Stale | FileState::Conflict))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanAction {
    Write(Vec<u8>),
    Remove,
    /// Disk already has the result.
    Skip,
}

impl PlanAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            PlanAction::Write(_) => "write",
            PlanAction::Remove => "remove",
            PlanAction::Skip => "skip",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlannedFile {
    pub path: String,
    pub state: FileState,
    pub action: PlanAction,
    /// Disk at preflight; the write checks it has not moved.
    pub disk_hash: Option<String>,
    /// Disk after the commit (`None`: removed).
    pub result_hash: Option<String>,
    /// The session's content the plan was made from (`None`: it deletes
    /// the file). An edit that lands while the commit runs changes it.
    pub session_hash: Option<String>,
}

/// What a commit would do, decided without writing anything.
#[derive(Debug, Clone)]
pub struct CommitPlan {
    pub session: String,
    pub rev: i64,
    pub files: Vec<PlannedFile>,
    /// `(path, why)` for each file that does not merge.
    pub conflicts: Vec<(String, String)>,
}

impl CommitPlan {
    /// The content a planned path will have on disk after the commit, for a
    /// gate that compiles the merged result through an overlay: `Some(None)`
    /// is removed, `None` is not part of the commit (read disk).
    pub fn result_for(&self, path: &str) -> Option<Option<&[u8]>> {
        let f = self.files.iter().find(|f| f.path == path)?;
        Some(match &f.action {
            PlanAction::Write(b) => Some(b.as_slice()),
            PlanAction::Remove => None,
            PlanAction::Skip => return None,
        })
    }
}

/// The commit gate: compile + lint (+ tests) of the merged result, supplied
/// by the CLI. `Err` stops the commit before any write.
pub type CommitGate<'a> = &'a dyn Fn(&CommitPlan) -> std::result::Result<(), String>;

#[derive(Default)]
pub struct CommitOptions<'a> {
    /// Commit only these paths (project-relative or absolute); the session
    /// stays open with the rest.
    pub only: Option<Vec<String>>,
    /// Preflight and gate only.
    pub dry_run: bool,
    pub expected_rev: Option<i64>,
    pub gate: Option<CommitGate<'a>>,
}

#[derive(Debug, Clone)]
pub struct CommitReport {
    pub plan: CommitPlan,
    /// Paths written (created or changed) on disk, for the agent to stage.
    pub written: Vec<String>,
    pub removed: Vec<String>,
    pub dry_run: bool,
    /// The session is still open: `--only`, or the session was edited
    /// while its files were being written (those edits stay in it).
    pub partial: bool,
    pub rev: i64,
}

#[derive(Debug, Clone, Default)]
pub struct RebaseReport {
    /// Merged onto the current disk.
    pub rebased: Vec<String>,
    /// Disk already had the session's content; the base moved up to it.
    pub applied: Vec<String>,
    /// `(path, why)`: left as they were, still stale.
    pub conflicts: Vec<(String, String)>,
    pub rev: i64,
}

#[derive(Debug, Clone, Default)]
pub struct MaterializeReport {
    pub files: usize,
    pub bytes: u64,
}

impl SessionStore {
    pub fn status(&self, name: &str) -> Result<StatusReport> {
        let s = row(&self.conn, name)?;
        let mut files = Vec::new();
        for e in overlay_entries(&self.conn, s.id)? {
            let Classified {
                state,
                disk_hash,
                detail,
                ..
            } = self.classify(&e)?;
            files.push(FileStatus {
                path: e.path,
                state,
                base_hash: e.base_hash,
                disk_hash,
                session_hash: e.hash,
                detail,
            });
        }
        Ok(StatusReport {
            session: s.name,
            rev: s.rev,
            files,
        })
    }

    /// One overlay file against disk.
    fn classify(&self, e: &OverlayEntry) -> Result<Classified> {
        let disk = disk_bytes(&self.root, &e.path)?;
        let disk_hash = disk.as_deref().map(hash_bytes);
        let session = e
            .hash
            .as_deref()
            .map(|h| get_blob(&self.conn, h))
            .transpose()?;
        if disk_hash == e.hash {
            return Ok(Classified {
                state: FileState::AlreadyApplied,
                disk_hash,
                merged: Some(session),
                detail: None,
            });
        }
        if disk_hash == e.base_hash {
            return Ok(Classified {
                state: FileState::Clean,
                disk_hash,
                merged: Some(session),
                detail: None,
            });
        }
        let base = e
            .base_hash
            .as_deref()
            .map(|h| get_blob(&self.conn, h))
            .transpose()?;
        match merge_file(
            self.merge.as_ref(),
            &e.path,
            base.as_deref(),
            disk.as_deref(),
            session.as_deref(),
        ) {
            Ok(merged) => Ok(Classified {
                state: FileState::Stale,
                disk_hash,
                merged: Some(merged),
                detail: None,
            }),
            Err(why) => Ok(Classified {
                state: FileState::Conflict,
                disk_hash,
                merged: None,
                detail: Some(why),
            }),
        }
    }

    /// Decides every file of a commit, writing nothing.
    pub fn preflight(&self, name: &str, only: Option<&[String]>) -> Result<CommitPlan> {
        let s = row(&self.conn, name)?;
        let only: Option<Vec<String>> = only
            .map(|o| o.iter().map(|p| self.root.rel(p)).collect::<Result<_>>())
            .transpose()?;
        let mut plan = CommitPlan {
            session: s.name,
            rev: s.rev,
            files: Vec::new(),
            conflicts: Vec::new(),
        };
        for e in overlay_entries(&self.conn, s.id)? {
            if only.as_ref().is_some_and(|o| !o.contains(&e.path)) {
                continue;
            }
            let Classified {
                state,
                disk_hash,
                merged,
                detail,
            } = self.classify(&e)?;
            let Some(result) = merged else {
                plan.conflicts
                    .push((e.path.clone(), detail.unwrap_or_default()));
                continue;
            };
            let result_hash = result.as_deref().map(hash_bytes);
            let action = if result_hash == disk_hash {
                PlanAction::Skip
            } else {
                match result {
                    Some(bytes) => PlanAction::Write(bytes),
                    None => PlanAction::Remove,
                }
            };
            plan.files.push(PlannedFile {
                path: e.path,
                state,
                action,
                disk_hash,
                result_hash,
                session_hash: e.hash,
            });
        }
        Ok(plan)
    }

    /// Writes the session to disk (see the module docs). On success a full
    /// commit marks the session committed; `only` leaves it open with the
    /// committed paths now matching disk.
    pub fn commit(&self, name: &str, opts: &CommitOptions<'_>) -> Result<CommitReport> {
        let s = writable(&self.conn, name, opts.expected_rev)?;
        let lock = CommitLock::acquire(self, s.id)?;
        // Again under the lock: another process may have moved the session.
        writable(&self.conn, name, opts.expected_rev)?;
        let plan = self.preflight(name, opts.only.as_deref())?;
        if !plan.conflicts.is_empty() {
            return Err(SessionError::Conflicts(
                plan.conflicts.iter().map(|c| c.0.clone()).collect(),
            ));
        }
        if let Some(gate) = opts.gate {
            gate(&plan).map_err(SessionError::GateFailed)?;
            // A gate that runs the tests can outlast LOCK_STALE_SECS, and
            // then another commit may have taken the lock over: write
            // nothing unless it is still ours.
            lock.refresh()?;
        }
        // An edit that landed during the gate is not in the plan; writing
        // the plan and then marking the session committed would drop it.
        let whole = opts.only.is_none();
        if !opts.dry_run && overlay_moved(&self.conn, s.id, &plan, whole)? {
            let now = row(&self.conn, name)?;
            return Err(SessionError::RevMismatch {
                session: now.name,
                expected: plan.rev,
                actual: now.rev,
            });
        }
        let mut partial = !whole;
        if opts.dry_run {
            return Ok(CommitReport {
                rev: plan.rev,
                plan,
                written: vec![],
                removed: vec![],
                dry_run: true,
                partial,
            });
        }

        // Nothing has moved since the preflight?
        for f in &plan.files {
            if f.action != PlanAction::Skip && self.disk_hash(&f.path)? != f.disk_hash {
                return Err(SessionError::DiskMoved(f.path.clone()));
            }
        }
        let mut done: Vec<(&PlannedFile, Option<Vec<u8>>)> = Vec::new();
        let outcome = (|| -> Result<()> {
            for f in &plan.files {
                let before = disk_bytes(&self.root, &f.path)?;
                if before.as_deref().map(hash_bytes) != f.disk_hash {
                    return Err(SessionError::DiskMoved(f.path.clone()));
                }
                match &f.action {
                    PlanAction::Skip => continue,
                    PlanAction::Write(bytes) => write_atomic(&self.root.disk_path(&f.path), bytes)?,
                    PlanAction::Remove => fs::remove_file(self.root.disk_path(&f.path))?,
                }
                done.push((f, before));
            }
            // Re-check: did anything move while we wrote?
            for (f, _) in &done {
                if self.disk_hash(&f.path)? != f.result_hash {
                    return Err(SessionError::DiskMoved(f.path.clone()));
                }
            }
            Ok(())
        })();
        if let Err(e) = outcome {
            self.roll_back(&done);
            return Err(e);
        }

        let tx = self.tx()?;
        let at = store::now();
        let why = EditReason::new("session commit", "committed to disk");
        for f in &plan.files {
            // The session's content becomes what disk has (the merge, for a
            // stale file), and so does its base: committed files are clean.
            let prev: Option<(Option<String>, Option<String>)> = tx
                .query_row(
                    "SELECT hash, base_hash FROM overlay WHERE session_id = ?1 AND path = ?2",
                    params![s.id, f.path],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            // Edited (or undone) while the disk was being written: keep the
            // newer edit and its old base (a later commit merges it onto
            // what this one wrote), and leave the session open for it.
            let Some(prev) = prev.filter(|p| p.0 == f.session_hash) else {
                partial = true;
                tx.execute(
                    "INSERT OR REPLACE INTO commits (session_id, path, disk_hash, at) VALUES (?1, ?2, ?3, ?4)",
                    params![s.id, f.path, f.result_hash, at],
                )?;
                continue;
            };
            match &f.action {
                PlanAction::Write(bytes) => {
                    put_blob(&tx, bytes)?;
                }
                // The disk already had the result (a stale file whose merge
                // is the disk's content). The overlay now names that
                // content, so store it: nothing else may have.
                PlanAction::Skip => {
                    if let Some(bytes) = disk_bytes(&self.root, &f.path)?
                        && Some(hash_bytes(&bytes)) == f.result_hash
                    {
                        put_blob(&tx, &bytes)?;
                    }
                }
                PlanAction::Remove => {}
            }
            tx.execute(
                "UPDATE overlay SET hash = ?3, base_hash = ?3 WHERE session_id = ?1 AND path = ?2",
                params![s.id, f.path, f.result_hash],
            )?;
            if prev.0 != f.result_hash || prev.1 != f.result_hash {
                log_edit(
                    &tx,
                    s.id,
                    &f.path,
                    &prev.0,
                    &f.result_hash,
                    false,
                    &prev.1,
                    &f.result_hash,
                    &why,
                )?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO commits (session_id, path, disk_hash, at) VALUES (?1, ?2, ?3, ?4)",
                params![s.id, f.path, f.result_hash, at],
            )?;
        }
        // Same check for the moment of the write: a file edited since keeps
        // the session open (above); so does one added since.
        if whole && overlay_moved_beyond(&tx, s.id, &plan)? {
            partial = true;
        }
        if !partial {
            tx.execute(
                "UPDATE sessions SET status = 'committed', ended_at = ?2 WHERE id = ?1",
                params![s.id, at],
            )?;
        }
        let rev = bump(&tx, s.id)?;
        tx.commit()?;

        let mut written = Vec::new();
        let mut removed = Vec::new();
        for f in &plan.files {
            match f.action {
                PlanAction::Write(_) => written.push(f.path.clone()),
                PlanAction::Remove => removed.push(f.path.clone()),
                PlanAction::Skip => {}
            }
        }
        Ok(CommitReport {
            plan,
            written,
            removed,
            dry_run: false,
            partial,
            rev,
        })
    }

    /// Puts back every file a failed commit wrote, unless someone else has
    /// changed it since (then theirs stays).
    fn roll_back(&self, done: &[(&PlannedFile, Option<Vec<u8>>)]) {
        for (f, before) in done.iter().rev() {
            let Ok(now) = self.disk_hash(&f.path) else {
                continue;
            };
            if now != f.result_hash {
                continue;
            }
            let p = self.root.disk_path(&f.path);
            let _ = match before {
                Some(bytes) => write_atomic(&p, bytes),
                None => fs::remove_file(&p).map_err(Into::into),
            };
        }
    }

    fn disk_hash(&self, rel: &str) -> Result<Option<String>> {
        Ok(disk_bytes(&self.root, rel)?.as_deref().map(hash_bytes))
    }

    /// Moves stale files onto the current disk: each gets the three-way
    /// merge as its content and the disk as its new base. Files that do not
    /// merge stay as they were and are reported.
    pub fn rebase(&self, name: &str, expected_rev: Option<i64>) -> Result<RebaseReport> {
        let tx = self.tx()?;
        let s = writable(&tx, name, expected_rev)?;
        let mut report = RebaseReport {
            rev: s.rev,
            ..Default::default()
        };
        let why = EditReason::new("session rebase", "rebased onto disk");
        for e in overlay_entries(&tx, s.id)? {
            let Classified {
                state,
                disk_hash,
                merged,
                detail,
            } = self.classify(&e)?;
            let new_hash = match state {
                FileState::Clean => continue,
                FileState::Conflict => {
                    report.conflicts.push((e.path, detail.unwrap_or_default()));
                    continue;
                }
                FileState::AlreadyApplied => {
                    report.applied.push(e.path.clone());
                    e.hash.clone()
                }
                FileState::Stale => {
                    report.rebased.push(e.path.clone());
                    merged.flatten().map(|b| put_blob(&tx, &b)).transpose()?
                }
            };
            // The new base is the disk content, stored for later merges.
            if let Some(bytes) = disk_bytes(&self.root, &e.path)? {
                put_blob(&tx, &bytes)?;
            }
            tx.execute(
                "UPDATE overlay SET hash = ?3, base_hash = ?4 WHERE session_id = ?1 AND path = ?2",
                params![s.id, e.path, new_hash, disk_hash],
            )?;
            log_edit(
                &tx,
                s.id,
                &e.path,
                &e.hash,
                &new_hash,
                false,
                &e.base_hash,
                &disk_hash,
                &why,
            )?;
        }
        if !report.rebased.is_empty() || !report.applied.is_empty() {
            report.rev = bump(&tx, s.id)?;
        }
        tx.commit()?;
        Ok(report)
    }

    /// Writes the session's whole view (see [`SessionStore::view_files`])
    /// under `to_dir`, for tools that only read real files (cargo, a
    /// browser). `to_dir` must be outside the project (or under its
    /// `.petal/`): materializing into `src/` would write the view's
    /// `main.ptl` over the disk's `src/main.ptl`.
    pub fn materialize(&self, name: &str, to_dir: impl AsRef<Path>) -> Result<MaterializeReport> {
        let to_dir = to_dir.as_ref();
        if let Ok(rel) = self.root.rel_dir(to_dir)
            && rel.split('/').next() != Some(crate::paths::PETAL_DIR)
        {
            return Err(SessionError::Config(format!(
                "materialize needs a directory outside the project ({} is inside it, and the \
                 copy would overwrite its files)",
                to_dir.display()
            )));
        }
        let s = row(&self.conn, name)?;
        let mut report = MaterializeReport::default();
        for rel in self.view_files(name)? {
            let Some(bytes) = self.read_resolved(&self.conn, &s, &rel)? else {
                continue;
            };
            let dest = to_dir.join(&rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&dest, &bytes)?;
            report.files += 1;
            report.bytes += bytes.len() as u64;
        }
        Ok(report)
    }
}

/// Whether the session's overlay differs from what `plan` was made from:
/// a planned file edited, undone or removed from the overlay, or (`whole`,
/// a commit of every file) a file added to it.
fn overlay_moved(
    conn: &rusqlite::Connection,
    session_id: i64,
    plan: &CommitPlan,
    whole: bool,
) -> Result<bool> {
    let now = overlay_entries(conn, session_id)?;
    for f in &plan.files {
        if !now
            .iter()
            .any(|e| e.path == f.path && e.hash == f.session_hash)
        {
            return Ok(true);
        }
    }
    Ok(whole && overlay_moved_beyond(conn, session_id, plan)?)
}

/// Whether the overlay holds a file `plan` does not.
fn overlay_moved_beyond(
    conn: &rusqlite::Connection,
    session_id: i64,
    plan: &CommitPlan,
) -> Result<bool> {
    Ok(overlay_entries(conn, session_id)?
        .iter()
        .any(|e| !plan.files.iter().any(|f| f.path == e.path)))
}

/// One overlay file against disk: its state, the disk hash, and the merge
/// (the content disk should get; inner `None` = remove), `None` when it
/// conflicts, with `detail` saying why.
struct Classified {
    state: FileState,
    disk_hash: Option<String>,
    merged: Option<Option<Vec<u8>>>,
    detail: Option<String>,
}

/// The project-wide commit lock: one commit writes the disk at a time. It
/// is not re-entrant, not even for the same session: two processes
/// committing one session at once (an agent retrying) would otherwise both
/// write, and the one that then saw the disk move would roll back files the
/// other had committed. The holder is identified by session and acquisition
/// time, so a holder whose stale lock was taken over can tell.
struct CommitLock<'a> {
    store: &'a SessionStore,
    session_id: i64,
    acquired_at: std::cell::Cell<i64>,
}

impl<'a> CommitLock<'a> {
    fn acquire(store: &'a SessionStore, session_id: i64) -> Result<Self> {
        let tx = store.tx()?;
        let held: Option<(i64, i64, String)> = tx
            .query_row(
                "SELECT l.session_id, l.acquired_at, COALESCE(s.name, '?')
                 FROM commit_lock l LEFT JOIN sessions s ON s.id = l.session_id WHERE l.id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        let now = store::now();
        if let Some((_, at, holder_name)) = held
            && now - at < LOCK_STALE_SECS
        {
            return Err(SessionError::Locked {
                holder: holder_name,
            });
        }
        tx.execute(
            "INSERT OR REPLACE INTO commit_lock (id, session_id, acquired_at) VALUES (1, ?1, ?2)",
            params![session_id, now],
        )?;
        tx.commit()?;
        Ok(CommitLock {
            store,
            session_id,
            acquired_at: std::cell::Cell::new(now),
        })
    }

    /// Renews the lock, or fails with [`SessionError::Locked`] if another
    /// commit took it over as stale meanwhile.
    fn refresh(&self) -> Result<()> {
        let now = store::now();
        let renewed = self.store.conn.execute(
            "UPDATE commit_lock SET acquired_at = ?3 WHERE id = 1 AND session_id = ?1 AND acquired_at = ?2",
            params![self.session_id, self.acquired_at.get(), now],
        )?;
        if renewed == 0 {
            let holder: String = self
                .store
                .conn
                .query_row(
                    "SELECT COALESCE(s.name, '?') FROM commit_lock l
                     LEFT JOIN sessions s ON s.id = l.session_id WHERE l.id = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or_else(|_| "another commit".into());
            return Err(SessionError::Locked { holder });
        }
        self.acquired_at.set(now);
        Ok(())
    }
}

impl Drop for CommitLock<'_> {
    fn drop(&mut self) {
        let _ = self.store.conn.execute(
            "DELETE FROM commit_lock WHERE id = 1 AND session_id = ?1 AND acquired_at = ?2",
            params![self.session_id, self.acquired_at.get()],
        );
    }
}

/// Writes `bytes` to `path` through a temp file in the same directory and a
/// rename, keeping an existing file's permissions.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.petal-session-{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    if let Ok(meta) = fs::metadata(path) {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}
