//! Rewriting a file's imports: the `old-imports` migration of `petal
//! migrate`, and the `missing-import` rule of `petal lint`
//! (docs/standard-docs/modules/index.md).
//!
//! **`old-imports`** edits the import lines alone and needs only a parse
//! ([`ImportFixer::rewrite_import_lines`]). Each rewrite is safe to run again
//! on its own output. First, a relative path with a `.` or `..` past its
//! start, which the parser rejects, is collapsed (`import ./../lib/x` →
//! `import ../lib/x`); it works on tokens, since the file does not parse
//! until it is done. Then:
//!
//! 1. **A sibling file imported by a bare name becomes a relative import.**
//!    `import level` used to find `level.ptl` beside the importing file; a
//!    bare first segment now always names a package, so that line becomes
//!    `import ./level`. A path that *does* resolve as a package is left alone.
//!    A loose file that was found through `-I <dir>` becomes the relative path
//!    to it.
//! 2. **`import m: *` becomes `import m`.** The plain form binds every export
//!    now; the star form is gone.
//!    A selective import used to bind the module's qualifier as well
//!    (`import m: a` allowed `m.b`); a file that relies on that gains the
//!    plain `import m` it now needs.
//! 3. **An import of a package merged into `core` is deleted.**
//!    `import creative` named the creative-coding builtins (`lerp`, `mag`,
//!    …); `core` declares them now, so the line names nothing
//!    ([`crate::bundled::MERGED_INTO_CORE`]).
//!
//! **`missing-import`** ([`ImportFixer::missing_imports`]) compiles the file
//! (check-only). A bare name that nothing in the file declares or imports,
//! and that exactly one available package (or one module of a package with no
//! module of its own name) exports, needs an `import <package>` line. This is
//! how the import for a host interface, or for a builtin that moved into a
//! package, gets written.
//!
//! "Available" is whatever the [`Env`] the fixer holds can resolve: bundled
//! packages, `-I` / `PETAL_PATH` packages, and anything a host registered.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ast::{ImportDecl, Stmt, StmtKind};
use crate::env::Env;
use crate::rewrite::Splice;
use crate::module::is_relative_import;
use crate::program::{Program, TermOp};
use crate::source_map::ENTRY_FILE;

/// The imports a file is missing.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MissingImports {
    /// Import path → the names that need it (`name`, or `.method()`).
    pub add: BTreeMap<String, Vec<String>>,
    /// Why a name got no import, a line each.
    pub notes: Vec<String>,
}

/// What one pass over one file did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Fixed {
    /// The file's new text (equal to the input when nothing changed).
    pub source: String,
    /// One line per edit, for a human.
    pub changes: Vec<String>,
    /// Things worth saying that are not edits: a name several packages
    /// export, a file that does not compile.
    pub notes: Vec<String>,
}

/// Rewrites imports against what one [`Env`] can resolve.
pub struct ImportFixer {
    env: Env,
    /// Directories old-style code found loose files in (`-I`).
    include_dirs: Vec<PathBuf>,
    /// Bare name → the import paths that export it. Built on first use.
    index: Option<HashMap<String, Vec<String>>>,
    /// Import paths whose exports could not be read while building `index`,
    /// each with the first line of why.
    unreadable: Vec<String>,
    /// Import path → every module importing it loads, itself included.
    loads: HashMap<String, HashSet<String>>,
    /// The project (manifest root) `index` was built for: a project's
    /// `[dependencies]` are importable only from its own files, so the index
    /// is rebuilt when a file of another project comes along.
    index_project: Option<PathBuf>,
    /// Every file [`stage`](Self::stage)d, with its text: what a project's
    /// `[host]` prelude files read as, whatever is on disk.
    staged: Vec<(PathBuf, String)>,
}

/// The opt-out comment: a file carrying `// petal-fix-imports-ignore` on a
/// line of its own has its import lines rewritten like any other, but gets no
/// import *added* for a name nothing in it provides.
pub const IGNORE_FILE: &str = "petal-fix-imports-ignore";

impl ImportFixer {
    /// A fixer that knows the bundled packages and the packages under
    /// `include_dirs`.
    pub fn new(include_dirs: &[PathBuf]) -> Self {
        let mut env = Env::new();
        for dir in include_dirs {
            env.add_module_path(dir.clone());
        }
        Self::with_env(env, include_dirs)
    }

    /// A fixer over a host's own `Env` — one that has its interface packages
    /// registered, so their names can be imported.
    pub fn with_env(mut env: Env, include_dirs: &[PathBuf]) -> Self {
        env.set_check_only(true);
        Self {
            env,
            include_dirs: include_dirs.to_vec(),
            index: None,
            unreadable: Vec::new(),
            loads: HashMap::new(),
            index_project: None,
            staged: Vec::new(),
        }
    }

    /// Rewrites 1 to 3: the import lines of `source`, which lives at `file`
    /// (`None` for text with no path, where only rewrite 2 applies). `Err`
    /// when the text does not parse.
    pub fn rewrite_import_lines(&self, source: &str, file: Option<&Path>) -> Result<Fixed, String> {
        // Rewrite 0, before the parse it would fail: `./../lib/x` → `../lib/x`.
        let (collapsed, collapsed_changes) = collapse_relative_import_paths(source);
        let mut fixed = self.rewrite_parsed_import_lines(&collapsed, file)?;
        fixed.changes.splice(0..0, collapsed_changes);
        Ok(fixed)
    }

