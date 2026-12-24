//! Binding a module's imports into scope (implicit, plain and selective
//! imports, merged overload sets, ambiguous names), checking how the file uses
//! them, and capturing its exports.

use crate::cold_sort::ColdSort;
use std::collections::{HashMap, HashSet};

use smallvec::SmallVec;

use crate::ast::*;
use crate::error::{LoadError, Phase};
use crate::module::LoadedModule;
use crate::program::*;
use crate::source_map::SourceSpan;

use super::{Compiler, moved_widgets};

/// A function name several plain imports offer with disjoint parameter
/// counts, merged into one overload set (see `Compiler::merged_imports`).
pub(super) struct MergedImport {
    name: String,
    /// Each offering module, the qualifier this file reaches it through, and
    /// the function set it offered, in import order.
    offers: Vec<MergedOffer>,
}

struct MergedOffer {
    module: String,
    qualifier: String,
    set: TermId,
}

/// A bare name two plain imports both offer, with nothing to choose between
/// them.
pub(super) struct AmbiguousImport {
    name: String,
    /// `(module, the qualifier it is reachable through)`, in import order.
    offers: Vec<(String, String)>,
    /// The first offering module's path as the importing file wrote it.
    pin: String,
    /// The module whose imports met here (`None` for the entry file). A
    /// facade re-exports the marker, so the use that reports it can be in
    /// another file, where `offers`' qualifiers and `pin` mean nothing.
    module: Option<String>,
}

/// A plain import that took a core/std name (see `Compiler::prelude_shadows`).
pub(super) struct PreludeShadow {
    /// The term the name is bound to through the import.
    bound: TermId,
    /// The exporting module, its qualifier in this file, and its path as
    /// this file wrote it.
    module: String,
    qualifier: String,
    written: String,
}

impl AmbiguousImport {
    /// The error for a use of the name in the module `using` (`None` for
    /// the entry file).
    pub(super) fn message_in(&self, using: Option<&str>) -> String {
        if using == self.module.as_deref() {
            return self.message();
        }
        // Reached through a facade: name it, and spell an import of one of
        // the original modules the way the using file would write it.
        let modules: Vec<String> = self.offers.iter().map(|(m, _)| m.clone()).collect();
        let facade = self.module.as_deref().unwrap_or("the entry file");
        let first = &modules[0];
        format!(
            "`{name}` is ambiguous: '{facade}' re-exports it from both {modules} — import it \
             from one of them directly, as `import {spelled}: {name}`",
            name = self.name,
            modules = join_quoted(&modules),
            spelled = import_spelling(using, first),
        )
    }

    fn message(&self) -> String {
        let modules: Vec<String> = self.offers.iter().map(|(m, _)| m.clone()).collect();
        let qualified: Vec<String> = self
            .offers
            .iter()
            .map(|(_, q)| format!("`{q}.{}`", self.name))
            .collect();
        format!(
            "`{name}` is ambiguous: {modules} export it — write {qualified}, or pin one with \
             `import {first}: {name}`",
            name = self.name,
            modules = join_quoted(&modules),
            qualified = qualified.join(" or "),
            first = self.pin,
        )
    }
}

/// How the module `using` (`None` for the entry file) would write an import
/// of the module named `target`. A package module is imported by its name
/// from anywhere. A loose module's name is its path from the entry file's
/// directory (`./kit/button`), so from another loose file the path is
/// rebased onto that file's directory.
fn import_spelling(using: Option<&str>, target: &str) -> String {
    let loose = |n: &str| n.starts_with("./") || n.starts_with("../");
    let Some(using) = using.filter(|u| loose(u) && loose(target)) else {
        return target.to_string();
    };
    let segments = |n: &str| -> Vec<String> {
        n.split('/')
            .filter(|s| *s != ".")
            .map(str::to_string)
            .collect()
    };
    let mut from = segments(using);
    from.pop(); // the using file's own name: its directory is what counts
    let to = segments(target);
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    if from[common..].iter().any(|s| s == "..") {
        // Climbing out of a directory reached by `..` needs its name.
        return target.to_string();
    }
    let ups = from.len() - common;
    let rest = to[common..].join("/");
    if ups == 0 {
        format!("./{rest}")
    } else {
        format!("{}{rest}", "../".repeat(ups))
    }
}

