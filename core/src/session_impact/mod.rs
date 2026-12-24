//! What a session's edits can change: the impact report behind
//! `petal session diff`, the interference check behind `petal session
//! interfere`, and the declaration-level three-way merge that commit, rebase
//! and merge try before a line merge.
//!
//! A session (docs/standard-docs/sessions.md) is an overlay on a project: the
//! same files, some of them edited. Reading its diff as text says what was
//! typed; what a person (or an agent deciding whether two explorations can be
//! combined) needs is what the edit *reaches*. [`impact`] answers in levels,
//! each more expensive and more informative than the one before
//! ([`Level`]); `opts.level` caps the work:
//!
//! 1. **text** — per-file hunks. Files Petal does not read are marked
//!    opaque: a session may hold anything under the project root, but only
//!    Petal sources take part in the analysis.
//! 2. **syntax** — per-file [`SourceChange`](crate::source_diff::SourceChange):
//!    `none` is a layout or comment edit and changes nothing; `values` lists
//!    the literals with their binding paths; `constructs` the top-level
//!    declarations added, removed or changed.
//! 3. **ir** — base and session compiled and compared. `ir_equal` is
//!    [`ir_equivalent_modulo_names`](crate::ir_equiv::ir_equivalent_modulo_names):
//!    a proven no-op refactor (a rename, an extract, a reformat), with the
//!    strict comparison beside it.
//! 4. **flow** — the forward dataflow walk `petal graph --direction forward`
//!    makes ([`Program::trace_dependents`](crate::program::Program::trace_dependents)),
//!    seeded with every term the edit wrote and carried across calls, then
//!    closed over declarations with the static classifier's dependency sets.
//!    The result is a *footprint* (what the session writes) and a *reach*
//!    (what those writes can affect), and everything outside the reach is
//!    reported as guaranteed unchanged — with the places the walk had to
//!    stop listed as caveats, never rounded off.
//! 5. **state** — `state` slots added, removed or renamed, the slots reached
//!    code writes, and whether a running program would keep its state across
//!    a transfer onto the session's program.
//! 6. **visible** — the emit (draw) call sites inside the reach; every other
//!    one emits the same thing given the same inputs. With
//!    [`ImpactOpts::dynamic`], both versions are run on the same state and
//!    bindings and their output is diffed per call site.
//! 7. **effects** — natives the session newly calls, with their effect rows.
//!
//! The report is advice for whoever merges, not a gate (the sessions plan,
//! Q12): it says what it proves and what it only suspects, and the caveats
//! are what separates the two.
//!
//! Nothing here knows about the session store. The caller hands over two
//! [`SourceFs`] layers — the base (usually the disk) and the session — and
//! the paths that differ; `core-sdk/petal-session` supplies those, and the
//! CLI renders the result.

mod dynamic;
mod flow;
mod interfere;
mod merge;
mod programs;
mod text;

use crate::cold_sort::ColdSort;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use crate::env::Env;
use crate::source_fs::SourceFs;

pub use interfere::{Evidence, Interference, Verdict, interfere};
pub use merge::{Conflicts, MergeConflict, merge3};

/// A hook that prepares every `Env` the analysis compiles or runs in:
/// registering a host's natives, adding packages. The CLI needs none; a host
/// whose programs call natives only it provides passes one so their effect
/// rows (and the emit sites they make) are known.
pub type EnvSetup = Arc<dyn Fn(&mut Env) + Send + Sync>;

/// How far the analysis goes. Each level includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Text = 1,
    Syntax = 2,
    Ir = 3,
    Flow = 4,
    State = 5,
    Visible = 6,
    Effects = 7,
}

impl Level {
    /// Every level, cheapest first.
    pub const ALL: [Level; 7] = [
        Level::Text,
        Level::Syntax,
        Level::Ir,
        Level::Flow,
        Level::State,
        Level::Visible,
        Level::Effects,
    ];

