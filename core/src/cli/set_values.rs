//! `--set NAME=VALUE`: run a program with the value of a top-level `let`
//! replaced, for `run`, `why` and `test`.
//!
//! The replacement is made in the source text a run reads, not in the
//! compiled program: the entry file, its imports, the source lines an error
//! or `why` quotes and a session's files all see one text. A [`SetFs`]
//! answers reads of the changed files and passes everything else to the layer
//! below, writes included, so `--save` and `--state-storage` still reach the
//! disk and the edited text never does.
//!
//! Names are the ones hosts use for settings (docs/standard-docs/syntax/settings.md):
//! `NAME` anywhere in the project, `mod.NAME` in one file, and `NAME.field`
//! into a record.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use super::{Command, SourceInput};
use crate::ast::{AssignTarget, Stmt, StmtKind};
use crate::source_fs::{DirEntry, EditReason, FileVersion, SourceFs, canonical_key};

static SETS: OnceLock<Vec<String>> = OnceLock::new();

/// Whether this process runs with `--set`. Such a run keeps no state in a
/// session: the next one would start from what a value of this run only led to.
pub(super) fn active() -> bool {
    SETS.get().is_some_and(|s| !s.is_empty())
}

/// Take every `--set <x>` / `--set=<x>` out of the arguments of a command
/// that has the option. The others keep theirs, and refuse it: `fmt` or
/// `lint --fix` would write the replaced text to disk.
pub(super) fn extract(args: &mut Vec<String>) {
    if !matches!(args.first().map(String::as_str), Some("run" | "why" | "test")) {
        return;
    }
    let mut sets = Vec::new();
    let mut out = Vec::with_capacity(args.len());
    let mut rest = std::mem::take(args).into_iter();
    while let Some(arg) = rest.next() {
        if arg == "--set" {
            match rest.next() {
                Some(set) => sets.push(set),
                None => super::die_plain("Expected NAME=VALUE after --set"),
            }
        } else if let Some(set) = arg.strip_prefix("--set=") {
            sets.push(set.to_string());
        } else {
            out.push(arg);
        }
    }
    *args = out;
    let _ = SETS.set(sets);
}

/// Put the `--set` values in effect for the command about to run, and say on
/// stderr what each one replaced. A value that cannot be set ends the process.
pub(super) fn install(command: &Command, source: &SourceInput, include_dirs: &[PathBuf]) {
    let sets = SETS.get().map(Vec::as_slice).unwrap_or_default();
    if sets.is_empty() {
        return;
    }
    let entry = match (command, source) {
        (Command::RunHost { args, .. }, _) => args.iter().find(|a| a.ends_with(".ptl")).cloned(),
        (Command::Test(t), _) => match &t.paths[..] {
            [one] if one.ends_with(".ptl") => Some(one.clone()),
            _ => None,
        },
        (_, SourceInput::File(path)) if path != "-" => Some(path.clone()),
        _ => None,
    };
    let Some(entry) = entry else {
        super::die_plain("--set changes a `let` of the program's files: name the one .ptl file to run");
    };
    let done = Project::read(Path::new(&entry), include_dirs).and_then(|mut project| {
        for set in sets {
            eprintln!("{}", project.set(set)?);
        }
        Ok(project)
    });
    match done {
        Ok(project) => {
            let files = project.files.into_iter().filter(|f| f.changed);
            crate::source_fs::set_process_default(Arc::new(SetFs {
                below: crate::source_fs::process_default(),
                files: files.map(|f| (canonical_key(&f.path), f.source)).collect(),
            }));
        }
        Err(e) => super::die_plain(&format!("--set {e}")),
    }
}

/// `text` as the parts of `--set`: the dotted path, and the value as source.
fn parse_set(text: &str) -> Result<(&str, String), String> {
    let usage = || format!("{text}: write NAME=VALUE (a Petal expression) or NAME:=TEXT (a string)");
    let (path, value) = text.split_once('=').ok_or_else(usage)?;
    let (path, value) = match path.strip_suffix(':') {
        Some(path) => (path, crate::static_value::render_string_literal(value)),
        None => (path, value.trim().to_string()),
    };
    if path.trim().is_empty() || value.is_empty() {
        return Err(usage());
    }
    Ok((path.trim(), value))
}

/// The files of the program that belong to it: the entry file and what it
/// imports, without the packages it depends on.
struct Project {
    files: Vec<File>,
}

