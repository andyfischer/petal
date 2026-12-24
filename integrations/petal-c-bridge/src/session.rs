//! Sessions through the C ABI: a host reads and writes a project through a
//! `petal session` (core-sdk/petal-session), and runs its scripts from it.
//!
//! A `pb_session` is one session of one store, `<root>/.petal/sessions.db`. Reads
//! answer from the session's edits and fall through to the disk; writes stay in
//! the session. Creating, merging and committing sessions is the `petal session`
//! command's work; a host opens one that exists. Paths are relative to the root,
//! or absolute inside it.
//!
//! Without the `session` cargo feature (a wasm build: no SQLite) every entry
//! point is still here, and `pb_session_open` answers that sessions are not
//! available.

use std::ffi::{CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ffi::{Status, arg_str, cstring_lossy, panic_message};

/// What a `pb_session*` points at.
pub struct PbSession {
    #[cfg(feature = "session")]
    inner: imp::Open,
    error: Option<CString>,
    /// The last answer handed out (bytes or text), kept until the next call.
    out: Vec<u8>,
    out_c: CString,
}

impl PbSession {
    fn fail(&mut self, e: impl std::fmt::Display) -> Status {
        self.error = Some(cstring_lossy(&e.to_string()));
        Status::Io
    }
}

fn with<T>(s: *mut PbSession, fallback: T, f: impl FnOnce(&mut PbSession) -> Result<T, Status>) -> (Status, T) {
    if s.is_null() {
        return (Status::InvalidArg, fallback);
    }
    // SAFETY: a non-null pb_session* came from pb_session_open.
    let s = unsafe { &mut *s };
    match catch_unwind(AssertUnwindSafe(|| f(&mut *s))) {
        Ok(Ok(v)) => {
            s.error = None;
            (Status::Ok, v)
        }
        Ok(Err(code)) => (code, fallback),
        Err(payload) => {
            s.error = Some(cstring_lossy(&format!("petal-bridge internal panic: {}", panic_message(&*payload))));
            (Status::Panic, fallback)
        }
    }
}

fn put<T>(out: *mut T, v: T) {
    if !out.is_null() {
        // SAFETY: caller-provided out-pointer.
        unsafe { out.write(v) };
    }
}

/// A C string argument, or the session's error.
fn text<'a>(s: &mut PbSession, p: *const c_char, what: &str) -> Result<&'a str, Status> {
    // SAFETY: the caller passes NULL or a NUL-terminated string.
    unsafe { arg_str(p, what) }.map_err(|e| {
        s.error = Some(cstring_lossy(&e.message));
        Status::InvalidArg
    })
}

/// Hand out text: valid until the next call on the session.
fn give_text(s: &mut PbSession, t: String) -> *const c_char {
    s.out_c = cstring_lossy(&t);
    s.out_c.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn pb_session_supported() -> bool {
    cfg!(feature = "session")
}

/// Opens session `name` of the store at `root`. Never NULL but on a panic: check
/// `pb_session_error` (NULL when it opened). Free with `pb_session_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_open(root: *const c_char, name: *const c_char) -> *mut PbSession {
    catch_unwind(|| {
        let mut s = PbSession {
            #[cfg(feature = "session")]
            inner: imp::Open::none(),
            error: None,
            out: Vec::new(),
            out_c: CString::default(),
        };
        let (Ok(root), Ok(name)) = (unsafe { arg_str(root, "root") }, unsafe { arg_str(name, "name") }) else {
            s.error = Some(cstring_lossy("root and name must be UTF-8 strings"));
            return Box::into_raw(Box::new(s));
        };
        #[cfg(feature = "session")]
        match imp::Open::new(root, name) {
            Ok(o) => s.inner = o,
            Err(e) => s.error = Some(cstring_lossy(&e)),
        }
        #[cfg(not(feature = "session"))]
        {
            let _ = (root, name);
            s.error = Some(cstring_lossy("sessions are not available in this build (the bridge's `session` feature is off)"));
        }
        Box::into_raw(Box::new(s))
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Starts session `name` in the store at `root` (made when missing).
/// `options_json` (may be NULL): {"purpose", "owner", "from" (a session to fork),
/// "freeze"}. The error, if any, in `out_error` (valid until the next start).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_start(
    root: *const c_char,
    name: *const c_char,
    options_json: *const c_char,
    out_error: *mut *const c_char,
) -> Status {
    thread_local! { static ERR: std::cell::RefCell<CString> = std::cell::RefCell::new(CString::default()); }
    let fail = |code: Status, e: String| {
        ERR.with(|c| {
            *c.borrow_mut() = cstring_lossy(&e);
            put(out_error, c.borrow().as_ptr());
        });
        code
    };
    put(out_error, std::ptr::null());
    let r = catch_unwind(|| -> Result<(), (Status, String)> {
        let root = unsafe { arg_str(root, "root") }.map_err(|e| (Status::InvalidArg, e.message))?;
        let name = unsafe { arg_str(name, "name") }.map_err(|e| (Status::InvalidArg, e.message))?;
        let opts = if options_json.is_null() { "" } else { unsafe { arg_str(options_json, "options_json") }.map_err(|e| (Status::InvalidArg, e.message))? };
        #[cfg(feature = "session")]
        return imp::start(root, name, opts).map_err(|e| (Status::Io, e));
        #[cfg(not(feature = "session"))]
        {
            let _ = (root, name, opts);
            Err((Status::InvalidArg, "sessions are not available in this build (the bridge's `session` feature is off)".into()))
        }
    });
    match r {
        Ok(Ok(())) => Status::Ok,
        Ok(Err((code, e))) => fail(code, e),
        Err(p) => fail(Status::Panic, format!("petal-bridge internal panic: {}", panic_message(&*p))),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_free(s: *mut PbSession) {
    if !s.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(s) })));
    }
}