    fn rewrite_parsed_import_lines(&self, source: &str, file: Option<&Path>) -> Result<Fixed, String> {
        let (_, stmts) = crate::cst::parse_source(source, ENTRY_FILE)?;
        let chars: Vec<char> = source.chars().collect();
        // (start, end, replacement) in char offsets, in source order.
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut changes = Vec::new();
        // Qualifiers a selective import used to bind and no longer does,
        // that the file still reaches through.
        let lost = lost_qualifiers(&stmts);
        let mut restored: HashSet<&str> = HashSet::new();
        let mut notes = Vec::new();
        for stmt in &stmts {
            let StmtKind::Import(decl) = &stmt.kind else {
                continue;
            };
            let Some(site) = ImportSite::find(&chars, stmt) else {
                continue;
            };
            let line = stmt.span.start.line;
            if crate::bundled::MERGED_INTO_CORE.contains(&decl.module.as_str())
                && file.is_none_or(|f| self.env.resolve_import(&decl.module, f).is_err())
            {
                changes.push(format!(
                    "line {line}: removed `import {}` — `core` declares its builtins now",
                    decl.module
                ));
                edits.push(statement_removal(&chars, stmt));
                continue;
            }
            let qualifier = import_qualifier(decl);
            let mut new_path = file.and_then(|f| self.relative_spelling(&decl.module, f));
            // A bare path that names a package *and* a file beside this one
            // (`import color` next to `color.ptl`, with the bundled `color`
            // package). Before, the sibling won; now the package does. Which
            // one the line means is read off what the file takes from it.
            if new_path.is_none()
                && let Some(f) = file
                && self.package_shadows_sibling(&decl.module, f)
            {
                match self.sibling_was_meant(decl, qualifier, &stmts, f) {
                    Some(true) => new_path = Some(format!("./{}", decl.module)),
                    Some(false) => {}
                    None => notes.push(format!(
                        "line {line}: `import {m}` is the package `{m}`, and a file {m}.ptl sits \
                         beside this one — write `import ./{m}` if the file is meant",
                        m = decl.module
                    )),
                }
            }
            if decl.names.is_some() && lost.contains(qualifier) && restored.insert(qualifier) {
                let path =
                    crate::ast::import_path_source(new_path.as_deref().unwrap_or(&decl.module));
                let alias = if qualifier == crate::ast::module_local_name(&decl.module) {
                    String::new()
                } else {
                    format!(" as {qualifier}")
                };
                changes.push(format!(
                    "line {line}: added `import {path}{alias}` — `{qualifier}.` is used, and a \
                     selective import no longer binds it"
                ));
                let end = (stmt.span.end.offset as usize).min(chars.len());
                // Indentation delimits blocks: the new line starts at the
                // column of the import it follows.
                let margin = " ".repeat((stmt.span.start.column as usize).saturating_sub(1));
                edits.push((end, end, format!("\n{margin}import {path}{alias}")));
            }
            if let Some(new_path) = new_path {
                let new_path = crate::ast::import_path_source(&new_path).into_owned();
                changes.push(format!(
                    "line {line}: `import {}` -> `import {new_path}`",
                    crate::ast::import_path_source(&decl.module)
                ));
                edits.push((site.path.0, site.path.1, new_path));
            }
            if decl.star
                && let Some((start, end)) = site.star
            {
                changes.push(format!(
                    "line {line}: `import {m}: *` -> `import {m}`",
                    m = decl.module
                ));
                edits.push((start, end, String::new()));
            }
        }
        Ok(Fixed {
            source: apply_edits(&chars, edits),
            changes,
            notes,
        })
    }

    /// Whether the bare `import <path>` in `file` resolves to a package while
    /// a file of that name sits beside `file` — and the two are not the same
    /// module (a package's own module, imported by its package name).
    fn package_shadows_sibling(&self, path: &str, file: &Path) -> bool {
        if is_relative_import(path) {
            return false;
        }
        let Some(dir) = file.parent() else {
            return false;
        };
        let sibling = module_file(dir, path);
        if !self.env.source_fs().is_file(&sibling) || self.env.resolve_import(path, file).is_err() {
            return false;
        }
        self.env.resolve_module_file(path, file).map(|p| crate::module::canonical_path(&p))
            != Some(crate::module::canonical_path(&sibling))
    }

    /// For an import whose path names both a package and a sibling file:
    /// `Some(true)` when the file takes something from it the package does
    /// not export, or writes the old `: *` — it was written for the sibling;
    /// `Some(false)` when everything it takes is the package's; `None` when
    /// it takes nothing by name and there is no telling.
    fn sibling_was_meant(
        &self,
        decl: &ImportDecl,
        qualifier: &str,
        stmts: &[Stmt],
        file: &Path,
    ) -> Option<bool> {
        if decl.star {
            return Some(true);
        }
        let mut taken: BTreeSet<String> = decl.names.iter().flatten().cloned().collect();
        if decl.names.is_none() {
            taken.extend(members_reached_through(stmts, qualifier));
        }
        if taken.is_empty() {
            return None;
        }
        let Ok((exports, _)) = self.env.exports_and_modules_of_at(&decl.module, Some(file)) else {
            return None;
        };
        Some(taken.iter().any(|name| !exports.contains(name)))
    }

    /// The relative path `import <path>` in `file` should be written as, when
    /// it is a bare path that names no package but does name a file.
    fn relative_spelling(&self, path: &str, file: &Path) -> Option<String> {
        if is_relative_import(path) {
            return None;
        }
        if self.env.resolve_import(path, file).is_ok() {
            return None;
        }
        let dir = file.parent()?;
        let fs = self.env.source_fs();
        if fs.is_file(&module_file(dir, path)) {
            return Some(format!("./{path}"));
        }
        let dir = crate::module::canonical_path(dir);
        self.include_dirs.iter().find_map(|include| {
            let target = module_file(include, path);
            fs.is_file(&target).then(|| {
                let rel = relative_path(&dir, &crate::module::canonical_path(&target));
                if rel.starts_with("../") {
                    rel
                } else {
                    format!("./{rel}")
                }
            })
        })
    }

    /// Make every later compile see `source` as the contents of `file`,
    /// whatever is on disk. A batch registers each file's rewritten text
    /// before [`add_missing_imports`](Self::add_missing_imports) runs, so the
    /// result does not depend on what has been written yet.
    pub fn stage(&mut self, file: &Path, source: &str) {
        self.env.override_file_source(file, source);
        let file = crate::module::canonical_path(file);
        match self.staged.iter_mut().find(|(p, _)| *p == file) {
            Some((_, text)) => *text = source.to_string(),
            None => self.staged.push((file, source.to_string())),
        }
    }

