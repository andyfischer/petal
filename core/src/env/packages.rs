//! Module registration and resolution: in-memory modules, module paths,
//! packages and their interfaces, and what an import resolves to.

use crate::cold_sort::ColdSort;
use super::*;

impl Env {
    // ── Module registration & resolution ─────────────────────────

    /// Register an in-memory module: `import name` resolves to `source`
    /// without touching the filesystem. This is how an embedder ships a
    /// Petal-source library (e.g. `env.register_module("ui", include_str!(
    /// "ui.ptl"))`) and how wasm hosts with no filesystem provide modules.
    /// `name` is a package path (`ui`, `bloom/menu`) and is the first place
    /// that path is looked up. A relative import in `source` resolves against
    /// `name` (`./motion` in `bloom/menu` is `bloom/motion`). Call before
    /// `load_program`.
    pub fn register_module(&mut self, name: &str, source: &str) {
        self.modules.register(name, source);
        self.apply_interface(source);
    }

    /// Give the natives registered so far the parameter lists the `native fn`
    /// declarations of `source` give them (see
    /// [`declare_natives`](Self::declare_natives)). Best-effort: a source
    /// that does not parse is reported when a program imports it.
    fn apply_interface(&mut self, source: &str) {
        if source.contains("native fn")
            && let Ok(decls) = crate::native_decl::NativeDecls::parse(source)
        {
            decls.apply_to(&mut self.native_fns);
        }
    }

    /// Apply the interface every module of the registered package `name`
    /// declares.
    fn apply_package_interface(&mut self, name: &str) {
        for (_, source) in self.modules.package_sources(name).unwrap_or_default() {
            self.apply_interface(&source);
        }
    }

    /// Add a directory to the package search path. The CLI's `-I <dir>`
    /// lands here; `PETAL_PATH` directories are searched after these.
    ///
    /// `dir` itself, and each directory directly under it, is offered as a
    /// package when it holds a `petal.toml` (see [`crate::package`]), so
    /// dropping a library beside a search path makes it importable as
    /// `<package>/<module>`. A search path finds packages only: a loose
    /// `.ptl` file is imported relative to its importer (`import ./x`).
    /// Packages found here rank below the host's own registrations and the
    /// importing file's own package, and above the bundled ones.
    ///
    /// Discovery is best-effort — a manifest that will not load is collected
    /// into [`package_errors`](Self::package_errors) rather than thrown,
    /// because a search directory is allowed to contain things that are not
    /// packages. Use [`add_package`](Self::add_package) when the caller
    /// knows the directory *is* a library and wants the error.
    pub fn add_module_path(&mut self, dir: std::path::PathBuf) {
        let (packages, errors) = crate::package::discover_packages(&dir);
        for package in packages {
            // First search directory wins, matching search-path precedence.
            self.modules.add_search_package(package);
        }
        self.package_errors.extend(errors);
    }

    /// Register a whole library from its root directory — the one call that
    /// replaces a loop of [`register_module`](Self::register_module)s.
    ///
    /// `root` must hold a `petal.toml`; every `.ptl` file under the package's
    /// module directory becomes importable as `<name>/<module>`, where `name`
    /// is the manifest's `[package] name`. Returns what was registered.
    /// Errors (missing/malformed manifest, bad name, missing module
    /// directory) are [`LoadError`](crate::error::LoadError)s naming the file.
    pub fn add_package(
        &mut self,
        root: impl AsRef<std::path::Path>,
    ) -> Result<crate::package::PackageInfo, crate::error::LoadError> {
        let package = crate::package::Package::from_dir(root.as_ref())?;
        let info = package.info.clone();
        self.modules.add_package(package);
        self.apply_package_interface(&info.name);
        Ok(info)
    }

    /// The in-memory twin of [`add_package`](Self::add_package): register a
    /// whole library from sources the host already holds — `include_str!`,
    /// `include_dir!`, or anything a wasm host carries with no filesystem.
    ///
    /// ```no_run
    /// # let mut env = petal::env::Env::new();
    /// env.register_package("bloom", [
    ///     ("menu", include_str!("../../prelude/std.ptl")),
    ///     ("motion", include_str!("../../prelude/std.ptl")),
    /// ]).unwrap();
    /// ```
    ///
    /// Module names are package-relative (`menu`, `ui/menu`); a `.ptl` suffix
    /// is stripped if present. The modules are then importable as
    /// `bloom/menu`, and reach each other with `import ./motion`.
    pub fn register_package<N: AsRef<str>, S: AsRef<str>>(
        &mut self,
        name: &str,
        modules: impl IntoIterator<Item = (N, S)>,
    ) -> Result<crate::package::PackageInfo, crate::error::LoadError> {
        let package = crate::package::Package::in_memory(name, modules)?;
        let info = package.info.clone();
        self.modules.add_package(package);
        self.apply_package_interface(&info.name);
        Ok(info)
    }

