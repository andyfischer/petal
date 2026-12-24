//! The one file layer every Petal tool reads and writes project files through.
//!
//! Module loading, `petal.toml` and `petal.lock`, the CLI's rewriting
//! commands (`fmt`, `lint --fix`, `migrate`, `propose-edit --apply`, …), the
//! language server's disk reads, change detection and a running program's
//! own file reads all go through a [`SourceFs`] instead of `std::fs`. With
//! nothing installed that is [`DiskFs`], which is exactly today's behaviour.
//! Sessions (docs/standard-docs/sessions.md) install a layer that answers from
//! an overlay first and falls through to the disk, so an agent can explore
//! an edit across a whole project without touching the working tree.
//!
//! Which layer a piece of code sees:
//!
//! - An [`Env`](crate::env::Env) holds its own ([`Env::set_source_fs`]); a
//!   new `Env` follows the [process default](process_default): it reads
//!   whatever layer is installed at the time, until it is given its own.
//! - Code with no `Env` in reach (package manifests, the CLI's file walks)
//!   calls [`current`]: the innermost [`enter`] scope on this thread, or the
//!   process default. The module registry enters its `Env`'s layer while it
//!   resolves, so package code underneath sees the same files.
//! - The CLI installs a session layer once at startup with
//!   [`set_process_default`].
//!
//! Raw `std::fs` access to project files outside this module is rejected by
//! a guard test (`core/tests/all/source_fs_guard.rs`): a tool that forgets
//! the layer quietly reads stale disk under a session, which is the bug most
//! likely to hurt the feature.
//!
//! [`Env::set_source_fs`]: crate::env::Env::set_source_fs

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

/// Why a file is being changed: the tool that changed it and a one-line
/// reason. A disk write ignores it; a session records it in its edit log,
/// which is what makes "which edit caused this" answerable later.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditReason {
    /// The tool, as a user would name it: `fmt`, `lint --fix`, `lsp`.
    pub tool: String,
    /// A short free-text reason.
    pub reason: String,
}

impl EditReason {
    pub fn new(tool: impl Into<String>, reason: impl Into<String>) -> EditReason {
        EditReason {
            tool: tool.into(),
            reason: reason.into(),
        }
    }
}

/// What a file looks like now, for "has it changed since?". Two versions of
/// one path compare equal exactly when the layer believes the content is
/// the same. Disk answers with a stat; an overlay with a content hash; a
/// session store may answer with its own revision tag.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FileVersion {
    /// Modification time and length (the disk). Length catches a rewrite
    /// within the filesystem's mtime granularity.
    Stat { modified: Option<SystemTime>, len: u64 },
    /// A hash of the content (an in-memory overlay).
    Hash(u64),
    /// An opaque tag the layer chose (a session's `rev:hash`).
    Tag(String),
}

impl FileVersion {
    /// The version an overlay reports for `content`.
    pub fn of_content(content: &[u8]) -> FileVersion {
        FileVersion::Hash(content_hash(content))
    }
}

/// A stable, non-cryptographic hash of a file's content.
pub fn content_hash(content: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = crate::fxhash::FxHasher::default();
    h.write(content);
    h.write_usize(content.len());
    h.finish()
}

/// One entry of [`SourceFs::list_dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// `dir.join(name)`, spelled the way the caller spelled `dir` (the same
    /// as `std::fs::read_dir`).
    pub path: PathBuf,
    /// The file name.
    pub name: String,
    pub is_dir: bool,
}

/// The files a tool sees. Object-safe; held as `Arc<dyn SourceFs>`.
///
/// Paths are whatever the caller has (relative paths are against the
/// process's working directory, as with `std::fs`). Only regular files hold
/// content; directories exist, can be listed, and are implied by the files
/// under them.
pub trait SourceFs: Send + Sync {
    /// The file's bytes.
    fn read_bytes(&self, path: &Path) -> io::Result<Vec<u8>>;

    /// The file as UTF-8 text.
    fn read_text(&self, path: &Path) -> io::Result<String> {
        String::from_utf8(self.read_bytes(path)?)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8"))
    }

    /// Whether `path` is a regular file.
    fn is_file(&self, path: &Path) -> bool;

    /// Whether `path` is a directory.
    fn is_dir(&self, path: &Path) -> bool;