    /// The names of `missing`, and the packages of `methods`, that the
    /// host of `file` does not put in scope. A project's `petal.toml` may
    /// say what its host provides (`[host]`: packages it binds as implicit
    /// imports, files it joins ahead of each script), and `petal lint` and
    /// `petal lsp` read the file that way; a name that comes from there
    /// needs no import, and adding one would be wrong where the host
    /// defines the name itself. `Err` when the file does not compile the
    /// way its host would compile it: then nothing is known, and nothing
    /// is added.
    fn not_provided_by_host(
        &mut self,
        source: &str,
        file: &Path,
        missing: &mut BTreeSet<String>,
        methods: &mut Vec<(String, &'static str)>,
    ) -> Result<(), String> {
        let open: Vec<(PathBuf, &str)> = self
            .staged
            .iter()
            .map(|(p, text)| (p.clone(), text.as_str()))
            .collect();
        let host = crate::project_host::HostView::for_document(file, &open);
        if host.imports.is_empty() && host.prelude.is_empty() {
            return Ok(());
        }
        methods.retain(|(_, package)| !host.imports.iter().any(|i| i == package));
        if missing.is_empty() {
            return Ok(());
        }
        let joined = host.join(source);
        let program = self
            .env
            .with_tooling_implicit_imports(&host.imports, |env| {
                env.compile_program_diag(crate::program::ProgramId(0), &joined.text, Some(file))
            })
            .map_err(|e| e.to_string().lines().next().unwrap_or_default().to_string())?;
        let still = unresolved_names_where(&program, |span| joined.doc_span(span).is_some());
        missing.retain(|name| still.contains(name));
        Ok(())
    }

    /// Add the imports [`missing_imports`](Self::missing_imports) finds.
    pub fn add_missing_imports(&mut self, source: &str, file: Option<&Path>) -> Fixed {
        let MissingImports { add, notes } = self.missing_imports(source, file);
        let lines: Vec<String> = add
            .keys()
            .map(|path| crate::ast::plain_import_source(path))
            .collect();
        let changes = add
            .iter()
            .map(|(path, names)| {
                format!(
                    "added `{}` (for {})",
                    crate::ast::plain_import_source(path),
                    some_names(names)
                )
            })
            .collect();
        Fixed {
            source: if lines.is_empty() {
                source.to_string()
            } else {
                insert_import_lines(source, &lines)
            },
            changes,
            notes,
        }
    }

    /// The imports `source` needs for the bare names nothing in it provides
    /// (the `missing-import` lint rule). Never fails: for a file that does
    /// not compile, or that the additions would stop from compiling, there
    /// are none, with a note.
    pub fn missing_imports(&mut self, source: &str, file: Option<&Path>) -> MissingImports {
        let unchanged = |notes: Vec<String>| MissingImports {
            add: BTreeMap::new(),
            notes,
        };
        let program = match self.env.compile_program_diag(crate::program::ProgramId(0), source, file) {
            Ok(program) => program,
            Err(e) => {
                let first = e.to_string().lines().next().unwrap_or_default().to_string();
                return unchanged(vec![format!(
                    "does not compile, so no missing imports were looked for: {first}"
                )]);
            }
        };
        // `# petal-fix-imports-ignore` on a line of its own: the file names
        // things no package is meant to provide (a shader's environment, a
        // host this tool cannot see), so a package that happens to export
        // one of them is not what it meant.
        if source.lines().any(|line| {
            crate::trivia::comment_body(line.trim()).is_some_and(|rest| rest.trim() == IGNORE_FILE)
        }) {
            return unchanged(Vec::new());
        }
        let mut missing = unresolved_names(&program);
        let mut methods = builtin_method_calls(source, &program);
        if let Some(file) = file
            && let Err(e) = self.not_provided_by_host(source, file, &mut missing, &mut methods)
        {
            return unchanged(vec![format!(
                "does not compile as its host reads it (`[host]` in petal.toml), so no missing \
                 imports were looked for: {e}"
            )]);
        }
        // What the file already imports is never added again, and a name a
        // module the file imports would provide is not this rewrite's job.
        let already: HashSet<String> = program
            .imports
            .entry
            .iter()
            .map(|i| i.module.clone())
            .collect();
        let mut add: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut notes = Vec::new();
        // `x.name()` used to fall back to any builtin `name(x)`; for a
        // builtin that now lives in a package it does so only where the
        // package is imported, and nothing fails until the line runs.
        for (name, package) in methods {
            if already.contains(package) {
                continue;
            }
            add.entry(package.to_string())
                .or_default()
                .push(format!(".{name}()"));
        }
        if missing.is_empty() && add.is_empty() {
            return unchanged(Vec::new());
        }
        self.export_index(file);
        let index = self.index.as_ref().expect("just built");
        let mut unprovided: Vec<&String> = Vec::new();
        // Names with one provider first: the import one of them adds may be
        // what a name with several providers is waiting for.
        let mut contested: Vec<(&String, &[String])> = Vec::new();
        for name in &missing {
            match index.get(name).map(Vec::as_slice) {
                Some([only]) if !already.contains(only) => {
                    add.entry(only.clone()).or_default().push(name.clone());
                }
                Some([_]) => {}
                None => unprovided.push(name),
                Some(several) => contested.push((name, several)),
            }
        }
        for (name, several) in contested {
            // One of the providers is on its way in already.
            if several.iter().any(|path| add.contains_key(path)) {
                continue;
            }
            // Several packages export the name, but all the others are built
            // on one of them (bloom's `button` over ui's): the file had no
            // import of the others, so the base is the one it meant.
            let base = several.iter().find(|base| {
                several.iter().all(|other| {
                    other == *base
                        || self
                            .loads
                            .get(other)
                            .is_some_and(|loaded| loaded.contains(*base))
                })
            });
            match base {
                Some(base) if !already.contains(base) => {
                    add.entry(base.clone()).or_default().push(name.clone());
                }
                Some(_) => {}
                None => notes.push(format!(
                    "`{name}` is exported by {} — no import added; write the one you mean",
                    several.join(", ")
                )),
            }
        }
        // A package that would not load may be the one a still-missing name
        // is waiting for.
        if !unprovided.is_empty() {
            notes.extend(self.unreadable.iter().map(|problem| {
                format!("{problem} — its exports were not considered")
            }));
        }
        if add.is_empty() {
            return unchanged(notes);
        }
        // A name no package here exports means the file is written for a
        // host this run cannot see (a Garden config script calls `layout`,
        // `editor` and `row`). A package that happens to export one of its
        // other names (`ui` has a `row` too) is then a guess, and a wrong
        // one once the host's own package is in reach: nothing is added.
        if !unprovided.is_empty() {
            let would: Vec<String> = add
                .iter()
                .map(|(path, names)| {
                    format!("`{}` (for {})", crate::ast::plain_import_source(path), some_names(names))
                })
                .collect();
            let names: Vec<String> = unprovided.iter().map(|n| n.to_string()).collect();
            notes.push(format!(
                "{} {} defined nowhere this run can see, so no import was added (not {}): if the \
                 file is written for a host, pass the directory of the host's packages with `-I`",
                some_names(&names),
                if names.len() == 1 { "is" } else { "are" },
                would.join(", ")
            ));
            return unchanged(notes);
        }
        let lines: Vec<String> = add
            .keys()
            .map(|path| crate::ast::plain_import_source(path))
            .collect();
        let fixed = insert_import_lines(source, &lines);
        // The additions have to leave a program that still loads — an import
        // of the package a file is itself part of would be a cycle.
        if let Err(e) = self
            .env
            .compile_program_diag(crate::program::ProgramId(0), &fixed, file)
        {
            let first = e.to_string().lines().next().unwrap_or_default().to_string();
            notes.push(format!(
                "adding {} would not compile ({first}); left as it was",
                lines.join(", ")
            ));
            return unchanged(notes);
        }
        MissingImports { add, notes }
    }

    /// All three rewrites on one file that stands alone.
    pub fn fix(&mut self, source: &str, file: Option<&Path>) -> Result<Fixed, String> {
        let mut first = self.rewrite_import_lines(source, file)?;
        if let Some(file) = file {
            self.stage(file, &first.source);
        }
        let second = self.add_missing_imports(&first.source, file);
        first.source = second.source;
        first.changes.extend(second.changes);
        first.notes.extend(second.notes);
        Ok(first)
    }

    /// Bare name → every import path that would bring it in. A package with a
    /// module of its own name is offered as `import <package>`; one without,
    /// module by module. `core` and `std` are in scope already and are left
    /// out.
    fn export_index(&mut self, file: Option<&Path>) {
        let project = file
            .and_then(|f| self.env.project_of(f).ok().flatten())
            .map(|p| p.root);
        if self.index.is_some() && self.index_project != project {
            self.index = None;
            self.loads.clear();
            self.unreadable.clear();
        }
        if self.index.is_none() {
            self.index_project = project;
            let mut index: HashMap<String, Vec<String>> = HashMap::new();
            let paths = match file {
                Some(file) => self.env.importable_paths_at(file),
                None => self.env.importable_paths(),
            };
            for path in paths {
                let exports = match self.env.exports_and_modules_of_at(&path, file) {
                    Ok((exports, loaded)) => {
                        self.loads.insert(path.clone(), loaded.into_iter().collect());
                        exports
                    }
                    Err(e) => {
                        let first = e.to_string().lines().next().unwrap_or_default().to_string();
                        self.unreadable
                            .push(format!(
                                "`import {}` does not load ({first})",
                                crate::ast::import_path_source(&path)
                            ));
                        continue;
                    }
                };
                for name in exports {
                    index.entry(name).or_default().push(path.clone());
                }
            }
            for paths in index.values_mut() {
                paths.sort();
                paths.dedup();
            }
            self.index = Some(index);
        }
    }
}

/// The bare names the entry file of `program` calls or reads that nothing
/// defines: not a declaration, not an import, not a `core`/`std` builtin.
pub fn unresolved_names(program: &Program) -> BTreeSet<String> {
    unresolved_names_where(program, |_| true)
}

/// [`unresolved_names`], of the terms of the entry file whose span `keep`
/// takes (the lines of a document joined behind its host's prelude files).
fn unresolved_names_where(
    program: &Program,
    keep: impl Fn(crate::source_map::SourceSpan) -> bool,
) -> BTreeSet<String> {
    use crate::typecheck::globals::{UNDEFINED_VARIABLE_PREFIX, UNKNOWN_FUNCTION_PREFIX};
    let mut out = BTreeSet::new();
    for term in &program.terms {
        // Only what the file itself wrote: a module's own gaps are that
        // module's to fix.
        if program
            .source_map
            .get(term.id)
            .is_none_or(|span| span.file != ENTRY_FILE || !keep(*span))
        {
            continue;
        }
        let TermOp::Error(cid) = term.op else {
            continue;
        };
        if let Some(rest) = program.get_string_constant(cid).and_then(|m| {
            m.strip_prefix(UNKNOWN_FUNCTION_PREFIX)
                .or_else(|| m.strip_prefix(UNDEFINED_VARIABLE_PREFIX))
        }) {
            out.insert(rest.split(' ').next().unwrap_or(rest).to_string());
        }
    }
    out
}

/// Method calls in the entry file that can only mean a domain builtin
/// (`v.normalize()` → the `vec2` package's `normalize`): `(method, package)`,
/// sorted, one per method name.
///
/// "Can only mean" is a judgement made from the outside, so it is a careful
/// one: the name must be declared by a bundled builtin package, not be bound
/// in the file already (then the call reaches it today), and nothing in the
/// program may define something else it could be — a function or a class
/// method of that name exported by a module the file imports, or a `fn`, a
/// class method or a record field of that name written in the file itself.
fn builtin_method_calls(source: &str, program: &Program) -> Vec<(String, &'static str)> {
    use crate::ast::{Expr, ExprKind, ExprVisitor, walk_expr};
    #[derive(Default)]
    struct Scan {
        methods: BTreeSet<String>,
        /// Names the file gives a meaning of its own: record fields,
        /// functions and class methods.
        own: HashSet<String>,
    }
    impl ExprVisitor for Scan {
        fn visit_expr(&mut self, e: &Expr) {
            match &e.kind {
                ExprKind::Call { function, .. } => {
                    if let ExprKind::FieldAccess { field, .. } = &function.kind {
                        self.methods.insert(field.clone());
                    }
                }
                ExprKind::Record(fields) => {
                    for field in fields {
                        if let crate::ast::RecordField::Named(name, _) = field {
                            self.own.insert(name.clone());
                        }
                    }
                }
                _ => {}
            }
            walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            if let StmtKind::FnDecl { name, .. } = &s.kind {
                let method = name.rsplit('.').next().unwrap_or(name);
                self.own.insert(method.to_string());
            }
            crate::ast::walk_stmt(self, s);
        }
    }
    let Ok((_, stmts)) = crate::cst::parse_source(source, ENTRY_FILE) else {
        return Vec::new();
    };
    let mut scan = Scan::default();
    for stmt in &stmts {
        scan.visit_stmt(stmt);
    }
    // What the modules the program loads export, bare or as `Class.method`.
    let exported: HashSet<&str> = program
        .imports
        .exports
        .iter()
        .filter(|(module, _)| {
            crate::native_decl::builtin_package_of_module(module).is_none()
        })
        .flat_map(|(_, names)| names.iter())
        .map(|name| name.rsplit('.').next().unwrap_or(name))
        .collect();
    let unresolved = unresolved_names(program);
    scan.methods
        .iter()
        .filter(|name| !scan.own.contains(*name) && !exported.contains(name.as_str()))
        // A name the file also uses bare and unresolved is handled, with its
        // import, by the bare-name rewrite.
        .filter(|name| !unresolved.contains(*name))
        .filter_map(|name| {
            let package = crate::native_decl::builtin_package_of(name)?;
            Some((name.clone(), package))
        })
        .collect()
}

/// Every `member` the file writes as `qualifier.member`.
fn members_reached_through(stmts: &[Stmt], qualifier: &str) -> BTreeSet<String> {
    use crate::ast::{Expr, ExprKind, ExprVisitor, walk_expr, walk_stmt};
    struct Scan<'a> {
        qualifier: &'a str,
        members: BTreeSet<String>,
    }
    impl ExprVisitor for Scan<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            if let ExprKind::FieldAccess { object, field } = &e.kind
                && let ExprKind::Ident(name) = &object.kind
                && name == self.qualifier
            {
                self.members.insert(field.clone());
            }
            walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            walk_stmt(self, s);
        }
    }
    let mut scan = Scan {
        qualifier,
        members: BTreeSet::new(),
    };
    for stmt in stmts {
        scan.visit_stmt(stmt);
    }
    scan.members
}

