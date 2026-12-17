//! `petal session diff`: what a session's edits can change.
//!
//! The analysis is core's ([`petal::session_impact::impact`]); it compares
//! two file layers over the paths that differ. This file picks the layers
//! ([`Layers`]):
//!
//! - **session**: the session's view ([`SessionFs`]).
//! - **base**: the same view with the overlay taken away, which is the freeze
//!   snapshot for a frozen session and the live disk otherwise
//!   ([`SessionStore::read_base`]). It is built as the session's view with
//!   each overlaid file replaced by its base content, not as a bare
//!   `DiskFs`, so a frozen session's untouched files read the snapshot on
//!   both sides and only the session's own edits differ.
//! - with `--against <other>`: the other session's view. That is how a fork
//!   is compared with its parent: only the edits made since the fork.
//!
//! The report is printed (the summary paragraph, then the details, or the
//! JSON of `docs/schemas/session-impact.schema.json` with `--json`) and
//! stored with the session as its latest impact report (an attachment of
//! kind [`IMPACT_REPORT_KIND`], which GC keeps however old it is).
//! `interfere` and `merge` build the same reports through [`session_impact`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use petal::cli::session::{DEFAULT_STATE, DynamicDiff};
use petal::session_impact::{self, DynamicOpts, ImpactOpts, ImpactReport, Level};
use petal::source_fs::{OverlayFs, SourceFs};
use petal_session::{IMPACT_REPORT_KIND, SessionStore, hash_bytes};

use super::{SessionFs, die, existing, ok_or_die, print_json, report};

/// The attachment key the latest impact report is stored under.
pub(super) const REPORT_KEY: &str = "latest";

/// The two sides of a session's diff and the project-relative paths whose
/// content differs between them.
pub(super) struct Layers {
    pub base: Arc<dyn SourceFs>,
    pub session: Arc<dyn SourceFs>,
    pub changed: Vec<String>,
}

/// `name`'s view, over a connection of its own.
fn view(root: &Path, name: &str) -> Arc<dyn SourceFs> {
    let store = SessionStore::open(root)
        .unwrap_or_else(|e| die(&format!("cannot open the session store: {e}")));
    Arc::new(SessionFs::new(Arc::new(Mutex::new(store)), name))
}

fn view_hash(store: &SessionStore, name: &str, path: &str) -> Option<String> {
    ok_or_die(store.file_hash(name, path))
}

/// The layers of `name`'s diff: against its base, or against session
/// `against`.
pub(super) fn layers(store: &SessionStore, name: &str, against: Option<&str>) -> Layers {
    let root = store.root().to_path_buf();
    let session = view(&root, name);
    if let Some(other) = against {
        existing(store, other);
        let base = view(&root, other);
        // A path either session overlays is the only kind whose views can
        // differ (both fall through to the same disk otherwise; two frozen
        // snapshots can differ too, which this does not look for).
        let mut paths: BTreeSet<String> = BTreeSet::new();
        for s in [name, other] {
            paths.extend(ok_or_die(store.overlay(s)).into_iter().map(|e| e.path));
        }
        let changed = paths
            .into_iter()
            .filter(|p| view_hash(store, name, p) != view_hash(store, other, p))
            .collect();
        return Layers {
            base,
            session,
            changed,
        };
    }
    let base = OverlayFs::labeled(view(&root, name), format!("base of session `{name}`"));
    let mut changed = Vec::new();
    for entry in ok_or_die(store.overlay(name)) {
        let original = ok_or_die(store.read_base(name, &entry.path));
        let path = root.join(&entry.path);
        match &original {
            Some(bytes) => base.set(&path, bytes.clone()),
            None => base.set_deleted(&path),
        }
        if original.as_deref().map(hash_bytes) != entry.hash {
            changed.push(entry.path);
        }
    }
    Layers {
        base: Arc::new(base),
        session,
        changed,
    }
}

