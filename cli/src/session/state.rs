//! Session-scoped runtime state: the `"state"` attachments a session keeps,
//! what `petal run` loads and saves under a session ([`SessionState`], the
//! binary's [`ActiveSession`]), and `petal session state …`.
//!
//! A state is the JSON document `--state-storage` writes, stored under a
//! name. Because it lives with the session, two sessions running the same
//! game never fight over one state file, and an agent can use a session for
//! state alone: fork a state, freeze it, and replay every run from it, with
//! no code change at all.

use std::sync::{Arc, Mutex};

use petal::cli::session::{ActiveSession, StateCommand};
use petal_session::{STATE_KIND, SessionStore};

use petal_session_fs::lock;
use super::{Ctx, die, ok_or_die, print_json, read_content};

/// The active session, as core's `petal run` and `--json` outputs see it.
pub struct SessionState {
    pub store: Arc<Mutex<SessionStore>>,
    pub name: String,
}

impl ActiveSession for SessionState {
    fn json(&self) -> serde_json::Value {
        match lock(&self.store).get(&self.name) {
            Ok(info) => serde_json::json!({
                "name": info.name,
                "rev": info.rev,
                "status": info.status.as_str(),
                "frozen": info.frozen,
                "files_overlaid": info.files_touched,
            }),
            Err(_) => serde_json::json!({ "name": self.name }),
        }
    }

    fn load_state(&self, key: &str) -> Result<Option<(Vec<u8>, bool)>, String> {
        lock(&self.store)
            .get_attachment(&self.name, STATE_KIND, key)
            .map(|a| a.map(|a| (a.value, a.info.frozen)))
            .map_err(|e| e.to_string())
    }

    fn save_state(&self, key: &str, document: &[u8]) -> Result<(), String> {
        lock(&self.store)
            .put_state(&self.name, key, document)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// `petal session state …`.
pub(super) fn handle(ctx: &Ctx, command: &StateCommand) {
    let store = &ctx.store;
    let name = ctx.session();
    let done = |rev, what: String| println!("{what} (rev {})", ok_or_die(rev));
    let get = |key: &str| {
        ok_or_die(store.get_state(&name, key))
            .unwrap_or_else(|| die(&format!("no state named `{key}` in session `{name}`")))
    };
    match command {
        StateCommand::List { json } => {
            let states = ok_or_die(store.list_states(&name));
            if *json {
                let rows: Vec<_> = states
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "name": s.key, "size": s.size, "frozen": s.frozen,
                            "rev": s.rev, "updated_at": s.updated_at,
                        })
                    })
                    .collect();
                print_json(&serde_json::json!({ "session": name, "states": rows }));
                return;
            }
            if states.is_empty() {
                println!("no state in session `{name}`");
            }
            for s in states {
                let frozen = if s.frozen { "  frozen" } else { "" };
                println!("{:<20} {:>8} bytes{frozen}", s.key, s.size);
            }
        }
        StateCommand::Show { key } => print!("{}", String::from_utf8_lossy(&get(key))),
        StateCommand::Save { key, from_file } => {
            let document = read_content(from_file.as_deref());
            // The document `petal run` would load: refuse what it would
            // refuse to parse, before it is stored.
            if let Err(e) = serde_json::from_slice::<serde_json::Value>(&document) {
                die(&format!(
                    "the state is not valid JSON ({e}); it is the document --state-storage writes"
                ));
            }
            done(
                store.put_state(&name, key, &document),
                format!("saved state `{key}` in session `{name}`"),
            );
        }
        StateCommand::Export { key, to } => {
            let value = get(key);
            match to {
                // Out of the session: the file goes to the real disk, where
                // `--state-storage` without a session reads it.
                Some(file) => {
                    std::fs::write(file, &value)
                        .unwrap_or_else(|e| die(&format!("cannot write {file}: {e}")));
                    println!("exported state `{key}` to {file}");
                }
                None => print!("{}", String::from_utf8_lossy(&value)),
            }
        }
        StateCommand::Fork { from, to, freeze } => done(
            store.copy_attachment(&name, STATE_KIND, from, to, *freeze, None),
            format!(
                "forked state `{from}` to `{to}`{}",
                if *freeze { " (frozen)" } else { "" }
            ),
        ),
        StateCommand::Freeze { key } => done(
            store.set_attachment_frozen(&name, STATE_KIND, key, true, None),
            format!("froze state `{key}`: runs replay it and never save it"),
        ),
        StateCommand::Unfreeze { key } => done(
            store.set_attachment_frozen(&name, STATE_KIND, key, false, None),
            format!("unfroze state `{key}`"),
        ),
        StateCommand::Rm { key } => done(
            store.remove_attachment(&name, STATE_KIND, key, None),
            format!("removed state `{key}`"),
        ),
    }
}
