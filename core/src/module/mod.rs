//! Module resolution and the import walk.
//!
//! Petal's module system merges all imported modules into a single `Program`
//! at compile time (see docs/standard-docs/modules/index.md). This file owns the front half
//! of that pipeline: turning an entry source plus a resolver into the flat,
//! dependency-ordered list of parsed modules the compiler consumes.
//!
//! An import path is either *relative* — `./level`, `../shared/rng`, resolved
//! against the importing file — or starts with a *package name* (`ui`,
//! `bloom/menu`). A bare first segment is never a sibling file. The built-in
//! [`ModuleRegistry`] looks a package name up in this order:
//! 1. what the host registered in memory (`Env::register_module`, keyed by
//!    the full path, and `Env::register_package` / `Env::add_package`),
//! 2. the package the importing file belongs to — the nearest `petal.toml`
//!    above it — when the name is that package's own,
//! 3. packages found on the search path (`Env::add_module_path`, CLI `-I`,
//!    `PETAL_PATH`),
//! 4. packages bundled in the binary ([`crate::bundled`]).
//!
//! A module's *identity* is canonical, not the spelling an importer used:
//! `<package>/<path within it>` for a file under a package's module
//! directory, the registered name for an in-memory module, and the canonical
//! file path for a loose file (named, for diagnostics and state keys, by its
//! path relative to the entry file). `./motion` inside `bloom` and
//! `bloom/motion` from outside are one module with one set of state.

use crate::cold_sort::ColdSort;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ast::{Expr, ExprKind, ExprVisitor, ImportDecl, Stmt, StmtKind, walk_expr};
use crate::error::{LoadError, Phase};
use crate::source_map::{ENTRY_FILE, FileId};

/// Where a module's source came from.
#[derive(Debug, Clone, PartialEq)]
pub enum ModuleOrigin {
    /// Registered in memory via `Env::register_module`.
    Memory,
    /// Read from a file on disk.
    File(PathBuf),
}

/// A resolved module source, before parsing.
pub struct ModuleSource {
    /// The module's canonical name (`bloom/menu`, `ui`), or `None` for a
    /// loose file — one that belongs to no package — which the loader names
    /// by its path relative to the entry file.
    pub name: Option<String>,
    pub source: String,
    pub origin: ModuleOrigin,
}

/// The file an import statement was written in.
#[derive(Clone, Copy)]
pub struct Importer<'a> {
    /// Its canonical module name; `None` for the entry file.
    pub name: Option<&'a str>,
    /// Where its source came from; `None` for an entry with no path.
    pub origin: Option<&'a ModuleOrigin>,
}

impl Importer<'_> {
    /// An entry file with no path: nothing to resolve a relative import
    /// against but the host's in-memory modules.
    pub const NONE: Importer<'static> = Importer {
        name: None,
        origin: None,
    };
}

/// Is `path` a relative import path (`./x`, `../x`)?
pub fn is_relative_import(path: &str) -> bool {
    path.starts_with("./") || path.starts_with("../")
}

/// Pluggable module resolution: given an import path as written and the file
/// that wrote it, produce source. [`ModuleRegistry`] is the built-in
/// implementation used by `Env`. An `Err` is the reason nothing was found,
/// ready to follow "cannot find module 'x' (imported by y): ".
pub trait ModuleResolver {
    fn resolve(&self, path: &str, importer: &Importer) -> Result<ModuleSource, String>;

    /// Where the loader may keep the parse of each source file between loads
    /// (see [`ParseCache`]). `None`, the default, parses everything every
    /// time.
    fn parse_cache(&self) -> Option<&ParseCache> {
        None
    }

    /// Called once at the start of every load, before the first `resolve`:
    /// the point to drop anything remembered about the filesystem.
    ///
    /// `entry` is the program's entry file when it has one: the anchor for
    /// the project manifest (the nearest `petal.toml` above it).
    fn begin_load(&self, _entry: Option<&Path>) {}

    /// Why the project manifest of the load just begun does not load, if it
    /// does not. Asked once after [`begin_load`](Self::begin_load), so that a
    /// `petal.toml` with a mistake in it stops the program instead of being
    /// taken for no manifest at all, which would drop its package name and
    /// its `[requires]` without a word.
    fn project_error(&self) -> Option<String> {
        None
    }

    /// The host interfaces the package owning a loaded source requires (its
    /// manifest's `[requires]`). `origin` is the source's file; `None` for
    /// an entry with no path. See [`crate::package::RequiredInterface`].
    fn requires_of(&self, _origin: Option<&Path>) -> Vec<crate::package::RequiredInterface> {
        Vec::new()
    }

    /// The file layer this resolver reads through, made the thread's
    /// [`crate::source_fs::current`] layer for the length of a load, so the
    /// package code underneath it reads the same files. `None`, the default,
    /// leaves the current layer alone.
    fn source_fs(&self) -> Option<std::sync::Arc<dyn crate::source_fs::SourceFs>> {
        None
    }
}

/// The last parse of each source file a resolver's programs were loaded
/// from, so a reload re-parses only the files whose text changed.
///
/// A parse is a function of the source text and the file id stamped on its
/// spans, and nothing else; an entry is reused only when both are identical,
/// so a hit returns exactly what parsing again would. One entry is kept per
/// file (keyed by the module's name and file id), replaced when its text
/// changes. Parsing is about half of what compiling a program costs, and an
/// edit usually touches one file of many.
#[derive(Default)]
pub struct ParseCache {
    #[allow(clippy::type_complexity)]
    entries: std::cell::RefCell<std::collections::HashMap<(String, u16), (String, ParsedModule)>>,
}

/// One file's parse: its statements and its `@module_doc(…)`.
type ParsedModule = (Vec<Stmt>, Option<crate::ast::Doc>);

impl ParseCache {
    fn get(&self, key: &str, file: FileId, source: &str) -> Option<ParsedModule> {
        let entries = self.entries.borrow();
        let (cached, parsed) = entries.get(&(key.to_string(), file.0))?;
        (cached == source).then(|| parsed.clone())
    }

    fn put(&self, key: &str, file: FileId, source: &str, parsed: &ParsedModule) {
        self.entries
            .borrow_mut()
            .insert((key.to_string(), file.0), (source.to_string(), parsed.clone()));
    }
}

/// The built-in resolver held by `Env`. See the module docs for the
/// resolution order.
#[derive(Default)]
pub struct ModuleRegistry {
    memory: HashMap<String, String>,
    /// The modules every program imports implicitly, reference-gated: the
    /// core prelude (`std`). Lowest precedence of all, so every import and
    /// declaration shadows it. Hosts have no implicit imports.
    pub(crate) base_implicit_imports: Vec<String>,
    /// Packages the host registered (`Env::add_package`,
    /// `Env::register_package`): the first place a package name is looked up.
    packages: Vec<crate::package::Package>,
    /// Packages discovered on a search path (`-I`, `PETAL_PATH`): consulted
    /// after the importing file's own package.
    search_packages: Vec<crate::package::Package>,
    /// The files this registry reads: the `Env`'s [`SourceFs`] layer, with
    /// the [overrides](Self::override_file) stacked on top.
    ///
    /// [`SourceFs`]: crate::source_fs::SourceFs
    fs: FsLayers,
    /// Parses of the files loaded through this registry (see [`ParseCache`]).
    parse_cache: ParseCache,
    /// The directory a program with no file path of its own (`petal run -e`,
    /// stdin) resolves `./x` against, once the in-memory modules have been
    /// tried. `None` — the default, and what an embedding host gets — leaves
    /// such a program with in-memory modules only.
    pub inline_import_dir: Option<PathBuf>,
    /// The package each directory belongs to (the nearest `petal.toml` at or
    /// above it), remembered for the length of one load.
    enclosing: std::cell::RefCell<HashMap<PathBuf, Option<std::sync::Arc<crate::package::Package>>>>,
    /// Path dependencies loaded so far in this load, by canonical root.
    dependency_packages: std::cell::RefCell<HashMap<PathBuf, std::sync::Arc<crate::package::Package>>>,
    /// The directory of the entry file of the load in progress: what the
    /// *project* manifest (the nearest `petal.toml` above the entry) is
    /// found from. `None` for an entry with no path and no inline directory.
    entry_dir: std::cell::RefCell<Option<PathBuf>>,
    /// Run `petal package install` for the project the first time a load imports a
    /// git dependency that is not installed (see [`crate::package_manager`]). Off by
    /// default: a host, and the language server, never shell out to git on
    /// their own. The CLI turns it on.
    pub install_on_demand: bool,
    /// Projects an on-demand install was already tried for in this load.
    install_tried: std::cell::RefCell<HashSet<PathBuf>>,
}