struct File {
    path: PathBuf,
    /// The path from the entry file's directory, without `.ptl`.
    module: String,
    source: String,
    stmts: Vec<Stmt>,
    changed: bool,
}

/// A top-level binding a name may mean.
struct Found {
    file: usize,
    name: String,
    fields: String,
}

impl Project {
    fn read(entry: &Path, include_dirs: &[PathBuf]) -> Result<Project, String> {
        let env = super::handlers::make_env(include_dirs);
        let entry = crate::module::canonical_path(entry);
        let dir = entry.parent().unwrap_or(Path::new("")).to_path_buf();
        let manifest = crate::package::find_manifest(&entry);
        let mut files: Vec<File> = Vec::new();
        let mut queue = vec![entry];
        while let Some(path) = queue.pop() {
            if files.iter().any(|f| f.path == path) {
                continue;
            }
            let source = crate::source_fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let (_, stmts) = crate::rewrite::parse_ast(&source)
                .map_err(|e| format!("cannot be applied: {} does not parse: {e}", path.display()))?;
            for stmt in &stmts {
                if let StmtKind::Import(decl) = &stmt.kind
                    && let Some(next) = env.resolve_module_file(&decl.module, &path)
                {
                    let next = crate::module::canonical_path(&next);
                    // A module bundled into the binary has a path that is no file.
                    if crate::source_fs::is_file(&next) && crate::package::find_manifest(&next) == manifest {
                        queue.push(next);
                    }
                }
            }
            let module = path.strip_prefix(&dir).unwrap_or(&path).with_extension("");
            files.push(File { module: module.display().to_string(), path, source, stmts, changed: false });
        }
        Ok(Project { files })
    }

    /// Apply one `--set`, and say what it did.
    fn set(&mut self, text: &str) -> Result<String, String> {
        let (path, value) = parse_set(text)?;
        let found = self.find(path)?;
        let at = format!("{}{}", found.name, found.fields);
        let file = &mut self.files[found.file];
        let done = crate::literal_edit::replace_expr(&file.source, &at, &value)
            .map_err(|e| format!("{path}: {e}"))?;
        file.stmts = crate::rewrite::parse_ast(&done.source).map_err(|e| format!("{path}: {e}"))?.1;
        file.source = done.source;
        file.changed = true;
        let old: String = done.old.split_whitespace().collect::<Vec<_>>().join(" ");
        let old = match old.char_indices().nth(60) {
            Some((i, _)) => format!("{}…", &old[..i]),
            None => old,
        };
        let name = file.path.file_name().unwrap_or_default().to_string_lossy();
        Ok(format!("set {path} = {} ({name}:{}, was {old})", done.new, done.line))
    }

    fn find(&self, path: &str) -> Result<Found, String> {
        let end = path.find(['.', '[']).unwrap_or(path.len());
        let (head, fields) = path.split_at(end);
        let mut found: Vec<Found> = Vec::new();
        for (i, file) in self.files.iter().enumerate() {
            if declared(&file.stmts, head).is_some() {
                found.push(Found { file: i, name: head.to_string(), fields: fields.to_string() });
            }
        }
        // `mod.NAME`: by the path from the entry file, else by the last part.
        if let Some(rest) = fields.strip_prefix('.') {
            let end = rest.find(['.', '[']).unwrap_or(rest.len());
            let (name, fields) = rest.split_at(end);
            let mut modules: Vec<usize> = (0..self.files.len()).filter(|&i| self.files[i].module == head).collect();
            if modules.is_empty() {
                modules = (0..self.files.len()).filter(|&i| stem(&self.files[i].module) == head).collect();
            }
            for i in modules {
                if declared(&self.files[i].stmts, name).is_some() {
                    found.push(Found { file: i, name: name.to_string(), fields: fields.to_string() });
                }
            }
        }
        match found.len() {
            0 => Err(self.unknown(path, head)),
            1 => {
                let found = found.remove(0);
                match declared(&self.files[found.file].stmts, &found.name) {
                    Some(Ok(())) => Ok(found),
                    Some(Err(why)) => Err(format!("{path}: {why}")),
                    None => Err(self.unknown(path, head)),
                }
            }
            _ => {
                let names: Vec<String> = found
                    .iter()
                    .map(|f| format!("{}.{}{}", self.short(f.file), f.name, f.fields))
                    .collect();
                Err(format!("{path}: more than one declaration has that name: {}", names.join(", ")))
            }
        }
    }