    /// The name `--level` takes. `visual` is accepted for `visible`, the
    /// spelling the plan's CLI table uses.
    pub fn parse(s: &str) -> Option<Level> {
        Some(match s {
            "text" => Level::Text,
            "syntax" => Level::Syntax,
            "ir" => Level::Ir,
            "flow" | "dataflow" => Level::Flow,
            "state" => Level::State,
            "visible" | "visual" => Level::Visible,
            "effects" | "all" => Level::Effects,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Text => "text",
            Level::Syntax => "syntax",
            Level::Ir => "ir",
            Level::Flow => "flow",
            Level::State => "state",
            Level::Visible => "visible",
            Level::Effects => "effects",
        }
    }
}

/// What [`impact`] is asked to do.
#[derive(Clone)]
pub struct ImpactOpts {
    /// The highest level to compute. Default: everything.
    pub level: Level,
    /// The project directory: what paths in the report are relative to, and
    /// what counts as "the project's code" (an emit site in a package the
    /// project depends on is not one of the project's). Default: the
    /// directory of the nearest `petal.toml` above the first changed path,
    /// else the deepest directory every changed path is under.
    pub project_root: Option<PathBuf>,
    /// The programs to analyze. Empty (the default): every changed `.ptl`
    /// file and every project file that imports one, keeping only the files
    /// no other one of them imports (a module is analyzed as part of the
    /// programs that use it).
    pub entries: Vec<PathBuf>,
    /// Package directories, as `-I` gives them.
    pub include_dirs: Vec<PathBuf>,
    /// Run both versions and diff what they emit (level 6).
    pub dynamic: Option<DynamicOpts>,
    /// The session's name and revision, copied into the report.
    pub session: Option<String>,
    pub rev: Option<u64>,
    /// Prepares every `Env` the analysis makes. See [`EnvSetup`].
    pub env_setup: Option<EnvSetup>,
}

impl Default for ImpactOpts {
    fn default() -> Self {
        ImpactOpts {
            level: Level::Effects,
            project_root: None,
            entries: Vec::new(),
            include_dirs: Vec::new(),
            dynamic: None,
            session: None,
            rev: None,
            env_setup: None,
        }
    }
}

impl std::fmt::Debug for ImpactOpts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImpactOpts")
            .field("level", &self.level)
            .field("project_root", &self.project_root)
            .field("entries", &self.entries)
            .field("include_dirs", &self.include_dirs)
            .field("dynamic", &self.dynamic)
            .field("session", &self.session)
            .field("rev", &self.rev)
            .field("env_setup", &self.env_setup.is_some())
            .finish()
    }
}

/// The inputs of a differential run: both programs start from the same
/// state and see the same bindings, so a difference in what they emit is the
/// session's doing.
#[derive(Debug, Clone)]
pub struct DynamicOpts {
    /// What the inputs are, for the report (`"recording:menu-walk"`).
    pub label: Option<String>,
    /// A state storage document (`petal run --state-storage`'s format) loaded
    /// into both stacks before the first run.
    pub state: Option<serde_json::Value>,
    /// Host bindings, by symbol name, set before every run.
    pub bindings: Vec<(String, serde_json::Value)>,
    /// How many runs (frames) to make; at least one.
    pub runs: u32,
    /// The step budget of one run. A run that does not finish within it is
    /// reported as an error rather than left to spin.
    pub max_steps: u64,
}

impl Default for DynamicOpts {
    fn default() -> Self {
        DynamicOpts {
            label: None,
            state: None,
            bindings: Vec::new(),
            runs: 1,
            max_steps: 50_000_000,
        }
    }
}

// ---------------------------------------------------------------------------
// The report
// ---------------------------------------------------------------------------

/// The report format, `docs/schemas/session-impact.schema.json`.
pub const SCHEMA: &str = "petal-session-impact/1";