/// A registry's file layers: the base (the `Env`'s [`SourceFs`]) and the
/// overrides stacked on it. The overrides are an [`OverlayFs`] made on the
/// first [`ModuleRegistry::override_file`], so a registry with none reads
/// its base directly.
///
/// [`SourceFs`]: crate::source_fs::SourceFs
/// [`OverlayFs`]: crate::source_fs::OverlayFs
struct FsLayers {
    base: std::sync::Arc<dyn crate::source_fs::SourceFs>,
    overrides: Option<std::sync::Arc<crate::source_fs::OverlayFs>>,
}

impl Default for FsLayers {
    fn default() -> Self {
        FsLayers {
            // Followed, not captured: a layer the host installs after
            // making this registry is the one it reads.
            base: std::sync::Arc::new(crate::source_fs::ProcessDefaultFs),
            overrides: None,
        }
    }
}

impl FsLayers {
    fn effective(&self) -> std::sync::Arc<dyn crate::source_fs::SourceFs> {
        match &self.overrides {
            Some(o) => o.clone() as std::sync::Arc<dyn crate::source_fs::SourceFs>,
            None => self.base.clone(),
        }
    }

    fn overrides(&mut self) -> &crate::source_fs::OverlayFs {
        let base = self.base.clone();
        self.overrides
            .get_or_insert_with(|| std::sync::Arc::new(crate::source_fs::OverlayFs::new(base)))
    }

    fn set_base(&mut self, base: std::sync::Arc<dyn crate::source_fs::SourceFs>) {
        self.overrides = self
            .overrides
            .take()
            .map(|o| std::sync::Arc::new(o.rebased(base.clone())));
        self.base = base;
    }

    /// The text an override holds for `path`, if one does.
    fn override_text(&self, path: &Path) -> Option<String> {
        match self.overrides.as_ref()?.entry(path)? {
            crate::source_fs::OverlayEntry::File(bytes) => String::from_utf8(bytes.to_vec()).ok(),
            crate::source_fs::OverlayEntry::Deleted => None,
        }
    }
}

impl ModuleRegistry {
    /// Register an in-memory module. Takes priority over the filesystem.
    pub fn register(&mut self, name: &str, source: &str) {
        self.memory.insert(name.to_string(), source.to_string());
    }

    /// Register a package the host named. A package with the same name is
    /// replaced — the most recent registration of a name wins.
    pub fn add_package(&mut self, package: crate::package::Package) {
        let name = package.info.name.clone();
        self.packages.retain(|p| p.info.name != name);
        self.packages.push(package);
    }

    /// Register a package found on a search path. The first one found under a
    /// name wins, matching search-path precedence.
    pub fn add_search_package(&mut self, package: crate::package::Package) {
        if !self
            .search_packages
            .iter()
            .any(|p| p.info.name == package.info.name)
        {
            self.search_packages.push(package);
        }
    }

    /// Every package a program can name, host registrations first, then the
    /// search path. A search-path package a host registration shadows is left
    /// out. Bundled packages are not listed.
    pub fn packages(&self) -> Vec<&crate::package::Package> {
        self.all_packages().collect()
    }

    fn all_packages(&self) -> impl Iterator<Item = &crate::package::Package> {
        self.packages.iter().chain(
            self.search_packages
                .iter()
                .filter(|s| !self.packages.iter().any(|p| p.info.name == s.info.name)),
        )
    }

    /// Load `source` in place of whatever `path` holds on disk, for every
    /// later resolution that lands on that file.
    pub fn override_file(&mut self, path: &Path, source: &str) {
        self.fs.overrides().set_text(path, source);
    }

    /// Read through `fs` from now on. The [overrides](Self::override_file)
    /// stay, stacked on the new layer.
    pub fn set_source_fs(&mut self, fs: std::sync::Arc<dyn crate::source_fs::SourceFs>) {
        self.fs.set_base(fs);
    }

    /// The layer this registry reads: the overrides over the base layer.
    pub fn source_fs(&self) -> std::sync::Arc<dyn crate::source_fs::SourceFs> {
        self.fs.effective()
    }

    /// The base layer, without the overrides.
    pub fn base_source_fs(&self) -> std::sync::Arc<dyn crate::source_fs::SourceFs> {
        self.fs.base.clone()
    }

    /// Make this registry's layer the thread's current one until the guard
    /// drops (see [`crate::source_fs::enter`]).
    fn enter_fs(&self) -> crate::source_fs::ScopeGuard {
        crate::source_fs::enter(self.fs.effective())
    }

    /// See [`crate::env::Env::importable_paths`].
    pub fn importable_paths(&self) -> Vec<String> {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut out = Vec::new();
        for pkg in self.all_packages().chain(bundled_packages().iter()) {
            let name = pkg.info.name.as_str();
            if name == crate::bundled::CORE_PACKAGE || !seen.insert(name) {
                continue;
            }
            if pkg.info.modules.iter().any(|m| m == name) {
                out.push(name.to_string());
            } else {
                out.extend(pkg.info.modules.iter().map(|m| format!("{name}/{m}")));
            }
        }
        for name in self.memory.keys() {
            let package = name.split('/').next().unwrap_or(name);
            if name != crate::env::STD_MODULE
                && package != crate::bundled::CORE_PACKAGE
                && !seen.contains(package)
            {
                out.push(name.clone());
            }
        }
        out.cold_sort();
        out
    }