/// Why the last call on `s` failed, or NULL when it did not. Valid until the next call.
#[unsafe(no_mangle)]
pub extern "C" fn pb_session_error(s: *const PbSession) -> *const c_char {
    if s.is_null() {
        return std::ptr::null();
    }
    // SAFETY: from pb_session_open.
    match &unsafe { &*s }.error {
        Some(e) => e.as_ptr(),
        None => std::ptr::null(),
    }
}

/// The session as JSON: {"name", "status", "rev", "owner", "purpose", "files"}.
#[unsafe(no_mangle)]
pub extern "C" fn pb_session_info_json(s: *mut PbSession, out: *mut *const c_char) -> Status {
    let (st, v) = with(s, std::ptr::null(), |s| {
        let j = s.call(|o| o.info_json())?;
        Ok(give_text(s, j))
    });
    put(out, v);
    st
}

/// The session's revision: every change moves it.
#[unsafe(no_mangle)]
pub extern "C" fn pb_session_rev(s: *mut PbSession, out: *mut i64) -> Status {
    let (st, v) = with(s, 0, |s| s.call(|o| o.rev()));
    put(out, v);
    st
}

/// The file's bytes as the session sees it. PB_ERR_NOT_FOUND when there is no
/// such file. The bytes are valid until the next call on the session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_read(
    s: *mut PbSession,
    path: *const c_char,
    out_data: *mut *const u8,
    out_len: *mut usize,
) -> Status {
    let (st, (p, n)) = with(s, (std::ptr::null(), 0), |s| {
        let path = text(s, path, "path")?;
        match s.call(|o| o.read(path))? {
            Some(bytes) => {
                s.out = bytes;
                Ok((s.out.as_ptr(), s.out.len()))
            }
            None => {
                s.error = Some(cstring_lossy(&format!("{path}: no such file in the session")));
                Err(Status::NotFound)
            }
        }
    });
    put(out_data, p);
    put(out_len, n);
    st
}

/// A tag that changes whenever the file's content does (a hash), or NULL when
/// there is no such file. Valid until the next call on the session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_version(s: *mut PbSession, path: *const c_char, out: *mut *const c_char) -> Status {
    let (st, v) = with(s, std::ptr::null(), |s| {
        let path = text(s, path, "path")?;
        Ok(match s.call(|o| o.version(path))? {
            Some(h) => give_text(s, h),
            None => std::ptr::null(),
        })
    });
    put(out, v);
    st
}

/// A directory's entries as JSON, sorted: [{"name": "a.json", "dir": false}, ...].
/// PB_ERR_NOT_FOUND when it is not a directory. "" is the root.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_list_dir(s: *mut PbSession, dir: *const c_char, out: *mut *const c_char) -> Status {
    let (st, v) = with(s, std::ptr::null(), |s| {
        let dir = text(s, dir, "dir")?;
        let j = s.call(|o| o.list_dir(dir))?;
        match j {
            Some(j) => Ok(give_text(s, j)),
            None => {
                s.error = Some(cstring_lossy(&format!("{dir}: not a directory in the session")));
                Err(Status::NotFound)
            }
        }
    });
    put(out, v);
    st
}

