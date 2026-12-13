//! `petal session diff`: what a session's edits can change.
//!
//! petal session diff [<name>] [--level text|syntax|ir|flow|state|visible|effects]
//!                    [--against <session>] [--dynamic [--state <name>] [--runs <n>]]
//!                    [--hunks] [--json]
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
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use petal::session_impact::{self, DynamicOpts, ImpactOpts, ImpactReport, Level};
use petal::source_fs::{OverlayFs, SourceFs};
use petal_session::{IMPACT_REPORT_KIND, SessionStore, hash_bytes};

use super::{Ctx, SessionFs, die, ok_or_die, print_json};

/// The attachment key the latest impact report is stored under.
pub(super) const REPORT_KEY: &str = "latest";

/// The two sides of a session's diff and the project-relative paths whose
/// content differs between them.
pub(super) struct Layers {
    pub base: Arc<dyn SourceFs>,
    pub session: Arc<dyn SourceFs>,
    pub changed: Vec<String>,
}

fn open(root: &std::path::Path) -> Arc<Mutex<SessionStore>> {
    let store = SessionStore::open(root)
        .unwrap_or_else(|e| die(&format!("cannot open the session store: {e}")));
    Arc::new(Mutex::new(store))
}

fn view_hash(store: &SessionStore, name: &str, path: &str) -> Option<String> {
    ok_or_die(store.file_hash(name, path))
}

/// The layers of `name`'s diff: against its base, or against session
/// `against`.
pub(super) fn layers(store: &SessionStore, name: &str, against: Option<&str>) -> Layers {
    let root = store.root().to_path_buf();
    let session: Arc<dyn SourceFs> = Arc::new(SessionFs::new(open(&root), name));
    if let Some(other) = against {
        super::existing(store, other);
        let base: Arc<dyn SourceFs> = Arc::new(SessionFs::new(open(&root), other));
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
    let base = OverlayFs::labeled(
        Arc::new(SessionFs::new(open(&root), name)),
        format!("base of session `{name}`"),
    );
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
    let info = super::existing(store, name);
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

/// A tiny argument reader for the subcommands in this directory: flags
/// with values, switches, and positionals in order.
pub(super) struct Args {
    pub positional: Vec<String>,
    values: BTreeMap<String, Vec<String>>,
    switches: BTreeSet<String>,
}

impl Args {
    /// `valued` flags take the next argument (or `--flag=value`); `switches`
    /// take none. Anything else starting with `--` is an error.
    pub fn parse(command: &str, args: &[String], valued: &[&str], switches: &[&str]) -> Args {
        let mut out = Args {
            positional: Vec::new(),
            values: BTreeMap::new(),
            switches: BTreeSet::new(),
        };
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            if let Some((flag, value)) = arg.split_once('=')
                && valued.contains(&flag)
            {
                out.values
                    .entry(flag.to_string())
                    .or_default()
                    .push(value.to_string());
            } else if valued.contains(&arg.as_str()) {
                let Some(value) = it.next() else {
                    die(&format!("'petal session {command}': {arg} needs a value"));
                };
                out.values
                    .entry(arg.clone())
                    .or_default()
                    .push(value.clone());
            } else if switches.contains(&arg.as_str()) {
                out.switches.insert(arg.clone());
            } else if arg.starts_with("--") {
                die(&format!(
                    "'petal session {command}' does not take {arg} (see 'petal help session')"
                ));
            } else {
                out.positional.push(arg.clone());
            }
        }
        out
    }

    pub fn value(&self, flag: &str) -> Option<String> {
        self.values.get(flag).and_then(|v| v.last().cloned())
    }

    pub fn switch(&self, flag: &str) -> bool {
        self.switches.contains(flag)
    }
}

pub(super) fn parse_level(value: Option<String>) -> Option<Level> {
    value.map(|v| {
        Level::parse(&v).unwrap_or_else(|| {
            die(&format!(
                "unknown --level '{v}': text, syntax, ir, flow, state, visible or effects"
            ))
        })
    })
}

pub(super) fn handle(ctx: &Ctx, args: &[String]) {
    let a = Args::parse(
        "diff",
        args,
        &["--level", "--against", "--state", "--runs"],
        &["--json", "--dynamic", "--hunks"],
    );
    if a.positional.len() > 1 {
        die("'petal session diff' takes at most one session name");
    }
    let name = ctx.session_or(&a.positional.first().cloned());
    let store = &ctx.store;
    if !a.switch("--dynamic") && (a.value("--state").is_some() || a.value("--runs").is_some()) {
        die("--state and --runs go with --dynamic");
    }
    let dynamic = a.switch("--dynamic").then(|| {
        let key = a.value("--state");
        let state_key = key
            .clone()
            .unwrap_or_else(|| petal::cli::session::DEFAULT_STATE.to_string());
        let state = match ok_or_die(store.get_state(&name, &state_key)) {
            Some(bytes) => Some(serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                die(&format!(
                    "state `{state_key}` of session `{name}` is not a state document: {e}"
                ))
            })),
            None if key.is_some() => die(&format!(
                "session `{name}` has no state named `{state_key}` (see 'petal session state list')"
            )),
            None => None,
        };
        let runs = a.value("--runs").map(|r| {
            r.parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .unwrap_or_else(|| die(&format!("--runs takes a positive number, not '{r}'")))
        });
        DynamicOpts {
            label: Some(if state.is_some() {
                format!("state `{state_key}`")
            } else {
                "the initial state".to_string()
            }),
            state,
            runs: runs.unwrap_or(1),
            ..DynamicOpts::default()
        }
    });
    let req = DiffRequest {
        level: parse_level(a.value("--level")),
        against: a.value("--against"),
        dynamic,
    };
    let report = session_impact(store, &name, &req);
    if a.switch("--json") {
        print_json(&serde_json::to_value(&report).unwrap_or_default());
        return;
    }
    // A frozen session's diff is against its snapshot, which does not move.
    if req.against.is_none() && !super::existing(store, &name).frozen {
        let stale = ok_or_die(store.status(&name)).stale().len();
        if stale > 0 {
            eprintln!(
                "note: {stale} file(s) of session `{name}` are stale (the disk moved since the \
                 session first touched them); this diff is against the disk as it is now. \
                 'petal session rebase' first to see only the session's own edits."
            );
        }
    }
    print!("{}", render(&report, a.switch("--hunks")));
}

