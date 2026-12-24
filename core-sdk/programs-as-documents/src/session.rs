//! An open document's source text: the edits an application makes to it,
//! undo and redo, saving, and noticing when another program changed the file.
//!
//! The source text is the single source of truth. Undo and redo keep text
//! snapshots. An edit is committed with an optional *key*: edits with the
//! same key within [`COALESCE_WINDOW`] are one undo step (typing into one
//! field, nudging with the arrow keys). A continuous gesture (a drag) can
//! instead bracket its edits with [`DocumentSession::begin_gesture`] and
//! [`DocumentSession::end_gesture`]: the source follows every step, and the
//! whole gesture is one undo step however long it takes.
//!
//! An edit may also write imported files of the document (a module it
//! imports, `../kit.ptl`): [`DocumentSession::commit_files`]. The session
//! then holds those files' texts too, runs the document with them
//! ([`DocumentSession::files`]), undoes and redoes them with the document's
//! text as one step, and saves them with it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::run::Files;

/// How close together two edits with the same key must be to coalesce.
pub const COALESCE_WINDOW: Duration = Duration::from_millis(1200);

/// How many undo steps a session keeps.
pub const UNDO_LIMIT: usize = 500;

/// One open document. See the [module docs](self).
#[derive(Debug, Clone)]
pub struct DocumentSession {
    path: PathBuf,
    source: String,
    /// The text as last read from or written to disk.
    saved: String,
    saved_mtime: Option<SystemTime>,
    /// The imported files an edit has written into ([`commit_files`](Self::commit_files)),
    /// each with its current text, by path in path order.
    files: Files,
    /// For each of `files`: its text before the session first wrote it
    /// (what an undo step from before then restores), its text as last read
    /// from or written to disk, and that file's modification time then.
    file_disk: Vec<(PathBuf, FileDisk)>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The key and time of the last edit, so a run of edits to one thing is
    /// one undo step.
    last_edit: Option<(String, Instant)>,
    /// The texts when the open gesture began.
    gesture: Option<Snapshot>,
    /// The redo steps when the open gesture began: a cancelled gesture
    /// changed nothing, so they come back.
    gesture_redo: Vec<Snapshot>,
    /// A message for the user about the last thing that happened to the file
    /// (saved, reloaded, changed on disk under unsaved edits).
    pub notice: Option<String>,
}

#[derive(Debug, Clone)]
struct FileDisk {
    original: String,
    saved: String,
    mtime: Option<SystemTime>,
}

/// The texts at one undo step: the document's, and the imported files the
/// session had written by then (a file written later is at its original
/// text in this step).
#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    source: String,
    files: Files,
}

