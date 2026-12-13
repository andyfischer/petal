//! Which programs a session's edits are analyzed in, and compiling them on
//! each side.
//!
//! A module is never analyzed alone: what an edit to it can change depends
//! on who calls it. So the programs are the changed `.ptl` files and every
//! project file that imports one (directly or through other modules),
//! keeping only the ones no other of them imports — the outermost programs,
//! which include the rest.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::env::Env;
use crate::program::{Program, ProgramId};
use crate::source_fs::{self, SourceFs};

use super::Ctx;
use super::text::ChangedFile;

/// The project directory (see [`super::ImpactOpts::project_root`]).
pub(crate) fn project_root(session: &Arc<dyn SourceFs>, changed: &[PathBuf], given: Option<&Path>) -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_default();
    if let Some(root) = given {
        let root = if root.is_relative() { cwd.join(root) } else { root.to_path_buf() };
        return source_fs::canonical_key(&root);
    }
    let abs: Vec<PathBuf> = changed
        .iter()
        .map(|p| source_fs::canonical_key(&if p.is_relative() { cwd.join(p) } else { p.clone() }))
        .collect();
    if let Some(first) = abs.first() {
        let _scope = source_fs::enter(session.clone());
        if let Some(manifest) = crate::package::find_manifest(first)
            && let Some(dir) = manifest.parent()
        {
            return dir.to_path_buf();
        }
    }
    // The deepest directory every changed path is under.
    let mut common: Option<PathBuf> = None;
    for p in &abs {
        let dir = p.parent().map(Path::to_path_buf).unwrap_or_else(|| p.clone());
        common = Some(match common {
            None => dir,
            Some(c) => {
                let mut c = c;
                while !dir.starts_with(&c) {
                    if !c.pop() {
                        break;
                    }
                }
                c
            }
        });
    }
    common.unwrap_or(cwd)
}

/// `p` made absolute against the project root, in the overlay's key form.
pub(crate) fn absolute(root: &Path, p: &Path) -> PathBuf {
    let joined = if p.is_relative() { root.join(p) } else { p.to_path_buf() };
    source_fs::canonical_key(&joined)
}

/// The most files the import discovery looks at; a project bigger than this
/// is analyzed in the changed files' own programs only (plus `entries`).
const MAX_SCAN: usize = 20_000;

/// Directories the discovery does not descend into.
fn skipped_dir(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "target" | "node_modules" | "dist" | "vendor")
}

/// Every `.ptl` file under `root` on either side.
fn project_sources(ctx: &Ctx) -> Vec<PathBuf> {
    let mut out: BTreeSet<PathBuf> = BTreeSet::new();
    for fs in [&ctx.session, &ctx.base] {
        let mut stack = vec![ctx.root.clone()];
        while let Some(dir) = stack.pop() {
            if out.len() > MAX_SCAN {
                break;
            }
            let Ok(entries) = fs.list_dir(&dir) else { continue };
            for e in entries {
                if e.is_dir {
                    if !skipped_dir(&e.name) {
                        stack.push(e.path);
                    }
                } else if e.name.ends_with(".ptl") {
                    out.insert(source_fs::canonical_key(&e.path));
                }
            }
        }
    }
    out.into_iter().collect()
}

/// Whether `text` may import a module whose file stem is `stem`: it has an
/// `import` and the stem as a whole word. A cheap filter; a compile confirms.
fn may_import(text: &str, stem: &str) -> bool {
    if !text.contains("import") {
        return false;
    }
    let bytes = text.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut from = 0;
    while let Some(i) = text[from..].find(stem) {
        let at = from + i;
        let end = at + stem.len();
        let before = at == 0 || !word(bytes[at - 1]);
        let after = end >= bytes.len() || !word(bytes[end]);
        if before && after {
            return true;
        }
        from = end;
    }
    false
}

fn stem(p: &Path) -> Option<String> {
    p.file_stem().map(|s| s.to_string_lossy().into_owned())
}