/// Whether an import path as written names a file beside the importer rather
/// than a package's module: a file its author can add `pub` to.
fn is_file_path(written: &str) -> bool {
    written.starts_with("./") || written.starts_with("../")
}

/// `'a' and 'b'` / `'a', 'b' and 'c'`.
fn join_quoted(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => quoted.join(""),
    }
}

impl Compiler {
    /// Materialize a module's resolved imports into the current scope, lowest
    /// precedence first so each tier lands on top of the one below it:
    ///
    /// 1. implicit imports (the core prelude, then a host's),
    /// 2. plain imports — `import m` / `import m as x` — which bind every
    ///    export bare, plus the qualifier,
    /// 3. selective imports — `import m: a, b` — which bind exactly those
    ///    names and no qualifier.
    ///
    /// The file's own declarations are compiled afterwards and shadow all of
    /// them. Two plain imports that offer one name are not an error here: the
    /// name is bound to a marker and the error is raised where (and only if)
    /// the file uses it bare — see [`Self::check_import_use`].
    pub(super) fn bind_imports(
        &mut self,
        module: &LoadedModule,
        stmts: &[Stmt],
    ) -> Result<(), LoadError> {
        let declared = Self::declared_top_level_names(stmts);
        let missing = |m: &str| {
            // load_modules compiles dependencies first; a miss is a bug.
            LoadError::message(
                Phase::Compile,
                format!("internal error: module '{m}' was not compiled before its importer"),
            )
        };

        // What this module (transitively) imports, for the rule that an
        // importer's export shadows the export of what it imports.
        if let Some(name) = &module.name {
            let mut reach: HashSet<String> = HashSet::new();
            for import in &module.imports {
                let m = &import.decl.module;
                reach.insert(m.clone());
                if let Some(deeper) = self.import_closure.get(m) {
                    reach.extend(deeper.iter().cloned());
                }
            }
            self.import_closure.insert(name.clone(), reach);
        }
        for import in module.imports.iter().filter(|i| !i.implicit) {
            let m = &import.decl.module;
            if !self.file_imports.iter().any(|(known, _)| known == m) {
                self.file_imports.push((m.clone(), import.written.clone()));
            }
        }

        // ── 1. implicit imports ──────────────────────────────────────────
        for import in module.imports.iter().filter(|i| i.implicit) {
            let m = &import.decl.module;
            let exports = self.module_exports.get(m).cloned().ok_or_else(|| missing(m))?;
            for name in &exports {
                let tid = self
                    .scope_lookup(&format!("{m}::{name}"))
                    .expect("export is bound under its qualified name");
                self.bind_imported_name(m, name, tid);
            }
            // A host prelude registered under a nested path is reached as
            // `menu.open()`, not by a path no expression can spell.
            self.module_aliases
                .insert(crate::ast::module_local_name(m).to_string(), m.clone());
        }

        // ── 2. plain imports ─────────────────────────────────────────────
        // Qualifiers first, then every offered name with who offers it.
        let mut offered: Vec<(String, Vec<(String, TermId)>)> = Vec::new();
        let mut offered_at: HashMap<String, usize> = HashMap::new();
        let mut qualifier_of: HashMap<String, String> = HashMap::new();
        // How this file spelled each module's path, for messages that suggest
        // an import line.
        let mut written_of: HashMap<String, String> = HashMap::new();
        for import in module.imports.iter().filter(|i| !i.implicit) {
            if import.decl.names.is_some() {
                continue;
            }
            let m = &import.decl.module;
            let exports = self.module_exports.get(m).cloned().ok_or_else(|| missing(m))?;
            let alias = import
                .decl
                .alias
                .clone()
                .unwrap_or_else(|| crate::ast::module_local_name(m).to_string());
            if let Some(existing) = self.module_aliases.get(&alias)
                && existing != m
                && self.explicit_aliases.contains(&alias)
            {
                return Err(LoadError::message(
                    Phase::Compile,
                    format!(
                        "{}: '{}' is already an alias for module '{}' and cannot also \
                         alias '{}'",
                        module.display_name, alias, existing, m
                    ),
                ));
            }
            self.module_aliases.insert(alias.clone(), m.clone());
            self.explicit_aliases.insert(alias.clone());
            self.alias_written
                .insert(alias.clone(), import.written.clone());
            self.plain_imports.push((m.clone(), alias.clone()));
            qualifier_of.entry(m.clone()).or_insert(alias);
            written_of
                .entry(m.clone())
                .or_insert_with(|| import.written.clone());

            for name in &exports {
                let tid = self
                    .scope_lookup(&format!("{m}::{name}"))
                    .expect("export is bound under its qualified name");
                let at = *offered_at.entry(name.clone()).or_insert_with(|| {
                    offered.push((name.clone(), Vec::new()));
                    offered.len() - 1
                });
                let from = &mut offered[at].1;
                // The same declaration reached by two routes (a re-export,
                // or the module imported twice) is one offer.
                if !from.iter().any(|(om, otid)| om == m || *otid == tid) {
                    from.push((m.clone(), tid));
                }
                if import.decl.exported && !declared.contains(name) {
                    self.reexported_names.insert(name.clone());
                }
            }
        }
        for (name, mut from) in offered {
            // An importer's export shadows the export of a module it imports:
            // `bloom` is built on `ui` and redeclares `button` on purpose.
            if from.len() > 1 {
                let modules: Vec<String> = from.iter().map(|(m, _)| m.clone()).collect();
                from.retain(|(m, _)| {
                    !modules.iter().any(|other| {
                        other != m
                            && self
                                .import_closure
                                .get(other)
                                .is_some_and(|reach| reach.contains(m))
                    })
                });
            }
            let prelude = self.prelude_binding(&name);
            let (owner, tid) = match from.as_slice() {
                [(m, tid)] => (m.clone(), *tid),
                _ => {
                    let modules: Vec<String> = from.iter().map(|(m, _)| m.clone()).collect();
                    match self.merge_disjoint_sets(&name, &from) {
                        Some(set) => {
                            let offers = from
                                .iter()
                                .map(|(m, otid)| MergedOffer {
                                    module: m.clone(),
                                    qualifier: qualifier_of.get(m).cloned().unwrap_or_else(
                                        || crate::ast::module_local_name(m).to_string(),
                                    ),
                                    set: *otid,
                                })
                                .collect();
                            self.merged_imports.insert(
                                set,
                                MergedImport {
                                    name: name.clone(),
                                    offers,
                                },
                            );
                            self.scope_bind(name.clone(), set);
                            continue;
                        }
                        None => {
                            // Ambiguous. Nothing is wrong until the file
                            // uses the name bare.
                            let marker = self.emit_phantom_term(name.clone());
                            let pin = written_of
                                .get(&modules[0])
                                .cloned()
                                .unwrap_or_else(|| modules[0].clone());
                            let offers = modules
                                .into_iter()
                                .map(|m| {
                                    let q = qualifier_of.get(&m).cloned().unwrap_or_else(|| {
                                        crate::ast::module_local_name(&m).to_string()
                                    });
                                    (m, q)
                                })
                                .collect();
                            self.ambiguous_imports.insert(
                                marker,
                                AmbiguousImport {
                                    name: name.clone(),
                                    offers,
                                    pin,
                                    module: self.current_module.clone(),
                                },
                            );
                            self.scope_bind(name.clone(), marker);
                            continue;
                        }
                    }
                }
            };
            self.bind_imported_name(&owner, &name, tid);
            if let Some(bound) = self.scope_lookup(&name) {
                // A plain import that takes a core/std name away is worth a
                // word where the file uses it — unless it is the same thing,
                // or a first-party package doing it on purpose.
                if let Some(prelude) = prelude
                    && prelude != tid
                    && !self.first_party_modules.contains(&owner)
                {
                    let q = qualifier_of
                        .get(&owner)
                        .cloned()
                        .unwrap_or_else(|| crate::ast::module_local_name(&owner).to_string());
                    let written = written_of.get(&owner).cloned().unwrap_or(owner.clone());
                    self.prelude_shadows.insert(
                        name.clone(),
                        PreludeShadow {
                            bound,
                            module: owner,
                            qualifier: q,
                            written,
                        },
                    );
                }
            }
        }

        // ── 3. selective imports ─────────────────────────────────────────
        // Selectively-imported name → module it came from, for collision
        // provenance within this one file.
        let mut selective: HashMap<String, String> = HashMap::new();
        for import in module.imports.iter().filter(|i| !i.implicit) {
            let Some(names) = &import.decl.names else {
                continue;
            };
            let m = &import.decl.module;
            let exports = self.module_exports.get(m).cloned().ok_or_else(|| missing(m))?;
            for name in names {
                if !exports.contains(name) {
                    let listed = if exports.is_empty() {
                        "none".to_string()
                    } else {
                        exports.join(", ")
                    };
                    let why = match self.module_privates.get(m).and_then(|p| p.get(name)) {
                        Some(keyword) if is_file_path(&import.written) => format!(
                            ": it is declared there without `pub` (write `pub {keyword} {name}`); \
                             exports: {listed}"
                        ),
                        Some(_) => format!(": it is private to {m}; exports: {listed}"),
                        None => format!(" (exports: {listed})"),
                    };
                    return Err(LoadError::message(
                        Phase::Compile,
                        format!("{}: module '{m}' has no export '{name}'{why}", module.display_name),
                    ));
                }
                if let Some(other) = selective.get(name) {
                    if other == m {
                        continue;
                    }
                    return Err(LoadError::message(
                        Phase::Compile,
                        format!(
                            "{}: '{}' is imported from both '{}' and '{}'",
                            module.display_name, name, other, m
                        ),
                    ));
                }
                if declared.contains(name) {
                    return Err(LoadError::message(
                        Phase::Compile,
                        format!(
                            "{}: '{}' is imported from '{}' but is also declared in this \
                             file",
                            module.display_name, name, m
                        ),
                    ));
                }
                let tid = self
                    .scope_lookup(&format!("{m}::{name}"))
                    .expect("export is bound under its qualified name");
                // A selective import pins the name: it replaces an ambiguity
                // marker outright, and otherwise lands like any binding.
                if self
                    .scope_lookup(name)
                    .is_some_and(|t| self.ambiguous_imports.contains_key(&t))
                {
                    self.scope_unbind(name);
                }
                self.bind_imported_name(m, name, tid);
                self.prelude_shadows.remove(name);
                selective.insert(name.clone(), m.clone());
                if import.decl.exported {
                    self.reexported_names.insert(name.clone());
                }
            }
        }

        // What each qualifier's own name means now, before the file declares
        // anything: `q.member` is the module's member for as long as the
        // file has not rebound `q` (see `try_module_member`).
        let floors: Vec<(String, Option<TermId>)> = self
            .explicit_aliases
            .iter()
            .map(|alias| (alias.clone(), self.scope_lookup(alias)))
            .collect();
        self.alias_floor.extend(floors);
        Ok(())
    }

