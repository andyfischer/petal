//! [`SessionFs`]: core's [`SourceFs`] over a session in the store, the layer
//! every command reads and writes the project through under `--session`.
//!
//! It is its own crate, not part of `petal-session` or core: core must not
//! link SQLite, and the store knows nothing of Petal. The `petal` binary and
//! Garden link it.
//!
//! Paths arrive as callers spell them (relative to the working directory,
//! as with `std::fs`); the store wants them relative to the project root.
//! A path outside the project (a package in `~/.petal/cache`, a sibling
//! repo, a temp file) is not the session's to hold: reads go to the disk and
//! writes are refused, which is what keeps an exploration from leaking out
//! of its project. The store's own `.petal/` directory reads from the disk
//! too.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use petal::source_fs::{DirEntry, DiskFs, EditReason, FileVersion, SourceFs};
use petal_session::{PETAL_DIR, ProjectRoot, SessionInfo, SessionStatus, SessionStore};

/// One session of one store, as a file layer.
pub struct SessionFs {
    store: Arc<Mutex<SessionStore>>,
    name: String,
    root: ProjectRoot,
}

impl SessionFs {
    pub fn new(store: Arc<Mutex<SessionStore>>, name: &str) -> SessionFs {
        let root = ProjectRoot::new(lock(&store).root());
        SessionFs {
            store,
            name: name.to_string(),
            root,
        }
    }

    fn store(&self) -> MutexGuard<'_, SessionStore> {
        lock(&self.store)
    }

    /// `path` made absolute against the working directory, if it is inside
    /// the project (the root itself included) and not under `.petal/`.
    fn inside(&self, path: &Path) -> Option<PathBuf> {
        let abs = absolute(path);
        let rel = self.root.rel_dir(&abs).ok()?;
        if rel == PETAL_DIR || rel.starts_with(&format!("{PETAL_DIR}/")) {
            return None;
        }
        Some(abs)
    }
}

/// The store, for one call. A panic elsewhere does not poison it: every change
/// is one transaction.
pub fn lock(store: &Mutex<SessionStore>) -> MutexGuard<'_, SessionStore> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

/// `path` against the working directory.
pub fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn reason(why: &EditReason) -> petal_session::EditReason {
    petal_session::EditReason::new(why.tool.clone(), why.reason.clone())
}

impl SourceFs for SessionFs {
    fn read_bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        let Some(abs) = self.inside(path) else {
            return DiskFs.read_bytes(path);
        };
        match self.store().read(&self.name, &abs)? {
            Some(bytes) => Ok(bytes),
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "{} does not exist in session `{}`",
                    path.display(),
                    self.name
                ),
            )),
        }
    }

    fn is_file(&self, path: &Path) -> bool {
        match self.inside(path) {
            Some(abs) => self.store().is_file(&self.name, &abs).unwrap_or(false),
            None => DiskFs.is_file(path),
        }
    }

    fn is_dir(&self, path: &Path) -> bool {
        match self.inside(path) {
            Some(abs) => self.store().is_dir(&self.name, &abs).unwrap_or(false),
            None => DiskFs.is_dir(path),
        }
    }

    fn list_dir(&self, dir: &Path) -> io::Result<Vec<DirEntry>> {
        let Some(abs) = self.inside(dir) else {
            return DiskFs.list_dir(dir);
        };
        let entries = self.store().list_dir(&self.name, &abs)?;
        Ok(entries
            .into_iter()
            // The store's own directory is not part of the project's view.
            .filter(|e| {
                !(e.is_dir
                    && e.name == PETAL_DIR
                    && self.root.rel_dir(&abs).is_ok_and(|r| r.is_empty()))
            })
            .map(|e| DirEntry {
                path: dir.join(&e.name),
                name: e.name,
                is_dir: e.is_dir,
            })
            .collect())
    }

    fn version(&self, path: &Path) -> Option<FileVersion> {
        match self.inside(path) {
            Some(abs) => self
                .store()
                .file_hash(&self.name, &abs)
                .ok()
                .flatten()
                .map(FileVersion::Tag),
            None => DiskFs.version(path),
        }
    }

    fn write(&self, path: &Path, content: &[u8], why: &EditReason) -> io::Result<()> {
        let Some(abs) = self.inside(path) else {
            return Err(outside(path, &self.name));
        };
        self.store()
            .write(&self.name, &abs, content, &reason(why))?;
        Ok(())
    }

    fn remove(&self, path: &Path, why: &EditReason) -> io::Result<()> {
        let Some(abs) = self.inside(path) else {
            return Err(outside(path, &self.name));
        };
        self.store().remove(&self.name, &abs, &reason(why))?;
        Ok(())
    }

    fn describe(&self) -> Option<String> {
        let info = self.store().get(&self.name).ok()?;
        Some(describe(&info))
    }
}

/// `session: speed-tune @ rev 14, 3 files overlaid` — what a command under a
/// session prints first, and `SessionFs::describe`.
pub fn describe(info: &SessionInfo) -> String {
    let files = if info.files_touched == 1 {
        "file"
    } else {
        "files"
    };
    let mut line = format!(
        "session: {} @ rev {}, {} {files} overlaid",
        info.name, info.rev, info.files_touched
    );
    if info.frozen {
        line.push_str(", frozen");
    }
    if info.status != SessionStatus::Open {
        line.push_str(&format!(" ({})", info.status.as_str()));
    }
    line
}

fn outside(path: &Path, name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "{} is outside the project of session `{name}`; a session holds only files under \
             its project root",
            path.display()
        ),
    )
}