/// A file's modification time, when it has one.
pub fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl DocumentSession {
    /// Read the file at `path` (made absolute when it exists).
    pub fn read(path: &Path) -> Result<DocumentSession, String> {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let source = std::fs::read_to_string(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
        Ok(DocumentSession::new(path, source))
    }

    /// `source` as if read from `path`, which need not exist until the
    /// session is saved.
    pub fn new(path: PathBuf, source: String) -> DocumentSession {
        DocumentSession {
            saved: source.clone(),
            saved_mtime: mtime(&path),
            path,
            source,
            files: Vec::new(),
            file_disk: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            gesture: None,
            gesture_redo: Vec::new(),
            notice: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The current source text.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The imported files the session holds as text (every module an edit
    /// has written into, saved or not), by absolute path: what the
    /// document runs with ([`crate::Runner::with_files`]).
    pub fn files(&self) -> &[(PathBuf, String)] {
        &self.files
    }

    /// The imported files with edits that are not saved.
    pub fn dirty_files(&self) -> Vec<&Path> {
        self.files
            .iter()
            .filter(|(p, t)| self.disk(p).is_none_or(|d| d.saved != *t))
            .map(|(p, _)| p.as_path())
            .collect()
    }

    /// The [`sources_hash`](crate::sources_hash) of the current texts: what
    /// an edit resolved against them is stamped with.
    pub fn hash(&self) -> u64 {
        crate::intent::sources_hash(&self.source, &self.files)
    }

    /// The text (the document's or a module's) has edits that are not saved.
    pub fn dirty(&self) -> bool {
        self.source != self.saved || !self.dirty_files().is_empty()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.gesture.as_ref().is_some_and(|g| *g != self.snapshot())
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn disk(&self, path: &Path) -> Option<&FileDisk> {
        self.file_disk.iter().find(|(p, _)| p == path).map(|(_, d)| d)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { source: self.source.clone(), files: self.files.clone() }
    }

    /// Make `snap` the texts: a file it doesn't hold goes back to its text
    /// from before the session first wrote it.
    fn restore(&mut self, snap: Snapshot) {
        self.source = snap.source;
        let mut files: Files = Vec::new();
        for (p, d) in &self.file_disk {
            let text = snap.files.iter().find(|(q, _)| q == p).map(|(_, t)| t.clone()).unwrap_or_else(|| d.original.clone());
            files.push((p.clone(), text));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        self.files = files;
    }

    /// Make `updated` the source as one edit. `key` coalesces a run of edits
    /// to the same thing into one undo step (see [`COALESCE_WINDOW`]). During
    /// a gesture every commit belongs to the gesture's one step. True when
    /// the source changed.
    pub fn commit(&mut self, updated: String, key: Option<&str>) -> bool {
        let files = self.files.clone();
        self.commit_files(updated, &files, key)
    }

    /// [`commit`](Self::commit) an edit that also writes imported files:
    /// `files` (absolute paths) are laid over the ones the session holds, as
    /// the same undo step. A file written for the first time is read from
    /// disk first, so undo can put it back. True when any text changed.
    pub fn commit_files(&mut self, updated: String, files: &[(PathBuf, String)], key: Option<&str>) -> bool {
        let merged = crate::run::merge_files(&self.files, files);
        if updated == self.source && merged == self.files {
            return false;
        }
        for (p, _) in files {
            if self.disk(p).is_none() {
                let text = std::fs::read_to_string(p).unwrap_or_default();
                let d = FileDisk { original: text.clone(), saved: text, mtime: mtime(p) };
                self.file_disk.push((p.clone(), d));
            }
        }
        if self.gesture.is_none() {
            let now = Instant::now();
            let coalesce = match (&self.last_edit, key) {
                (Some((k, t)), Some(key)) => k == key && now.duration_since(*t) < COALESCE_WINDOW,
                _ => false,
            };
            if !coalesce {
                self.push_undo(self.snapshot());
            }
            self.last_edit = key.map(|k| (k.to_string(), now));
        }
        self.redo.clear();
        self.source = updated;
        self.files = merged;
        true
    }

    /// [`commit_files`](Self::commit_files) with the imported files set to
    /// exactly `files`: a file the session holds that `files` doesn't is put
    /// back to its text from before the session first wrote it. How a host
    /// returns to texts it noted earlier as one step.
    pub fn commit_exact(&mut self, updated: String, files: &[(PathBuf, String)], key: Option<&str>) -> bool {
        let mut all: Files = files.to_vec();
        for (p, d) in &self.file_disk {
            if !all.iter().any(|(q, _)| q == p) {
                all.push((p.clone(), d.original.clone()));
            }
        }
        self.commit_files(updated, &all, key)
    }

    /// Start a continuous gesture: every [`commit`](Self::commit) until
    /// [`end_gesture`](Self::end_gesture) is part of one undo step. A gesture
    /// already open is kept.
    pub fn begin_gesture(&mut self) {
        if self.gesture.is_none() {
            self.gesture = Some(self.snapshot());
            self.gesture_redo = self.redo.clone();
        }
    }

    /// Whether a gesture is open.
    pub fn in_gesture(&self) -> bool {
        self.gesture.is_some()
    }

    /// End the open gesture. True when it changed the source (and so left one
    /// undo step).
    pub fn end_gesture(&mut self) -> bool {
        let Some(base) = self.gesture.take() else { return false };
        self.gesture_redo.clear();
        self.last_edit = None;
        if base == self.snapshot() {
            return false;
        }
        self.push_undo(base);
        true
    }

    /// Abandon the open gesture, putting the source back as it was when the
    /// gesture began. True when that changed the source.
    pub fn cancel_gesture(&mut self) -> bool {
        let Some(base) = self.gesture.take() else { return false };
        let changed = base != self.snapshot();
        self.restore(base);
        self.redo = std::mem::take(&mut self.gesture_redo);
        changed
    }

    fn push_undo(&mut self, snap: Snapshot) {
        self.undo.push(snap);
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
    }

    /// Step back one edit (ending any open gesture first). True when there
    /// was one.
    pub fn undo(&mut self) -> bool {
        self.end_gesture();
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(self.snapshot());
        self.restore(prev);
        self.last_edit = None;
        true
    }

    /// Step forward one undone edit. True when there was one.
    pub fn redo(&mut self) -> bool {
        self.end_gesture();
        let Some(next) = self.redo.pop() else { return false };
        self.push_undo(self.snapshot());
        self.restore(next);
        self.last_edit = None;
        true
    }

    /// Write the source to the session's path, and every imported file
    /// with unsaved edits to its own.
    pub fn save(&mut self) -> Result<(), String> {
        let mut written = Vec::new();
        for (p, text) in &self.files {
            let Some(i) = self.file_disk.iter().position(|(q, _)| q == p) else { continue };
            if self.file_disk[i].1.saved == *text {
                continue;
            }
            std::fs::write(p, text).map_err(|e| format!("could not save {}: {e}", p.display()))?;
            let d = &mut self.file_disk[i].1;
            d.saved = text.clone();
            d.mtime = mtime(p);
            written.push(p.display().to_string());
        }
        if self.source != self.saved || !self.path.exists() || written.is_empty() {
            std::fs::write(&self.path, &self.source)
                .map_err(|e| format!("could not save {}: {e}", self.path.display()))?;
            self.saved = self.source.clone();
            self.saved_mtime = mtime(&self.path);
            written.insert(0, self.path.display().to_string());
        }
        self.notice = Some(format!("Saved {}", written.join(", ")));
        Ok(())
    }

    /// Pick up an edit made to the file, or to an imported file the session
    /// holds, by another program. With no unsaved edits here, the new text
    /// replaces it as an undoable step and this returns true (the host
    /// should run the document again). With unsaved edits, they are kept,
    /// [`notice`](Self::notice) says the file changed, and this returns
    /// false.
    pub fn poll_disk(&mut self) -> bool {
        let mut changed = self.poll_files();
        let now = mtime(&self.path);
        if now.is_none() || now == self.saved_mtime {
            return changed;
        }
        self.saved_mtime = now;
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return changed;
        };
        if text == self.saved {
            return changed;
        }
        if self.source != self.saved || self.gesture.is_some() {
            self.notice = Some("The file changed on disk; you have unsaved changes here".into());
            self.saved = text;
            return changed;
        }
        self.push_undo(self.snapshot());
        self.source = text.clone();
        self.redo.clear();
        self.saved = text;
        self.last_edit = None;
        self.notice = Some("Reloaded the script from disk".into());
        changed = true;
        changed
    }

    /// [`poll_disk`](Self::poll_disk) for the imported files the session holds.
    fn poll_files(&mut self) -> bool {
        let mut changed = false;
        for i in 0..self.file_disk.len() {
            let p = self.file_disk[i].0.clone();
            let now = mtime(&p);
            if now.is_none() || now == self.file_disk[i].1.mtime {
                continue;
            }
            self.file_disk[i].1.mtime = now;
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            if text == self.file_disk[i].1.saved {
                continue;
            }
            let current = self.files.iter().find(|(q, _)| *q == p).map(|(_, t)| t.clone()).unwrap_or_default();
            let dirty = current != self.file_disk[i].1.saved;
            self.file_disk[i].1.saved = text.clone();
            if dirty || self.gesture.is_some() {
                self.notice = Some(format!("{} changed on disk; you have unsaved changes to it here", p.display()));
                continue;
            }
            self.push_undo(self.snapshot());
            self.redo.clear();
            self.last_edit = None;
            if let Some(slot) = self.files.iter_mut().find(|(q, _)| *q == p) {
                slot.1 = text;
            }
            self.notice = Some(format!("Reloaded {} from disk", p.display()));
            changed = true;
        }
        changed
    }
}
