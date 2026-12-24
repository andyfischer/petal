//! `garden --session <name>`: panels run in a Petal session.
//!
//! A session (`petal session …`, kept in the project's `.petal/sessions.db`) is
//! a set of edits over the project, plus saved `state`. Under one, every
//! `panel(...)` script inside the project is read from the session, with what it
//! imports, and hot-reloads when the session changes. `--state <name>` starts
//! those panels from a state saved there, at launch and on every
//! `POST /panel/reset`.
//!
//! Only panels see it. Editors read and save the disk as always, so a session
//! never reaches a file except through `petal session commit`; for the same
//! reason an editor on a session panel's script does not drive that panel.
//! Garden never saves a panel's state by itself: `POST /session/state` does.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use garden_script::PanelHost;
use petal::source_fs::SourceFs;
use petal_session::{find_project_root, SessionStore, DB_FILE, PETAL_DIR};
use petal_session_fs::{lock, SessionFs};

/// Selects a session when `--session` is not given, as for `petal`.
const SESSION_ENV: &str = "PETAL_SESSION";

static ACTIVE: OnceLock<PanelSession> = OnceLock::new();

struct PanelSession {
    store: Arc<Mutex<SessionStore>>,
    files: Arc<dyn SourceFs>,
    name: String,
    /// The saved state panels start from.
    state: Option<String>,
}

/// Put this process's panels in the session `--session` or `PETAL_SESSION`
/// names, if either does. Call once, before any panel loads.
pub fn install(session: Option<String>, state: Option<String>) -> Result<(), String> {
    let name = session.or_else(|| std::env::var(SESSION_ENV).ok().filter(|s| !s.is_empty()));
    let Some(name) = name else {
        return match state {
            Some(_) => Err("--state names a state kept in a session; add --session <name>".into()),
            None => Ok(()),
        };
    };
    let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let session = PanelSession::open(&here, &name, state)?;
    if let Some(line) = session.files.describe() {
        eprintln!("garden: {line}");
    }
    ACTIVE
        .set(session)
        .map_err(|_| "a session is already selected".to_string())
}

/// Load the panel script at `path`, from the session if there is one.
pub fn load_panel(path: &Path) -> Result<PanelHost, String> {
    match ACTIVE.get() {
        Some(session) => session.load_panel(path),
        None => PanelHost::load(path),
    }
}

/// [`PanelHost::stub`], watching the file where [`load_panel`] would read it.
pub fn stub_panel(path: &Path) -> Result<PanelHost, String> {
    match ACTIVE.get() {
        Some(session) => PanelHost::stub_from(path, session.files.clone()),
        None => PanelHost::stub(path),
    }
}

/// Whether the active session covers `path`.
pub fn holds(path: &Path) -> bool {
    ACTIVE.get().is_some_and(|session| session.holds(path))
}

/// Keep `host`'s state in the active session as `name`. Returns the slots left
/// out because they can't be saved.
pub fn save_state(host: &PanelHost, name: &str) -> Result<Vec<(String, String)>, String> {
    ACTIVE
        .get()
        .ok_or("no session: start garden with --session <name>")?
        .save_state(host, name)
}

impl PanelSession {
    fn open(dir: &Path, name: &str, state: Option<String>) -> Result<PanelSession, String> {
        let root = find_project_root(dir);
        // Opening a store creates it, and a misplaced launch should not.
        if !root.join(PETAL_DIR).join(DB_FILE).is_file() {
            return Err(format!(
                "no sessions in {}: start garden in the project of session `{name}`",
                root.display()
            ));
        }
        let store = SessionStore::open(&root).map_err(|e| e.to_string())?;
        store.get(name).map_err(|e| e.to_string())?;
        let store = Arc::new(Mutex::new(store));
        let session = PanelSession {
            files: Arc::new(SessionFs::new(store.clone(), name)),
            store,
            name: name.to_string(),
            state,
        };
        // A mistyped name should stop the launch, not look like a fresh start.
        session.state_document()?;
        Ok(session)
    }

    fn holds(&self, path: &Path) -> bool {
        lock(&self.store).rel(path).is_ok()
    }

