//! The `state` a `petal run` loads before the script and saves after it:
//! from `--state-storage <file>`, or from the session the run is in.

use std::cell::Cell;
use std::sync::Arc;

use crate::cli::session::{self, ActiveSession, DEFAULT_STATE};
use crate::cli::{RunOpts, die};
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
        "warning: this script declares `state` ({}), and 'petal run' does not keep state \
         between runs: every run starts from the initial values. Re-run with \
         --state-storage <file> to save state to a file and load it on the next run.",
        state_name_list(&names)
    );
}

/// The session state a run loads and saves: under an active session (and
/// without `--state-storage`, which names a file instead, or `--no-state`),
/// the one `--state` names. `--state` with no session is refused.
pub(super) fn session_state(opts: &RunOpts, json: bool) -> Option<SessionState> {
    let session = session::active();
    if session.is_none() && opts.state_name.is_some() {
        die(
            json,
            "--state names a state kept in a session; run in one with --session <name> or \
             PETAL_SESSION, or use --state-storage <file>",
            "state-storage",
        );
    }
    if opts.state_storage.is_some() || opts.no_state {
        return None;
    }
    Some(SessionState {
        session: session?,
        key: opts
            .state_name
            .clone()
            .unwrap_or_else(|| DEFAULT_STATE.to_string()),
        frozen: Cell::new(false),
    })
}

/// A session's named state, for one run (see [`session_state`]).
pub(super) struct SessionState {
    session: Arc<dyn ActiveSession>,
    key: String,
    /// Set by [`load`](Self::load): a frozen state is replayed, never saved.
    frozen: Cell<bool>,
}

impl SessionState {
    fn label(&self) -> String {
        format!("session state '{}'", self.key)
    }

    pub(super) fn load(&self, env: &mut Env, json: bool, pid: ProgramId, sid: StackKey) {
        let label = self.label();
        match self.session.load_state(&self.key) {
            Ok(None) => {}
            Ok(Some((bytes, frozen))) => {
                self.frozen.set(frozen);
                let text = String::from_utf8_lossy(&bytes);
                let advice = format!(
                    "Replace it with 'petal session state save {0}', or remove it with \
                     'petal session state rm {0}' to start from the script's initial values.",
                    self.key
                );
                load_state_text(env, json, pid, sid, &label, &advice, &text);
            }
            Err(e) => die(json, &format!("Cannot load {label}: {e}"), "state-storage"),
        }
    }

    pub(super) fn save(&self, env: &Env, json: bool, pid: ProgramId, sid: StackKey) {
        // A script with no `state` has nothing to keep; storing an empty
        // document would only bump the session's rev on every run.
        if env.declared_state_names(pid).is_empty() {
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
pub(super) fn load_state_storage(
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
pub(super) fn save_state_storage(env: &Env, json: bool, pid: ProgramId, sid: StackKey, path: &str) {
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
