//! The session store: sessions, the overlay, the edit log and the merged
//! view a tool reads through.
//!
//! A [`SessionStore`] is one SQLite connection to `<root>/.petal/sessions.db`.
//! Each process (and each thread that wants to write concurrently) opens its
//! own; SQLite's WAL mode gives many readers and one writer, and every
//! mutation is a single `BEGIN IMMEDIATE` transaction that bumps the
//! session's `rev`, so a watcher polling `rev` never sees half a change.
//!
//! Reading a path through a session resolves in three steps:
//!
//! 1. the session's overlay (its own content, or "deleted");
//! 2. for a `--freeze` session, the snapshot taken at start (a path missing
//!    from it does not exist, whatever is on disk now);
//! 3. otherwise the live disk.
//!
//! The first time a session touches a path it records the **base**: what
//! steps 2-3 gave at that moment, stored as a blob. Commit and rebase are a
//! three-way merge of base, disk and session, never a blind overwrite.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::error::{Result, SessionError};
use crate::merge::MergeHook;
use crate::paths::{self, DB_FILE, PETAL_DIR, ProjectRoot};
use crate::schema;
use crate::walk;

/// How long a writer waits for another process's transaction before
/// `SQLITE_BUSY`. Transactions here are short, so a long wait means a stuck
/// process, not contention.
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// Why a change was made, recorded in the edit log. `tool` is the command or
/// agent tool (`session edit`, `fmt`, `migrate`, `hook:Edit`); `reason` is a
/// one-line human reason. `expected_rev`, when set, makes the change fail
/// with [`SessionError::RevMismatch`] unless the session is still at that
/// rev (optimistic concurrency for two processes sharing one session).
/// `author`, when set, is who made the change (a person, an agent, a player);
/// without it the log has none and the session's `owner` stands for it.
/// `meta` is the caller's own JSON for the change (a game's object id and
/// action, say), kept verbatim and never read here.
#[derive(Debug, Clone, Default)]
pub struct EditReason {
    pub tool: String,
    pub reason: String,
    pub expected_rev: Option<i64>,
    pub author: Option<String>,
    pub meta: Option<String>,
}

impl EditReason {
    pub fn new(tool: impl Into<String>, reason: impl Into<String>) -> Self {
        EditReason {
            tool: tool.into(),
            reason: reason.into(),
            expected_rev: None,
            author: None,
            meta: None,
        }
    }

    pub fn by(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    pub fn with_meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    pub fn expecting_rev(mut self, rev: i64) -> Self {
        self.expected_rev = Some(rev);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Open,
    Committed,
    Abandoned,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Open => "open",
            SessionStatus::Committed => "committed",
            SessionStatus::Abandoned => "abandoned",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "committed" => SessionStatus::Committed,
            "abandoned" => SessionStatus::Abandoned,
            _ => SessionStatus::Open,
        }
    }
}

/// Options for [`SessionStore::start`].
#[derive(Debug, Clone, Default)]
pub struct StartOptions {
    /// Free text: what the session is trying ("halve gravity").
    pub purpose: Option<String>,
    /// The agent or tool that owns it.
    pub owner: Option<String>,
    /// Fork from this session: copy its overlay, snapshot and attachments.
    pub from: Option<String>,
    /// Snapshot the whole project so untouched files read from the snapshot,
    /// not live disk. A fork of a frozen session is frozen on the parent's
    /// snapshot whatever this says.
    pub freeze: bool,
    /// Recorded for information. `None` reads `.git/HEAD` (a file read; the
    /// store never runs git).
    pub git_head: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: i64,
    pub name: String,
    pub parent: Option<String>,
    pub status: SessionStatus,
    pub purpose: Option<String>,
    pub owner: Option<String>,
    pub rev: i64,
    pub frozen: bool,
    pub git_head: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub ended_at: Option<i64>,
    /// Overlay rows: paths the session has written or removed. Zero once GC
    /// has swept a finished session (its edit log still lists them).
    pub files_touched: i64,
}

