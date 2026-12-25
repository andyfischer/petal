//! The `state` a `petal run` loads before the script and saves after it:
//! from `--state-storage <file>`, or from the session the run is in.

use std::cell::Cell;
use std::sync::Arc;

use crate::cli::session::{self, ActiveSession, DEFAULT_STATE};
use crate::cli::die;
use crate::env::{Env, state_name_list};
use crate::program::ProgramId;
use crate::stack::StackKey;

/// `petal run` without `--state-storage`, on a script that declares `state`:
/// say on stderr that it will not carry over, as it does from frame to frame
/// in every other host.
pub(super) fn warn_state_not_stored(env: &Env, pid: ProgramId) {
    let names = env.declared_state_names(pid);
    if names.is_empty() {
        return;
    }
    eprintln!(
        "warning: this script declares `state` ({}), and `petal run` does not keep state \
         between runs: every run starts from the initial values. \
         `petal run --save s.json <file>` saves it after the run, and \
         `petal run --from s.json <file>` goes on from there.",
        state_name_list(&names)
    );
}

/// The `state` a run keeps: `--state-storage <file>`, else the session's. Every
/// host `petal run` drives loads it before the first run or frame and saves it
/// after one that finished, so a UI app's state is kept as a script's is.
///
/// A state that cannot be used ends the process with a message.
pub struct StoredState(Store);

enum Store {
    File(String),
    /// `--from` and `--save`: a file that is only read, and one that is only
    /// written.
    Files { from: Option<String>, save: Option<String> },
    Session(SessionState),
}

impl StoredState {
    /// What the state options of a command line name: `--state-storage`'s file,
    /// `--state`'s name, `--no-state`. `None` when the run keeps no state.
    pub fn from_options(
        storage: Option<&str>,
        name: Option<&str>,
        no_state: bool,
        json: bool,
    ) -> Option<Self> {
        let session = session_state(storage, name, no_state, json);
        match storage {
            Some(path) => Some(Self(Store::File(path.to_string()))),
            None => session.map(|s| Self(Store::Session(s))),
        }
    }

    /// [`from_options`](Self::from_options), and `--from` and `--save`, which
    /// stand in for the other three.
    pub fn from_flags(
        storage: Option<&str>,
        from: Option<&str>,
        save: Option<&str>,
        name: Option<&str>,
        no_state: bool,
        json: bool,
    ) -> Option<Self> {
        for (flag, path) in [("--state-storage", storage), ("--save", save)] {
            if let Some(path) = path {
                check_folder(json, flag, path);
            }
        }
        if from.is_none() && save.is_none() {
            return Self::from_options(storage, name, no_state, json);
        }
        if storage.is_some() || name.is_some() {
            die(
                json,
                "--from and --save name the files a run reads and writes its state in; they do \
                 not go with --state-storage or --state",
                "state-storage",
            );
        }
        Some(Self(Store::Files {
            from: from.map(str::to_string),
            save: save.map(str::to_string),
        }))
    }

    pub(super) fn from_run_opts(o: &crate::cli::RunOpts) -> Option<Self> {
        Self::from_flags(
            o.state_storage.as_deref(),
            o.state_from.as_deref(),
            o.state_save.as_deref(),
            o.state_name.as_deref(),
            o.no_state,
            o.json,
        )
    }

    /// Whether a finished run writes its state.
    pub(super) fn saves(&self) -> bool {
        match &self.0 {
            Store::Files { save, .. } => save.is_some(),
            Store::File(_) | Store::Session(_) => true,
        }
    }

    /// Put the stored state into the stack, before its first run.
    pub fn load(&self, env: &mut Env, json: bool, pid: ProgramId, sid: StackKey) {
        match &self.0 {
            Store::File(path) => load_state_storage(env, json, pid, sid, path),
            Store::Files { from: Some(path), .. } => {
                if !crate::source_fs::exists(path) {
                    die(
                        json,
                        &format!(
                            "--from '{path}': no such file. `petal run --save {path} <file>` \
                             makes one."
                        ),
                        "state-storage",
                    );
                }
                load_state_storage(env, json, pid, sid, path)
            }
            Store::Files { from: None, .. } => {}
            Store::Session(state) => state.load(env, json, pid, sid),
        }
    }

    /// Keep the stack's state, after a run that finished.
    pub fn save(&self, env: &Env, json: bool, pid: ProgramId, sid: StackKey) {
        match &self.0 {
            Store::File(path) | Store::Files { save: Some(path), .. } => {
                save_state_storage(env, json, pid, sid, path)
            }
            Store::Files { save: None, .. } => {}
            Store::Session(state) => state.save(env, json, pid, sid),
        }
    }
}

/// End the command, before anything runs, when the folder a state file goes in
/// does not exist: a long run would otherwise lose its state at the end.
fn check_folder(json: bool, flag: &str, path: &str) {
    let Some(folder) = std::path::Path::new(path).parent() else { return };
    if folder.as_os_str().is_empty() || crate::source_fs::exists(folder) {
        return;
    }
    die(
        json,
        &format!("{flag} '{path}': there is no folder '{}'. Make it first; nothing was run.", folder.display()),
        "state-storage",
    );
}