    /// Register a package the host compiled in with
    /// [`embed_package!`](crate::embed_package): what
    /// [`add_package`](Self::add_package) does for a directory on disk, for
    /// the copy of it in the binary.
    ///
    /// ```ignore
    /// static CANVAS: EmbeddedPackage = petal::embed_package!("../packages/canvas");
    /// env.register_embedded_package(&CANVAS)?;
    /// ```
    pub fn register_embedded_package(
        &mut self,
        package: &crate::package::EmbeddedPackage,
    ) -> Result<crate::package::PackageInfo, crate::error::LoadError> {
        let package = crate::package::Package::embedded(package)?;
        let info = package.info.clone();
        self.modules.add_package(package);
        self.apply_package_interface(&info.name);
        Ok(info)
    }

    /// [`register_embedded_package`](Self::register_embedded_package) for an
    /// interface package whose natives this host registers, announced as
    /// provided at its manifest's version
    /// ([`provides_package`](Self::provides_package)), so scripts and
    /// packages that `[requires]` it load.
    pub fn provide_embedded_package(
        &mut self,
        package: &crate::package::EmbeddedPackage,
    ) -> Result<crate::package::PackageInfo, String> {
        let info = self.register_embedded_package(package).map_err(|e| e.to_string())?;
        self.provides_package(&info.name)?;
        Ok(info)
    }

    /// Check this `Env`'s registered natives against the interface packages
    /// that declare them: every `native fn` a module of `packages` declares
    /// must be registered here, and every native registered here beyond the
    /// builtins and the bundled interface packages (`query`) must be declared
    /// by one of them.
    ///
    /// This is a host's drift test. A host registers its natives and its
    /// interface package(s), then asserts
    /// `env.verify_interface(&["ui", "sdl"]).is_ok()`: a native added in Rust
    /// with no declaration is unreachable from script, and a declaration
    /// with no native is a load error for every script that uses it, and
    /// this reports both before a user does.
    ///
    /// Each name is a package (host-registered, on a search path, or bundled),
    /// one module of a package (`ui/input`, for a host that registers only
    /// that half), or a module registered in memory under that name. Passing all of a
    /// host's packages in one call is what makes the "registered but not
    /// declared" half meaningful.
    pub fn verify_interface(&self, packages: &[&str]) -> Result<(), InterfaceMismatch> {
        let mut mismatch = InterfaceMismatch::default();
        let mut declared: std::collections::HashSet<String> = Default::default();
        for name in packages {
            let Some(sources) = self.modules.package_sources(name) else {
                mismatch
                    .problems
                    .push(format!("no package or module named '{name}' is available"));
                continue;
            };
            for (module, source) in sources {
                match crate::native_decl::NativeDecls::parse(&source) {
                    Ok(decls) => declared.extend(decls.host_names()),
                    Err(e) => mismatch.problems.push(format!("{module}: {e}")),
                }
            }
        }
        // A host may register a native under a builtin's name (its own
        // `log`), replacing it: declared and registered, so not missing —
        // and, being a builtin's name (`core` or a domain builtin package),
        // not something a host's package has to declare. Nor is a native a
        // bundled interface package declares (`query`): the library crate
        // that implements it is registered along with the host's own
        // (petal-ui registers `query`), so a host that answers for `ui` need
        // not name it. Naming it still checks that its natives are there.
        let core = crate::native_decl::builtin_host_names();
        let interfaces = crate::native_decl::bundled_interface_host_names();
        let all: std::collections::HashSet<String> = self.native_fn_names().into_iter().collect();
        mismatch.unregistered = declared.difference(&all).cloned().collect();
        mismatch.undeclared = all
            .iter()
            .filter(|name| {
                !core.contains(*name) && !interfaces.contains(*name) && !declared.contains(*name)
            })
            .cloned()
            .collect();
        mismatch.unregistered.cold_sort();
        mismatch.undeclared.cold_sort();
        if mismatch.is_empty() {
            Ok(())
        } else {
            Err(mismatch)
        }
    }