/// The programs to analyze, outermost first by path.
pub(crate) fn entries(ctx: &Ctx, files: &[ChangedFile]) -> Vec<PathBuf> {
    if !ctx.opts.entries.is_empty() {
        return ctx.opts.entries.iter().map(|p| absolute(&ctx.root, p)).collect();
    }
    let changed: Vec<PathBuf> = files
        .iter()
        .filter(|f| f.is_ptl && f.report.status != "unchanged")
        .map(|f| f.abs.clone())
        .collect();
    let manifest_changed = files.iter().any(|f| f.is_manifest && f.report.status != "unchanged");
    if changed.is_empty() && !manifest_changed {
        return Vec::new();
    }
    let sources = project_sources(ctx);
    let read = |p: &Path| -> String {
        ctx.session
            .read_text(p)
            .or_else(|_| ctx.base.read_text(p))
            .unwrap_or_default()
    };
    let texts: BTreeMap<PathBuf, String> = sources.iter().map(|p| (p.clone(), read(p))).collect();

    // Candidates: the changed files, and whatever may import one of them or
    // of the candidates found so far.
    let mut candidates: BTreeSet<PathBuf> = changed.iter().cloned().collect();
    if manifest_changed && changed.is_empty() {
        // A manifest edit changes resolution for every program: analyze them
        // all (they are confirmed below like any other candidate).
        candidates.extend(sources.iter().cloned());
    }
    let mut frontier: Vec<String> = candidates.iter().filter_map(|p| stem(p)).collect();
    let mut seen_stems: BTreeSet<String> = frontier.iter().cloned().collect();
    while let Some(s) = frontier.pop() {
        for (p, text) in &texts {
            if candidates.contains(p) || !may_import(text, &s) {
                continue;
            }
            candidates.insert(p.clone());
            if let Some(st) = stem(p)
                && seen_stems.insert(st.clone())
            {
                frontier.push(st);
            }
        }
    }

    // Confirm by compiling: what each candidate is really made of.
    let changed_set: BTreeSet<PathBuf> = changed.iter().cloned().collect();
    let mut made_of: BTreeMap<PathBuf, BTreeSet<PathBuf>> = BTreeMap::new();
    for c in &candidates {
        let mut files: BTreeSet<PathBuf> = BTreeSet::new();
        files.insert(c.clone());
        for fs in [&ctx.session, &ctx.base] {
            if !fs.is_file(c) {
                continue;
            }
            if let Ok(compiled) = compile(ctx, fs, c, true) {
                files.extend(compiled.program().map(|p| program_files(p, c)).unwrap_or_default());
            }
        }
        made_of.insert(c.clone(), files);
    }
    let relevant: Vec<&PathBuf> = made_of
        .iter()
        .filter(|(p, files)| manifest_changed || changed_set.contains(*p) || files.iter().any(|f| changed_set.contains(f)))
        .map(|(p, _)| p)
        .collect();
    relevant
        .iter()
        .filter(|p| {
            !relevant
                .iter()
                .any(|q| q != *p && made_of[*q].contains(**p))
        })
        .map(|p| (*p).clone())
        .collect()
}

/// The files a compiled program is made of, by origin. `entry` is the file
/// it was compiled from: a program that imports nothing carries no file
/// table, and its entry file may carry no origin.
pub(crate) fn program_files(p: &Program, entry: &Path) -> BTreeSet<PathBuf> {
    (0..p.source_map.files.len().max(1))
        .filter_map(|i| file_origin(p, i, entry))
        .collect()
}

/// Where file `i` of a compiled program was read from (see
/// [`program_files`]).
pub(crate) fn file_origin(p: &Program, i: usize, entry: &Path) -> Option<PathBuf> {
    match p.source_map.files.get(i).and_then(|f| f.origin.as_ref()) {
        Some(o) => Some(source_fs::canonical_key(o)),
        None if i == 0 => Some(source_fs::canonical_key(entry)),
        None => None,
    }
}

/// A program compiled in its own `Env`, which owns it.
pub(crate) struct Compiled {
    pub env: Env,
    pub pid: ProgramId,
}

impl Compiled {
    pub fn program(&self) -> Option<&Program> {
        self.env.get_program(self.pid)
    }
}

/// An `Env` reading through `fs`, set up as the options say.
pub(crate) fn new_env(ctx: &Ctx, fs: &Arc<dyn SourceFs>, check_only: bool) -> Env {
    let mut env = Env::new();
    env.set_source_fs(fs.clone());
    env.set_check_only(check_only);
    // The analysis reads what is there; it fetches nothing.
    env.set_install_on_demand(false);
    for dir in &ctx.opts.include_dirs {
        env.add_module_path(dir.clone());
    }
    if let Some(setup) = &ctx.opts.env_setup {
        setup(&mut env);
    }
    env
}

/// Compile `entry` as it reads through `fs`.
pub(crate) fn compile(ctx: &Ctx, fs: &Arc<dyn SourceFs>, entry: &Path, check_only: bool) -> Result<Compiled, String> {
    let _scope = source_fs::enter(fs.clone());
    let source = fs
        .read_text(entry)
        .map_err(|e| format!("cannot read {}: {e}", entry.display()))?;
    let mut env = new_env(ctx, fs, check_only);
    let pid = env.load_program_at(&source, entry)?;
    Ok(Compiled { env, pid })
}