/// Items, at most `max` of them, then "and N more".
fn list(items: &[String], max: usize) -> String {
    let mut s = items
        .iter()
        .take(max)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > max {
        s.push_str(&format!(", and {} more", items.len() - max));
    }
    s
}

/// The human form of a report: the summary paragraph, then a section per
/// level that has something to say.
pub(super) fn render(r: &ImpactReport, hunks: bool) -> String {
    let mut out = String::new();
    let head = match (&r.session, r.rev) {
        (Some(s), Some(rev)) => format!("session `{s}` @ rev {rev}: "),
        _ => String::new(),
    };
    out.push_str(&format!("{head}{}\n", r.summary));
    if r.files.is_empty() {
        out.push_str("\nno changes\n");
        return out;
    }

    out.push_str("\nfiles:\n");
    for f in &r.files {
        let mut what = Vec::new();
        if f.opaque {
            what.push("opaque".to_string());
        }
        if f.binary {
            what.push("binary".to_string());
        }
        if let Some(c) = f.change {
            what.push(match c {
                "none" => "layout only".to_string(),
                "values" => "values only".to_string(),
                "constructs" => "structural".to_string(),
                "full" => match &f.full_reason {
                    Some(why) => format!("unclassified: {why}"),
                    None => "unclassified".to_string(),
                },
                other => other.to_string(),
            });
        }
        let what = if what.is_empty() {
            String::new()
        } else {
            format!("  ({})", what.join(", "))
        };
        out.push_str(&format!("  {:<9} {}{what}\n", f.status, f.path));
        for v in &f.values {
            out.push_str(&format!(
                "      {} {} -> {}  (line {}{})\n",
                v.path.as_deref().unwrap_or(&v.decl),
                v.old,
                v.new,
                v.line,
                if v.config { ", setting" } else { "" }
            ));
        }
        for c in &f.constructs {
            out.push_str(&format!(
                "      {} {} {}  (line {})\n",
                c.edit, c.kind, c.decl, c.line
            ));
        }
        if hunks {
            for h in &f.hunks {
                out.push_str(&format!(
                    "      @@ -{},{} +{},{} @@\n",
                    h.old_start, h.old_lines, h.new_start, h.new_lines
                ));
                for line in &h.lines {
                    out.push_str(&format!("      {line}\n"));
                }
            }
        }
    }

    if !r.changed_decls.is_empty() {
        out.push_str(&format!(
            "\nchanged declarations: {}\n",
            list(&r.changed_decls, 20)
        ));
    }
    for p in &r.programs {
        let mut bits = Vec::new();
        if let Some(e) = &p.base_error {
            bits.push(format!("base does not compile: {e}"));
        }
        if let Some(e) = &p.session_error {
            bits.push(format!("session does not compile: {e}"));
        }
        match (p.ir_equal, p.ir_identical) {
            (Some(true), Some(true)) => bits.push("IR identical".into()),
            (Some(true), _) => bits.push("IR equal modulo names (a no-op refactor)".into()),
            (Some(false), _) if !p.differing_functions.is_empty() => bits.push(format!(
                "IR differs in {}",
                list(&p.differing_functions, 10)
            )),
            (Some(false), _) => bits.push("IR differs".into()),
            _ => {}
        }
        out.push_str(&format!("program {}: {}\n", p.entry, bits.join("; ")));
    }
    if let (Some(fp), Some(reach)) = (&r.footprint, &r.reach) {
        out.push_str(&format!("\nwrites: {}\n", list(&fp.decls, 20)));
        out.push_str(&format!(
            "reaches: {} declaration(s){}\n",
            reach.decls.len(),
            if reach.decls.is_empty() {
                String::new()
            } else {
                format!(": {}", list(&reach.decls, 20))
            }
        ));
        if !reach.state_keys.is_empty() {
            out.push_str(&format!("reaches state: {}\n", list(&reach.state_keys, 20)));
        }
    }
    if let Some(un) = &r.unchanged_guaranteed {
        out.push_str(&format!(
            "guaranteed unchanged: {} of {} declarations",
            un.decls, un.decls_total
        ));
        if un.emit_sites_total > 0 {
            out.push_str(&format!(
                ", {} of {} emit sites",
                un.emit_sites, un.emit_sites_total
            ));
        }
        out.push('\n');
    }
    if let Some(st) = &r.state {
        let mut bits = Vec::new();
        if !st.added.is_empty() {
            bits.push(format!("added {}", st.added.join(", ")));
        }
        if !st.removed.is_empty() {
            bits.push(format!("removed {}", st.removed.join(", ")));
        }
        for rn in &st.renamed {
            bits.push(format!("renamed {} -> {}", rn.from, rn.to));
        }
        if !st.written_by_reach.is_empty() {
            bits.push(format!(
                "written by reached code: {}",
                st.written_by_reach.join(", ")
            ));
        }
        if !st.transfer.lost.is_empty() {
            bits.push(format!(
                "a running program would lose {}",
                st.transfer.lost.join(", ")
            ));
        }
        if !bits.is_empty() {
            out.push_str(&format!("state: {}\n", bits.join("; ")));
        }
    }
    if let Some(v) = &r.visible
        && !v.reached.is_empty()
    {
        out.push_str(&format!("emit sites reached: {}\n", list(&v.reached, 20)));
    }
    if let Some(d) = &r.dynamic {
        out.push_str(&format!(
            "dynamic ({} run(s) on {}): {} site(s) changed{}{}\n",
            d.runs,
            d.inputs.as_deref().unwrap_or("the given inputs"),
            d.emit_sites_changed.len(),
            if d.emit_sites_changed.is_empty() {
                String::new()
            } else {
                format!(": {}", list(&d.emit_sites_changed, 20))
            },
            if d.printed_changed {
                "; printed output differs"
            } else {
                ""
            }
        ));
        if !d.changed_unreached.is_empty() {
            out.push_str(&format!(
                "  changed without being statically reached: {}\n",
                list(&d.changed_unreached, 20)
            ));
        }
        for e in &d.errors {
            out.push_str(&format!("  run error: {e}\n"));
        }
    }
    if let Some(e) = &r.effects {
        for n in &e.new_natives {
            out.push_str(&format!(
                "newly calls {}{}\n",
                n.name,
                if n.effects.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", n.effects.join(", "))
                }
            ));
        }
        if !e.dropped_natives.is_empty() {
            out.push_str(&format!(
                "no longer calls {}\n",
                e.dropped_natives.join(", ")
            ));
        }
    }
    if !r.caveats.is_empty() {
        out.push_str("\ncaveats:\n");
        for c in &r.caveats {
            let at =
                c.at.as_ref()
                    .or(c.decl.as_ref())
                    .map(|a| format!(" {a}"))
                    .unwrap_or_default();
            out.push_str(&format!("  {}{at}: {}\n", c.kind, c.note));
        }
    }
    out
}