    /// Whether anything is at `path`.
    fn exists(&self, path: &Path) -> bool {
        self.is_file(path) || self.is_dir(path)
    }

    /// The entries of the directory `dir`, in no particular order. An
    /// overlay adds the files it created and hides the ones it deleted.
    fn list_dir(&self, dir: &Path) -> io::Result<Vec<DirEntry>>;

    /// The file's [`FileVersion`] now, or `None` when there is no file.
    fn version(&self, path: &Path) -> Option<FileVersion>;

    /// Replace (or create) the file's content. The parent directory must
    /// exist on the layer, as with `std::fs::write`.
    fn write(&self, path: &Path, content: &[u8], why: &EditReason) -> io::Result<()>;

    /// Delete the file.
    fn remove(&self, path: &Path, why: &EditReason) -> io::Result<()>;

    /// One line saying what this layer is, for a tool to print so nobody
    /// mistakes its output for the disk's (`session: speed-tune @ rev 14, 3
    /// files overlaid`). `None` for the plain disk.
    fn describe(&self) -> Option<String> {
        None
    }
}

impl dyn SourceFs {
    /// [`write`](SourceFs::write) of text.
    pub fn write_text(&self, path: &Path, text: &str, why: &EditReason) -> io::Result<()> {
        self.write(path, text.as_bytes(), why)
    }
}

// ── DiskFs ────────────────────────────────────────────────────────────

/// The real filesystem: today's behaviour, call for call.
#[derive(Debug, Default, Clone, Copy)]
pub struct DiskFs;

impl SourceFs for DiskFs {
    fn read_bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    fn read_text(&self, path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn list_dir(&self, dir: &Path) -> io::Result<Vec<DirEntry>> {
        let mut out = Vec::new();
        // An entry that cannot be read is skipped, as every walk this
        // replaces did (`entries.flatten()`).
        for entry in std::fs::read_dir(dir)?.flatten() {
            let path = entry.path();
            // `Path::is_dir` follows symlinks, as the walks this replaces did.
            let is_dir = path.is_dir();
            out.push(DirEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                path,
                is_dir,
            });
        }
        Ok(out)
    }

    fn version(&self, path: &Path) -> Option<FileVersion> {
        let meta = std::fs::metadata(path).ok()?;
        Some(FileVersion::Stat {
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }

    fn write(&self, path: &Path, content: &[u8], _why: &EditReason) -> io::Result<()> {
        std::fs::write(path, content)
    }

    fn remove(&self, path: &Path, _why: &EditReason) -> io::Result<()> {
        std::fs::remove_file(path)
    }
}

// ── OverlayFs ─────────────────────────────────────────────────────────

/// What an overlay holds for one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayEntry {
    /// The file holds this content, whatever the inner layer says.
    File(Arc<[u8]>),
    /// The file is gone, whatever the inner layer says.
    Deleted,
}

/// An in-memory map of `path → content | deleted` over another layer. Reads
/// answer from the map first and fall through to the inner layer; writes
/// and removes go to the map only. What the language server's unsaved
/// buffers and a refactor's preview are ([`Env::override_file_source`]), and
/// what a session store builds on.
///
/// Keys are [`canonical_key`]s, so two spellings of one file meet.
///
/// [`Env::override_file_source`]: crate::env::Env::override_file_source
pub struct OverlayFs {
    inner: Arc<dyn SourceFs>,
    entries: RwLock<BTreeMap<PathBuf, OverlayEntry>>,
    label: Option<String>,
}

impl std::fmt::Debug for OverlayFs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverlayFs")
            .field("entries", &self.entries.read().unwrap().keys().collect::<Vec<_>>())
            .finish()
    }
}

impl OverlayFs {
    /// An empty overlay over `inner`.
    pub fn new(inner: Arc<dyn SourceFs>) -> OverlayFs {
        OverlayFs {
            inner,
            entries: RwLock::new(BTreeMap::new()),
            label: None,
        }
    }

    /// An empty overlay that [describes](SourceFs::describe) itself as
    /// `label` (with its entry count).
    pub fn labeled(inner: Arc<dyn SourceFs>, label: impl Into<String>) -> OverlayFs {
        OverlayFs {
            label: Some(label.into()),
            ..OverlayFs::new(inner)
        }
    }