/// Writes the file in the session. `why_json` (may be NULL):
/// {"tool", "reason", "author", "meta" (any JSON), "expected_rev"}. With
/// expected_rev, fails unless the session is still at it. The new revision in `out_rev`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_write(
    s: *mut PbSession,
    path: *const c_char,
    data: *const u8,
    len: usize,
    why_json: *const c_char,
    out_rev: *mut i64,
) -> Status {
    let (st, v) = with(s, 0, |s| {
        let path = text(s, path, "path")?;
        let why = if why_json.is_null() { "" } else { text(s, why_json, "why_json")? };
        let bytes = if len == 0 { &[][..] } else if data.is_null() { return Err(Status::InvalidArg) } else {
            // SAFETY: the caller passes `len` readable bytes.
            unsafe { std::slice::from_raw_parts(data, len) }
        };
        s.call(|o| o.write(path, bytes, why))
    });
    put(out_rev, v);
    st
}

/// Removes the file in the session (the disk keeps it until a commit).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_remove(
    s: *mut PbSession,
    path: *const c_char,
    why_json: *const c_char,
    out_rev: *mut i64,
) -> Status {
    let (st, v) = with(s, 0, |s| {
        let path = text(s, path, "path")?;
        let why = if why_json.is_null() { "" } else { text(s, why_json, "why_json")? };
        s.call(|o| o.remove(path, why))
    });
    put(out_rev, v);
    st
}

/// The edit log as JSON: [{"seq", "path", "tool", "reason", "author", "meta",
/// "at" (unix seconds), "undone", "created", "removed"}, ...], oldest first.
#[unsafe(no_mangle)]
pub extern "C" fn pb_session_log_json(s: *mut PbSession, out: *mut *const c_char) -> Status {
    let (st, v) = with(s, std::ptr::null(), |s| {
        let j = s.call(|o| o.log_json())?;
        Ok(give_text(s, j))
    });
    put(out, v);
    st
}

/// The files the session changed: [{"path", "removed", "created"}, ...].
#[unsafe(no_mangle)]
pub extern "C" fn pb_session_overlay_json(s: *mut PbSession, out: *mut *const c_char) -> Status {
    let (st, v) = with(s, std::ptr::null(), |s| {
        let j = s.call(|o| o.overlay_json())?;
        Ok(give_text(s, j))
    });
    put(out, v);
    st
}

/// Stores `len` bytes under (kind, key) with the session (a saved game, a note).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_put_attachment(
    s: *mut PbSession,
    kind: *const c_char,
    key: *const c_char,
    data: *const u8,
    len: usize,
    out_rev: *mut i64,
) -> Status {
    let (st, v) = with(s, 0, |s| {
        let kind = text(s, kind, "kind")?;
        let key = text(s, key, "key")?;
        let bytes = if len == 0 { &[][..] } else if data.is_null() { return Err(Status::InvalidArg) } else {
            // SAFETY: the caller passes `len` readable bytes.
            unsafe { std::slice::from_raw_parts(data, len) }
        };
        s.call(|o| o.put_attachment(kind, key, bytes))
    });
    put(out_rev, v);
    st
}

/// The bytes stored under (kind, key); PB_ERR_NOT_FOUND when there are none.
/// Valid until the next call on the session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pb_session_get_attachment(
    s: *mut PbSession,
    kind: *const c_char,
    key: *const c_char,
    out_data: *mut *const u8,
    out_len: *mut usize,
) -> Status {
    let (st, (p, n)) = with(s, (std::ptr::null(), 0), |s| {
        let kind = text(s, kind, "kind")?;
        let key = text(s, key, "key")?;
        match s.call(|o| o.get_attachment(kind, key))? {
            Some(bytes) => {
                s.out = bytes;
                Ok((s.out.as_ptr(), s.out.len()))
            }
            None => Err(Status::NotFound),
        }
    });
    put(out_data, p);
    put(out_len, n);
    st
}