/// The session state a run loads and saves: under an active session (and
/// without `--state-storage`, which names a file instead, or `--no-state`),
/// the one `--state` names. `--state` with no session is refused.
fn session_state(
    storage: Option<&str>,
    name: Option<&str>,
    no_state: bool,
    json: bool,
) -> Option<SessionState> {
    let session = session::active();
    if session.is_none() && name.is_some() {
        die(
            json,
            "--state names a state kept in a session; run in one with --session <name> or \
             PETAL_SESSION, or use --state-storage <file>",
            "state-storage",
        );
    }
    if storage.is_some() || no_state {
        return None;
    }
    Some(SessionState {
        session: session?,
        key: name.unwrap_or(DEFAULT_STATE).to_string(),
        frozen: Cell::new(false),
    })
}

/// A session's named state, for one run (see [`session_state`]).
struct SessionState {
    session: Arc<dyn ActiveSession>,
    key: String,
    /// Set by [`load`](Self::load): a frozen state is replayed, never saved.
    frozen: Cell<bool>,
}

impl SessionState {
    fn label(&self) -> String {
        format!("session state '{}'", self.key)
    }

    fn load(&self, env: &mut Env, json: bool, pid: ProgramId, sid: StackKey) {
        let label = self.label();
        match self.session.load_state(&self.key) {
            Ok(None) => {}
            Ok(Some((bytes, frozen))) => {
                self.frozen.set(frozen);
                let text = String::from_utf8_lossy(&bytes);
                let advice = format!(
                    "Replace it with `petal session state save {0}`, or remove it with \
                     `petal session state rm {0}` to start from the script's initial values.",
                    self.key
                );
                load_state_text(env, json, pid, sid, &label, &advice, &text);
            }
            Err(e) => die(json, &format!("Cannot load {label}: {e}"), "state-storage"),
        }
    }

    fn save(&self, env: &Env, json: bool, pid: ProgramId, sid: StackKey) {
        // A script with no `state` has nothing to keep; storing an empty
        // document would only bump the session's rev on every run.
        if env.declared_state_names(pid).is_empty() {
            return;
        }
        if crate::cli::set_values::active() {
            eprintln!("{} was not saved: --set is for this run only", self.label());
            return;
        }
        if self.frozen.get() {
            eprintln!(
                "{} is frozen: the run replayed it and it was not saved",
                self.label()
            );
            return;
        }
        let Some(text) = state_document(env, pid, sid) else {
            return;
        };
        if let Err(e) = self.session.save_state(&self.key, text.as_bytes()) {
            die(
                json,
                &format!("Cannot save {}: {e}", self.label()),
                "state-storage",
            );
        }
    }
}

/// `--state-storage <file>`, before the run: put the file's state into the
/// stack. A file that does not exist yet, or is empty, is a first run. One that
/// cannot be used ends the command before the script runs, so a bad file is
/// never run past and then overwritten.
fn load_state_storage(
    env: &mut Env,
    json: bool,
    pid: ProgramId,
    sid: StackKey,
    path: &str,
) {
    let label = format!("state storage '{path}'");
    let text = match crate::source_fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => cannot_load(
            json,
            &label,
            &format!("it cannot be read ({e})"),
            FILE_ADVICE,
        ),
    };
    load_state_text(env, json, pid, sid, &label, FILE_ADVICE, &text);
}

const FILE_ADVICE: &str =
    "Use a different file, or delete this one to start from the script's initial values.";

/// Put a state document (`label` names where it came from) into the stack.
/// Empty text is a first run. One that cannot be used ends the command with
/// `advice`.
fn load_state_text(
    env: &mut Env,
    json: bool,
    pid: ProgramId,
    sid: StackKey,
    label: &str,
    advice: &str,
    text: &str,
) {
    if text.trim().is_empty() {
        return;
    }
    let document: serde_json::Value = match serde_json::from_str(text) {
        Ok(document) => document,
        Err(e) => cannot_load(json, label, &format!("it is not valid JSON ({e})"), advice),
    };
    match env.load_state_storage(pid, sid, &document) {
        Ok(load) => {
            if !load.dropped.is_empty() {
                eprintln!(
                    "warning: {label} holds state this script does not declare \
                     ({}); it is not loaded and will be removed from the file.",
                    state_name_list(&load.dropped)
                );
            }
        }
        Err(e) => cannot_load(json, label, &e, advice),
    }
}

fn cannot_load(json: bool, label: &str, why: &str, advice: &str) -> ! {
    die(
        json,
        &format!("Cannot load {label}: {why}. {advice}"),
        "state-storage",
    )
}

/// `--state-storage <file>`, after a run that finished: write every state slot
/// back, creating the file. A value JSON cannot hold (a function, a host
/// handle) is warned about and left out, so its `state` starts from its initial
/// value next run.
fn save_state_storage(env: &Env, json: bool, pid: ProgramId, sid: StackKey, path: &str) {
    let Some(text) = state_document(env, pid, sid) else {
        return;
    };
    let why = crate::source_fs::EditReason::new("run --state-storage", "save state after a run");
    if let Err(e) = crate::source_fs::write(path, text, &why) {
        die(
            json,
            &format!("Cannot write state storage '{path}': {e}"),
            "state-storage",
        );
    }
}

/// The stack's state as the JSON document state storage holds, warning
/// about each value that cannot be kept.
fn state_document(env: &Env, pid: ProgramId, sid: StackKey) -> Option<String> {
    let save = env.save_state_storage(pid, sid);
    for (name, what) in &save.skipped {
        eprintln!(
            "warning: state `{name}` holds {what}, which cannot be saved to state storage; it \
             will start from its initial value on the next run."
        );
    }
    let mut text = serde_json::to_string_pretty(&save.document).ok()?;
    text.push('\n');
    Some(text)
}