    /// What to say about the unknown name `name` when exactly one module this
    /// file imports declares it, without `pub`.
    pub(super) fn private_import_hint(&self, name: &str) -> Option<String> {
        let mut declaring = self
            .file_imports
            .iter()
            .filter_map(|(m, written)| Some((written, self.module_privates.get(m)?.get(name)?)));
        let (written, keyword) = declaring.next()?;
        if declaring.next().is_some() {
            return None;
        }
        Some(if is_file_path(written) {
            format!("{written} declares it without `pub`; write `pub {keyword} {name}` there")
        } else {
            format!("it is private to {written}")
        })
    }

    /// What `name` means with no import at all, when that is a core builtin
    /// or a `std` export: the binding a plain import of the same name hides.
    fn prelude_binding(&self, name: &str) -> Option<TermId> {
        if crate::native_decl::core_decls().get(name).is_some() {
            return self.builtin_phantoms.get(name).copied();
        }
        self.scopes
            .first()
            .and_then(|global| global.get(&format!("{}::{name}", crate::env::STD_MODULE)))
            .copied()
    }

    /// One overload set over every offer, when all of them are function sets
    /// and no argument count reaches two of them. `None` otherwise. A variant
    /// with defaults takes every count from its required parameters up, so
    /// `f(a, b = 1)` and another module's `f(a)` share the count 1.
    fn merge_disjoint_sets(&mut self, name: &str, from: &[(String, TermId)]) -> Option<TermId> {
        let mut by_arity: std::collections::BTreeMap<usize, TermId> = Default::default();
        let mut taken: HashSet<usize> = HashSet::new();
        for (_, tid) in from {
            let (_, variants) = self.overload_view(*tid)?;
            for (arity, variant) in variants {
                let optional = self.optional_params(variant);
                for count in arity.saturating_sub(optional)..=arity {
                    if !taken.insert(count) {
                        return None;
                    }
                }
                by_arity.insert(arity, variant);
            }
        }
        let members: Vec<TermId> = by_arity.values().copied().collect();
        let inputs: SmallVec<[TermId; 4]> = members.iter().copied().collect();
        let display = self.qualified_name(name);
        let set = self.emit_term(TermOp::MakeOverloadSet, inputs, Some(display));
        self.record_fn_set(set, members);
        Some(set)
    }