    /// The shortest name of a file no other file shares.
    fn short(&self, i: usize) -> &str {
        let module = &self.files[i].module;
        let last = stem(module);
        if self.files.iter().filter(|f| stem(&f.module) == last).count() == 1 { last } else { module }
    }

    fn unknown(&self, path: &str, head: &str) -> String {
        let mut names: Vec<String> = Vec::new();
        for (i, file) in self.files.iter().enumerate() {
            for stmt in &file.stmts {
                if let StmtKind::Let { name, is_var: false, .. } = &stmt.kind {
                    names.push(name.clone());
                    names.push(format!("{}.{name}", self.short(i)));
                }
            }
        }
        // A close name of the whole path, or of its first part alone.
        let near = |word: &str| {
            let budget = (word.chars().count() / 3).max(1);
            crate::diagnostic::closest(word, names.iter().map(String::as_str), budget)
        };
        let files: Vec<&str> = self.files.iter().map(|f| f.module.as_str()).collect();
        let says = format!("{path}: no top-level `let` of that name in {}", files.join(", "));
        match near(path).or_else(|| near(head)) {
            Some(name) => format!("{says}; did you mean `{name}`?"),
            None => {
                let mut bare: Vec<&str> = names.iter().step_by(2).map(String::as_str).collect();
                bare.dedup();
                let more = if bare.len() > 20 { ", …" } else { "" };
                bare.truncate(20);
                if bare.is_empty() { says } else { format!("{says}; there are {}{more}", bare.join(", ")) }
            }
        }
    }
}

fn stem(module: &str) -> &str {
    module.rsplit('/').next().unwrap_or(module)
}

/// Whether the file declares `name` at its top level: `Err` when it does, as
/// something `--set` does not replace.
fn declared(stmts: &[Stmt], name: &str) -> Option<Result<(), String>> {
    let mut lets = 0;
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { name: n, is_var, .. } if n == name => {
                if *is_var {
                    return Some(Err("it is a `var`, which the program sets as it runs; --set replaces a `let`".to_string()));
                }
                lets += 1;
            }
            StmtKind::Assign { target: AssignTarget::Name(n), .. } if n == name && lets > 0 => lets += 1,
            StmtKind::State { name: n, .. } if n == name => {
                return Some(Err("it is `state`, whose stored value would win over the one written; start \
                                 from other state with --from <file> (`--save <file>` makes one)"
                    .to_string()));
            }
            StmtKind::Memo { name: n, .. } | StmtKind::FnDecl { name: n, class: None, .. } if n == name => {
                return Some(Err("it is computed by the program; --set replaces a `let`".to_string()));
            }
            _ => {}
        }
    }
    match lets {
        0 => None,
        1 => Some(Ok(())),
        n => Some(Err(format!("the file gives it a value {n} times; --set replaces a name bound once"))),
    }
}

/// The layer below, with the text of some files replaced for reading.
struct SetFs {
    below: Arc<dyn SourceFs>,
    files: BTreeMap<PathBuf, String>,
}

impl SetFs {
    fn text(&self, path: &Path) -> Option<&String> {
        self.files.get(&canonical_key(path))
    }
}

impl SourceFs for SetFs {
    fn read_bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        match self.text(path) {
            Some(text) => Ok(text.clone().into_bytes()),
            None => self.below.read_bytes(path),
        }
    }
    fn is_file(&self, path: &Path) -> bool {
        self.below.is_file(path)
    }
    fn is_dir(&self, path: &Path) -> bool {
        self.below.is_dir(path)
    }
    fn list_dir(&self, dir: &Path) -> io::Result<Vec<DirEntry>> {
        self.below.list_dir(dir)
    }
    fn version(&self, path: &Path) -> Option<FileVersion> {
        match self.text(path) {
            Some(text) => Some(FileVersion::of_content(text.as_bytes())),
            None => self.below.version(path),
        }
    }
    fn write(&self, path: &Path, content: &[u8], why: &EditReason) -> io::Result<()> {
        self.below.write(path, content, why)
    }
    fn remove(&self, path: &Path, why: &EditReason) -> io::Result<()> {
        self.below.remove(path, why)
    }
    fn describe(&self) -> Option<String> {
        self.below.describe()
    }
}