/// The qualifier an import statement binds — or, for a selective import,
/// used to bind.
fn import_qualifier(decl: &ImportDecl) -> &str {
    decl.alias
        .as_deref()
        .unwrap_or_else(|| crate::ast::module_local_name(&decl.module))
}

/// The qualifiers of the file's selective imports that the file uses as
/// `q.member` while nothing else — a plain import, a declaration, a
/// parameter — binds `q`. Under the old rules a selective import bound its
/// module's qualifier too.
fn lost_qualifiers(stmts: &[Stmt]) -> HashSet<String> {
    use crate::ast::{Expr, ExprKind, ExprVisitor, walk_expr, walk_stmt};
    #[derive(Default)]
    struct Scan {
        /// Names used as the object of a field access or method call.
        reached_through: HashSet<String>,
        /// Names the file binds as values, anywhere.
        bound: HashSet<String>,
    }
    impl ExprVisitor for Scan {
        fn visit_expr(&mut self, e: &Expr) {
            match &e.kind {
                ExprKind::FieldAccess { object, .. } => {
                    if let ExprKind::Ident(name) = &object.kind {
                        self.reached_through.insert(name.clone());
                    }
                }
                ExprKind::Lambda { params, .. } => {
                    self.bound.extend(params.iter().map(|p| p.name.clone()));
                }
                ExprKind::For { var, .. } => {
                    self.bound.insert(var.clone());
                }
                _ => {}
            }
            walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            match &s.kind {
                StmtKind::Let { name, .. }
                | StmtKind::State { name, .. }
                | StmtKind::Memo { name, .. }
                | StmtKind::ClassDecl { name, .. } => {
                    self.bound.insert(name.clone());
                }
                StmtKind::For { var, .. } => {
                    self.bound.insert(var.clone());
                }
                StmtKind::FnDecl { name, params, .. } => {
                    self.bound.insert(name.clone());
                    self.bound.extend(params.iter().map(|p| p.name.clone()));
                }
                StmtKind::Import(decl) => {
                    // A selectively imported *name* is a value binding.
                    self.bound.extend(decl.names.iter().flatten().cloned());
                }
                _ => {}
            }
            walk_stmt(self, s);
        }
    }
    let mut scan = Scan::default();
    for stmt in stmts {
        scan.visit_stmt(stmt);
    }
    let imports = || {
        stmts.iter().filter_map(|s| match &s.kind {
            StmtKind::Import(decl) => Some(decl),
            _ => None,
        })
    };
    let plain: HashSet<&str> = imports()
        .filter(|d| d.names.is_none())
        .map(import_qualifier)
        .collect();
    imports()
        .filter(|d| d.names.is_some())
        .map(import_qualifier)
        .filter(|q| {
            scan.reached_through.contains(*q) && !scan.bound.contains(*q) && !plain.contains(q)
        })
        .map(str::to_string)
        .collect()
}