    /// `(canonical module name, source)` for every module of the package
    /// `name`, found the way an import finds it — host registrations, then
    /// the search path, then the bundled packages — or of the modules
    /// registered in memory as `name` and `name/…`. A `pkg/module` name is
    /// that one module of the package. `None` when nothing answers to the
    /// name.
    pub fn package_sources(&self, name: &str) -> Option<Vec<(String, String)>> {
        let _fs = self.enter_fs();
        let memory: Vec<(String, String)> = self
            .memory
            .iter()
            .filter(|(module, _)| {
                *module == name
                    || module
                        .strip_prefix(name)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .map(|(module, source)| (module.clone(), source.clone()))
            .collect();
        // `pkg/module` names one module of a package (`ui/input`): what a
        // host that registers only part of an interface answers for.
        if memory.is_empty()
            && let Some((package_name, module)) = name.split_once('/')
        {
            let package = self
                .all_packages()
                .chain(bundled_packages().iter())
                .find(|p| p.info.name == package_name)?;
            let loaded = package.load(module)?;
            return Some(vec![(name.to_string(), loaded.source)]);
        }
        let package = self
            .all_packages()
            .chain(bundled_packages().iter())
            .find(|p| p.info.name == name);
        if package.is_none() && memory.is_empty() {
            return None;
        }
        let mut out = memory;
        if let Some(package) = package {
            for module in &package.info.modules {
                if let Some(loaded) = package.load(module) {
                    let canonical = loaded.name.unwrap_or_else(|| module.clone());
                    if !out.iter().any(|(m, _)| *m == canonical) {
                        out.push((canonical, loaded.source));
                    }
                }
            }
        }
        out.cold_sort();
        Some(out)
    }

    /// The source registered in memory under `name`.
    pub fn memory_module(&self, name: &str) -> Option<&str> {
        self.memory.get(name).map(String::as_str)
    }

    /// The package called `name`, looked for the way an import written in
    /// the file at `from` looks: the host's registrations, then that file's
    /// own package and its `[dependencies]` (by import name), then the search
    /// path, then the bundled packages. What `petal package doc <package>` documents.
    pub fn find_package(&self, name: &str, from: Option<&Path>) -> Option<crate::package::Package> {
        let _fs = self.enter_fs();
        if let Some(p) = self.packages.iter().find(|p| p.info.name == name) {
            return Some(p.clone());
        }
        if let Some(file) = from {
            if let Ok(Some(own)) = self.package_of_file(file)
                && own.info.name == name
            {
                return Some((*own).clone());
            }
            for (dep, package) in self.project_dependencies(file) {
                if dep == name
                    && let Ok(package) = package
                {
                    return Some((*package).clone());
                }
            }
        }
        self.all_packages()
            .chain(bundled_packages().iter())
            .find(|p| p.info.name == name)
            .cloned()
    }
}

impl ModuleRegistry {
    /// The text a source file of a loaded program holds *now*: `origin`'s
    /// contents (or its [override](Self::override_file)) for a module that
    /// came from disk, the current registration of `name` for one held in
    /// memory. `None` when it can no longer be read or is no longer
    /// registered. What a reload compares against the text a program was
    /// compiled from.
    /// Whether `path` is the synthetic origin of a module of a package held
    /// in memory (host-registered or bundled in the binary) rather than a
    /// file on disk: nothing a host can watch for changes.
    pub fn is_memory_origin(&self, path: &Path) -> bool {
        self.all_packages()
            .chain(bundled_packages().iter())
            .any(|p| p.memory_source_at(path).is_some())
    }

    pub fn current_source(&self, name: &str, origin: Option<&Path>) -> Option<String> {
        match origin {
            Some(path) => {
                if let Some(source) = self.fs.override_text(path) {
                    return Some(source);
                }
                // A package registered from memory stamps its modules with a
                // path that names no file.
                if let Some(source) = self
                    .all_packages()
                    .chain(bundled_packages().iter())
                    .find_map(|p| p.memory_source_at(path))
                {
                    return Some(source.to_string());
                }
                self.fs.effective().read_text(path).ok()
            }
            None => self.memory.get(name).cloned(),
        }
    }
}

/// `path` with symlinks and `..` resolved, so two spellings of one file
/// compare equal. A path that cannot be canonicalized (it does not exist) is
/// returned as written.
///
/// A file that exists only on the current [`SourceFs`] layer (a session's
/// new file) canonicalizes under its canonical directory, so it meets the
/// overlay entry that holds it.
///
/// [`SourceFs`]: crate::source_fs::SourceFs
pub fn canonical_path(path: &Path) -> PathBuf {
    // The parent of a bare file name (`esc.ptl`) is the empty path, which
    // means the working directory, not the filesystem root.
    crate::source_fs::canonicalize(path)
}

/// `path` with `.` and `..` components folded away without touching the
/// filesystem. `None` when a `..` would climb above the path's root.
pub fn normalize_lexical(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    let mut depth = 0usize;
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 {
                    return None;
                }
                out.pop();
                depth -= 1;
            }
            Component::Normal(seg) => {
                out.push(seg);
                depth += 1;
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

/// `target` as a `/`-joined path relative to the directory `base`, without
/// its `.ptl` suffix: `level`, `ui/hud`, `../shared/rng`. How a loose file is
/// named. Both paths are expected canonical.
pub(crate) fn relative_module_name(base: &Path, target: &Path) -> String {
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

/// The canonical name of a loose file (one in no package): its path from the
/// entry file's directory `base`, written as a relative import would be,
/// `./level`, `./ui/hud`, `../shared/rng`. The `./` matters: a package name
/// is always an identifier, so no loose file can share a name with a package
/// (a loose `color.ptl` beside `import ui`, which loads the bundled `color`,
/// used to stop the program as "two different sources are both the module
/// 'color'"). The qualifier a file binds is still the last segment, and
/// messages show the file name ([`display_name_for`]).
pub(crate) fn loose_module_name(base: &Path, target: &Path) -> String {
    let name = relative_module_name(base, target);
    if name.starts_with("../") {
        name
    } else {
        format!("./{name}")
    }
}

/// The packages compiled into the binary, in the form the registry resolves
/// against.
fn bundled_packages() -> &'static [crate::package::Package] {
    static BUNDLED: std::sync::OnceLock<Vec<crate::package::Package>> = std::sync::OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            crate::bundled::BUNDLED_PACKAGES
                .iter()
                .filter_map(|b| crate::package::Package::bundled(b).ok())
                .collect()
        })
}

/// What each bundled package is, for listings.
pub fn bundled_package_infos() -> Vec<crate::package::PackageInfo> {
    bundled_packages().iter().map(|p| p.info.clone()).collect()
}

impl ModuleResolver for ModuleRegistry {
    fn parse_cache(&self) -> Option<&ParseCache> {
        Some(&self.parse_cache)
    }

    fn source_fs(&self) -> Option<std::sync::Arc<dyn crate::source_fs::SourceFs>> {
        Some(self.fs.effective())
    }

    fn begin_load(&self, entry: Option<&Path>) {
        let _fs = self.enter_fs();
        self.enclosing.borrow_mut().clear();
        self.dependency_packages.borrow_mut().clear();
        self.install_tried.borrow_mut().clear();
        *self.entry_dir.borrow_mut() = entry
            .and_then(Path::parent)
            .map(|dir| if dir.as_os_str().is_empty() { Path::new(".") } else { dir })
            .or(self.inline_import_dir.as_deref())
            .map(canonical_path);
    }

    fn project_error(&self) -> Option<String> {
        let _fs = self.enter_fs();
        self.project_package().err()
    }

    fn requires_of(&self, origin: Option<&Path>) -> Vec<crate::package::RequiredInterface> {
        let _fs = self.enter_fs();
        let of = |pkg: &crate::package::Package| {
            pkg.info
                .requires
                .iter()
                .map(|r| crate::package::RequiredInterface {
                    interface: r.interface.clone(),
                    version: r.version.clone(),
                    package: pkg.info.name.clone(),
                })
                .collect()
        };
        match origin {
            Some(file) => {
                if let Some(pkg) = self.memory_package_of(file) {
                    return of(pkg);
                }
                let dir = canonical_path(file.parent().unwrap_or(Path::new(".")));
                match self.enclosing_package(&dir) {
                    Ok(Some(pkg)) => of(&pkg),
                    _ => Vec::new(),
                }
            }
            None => match self.project_package() {
                Ok(Some(pkg)) => of(&pkg),
                _ => Vec::new(),
            },
        }
    }

    fn resolve(&self, path: &str, importer: &Importer) -> Result<ModuleSource, String> {
        let _fs = self.enter_fs();
        let mut found = if is_relative_import(path) {
            self.resolve_relative(path, importer)?
        } else {
            self.resolve_package_path(path, importer)?
        };
        // A module of a package held in memory carries a path that names no
        // file; an override of that path still wins, as it always has.
        if let ModuleOrigin::File(path) = &found.origin
            && let Some(source) = self.fs.override_text(path)
        {
            found.source = source;
        }
        Ok(found)
    }
}

impl ModuleRegistry {
    /// The package the directory `dir` belongs to: the one whose `petal.toml`
    /// is nearest at or above it. `Err` when that manifest will not load.
    fn enclosing_package(
        &self,
        dir: &Path,
    ) -> Result<Option<std::sync::Arc<crate::package::Package>>, String> {
        if let Some(hit) = self.enclosing.borrow().get(dir) {
            return Ok(hit.clone());
        }
        let found = if self.fs.effective().is_file(&dir.join(crate::package::MANIFEST_FILE)) {
            Some(std::sync::Arc::new(
                crate::package::Package::from_dir(dir).map_err(|e| e.to_string())?,
            ))
        } else {
            match dir.parent() {
                Some(parent) if parent != dir => self.enclosing_package(parent)?,
                _ => None,
            }
        };
        self.enclosing
            .borrow_mut()
            .insert(dir.to_path_buf(), found.clone());
        Ok(found)
    }

    /// The project: the package the entry file of the load in progress
    /// belongs to (the nearest `petal.toml` at or above it).
    fn project_package(&self) -> Result<Option<std::sync::Arc<crate::package::Package>>, String> {
        let dir = self.entry_dir.borrow().clone();
        match dir {
            Some(dir) => self.enclosing_package(&dir),
            None => Ok(None),
        }
    }