    /// Remove `name` from the innermost scope.
    fn scope_unbind(&mut self, name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.remove(name);
        }
        if let Some(vars) = self.var_scopes.last_mut() {
            vars.remove(name);
        }
        if let Some(cells) = self.fn_cell_scopes.last_mut() {
            cells.remove(name);
        }
    }

    /// The checks a *bare* use of `name` owes its imports, at `span`:
    ///
    /// - an error when two plain imports both offer the name and nothing
    ///   higher (a declaration, a selective import) decides between them;
    /// - a warning, once per name per file, when a plain import took the name
    ///   from a core builtin or a `std` function.
    pub(super) fn check_import_use(&mut self, name: &str, span: SourceSpan) {
        let Some(tid) = self.scope_lookup(name) else {
            return;
        };
        if let Some(ambiguous) = self.ambiguous_imports.get(&tid) {
            let message = ambiguous.message_in(self.current_module.as_deref());
            self.error_at(span, message);
            return;
        }
        if let Some(shadow) = self.prelude_shadows.get(name)
            && shadow.bound == tid
        {
            let message = format!(
                "`{name}` here is the one module '{}' exports, which hides the builtin \
                 `{name}` — write `{}.{name}` to say so, or `import {}: {name}` to take it on \
                 purpose",
                shadow.module, shadow.qualifier, shadow.written
            );
            self.prelude_shadows.remove(name);
            self.warn_at(span, message);
        }
    }

    /// The warning a *call* through a bare name owes its imports: the name is
    /// an overload set stitched together from unrelated plain imports, so
    /// which module answers depends on how many arguments were written.
    /// Warn about a call that reaches a deprecated `ui` widget
    /// ([`moved_widgets`]): once per name per file, unless an ignore comment
    /// covers the call's line.
    pub(super) fn note_moved_widget(&mut self, tid: TermId, name: &str, span: SourceSpan) {
        let Some(ignores) = &self.moved_widget_ignores else {
            return;
        };
        let line = (span.start.line as usize).saturating_sub(1);
        if ignores.suppresses(moved_widgets::RULE, line) {
            return;
        }
        let Some((Some(module), _)) = self.overload_view(tid) else {
            return;
        };
        if module != moved_widgets::MODULE || !self.moved_widget_warned.insert(name.to_string()) {
            return;
        }
        self.warnings
            .push(crate::diagnostic::Diagnostic::new(span, moved_widgets::message(name)));
    }

    pub(super) fn check_import_call(
        &mut self,
        name: &str,
        argc: usize,
        positional: bool,
        span: SourceSpan,
    ) {
        let Some(tid) = self.scope_lookup(name) else {
            return;
        };
        self.note_moved_widget(tid, name, span);
        let Some(merged) = self.merged_imports.get(&tid) else {
            // The function set an import bound, held to the counts *it*
            // takes. The checker's own pass knows functions by bare name
            // across the whole program, so it cannot tell which module's
            // `score` this file's imports resolved to; this is where that is
            // known. A call that names its arguments is left to the run.
            if positional
                && let Some(ranges) = self.imported_arities(tid)
                && !ranges.iter().any(|&(lo, hi)| lo <= argc && argc <= hi)
                && !self.arity_reported_at(span)
            {
                let expected = crate::backend::calls::arity_ranges(ranges);
                self.warnings.push(crate::diagnostic::Diagnostic::error(
                    span,
                    format!(
                        "`{name}` expects {} argument{}, got {argc}",
                        expected.join(" or "),
                        if expected == ["1"] { "" } else { "s" },
                    ),
                ));
            }
            return;
        };
        // The module whose set takes this many arguments is the one the call
        // reaches, so that is the qualifier to suggest. When none does, the
        // call is an arity error, which the checker reports by itself; a
        // warning about which module it picks would only contradict it.
        let fits = |offer: &MergedOffer| {
            self.imported_arities(offer.set)
                .is_some_and(|ranges| ranges.iter().any(|&(lo, hi)| lo <= argc && argc <= hi))
        };
        let picked = if positional {
            merged.offers.iter().find(|o| fits(o))
        } else {
            None
        };
        let modules: Vec<String> = merged.offers.iter().map(|o| o.module.clone()).collect();
        let name = merged.name.clone();
        let message = match picked {
            Some(offer) => format!(
                "`{name}` is exported by {} with different parameter counts; this call takes \
                 {argc} argument{}, so it calls the one from '{}' — qualify it (`{}.{name}`) to \
                 say so",
                join_quoted(&modules),
                if argc == 1 { "" } else { "s" },
                offer.module,
                offer.qualifier,
            ),
            // A call that names its arguments is matched when it runs.
            None if !positional => format!(
                "`{name}` is exported by {} with different parameter counts — qualify the call \
                 ({}) to say which",
                join_quoted(&modules),
                merged
                    .offers
                    .iter()
                    .map(|o| format!("`{}.{name}`", o.qualifier))
                    .collect::<Vec<_>>()
                    .join(" or "),
            ),
            None => return,
        };
        self.warn_at(span, message);
    }

    /// Whether the checker already reported an error for the call at `span`.
    fn arity_reported_at(&self, span: SourceSpan) -> bool {
        self.warnings.iter().any(|d| {
            d.severity == crate::diagnostic::Severity::Error
                && d.span.file == span.file
                && d.span.start.offset == span.start.offset
        })
    }

    /// Bind an import under its bare name, carrying the binding kind over from
    /// the qualified name. An exported `var` has to stay a `var` here: the
    /// bound term holds the *cell*, so a binding that lost its kind would
    /// forward the raw cell id to every read and break the containment
    /// invariant (no expression ever evaluates to a cell — §6d).
    fn bind_imported_name(&mut self, module: &str, name: &str, tid: TermId) {
        // An import over a name some *other* module already put in this scope
        // joins the two overload sets: the higher-precedence import (this one)
        // wins every arity it defines, and the arities only the outgoing
        // binding had stay reachable. Non-functions, and two bindings from the
        // same module, shadow exactly as before.
        if let Some(existing) = self.scope_lookup(name)
            && let Some(merged) = self.merge_overload_binding(name, existing, tid)
        {
            // The merged value is an ordinary function value, not a cell — the
            // exporting module has already run and filled any cell of its own.
            self.scope_bind(name.to_string(), merged);
            return;
        }
        if self.binding_is_var(&format!("{module}::{name}")) {
            self.scope_bind_var(name.to_string(), tid);
            self.imported_vars
                .insert(name.to_string(), (module.to_string(), tid));
        } else if self.binding_is_fn_cell(&format!("{module}::{name}")) {
            // A hoisted `fn` binds its cell; the bare alias has to know that,
            // or a read would forward the cell id instead of the closure.
            self.scope_bind_fn_cell(name.to_string(), tid);
        } else {
            self.scope_bind(name.to_string(), tid);
        }
    }

    /// Record a finished module's exports: every top-level binding declared
    /// with the `pub` modifier that the module didn't itself import (imports
    /// are not re-exported). Each export is also bound in the global scope under
    /// its qualified name (`"ui::button"`), which is how alias access, later
    /// importers, and `Env::call_function` reach it. A module with no `pub`
    /// declarations exports nothing — the default is private.
    pub(super) fn capture_exports(
        &mut self,
        module: &LoadedModule,
        scope: HashMap<String, TermId>,
        vars: HashSet<String>,
        fn_cells: HashSet<String>,
    ) {
        let module_name = module.name.as_deref().expect("not the entry file");
        // A name this file merely imports is not part of its surface — unless
        // the import said `pub import`, which is exactly the point of one.
        let imported: std::collections::HashSet<&str> = module
            .imports
            .iter()
            .filter(|i| !i.decl.exported)
            .flat_map(|i| i.decl.names.iter().flatten())
            .map(String::as_str)
            .collect();

        let exported = Self::exported_top_level_names(&module.stmts);
        let reexported = &self.reexported_names;

        let mut names: Vec<String> = scope
            .keys()
            .filter(|n| {
                (exported.contains(n.as_str()) || reexported.contains(n.as_str()))
                    && !imported.contains(n.as_str())
            })
            .cloned()
            .collect();
        names.cold_sort(); // deterministic export order for messages

        let own_fns: HashSet<&str> = module
            .stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                StmtKind::FnDecl { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        for name in &names {
            let tid = scope[name];
            if own_fns.contains(name.as_str()) {
                self.fn_homes.insert(tid, module_name.to_string());
            }
            let qualified = format!("{module_name}::{name}");
            if let Some(global) = self.scopes.first_mut() {
                global.insert(qualified.clone(), tid);
            }
            // An exported `var` stays a `var` under its qualified name, so an
            // importer's read of it dereferences the cell rather than
            // forwarding the raw cell id. Only the owning module can `set` it:
            // `set m.x = 1` is rooted at the module alias, which is not a
            // binding, so there is no cross-module write syntax.
            if vars.contains(name)
                && let Some(global_vars) = self.var_scopes.first_mut()
            {
                global_vars.insert(qualified.clone());
            }
            // A hoisted `fn` exports its *cell* for the same reason: an
            // importer's read has to dereference it, not forward the cell id.
            if fn_cells.contains(name)
                && let Some(global_cells) = self.fn_cell_scopes.first_mut()
            {
                global_cells.insert(qualified);
            }
        }
        let mut privates = Self::declared_keywords(&module.stmts);
        privates.retain(|name, _| !names.contains(name));
        self.module_privates.insert(module_name.to_string(), privates);
        self.module_exports.insert(module_name.to_string(), names);
    }

    /// Top-level names a module declares (fn, enum, let, state, and a
    /// class's constructor) — the set a selective import may collide with.
    fn declared_top_level_names(stmts: &[Stmt]) -> std::collections::HashSet<String> {
        let mut names = std::collections::HashSet::new();
        for stmt in stmts {
            match &stmt.kind {
                StmtKind::FnDecl { name, .. }
                | StmtKind::NativeFn(crate::ast::NativeFnDecl { name, .. })
                | StmtKind::Let { name, .. }
                | StmtKind::State { name, .. }
                | StmtKind::Memo { name, .. }
                | StmtKind::ClassDecl { name, .. }
                | StmtKind::EnumDecl { name, .. } => {
                    names.insert(name.clone());
                }
                _ => {}
            }
        }
        names
    }

    /// The top-level names a module declares that `pub` could export, with the
    /// keyword each declaration is written with.
    fn declared_keywords(stmts: &[Stmt]) -> HashMap<String, &'static str> {
        stmts
            .iter()
            .filter_map(|stmt| {
                let (name, keyword) = match &stmt.kind {
                    // `fn Circle.area` binds no name an importer could write.
                    StmtKind::FnDecl { name, class: None, .. } => (name, "fn"),
                    StmtKind::NativeFn(crate::ast::NativeFnDecl { name, .. }) => (name, "native fn"),
                    StmtKind::Let { name, is_var: true, .. } => (name, "var"),
                    StmtKind::Let { name, is_const: true, .. } => (name, "const"),
                    StmtKind::Let { name, .. } => (name, "let"),
                    StmtKind::State { name, is_var: true, .. } => (name, "state var"),
                    StmtKind::State { name, .. } => (name, "state"),
                    StmtKind::ClassDecl { name, .. } => (name, "class"),
                    StmtKind::EnumDecl { name, .. } => (name, "enum"),
                    _ => return None,
                };
                Some((name.clone(), keyword))
            })
            .collect()
    }

    /// Top-level names a module explicitly marks `pub` (fn, enum, let,
    /// state, class) — the set that importers may see. Everything else is private.
    /// `pub` is the single privacy rule: a name is exported iff its
    /// declaration is marked `pub`, regardless of a leading underscore
    /// (`pub fn _helper` exports normally).
    fn exported_top_level_names(stmts: &[Stmt]) -> std::collections::HashSet<String> {
        let mut names = std::collections::HashSet::new();
        for stmt in stmts {
            if !stmt.exported {
                continue;
            }
            match &stmt.kind {
                StmtKind::FnDecl { name, .. }
                | StmtKind::NativeFn(crate::ast::NativeFnDecl { name, .. })
                | StmtKind::Let { name, .. }
                | StmtKind::State { name, .. }
                // A class exports *one* name covering both of its positions:
                // the constructor `Point(…)` and the type `Point`. Importers
                // get this set as their class scope too (see
                // `visible_class_names`), so an unexported class is private in
                // type position exactly as it is in call position.
                | StmtKind::ClassDecl { name, .. }
                // An enum exports its one name; its variants are members of
                // it (`mod.Color.red`).
                | StmtKind::EnumDecl { name, .. } => {
                    names.insert(name.clone());
                }
                _ => {}
            }
        }
        names
    }
}

#[cfg(test)]
mod import_spelling_tests {
    use super::import_spelling;

    #[test]
    fn an_import_is_spelled_from_the_using_file() {
        // A package module, and any module seen from the entry file, as named.
        assert_eq!(import_spelling(None, "./kit/button"), "./kit/button");
        assert_eq!(import_spelling(Some("./app/user"), "kit/button"), "kit/button");
        // A loose module, from a loose file elsewhere.
        assert_eq!(import_spelling(Some("./app/user"), "./kit/button"), "../kit/button");
        assert_eq!(import_spelling(Some("./kit/menu"), "./kit/button"), "./button");
        assert_eq!(import_spelling(Some("./user"), "./kit/button"), "./kit/button");
        assert_eq!(import_spelling(Some("./a/b/c"), "./x"), "../../x");
        assert_eq!(import_spelling(Some("./app/user"), "../shared/rng"), "../../shared/rng");
    }
}