/// Where the pieces of one import statement sit in the file, in char
/// offsets.
struct ImportSite {
    /// The module path.
    path: (usize, usize),
    /// From the `:` through the `*` of a star import.
    star: Option<(usize, usize)>,
}

impl ImportSite {
    fn find(chars: &[char], stmt: &Stmt) -> Option<ImportSite> {
        let StmtKind::Import(ImportDecl { star, .. }) = &stmt.kind else {
            return None;
        };
        let (start, end) = (
            stmt.span.start.offset as usize,
            (stmt.span.end.offset as usize).min(chars.len()),
        );
        // `import` is the first word, or the second after `pub` / `export`.
        let keyword: Vec<char> = "import".chars().collect();
        let at = (start..end.saturating_sub(keyword.len() - 1)).find(|&i| {
            chars[i..].starts_with(&keyword)
                && (i == start || chars[i - 1].is_whitespace())
                && chars.get(i + keyword.len()).is_some_and(|c| c.is_whitespace())
        })?;
        let mut i = at + keyword.len();
        while i < end && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }
        let path_start = i;
        if chars.get(i) == Some(&'"') {
            // A quoted path (`import "./my-lib"`): through the closing quote.
            i += 1;
            while i < chars.len() && chars[i] != '"' && chars[i] != '\n' {
                i += if chars[i] == '\\' { 2 } else { 1 };
            }
            if chars.get(i) != Some(&'"') {
                return None;
            }
            i += 1;
        } else {
            while i < chars.len()
                && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '/' | '.'))
            {
                i += 1;
            }
        }
        let path_end = i;
        if path_end == path_start {
            return None;
        }
        let star = if *star {
            // `: *`, with whatever blanks the author put around the colon.
            let mut j = path_end;
            while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            if chars.get(j) == Some(&':') {
                let mut k = j + 1;
                while k < chars.len() && chars[k].is_whitespace() {
                    k += 1;
                }
                (chars.get(k) == Some(&'*')).then_some((path_end, k + 1))
            } else {
                None
            }
        } else {
            None
        };
        Some(ImportSite {
            path: (path_start, path_end),
            star,
        })
    }
}

/// The edit that deletes `stmt`: its whole line when it is alone on it,
/// else the statement and the `;` and blanks after it.
fn statement_removal(chars: &[char], stmt: &Stmt) -> (usize, usize, String) {
    let blank = |c: char| c == ' ' || c == '\t';
    let start = (stmt.span.start.offset as usize).min(chars.len());
    let end = (stmt.span.end.offset as usize).min(chars.len());
    let mut line_start = start;
    while line_start > 0 && blank(chars[line_start - 1]) {
        line_start -= 1;
    }
    let mut after = end;
    while after < chars.len() && blank(chars[after]) {
        after += 1;
    }
    let alone_before = line_start == 0 || chars[line_start - 1] == '\n';
    if alone_before && (after == chars.len() || chars[after] == '\n') {
        return (line_start, (after + 1).min(chars.len()), String::new());
    }
    if chars.get(after) == Some(&';') {
        after += 1;
        while after < chars.len() && blank(chars[after]) {
            after += 1;
        }
        return (start, after, String::new());
    }
    (start, end, String::new())
}

/// Every import path in `source` with a `.` or `..` past its start, which
/// the parser rejects, collapsed into the form it accepts (`import
/// ./../lib/x` → `import ../lib/x`, quoted paths too), with one change line
/// each. Works on tokens, since the text does not parse until it is done.
/// Returns `source` unchanged when it does not lex or needs nothing.
pub(crate) fn collapse_relative_import_paths(source: &str) -> (String, Vec<String>) {
    use crate::lexer::{Lexer, Token};
    let mut lexer = Lexer::new(source);
    if lexer.tokenize().is_err() {
        return (source.to_string(), Vec::new());
    }
    let (tokens, spans) = (&lexer.tokens, &lexer.token_spans);
    let mut edits = Vec::new();
    let mut changes = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        if !matches!(tok, Token::Import) {
            continue;
        }
        let at = i + 1;
        let (path, end, quoted) = match tokens.get(at) {
            Some(Token::String(p)) => (p.clone(), at + 1, true),
            _ => match crate::parse::bare_import_path_text(tokens, at) {
                Some((p, end)) => (p, end, false),
                None => continue,
            },
        };
        let Some(collapsed) = crate::ast::normalized_relative_import(&path) else {
            continue;
        };
        let (start, stop) = (spans[at].start.offset as usize, spans[end - 1].end.offset as usize);
        let (old, new) = if quoted {
            (format!("\"{path}\""), format!("\"{collapsed}\""))
        } else {
            (path, crate::ast::import_path_source(&collapsed).into_owned())
        };
        changes.push(format!(
            "line {}: `import {old}` -> `import {new}`",
            spans[i].start.line
        ));
        edits.push((start, stop, new));
    }
    if edits.is_empty() {
        return (source.to_string(), changes);
    }
    let chars: Vec<char> = source.chars().collect();
    (apply_edits(&chars, edits), changes)
}

/// Apply non-overlapping `(start, end, text)` replacements, given in any
/// order.
fn apply_edits(chars: &[char], edits: Vec<(usize, usize, String)>) -> String {
    let splices: Vec<Splice> = edits
        .into_iter()
        .map(|(start, end, text)| Splice { start, end, text })
        .collect();
    crate::rewrite::apply_splices(chars, &splices)
}