/// What [`session_impact`] is asked for, beyond the session.
#[derive(Default, Clone)]
pub(super) struct DiffRequest {
    pub level: Option<Level>,
    pub against: Option<String>,
    pub dynamic: Option<DynamicOpts>,
}

/// `name`'s impact report. Stored as the session's latest impact report
/// unless it is a diff against another session (which is not the session's
/// own change set).
pub(super) fn session_impact(store: &SessionStore, name: &str, req: &DiffRequest) -> ImpactReport {
    let info = existing(store, name);
    let layers = layers(store, name, req.against.as_deref());
    let root = store.root().to_path_buf();
    let changed: Vec<PathBuf> = layers.changed.iter().map(|p| root.join(p)).collect();
    let report = session_impact::impact(
        layers.base,
        layers.session,
        &changed,
        ImpactOpts {
            level: req.level.unwrap_or(Level::Effects),
            project_root: Some(root),
            dynamic: req.dynamic.clone(),
            session: Some(name.to_string()),
            rev: Some(info.rev.max(0) as u64),
            ..ImpactOpts::default()
        },
    );
    if req.against.is_none()
        && let Ok(json) = serde_json::to_vec(&report)
    {
        // An abandoned session takes no attachments; the report is still
        // printed, only not kept.
        let _ = store.put_attachment(name, IMPACT_REPORT_KIND, REPORT_KEY, &json, None);
    }
    report
}

/// Each changed file's content in `name`'s view (`None` = deleted there),
/// keyed by the report's paths: what `interfere` needs to tell an identical
/// edit from a conflicting one.
pub(super) fn changed_contents(
    store: &SessionStore,
    name: &str,
    report: &ImpactReport,
) -> BTreeMap<String, Option<String>> {
    report
        .files
        .iter()
        .map(|f| {
            let content = ok_or_die(store.read(name, &f.path))
                .map(|b| String::from_utf8_lossy(&b).into_owned());
            (f.path.clone(), content)
        })
        .collect()
}

/// `--level` and nothing else, as `interfere` and `merge` take it.
pub(super) fn at_level(level: Option<Level>) -> DiffRequest {
    DiffRequest {
        level,
        ..DiffRequest::default()
    }
}

/// `petal session diff`.
pub(super) fn handle(store: &SessionStore, name: &str, req: &DiffRequest, hunks: bool, json: bool) {
    let report = session_impact(store, name, req);
    if json {
        print_json(&serde_json::to_value(&report).unwrap_or_default());
        return;
    }
    // A frozen session's diff is against its snapshot, which does not move.
    if req.against.is_none() && !existing(store, name).frozen {
        let stale = ok_or_die(store.status(name)).stale().len();
        if stale > 0 {
            eprintln!(
                "note: {stale} file(s) of session `{name}` are stale (the disk moved since the \
                 session first touched them); this diff is against the disk as it is now. \
                 'petal session rebase' first to see only the session's own edits."
            );
        }
    }
    print!("{}", report::render(&report, hunks));
}

/// The inputs of a `--dynamic` run: the state it starts from and how often
/// it runs.
pub(super) fn dynamic_opts(store: &SessionStore, name: &str, dynamic: &DynamicDiff) -> DynamicOpts {
    let key = dynamic.state.as_deref().unwrap_or(DEFAULT_STATE);
    let state = match ok_or_die(store.get_state(name, key)) {
        Some(bytes) => Some(serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            die(&format!(
                "state `{key}` of session `{name}` is not a state document: {e}"
            ))
        })),
        None if dynamic.state.is_some() => die(&format!(
            "session `{name}` has no state named `{key}` (see 'petal session state list')"
        )),
        None => None,
    };
    DynamicOpts {
        label: Some(if state.is_some() {
            format!("state `{key}`")
        } else {
            "the initial state".to_string()
        }),
        state,
        runs: dynamic.runs,
        ..DynamicOpts::default()
    }
}