    /// [`register_package`](Self::register_package) from the JSON a string-only
    /// boundary (a wasm host's JavaScript) passes: an object of package-relative
    /// module name to source text, the form `petal package bundle` emits.
    pub fn register_package_json(&mut self, name: &str, modules_json: &str) -> Result<(), String> {
        let modules: std::collections::BTreeMap<String, String> =
            serde_json::from_str(modules_json).map_err(|e| {
                format!("register_package: expected a JSON object of module name to source: {e}")
            })?;
        self.register_package(name, modules.iter())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// [`verify_interface`](Self::verify_interface) over a comma-separated list
    /// of package names, with the mismatch as text.
    pub fn verify_interface_list(&self, packages: &str) -> Result<(), String> {
        let list: Vec<&str> = packages
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        self.verify_interface(&list).map_err(|m| m.to_string())
    }

    /// [`provided_interfaces`](Self::provided_interfaces) as a JSON object of
    /// name to version.
    pub fn provided_interfaces_json(&self) -> String {
        let map: std::collections::BTreeMap<String, String> =
            self.provided_interfaces().into_iter().collect();
        serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_string())
    }

    /// Every registered package — what a host prints, or tells a script, when
    /// asked which libraries are available.
    pub fn packages(&self) -> Vec<crate::package::PackageInfo> {
        self.modules
            .packages()
            .into_iter()
            .map(|p| p.info.clone())
            .collect()
    }

    /// The project the file at `file` belongs to — the package whose
    /// `petal.toml` is nearest at or above it — or `None` when there is no
    /// manifest above the file. `Err` when that manifest does not load.
    pub fn project_of(
        &self,
        file: &std::path::Path,
    ) -> Result<Option<crate::package::PackageInfo>, String> {
        use crate::module::ModuleResolver;
        self.modules.begin_load(Some(file));
        Ok(self.modules.package_of_file(file)?.map(|p| p.info.clone()))
    }

    /// [`project_of`](Self::project_of), with the package's sources: the
    /// package the file at `file` belongs to.
    pub fn package_of_file(
        &self,
        file: &std::path::Path,
    ) -> Result<Option<crate::package::Package>, String> {
        use crate::module::ModuleResolver;
        self.modules.begin_load(Some(file));
        Ok(self.modules.package_of_file(file)?.map(|p| (*p).clone()))
    }

    /// The package called `name`, found the way an import in the file at
    /// `from` would find it (see [`crate::module::ModuleRegistry::find_package`]).
    pub fn find_package(
        &self,
        name: &str,
        from: Option<&std::path::Path>,
    ) -> Option<crate::package::Package> {
        use crate::module::ModuleResolver;
        self.modules.begin_load(from);
        self.modules.find_package(name, from)
    }

    /// The source of the module registered in memory as `name`
    /// ([`register_module`](Self::register_module)); the core prelude is
    /// `std`.
    pub fn memory_module(&self, name: &str) -> Option<&str> {
        self.modules.memory_module(name)
    }

    /// The `[dependencies]` of the project the file at `file` belongs to, as
    /// they resolve: `(import name, the package or why it does not load)`.
    pub fn project_dependencies(
        &self,
        file: &std::path::Path,
    ) -> Vec<(String, Result<crate::package::PackageInfo, String>)> {
        use crate::module::ModuleResolver;
        self.modules.begin_load(Some(file));
        self.modules
            .project_dependencies(file)
            .into_iter()
            .map(|(name, pkg)| (name, pkg.map(|p| p.info.clone())))
            .collect()
    }

    /// Let a load run `petal package install` for its project when it imports a git
    /// dependency that is not installed (fetching with `git`). It takes effect
    /// only where a package manager is registered
    /// ([`crate::package_manager`]), which the `petal` CLI does. Off by
    /// default — a host decides when the network is touched. The CLI turns it
    /// on for the commands that compile.
    pub fn set_install_on_demand(&mut self, on: bool) {
        self.modules.install_on_demand = on;
    }

    /// The packages compiled into the binary, in bundling order.
    pub fn bundled_packages() -> Vec<crate::package::PackageInfo> {
        crate::module::bundled_package_infos()
    }

    /// Manifests that failed to load during the best-effort package discovery
    /// of [`add_module_path`](Self::add_module_path).
    pub fn package_errors(&self) -> &[crate::error::LoadError] {
        &self.package_errors
    }

    /// Manifests on `PETAL_PATH` that looked like packages and would not load.
    /// Non-fatal by design (see [`Env::new`]) — `petal package list` prints them
    /// so a library that silently failed to register is still accounted for.
    pub fn ambient_package_errors(&self) -> &[crate::error::LoadError] {
        &self.ambient_package_errors
    }