/// `source` with `lines` added to its imports: after the last import it
/// already has, else ahead of the first statement — below a leading comment
/// block that a blank line sets apart from the code, since that is a file
/// header and not a comment on the import.
fn insert_import_lines(source: &str, lines: &[String]) -> String {
    let (at, text) = import_insertion(source, lines);
    let chars: Vec<char> = source.chars().collect();
    apply_edits(&chars, vec![(at, at, text)])
}

/// The insertion [`insert_import_lines`] makes: a char offset and the text.
pub(crate) fn import_insertion(source: &str, lines: &[String]) -> (usize, String) {
    let stmts = crate::cst::parse_source(source, ENTRY_FILE)
        .map(|(_, stmts)| stmts)
        .unwrap_or_default();
    // Indentation delimits blocks, and the first statement's column is the
    // file's left margin: the new lines start there too.
    let margin = stmts
        .first()
        .map_or(0, |s| (s.span.start.column as usize).saturating_sub(1));
    let block = lines
        .iter()
        .map(|l| format!("{}{l}", " ".repeat(margin)))
        .collect::<Vec<_>>()
        .join("\n");
    let last_import = stmts
        .iter()
        .filter(|s| matches!(s.kind, StmtKind::Import(_)))
        .map(|s| s.span.end.line as usize)
        .max();
    let src_lines: Vec<&str> = source.split('\n').collect();
    // `import a; print(1)`: a line after this one would follow a statement, so
    // the new lines go above the imports instead.
    let shared_line = stmts.iter().any(|s| {
        !matches!(s.kind, StmtKind::Import(_))
            && last_import.is_some_and(|line| s.span.start.line as usize <= line)
    });
    let (at, blank_after) = match last_import {
        Some(_) if shared_line => (stmts[0].span.start.line as usize - 1, false),
        // `end.line` is 1-based, so it is also the index of the next line.
        Some(line) => (line.min(src_lines.len()), false),
        None => {
            let mut i = 0;
            while i < src_lines.len() && crate::trivia::starts_comment(src_lines[i].trim_start()) {
                i += 1;
            }
            if i > 0 && i < src_lines.len() && src_lines[i].trim().is_empty() {
                (i + 1, true)
            } else {
                (0, true)
            }
        }
    };
    if at == src_lines.len() {
        // Past a last line with no newline of its own.
        return (source.chars().count(), format!("\n{block}"));
    }
    let offset = src_lines[..at].iter().map(|l| l.chars().count() + 1).sum();
    let blank = blank_after && !src_lines[at].trim().is_empty();
    (offset, format!("{block}\n{}", if blank { "\n" } else { "" }))
}

/// `a, b, c` / `a, b, c, +N more`.
pub(crate) fn some_names(names: &[String]) -> String {
    let mut out: Vec<String> = names.iter().take(4).map(|n| format!("`{n}`")).collect();
    if names.len() > 4 {
        out.push(format!("+{} more", names.len() - 4));
    }
    out.join(", ")
}

/// `<dir>/a/b.ptl` for the path `a/b`.
fn module_file(dir: &Path, path: &str) -> PathBuf {
    let mut out = dir.to_path_buf();
    for segment in path.split('/') {
        out.push(segment);
    }
    out.set_extension("ptl");
    out
}