/// What a session's edits can change. The JSON form is documented in
/// `docs/schemas/session-impact.schema.json`; [`ImpactReport::summary`] is
/// the one-paragraph rendering for people and agents.
#[derive(Debug, Clone, Serialize)]
pub struct ImpactReport {
    /// [`SCHEMA`]: changes when a consumer would have to read the report
    /// differently.
    pub schema: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rev: Option<u64>,
    /// The highest level computed.
    pub level: Level,
    pub project_root: String,
    /// The text rendering ([`render_summary`]).
    pub summary: String,
    /// Level 1 and 2, per changed file.
    pub files: Vec<FileImpact>,
    /// Level 3, per analyzed program.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<ProgramImpact>,
    /// Every analyzed program compiled to the same IR on both sides, names
    /// aside. `None` below level 3 or when nothing was compiled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ir_equal: Option<bool>,
    /// The declarations the session added, removed or changed, as
    /// `path::name` (`player::PLAYER`; an unnamed top-level statement is
    /// `path::<top-level>`).
    pub changed_decls: Vec<String>,
    /// Level 4: what the session writes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footprint: Option<Footprint>,
    /// Level 4: what those writes can affect (the forward closure).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reach: Option<Reach>,
    /// Level 4: the complement of the reach.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unchanged_guaranteed: Option<Unchanged>,
    /// Where an answer stops being exact. Never dropped.
    pub caveats: Vec<Caveat>,
    /// Level 5.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<StateImpact>,
    /// Level 6, static half: emit sites.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<VisibleImpact>,
    /// Level 6, dynamic half: only with [`ImpactOpts::dynamic`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dynamic: Option<DynamicImpact>,
    /// Level 7.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<EffectsImpact>,
}

/// One changed file.
#[derive(Debug, Clone, Serialize)]
pub struct FileImpact {
    /// Relative to the project root (`/`-separated); absolute when outside it.
    pub path: String,
    /// `modified`, `added`, `removed`, or `unchanged` (listed as changed but
    /// identical on both sides).
    pub status: &'static str,
    /// Petal does not read it (not `.ptl`, `petal.toml` or `petal.lock`):
    /// it takes part in no level past text.
    pub opaque: bool,
    /// Not valid UTF-8 on one side: no hunks.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    pub hunks: Vec<Hunk>,
    /// Level 2, for `.ptl` files: `none`, `values`, `constructs`, `full`,
    /// `added`, `removed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<ValueEdit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub constructs: Vec<ConstructEdit>,
    /// For `full`: why nothing narrower applies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_reason: Option<String>,
    /// Statements both versions have changed order.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reordered: bool,
}

/// One hunk of a line diff, with 3 lines of context. `lines` start with
/// `' '`, `'-'` or `'+'`.
#[derive(Debug, Clone, Serialize)]
pub struct Hunk {
    pub old_start: usize,
    pub old_lines: usize,
    pub new_start: usize,
    pub new_lines: usize,
    pub lines: Vec<String>,
}

/// One literal whose value changed.
#[derive(Debug, Clone, Serialize)]
pub struct ValueEdit {
    /// The binding path (`PLAYER.speed`), when the literal is inside a
    /// top-level `let`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The declaration it is written in (`player::PLAYER`).
    pub decl: String,
    pub old: serde_json::Value,
    pub new: serde_json::Value,
    /// Inside a setting (`tunable(…)`).
    pub config: bool,
    /// 1-based line in the session's text.
    pub line: u32,
}

/// One top-level declaration added, removed or changed.
#[derive(Debug, Clone, Serialize)]
pub struct ConstructEdit {
    /// `fn`, `let`, `tunable let`, `const`, `var`, `state`, `memo`, `enum`,
    /// `class`, `import`, `statement`.
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `path::name`.
    pub decl: String,
    /// `added`, `removed`, `changed`.
    pub edit: &'static str,
    /// 1-based line: in the session's text, or the base's for a removal.
    pub line: u32,
}

/// Level 3 for one program.
#[derive(Debug, Clone, Serialize)]
pub struct ProgramImpact {
    /// The entry file.
    pub entry: String,
    /// The project files the program is made of (the entry and the modules
    /// it imports), on the session side.
    pub files: Vec<String>,
    /// Why a side did not compile. A program that compiles on neither side
    /// is still listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_error: Option<String>,
    /// The same IR with names aside: a proven no-op refactor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ir_equal: Option<bool>,
    /// The same IR, names included ([`crate::ir_equiv::ir_equivalent`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ir_identical: Option<bool>,
    /// The first difference found ([`crate::ir_equiv::IrDiff::to_json`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_difference: Option<serde_json::Value>,
    /// The functions (`path::name`) and files' top-level code
    /// (`path::<top-level>`) whose IR differs, names aside.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub differing_functions: Vec<String>,
}