    /// The document `--state` names, as it is now.
    fn state_document(&self) -> Result<Option<serde_json::Value>, String> {
        let Some(key) = &self.state else {
            return Ok(None);
        };
        let bytes = lock(&self.store)
            .get_state(&self.name, key)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                format!(
                    "no state named `{key}` in session `{}`; see 'petal session state list'",
                    self.name
                )
            })?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("state `{key}` is not valid JSON: {e}"))
    }

    fn load_panel(&self, path: &Path) -> Result<PanelHost, String> {
        let mut host = PanelHost::load_from(path, self.files.clone())?;
        if self.holds(path) {
            if let Some(document) = self.state_document()? {
                host.load_state_storage(&document)
                    .map_err(|e| format!("cannot start from the saved state: {e}"))?;
            }
        }
        Ok(host)
    }

    fn save_state(&self, host: &PanelHost, name: &str) -> Result<Vec<(String, String)>, String> {
        if !self.holds(host.path()) {
            return Err(format!(
                "{} is outside the project of session `{}`",
                host.path().display(),
                self.name
            ));
        }
        let (document, skipped) = host.save_state_storage();
        let mut text = serde_json::to_string_pretty(&document).map_err(|e| e.to_string())?;
        text.push('\n');
        lock(&self.store)
            .put_state(&self.name, name, text.as_bytes())
            .map_err(|e| e.to_string())?;
        Ok(skipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petal_session::{EditReason, StartOptions};

    const APP: &str = "import ui\nimport ./helper\nstate n = 0\nn = n + helper.step()\nlet seen = n\n";

    /// A project on disk with a session `s` open on it.
    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app.ptl");
        std::fs::write(&app, APP).unwrap();
        std::fs::write(dir.path().join("helper.ptl"), "pub fn step()\n  1\nend\n").unwrap();
        SessionStore::open(dir.path())
            .unwrap()
            .start("s", &StartOptions::default())
            .unwrap();
        (dir, app)
    }

    fn open(dir: &Path, state: Option<&str>) -> Result<PanelSession, String> {
        PanelSession::open(dir, "s", state.map(str::to_string))
    }

    fn edit(dir: &Path, file: &str, old: &str, new: &str) {
        SessionStore::open(dir)
            .unwrap()
            .edit("s", dir.join(file), old, new, false, &EditReason::new("test", ""))
            .unwrap();
    }

    /// Run one frame and read what it counted.
    fn frame(host: &mut PanelHost) -> i64 {
        host.frame(0.016, 0).unwrap();
        host.state_json()["n"].as_i64().unwrap()
    }

    #[test]
    fn a_panel_runs_the_sessions_text_and_reloads_when_it_changes() {
        let (dir, app) = project();
        edit(dir.path(), "helper.ptl", "1", "10");
        let session = open(dir.path(), None).unwrap();
        let mut host = session.load_panel(&app).unwrap();
        assert_eq!(frame(&mut host), 10, "an imported module comes from the session");
        assert!(!host.poll_reload().unwrap(), "nothing changed");

        edit(dir.path(), "helper.ptl", "10", "100");
        assert!(host.poll_reload().unwrap(), "an edit to an import reloads");
        assert_eq!(frame(&mut host), 110, "and keeps the state");
        edit(dir.path(), "app.ptl", "n + helper", "n - helper");
        assert!(host.poll_reload().unwrap(), "so does one to the script");
        assert_eq!(frame(&mut host), 10);

        assert_eq!(std::fs::read_to_string(&app).unwrap(), APP, "the disk is untouched");
    }

    #[test]
    fn a_panel_starts_from_a_state_another_run_saved() {
        let (dir, app) = project();
        let session = open(dir.path(), None).unwrap();
        let mut host = session.load_panel(&app).unwrap();
        for _ in 0..5 {
            frame(&mut host);
        }
        assert!(session.save_state(&host, "five").unwrap().is_empty());

        let from = open(dir.path(), Some("five")).unwrap();
        for _ in 0..2 {
            // Twice: a reset loads the panel again, and starts there again.
            assert_eq!(frame(&mut from.load_panel(&app).unwrap()), 6);
        }
        assert_eq!(frame(&mut session.load_panel(&app).unwrap()), 1, "without --state");
    }

    #[test]
    fn a_frozen_state_is_not_overwritten() {
        let (dir, app) = project();
        let session = open(dir.path(), None).unwrap();
        let mut host = session.load_panel(&app).unwrap();
        frame(&mut host);
        session.save_state(&host, "kept").unwrap();
        lock(&session.store).freeze_state("s", "kept").unwrap();
        frame(&mut host);
        assert!(session.save_state(&host, "kept").unwrap_err().contains("frozen"));
        let from = open(dir.path(), Some("kept")).unwrap();
        assert_eq!(frame(&mut from.load_panel(&app).unwrap()), 2);
    }

    #[test]
    fn a_script_only_the_session_has_still_opens() {
        let (dir, _) = project();
        let new = dir.path().join("new.ptl");
        SessionStore::open(dir.path())
            .unwrap()
            .write("s", &new, b"import ui\nstate n = 41\nn = n + 1\n", &EditReason::new("test", ""))
            .unwrap();
        let mut host = open(dir.path(), None).unwrap().load_panel(&new).unwrap();
        assert_eq!(frame(&mut host), 42);
        assert!(!host.poll_reload().unwrap());
    }

    /// A broken script comes up by itself once the session's copy is fixed.
    #[test]
    fn a_stub_watches_the_session() {
        let (dir, app) = project();
        edit(dir.path(), "app.ptl", "let seen = n", "let seen = (");
        let session = open(dir.path(), None).unwrap();
        session.load_panel(&app).unwrap_err();
        let mut host = PanelHost::stub_from(&app, session.files.clone()).unwrap();
        edit(dir.path(), "app.ptl", "let seen = (", "let seen = n");
        assert!(host.poll_reload().unwrap());
        assert_eq!(frame(&mut host), 1);
    }

    #[test]
    fn a_panel_outside_the_project_is_left_alone() {
        let (dir, app) = project();
        let session = open(dir.path(), None).unwrap();
        let mut host = session.load_panel(&app).unwrap();
        frame(&mut host);
        session.save_state(&host, "one").unwrap();

        let other = tempfile::tempdir().unwrap();
        let script = other.path().join("other.ptl");
        std::fs::write(&script, "import ui\nstate n = 7\nn = n + 1\n").unwrap();
        let from = open(dir.path(), Some("one")).unwrap();
        let mut host = from.load_panel(&script).unwrap();
        assert_eq!(frame(&mut host), 8);
        from.save_state(&host, "x").unwrap_err();
    }

    #[test]
    fn a_wrong_name_stops_the_launch() {
        let (dir, _) = project();
        assert!(open(dir.path(), Some("nope")).err().unwrap().contains("no state named `nope`"));
        assert!(PanelSession::open(dir.path(), "t", None).is_err());

        let empty = tempfile::tempdir().unwrap();
        assert!(open(empty.path(), None).err().unwrap().contains("no sessions in"));
        assert!(!empty.path().join(PETAL_DIR).exists(), "and creates no store");
    }
}