    /// Compile as if the file at `path` held `source`: every import that
    /// resolves to that file loads this text instead of the one on disk. For
    /// tools that must prove an edit before writing it (`petal refactor`).
    pub fn override_file_source(&mut self, path: &std::path::Path, source: &str) {
        self.modules.override_file(path, source);
    }

    /// Read and write project files through `fs` from now on: module
    /// loading, manifests, change detection
    /// ([`watch_program_sources`](Self::watch_program_sources)) and what a
    /// running program reads. A new `Env` starts with the
    /// [process default](crate::source_fs::process_default), the plain disk
    /// unless a host installed something else. Overrides made with
    /// [`override_file_source`](Self::override_file_source) stay, stacked on
    /// the new layer. See [`crate::source_fs`].
    pub fn set_source_fs(&mut self, fs: std::sync::Arc<dyn crate::source_fs::SourceFs>) {
        self.modules.set_source_fs(fs);
    }

    /// The layer this `Env` reads project files through: its
    /// [`set_source_fs`](Self::set_source_fs) layer with the
    /// [overrides](Self::override_file_source) on top.
    pub fn source_fs(&self) -> std::sync::Arc<dyn crate::source_fs::SourceFs> {
        self.modules.source_fs()
    }

    /// The layer [`set_source_fs`](Self::set_source_fs) installed, without
    /// the [overrides](Self::override_file_source): where a tool that
    /// writes for real (not a preview) writes.
    pub fn base_source_fs(&self) -> std::sync::Arc<dyn crate::source_fs::SourceFs> {
        self.modules.base_source_fs()
    }

    /// Make this `Env`'s layer the thread's
    /// [`current`](crate::source_fs::current) one until the guard drops, so
    /// code with no `Env` in reach (package manifests, a tool's file walk)
    /// reads the same files.
    pub fn enter_source_fs(&self) -> crate::source_fs::ScopeGuard {
        crate::source_fs::enter(self.source_fs())
    }

    /// The file `import name` written in the file at `importer` resolves to,
    /// or `None` when it resolves to nothing or to a module held in memory.
    pub fn resolve_module_file(
        &self,
        name: &str,
        importer: &std::path::Path,
    ) -> Option<std::path::PathBuf> {
        use crate::module::{Importer, ModuleOrigin, ModuleResolver};
        let origin = ModuleOrigin::File(importer.to_path_buf());
        let importer_name = self.modules.module_name_of_file(importer);
        self.modules.begin_load(Some(importer));
        let importer = Importer {
            name: importer_name.as_deref(),
            origin: Some(&origin),
        };
        match self.modules.resolve(name, &importer).ok()?.origin {
            ModuleOrigin::File(path) => Some(path),
            ModuleOrigin::Memory => None,
        }
    }

    /// Let a program loaded with no file path (`load_program(source)`)
    /// resolve `import ./x` against `dir`, after the in-memory modules. The
    /// CLI points this at the working directory for `-e` code and stdin; a
    /// host that never calls it keeps such programs to in-memory modules.
    pub fn set_inline_import_dir(&mut self, dir: Option<std::path::PathBuf>) {
        self.modules.inline_import_dir = dir;
    }

    /// What `import path`, written in the file at `importer`, resolves to:
    /// the module's canonical name. `Err` is why it resolves to nothing.
    pub fn resolve_import(
        &self,
        path: &str,
        importer: &std::path::Path,
    ) -> Result<String, String> {
        use crate::module::{Importer, ModuleOrigin, ModuleResolver};
        let origin = ModuleOrigin::File(importer.to_path_buf());
        self.modules.begin_load(Some(importer));
        let importer_name = self.modules.module_name_of_file(importer);
        let found = self.modules.resolve(
            path,
            &Importer {
                name: importer_name.as_deref(),
                origin: Some(&origin),
            },
        )?;
        Ok(found.name.unwrap_or_else(|| path.to_string()))
    }

    /// The names the module at the package path `path` exports — what a
    /// plain `import path` binds bare.
    pub fn exports_of(&self, path: &str) -> Result<Vec<String>, crate::error::LoadError> {
        self.exports_and_modules_of(path).map(|(exports, _)| exports)
    }

    /// [`exports_of`](Self::exports_of), plus the canonical name of every
    /// module `import path` loads (the module itself and everything it
    /// imports, transitively).
    pub fn exports_and_modules_of(
        &self,
        path: &str,
    ) -> Result<(Vec<String>, Vec<String>), crate::error::LoadError> {
        self.exports_and_modules_of_at(path, None)
    }