/// What the session writes.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Footprint {
    pub decls: Vec<String>,
    /// `state` slots the session declared, removed or changed the
    /// declaration of (`path::name`).
    pub state_keys: Vec<String>,
    /// Emit call sites the session itself rewrote, as labels
    /// (`hud.ptl:41 draw_text`).
    pub emit_sites: Vec<String>,
    /// The same sites as ids that survive edits elsewhere in the file
    /// (`hud::draw_hud::draw_text#1`): what [`interfere`] compares.
    pub emit_site_ids: Vec<String>,
    /// Literal edits, as `decl` / binding path / new value: what
    /// [`interfere`] compares to find two sessions setting one literal to
    /// different values.
    pub literals: Vec<LiteralWrite>,
}

/// One literal a session set.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiteralWrite {
    pub decl: String,
    /// The binding path, or `line N` inside the declaration's old text when
    /// the literal has none.
    pub at: String,
    pub old: serde_json::Value,
    pub new: serde_json::Value,
}

/// What the session's writes can affect.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Reach {
    pub decls: Vec<String>,
    pub state_keys: Vec<String>,
    pub emit_sites: Vec<String>,
    pub emit_site_ids: Vec<String>,
    /// Functions whose behaviour may differ (`path::name`).
    pub functions: Vec<String>,
    /// How many IR terms the walk reached, both sides together.
    pub terms: usize,
}

/// The complement of the reach, within the project's code.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Unchanged {
    pub decls: usize,
    pub decls_total: usize,
    pub emit_sites: usize,
    pub emit_sites_total: usize,
    /// The declarations, by name.
    pub decl_names: Vec<String>,
    /// The emit sites, by label.
    pub emit_site_labels: Vec<String>,
}

/// Where the analysis stops being exact.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Caveat {
    /// `var_cell` (the walk crossed a `var`, so it over-approximates),
    /// `host_state` (a `state var` the host may also write),
    /// `dynamic_dispatch` (a call whose target is decided at run time),
    /// `host_read`, `randomness`, `static_only` (the dependency sets say a
    /// declaration may change, the dataflow walk found no path into it),
    /// `opaque_file` (a changed file Petal does not analyze, which a running
    /// program may still read), `unparsed`, `compile_error`, `not_analyzed`
    /// (a changed `.ptl` file no analyzed program includes), `run_error`.
    pub kind: &'static str,
    /// `path:line`, when there is one place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The declaration it is in, when there is one: what [`interfere`]
    /// intersects with the other session's footprint and reach.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decl: Option<String>,
    pub note: String,
}

/// Level 5.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StateImpact {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Pairs the session most likely renamed: `{from, to}`. A rename is a
    /// new slot as far as a running program is concerned.
    pub renamed: Vec<StateRename>,
    /// Slots whose initializer or writers the reach includes.
    pub written_by_reach: Vec<String>,
    /// Declarations were added, removed or renamed.
    pub shape_changed: bool,
    /// What a transfer of a running program onto the session's program
    /// (`Env::transfer_state`) would do.
    pub transfer: StateTransfer,
}

