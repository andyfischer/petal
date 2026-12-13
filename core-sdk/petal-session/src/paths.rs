//! Project roots and project-relative paths.
//!
//! A session overlays one project directory, and every path in the store is
//! relative to that root: `src/player.ptl`, with `/` separators, no `.` or
//! `..`, never empty. Storing relative paths is what lets two processes that
//! were started in different subdirectories (or through a symlinked path)
//! agree on which overlay row a file is. A path that resolves outside the
//! root is refused: an import into `~/.petal/cache` or a sibling repo cannot
//! be edited in a session.

use crate::error::{Result, SessionError};
use std::path::{Component, Path, PathBuf};

/// The project-local directory that holds `sessions.db`. Not the global
/// `~/.petal` package cache, which is a different directory.
pub const PETAL_DIR: &str = ".petal";
pub const DB_FILE: &str = "sessions.db";

/// The project root for a process started in `start`: the nearest ancestor
/// (or `start` itself) that has a store (`.petal/sessions.db`), else the
/// nearest one with a `petal.toml`, else `start`. A store wins over
/// `petal.toml` so a workspace whose packages each have a `petal.toml` still
/// shares one store at the workspace root once it has one.
///
/// A bare `.petal/` directory is not enough: `~/.petal/` is the global
/// package cache, and taking it for a store would make the home directory
/// the root of every project under it.
pub fn find_project_root(start: &Path) -> PathBuf {
    let start = absolute(start);
    for dir in start.ancestors() {
        if dir.join(PETAL_DIR).join(DB_FILE).is_file() {
            return dir.to_path_buf();
        }
    }
    for dir in start.ancestors() {
        if dir.join("petal.toml").is_file() {
            return dir.to_path_buf();
        }
    }
    start
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    }
}

/// Resolves paths against one root. Holds the root both as given and
/// canonicalized, because on macOS a temp dir is `/var/...` to the caller
/// and `/private/var/...` to `canonicalize`, and an absolute path may come
/// in either spelling.
#[derive(Debug, Clone)]
pub struct ProjectRoot {
    given: PathBuf,
    canonical: PathBuf,
}

impl ProjectRoot {
    pub fn new(root: &Path) -> Self {
        let given = lexical_normalize(&absolute(root));
        let canonical = given.canonicalize().unwrap_or_else(|_| given.clone());
        ProjectRoot { given, canonical }
    }

    pub fn path(&self) -> &Path {
        &self.given
    }

    /// The on-disk path of a project-relative path.
    pub fn disk_path(&self, rel: &str) -> PathBuf {
        if rel.is_empty() {
            self.given.clone()
        } else {
            self.given.join(rel)
        }
    }

    /// Normalizes `path` (relative to the root, or absolute) to the stored
    /// form. Errors if it leaves the root or names the root itself.
    pub fn rel(&self, path: impl AsRef<Path>) -> Result<String> {
        let rel = self.rel_or_root(path.as_ref())?;
        if rel.is_empty() {
            return Err(SessionError::PathOutsideRoot(
                path.as_ref().display().to_string(),
            ));
        }
        Ok(rel)
    }

    /// Like [`rel`](Self::rel) but the root itself is allowed, as `""`
    /// (for listing the top directory).
    pub fn rel_dir(&self, path: impl AsRef<Path>) -> Result<String> {
        self.rel_or_root(path.as_ref())
    }

    fn rel_or_root(&self, path: &Path) -> Result<String> {
        let rel = self.lexical_rel(path)?;
        // `link/x` where `link` is a symlink out of the project is inside
        // the root only lexically: a commit would write through it.
        if !self.stays_inside(&rel) {
            return Err(SessionError::PathOutsideRoot(path.display().to_string()));
        }
        Ok(rel)
    }

    /// Whether the directory holding `rel`, with symlinks resolved, is still
    /// under the root. The last component is not resolved: a commit replaces
    /// a symlinked file rather than writing through it.
    fn stays_inside(&self, rel: &str) -> bool {
        let Some(parent) = Path::new(rel).parent() else {
            return true;
        };
        if parent.as_os_str().is_empty() || !self.canonical.is_dir() {
            return true;
        }
        let mut existing = self.given.join(parent);
        while !existing.exists() {
            match existing.parent() {
                Some(p) => existing = p.to_path_buf(),
                None => return true,
            }
        }
        match existing.canonicalize() {
            Ok(canon) => canon.starts_with(&self.canonical),
            Err(_) => true,
        }
    }

    fn lexical_rel(&self, path: &Path) -> Result<String> {
        let outside = || SessionError::PathOutsideRoot(path.display().to_string());
        if !path.is_absolute() {
            return join_relative(Path::new(""), path).ok_or_else(outside);
        }
        let norm = lexical_normalize(path);
        for root in [&self.given, &self.canonical] {
            if let Ok(rest) = norm.strip_prefix(root) {
                return join_relative(Path::new(""), rest).ok_or_else(outside);
            }
        }
        // A spelling neither root matches (a symlinked parent): canonicalize
        // the longest existing ancestor and put the missing tail back.
        let mut existing = norm.as_path();
        let mut tail = Vec::new();
        while !existing.exists() {
            match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    tail.push(name.to_owned());
                    existing = parent;
                }
                _ => return Err(outside()),
            }
        }
        let mut canon = existing.canonicalize()?;
        for name in tail.iter().rev() {
            canon.push(name);
        }
        let rest = canon.strip_prefix(&self.canonical).map_err(|_| outside())?;
        join_relative(Path::new(""), rest).ok_or_else(outside)
    }
}

/// Joins `rel` onto `base` (both relative), resolving `.` and `..`
/// lexically. `None` if `..` climbs above `base`'s start.
fn join_relative(base: &Path, rel: &Path) -> Option<String> {
    let mut parts: Vec<String> = base
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

fn lexical_normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Top-level directories a session never holds: the store's own and git's.
/// A commit would write the session's copy over the live database, or over
/// git's data (and Petal never touches git).
pub const RESERVED_DIRS: &[&str] = &[PETAL_DIR, ".git"];

/// Whether the stored path `rel` is under a [`RESERVED_DIRS`] directory.
pub(crate) fn is_reserved(rel: &str) -> bool {
    let top = rel.split('/').next().unwrap_or_default();
    RESERVED_DIRS.contains(&top)
}

/// If `rel` is inside directory `dir` (stored form, `""` = root), the name
/// of the entry directly under `dir` and whether more path follows it (so
/// that entry is a directory).
pub(crate) fn child_of<'a>(dir: &str, rel: &'a str) -> Option<(&'a str, bool)> {
    let rest = if dir.is_empty() {
        rel
    } else {
        rel.strip_prefix(dir)?.strip_prefix('/')?
    };
    match rest.find('/') {
        Some(i) => Some((&rest[..i], true)),
        None if !rest.is_empty() => Some((rest, false)),
        None => None,
    }
}