    /// The package the dependency `dep` of `owner` names. A `path` is
    /// resolved against the owner's root; a `git` or registry dependency is
    /// an error saying what is missing.
    fn dependency_package(
        &self,
        owner: &crate::package::Package,
        dep: &crate::package::Dependency,
    ) -> Result<std::sync::Arc<crate::package::Package>, String> {
        use crate::package::DependencySource;
        let load = |root: PathBuf, how: String| {
            if let Some(hit) = self.dependency_packages.borrow().get(&root) {
                return Ok(hit.clone());
            }
            let pkg = crate::package::Package::from_dir(&root).map_err(|e| {
                format!(
                    "dependency '{}' of package '{}' ({how}) does not load: {e}",
                    dep.name, owner.info.name
                )
            })?;
            let pkg = std::sync::Arc::new(pkg);
            self.dependency_packages
                .borrow_mut()
                .insert(root, pkg.clone());
            Ok(pkg)
        };
        // The project whose petal.lock and vendor/ answer for fetched
        // packages: the entry file's, or the owner itself when there is none.
        let project_root = || match self.project_package() {
            Ok(Some(project)) => canonical_path(&project.info.root),
            _ => canonical_path(&owner.info.root),
        };
        match &dep.source {
            DependencySource::Path(rel) => {
                let owner_root = canonical_path(&owner.info.root);
                let joined = owner_root.join(rel);
                let root = canonical_path(&normalize_lexical(&joined).unwrap_or(joined));
                // A package that was fetched may not reach outside what was
                // fetched with it.
                if let Some(tree) = crate::package_manager::registered()
                    .and_then(|pm| pm.fetched_tree_of(&project_root(), &owner_root))
                    && !root.starts_with(&tree)
                {
                    return Err(format!(
                        "dependency '{}' of package '{}' (path = \"{rel}\") leaves the \
                         repository the package was fetched from — a path dependency of a git \
                         package must stay inside it",
                        dep.name, owner.info.name
                    ));
                }
                load(root, format!("path = \"{rel}\""))
            }
            DependencySource::Git { url, tag, rev } => {
                use crate::package_manager::LocateError;
                let Some(pm) = crate::package_manager::registered() else {
                    return Err(format!(
                        "dependency '{}' of package '{}' is a git dependency ({url}), and this \
                         host has no package manager to find it: `petal package bundle` the package and \
                         register it with register_package instead",
                        dep.name, owner.info.name
                    ));
                };
                let project = project_root();
                let owner_root = canonical_path(&owner.info.root);
                let git = crate::package_manager::GitDependency { url, tag, rev };
                // The first git dependency a load meets checks the whole
                // graph against the lockfile, before any fetched package is
                // loaded: a manifest that has moved past petal.lock is
                // installed once, up front, so every importer then sees the
                // same single version.
                let install = self.install_on_demand
                    && self.install_tried.borrow_mut().insert(project.clone());
                let root = pm.locate_git(&project, &owner_root, &git, install).map_err(|e| {
                    match e {
                        LocateError::InstallFailed(e) => format!(
                            "dependency '{}' of package '{}' ({url}) could not be installed: {e}",
                            dep.name, owner.info.name
                        ),
                        LocateError::NotInstalled(e) => format!(
                            "dependency '{}' of package '{}' is a git dependency ({url}) that \
                             is not installed: {e} — run `petal package install`",
                            dep.name, owner.info.name
                        ),
                    }
                })?;
                load(canonical_path(&root), format!("git = \"{url}\""))
            }
            DependencySource::Registry(version) => Err(format!(
                "dependency '{} = \"{version}\"' of package '{}' names a registry version, and \
                 registries are not supported yet — use {{ path = \"…\" }} or {{ git = \"…\", \
                 tag = \"…\" }}",
                dep.name, owner.info.name
            )),
        }
    }

    /// Every package a file of the project can name through the project
    /// manifest's `[dependencies]`, for the project the file at `file`
    /// belongs to: `(import name, the package or why it does not load)`.
    /// Empty when no `petal.toml` is above the file.
    pub fn project_dependencies(
        &self,
        file: &Path,
    ) -> Vec<(String, Result<std::sync::Arc<crate::package::Package>, String>)> {
        let _fs = self.enter_fs();
        let dir = canonical_path(file.parent().unwrap_or(Path::new(".")));
        let Ok(Some(owner)) = self.enclosing_package(&dir) else {
            return Vec::new();
        };
        owner
            .info
            .dependencies
            .iter()
            .map(|dep| (dep.name.clone(), self.dependency_package(&owner, dep)))
            .collect()
    }

    /// The package the file at `file` belongs to: the nearest `petal.toml`
    /// at or above it.
    pub fn package_of_file(
        &self,
        file: &Path,
    ) -> Result<Option<std::sync::Arc<crate::package::Package>>, String> {
        let _fs = self.enter_fs();
        self.enclosing_package(&canonical_path(file.parent().unwrap_or(Path::new("."))))
    }

    /// The package an in-memory module file (one stamped with a synthetic
    /// path) belongs to.
    fn memory_package_of(&self, path: &Path) -> Option<&crate::package::Package> {
        self.all_packages()
            .chain(bundled_packages().iter())
            .find(|p| p.info.in_memory && path.starts_with(&p.info.module_dir))
    }

    /// `./x` / `../x`: against the importing file.
    fn resolve_relative(&self, path: &str, importer: &Importer) -> Result<ModuleSource, String> {
        let rel = Path::new(path);
        match importer.origin {
            Some(ModuleOrigin::File(file)) => {
                let dir = file.parent().unwrap_or(Path::new(""));
                // A module of an in-memory package: its "directory" is the
                // package itself.
                if let Some(pkg) = self.memory_package_of(file) {
                    let leaves = || {
                        format!(
                            "the path leaves the package '{}' — a relative import may not \
                             climb out of its package",
                            pkg.info.name
                        )
                    };
                    let target = normalize_lexical(&dir.join(rel)).ok_or_else(leaves)?;
                    let inside = target
                        .strip_prefix(&pkg.info.module_dir)
                        .map_err(|_| leaves())?;
                    let module = path_to_module(inside);
                    return pkg.load(&module).ok_or_else(|| {
                        pkg.nested_package_error(&module).unwrap_or_else(|| {
                            format!("package '{}' has no module '{module}'", pkg.info.name)
                        })
                    });
                }
                let dir = canonical_path(dir);
                let target = normalize_lexical(&dir.join(format!("{path}.ptl")))
                    .ok_or_else(|| "the path climbs above the filesystem root".to_string())?;
                // A file inside a package may not reach outside it.
                if let Some(pkg) = self.enclosing_package(&dir)? {
                    let root = canonical_path(&pkg.info.root);
                    if !target.starts_with(&root) {
                        return Err(format!(
                            "the path leaves the package '{}' (rooted at {}) — a relative \
                             import may not climb out of its package",
                            pkg.info.name,
                            root.display()
                        ));
                    }
                }
                let source = self
                    .fs
                    .effective()
                    .read_text(&target)
                    .map_err(|_| format!("no file {}", target.display()))?;
                let target = canonical_path(&target);
                Ok(ModuleSource {
                    name: self.package_name_of(&target)?,
                    source,
                    origin: ModuleOrigin::File(target),
                })
            }
            // An in-memory module, or an entry with no path: the path is
            // resolved against the importer's own registered name.
            Some(ModuleOrigin::Memory) | None => {
                let mut segments: Vec<&str> = importer
                    .name
                    .map(|n| n.split('/').collect())
                    .unwrap_or_default();
                segments.pop();
                for seg in path.split('/') {
                    match seg {
                        "." => {}
                        ".." => {
                            if segments.pop().is_none() {
                                return Err(
                                    "the path climbs above the modules the host registered"
                                        .to_string(),
                                );
                            }
                        }
                        seg => segments.push(seg),
                    }
                }
                let name = segments.join("/");
                match self.memory.get(&name) {
                    Some(source) => Ok(ModuleSource {
                        name: Some(name),
                        source: source.clone(),
                        origin: ModuleOrigin::Memory,
                    }),
                    None if importer.origin.is_none() && self.inline_import_dir.is_some() => {
                        let dir = self.inline_import_dir.as_deref().expect("just checked");
                        let stand_in = ModuleOrigin::File(dir.join(INLINE_ENTRY_NAME));
                        self.resolve_relative(
                            path,
                            &Importer {
                                name: None,
                                origin: Some(&stand_in),
                            },
                        )
                    }
                    None if importer.origin.is_none() => Err(format!(
                        "the importing program has no file path, and no module '{name}' is \
                         registered in memory"
                    )),
                    None => Err(format!("no module '{name}' is registered in memory")),
                }
            }
        }
    }