/// Every script the process loads from now on, and the files they read, come
/// through this session (Petal's process-wide file layer). The session must
/// outlive every VM that loads after this; NULL puts the disk back.
#[unsafe(no_mangle)]
pub extern "C" fn pb_session_use_for_process(s: *mut PbSession) -> Status {
    #[cfg(feature = "session")]
    {
        if s.is_null() {
            petal::source_fs::reset_process_default();
            return Status::Ok;
        }
        return with(s, (), |s| s.call(|o| o.use_for_process())).0;
    }
    #[cfg(not(feature = "session"))]
    {
        let _ = s;
        Status::InvalidArg
    }
}

impl PbSession {
    #[cfg(feature = "session")]
    fn call<T>(&mut self, f: impl FnOnce(&imp::Open) -> Result<T, String>) -> Result<T, Status> {
        if let Some(e) = &self.error
            && !self.inner.is_open()
        {
            let e = e.to_string_lossy().into_owned();
            return Err(self.fail(e));
        }
        f(&self.inner).map_err(|e| self.fail(e))
    }

    #[cfg(not(feature = "session"))]
    fn call<T>(&mut self, _f: impl FnOnce(&imp::Open) -> Result<T, String>) -> Result<T, Status> {
        Err(self.fail("sessions are not available in this build (the bridge's `session` feature is off)"))
    }
}

/// Without the `session` feature: the calls' shape, so they compile; `call`
/// never runs one.
#[cfg(not(feature = "session"))]
#[allow(dead_code)]
mod imp {
    pub struct Open;
    type R<T> = Result<T, String>;
    impl Open {
        pub fn info_json(&self) -> R<String> { unreachable!() }
        pub fn rev(&self) -> R<i64> { unreachable!() }
        pub fn read(&self, _: &str) -> R<Option<Vec<u8>>> { unreachable!() }
        pub fn version(&self, _: &str) -> R<Option<String>> { unreachable!() }
        pub fn list_dir(&self, _: &str) -> R<Option<String>> { unreachable!() }
        pub fn write(&self, _: &str, _: &[u8], _: &str) -> R<i64> { unreachable!() }
        pub fn remove(&self, _: &str, _: &str) -> R<i64> { unreachable!() }
        pub fn log_json(&self) -> R<String> { unreachable!() }
        pub fn overlay_json(&self) -> R<String> { unreachable!() }
        pub fn put_attachment(&self, _: &str, _: &str, _: &[u8]) -> R<i64> { unreachable!() }
        pub fn get_attachment(&self, _: &str, _: &str) -> R<Option<Vec<u8>>> { unreachable!() }
        pub fn use_for_process(&self) -> R<()> { unreachable!() }
    }
}

#[cfg(feature = "session")]
mod imp {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use petal_session::{EditReason, SessionStatus, SessionStore};
    use petal_session_fs::{SessionFs, lock};
    use serde_json::{Value, json};

    pub struct Open {
        store: Option<Arc<Mutex<SessionStore>>>,
        name: String,
        root: PathBuf,
    }

    fn err(e: impl std::fmt::Display) -> String {
        e.to_string()
    }

    pub fn start(root: &str, name: &str, opts: &str) -> Result<(), String> {
        let store = SessionStore::open(root).map_err(err)?;
        let mut o = petal_session::StartOptions::default();
        if !opts.trim().is_empty() {
            let v: Value = serde_json::from_str(opts).map_err(|e| format!("options_json: {e}"))?;
            let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
            o.purpose = s("purpose");
            o.owner = s("owner");
            o.from = s("from");
            o.freeze = v.get("freeze").and_then(Value::as_bool).unwrap_or(false);
        }
        store.start(name, &o).map(|_| ()).map_err(err)
    }

    impl Open {
        pub fn none() -> Open {
            Open { store: None, name: String::new(), root: PathBuf::new() }
        }

        pub fn new(root: &str, name: &str) -> Result<Open, String> {
            let store = SessionStore::open(root).map_err(err)?;
            let info = store.get(name).map_err(err)?;
            if info.status != SessionStatus::Open {
                return Err(format!("session `{name}` is {}, not open", info.status.as_str()));
            }
            let root = store.root().to_path_buf();
            Ok(Open { store: Some(Arc::new(Mutex::new(store))), name: name.to_string(), root })
        }

        pub fn is_open(&self) -> bool {
            self.store.is_some()
        }

        fn store(&self) -> Result<std::sync::MutexGuard<'_, SessionStore>, String> {
            self.store.as_ref().map(|s| lock(s)).ok_or_else(|| "the session did not open".to_string())
        }