#[derive(Debug, Clone, Serialize)]
pub struct StateRename {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StateTransfer {
    /// Every slot the base declares has a declaration in the session.
    pub keeps_all: bool,
    pub kept: Vec<String>,
    pub lost: Vec<String>,
    /// With a dynamic state document: its slots the session's program has
    /// no declaration for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dropped_from_storage: Vec<String>,
}

/// Level 6, static.
#[derive(Debug, Clone, Default, Serialize)]
pub struct VisibleImpact {
    pub emit_sites_total: usize,
    /// The sites inside the reach, by label.
    pub reached: Vec<String>,
    /// Every other site emits the same thing given the same inputs.
    pub unchanged: usize,
}

/// Level 6, dynamic: both programs run on the same inputs.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DynamicImpact {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<String>,
    pub runs: u32,
    /// Sites whose emitted values differ, by label.
    pub emit_sites_changed: Vec<String>,
    /// Sites that emitted the same values on both sides.
    pub emit_sites_same: usize,
    /// Lines printed differ.
    pub printed_changed: bool,
    /// Emitted values no project call site could be found for, compared as
    /// one list.
    pub unattributed_changed: bool,
    /// Reached statically and changed on these inputs; reached and did not.
    /// A site that changed without being reached would be a hole in the
    /// static walk, and is listed (`changed_unreached`) rather than hidden.
    pub changed_unreached: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

/// Level 7.
#[derive(Debug, Clone, Default, Serialize)]
pub struct EffectsImpact {
    /// Natives the session calls and the base does not.
    pub new_natives: Vec<NativeUse>,
    /// Natives the base calls and the session no longer does.
    pub dropped_natives: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NativeUse {
    pub name: String,
    /// The effect row, as flags: the input classes read (`CLOCK`,
    /// `HOST_DATA`, …) and `emits`, `declares`, `command`, `effect`,
    /// `escapes` (an effect that reaches the host), `probe`, `ticks`,
    /// `const`. Empty for a pure native.
    pub effects: Vec<String>,
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// The impact of a session: what `changed_paths` (the files whose content
/// differs between `base` and `session`) can change. Paths may be absolute
/// or relative to the project root.
///
/// Never fails: a file that does not parse, a program that does not compile,
/// a run that errors are all reported (as a file's `full` change, a
/// program's error, a caveat) and the rest of the report goes on.
pub fn impact(
    base: Arc<dyn SourceFs>,
    session: Arc<dyn SourceFs>,
    changed_paths: &[PathBuf],
    opts: ImpactOpts,
) -> ImpactReport {
    let root = programs::project_root(&session, changed_paths, opts.project_root.as_deref());
    let changed: Vec<PathBuf> = changed_paths
        .iter()
        .map(|p| programs::absolute(&root, p))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let ctx = Ctx {
        root: root.clone(),
        base,
        session,
        opts,
    };

    let mut caveats: Vec<Caveat> = Vec::new();
    // Levels 1 and 2.
    let files: Vec<text::ChangedFile> = changed
        .iter()
        .map(|p| text::changed_file(&ctx, p, &mut caveats))
        .collect();

    let mut report = ImpactReport {
        schema: SCHEMA,
        session: ctx.opts.session.clone(),
        rev: ctx.opts.rev,
        level: ctx.opts.level,
        project_root: root.display().to_string(),
        summary: String::new(),
        files: files.iter().map(|f| f.report.clone()).collect(),
        programs: Vec::new(),
        ir_equal: None,
        changed_decls: Vec::new(),
        footprint: None,
        reach: None,
        unchanged_guaranteed: None,
        caveats: Vec::new(),
        state: None,
        visible: None,
        dynamic: None,
        effects: None,
    };
    let mut changed_decls: BTreeSet<String> = BTreeSet::new();
    for f in &report.files {
        for c in &f.constructs {
            changed_decls.insert(c.decl.clone());
        }
        for v in &f.values {
            changed_decls.insert(v.decl.clone());
        }
        if matches!(f.change, Some("added" | "removed" | "full")) {
            changed_decls.extend(files_decls(&files, &f.path));
        }
    }
    report.changed_decls = changed_decls.into_iter().collect();

    if ctx.opts.level >= Level::Ir {
        flow::run(&ctx, &files, &mut report, &mut caveats);
    }

    caveats.cold_sort();
    caveats.dedup();
    report.caveats = caveats;
    report.summary = render_summary(&report);
    report
}

/// The declarations a whole-file change (an added, removed or unparsable
/// file) writes: every top-level declaration on either side.
fn files_decls(files: &[text::ChangedFile], rel: &str) -> Vec<String> {
    files
        .iter()
        .filter(|f| f.report.path == rel)
        .flat_map(|f| f.base_decls.iter().chain(&f.session_decls).cloned())
        .collect()
}

/// What every level shares: where the project is, the two layers, the
/// options.
pub(crate) struct Ctx {
    pub root: PathBuf,
    pub base: Arc<dyn SourceFs>,
    pub session: Arc<dyn SourceFs>,
    pub opts: ImpactOpts,
}

impl Ctx {
    /// `path` relative to the project root, `/`-separated; the path as
    /// written when it is outside.
    pub fn rel(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(r) => r
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/"),
            Err(_) => path.display().to_string(),
        }
    }

    pub fn in_project(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
    }
}

/// `rel` without its `.ptl`: the module part of a declaration id
/// (`game/hud::draw_hud`).
pub(crate) fn module_of(rel: &str) -> &str {
    rel.strip_suffix(".ptl").unwrap_or(rel)
}

// ---------------------------------------------------------------------------
// Summary
// ---------------------------------------------------------------------------

/// The report as one paragraph: "3 files, values-only in 2. Reaches 4 of 216
/// emit sites. State shape unchanged. 2 caveats."
pub fn render_summary(r: &ImpactReport) -> String {
    let mut parts: Vec<String> = Vec::new();

    let n = r.files.len();
    let opaque = r.files.iter().filter(|f| f.opaque).count();
    let mut head = format!("{} file{}", n, plural(n));
    if opaque > 0 {
        head.push_str(&format!(" ({opaque} opaque)"));
    }
    if r.level >= Level::Syntax {
        let mut by: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &r.files {
            if let Some(c) = f.change {
                *by.entry(c).or_default() += 1;
            }
        }
        let mut kinds: Vec<String> = Vec::new();
        for (key, label) in [
            ("none", "layout-only"),
            ("values", "values-only"),
            ("constructs", "structural"),
            ("full", "unclassified"),
            ("added", "added"),
            ("removed", "removed"),
        ] {
            if let Some(&k) = by.get(key) {
                kinds.push(format!("{label} in {k}"));
            }
        }
        if !kinds.is_empty() {
            head.push_str(", ");
            head.push_str(&kinds.join(", "));
        }
    }
    parts.push(head);

    if let Some(eq) = r.ir_equal {
        parts.push(if eq {
            "IR-equal: a no-op refactor".to_string()
        } else {
            let fns: usize = r.programs.iter().map(|p| p.differing_functions.len()).sum();
            if fns > 0 {
                format!("IR differs in {fns} function{}", plural(fns))
            } else {
                "IR differs".to_string()
            }
        });
    }
    if let (Some(reach), Some(un)) = (&r.reach, &r.unchanged_guaranteed) {
        let mut s = format!(
            "Reaches {} of {} declaration{}",
            reach.decls.len().min(un.decls_total),
            un.decls_total,
            plural(un.decls_total)
        );
        if un.emit_sites_total > 0 || r.level >= Level::Visible {
            s.push_str(&format!(
                " and {} of {} emit site{}",
                reach.emit_sites.len(),
                un.emit_sites_total,
                plural(un.emit_sites_total)
            ));
        }
        parts.push(s);
    }
    if let Some(st) = &r.state {
        parts.push(if !st.shape_changed {
            if st.written_by_reach.is_empty() {
                "State shape unchanged".to_string()
            } else {
                format!(
                    "State shape unchanged; {} slot{} written by reached code",
                    st.written_by_reach.len(),
                    plural(st.written_by_reach.len())
                )
            }
        } else {
            let mut bits = Vec::new();
            if !st.added.is_empty() {
                bits.push(format!("{} added", st.added.len()));
            }
            if !st.removed.is_empty() {
                bits.push(format!("{} removed", st.removed.len()));
            }
            if !st.renamed.is_empty() {
                bits.push(format!("{} renamed", st.renamed.len()));
            }
            let lost = st.transfer.lost.len();
            format!(
                "State shape changed ({}){}",
                bits.join(", "),
                if lost > 0 {
                    format!("; a running program would lose {lost} slot{}", plural(lost))
                } else {
                    String::new()
                }
            )
        });
    }
    if let Some(d) = &r.dynamic {
        let k = d.emit_sites_changed.len();
        parts.push(format!(
            "On {}: {} site{} emitted differently{}",
            d.inputs.as_deref().unwrap_or("the given inputs"),
            k,
            plural(k),
            if d.errors.is_empty() {
                String::new()
            } else {
                format!(" ({} run error{})", d.errors.len(), plural(d.errors.len()))
            }
        ));
    }
    if let Some(e) = &r.effects
        && !e.new_natives.is_empty()
    {
        let names: Vec<&str> = e.new_natives.iter().map(|n| n.name.as_str()).collect();
        parts.push(format!("Newly calls {}", names.join(", ")));
    }
    let c = r.caveats.len();
    parts.push(if c == 0 {
        "No caveats".to_string()
    } else {
        format!("{c} caveat{}", plural(c))
    });

    let mut out = parts.join(". ");
    out.push('.');
    out
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