    /// The canonical name of the module at `file` (a canonical path) when it
    /// sits under a package's module directory; `None` for a loose file.
    fn package_name_of(&self, file: &Path) -> Result<Option<String>, String> {
        let Some(dir) = file.parent() else {
            return Ok(None);
        };
        let Some(pkg) = self.enclosing_package(dir)? else {
            return Ok(None);
        };
        let module_dir = canonical_path(&pkg.info.module_dir);
        Ok(file
            .strip_prefix(&module_dir)
            .ok()
            .map(|inside| pkg.canonical_name(&path_to_module(inside))))
    }

    /// The canonical name the *entry* file would have as a module, when it is
    /// part of a package. What stops a package's own modules importing the
    /// entry back.
    pub fn module_name_of_file(&self, file: &Path) -> Option<String> {
        let _fs = self.enter_fs();
        self.package_name_of(&canonical_path(file)).ok().flatten()
    }

    /// A path whose first segment is a package name.
    fn resolve_package_path(
        &self,
        path: &str,
        importer: &Importer,
    ) -> Result<ModuleSource, String> {
        if let Some(problem) = module_path_error(path) {
            return Err(problem);
        }
        // 1. What the host registered in memory, by full path…
        if let Some(source) = self.memory.get(path) {
            return Ok(ModuleSource {
                name: Some(path.to_string()),
                source: source.clone(),
                origin: ModuleOrigin::Memory,
            });
        }
        let (package, rest) = match path.split_once('/') {
            Some((head, rest)) => (head, Some(rest)),
            None => (path, None),
        };
        let load = |pkg: &crate::package::Package| -> Result<ModuleSource, String> {
            let module = rest.unwrap_or(&pkg.info.name);
            pkg.load(module).ok_or_else(|| match rest {
                Some(rest) => pkg
                    .nested_package_error(rest)
                    .unwrap_or_else(|| format!("package '{package}' has no module '{rest}'")),
                None => format!(
                    "package '{package}' has no module of its own name ({package}.ptl) to \
                     import as `{package}` — import one of its modules: {}",
                    list_some(&pkg.info.modules, package)
                ),
            })
        };
        // …and the packages it registered.
        if let Some(pkg) = self.packages.iter().find(|p| p.info.name == package) {
            return load(pkg);
        }
        // 2. The manifest: the package the importing file is part of, by its
        //    own name, and the dependencies its `petal.toml` lists — then the
        //    project's (the entry file's manifest), which also answers for
        //    code that has no manifest of its own to ask: `-e` code, and the
        //    modules of in-memory and bundled packages.
        let own = match importer.origin {
            Some(ModuleOrigin::File(file)) if self.memory_package_of(file).is_none() => {
                match file.parent() {
                    Some(dir) => self.enclosing_package(&canonical_path(dir))?,
                    None => None,
                }
            }
            _ => None,
        };
        let project = self.project_package()?;
        let mut asked: Option<&std::sync::Arc<crate::package::Package>> = None;
        for owner in own.iter().chain(project.iter()) {
            if asked.is_some_and(|a| std::sync::Arc::ptr_eq(a, owner)) {
                continue;
            }
            asked = Some(owner);
            if owner.info.name == package {
                return load(owner);
            }
            if let Some(dep) = owner.info.dependency(package) {
                let pkg = self.dependency_package(owner, dep)?;
                return load(&pkg);
            }
        }
        // A package the project vendored by hand: `vendor/<name>` answers
        // for a name no manifest lists, ahead of the search path and the
        // bundled copy.
        if let Some(project) = &project {
            let vendored = project
                .info
                .root
                .join(crate::package_manager::VENDOR_DIR)
                .join(package);
            if self.fs.effective().is_file(&vendored.join(crate::package::MANIFEST_FILE)) {
                let root = canonical_path(&vendored);
                let hit = self.dependency_packages.borrow().get(&root).cloned();
                let pkg = match hit {
                    Some(pkg) => pkg,
                    None => {
                        let pkg = std::sync::Arc::new(
                            crate::package::Package::from_dir(&root).map_err(|e| e.to_string())?,
                        );
                        self.dependency_packages
                            .borrow_mut()
                            .insert(root, pkg.clone());
                        pkg
                    }
                };
                return load(&pkg);
            }
        }
        // 3. The search path, 4. the binary.
        if let Some(pkg) = self
            .search_packages
            .iter()
            .chain(bundled_packages().iter())
            .find(|p| p.info.name == package)
        {
            return load(pkg);
        }

        // Nothing by that name. The commonest cause is a sibling file
        // imported the old way.
        let beside = match importer.origin {
            Some(ModuleOrigin::File(file)) => file.parent(),
            Some(ModuleOrigin::Memory) => None,
            None => self.inline_import_dir.as_deref(),
        };
        if let Some(dir) = beside
            && self.fs.effective().is_file(&module_file_path(dir, path))
        {
            return Err(format!(
                "there is no package named '{package}' — a bare name is always a package. \
                 The file beside this one is `import ./{path}` (`petal migrate` rewrites \
                 these)"
            ));
        }
        if crate::bundled::MERGED_INTO_CORE.contains(&path) {
            return Err(format!(
                "there is no package named '{package}': its builtins are declared by `core` now \
                 and are in scope with no import. Delete this import (`petal migrate` does)"
            ));
        }
        if let Some(message) = omitted_library_error(package) {
            return Err(message);
        }
        Err(format!(
            "there is no package named '{package}': not registered by the host, not the \
             importing file's own package or a [dependencies] entry of its petal.toml, not on \
             a search path (-I, PETAL_PATH), and not bundled. A file beside this one is \
             imported as `./{path}`"
        ))
    }
}

/// The error for an import of `package` when it is a bundled library this
/// build of the crate leaves out (`petal::bundled::OMITTED_LIBRARIES`).
fn omitted_library_error(package: &str) -> Option<String> {
    let (name, feature) = crate::bundled::OMITTED_LIBRARIES
        .iter()
        .find(|(name, _)| *name == package)?;
    Some(format!(
        "package `{name}` is not in this build of Petal: enable the `{feature}` feature of \
         the `petal` crate, or register it with `register_package` (see `petal package bundle`)"
    ))
}

/// `a, b, c, +N more`, each prefixed with the package name.
fn list_some(modules: &[String], package: &str) -> String {
    if modules.is_empty() {
        return "(it has none)".to_string();
    }
    let mut out: Vec<String> = modules
        .iter()
        .take(4)
        .map(|m| format!("{package}/{m}"))
        .collect();
    if modules.len() > 4 {
        out.push(format!("+{} more", modules.len() - 4));
    }
    out.join(", ")
}

/// `a/b.ptl` → `a/b`.
fn path_to_module(path: &Path) -> String {
    path.with_extension("")
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The file a module path names under `dir`: each segment is a directory, the
/// last one the `.ptl` file (`bloom/menu` → `<dir>/bloom/menu.ptl`).
pub(crate) fn module_file_path(dir: &Path, name: &str) -> PathBuf {
    let mut path = dir.to_path_buf();
    let mut segments = name.split('/').peekable();
    while let Some(segment) = segments.next() {
        if segments.peek().is_some() {
            path.push(segment);
        } else {
            path.push(format!("{segment}.ptl"));
        }
    }
    path
}

/// How a module is named in diagnostics. A flat module keeps today's bare file
/// name (`ui.ptl`); a nested one keeps its path (`bloom/menu.ptl`), because two
/// namespaces may well ship the same file name and an error has to say which
/// one it means.
fn display_name_for(name: &str, origin: &ModuleOrigin) -> String {
    // A loose file's `./` prefix keeps its name apart from a package's; a
    // message names the file as the reader sees it (`color.ptl`, `ui/hud.ptl`).
    let name = name.strip_prefix("./").unwrap_or(name);
    match origin {
        ModuleOrigin::File(path) if !name.contains('/') => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("{name}.ptl")),
        ModuleOrigin::File(_) => format!("{name}.ptl"),
        ModuleOrigin::Memory => name.to_string(),
    }
}

/// Why a module path is unusable, or `None` when it is fine. A path is one or
/// more identifier-shaped segments joined by `/`; `.` and `..` are rejected so
/// an import can never climb out of the root it is resolved against, and the
/// separator characters are rejected so a path cannot smuggle in an absolute
/// or Windows-style location. The parser rejects most of this at the syntax
/// level; this is the backstop for paths that arrive another way (a host's
/// `register_module` name, an implicit-import list, a hand-built AST).
fn module_path_error(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("a module path may not be empty".to_string());
    }
    for segment in name.split('/') {
        if segment.is_empty() {
            return Some(format!("module path '{name}' has an empty segment"));
        }
        if segment == "." || segment == ".." {
            return Some(format!(
                "module path '{name}' may not contain '.' or '..' — a path segment names a \
                 directory under the module root"
            ));
        }
        if segment.contains(['\\', ':']) {
            return Some(format!("module path '{name}' may not contain '\\' or ':'"));
        }
    }
    None
}