    /// [`exports_and_modules_of`](Self::exports_and_modules_of) as the file
    /// at `importer` would see it: a `[dependencies]` entry of that file's
    /// project resolves.
    pub fn exports_and_modules_of_at(
        &self,
        path: &str,
        importer: Option<&std::path::Path>,
    ) -> Result<(Vec<String>, Vec<String>), crate::error::LoadError> {
        let modules = crate::module::load_modules(
            &format!("{}\n", crate::ast::plain_import_source(path)),
            importer,
            &self.modules,
            &[],
        )?;
        let program = Compiler::new().compile_modules(&modules, ProgramId(0), &self.native_fns)?;
        let exports = program
            .imports
            .entry
            .first()
            .and_then(|import| program.imports.exports.get(&import.module))
            .cloned()
            .unwrap_or_default();
        let loaded = modules.iter().filter_map(|m| m.name.clone()).collect();
        Ok((exports, loaded))
    }

    /// The resolver this Env loads modules through: for a tool that reads an
    /// imported module's declarations without loading a program (the doc
    /// rules of `petal lint`, `crate::lint::docs`).
    pub(crate) fn module_registry(&self) -> &crate::module::ModuleRegistry {
        &self.modules
    }

    /// The files on disk that the program in `source` (at `origin`) imports,
    /// directly or through other modules, the entry file left out. Empty when
    /// the imports do not resolve: the program's own check reports that.
    /// `petal lint` uses it to tell a walked file that only other files
    /// import (a module) from one that is a program of its own.
    pub fn imported_files(
        &self,
        source: &str,
        origin: Option<&std::path::Path>,
    ) -> Vec<std::path::PathBuf> {
        let Ok(modules) = crate::module::load_modules(source, origin, &self.modules, &[]) else {
            return Vec::new();
        };
        let entry = origin.map(crate::module::canonical_path);
        modules
            .iter()
            .filter_map(|m| m.origin.as_deref())
            .map(crate::module::canonical_path)
            .filter(|p| Some(p) != entry.as_ref())
            .collect()
    }

    /// The bundled libraries ([`crate::bundled::LIBRARIES`]: `bloom`,
    /// `text_layout`, `glsl`) whose embedded copy the program in `source` (at
    /// `origin`) loads, directly or through other modules, in bundling order.
    /// A library the import resolves elsewhere — a host registration, a
    /// `[dependencies]` entry, `vendor/`, the search path — is not one.
    /// `petal package bundle` uses it to carry these to a host built without them.
    /// `Err` when the imports do not resolve.
    pub fn bundled_libraries_loaded(
        &self,
        source: &str,
        origin: Option<&std::path::Path>,
    ) -> Result<Vec<&'static str>, crate::error::LoadError> {
        let modules = crate::module::load_modules(source, origin, &self.modules, &[])?;
        let loaded: std::collections::HashSet<&str> = modules
            .iter()
            .filter_map(|m| m.origin.as_deref()?.to_str())
            .filter_map(|path| path.strip_prefix("<bundled:")?.split_once('>'))
            .map(|(name, _)| name)
            .collect();
        Ok(crate::bundled::LIBRARIES
            .iter()
            .copied()
            .filter(|name| loaded.contains(name))
            .collect())
    }

    /// Every package path a script could write after `import` to reach a
    /// module that is not already in scope: each registered, search-path and
    /// bundled package by its own name when it has a module of that name,
    /// else each of its modules (`pkg/module`). The always-in-scope `core`
    /// package and `std` are left out.
    pub fn importable_paths(&self) -> Vec<String> {
        self.modules.importable_paths()
    }

    /// [`importable_paths`](Self::importable_paths) for the file at `file`:
    /// the `[dependencies]` of its project (the nearest `petal.toml` above
    /// it) that resolve are importable too, under their manifest keys.
    pub fn importable_paths_at(&self, file: &std::path::Path) -> Vec<String> {
        let mut paths = self.importable_paths();
        for (name, package) in self.project_dependencies(file) {
            let Ok(package) = package else { continue };
            // The manifest's package of this name replaces any other.
            paths.retain(|p| p.split('/').next() != Some(name.as_str()));
            if package.modules.contains(&package.name) {
                paths.push(name);
            } else {
                paths.extend(package.modules.iter().map(|m| format!("{name}/{m}")));
            }
        }
        paths.cold_sort();
        paths.dedup();
        paths
    }
}