    /// The layer reads fall through to.
    pub fn inner(&self) -> &Arc<dyn SourceFs> {
        &self.inner
    }

    /// The same entries over a different inner layer.
    pub fn rebased(&self, inner: Arc<dyn SourceFs>) -> OverlayFs {
        OverlayFs {
            inner,
            entries: RwLock::new(self.entries.read().unwrap().clone()),
            label: self.label.clone(),
        }
    }

    /// Put `content` at `path` (no edit reason: what a host does to stand
    /// in an unsaved buffer).
    pub fn set(&self, path: &Path, content: impl Into<Arc<[u8]>>) {
        self.entries
            .write()
            .unwrap()
            .insert(canonical_key(path), OverlayEntry::File(content.into()));
    }

    /// [`set`](Self::set) for text.
    pub fn set_text(&self, path: &Path, text: &str) {
        self.set(path, text.as_bytes());
    }

    /// Mark `path` deleted.
    pub fn set_deleted(&self, path: &Path) {
        self.entries
            .write()
            .unwrap()
            .insert(canonical_key(path), OverlayEntry::Deleted);
    }

    /// Drop whatever the overlay holds for `path`, so it falls through again.
    pub fn forget(&self, path: &Path) {
        self.entries.write().unwrap().remove(&canonical_key(path));
    }

    /// What the overlay holds for `path`, if anything.
    pub fn entry(&self, path: &Path) -> Option<OverlayEntry> {
        self.entries.read().unwrap().get(&canonical_key(path)).cloned()
    }

    /// Every overlaid path (canonical keys) and what it holds, sorted.
    pub fn entries(&self) -> Vec<(PathBuf, OverlayEntry)> {
        self.entries
            .read()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Whether the overlay holds nothing.
    pub fn is_empty(&self) -> bool {
        self.entries.read().unwrap().is_empty()
    }

    /// Whether some live (not deleted) overlay file lies strictly below the
    /// directory key `dir`.
    fn has_file_below(&self, dir: &Path) -> bool {
        let entries = self.entries.read().unwrap();
        entries
            .range(dir.to_path_buf()..)
            .take_while(|(k, _)| k.starts_with(dir))
            .any(|(k, v)| k.as_path() != dir && matches!(v, OverlayEntry::File(_)))
    }
}

impl SourceFs for OverlayFs {
    fn read_bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        match self.entry(path) {
            Some(OverlayEntry::File(content)) => Ok(content.to_vec()),
            Some(OverlayEntry::Deleted) => Err(not_found(path)),
            None => self.inner.read_bytes(path),
        }
    }

    fn read_text(&self, path: &Path) -> io::Result<String> {
        match self.entry(path) {
            Some(OverlayEntry::File(content)) => String::from_utf8(content.to_vec())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8")),
            Some(OverlayEntry::Deleted) => Err(not_found(path)),
            None => self.inner.read_text(path),
        }
    }

    fn is_file(&self, path: &Path) -> bool {
        match self.entry(path) {
            Some(OverlayEntry::File(_)) => true,
            Some(OverlayEntry::Deleted) => false,
            None => self.inner.is_file(path),
        }
    }

    fn is_dir(&self, path: &Path) -> bool {
        if matches!(self.entry(path), Some(OverlayEntry::File(_))) {
            return false;
        }
        self.inner.is_dir(path) || self.has_file_below(&canonical_key(path))
    }

    fn exists(&self, path: &Path) -> bool {
        self.is_file(path) || self.is_dir(path)
    }

    fn list_dir(&self, dir: &Path) -> io::Result<Vec<DirEntry>> {
        let key = canonical_key(dir);
        let inner = self.inner.list_dir(dir);
        let below = self.has_file_below(&key);
        let mut out = match inner {
            Ok(entries) => entries,
            Err(_) if below => Vec::new(),
            Err(e) => return Err(e),
        };
        let entries = self.entries.read().unwrap();
        // Hide what the overlay deleted (and a directory whose every file it
        // deleted stays listed: the disk still has it).
        out.retain(|e| !matches!(entries.get(&key.join(&e.name)), Some(OverlayEntry::Deleted)));
        // Add the files and directories the overlay created directly below.
        for (k, v) in entries.range(key.clone()..).take_while(|(k, _)| k.starts_with(&key)) {
            let OverlayEntry::File(_) = v else { continue };
            let Ok(rest) = k.strip_prefix(&key) else { continue };
            let mut parts = rest.components();
            let Some(first) = parts.next() else { continue };
            let name = first.as_os_str().to_string_lossy().into_owned();
            let is_dir = parts.next().is_some();
            match out.iter_mut().find(|e| e.name == name) {
                Some(existing) => existing.is_dir = existing.is_dir || is_dir,
                None => out.push(DirEntry {
                    path: dir.join(&name),
                    name,
                    is_dir,
                }),
            }
        }
        Ok(out)
    }