/// One import binding the compiler must materialize in the importing file's
/// scope. `implicit` imports bind every export bare but *weakly*: the file's
/// own declarations shadow them silently, and they never raise collision
/// errors (mirroring how builtins behave).
#[derive(Clone)]
pub struct ResolvedImport {
    /// The statement, with `module` replaced by the module's canonical name.
    pub decl: ImportDecl,
    pub implicit: bool,
    /// The path as the file wrote it (`./hud`, `bloom/menu`): what a
    /// diagnostic that suggests an import line should spell.
    pub written: String,
}

/// One parsed source file, ready for compilation. `name` is `None` for the
/// entry file. `stmts` no longer contain the leading `import` statements —
/// those are extracted into `imports`.
pub struct LoadedModule {
    pub name: Option<String>,
    /// Display name used in diagnostics (`ui.ptl`, or the module name for
    /// in-memory modules).
    pub display_name: String,
    pub source: String,
    pub origin: Option<PathBuf>,
    pub stmts: Vec<Stmt>,
    pub imports: Vec<ResolvedImport>,
    pub file_id: FileId,
    /// The host interfaces the package this file belongs to requires (its
    /// manifest's `[requires]`); empty for a file of no package.
    pub requires: Vec<crate::package::RequiredInterface>,
    /// The file's `@module_doc(…)` (docs/standard-docs/language-guide/annotations.md): what
    /// documents the module, and, for a package's root module, the package.
    /// Compile-time only, like [`Stmt::doc`]: nothing reads it to decide
    /// what runs.
    pub module_doc: Option<crate::ast::Doc>,
}

/// The display name of an entry "file" that has no path (`-e` code, a host
/// string).
pub const INLINE_ENTRY_NAME: &str = "<entry>";

/// Load the entry source and every transitively imported module. Returns the
/// modules in dependency post-order with the entry file **last** — the order
/// the compiler emits them into the merged root block, so each module's
/// top-level statements execute exactly once, before its importers.
///
/// A module name resolves at most once per load (diamond imports dedupe).
/// Cycles and unresolvable names are errors.
///
/// The one implicit import is the core prelude: `gated_imports` (`std`) is
/// merged *only when the program references one of its exports*, and then
/// binds every export bare and weakly at the lowest precedence, in every
/// module. This keeps the prelude zero-cost: a script that never calls
/// `sum`/`first`/… compiles byte-for-byte as if `std` didn't exist. A host has
/// no implicit imports of its own: a script that uses a host's names imports
/// the host's interface package (`import ui`).
pub fn load_modules(
    entry_source: &str,
    entry_origin: Option<&Path>,
    resolver: &dyn ModuleResolver,
    gated_imports: &[String],
) -> Result<Vec<LoadedModule>, LoadError> {
    let entry_display = entry_origin
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| INLINE_ENTRY_NAME.to_string());
    let (stmts, entry_doc) =
        parse_module(entry_source, ENTRY_FILE, None, resolver.parse_cache(), "")?;
    let (explicit_imports, stmts) = split_imports(stmts);
    let (mut explicit_imports, stmts) = (explicit_imports, stmts);
    for import in &explicit_imports {
        reject_star(&import.decl, &entry_display)?;
    }
    let entry_module_origin = entry_origin.map(|p| ModuleOrigin::File(p.to_path_buf()));
    let _fs = resolver.source_fs().map(crate::source_fs::enter);
    resolver.begin_load(entry_origin);
    if let Some(problem) = resolver.project_error() {
        return Err(LoadError::message(Phase::Module, problem));
    }

    // Loose files are named by their path from the entry file's directory.
    let entry_canonical = entry_origin.map(canonical_path);
    let base_dir = entry_canonical
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok().map(|d| canonical_path(&d)))
        .unwrap_or_default();
    let mut walker = Walker {
        resolver,
        loaded: HashMap::new(),
        in_progress: Vec::new(),
        out: Vec::new(),
        next_file: 1,
        resolved: HashMap::new(),
        base_dir,
        entry_file: entry_canonical,
    };
    let entry_importer = Importer {
        name: None,
        origin: entry_module_origin.as_ref(),
    };

    // The entry's explicit imports, each walked depth-first.
    for import in &mut explicit_imports {
        import.decl.module =
            walker.visit(&import.decl.module, &entry_importer, &entry_display)?;
        keep_written_qualifier(import);
    }
    let mut imported_modules = std::mem::take(&mut walker.out);
    let ungated = explicit_imports;

    // Reference-gate the core prelude: include a gated module only when the
    // entry or one of the always-merged modules names one of its exports. An
    // included prelude module's own references can pull in a further one, so
    // iterate to a fixpoint.
    let mut refs: HashSet<String> = HashSet::new();
    collect_module_refs(&stmts, &mut refs);
    for m in imported_modules.iter() {
        collect_module_refs(&m.stmts, &mut refs);
    }
    let scanned: Vec<(String, Vec<String>, HashSet<String>)> = gated_imports
        .iter()
        .map(|name| {
            let (exports, idents) = scan_gated_module(resolver, name, &entry_importer)?;
            Ok((name.clone(), exports, idents))
        })
        .collect::<Result<_, LoadError>>()?;
    let mut included: HashSet<String> = HashSet::new();
    loop {
        let mut progressed = false;
        for (name, exports, idents) in &scanned {
            if included.contains(name) {
                continue;
            }
            if exports.iter().any(|e| refs.contains(e)) {
                included.insert(name.clone());
                refs.extend(idents.iter().cloned());
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }

    // Walk the referenced gated modules and bind them ahead of everything else
    // (lowest precedence). Preserve the caller's order for determinism.
    let mut gated_decls: Vec<ResolvedImport> = Vec::new();
    for name in gated_imports.iter().filter(|n| included.contains(*n)) {
        let canonical = walker.visit(name, &entry_importer, &entry_display)?;
        gated_decls.push(ResolvedImport {
            decl: import_all(&canonical),
            implicit: true,
            written: name.clone(),
        });
    }
    let gated_modules = std::mem::take(&mut walker.out);

    // What each gated module needs, transitively. A gated module may import
    // a module the entry imports too (a host prelude `ui` imports `color`,
    // and so may the script): that module was walked with the entry's, but
    // it is the gated module's dependency.
    let graph: HashMap<&str, Vec<&str>> = gated_modules
        .iter()
        .chain(imported_modules.iter())
        .filter_map(|m| {
            let deps = m.imports.iter().map(|i| i.decl.module.as_str()).collect();
            Some((m.name.as_deref()?, deps))
        })
        .collect();
    let needs = |root: &str| -> HashSet<String> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut stack = vec![root];
        while let Some(name) = stack.pop() {
            for &dep in graph.get(name).into_iter().flatten() {
                if seen.insert(dep.to_string()) {
                    stack.push(dep);
                }
            }
        }
        seen
    };
    let gated_needs: Vec<(ResolvedImport, HashSet<String>)> = gated_decls
        .iter()
        .map(|d| (d.clone(), needs(&d.decl.module)))
        .collect();
    let tangled = imported_modules.iter().any(|m| {
        m.name
            .as_ref()
            .is_some_and(|n| gated_needs.iter().any(|(_, needs)| needs.contains(n)))
    });

    // The gated prelude binds inside *every* module, not just the entry: a
    // library module is ordinary Petal and expects `has_field`/`sum`/… to
    // resolve there exactly as they do in a script. Gated decls stay
    // lowest-precedence, so a module's own imports and declarations shadow
    // them. A module a gated module needs does not bind that one: it is
    // compiled before it. A gated module the script also imports explicitly
    // (a `[host]` import the script, or a prelude file joined to it, names)
    // was walked with the entry's imports, but it binds no gated module, as
    // the ones walked here do not: binding itself would make it its own
    // importer, and binding another (`ui` binding `garden` while `garden`
    // binds `ui`) a cycle.
    let gated_names: HashSet<&str> = gated_decls.iter().map(|d| d.decl.module.as_str()).collect();
    for m in &mut imported_modules {
        let name = m.name.as_deref();
        if name.is_some_and(|n| gated_names.contains(n)) {
            continue;
        }
        let mut imports: Vec<ResolvedImport> = gated_needs
            .iter()
            .filter(|(_, needs)| !name.is_some_and(|n| needs.contains(n)))
            .map(|(decl, _)| decl.clone())
            .collect();
        imports.extend(std::mem::take(&mut m.imports));
        m.imports = imports;
    }

    // Assemble: the prelude runs first, then the imported modules, then the
    // entry. The entry's import list mirrors that precedence order. When a
    // gated module needs one of the imported modules, that one moves ahead
    // of it.
    let mut modules = gated_modules;
    modules.extend(imported_modules);
    if tangled {
        modules = dependency_order(modules);
    }
    let mut entry_imports = gated_decls;
    entry_imports.extend(ungated);
    modules.push(LoadedModule {
        name: None,
        display_name: entry_display,
        source: entry_source.to_string(),
        origin: entry_origin.map(Path::to_path_buf),
        stmts,
        imports: entry_imports,
        file_id: ENTRY_FILE,
        requires: resolver.requires_of(entry_origin),
        module_doc: entry_doc,
    });
    Ok(modules)
}