        /// A path as the caller gave it, relative to the root unless absolute.
        fn path(&self, p: &str) -> PathBuf {
            let p = Path::new(p);
            if p.is_absolute() { p.to_path_buf() } else { self.root.join(p) }
        }

        pub fn info_json(&self) -> Result<String, String> {
            let i = self.store()?.get(&self.name).map_err(err)?;
            Ok(json!({"name": i.name, "status": i.status.as_str(), "rev": i.rev, "owner": i.owner,
                      "purpose": i.purpose, "files": i.files_touched, "root": self.root.display().to_string()})
                .to_string())
        }

        pub fn rev(&self) -> Result<i64, String> {
            self.store()?.rev(&self.name).map_err(err)
        }

        pub fn read(&self, p: &str) -> Result<Option<Vec<u8>>, String> {
            self.store()?.read(&self.name, self.path(p)).map_err(err)
        }

        pub fn version(&self, p: &str) -> Result<Option<String>, String> {
            self.store()?.file_hash(&self.name, self.path(p)).map_err(err)
        }

        pub fn list_dir(&self, p: &str) -> Result<Option<String>, String> {
            let store = self.store()?;
            let dir = self.path(p);
            if !store.is_dir(&self.name, &dir).map_err(err)? {
                return Ok(None);
            }
            let mut entries = store.list_dir(&self.name, &dir).map_err(err)?;
            entries.sort();
            let rows: Vec<Value> = entries
                .iter()
                .filter(|e| !(e.is_dir && e.name == petal_session::PETAL_DIR))
                .map(|e| json!({"name": e.name, "dir": e.is_dir}))
                .collect();
            Ok(Some(Value::Array(rows).to_string()))
        }

        fn reason(why: &str, tool: &str) -> Result<EditReason, String> {
            let mut r = EditReason::new(tool, "");
            if why.trim().is_empty() {
                return Ok(r);
            }
            let v: Value = serde_json::from_str(why).map_err(|e| format!("why_json: {e}"))?;
            let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
            if let Some(t) = s("tool") {
                r.tool = t;
            }
            r.reason = s("reason").unwrap_or_default();
            r.author = s("author");
            r.meta = v.get("meta").filter(|m| !m.is_null()).map(Value::to_string);
            r.expected_rev = v.get("expected_rev").and_then(Value::as_i64);
            Ok(r)
        }

        pub fn write(&self, p: &str, bytes: &[u8], why: &str) -> Result<i64, String> {
            let r = Self::reason(why, "host write")?;
            self.store()?.write(&self.name, self.path(p), bytes, &r).map_err(err)
        }

        pub fn remove(&self, p: &str, why: &str) -> Result<i64, String> {
            let r = Self::reason(why, "host remove")?;
            self.store()?.remove(&self.name, self.path(p), &r).map_err(err)
        }

        pub fn log_json(&self) -> Result<String, String> {
            let log = self.store()?.log(&self.name).map_err(err)?;
            let rows: Vec<Value> = log
                .iter()
                .map(|e| {
                    json!({"seq": e.seq, "path": e.path, "tool": e.tool, "reason": e.reason, "author": e.author,
                           "meta": e.meta.as_deref().and_then(|m| serde_json::from_str::<Value>(m).ok()),
                           "at": e.at, "undone": e.undone,
                           "created": e.before_hash.is_none(), "removed": e.after_hash.is_none()})
                })
                .collect();
            Ok(Value::Array(rows).to_string())
        }

        pub fn overlay_json(&self) -> Result<String, String> {
            let rows: Vec<Value> = self
                .store()?
                .overlay(&self.name)
                .map_err(err)?
                .iter()
                .map(|o| json!({"path": o.path, "removed": o.hash.is_none(), "created": o.base_hash.is_none()}))
                .collect();
            Ok(Value::Array(rows).to_string())
        }

        pub fn put_attachment(&self, kind: &str, key: &str, bytes: &[u8]) -> Result<i64, String> {
            self.store()?.put_attachment(&self.name, kind, key, bytes, None).map_err(err)
        }

        pub fn get_attachment(&self, kind: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self.store()?.get_attachment(&self.name, kind, key).map_err(err)?.map(|a| a.value))
        }

        pub fn use_for_process(&self) -> Result<(), String> {
            let store = self.store.clone().ok_or("the session did not open")?;
            petal::source_fs::set_process_default(Arc::new(SessionFs::new(store, &self.name)));
            Ok(())
        }
    }
}