/// One overlay row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayEntry {
    pub path: String,
    /// `None`: the session deleted the path.
    pub hash: Option<String>,
    /// The base at first touch; `None`: the path did not exist.
    pub base_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRecord {
    pub seq: i64,
    pub path: String,
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
    pub tool: Option<String>,
    pub reason: Option<String>,
    pub at: i64,
    pub undone: bool,
    /// Who made it, when the caller said (`EditReason::author`).
    pub author: Option<String>,
    /// The caller's JSON for it (`EditReason::meta`).
    pub meta: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
}

/// The parts of a session row the mutation paths check.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub id: i64,
    pub name: String,
    pub status: SessionStatus,
    pub rev: i64,
    pub frozen: bool,
}

/// Where a path resolved in a session's view.
pub(crate) enum Resolved {
    /// The overlay: `None` = deleted.
    Overlay(Option<String>),
    /// The freeze snapshot: `None` = not in it.
    Frozen(Option<String>),
    Disk,
}

pub struct SessionStore {
    pub(crate) root: ProjectRoot,
    pub(crate) conn: Connection,
    pub(crate) merge: Option<MergeHook>,
}

impl SessionStore {
    /// Opens (creating if needed) `<root>/.petal/sessions.db`. `root` is
    /// used as given; [`crate::find_project_root`] finds it from a working
    /// directory.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = ProjectRoot::new(root.as_ref());
        let dir = root.path().join(PETAL_DIR);
        fs::create_dir_all(&dir)?;
        let mut conn = Connection::open(dir.join(DB_FILE))?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        set_wal(&conn)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        schema::migrate(&mut conn)?;
        Ok(SessionStore {
            root,
            conn,
            merge: None,
        })
    }

    /// Opens the store of the project containing `start`.
    pub fn open_from(start: impl AsRef<Path>) -> Result<Self> {
        Self::open(paths::find_project_root(start.as_ref()))
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    /// The project-relative stored form of `path`.
    pub fn rel(&self, path: impl AsRef<Path>) -> Result<String> {
        self.root.rel(path)
    }

    pub fn schema_version(&self) -> Result<i64> {
        schema::schema_version(&self.conn)
    }

    /// Installs a merge tried before the line merge in commit, rebase and
    /// status (core supplies a CST-aware one). See [`crate::merge`].
    pub fn set_merge_hook(&mut self, hook: MergeHook) {
        self.merge = Some(hook);
    }

    // ----- sessions -------------------------------------------------------

    pub fn start(&self, name: &str, opts: &StartOptions) -> Result<SessionInfo> {
        if name.is_empty() {
            return Err(SessionError::Config("a session needs a name".into()));
        }
        let tx = self.tx()?;
        if tx
            .query_row("SELECT 1 FROM sessions WHERE name = ?1", [name], |_| Ok(()))
            .optional()?
            .is_some()
        {
            return Err(SessionError::SessionExists(name.into()));
        }
        let parent = match &opts.from {
            Some(p) => Some(row(&tx, p)?),
            None => None,
        };
        // GC dropped a swept session's overlay and snapshot: a fork would
        // silently start from nothing (a frozen one from an empty project).
        if let Some(p) = &parent {
            let swept: Option<i64> =
                tx.query_row("SELECT swept_at FROM sessions WHERE id = ?1", [p.id], |r| {
                    r.get(0)
                })?;
            if swept.is_some() {
                return Err(SessionError::Config(format!(
                    "session `{}` was swept by `petal session gc`; its files are gone, so it \
                     cannot be forked",
                    p.name
                )));
            }
        }
        let frozen = opts.freeze || parent.as_ref().is_some_and(|p| p.frozen);
        let git_head = opts
            .git_head
            .clone()
            .or_else(|| read_git_head(self.root.path()));
        let now = now();
        tx.execute(
            "INSERT INTO sessions (name, parent_id, purpose, owner, git_head, frozen, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![name, parent.as_ref().map(|p| p.id), opts.purpose, opts.owner, git_head, frozen, now],
        )?;
        let id = tx.last_insert_rowid();
        if let Some(p) = &parent {
            tx.execute(
                "INSERT INTO overlay (session_id, path, hash, base_hash)
                 SELECT ?1, path, hash, base_hash FROM overlay WHERE session_id = ?2",
                params![id, p.id],
            )?;
            tx.execute(
                "INSERT INTO attachments (session_id, kind, key, rev, hash, frozen, updated_at)
                 SELECT ?1, kind, key, 0, hash, frozen, updated_at FROM attachments WHERE session_id = ?2",
                params![id, p.id],
            )?;
        }
        match &parent {
            Some(p) if p.frozen => {
                tx.execute(
                    "INSERT INTO frozen (session_id, path, hash)
                     SELECT ?1, path, hash FROM frozen WHERE session_id = ?2",
                    params![id, p.id],
                )?;
            }
            _ if frozen => {
                // A fresh snapshot of disk. Files the parent overlays still
                // resolve from the copied overlay, ahead of the snapshot.
                for rel in walk::project_files(self.root.path()) {
                    let Ok(bytes) = fs::read(self.root.disk_path(&rel)) else {
                        continue;
                    };
                    let hash = put_blob(&tx, &bytes)?;
                    tx.execute(
                        "INSERT INTO frozen (session_id, path, hash) VALUES (?1, ?2, ?3)",
                        params![id, rel, hash],
                    )?;
                }
            }
            _ => {}
        }
        tx.commit()?;
        self.get(name)
    }

    pub fn get(&self, name: &str) -> Result<SessionInfo> {
        self.conn
            .query_row(
                &format!("{INFO_SELECT} WHERE s.name = ?1"),
                [name],
                info_from_row,
            )
            .optional()?
            .ok_or_else(|| SessionError::NoSuchSession(name.into()))
    }

    /// Every session, oldest first.
    pub fn list(&self) -> Result<Vec<SessionInfo>> {
        let mut stmt = self.conn.prepare(&format!("{INFO_SELECT} ORDER BY s.id"))?;
        let rows = stmt.query_map([], info_from_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn rev(&self, name: &str) -> Result<i64> {
        Ok(row(&self.conn, name)?.rev)
    }

    /// Marks the session abandoned. Its overlay stays readable until GC.
    pub fn abandon(&self, name: &str, expected_rev: Option<i64>) -> Result<i64> {
        let tx = self.tx()?;
        let s = writable(&tx, name, expected_rev)?;
        tx.execute(
            "UPDATE sessions SET status = 'abandoned', ended_at = ?2 WHERE id = ?1",
            params![s.id, now()],
        )?;
        let rev = bump(&tx, s.id)?;
        tx.commit()?;
        Ok(rev)
    }

    pub fn overlay(&self, name: &str) -> Result<Vec<OverlayEntry>> {
        let s = row(&self.conn, name)?;
        overlay_entries(&self.conn, s.id)
    }

    // ----- reading the view ----------------------------------------------

    /// The file's content in the session's view; `None` if it does not
    /// exist there (or is a directory).
    pub fn read(&self, name: &str, path: impl AsRef<Path>) -> Result<Option<Vec<u8>>> {
        let rel = self.root.rel(path)?;
        let s = row(&self.conn, name)?;
        self.read_resolved(&self.conn, &s, &rel)
    }

    /// [`read`](Self::read) as UTF-8, with a missing file an error.
    pub fn read_string(&self, name: &str, path: impl AsRef<Path>) -> Result<String> {
        let rel = self.root.rel(path.as_ref())?;
        let bytes = self
            .read(name, &rel)?
            .ok_or_else(|| SessionError::NoSuchFile(rel.clone()))?;
        String::from_utf8(bytes).map_err(|_| SessionError::NotText(rel))
    }

    /// The content hash of the file in the view (what a host compares to
    /// tell whether a file changed), `None` if it does not exist.
    pub fn file_hash(&self, name: &str, path: impl AsRef<Path>) -> Result<Option<String>> {
        let rel = self.root.rel(path)?;
        let s = row(&self.conn, name)?;
        Ok(match resolve(&self.conn, &s, &rel)? {
            Resolved::Overlay(h) | Resolved::Frozen(h) => h,
            Resolved::Disk => disk_bytes(&self.root, &rel)?.map(|b| hash_bytes(&b)),
        })
    }

    /// The file as the session's *base* has it: the view with the overlay
    /// taken away, i.e. the freeze snapshot of a frozen session, the disk
    /// otherwise. `None` if it does not exist there. What `petal session
    /// diff` compares the session against.
    pub fn read_base(&self, name: &str, path: impl AsRef<Path>) -> Result<Option<Vec<u8>>> {
        let rel = self.root.rel(path)?;
        let s = row(&self.conn, name)?;
        if s.frozen {
            match frozen_hash(&self.conn, s.id, &rel)? {
                Some(h) => Ok(Some(get_blob(&self.conn, &h)?)),
                None => Ok(None),
            }
        } else {
            disk_bytes(&self.root, &rel)
        }
    }

    /// A stored blob by its hash ([`OverlayEntry::base_hash`], an
    /// attachment's hash); `None` if no such blob is stored (never stored,
    /// or swept by GC).
    pub fn blob(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT content FROM blobs WHERE hash = ?1", [hash], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn is_file(&self, name: &str, path: impl AsRef<Path>) -> Result<bool> {
        let rel = self.root.rel(path)?;
        let s = row(&self.conn, name)?;
        Ok(match resolve(&self.conn, &s, &rel)? {
            Resolved::Overlay(h) | Resolved::Frozen(h) => h.is_some(),
            Resolved::Disk => self.root.disk_path(&rel).is_file(),
        })
    }

    /// Whether `path` is a directory in the view: something live in the
    /// overlay is under it, or the base (snapshot or disk) has it.
    pub fn is_dir(&self, name: &str, path: impl AsRef<Path>) -> Result<bool> {
        let rel = self.root.rel_dir(path)?;
        if rel.is_empty() {
            return Ok(true);
        }
        let s = row(&self.conn, name)?;
        let prefix = format!("{rel}/");
        let in_overlay: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM overlay WHERE session_id = ?1 AND hash IS NOT NULL
                 AND substr(path, 1, length(?2)) = ?2)",
            params![s.id, prefix],
            |r| r.get(0),
        )?;
        if in_overlay {
            return Ok(true);
        }
        // A path the overlay holds as a file is not a directory.
        if let Some(Some(_)) = overlay_row(&self.conn, s.id, &rel)?.map(|e| e.hash) {
            return Ok(false);
        }
        if s.frozen {
            Ok(self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM frozen WHERE session_id = ?1
                     AND substr(path, 1, length(?2)) = ?2)",
                params![s.id, prefix],
                |r| r.get(0),
            )?)
        } else {
            Ok(self.root.disk_path(&rel).is_dir())
        }
    }

    pub fn exists(&self, name: &str, path: impl AsRef<Path>) -> Result<bool> {
        let path = path.as_ref();
        Ok(self.is_file(name, path)? || self.is_dir(name, path)?)
    }

    /// The entries of `dir` in the view, sorted: the base's entries, plus
    /// what the overlay adds, minus the files it deletes. Errors with
    /// [`SessionError::NoSuchFile`] if the directory is not in the view.
    pub fn list_dir(&self, name: &str, dir: impl AsRef<Path>) -> Result<Vec<DirEntry>> {
        let dir_rel = self.root.rel_dir(dir)?;
        let s = row(&self.conn, name)?;
        let mut entries: BTreeMap<String, bool> = BTreeMap::new();
        let mut found = dir_rel.is_empty();
        if s.frozen {
            let prefix = if dir_rel.is_empty() {
                String::new()
            } else {
                format!("{dir_rel}/")
            };
            let mut stmt = self.conn.prepare(
                "SELECT path FROM frozen WHERE session_id = ?1 AND substr(path, 1, length(?2)) = ?2",
            )?;
            let paths = stmt.query_map(params![s.id, prefix], |r| r.get::<_, String>(0))?;
            for p in paths {
                let p = p?;
                if let Some((child, is_dir)) = paths::child_of(&dir_rel, &p) {
                    found = true;
                    *entries.entry(child.to_string()).or_default() |= is_dir;
                }
            }
        } else {
            let disk = self.root.disk_path(&dir_rel);
            if disk.is_dir() {
                found = true;
                for e in fs::read_dir(&disk)? {
                    let e = e?;
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    entries.insert(e.file_name().to_string_lossy().into_owned(), is_dir);
                }
            }
        }
        for e in overlay_entries(&self.conn, s.id)? {
            let Some((child, is_dir)) = paths::child_of(&dir_rel, &e.path) else {
                continue;
            };
            match (&e.hash, is_dir) {
                (Some(_), _) => {
                    found = true;
                    *entries.entry(child.to_string()).or_default() |= is_dir;
                }
                (None, false) => {
                    entries.remove(child);
                }
                (None, true) => {}
            }
        }
        if !found {
            return Err(SessionError::NoSuchFile(dir_rel));
        }
        Ok(entries
            .into_iter()
            .map(|(name, is_dir)| DirEntry { name, is_dir })
            .collect())
    }

    /// Every file in the view (project-relative), sorted. The base is the
    /// snapshot or a walk of disk that skips `.git`, `.petal`, `target`,
    /// `node_modules` and gitignored paths; overlay files are always in.
    pub fn view_files(&self, name: &str) -> Result<Vec<String>> {
        let s = row(&self.conn, name)?;
        let mut files: std::collections::BTreeSet<String> = if s.frozen {
            let mut stmt = self
                .conn
                .prepare("SELECT path FROM frozen WHERE session_id = ?1")?;
            let rows = stmt.query_map([s.id], |r| r.get::<_, String>(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        } else {
            walk::project_files(self.root.path()).into_iter().collect()
        };
        for e in overlay_entries(&self.conn, s.id)? {
            if e.hash.is_some() {
                files.insert(e.path);
            } else {
                files.remove(&e.path);
            }
        }
        Ok(files.into_iter().collect())
    }

    // ----- changing the overlay ------------------------------------------

    /// Writes `content` to `path` in the session. Returns the new rev (the
    /// same rev if the content was already there).
    pub fn write(
        &self,
        name: &str,
        path: impl AsRef<Path>,
        content: impl AsRef<[u8]>,
        why: &EditReason,
    ) -> Result<i64> {
        let content = content.as_ref();
        self.mutate(name, path.as_ref(), why, |_| Ok(Some(content.to_vec())))
    }

    /// Replaces `old` with `new` in the file, the way an agent's exact-match
    /// Edit tool does: `old` must occur exactly once unless `replace_all`.
    pub fn edit(
        &self,
        name: &str,
        path: impl AsRef<Path>,
        old: &str,
        new: &str,
        replace_all: bool,
        why: &EditReason,
    ) -> Result<i64> {
        let rel = self.root.rel(path.as_ref())?;
        self.mutate(name, Path::new(&rel), why, |before| {
            let before = before.ok_or_else(|| SessionError::NoSuchFile(rel.clone()))?;
            let text =
                std::str::from_utf8(before).map_err(|_| SessionError::NotText(rel.clone()))?;
            Ok(Some(
                replace_text(&rel, text, old, new, replace_all)?.into_bytes(),
            ))
        })
    }

    /// Deletes `path` in the session (disk is untouched).
    pub fn remove(&self, name: &str, path: impl AsRef<Path>, why: &EditReason) -> Result<i64> {
        let rel = self.root.rel(path.as_ref())?;
        self.mutate(name, Path::new(&rel), why, |before| match before {
            Some(_) => Ok(None),
            None => Err(SessionError::NoSuchFile(rel.clone())),
        })
    }

    /// One overlay change in one transaction: `change` sees the current
    /// content in the view and returns the new content (`None` = delete).
    fn mutate(
        &self,
        name: &str,
        path: &Path,
        why: &EditReason,
        change: impl FnOnce(Option<&[u8]>) -> Result<Option<Vec<u8>>>,
    ) -> Result<i64> {
        let rel = self.root.rel(path)?;
        if paths::is_reserved(&rel) {
            return Err(SessionError::ReservedPath(rel));
        }
        let tx = self.tx()?;
        let s = writable(&tx, name, why.expected_rev)?;
        let existing = overlay_row(&tx, s.id, &rel)?;
        let (before_hash, base_hash, first_touch) = match &existing {
            Some(e) => (e.hash.clone(), e.base_hash.clone(), false),
            None => {
                let base = self.base_hash(&tx, &s, &rel)?;
                (base.clone(), base, true)
            }
        };
        let before = match &before_hash {
            Some(h) => Some(get_blob(&tx, h)?),
            None => None,
        };
        let after = change(before.as_deref())?;
        let after_hash = match &after {
            Some(bytes) => Some(put_blob(&tx, bytes)?),
            None => None,
        };
        if after_hash == before_hash {
            return Ok(s.rev);
        }
        if first_touch {
            tx.execute(
                "INSERT INTO overlay (session_id, path, hash, base_hash) VALUES (?1, ?2, ?3, ?4)",
                params![s.id, rel, after_hash, base_hash],
            )?;
        } else {
            tx.execute(
                "UPDATE overlay SET hash = ?3 WHERE session_id = ?1 AND path = ?2",
                params![s.id, rel, after_hash],
            )?;
        }
        log_edit(
            &tx,
            s.id,
            &rel,
            &before_hash,
            &after_hash,
            first_touch,
            &base_hash,
            &base_hash,
            why,
        )?;
        let rev = bump(&tx, s.id)?;
        tx.commit()?;
        Ok(rev)
    }

    /// The base of `rel` at first touch: the snapshot's hash in a frozen
    /// session, else the disk content (stored, so a later three-way merge
    /// has it).
    fn base_hash(&self, conn: &Connection, s: &Row, rel: &str) -> Result<Option<String>> {
        if s.frozen {
            return frozen_hash(conn, s.id, rel);
        }
        match disk_bytes(&self.root, rel)? {
            Some(bytes) => Ok(Some(put_blob(conn, &bytes)?)),
            None => Ok(None),
        }
    }

    // ----- the edit log ----------------------------------------------------

    pub fn log(&self, name: &str) -> Result<Vec<EditRecord>> {
        let s = row(&self.conn, name)?;
        let mut stmt = self.conn.prepare(
            "SELECT seq, path, before_hash, after_hash, tool, reason, at, undone, author, meta
             FROM edits WHERE session_id = ?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map([s.id], |r| {
            Ok(EditRecord {
                seq: r.get(0)?,
                path: r.get(1)?,
                before_hash: r.get(2)?,
                after_hash: r.get(3)?,
                tool: r.get(4)?,
                reason: r.get(5)?,
                at: r.get(6)?,
                undone: r.get(7)?,
                author: r.get(8)?,
                meta: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Reverts the last `n` edits that are not already undone, newest
    /// first, in one transaction. The log keeps them, marked undone.
    /// Returns the new rev. Fewer than `n` left undoes what there is.
    pub fn undo(&self, name: &str, n: usize, expected_rev: Option<i64>) -> Result<i64> {
        let tx = self.tx()?;
        let s = writable(&tx, name, expected_rev)?;
        let targets: Vec<UndoTarget> = {
            let mut stmt = tx.prepare(
                "SELECT seq, path, before_hash, first_touch, prev_base_hash FROM edits
                 WHERE session_id = ?1 AND undone = 0 ORDER BY seq DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![s.id, n as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        if targets.is_empty() {
            return Err(SessionError::NothingToUndo);
        }
        for (seq, path, before, first_touch, prev_base) in targets {
            if first_touch {
                tx.execute(
                    "DELETE FROM overlay WHERE session_id = ?1 AND path = ?2",
                    params![s.id, path],
                )?;
            } else {
                tx.execute(
                    "UPDATE overlay SET hash = ?3, base_hash = ?4 WHERE session_id = ?1 AND path = ?2",
                    params![s.id, path, before, prev_base],
                )?;
            }
            tx.execute(
                "UPDATE edits SET undone = 1 WHERE session_id = ?1 AND seq = ?2",
                params![s.id, seq],
            )?;
        }
        let rev = bump(&tx, s.id)?;
        tx.commit()?;
        Ok(rev)
    }

    // ----- shared helpers -------------------------------------------------

    /// A write transaction. `IMMEDIATE` takes the write lock up front, so a
    /// transaction that reads and then writes cannot deadlock against
    /// another process doing the same.
    pub(crate) fn tx(&self) -> Result<Transaction<'_>> {
        Ok(Transaction::new_unchecked(
            &self.conn,
            TransactionBehavior::Immediate,
        )?)
    }

    pub(crate) fn read_resolved(
        &self,
        conn: &Connection,
        s: &Row,
        rel: &str,
    ) -> Result<Option<Vec<u8>>> {
        match resolve(conn, s, rel)? {
            Resolved::Overlay(Some(h)) | Resolved::Frozen(Some(h)) => Ok(Some(get_blob(conn, &h)?)),
            Resolved::Overlay(None) | Resolved::Frozen(None) => Ok(None),
            Resolved::Disk => disk_bytes(&self.root, rel),
        }
    }
}

/// An edit to revert: seq, path, before hash, first touch, previous base.
type UndoTarget = (i64, String, Option<String>, bool, Option<String>);

const INFO_SELECT: &str =
    "SELECT s.id, s.name, p.name, s.status, s.purpose, s.owner, s.rev, s.frozen,
        s.git_head, s.created_at, s.updated_at, s.ended_at,
        (SELECT COUNT(*) FROM overlay o WHERE o.session_id = s.id)
    FROM sessions s LEFT JOIN sessions p ON p.id = s.parent_id";

fn info_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SessionInfo> {
    Ok(SessionInfo {
        id: r.get(0)?,
        name: r.get(1)?,
        parent: r.get(2)?,
        status: SessionStatus::parse(&r.get::<_, String>(3)?),
        purpose: r.get(4)?,
        owner: r.get(5)?,
        rev: r.get(6)?,
        frozen: r.get(7)?,
        git_head: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
        ended_at: r.get(11)?,
        files_touched: r.get(12)?,
    })
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `text` (the content of `path`) with `old` replaced by `new`. `old` must
/// occur exactly once unless `all`.
pub fn replace_text(path: &str, text: &str, old: &str, new: &str, all: bool) -> Result<String> {
    if old.is_empty() {
        return Err(SessionError::EditInvalid(
            "the text to replace is empty".into(),
        ));
    }
    if old == new {
        return Err(SessionError::EditInvalid(
            "the old and new text are the same".into(),
        ));
    }
    match text.matches(old).count() {
        0 => Err(SessionError::EditNotFound { path: path.into() }),
        count if count > 1 && !all => Err(SessionError::EditNotUnique {
            path: path.into(),
            count,
        }),
        _ => Ok(text.replace(old, new)),
    }
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub(crate) fn row(conn: &Connection, name: &str) -> Result<Row> {
    conn.query_row(
        "SELECT id, name, status, rev, frozen FROM sessions WHERE name = ?1",
        [name],
        |r| {
            Ok(Row {
                id: r.get(0)?,
                name: r.get(1)?,
                status: SessionStatus::parse(&r.get::<_, String>(2)?),
                rev: r.get(3)?,
                frozen: r.get(4)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| SessionError::NoSuchSession(name.into()))
}

pub(crate) fn check_rev(s: &Row, expected_rev: Option<i64>) -> Result<()> {
    match expected_rev {
        Some(expected) if expected != s.rev => Err(SessionError::RevMismatch {
            session: s.name.clone(),
            expected,
            actual: s.rev,
        }),
        _ => Ok(()),
    }
}

/// The session row, checked open and at `expected_rev`.
pub(crate) fn writable(conn: &Connection, name: &str, expected_rev: Option<i64>) -> Result<Row> {
    let s = row(conn, name)?;
    if s.status != SessionStatus::Open {
        return Err(SessionError::NotOpen {
            session: name.into(),
            status: s.status.as_str().into(),
        });
    }
    check_rev(&s, expected_rev)?;
    Ok(s)
}

pub(crate) fn bump(conn: &Connection, id: i64) -> Result<i64> {
    Ok(conn.query_row(
        "UPDATE sessions SET rev = rev + 1, updated_at = ?2 WHERE id = ?1 RETURNING rev",
        params![id, now()],
        |r| r.get(0),
    )?)
}

pub(crate) fn put_blob(conn: &Connection, bytes: &[u8]) -> Result<String> {
    let hash = hash_bytes(bytes);
    conn.execute(
        "INSERT OR IGNORE INTO blobs (hash, content, size, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![hash, bytes, bytes.len() as i64, now()],
    )?;
    Ok(hash)
}

pub(crate) fn get_blob(conn: &Connection, hash: &str) -> Result<Vec<u8>> {
    conn.query_row("SELECT content FROM blobs WHERE hash = ?1", [hash], |r| {
        r.get(0)
    })
    .optional()?
    .ok_or_else(|| {
        SessionError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("blob {hash} is gone (swept by session gc)"),
        ))
    })
}

pub(crate) fn overlay_row(conn: &Connection, id: i64, rel: &str) -> Result<Option<OverlayEntry>> {
    Ok(conn
        .query_row(
            "SELECT path, hash, base_hash FROM overlay WHERE session_id = ?1 AND path = ?2",
            params![id, rel],
            |r| {
                Ok(OverlayEntry {
                    path: r.get(0)?,
                    hash: r.get(1)?,
                    base_hash: r.get(2)?,
                })
            },
        )
        .optional()?)
}

pub(crate) fn overlay_entries(conn: &Connection, id: i64) -> Result<Vec<OverlayEntry>> {
    let mut stmt = conn
        .prepare("SELECT path, hash, base_hash FROM overlay WHERE session_id = ?1 ORDER BY path")?;
    let rows = stmt.query_map([id], |r| {
        Ok(OverlayEntry {
            path: r.get(0)?,
            hash: r.get(1)?,
            base_hash: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

fn frozen_hash(conn: &Connection, id: i64, rel: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT hash FROM frozen WHERE session_id = ?1 AND path = ?2",
            params![id, rel],
            |r| r.get(0),
        )
        .optional()?)
}

pub(crate) fn resolve(conn: &Connection, s: &Row, rel: &str) -> Result<Resolved> {
    if let Some(e) = overlay_row(conn, s.id, rel)? {
        return Ok(Resolved::Overlay(e.hash));
    }
    if s.frozen {
        return Ok(Resolved::Frozen(frozen_hash(conn, s.id, rel)?));
    }
    Ok(Resolved::Disk)
}

/// The disk file's bytes, `None` if it is missing or not a file.
pub(crate) fn disk_bytes(root: &ProjectRoot, rel: &str) -> Result<Option<Vec<u8>>> {
    let p = root.disk_path(rel);
    match fs::read(&p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) if p.is_dir() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn log_edit(
    conn: &Connection,
    id: i64,
    rel: &str,
    before: &Option<String>,
    after: &Option<String>,
    first_touch: bool,
    prev_base: &Option<String>,
    base: &Option<String>,
    why: &EditReason,
) -> Result<()> {
    conn.execute(
        "INSERT INTO edits (session_id, seq, path, before_hash, after_hash, first_touch,
             prev_base_hash, base_hash, tool, reason, at, author, meta)
         VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM edits WHERE session_id = ?1),
             ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            id,
            rel,
            before,
            after,
            first_touch,
            prev_base,
            base,
            why.tool,
            why.reason,
            now(),
            why.author,
            why.meta
        ],
    )?;
    Ok(())
}

/// `.git/HEAD` resolved to a commit hash by reading files: the store never
/// runs git. `None` outside a repo or for anything unusual (worktrees,
/// packed refs that don't list the branch).
fn read_git_head(root: &Path) -> Option<String> {
    let git = root.join(".git");
    let head = fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(r) = head.strip_prefix("ref: ") else {
        return Some(head.to_string());
    };
    if let Ok(h) = fs::read_to_string(git.join(r)) {
        return Some(h.trim().to_string());
    }
    let packed = fs::read_to_string(git.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| {
        let (hash, name) = l.split_once(' ')?;
        (name == r).then(|| hash.to_string())
    })
}

/// Switches `conn` to WAL. On a fresh database several processes opening at
/// once race to change the journal mode, and SQLite answers that race with
/// an immediate `SQLITE_BUSY` without consulting the busy handler, so the
/// change is retried here until [`BUSY_TIMEOUT`].
fn set_wal(conn: &Connection) -> Result<()> {
    let deadline = std::time::Instant::now() + BUSY_TIMEOUT;
    loop {
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return Ok(other?),
        }
    }
}