/// `modules` reordered so that each comes after every module it imports,
/// keeping the given order wherever it already does.
fn dependency_order(modules: Vec<LoadedModule>) -> Vec<LoadedModule> {
    let index: HashMap<&str, usize> = modules
        .iter()
        .enumerate()
        .filter_map(|(i, m)| Some((m.name.as_deref()?, i)))
        .collect();
    fn visit(
        i: usize,
        modules: &[LoadedModule],
        index: &HashMap<&str, usize>,
        visited: &mut [bool],
        order: &mut Vec<usize>,
    ) {
        if visited[i] {
            return;
        }
        visited[i] = true;
        for import in &modules[i].imports {
            if let Some(&j) = index.get(import.decl.module.as_str()) {
                visit(j, modules, index, visited, order);
            }
        }
        order.push(i);
    }
    let mut visited = vec![false; modules.len()];
    let mut order = Vec::with_capacity(modules.len());
    for i in 0..modules.len() {
        visit(i, &modules, &index, &mut visited, &mut order);
    }
    drop(index);
    let mut slots: Vec<Option<LoadedModule>> = modules.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|i| slots[i].take())
        .collect()
}

/// A plain import's qualifier is the last segment *as written*. It differs
/// from the canonical name's only for a dependency whose manifest key is not
/// the package's own name (`tw = { path = "../tween" }`: `import tw` loads the
/// module `tween` and binds the qualifier `tw`).
fn keep_written_qualifier(import: &mut ResolvedImport) {
    if import.decl.alias.is_some() || import.decl.names.is_some() {
        return;
    }
    let written = crate::ast::module_local_name(&import.written);
    if written != crate::ast::module_local_name(&import.decl.module) {
        import.decl.alias = Some(written.to_string());
    }
}

/// `import m: *` no longer exists: a plain `import m` is that form now.
fn reject_star(decl: &ImportDecl, display: &str) -> Result<(), LoadError> {
    if !decl.star {
        return Ok(());
    }
    let keyword = if decl.exported { "pub import" } else { "import" };
    Err(LoadError::message(
        Phase::Module,
        format!(
            "{display}: `{keyword} {m}: *` is no longer a form — a plain `{keyword} {m}` \
             binds every export of the module (`petal migrate` rewrites these)",
            m = decl.module
        ),
    ))
}

/// `import <name>` binding all of the module's exports (no alias, no selection).
fn import_all(name: &str) -> ImportDecl {
    ImportDecl {
        module: name.to_string(),
        alias: None,
        names: None,
        star: false,
        exported: false,
    }
}

/// The top-level names a statement declares (`fn f`, `let x`, `state s`,
/// `enum E`), for reading a module's exported surface.
fn declared_name(kind: &StmtKind) -> Option<&str> {
    match kind {
        StmtKind::Let { name, .. }
        | StmtKind::FnDecl { name, .. }
        | StmtKind::NativeFn(crate::ast::NativeFnDecl { name, .. })
        | StmtKind::State { name, .. }
        | StmtKind::EnumDecl { name, .. } => Some(name),
        _ => None,
    }
}

/// Resolve and parse a gated (core-prelude) module without loading it, to learn
/// its exported names (what a reference must name to pull it in) and the
/// identifiers it itself references (so one prelude module can pull in another).
fn scan_gated_module(
    resolver: &dyn ModuleResolver,
    name: &str,
    importer: &Importer,
) -> Result<(Vec<String>, HashSet<String>), LoadError> {
    let mut exports = Vec::new();
    let mut idents = HashSet::new();
    let mut seen = HashSet::new();
    scan_gated_into(resolver, name, importer, &mut seen, &mut exports, &mut idents)?;
    Ok((exports, idents))
}

/// [`scan_gated_module`]'s walk: the exports of the module at `path` are its
/// own `pub` declarations and what it re-exports (`pub import ./input`, or
/// the names of `pub import x: a, b`), since an importer binds those too.
/// `seen` stops a re-export cycle. An unresolvable re-export is the module
/// loader's to report when the module is loaded; only the module itself
/// must resolve.
fn scan_gated_into(
    resolver: &dyn ModuleResolver,
    path: &str,
    importer: &Importer,
    seen: &mut HashSet<String>,
    exports: &mut Vec<String>,
    idents: &mut HashSet<String>,
) -> Result<(), LoadError> {
    let resolved = resolver.resolve(path, importer).map_err(|why| {
        LoadError::message(
            Phase::Module,
            format!("cannot find implicit prelude module '{path}': {why}"),
        )
    })?;
    let display = display_name_for(path, &resolved.origin);
    let key = match (&resolved.name, &resolved.origin) {
        (Some(name), _) => name.clone(),
        (None, ModuleOrigin::File(file)) => file.display().to_string(),
        (None, ModuleOrigin::Memory) => path.to_string(),
    };
    if !seen.insert(key) {
        return Ok(());
    }
    // Keyed apart from the load of the same module (`visit`), which stamps
    // its spans with the module's own file id.
    let (stmts, _) = parse_module(
        &resolved.source,
        ENTRY_FILE,
        Some(&display),
        resolver.parse_cache(),
        &format!("scan {path}"),
    )?;
    let (imports, stmts) = split_imports(stmts);
    exports.extend(
        stmts
            .iter()
            .filter(|s| s.exported)
            .filter_map(|s| declared_name(&s.kind).map(str::to_string)),
    );
    collect_module_refs(&stmts, idents);
    let this = Importer {
        name: resolved.name.as_deref(),
        origin: Some(&resolved.origin),
    };
    for import in imports.iter().filter(|i| i.decl.exported) {
        match &import.decl.names {
            Some(names) => exports.extend(names.iter().cloned()),
            None => {
                let _ = scan_gated_into(resolver, &import.decl.module, &this, seen, exports, idents);
            }
        }
    }
    Ok(())
}