    fn version(&self, path: &Path) -> Option<FileVersion> {
        match self.entry(path) {
            Some(OverlayEntry::File(content)) => Some(FileVersion::of_content(&content)),
            Some(OverlayEntry::Deleted) => None,
            None => self.inner.version(path),
        }
    }

    fn write(&self, path: &Path, content: &[u8], _why: &EditReason) -> io::Result<()> {
        self.set(path, content);
        Ok(())
    }

    fn remove(&self, path: &Path, _why: &EditReason) -> io::Result<()> {
        if !self.is_file(path) {
            return Err(not_found(path));
        }
        self.set_deleted(path);
        Ok(())
    }

    fn describe(&self) -> Option<String> {
        let label = self.label.as_ref()?;
        let n = self.entries.read().unwrap().len();
        Some(format!("{label}, {n} file{} overlaid", if n == 1 { "" } else { "s" }))
    }
}

fn not_found(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{}: no such file", path.display()),
    )
}

/// The key an overlay files `path` under: absolute, `.`/`..` folded, and the
/// longest prefix that exists on disk canonicalized (symlinks resolved). So
/// an existing file keys as `std::fs::canonicalize` would spell it, and a
/// file that exists only in an overlay keys under its canonical directory —
/// on macOS `/tmp/x.ptl` and `/private/tmp/x.ptl` meet.
pub fn canonical_key(path: &Path) -> PathBuf {
    let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
    if let Ok(p) = std::fs::canonicalize(path) {
        return p;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut lexical = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other.as_os_str()),
        }
    }
    // Canonicalize the longest existing ancestor and re-append the rest.
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut head = lexical.clone();
    loop {
        if let Ok(canon) = std::fs::canonicalize(&head) {
            let mut out = canon;
            for seg in rest.iter().rev() {
                out.push(seg);
            }
            return out;
        }
        match (head.file_name().map(|s| s.to_os_string()), head.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                head = parent.to_path_buf();
            }
            _ => return lexical,
        }
    }
}

// ── Which layer is in effect ──────────────────────────────────────────

fn disk() -> Arc<dyn SourceFs> {
    static DISK: OnceLock<Arc<dyn SourceFs>> = OnceLock::new();
    DISK.get_or_init(|| Arc::new(DiskFs)).clone()
}

static PROCESS_DEFAULT: RwLock<Option<Arc<dyn SourceFs>>> = RwLock::new(None);

/// Install `fs` as the layer every later [`Env`](crate::env::Env) starts
/// with, and what [`current`] answers outside any [`enter`] scope. What the
/// CLI does once at startup under `--session`.
pub fn set_process_default(fs: Arc<dyn SourceFs>) {
    *PROCESS_DEFAULT.write().unwrap() = Some(fs);
}

/// Put the process default back to the plain disk.
pub fn reset_process_default() {
    *PROCESS_DEFAULT.write().unwrap() = None;
}

/// Whatever the [process default](process_default) is at each call: the
/// base of an `Env` given no layer of its own, so a host that installs a
/// layer after making its `Env` (a game that opens a change set once its
/// options are read) has the `Env` read, and watch, through it.
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessDefaultFs;