/// `target` (a `.ptl` file) relative to the directory `base`, `/`-joined and
/// without the suffix. Both canonical.
fn relative_path(base: &Path, target: &Path) -> String {
    let target = target.with_extension("");
    let base_parts: Vec<_> = base.components().collect();
    let target_parts: Vec<_> = target.components().collect();
    let common = base_parts
        .iter()
        .zip(&target_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = vec!["..".to_string(); base_parts.len() - common];
    parts.extend(
        target_parts[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory holding `files`, removed on drop.
    struct Dir(PathBuf);
    impl Dir {
        fn new(tag: &str, files: &[(&str, &str)]) -> Dir {
            let root = std::env::temp_dir().join(format!(
                "petal-fix-imports-{tag}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            for (path, text) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Dir(crate::module::canonical_path(&root))
        }
        fn path(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn lines(fixer: &ImportFixer, source: &str, file: &Path) -> String {
        fixer.rewrite_import_lines(source, Some(file)).unwrap().source
    }

    #[test]
    fn a_sibling_bare_import_becomes_relative_in_every_form() {
        let dir = Dir::new(
            "sibling",
            &[("level.ptl", "pub let a = 1\n"), ("ui/hud.ptl", "pub let b = 1\n")],
        );
        let fixer = ImportFixer::new(&[]);
        let main = dir.path("main.ptl");
        assert_eq!(
            lines(
                &fixer,
                "// header\nimport level\nimport level as l   // why\npub import level: a\n\
                 import ui/hud: b,\n  b\nprint(a)\n",
                &main
            ),
            "// header\nimport ./level\nimport ./level as l   // why\npub import ./level: a\n\
             import ./ui/hud: b,\n  b\nprint(a)\n"
        );
    }

    #[test]
    fn a_dot_segment_past_the_start_of_a_relative_path_is_collapsed() {
        let fixer = ImportFixer::new(&[]);
        let fixed = fixer
            .rewrite_import_lines(
                "import ./../lib/x\npub import \"./a/../b\" as c\nimport ./ok\nprint(1)\n",
                None,
            )
            .unwrap();
        assert_eq!(
            fixed.source,
            "import ../lib/x\npub import \"./b\" as c\nimport ./ok\nprint(1)\n"
        );
        assert_eq!(
            fixed.changes,
            vec![
                "line 1: `import ./../lib/x` -> `import ../lib/x`".to_string(),
                "line 2: `import \"./a/../b\"` -> `import \"./b\"`".to_string(),
            ]
        );
        // Run again, nothing more.
        let again = fixer.rewrite_import_lines(&fixed.source, None).unwrap();
        assert_eq!(again.source, fixed.source);
        assert!(again.changes.is_empty(), "{:?}", again.changes);
    }

    #[test]
    fn a_star_import_becomes_a_plain_one() {
        let dir = Dir::new("star", &[("level.ptl", "pub let a = 1\n")]);
        let fixer = ImportFixer::new(&[]);
        assert_eq!(
            lines(
                &fixer,
                "import level: *\npub import level : *  // all\nexport import ./level:*\n",
                &dir.path("main.ptl")
            ),
            "import ./level\npub import ./level  // all\nexport import ./level\n"
        );
        // With no file there is nothing to resolve against, but the star goes.
        assert_eq!(
            fixer.rewrite_import_lines("import m: *\n", None).unwrap().source,
            "import m\n"
        );
    }

    #[test]
    fn a_selective_import_whose_qualifier_is_still_used_gains_a_plain_import() {
        let dir = Dir::new("lost-qualifier", &[("tally.ptl", "pub let hits = 1\npub let n = 2\n")]);
        let fixer = ImportFixer::new(&[]);
        let main = dir.path("main.ptl");
        // `tally.n` only ever worked because the selective import also bound
        // the qualifier.
        let once = lines(&fixer, "import tally: hits\nprint(hits + tally.n)\n", &main);
        assert_eq!(once, "import ./tally: hits\nimport ./tally\nprint(hits + tally.n)\n");
        assert_eq!(lines(&fixer, &once, &main), once);
        // Not when the name is a value of the file's own, or a plain import
        // already binds it, or nothing reaches through it.
        for src in [
            "import ./tally: hits\nlet tally = {n: 1}\nprint(hits + tally.n)\n",
            "import ./tally: hits\nfn f(tally)\n  tally.n\nend\nprint(hits)\n",
            "import ./tally: hits\nimport ./tally\nprint(hits + tally.n)\n",
            "import ./tally: hits\nprint(hits)\n",
        ] {
            assert_eq!(lines(&fixer, src, &main), src);
        }
        // A wrapped list: the new line goes after the whole statement.
        assert_eq!(
            lines(&fixer, "import ./tally: hits,\n  n\nprint(tally.n)\n", &main),
            "import ./tally: hits,\n  n\nimport ./tally\nprint(tally.n)\n"
        );
    }

    #[test]
    fn a_quoted_sibling_import_is_rewritten_inside_its_quotes() {
        let dir = Dir::new("quoted-sibling", &[("my-lib.ptl", "pub let a = 1\n")]);
        let fixer = ImportFixer::new(&[]);
        let main = dir.path("main.ptl");
        assert_eq!(
            lines(&fixer, "import \"my-lib\" as lib\nimport \"my-lib\": a\nprint(a)\n", &main),
            "import \"./my-lib\" as lib\nimport \"./my-lib\": a\nprint(a)\n"
        );
        // Already relative: nothing to do.
        let done = "import \"./my-lib\" as lib\nprint(lib.a)\n";
        assert_eq!(lines(&fixer, done, &main), done);
    }

    #[test]
    fn an_added_import_of_a_hyphenated_module_is_quoted_and_named() {
        let mut env = Env::new();
        // A package name is always an identifier; a module inside one need not be.
        env.register_package("kit", [("extra-bits", "pub fn knob(x)\n  x\nend\n")])
            .unwrap();
        let mut fixer = ImportFixer::with_env(env, &[]);
        let fixed = fixer.add_missing_imports("print(knob(1))\n", None);
        assert_eq!(
            fixed.source,
            "import \"kit/extra-bits\" as extra_bits\n\nprint(knob(1))\n"
        );
        assert_eq!(
            fixed.changes,
            ["added `import \"kit/extra-bits\" as extra_bits` (for `knob`)"]
        );
    }

    #[test]
    fn a_package_path_and_an_unknown_name_are_left_alone() {
        let dir = Dir::new(
            "package",
            &[
                ("libs/kit/petal.toml", "[package]\nname = \"kit\"\n"),
                ("libs/kit/src/kit.ptl", "pub let k = 1\n"),
                ("libs/kit/src/menu.ptl", "import motion\npub let m = 1\n"),
                ("libs/kit/src/motion.ptl", "pub let e = 1\n"),
                // A sibling that shares the package's name loses to it.
                ("app/kit.ptl", "pub let nope = 1\n"),
            ],
        );
        let fixer = ImportFixer::new(&[dir.path("libs")]);
        let src = "import kit\nimport kit/menu\nimport core/math\nimport host_thing\n";
        assert_eq!(lines(&fixer, src, &dir.path("app/main.ptl")), src);
        // Inside the package, the flat sibling import is what gets rewritten;
        // the package's own name keeps working.
        assert_eq!(
            lines(
                &fixer,
                "import motion\nimport kit/motion as km\n",
                &dir.path("libs/kit/src/menu.ptl")
            ),
            "import ./motion\nimport kit/motion as km\n"
        );
    }

    #[test]
    fn a_loose_file_on_an_include_dir_becomes_the_relative_path_to_it() {
        let dir = Dir::new(
            "include",
            &[("shared/rng.ptl", "pub let r = 1\n"), ("game/main.ptl", "")],
        );
        let fixer = ImportFixer::new(&[dir.path("shared")]);
        assert_eq!(
            lines(&fixer, "import rng\n", &dir.path("game/main.ptl")),
            "import ../shared/rng\n"
        );
    }

    #[test]
    fn it_is_idempotent_and_leaves_migrated_files_alone() {
        let dir = Dir::new(
            "idem",
            &[("level.ptl", "pub fn go()\n  1\nend\n"), ("main.ptl", "")],
        );
        let mut fixer = ImportFixer::new(&[]);
        let main = dir.path("main.ptl");
        let once = fixer.fix("import level: *\nprint(go())\n", Some(&main)).unwrap();
        assert_eq!(once.source, "import ./level\nprint(go())\n");
        assert_eq!(once.changes.len(), 2, "{:?}", once.changes);
        let twice = fixer.fix(&once.source, Some(&main)).unwrap();
        assert_eq!(twice.source, once.source);
        assert!(twice.changes.is_empty(), "{:?}", twice.changes);
    }

    /// A fixer whose `Env` has the package `kit` (one module, `kit`) and the
    /// package `parts` (no module of its own name).
    fn fixer_with_packages() -> ImportFixer {
        let mut env = Env::new();
        env.register_package(
            "kit",
            [("kit", "pub fn knob(x)\n  x\nend\npub let dial = 2\npub fn shared()\n  1\nend\n")],
        )
        .unwrap();
        env.register_package(
            "parts",
            [
                ("gear", "pub fn teeth()\n  8\nend\n"),
                ("cog", "pub fn shared()\n  2\nend\n"),
            ],
        )
        .unwrap();
        ImportFixer::with_env(env, &[])
    }

    #[test]
    fn a_name_one_package_exports_gets_its_import() {
        let mut fixer = fixer_with_packages();
        let fixed = fixer.add_missing_imports("print(knob(dial))\nprint(teeth())\n", None);
        assert_eq!(
            fixed.source,
            "import kit\nimport parts/gear\n\nprint(knob(dial))\nprint(teeth())\n"
        );
        assert_eq!(fixed.changes.len(), 2, "{:?}", fixed.changes);
        // Again: nothing left to add.
        let again = fixer.add_missing_imports(&fixed.source, None);
        assert_eq!(again.source, fixed.source);
        assert!(again.changes.is_empty());
    }

    // ---- builtins that moved into packages ------------------------------

    #[test]
    fn an_import_of_a_package_merged_into_core_is_deleted() {
        let mut fixer = ImportFixer::new(&[]);
        let src = "import creative\nimport vec2\nprint(lerp(0, 10, 0.5), vec2(3, 4).mag())\n";
        let fixed = fixer.fix(src, None).unwrap();
        assert_eq!(fixed.source, "import vec2\nprint(lerp(0, 10, 0.5), vec2(3, 4).mag())\n");
        assert_eq!(fixed.changes, ["line 1: removed `import creative` — `core` declares its builtins now"]);
        let one_line = fixer.fix("import creative; import vec2\nprint(vec2(1, 2))\n", None).unwrap();
        assert_eq!(one_line.source, "import vec2\nprint(vec2(1, 2))\n");
        let again = fixer.fix(&fixed.source, None).unwrap();
        assert_eq!(again.source, fixed.source);
        assert!(again.changes.is_empty());
        let err = Env::new().run_source("import creative\nprint(1)").unwrap_err();
        assert!(err.contains("declared by `core` now"), "{err}");
    }

    #[test]
    fn a_moved_builtin_gets_the_import_of_its_package() {
        let mut fixer = ImportFixer::new(&[]);
        let src = "print(lerp(0, 10, 0.5))\nlet v = vec3(1, 2, 3)\nprint(noise(0.5), hsv(0, 1, 1))\n\
                   print(json_stringify([1, 1]))\npush_output(symbol(\"out\"), 1)\nprint(clamp(5, 0, 1))\n";
        let fixed = fixer.add_missing_imports(src, None);
        assert_eq!(
            fixed.source,
            format!(
                "import color\nimport io\nimport json\n\
                 import noise\nimport vec2\n\n{src}"
            )
        );
        // Idempotent, and a file that already imports is left alone.
        let again = fixer.add_missing_imports(&fixed.source, None);
        assert_eq!(again.source, fixed.source);
        assert!(again.changes.is_empty(), "{:?}", again.changes);
    }

    #[test]
    fn a_name_the_file_defines_is_not_a_moved_builtin() {
        let mut fixer = ImportFixer::new(&[]);
        let src = "fn noise(a, b)\n  a + b\nend\nprint(noise(1, 2))\n";
        let fixed = fixer.add_missing_imports(src, None);
        assert_eq!(fixed.source, src);
    }

    #[test]
    fn a_method_call_that_can_only_be_a_moved_builtin_gets_the_import() {
        let mut fixer = ImportFixer::new(&[]);
        // Nothing fails to compile here: `v.mag()` only fails when it runs.
        let src = "let v = [3, 4]\nprint(v.normalize())\n";
        let fixed = fixer.add_missing_imports(src, None);
        assert_eq!(fixed.source, format!("import vec2\n\n{src}"));
        assert_eq!(fixed.changes, ["added `import vec2` (for `.normalize()`)"]);
        assert!(fixer.add_missing_imports(&fixed.source, None).changes.is_empty());
    }

    #[test]
    fn a_method_call_something_else_may_answer_adds_nothing() {
        let mut fixer = ImportFixer::new(&[]);
        // A record field, a function and a class method of the name.
        for src in [
            "let r = {limit: fn(x) x end}\nprint(r.limit(1))\n",
            "fn rotate(shape, by)\n  shape\nend\nprint([1].rotate(2))\n",
            "class Body\n  x: num,\nend\nfn Body.normalize(b)\n  b\nend\nprint(Body(1).normalize())\n",
        ] {
            assert_eq!(fixer.add_missing_imports(src, None).source, src, "{src}");
        }
        // … or a module the file imports exports it.
        let mut env = Env::new();
        env.register_package("phys", [("phys", "pub fn limit(v, m)\n  v\nend\n")])
            .unwrap();
        let mut fixer = ImportFixer::with_env(env, &[]);
        let src = "import phys\nprint([1].limit(2))\n";
        assert_eq!(fixer.add_missing_imports(src, None).source, src);
    }

    #[test]
    fn the_import_goes_after_the_ones_already_there_and_below_a_header() {
        let mut fixer = fixer_with_packages();
        assert_eq!(
            fixer
                .add_missing_imports("import parts/gear\nprint(knob(teeth()))\n", None)
                .source,
            "import parts/gear\nimport kit\nprint(knob(teeth()))\n"
        );
        for m in ["#", "//"] {
            assert_eq!(
                fixer
                    .add_missing_imports(&format!("{m} A header.\n{m} More.\n\nprint(knob(1))\n"), None)
                    .source,
                format!("{m} A header.\n{m} More.\n\nimport kit\n\nprint(knob(1))\n")
            );
            // A comment that sits on the first statement stays on it.
            assert_eq!(
                fixer
                    .add_missing_imports(&format!("{m} about x\nlet x = knob(1)\n"), None)
                    .source,
                format!("import kit\n\n{m} about x\nlet x = knob(1)\n")
            );
        }
    }

    #[test]
    fn a_name_the_file_provides_or_two_packages_export_adds_nothing() {
        let mut fixer = fixer_with_packages();
        // Declared here, a builtin, and a plain undefined name.
        for src in [
            "fn knob(x)\n  x\nend\nprint(knob(1))\n",
            "print(len([1]))\n",
            "print(nothing_has_this(1))\n",
        ] {
            let fixed = fixer.add_missing_imports(src, None);
            assert_eq!(fixed.source, src);
            assert!(fixed.notes.is_empty(), "{:?}", fixed.notes);
        }
        let fixed = fixer.add_missing_imports("print(shared())\n", None);
        assert_eq!(fixed.source, "print(shared())\n");
        assert_eq!(fixed.notes.len(), 1);
        assert!(
            fixed.notes[0].contains("`shared` is exported by kit, parts/cog"),
            "{:?}",
            fixed.notes
        );
    }

    #[test]
    fn a_package_that_does_not_load_is_named_when_a_name_is_still_missing() {
        let mut env = Env::new();
        env.register_package("old", [("old", "pub import nowhere: *\n")]).unwrap();
        let mut fixer = ImportFixer::with_env(env, &[]);
        let fixed = fixer.add_missing_imports("print(knob(1))\n", None);
        assert_eq!(fixed.source, "print(knob(1))\n");
        assert_eq!(fixed.notes.len(), 1, "{:?}", fixed.notes);
        assert!(
            fixed.notes[0].contains("`import old` does not load"),
            "{:?}",
            fixed.notes
        );
        // Nothing missing, nothing to say.
        assert!(fixer.add_missing_imports("print(1)\n", None).notes.is_empty());
    }

    #[test]
    fn a_file_that_does_not_compile_is_reported_not_edited() {
        let mut fixer = fixer_with_packages();
        let src = "import nowhere\nprint(knob(1))\n";
        let fixed = fixer.add_missing_imports(src, None);
        assert_eq!(fixed.source, src);
        assert!(fixed.notes[0].contains("does not compile"), "{:?}", fixed.notes);
    }
    #[test]
    fn the_ignore_comment_keeps_added_imports_out_of_a_file() {
        let mut fixer = ImportFixer::new(&[]);
        // `clear` is exported by `ui`, but this file says not to guess.
        for marker in ["#", "//"] {
            let src = format!("{marker} petal-fix-imports-ignore\nlet f = fn() clear(0, 0, 0) end\n");
            let fixed = fixer.fix(&src, None).unwrap();
            assert_eq!(fixed.source, src);
            assert!(fixed.changes.is_empty(), "{:?}", fixed.changes);
        }
        // Without the comment the import is added.
        let fixed = fixer.fix("let f = fn() clear(0, 0, 0) end\n", None).unwrap();
        assert!(fixed.source.starts_with("import ui\n"), "{}", fixed.source);
    }
}