/// The names a module references that could resolve to a *prelude* export: every
/// bare identifier used (`ExprKind::Ident`), minus the names the module declares
/// at its own top level. A top-level `let`/`fn`/`state`/`enum` of name `N`
/// shadows the (weak) prelude binding of `N` throughout the module, so a use of
/// `N` there is never the prelude's — dropping it keeps a variable that merely
/// shares a stdlib name (e.g. `state count`) from pulling the prelude in.
/// Nested/local declarations are deliberately *not* subtracted: they shadow only
/// their own scope, so a sibling use of `N` may still want the prelude.
fn collect_module_refs(stmts: &[Stmt], refs: &mut HashSet<String>) {
    struct Collector<'a> {
        names: &'a mut HashSet<String>,
    }
    impl ExprVisitor for Collector<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            if let ExprKind::Ident(name) = &e.kind {
                self.names.insert(name.clone());
            }
            walk_expr(self, e);
        }
    }
    let mut used = HashSet::new();
    let mut c = Collector { names: &mut used };
    for s in stmts {
        c.visit_stmt(s);
    }
    for s in stmts {
        if let Some(n) = declared_name(&s.kind) {
            used.remove(n);
        }
    }
    refs.extend(used);
}

struct Walker<'a> {
    resolver: &'a dyn ModuleResolver,
    /// Canonical name → where the module loaded under it came from.
    loaded: HashMap<String, ModuleOrigin>,
    /// DFS stack of canonical module names currently being loaded, for cycle
    /// reporting.
    in_progress: Vec<String>,
    /// Finished modules in dependency post-order.
    out: Vec<LoadedModule>,
    next_file: u16,
    /// (import path as written, the importing module or directory) → the
    /// canonical name it resolved to, so a module imported from many files is
    /// read once.
    resolved: HashMap<(String, String), String>,
    /// The directory loose files are named relative to: the entry file's.
    base_dir: PathBuf,
    /// The entry file's canonical path, which nothing may import.
    entry_file: Option<PathBuf>,
}

impl Walker<'_> {
    /// Load the module `path` names when written in `importer`, and everything
    /// it imports. Returns the module's canonical name.
    fn visit(
        &mut self,
        path: &str,
        importer: &Importer,
        importer_display: &str,
    ) -> Result<String, LoadError> {
        // What the same spelling resolved to from the same place before.
        let memo_key = (
            path.to_string(),
            match importer.origin {
                Some(ModuleOrigin::File(file)) => file
                    .parent()
                    .map(|d| d.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                _ => format!("<{}>", importer.name.unwrap_or("")),
            },
        );
        if let Some(name) = self.resolved.get(&memo_key) {
            let name = name.clone();
            self.check_cycle(&name)?;
            return Ok(name);
        }

        let resolved = self.resolver.resolve(path, importer).map_err(|why| {
            LoadError::message(
                Phase::Module,
                format!("cannot find module '{path}' (imported by {importer_display}): {why}"),
            )
        })?;
        if let (ModuleOrigin::File(file), Some(entry)) = (&resolved.origin, &self.entry_file)
            && (file == entry || canonical_path(file) == *entry)
        {
            return Err(LoadError::message(
                Phase::Module,
                format!(
                    "import cycle: '{path}' (imported by {importer_display}) is the program's \
                     entry file"
                ),
            ));
        }
        let name = match (&resolved.name, &resolved.origin) {
            (Some(name), _) => name.clone(),
            (None, ModuleOrigin::File(file)) => loose_module_name(&self.base_dir, file),
            (None, ModuleOrigin::Memory) => path.to_string(),
        };
        self.resolved.insert(memo_key, name.clone());

        if let Some(origin) = self.loaded.get(&name) {
            let same = match (origin, &resolved.origin) {
                (ModuleOrigin::File(a), ModuleOrigin::File(b)) => {
                    a == b || canonical_path(a) == canonical_path(b)
                }
                (a, b) => a == b,
            };
            if !same {
                return Err(LoadError::message(
                    Phase::Module,
                    format!(
                        "two different sources are both the module '{name}': {} and {} \
                         (imported by {importer_display})",
                        describe_origin(origin),
                        describe_origin(&resolved.origin)
                    ),
                ));
            }
            return Ok(name);
        }
        self.check_cycle(&name)?;

        let display_name = display_name_for(&name, &resolved.origin);
        let file_id = FileId(self.next_file);
        self.next_file = self.next_file.checked_add(1).ok_or_else(|| {
            LoadError::message(
                Phase::Module,
                "too many modules (file table limit is 65535)",
            )
        })?;

        let (stmts, module_doc) = parse_module(
            &resolved.source,
            file_id,
            Some(&display_name),
            self.resolver.parse_cache(),
            &format!("module {name}"),
        )?;
        let (mut imports, stmts) = split_imports(stmts);

        self.in_progress.push(name.clone());
        for import in &mut imports {
            reject_star(&import.decl, &display_name)?;
            import.decl.module = self.visit(
                &import.decl.module,
                &Importer {
                    name: Some(&name),
                    origin: Some(&resolved.origin),
                },
                &display_name,
            )?;
            keep_written_qualifier(import);
        }
        self.in_progress.pop();

        self.loaded.insert(name.clone(), resolved.origin.clone());
        let requires = match &resolved.origin {
            ModuleOrigin::File(path) => self.resolver.requires_of(Some(path)),
            ModuleOrigin::Memory => Vec::new(),
        };
        self.out.push(LoadedModule {
            name: Some(name.clone()),
            display_name,
            source: resolved.source,
            origin: match resolved.origin {
                ModuleOrigin::File(path) => Some(path),
                ModuleOrigin::Memory => None,
            },
            stmts,
            imports,
            file_id,
            requires,
            module_doc,
        });
        Ok(name)
    }

    fn check_cycle(&self, name: &str) -> Result<(), LoadError> {
        if let Some(pos) = self.in_progress.iter().position(|n| n == name) {
            let mut cycle: Vec<&str> = self.in_progress[pos..].iter().map(String::as_str).collect();
            cycle.push(name);
            return Err(LoadError::message(
                Phase::Module,
                format!("import cycle: {}", cycle.join(" -> ")),
            ));
        }
        Ok(())
    }
}

fn describe_origin(origin: &ModuleOrigin) -> String {
    match origin {
        ModuleOrigin::File(path) => path.display().to_string(),
        ModuleOrigin::Memory => "a module registered in memory".to_string(),
    }
}

/// Lex + parse one module's source, tagging spans with `file_id`. Errors from
/// non-entry modules are prefixed with the module's display name (entry-file
/// errors keep today's format).
fn parse_module(
    source: &str,
    file_id: FileId,
    display_name: Option<&str>,
    cache: Option<&ParseCache>,
    cache_key: &str,
) -> Result<ParsedModule, LoadError> {
    if let Some(parsed) = cache.and_then(|c| c.get(cache_key, file_id, source)) {
        return Ok(parsed);
    }
    let parsed = parse_module_uncached(source, file_id, display_name)?;
    if let Some(cache) = cache {
        cache.put(cache_key, file_id, source, &parsed);
    }
    Ok(parsed)
}

fn parse_module_uncached(
    source: &str,
    file_id: FileId,
    display_name: Option<&str>,
) -> Result<ParsedModule, LoadError> {
    let (_tree, stmts, doc) = crate::cst::parse_source_documented(source, file_id).map_err(|mut e| {
        // Tagging each item with the module's display name reproduces the
        // old `format!("{name}: {e}")` annotation byte for byte; entry-file
        // errors carry no file and so are unchanged.
        if let Some(name) = display_name {
            for item in &mut e.items {
                item.file = Some(name.to_string());
            }
        }
        e
    })?;
    Ok((stmts, doc))
}

/// Split a parsed statement list into its leading imports and the rest.
/// The parser guarantees imports form a prefix.
fn split_imports(stmts: Vec<Stmt>) -> (Vec<ResolvedImport>, Vec<Stmt>) {
    let mut imports = Vec::new();
    let mut rest = Vec::new();
    for stmt in stmts {
        match stmt.kind {
            StmtKind::Import(decl) => imports.push(ResolvedImport {
                written: decl.module.clone(),
                decl,
                implicit: false,
            }),
            _ => rest.push(stmt),
        }
    }
    (imports, rest)
}

#[cfg(test)]
mod tests;