impl SourceFs for ProcessDefaultFs {
    fn read_bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        process_default().read_bytes(path)
    }
    fn read_text(&self, path: &Path) -> io::Result<String> {
        process_default().read_text(path)
    }
    fn is_file(&self, path: &Path) -> bool {
        process_default().is_file(path)
    }
    fn is_dir(&self, path: &Path) -> bool {
        process_default().is_dir(path)
    }
    fn exists(&self, path: &Path) -> bool {
        process_default().exists(path)
    }
    fn list_dir(&self, dir: &Path) -> io::Result<Vec<DirEntry>> {
        process_default().list_dir(dir)
    }
    fn version(&self, path: &Path) -> Option<FileVersion> {
        process_default().version(path)
    }
    fn write(&self, path: &Path, content: &[u8], why: &EditReason) -> io::Result<()> {
        process_default().write(path, content, why)
    }
    fn remove(&self, path: &Path, why: &EditReason) -> io::Result<()> {
        process_default().remove(path, why)
    }
    fn describe(&self) -> Option<String> {
        process_default().describe()
    }
}

/// The process-wide layer: what [`set_process_default`] installed, or
/// [`DiskFs`].
pub fn process_default() -> Arc<dyn SourceFs> {
    PROCESS_DEFAULT.read().unwrap().clone().unwrap_or_else(disk)
}

thread_local! {
    static SCOPES: RefCell<Vec<Arc<dyn SourceFs>>> = const { RefCell::new(Vec::new()) };
}

/// The layer in effect on this thread: the innermost [`enter`] scope, or
/// the [process default](process_default).
pub fn current() -> Arc<dyn SourceFs> {
    SCOPES
        .with(|s| s.borrow().last().cloned())
        .unwrap_or_else(process_default)
}

/// Make `fs` this thread's [`current`] layer until the guard drops. Scopes
/// nest. What the module registry does around a resolution, so package code
/// with no `Env` of its own reads through the `Env`'s layer.
#[must_use = "the scope ends when the guard drops"]
pub fn enter(fs: Arc<dyn SourceFs>) -> ScopeGuard {
    SCOPES.with(|s| s.borrow_mut().push(fs));
    ScopeGuard { _not_send: std::marker::PhantomData }
}

/// Ends an [`enter`] scope when dropped.
pub struct ScopeGuard {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        SCOPES.with(|s| {
            s.borrow_mut().pop();
        });
    }
}

/// Whether `a` and `b` are the same layer object.
pub fn same_layer(a: &Arc<dyn SourceFs>, b: &Arc<dyn SourceFs>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}

// ── Convenience over `current()` ──────────────────────────────────────

/// [`SourceFs::read_text`] on the [`current`] layer.
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    current().read_text(path.as_ref())
}

/// [`SourceFs::read_bytes`] on the [`current`] layer.
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    current().read_bytes(path.as_ref())
}

/// [`SourceFs::write`] on the [`current`] layer.
pub fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>, why: &EditReason) -> io::Result<()> {
    current().write(path.as_ref(), content.as_ref(), why)
}

/// [`SourceFs::is_file`] on the [`current`] layer.
pub fn is_file(path: impl AsRef<Path>) -> bool {
    current().is_file(path.as_ref())
}

/// [`SourceFs::is_dir`] on the [`current`] layer.
pub fn is_dir(path: impl AsRef<Path>) -> bool {
    current().is_dir(path.as_ref())
}

/// [`SourceFs::exists`] on the [`current`] layer.
pub fn exists(path: impl AsRef<Path>) -> bool {
    current().exists(path.as_ref())
}

/// [`SourceFs::list_dir`] on the [`current`] layer.
pub fn list_dir(dir: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
    current().list_dir(dir.as_ref())
}

/// `path` with symlinks and `..` resolved, so two spellings of one file
/// compare equal: `std::fs::canonicalize` for a file on disk, the
/// [`canonical_key`] for one that exists only on the [`current`] layer, and
/// the path as written for one that exists nowhere (what callers relied on
/// before there were layers).
pub fn canonicalize(path: &Path) -> PathBuf {
    let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
    match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(_) if current().exists(path) => canonical_key(path),
        Err(_) => path.to_path_buf(),
    }
}

/// `std::fs::canonicalize` that also knows the [`current`] layer's
/// overlay-only files, as a `Result` (for callers that tell "missing" apart).
pub fn try_canonicalize(path: &Path) -> io::Result<PathBuf> {
    match std::fs::canonicalize(path) {
        Ok(p) => Ok(p),
        Err(_) if current().exists(path) => Ok(canonical_key(path)),
        Err(e) => Err(e),
    }
}
