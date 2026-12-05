//! The prescan of a module's top-level declarations before its statements are
//! compiled: classes, native declarations, declared signatures, and which
//! `fn`s and constant `let`s are hoisted for forward references.

use std::collections::{HashMap, HashSet};

use smallvec::smallvec;

use crate::ast::*;
use crate::constant_table::ConstantValue;
use crate::error::{LoadError, Phase};
use crate::module::LoadedModule;
use crate::program::*;

use super::{Compiler, collect_fn_param_names, collect_fn_signatures, collect_type_decls};

impl Compiler {
    // -----------------------------------------------------------------------
    // Prescan for forward references
    // -----------------------------------------------------------------------

    /// Reject overload groups (same top-level name, 2+ `fn` declarations) whose
    /// members carry inconsistent `pub` markers. Export visibility is tracked
    /// per *name*, and all arities of an overloaded fn share one name binding, so
    /// marking a single arity `pub` would silently export the whole set (and
    /// leak the unmarked arities). Rather than pick a winner, require the author
    /// to be explicit: mark every overload `pub`, or none.
    pub(super) fn check_overload_export_consistency(stmts: &[Stmt]) -> Result<(), LoadError> {
        // name -> (any exported, any not exported), in first-seen order.
        let mut groups: Vec<String> = Vec::new();
        let mut seen: HashMap<String, (bool, bool)> = HashMap::new();
        for stmt in stmts {
            if let StmtKind::FnDecl { name, .. }
            | StmtKind::NativeFn(crate::ast::NativeFnDecl { name, .. }) = &stmt.kind
            {
                let entry = seen.entry(name.clone()).or_insert_with(|| {
                    groups.push(name.clone());
                    (false, false)
                });
                if stmt.exported {
                    entry.0 = true;
                } else {
                    entry.1 = true;
                }
            }
        }
        for name in groups {
            let (any_exported, any_plain) = seen[&name];
            if any_exported && any_plain {
                return Err(LoadError::message(
                    Phase::Compile,
                    format!(
                        "overloaded function '{name}' has mixed `pub` markers: \
                         mark all overloads `pub` or none"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Register this module's `class` declarations and the methods declared on
    /// them, before anything is compiled. Every diagnostic here is *fatal*
    /// (unlike the type checker's warnings): a duplicate field or a method on
    /// a type that does not exist has no reasonable code to generate.
    fn prescan_classes(&mut self, stmts: &[Stmt], module: Option<&str>) {
        let diags = collect_type_decls(&mut self.classes, stmts, module);
        let file = self.error_file.clone();
        self.errors
            .extend(diags.into_iter().map(|d| (d, file.clone())));
    }

    /// The class and enum names the file being compiled may spell — in an
    /// annotation or in call position, which are the same name — each with
    /// the identity it means (`./shapes::Circle`). A file sees the classes and
    /// enums it declares plus the ones it imports; a module-private class is
    /// invisible outside its own file, exactly as its constructor is.
    /// (Built-in classes need no import and are added by
    /// [`ClassTable::lookup`] itself.)
    ///
    /// A bare name means what the scope binds it to after the imports, so the
    /// import tiers and their ambiguity rule hold in type position too, and
    /// the file's own declaration wins over every import. An import that binds
    /// no bare name still offers its exports bare, when nothing else does: the
    /// constructor is reachable as `shapes.Circle(…)`, and a type annotation
    /// should reach the class as well. Each export is also reachable through
    /// the module's qualifier, as `shapes.Circle`.
    fn visible_class_names(
        &self,
        module: &LoadedModule,
        stmts: &[Stmt],
    ) -> HashMap<String, String> {
        let type_of = |tid: TermId| {
            self.enum_terms
                .get(&tid)
                .or_else(|| self.class_terms.get(&tid))
                .cloned()
        };
        let export_type =
            |m: &str, name: &str| self.scope_lookup(&format!("{m}::{name}")).and_then(type_of);
        let mut names: HashMap<String, String> = HashMap::new();
        // Bare names an import offers that the scope does not bind bare:
        // `None` once two imports offer different types.
        let mut unbound: HashMap<String, Option<String>> = HashMap::new();
        for import in &module.imports {
            let m = &import.decl.module;
            let Some(exports) = self.module_exports.get(m) else {
                continue;
            };
            let offered: Vec<&String> = match &import.decl.names {
                // `import m: A, B` — only the names asked for.
                Some(selected) if !import.implicit => selected.iter().collect(),
                // A plain, alias or implicit import carries the module's
                // whole exported surface.
                _ => exports.iter().collect(),
            };
            for name in offered {
                match self.scope_lookup(name) {
                    Some(tid) => {
                        if let Some(identity) = type_of(tid) {
                            names.insert(name.clone(), identity);
                        }
                    }
                    None => {
                        if let Some(identity) = export_type(m, name) {
                            unbound
                                .entry(name.clone())
                                .and_modify(|seen| {
                                    if seen.as_ref() != Some(&identity) {
                                        *seen = None;
                                    }
                                })
                                .or_insert(Some(identity));
                        }
                    }
                }
            }
        }
        for (name, identity) in unbound {
            if let Some(identity) = identity {
                names.entry(name).or_insert(identity);
            }
        }
        for (alias, m) in &self.module_aliases {
            for name in self.module_exports.get(m).into_iter().flatten() {
                if let Some(identity) = export_type(m, name) {
                    names.insert(format!("{alias}.{name}"), identity);
                }
            }
        }
        for stmt in stmts {
            if let StmtKind::ClassDecl { name, .. } | StmtKind::EnumDecl { name, .. } = &stmt.kind {
                names.insert(name.clone(), self.classes.qualify(name));
            }
        }
        names
    }

    /// The module qualifiers this file may write in a type annotation
    /// (`c: sh.Circle`), each with the module as the file spelled it, for the
    /// "module './shapes' has no export" warning. The same namespaces as
    /// [`Self::visible_namespaces`].
    fn type_qualifiers(&self) -> HashMap<String, crate::classes::Qualifier> {
        self.module_aliases
            .iter()
            .filter_map(|(alias, m)| {
                let exports = self.module_exports.get(m)?;
                let module = self.alias_written.get(alias).unwrap_or(m).clone();
                Some((
                    alias.clone(),
                    crate::classes::Qualifier {
                        module,
                        exports: exports.iter().cloned().collect(),
                    },
                ))
            })
            .collect()
    }

    /// Each module namespace this file can spell, with the names that module
    /// exports. `bind_imports` has already filled `module_aliases` by the time
    /// this runs, and dependencies compile before their importers, so
    /// `module_exports` is complete for everything reachable — including the
    /// re-exports a facade like `bloom` collects with `pub import m`.
    ///
    /// This is what lets the checker treat `bloom.button(r, label)` as a call
    /// to `button` rather than as a method on an opaque value. Without it an
    /// annotation on a library is checked only where a caller wrote
    /// `import bloom: button`, which is the rarer of the two call styles.
    pub(super) fn visible_namespaces(&self) -> HashMap<String, HashSet<String>> {
        self.module_aliases
            .iter()
            .filter_map(|(alias, m)| {
                let exports = self.module_exports.get(m)?;
                Some((alias.clone(), exports.iter().cloned().collect()))
            })
            .collect()
    }

    /// Take this module's `native fn` declarations into the compile-wide
    /// tables: what the checker reads, the parameter lists a named call binds
    /// against, and the natives the program needs registered to run.
    fn record_native_decls(&mut self, module: &LoadedModule, stmts: &[Stmt]) {
        let own = crate::native_decl::NativeDecls::collect(stmts);
        if own.is_empty() {
            return;
        }
        let module_name = module
            .name
            .clone()
            .unwrap_or_else(|| module.display_name.clone());
        // In declaration order, one link per host native.
        let mut linked: HashSet<&str> = HashSet::new();
        for stmt in stmts {
            let StmtKind::NativeFn(decl) = &stmt.kind else {
                continue;
            };
            let Some(info) = own.get(&decl.name) else {
                continue;
            };
            if !linked.insert(info.host.as_str()) {
                continue;
            }
            let signatures = info.signatures();
            self.declared_native_sigs
                .insert(info.host.clone(), signatures.clone());
            self.native_links.push(crate::native_decl::NativeLink {
                host: info.host.clone(),
                module: module_name.clone(),
                signatures,
            });
        }
        self.native_decls.absorb(&own);
    }

    /// Record that the program refers to the native term `tid` (a call, a
    /// read, a capture): see `used_native_terms`.
    pub(super) fn note_native_use(&mut self, tid: TermId) {
        if !self.native_links.is_empty() && self.native_terms.contains_key(&tid) {
            self.used_native_terms.insert(tid);
        }
    }

    /// Bind the name a `native fn` declares to the host native's term: the
    /// phantom the native already has when this `Env` registers it, else a
    /// phantom made here (named after the host native, so a run under an
    /// `Env` that *does* register it seeds the value by name, the way every
    /// native's is — see `Vm::push_root_frame`).
    fn bind_native_decl(&mut self, decl: &crate::ast::NativeFnDecl) {
        let host = decl.host_name();
        let tid = match self
            .builtin_phantoms
            .get(host)
            .or_else(|| self.declared_native_terms.get(host))
        {
            Some(&tid) => tid,
            None => {
                let tid = self.emit_phantom_term(host.to_string());
                self.declared_native_terms.insert(host.to_string(), tid);
                self.native_terms.insert(tid, host.to_string());
                tid
            }
        };
        self.scope_bind(decl.name.clone(), tid);
    }

    pub(super) fn prescan_declarations(&mut self, module: &LoadedModule, stmts: &[Stmt]) {
        // Scope first: `collect_type_decls` resolves `fn Circle.diameter(...)`
        // against what this file can see, so a method on another module's
        // private class is an error rather than a silent extension.
        // This module's types take identities under its canonical name; the
        // entry file's keep their bare names.
        self.classes.set_namespace(module.name.clone());
        let visible = self.visible_class_names(module, stmts);
        self.classes.set_scope(visible);
        let qualifiers = self.type_qualifiers();
        self.classes.set_qualifiers(qualifiers);

        // Classes next: a signature may name one (`fn f(p: Point)`), and a
        // method declaration has to find its class whichever order the file
        // declares them in.
        self.prescan_classes(stmts, Some(module.display_name.as_str()));

        // What un-annotated parameters must be, read off the bodies. Computed
        // before this module's signatures join the map, so "declared by some
        // other module" means exactly that.
        // This module's `native fn` declarations join the compile-wide set
        // first: they are where a native's argument slots come from, and a
        // later module's declarations of a name stand in for an earlier one's.
        self.record_native_decls(module, stmts);
        let other_fns: HashSet<&str> = self.fn_signatures.keys().map(|(n, _)| n.as_str()).collect();
        let reqs = crate::typecheck::param_reqs::collect(
            stmts,
            &|n| other_fns.contains(n),
            &self.native_decls,
        );
        // This module's declarations replace any earlier module's of the same
        // `(name, arity)` — including one with no requirements, which must
        // not inherit the earlier one's.
        for stmt in stmts {
            if let StmtKind::FnDecl { name, params, .. } = &stmt.kind {
                self.fn_param_reqs.remove(&(name.clone(), params.len()));
            }
        }
        // Record declared signatures so the checker can verify call sites even
        // across forward references. Accumulates across modules, and is kept
        // per module too (see `module_fns`).
        let own = crate::typecheck::ModuleFns {
            signatures: collect_fn_signatures(stmts, &self.classes),
            param_names: collect_fn_param_names(stmts),
            param_reqs: reqs,
        };
        self.fn_param_reqs.extend(own.param_reqs.clone());
        self.fn_signatures.extend(own.signatures.clone());
        self.fn_param_names.extend(own.param_names.clone());
        self.module_fns
            .insert(module.name.clone().unwrap_or_default(), own);

        // Detect overloaded function names (same name, different arities)
        let mut fn_arities: HashMap<String, std::collections::HashSet<usize>> = HashMap::new();
        for stmt in stmts {
            if let StmtKind::FnDecl { name, params, .. } = &stmt.kind {
                fn_arities
                    .entry(name.clone())
                    .or_default()
                    .insert(params.len());
            }
        }
        for (name, arities) in fn_arities {
            if arities.len() > 1 {
                self.overloaded_fns.insert(name, arities.len());
            }
        }
    }

    /// The emitting half of the prescan: the declarations that are *hoisted* —
    /// class constructors, the cells of forward-referenced functions, enum
    /// phantoms, and the hoisted `fn` bodies themselves — all emitted into the
    /// root block ahead of the file's first statement.
    ///
    /// Split from [`Self::prescan_declarations`] so the type checker can run in
    /// between: a hoisted body's `c.first()` binds statically only if
    /// `method_dispatch` already says which class the receiver is, and that
    /// table is the checker's output.
    pub(super) fn prescan_emit(&mut self, stmts: &[Stmt]) {
        // Which top-level `fn`s are hoisted, and which of them need a cell.
        // Both are decided before anything is emitted, because the cells have
        // to exist before the first hoisted body is compiled.
        // A `fn` that *shadows* a name already in scope — a builtin, or an
        // import — is left exactly where it is *when the file actually reads
        // the old meaning above the declaration*. That read is a deliberate
        // idiom (`let _draw_line = draw_line` above `fn draw_line`), and both
        // hoisting the declaration and binding the name to a cell would
        // silently turn it into nil or into unbounded recursion.
        //
        // Merely being in scope is not enough to hold a declaration back. Host
        // preludes are implicit imports that bind hundreds of bare names in
        // *every* module, so "in scope" alone would silently un-hoist any
        // library function whose name happens to collide with one of them —
        // making a call written above the declaration reach the prelude's
        // function instead of the module's own. See
        // `shadow_read_fn_names` for the exact reads that count.
        //
        // The predicate is handed to `hoistable_fn_names` rather than filtered
        // out afterwards, so a caller of such a `fn` is held back with it — a
        // hoisted caller would bind to the shadowed meaning.
        let shadow_read = shadow_read_fn_names(stmts);
        let protected = |n: &str| shadow_read.contains(n) && self.scope_lookup(n).is_some();
        let consts = hoistable_const_lets(stmts);
        let hoistable = hoistable_fn_names(stmts, &consts, protected);
        let mut forward = forward_referenced_fns(stmts);
        forward.extend(late_bound_fn_refs(stmts, &hoistable));
        // A variant of an overload set that calls its own name (the 3-argument
        // form forwarding to the 4-argument one) is compiled before the set
        // exists: each variant binds only `name#arity`, so the call would
        // reach whatever `name` meant before the set — another module's set
        // when an import put the name in scope. A cell makes the call reach
        // the set the declarations build. Only when something else already
        // binds the name: otherwise the call reaches the set as it always did,
        // and a cell would only rename the call-path state keys under it.
        forward.extend(
            self_referencing_overloads(stmts, &self.overloaded_fns)
                .into_iter()
                .filter(|n| self.scope_lookup(n).is_some()),
        );
        // Same two exclusions as hoisting: a name whose old meaning the file
        // reads above the declaration keeps that meaning until the declaration
        // shadows it, and a name a `let`/`state` also declares is rebound in
        // source order, which a cell would fight.
        let shadowed = top_level_value_names(stmts);
        forward.retain(|n| !protected(n) && !shadowed.contains(n));
        // Filtered by the same predicate, so a declaration that is still held
        // back warns about the calls above it instead of failing silently.
        let late: Vec<crate::diagnostic::Diagnostic> = late_declaration_warnings(stmts, &hoistable)
            .into_iter()
            .filter(|(name, _)| !protected(name))
            .map(|(_, d)| d)
            .collect();
        self.warnings.extend(late);
        self.hoisted_decls.clear();

        for stmt in stmts {
            match &stmt.kind {
                // A class is *hoisted*: its constructor is emitted here, ahead
                // of every statement in the file, and `compile_stmt` leaves the
                // declaration alone. The type name is already file-wide (the
                // prescan above put it in the table), so the constructor has to
                // be too — otherwise `Point(1, 2)` above `class Point` type-
                // checks clean and then calls nil at runtime. A class body has
                // nothing to evaluate, so there is no order to get wrong.
                StmtKind::ClassDecl { name, fields } => {
                    let ctor = self.compile_class_constructor(name, fields);
                    // The constructor's term is where the class is written.
                    // Hoisting moves *when* it is emitted, never where it came
                    // from — without this every `Point(...)` in a provenance
                    // chain reads `[no location]`, or worse, line 1.
                    self.source_map.add(ctor, stmt.span);
                    self.scope_bind(name.clone(), ctor);
                }
                StmtKind::FnDecl { name, .. } => {
                    if forward.contains(name) {
                        // Hoisted: bind the name to a cell now, ahead of every
                        // statement in the file, so a reference compiled before
                        // the declaration — including one inside a function
                        // written above it — resolves to the same box the
                        // declaration will fill. This is what makes mutual
                        // recursion possible: `a`'s closure captures `b`'s cell
                        // rather than `b`'s (still nil) value.
                        let nil = self.constants.intern(ConstantValue::Nil);
                        let nil_tid = self.emit_term(TermOp::Constant(nil), smallvec![], None);
                        let cell = self.emit_term(TermOp::CellNew, smallvec![nil_tid], None);
                        // Both are the declaration's, placed where it is
                        // written (and so in its module's file).
                        self.source_map.add(nil_tid, stmt.span);
                        self.source_map.add(cell, stmt.span);
                        self.own_fn_cells.insert(cell);
                        // What the name meant before (an imported set): the
                        // declaration still joins it when it fills the cell.
                        // (An overload set has one statement per variant, so
                        // the name may already be bound to this file's cell
                        // from its first variant: carry that cell's shadow.)
                        let shadowed = self.scope_lookup(name).and_then(|existing| {
                            if self.own_fn_cells.contains(&existing) {
                                self.cell_shadows.get(&existing).copied()
                            } else {
                                Some(existing)
                            }
                        });
                        if let Some(existing) = shadowed {
                            self.cell_shadows.insert(cell, existing);
                        }
                        self.scope_bind_fn_cell(name.clone(), cell);
                    } else if self.scope_lookup(name).is_none() {
                        let tid = self.emit_phantom_term(name.clone());
                        self.scope_bind(name.clone(), tid);
                    }
                }
                // A native declaration is file-wide like a class: the name
                // is bound here, ahead of every statement, to the native's
                // term. Nothing is emitted for a native the `Env` registers.
                StmtKind::NativeFn(decl) => self.bind_native_decl(decl),
                // An enum is hoisted like a class: its name is bound here.
                // Its constant data is evaluated below, once every hoisted
                // declaration is in scope.
                StmtKind::EnumDecl { .. } => self.bind_enum(stmt),
                _ => {}
            }
        }

        // Constant `let`s first, in source order, so every hoisted body below
        // can capture them (see `hoistable_const_lets`). Each is compiled by
        // the ordinary `let` path and then skipped where it is written.
        for stmt in stmts {
            if let StmtKind::Let { name, .. } = &stmt.kind
                && consts.contains(name)
            {
                self.compile_stmt(stmt);
                self.hoisted_decls.insert(stmt.span);
            }
        }

        // Emit the hoisted declarations, in source order, ahead of the file's
        // first statement. A hoisted `fn` closes over nothing this file
        // computes at run time (see `hoistable_fn_names`), so moving *when* its
        // closure is created cannot change what it sees — and it makes
        // `main()` above `fn main` work, not just calls between functions.
        // `compile_stmt` skips the declarations recorded here.
        for stmt in stmts {
            let StmtKind::FnDecl {
                name,
                class,
                params,
                ret,
                body,
            } = &stmt.kind
            else {
                continue;
            };
            if !hoistable.contains(name) {
                continue;
            }
            let param_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
            // `def_end` is where the declaration *is written*, not where it is
            // emitted: the capture-lag check compares it against the source
            // position of a later rebind, which hoisting must not move.
            let optional = params.iter().filter(|p| p.has_default()).count();
            let bound = self.compile_fn_decl(
                name,
                &param_names,
                optional,
                body,
                stmt.span,
                !crate::ast::declares_nil(ret.as_ref()),
            );
            if let Some(tid) = bound {
                self.source_map.add(tid, stmt.span);
            }
            // Methods are hoisted with everything else, in source order.
            // They have to be: a method's registration is what lets a pinned
            // `c.first()` bind to the declaration, and a hoisted function whose
            // body contains such a call is now compiled *here*. Registering in
            // this same pass keeps the two in the order the file wrote them.
            if let (Some(class), Some(tid)) = (class, bound) {
                let method = crate::compiler::method_base_name(&stmt.kind).to_string();
                self.emit_declare_method(class, &method, tid);
            }
            self.hoisted_decls.insert(stmt.span);
        }

        // Enum constant data last: it may call a hoisted function or read a
        // hoisted constant, but nothing the file computes as it runs.
        let unavailable: HashSet<String> = shadowed
            .iter()
            .filter(|n| !consts.contains(*n))
            .cloned()
            .collect();
        // A function held back from hoisting (its body reads something the
        // file computes as it runs) is not there to call yet either.
        let late_fns: HashSet<String> = stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                StmtKind::FnDecl { name, class: None, .. } if !hoistable.contains(name) => {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect();
        self.emit_enum_data(stmts, unavailable, &late_fns);
    }
}

/// Names this file binds to a *computed* value at the top level: `let`, `var`,
/// `state` and `memo`. A function body that mentions one of these is tied to the
/// order the file runs in, and so is a `fn` whose own name is one of them.
fn top_level_value_names(stmts: &[Stmt]) -> HashSet<String> {
    let mut names = HashSet::new();
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { name, .. } | StmtKind::State { name, .. } | StmtKind::Memo { name, .. } => {
                names.insert(name.clone());
            }
            _ => {}
        }
    }
    names
}

/// Top-level `fn` names the file *reads outside call position* in a statement
/// that runs before the declaration — the `let _draw_line = draw_line` idiom,
/// where the point of the read is to capture the meaning the declaration below
/// is about to shadow. Hoisting such a `fn` (or routing the name through a
/// cell) would make that read see the new meaning instead: nil at that point,
/// or, once the declaration lands, a function that calls itself forever.
///
/// Only statements that actually execute at that point are inspected. A `fn`
/// or lambda body written above the declaration runs later, by which time the
/// declaration has been made, so it must see the module's own function — that
/// is the ordinary forward reference, and holding a declaration back for it is
/// what silently rebound a library's own `fn spinner` to a host prelude's
/// `spinner` of a different arity.
///
/// Call position does not count either, for the same reason
/// `late_declaration_warnings` reports only calls: `f()` above `fn f` is a use
/// of the function, not a capture of the old meaning, and a hoistable `f` is
/// exactly what such a call wants. A call that cannot be hoisted is warned
/// about rather than silently rebound.
fn shadow_read_fn_names(stmts: &[Stmt]) -> HashSet<String> {
    let mut decl_at: HashMap<&str, usize> = HashMap::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if let StmtKind::FnDecl {
            name, class: None, ..
        } = &stmt.kind
        {
            decl_at.entry(name.as_str()).or_insert(i);
        }
    }
    if decl_at.is_empty() {
        return HashSet::new();
    }

    struct Reads<'a> {
        decl_at: &'a HashMap<&'a str, usize>,
        here: usize,
        out: &'a mut HashSet<String>,
    }
    impl Reads<'_> {
        fn note(&mut self, name: &str) {
            if let Some(&d) = self.decl_at.get(name)
                && d > self.here
            {
                self.out.insert(name.to_string());
            }
        }
    }
    impl crate::ast::ExprVisitor for Reads<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            // A lambda body runs later, like a `fn` body.
            if matches!(e.kind, ExprKind::Lambda { .. }) {
                return;
            }
            // `f(...)` uses `f`, it does not capture it — but the arguments
            // are ordinary reads and are still walked.
            if let ExprKind::Call { function, args, .. } = &e.kind
                && matches!(function.kind, ExprKind::Ident(_))
            {
                for arg in args {
                    self.visit_expr(arg);
                }
                return;
            }
            match &e.kind {
                ExprKind::Ident(name) | ExprKind::CellGet(name) => {
                    let name = name.clone();
                    self.note(&name);
                }
                _ => {}
            }
            crate::ast::walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            if matches!(s.kind, StmtKind::FnDecl { .. }) {
                return;
            }
            crate::ast::walk_stmt(self, s);
        }
    }

    let mut out = HashSet::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if matches!(stmt.kind, StmtKind::FnDecl { .. }) {
            continue;
        }
        let mut v = Reads {
            decl_at: &decl_at,
            here: i,
            out: &mut out,
        };
        crate::ast::ExprVisitor::visit_stmt(&mut v, stmt);
    }
    out
}

/// Top-level `fn` names whose declarations can be emitted ahead of the file's
/// statements — those whose bodies mention nothing the file *computes*: no
/// top-level `let`/`var`/`state` other than a hoisted constant `let` (`consts`,
/// from `hoistable_const_lets`). An enum is hoisted itself, so naming one —
/// or a variant of one — holds nothing back.
///
/// Such a function captures nothing from the file's run-time work, so creating
/// its closure early cannot change what the closure sees; a function that does
/// capture one stays exactly where it was written, capturing the same value it
/// captures today. Over-approximate on purpose — a body that merely reuses a
/// top-level name as a local is treated as depending on it — because the
/// failure mode of a false negative is only "this one is not hoisted".
///
/// An overloaded name is hoisted only if every arity is: the overload set is
/// emitted once the last variant compiles, so a split would gain nothing.
///
/// Blocking is **transitive**. A hoisted body is compiled up front, so every
/// name it calls resolves against the scope as it stands *there* — and a
/// function that stayed behind has not bound its name yet. When the stay-behind
/// also shadows something (`let _rect = draw_rect` above
/// `fn draw_rect(r, c)`, the shape every prelude uses), the early call does not
/// fail loudly: it binds to the *old* meaning, the 7-argument native, and the
/// record-form call dies at run time. So a function that references a
/// non-hoistable top-level function is itself non-hoistable, to a fixpoint.
///
/// `protected` reports the names whose pre-declaration meaning the file still
/// reads — a builtin or an import that a top-level statement above the `fn`
/// captures (see `shadow_read_fn_names`). Those declarations are left where
/// they are for the same reason (see `prescan_emit`), which makes them blocked
/// seeds here so their callers are held back too.
fn hoistable_fn_names(
    stmts: &[Stmt],
    consts: &HashSet<String>,
    protected: impl Fn(&str) -> bool,
) -> HashSet<String> {
    // A constant `let` is emitted ahead of the hoisted bodies (see
    // `hoistable_const_lets`), so reading one does not tie a body to the
    // file's run order.
    let mut computed = top_level_value_names(stmts);
    computed.retain(|n| !consts.contains(n));

    // Every top-level `fn`, with the names its body mentions. Kept so the
    // fixpoint below can re-ask "does this one reach anything blocked?"
    // without re-walking the AST.
    let mut fn_refs: Vec<(&str, HashSet<String>)> = Vec::new();
    // A name a `let`/`state` also declares is never hoisted: the two
    // declarations shadow each other in source order, and moving one of them
    // would change which meaning the statements between them see.
    let mut blocked: HashSet<String> = computed.clone();
    for stmt in stmts {
        // Methods (`fn C.first`, bound under `"C.first"`) are hoisted too:
        // their registration is what a pinned `c.first()` binds to, and the
        // functions containing such calls are hoisted now.
        let StmtKind::FnDecl { name, body, .. } = &stmt.kind else {
            continue;
        };
        let refs = idents_in_stmts(body);
        if refs.iter().any(|id| computed.contains(id.as_str())) || protected(name) {
            blocked.insert(name.clone());
        }
        fn_refs.push((name.as_str(), refs));
    }

    // Fixpoint: a `fn` that reaches a blocked name is blocked. Terminates
    // because `blocked` only grows and is bounded by the file's `fn` names.
    loop {
        let mut changed = false;
        for (name, refs) in &fn_refs {
            if blocked.contains(*name) {
                continue;
            }
            if refs.iter().any(|id| blocked.contains(id.as_str())) {
                blocked.insert((*name).to_string());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    fn_refs
        .iter()
        .map(|(name, _)| (*name).to_string())
        .filter(|n| !blocked.contains(n))
        .collect()
}

/// Top-level `let` names whose declarations can be emitted ahead of the file's
/// statements, alongside the hoisted `fn`s: a plain (non-`var`) `let` whose
/// initializer is a compile-time constant (`let NODE_W = 140`,
/// `let GAP = NODE_W / 2`, `let BG = {r: 20, g: 20, b: 24}`).
///
/// This is what lets a `fn` that reads such a constant be hoisted at all
/// (see `hoistable_fn_names`): the constant's value cannot depend on when it is
/// evaluated, so emitting it early changes nothing but the order — and the
/// common "layout constants at the top, helpers below, a `state` initialized by
/// a call to one of those helpers" file stops dying with `Cannot call nil`.
///
/// A candidate is disqualified — conservatively, since the cost of a false
/// negative is only "this one is not hoisted" — when:
/// - the name is declared more than once at the top level (another `let`, a
///   `var`/`state`, a `fn`, a class or an enum), or is the root of an
///   assignment or `@` anywhere in the file: a rebind would be reordered past;
/// - a statement *above* the `let` mentions the name, in any position: that
///   statement runs (or creates a closure) while the name still means
///   something else, and hoisting would change what it sees;
/// - the initializer is anything but literals, arithmetic/comparison/string
///   operators, lists, records with named fields, members of this file's
///   enums (`Kind.park`), and other hoisted constants declared above it. Division and modulo count only by a non-zero literal,
///   so no run-time error can move ahead of the file's earlier output.
fn hoistable_const_lets(stmts: &[Stmt]) -> HashSet<String> {
    use crate::ast::{Literal, RecordField};

    // Declaration counts over every top-level binding form.
    let mut decls: HashMap<&str, usize> = HashMap::new();
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let { name, .. }
            | StmtKind::State { name, .. }
            | StmtKind::Memo { name, .. }
            | StmtKind::ClassDecl { name, .. }
            | StmtKind::EnumDecl { name, .. } => *decls.entry(name.as_str()).or_default() += 1,
            StmtKind::FnDecl {
                name, class: None, ..
            } => *decls.entry(name.as_str()).or_default() += 1,
            _ => {}
        }
    }

    // Every name that is rebound or mutated anywhere, nesting included.
    struct Writes<'a>(&'a mut HashSet<String>);
    impl crate::ast::ExprVisitor for Writes<'_> {
        fn visit_stmt(&mut self, s: &Stmt) {
            if let StmtKind::Assign { target, .. } | StmtKind::Set { target, .. } = &s.kind
                && let Some(root) = target.root_name()
            {
                self.0.insert(root.to_string());
            }
            crate::ast::walk_stmt(self, s);
        }
    }
    let mut written = HashSet::new();
    {
        let mut w = Writes(&mut written);
        for stmt in stmts {
            crate::ast::ExprVisitor::visit_stmt(&mut w, stmt);
        }
    }

    fn is_const(e: &Expr, consts: &HashSet<String>, enums: &HashSet<&str>) -> bool {
        // `const(e)` compiles to `e` (the intrinsic), so it hoists as `e`.
        if let Some(inner) = crate::static_value::const_call_arg(e) {
            return is_const(inner, consts, enums);
        }
        match &e.kind {
            ExprKind::Literal(_) => true,
            ExprKind::Ident(n) => consts.contains(n),
            // `Kind.park`: a member of one of this file's enums.
            ExprKind::FieldAccess { object, .. } => {
                matches!(&object.kind, ExprKind::Ident(n) if enums.contains(n.as_str()))
            }
            ExprKind::UnaryOp { operand, .. } => is_const(operand, consts, enums),
            ExprKind::BinaryOp { op, left, right } => {
                let safe_op = match op {
                    BinOp::Div | BinOp::Mod => {
                        matches!(
                            &right.kind,
                            ExprKind::Literal(Literal::Int(n)) if *n != 0
                        ) || matches!(
                            &right.kind,
                            ExprKind::Literal(Literal::Float(f)) if *f != 0.0
                        )
                    }
                    _ => true,
                };
                safe_op && is_const(left, consts, enums) && is_const(right, consts, enums)
            }
            ExprKind::List(items) => items.iter().all(|i| is_const(i, consts, enums)),
            ExprKind::Record(fields) => fields.iter().all(|f| match f {
                RecordField::Named(_, v) => is_const(v, consts, enums),
                RecordField::Spread(_) => false,
            }),
            _ => false,
        }
    }

    // This file's enums, whose members are constants: the name is bound
    // ahead of the first statement and a variant needs nothing evaluated.
    let enums: HashSet<&str> = stmts
        .iter()
        .filter_map(|stmt| match &stmt.kind {
            StmtKind::EnumDecl { name, .. } if decls.get(name.as_str()) == Some(&1) => {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();

    let mut consts: HashSet<String> = HashSet::new();
    // Names mentioned by the statements seen so far (fn bodies included: a
    // `fn` above the `let` may itself be left in place and create its closure
    // there).
    let mut mentioned_above: HashSet<String> = HashSet::new();
    for stmt in stmts {
        if let StmtKind::Let {
            name,
            value,
            is_var: false,
            ..
        } = &stmt.kind
            && decls.get(name.as_str()) == Some(&1)
            && !written.contains(name)
            && !mentioned_above.contains(name)
            && is_const(value, &consts, &enums)
        {
            consts.insert(name.clone());
        }
        // An enum's constant data is evaluated after the hoisted constants,
        // wherever the declaration stands, so a mention there is not "above".
        if !matches!(stmt.kind, StmtKind::EnumDecl { .. }) {
            mentioned_above.extend(idents_in_stmts(std::slice::from_ref(stmt)));
        }
    }
    consts
}

/// A top-level `class` or `enum` that takes a built-in class's name (today
/// only `Rect`). The class table lets it. In the entry file the declaration
/// keeps the bare identity and so replaces the built-in for the whole
/// program: every library method and annotation that meant the built-in now
/// meets this one. In any other module it takes a module-scoped identity
/// (part C), so it only hides the built-in within that module. A warning,
/// not an error: the name stays the user's to choose
/// (docs/proposals/module-name-collisions.md, part B1).
pub(super) fn builtin_class_shadows(
    stmts: &[Stmt],
    is_entry: bool,
) -> Vec<crate::diagnostic::Diagnostic> {
    stmts
        .iter()
        .filter_map(|stmt| {
            let (kind, name) = match &stmt.kind {
                StmtKind::ClassDecl { name, .. } => ("class", name),
                StmtKind::EnumDecl { name, .. } => ("enum", name),
                _ => return None,
            };
            let builtin = crate::classes::builtin_class(name)?;
            let methods = match builtin.methods.as_slice() {
                [] => String::new(),
                [a] => format!("its method `{}` and ", a.name),
                [a, b] => format!("its methods (`{}`, `{}`) and ", a.name, b.name),
                [a, b, ..] => format!("its methods (`{}`, `{}`, …) and ", a.name, b.name),
            };
            let message = if is_entry {
                format!(
                    "{kind} `{name}` replaces the built-in `{name}` in this program: \
                     {methods}every library that takes a `{name}` now see this one — \
                     pick another name"
                )
            } else {
                format!(
                    "{kind} `{name}` hides the built-in `{name}` in this module: here \
                     `{name}` means this one, while every library that takes a `{name}` \
                     still expects the built-in — pick another name"
                )
            };
            Some(crate::diagnostic::Diagnostic::new(stmt.span, message))
        })
        .collect()
}

/// A `const` anywhere but the top level of a file. Only a top-level
/// declaration is one value for the life of the program, which is what
/// `const` asserts and what [`crate::static_classify`] can check; inside a
/// function or a loop the binding is made again on every call or pass. Each
/// is an error, and the binding still compiles as the `let` it otherwise is.
///
/// The annotation `const(e)` likewise
/// (docs/tasks/lifecycle-annotation-functions-refactor.md): it means
/// something only as the whole initializer of a top-level `let`. Around a
/// part of one, in a function, on a `var` or a `state`, it is an error, and
/// the compiler erases it there too. Around a setting (`const(tunable(…))`)
/// it is an error because it would hide the `tunable`. A call of `const` with
/// anything but one argument is an error as well.
pub(super) fn misplaced_const_decls(stmts: &[Stmt]) -> Vec<crate::diagnostic::Diagnostic> {
    use crate::diagnostic::Diagnostic;
    use crate::static_value::{const_call_arg, tunable_args};

    /// What a misplaced `const(…)` gets told, by the statement it is in.
    #[derive(Clone, Copy)]
    enum Place {
        Expr,
        Var,
        State,
    }
    struct Finder {
        depth: usize,
        /// The `const(…)` call that is a top-level `let`'s whole
        /// initializer, while that `let` is walked. By identity, not span:
        /// the call an `@const` annotation builds shares its span with the
        /// value it wraps, which may itself be a written `const(…)`
        /// (`@const let X = const(4)`).
        allowed: Option<*const Expr>,
        place: Vec<Place>,
        out: Vec<Diagnostic>,
    }
    impl crate::ast::ExprVisitor for Finder {
        fn visit_stmt(&mut self, s: &Stmt) {
            let mut place = Place::Expr;
            match &s.kind {
                StmtKind::Let {
                    name,
                    is_const: true,
                    ..
                } if self.depth > 0 => {
                    self.out.push(Diagnostic::error(
                        s.span,
                        format!(
                            "`const {name}` must be declared at the top level of a file, not \
                             inside a function, loop or block; use `let` here"
                        ),
                    ));
                }
                StmtKind::Let {
                    value,
                    is_var: false,
                    ..
                } if self.depth == 0 => {
                    // `tunable(const(e))`: legal and pointless
                    // (`config-not-data` says so when `e` is not data).
                    if let Some(t) = tunable_args(value)
                        && const_call_arg(t.value).is_some()
                    {
                        self.allowed = Some(t.value as *const Expr);
                    }
                    if let Some(arg) = const_call_arg(value) {
                        self.allowed = Some(value as *const Expr);
                        if tunable_args(arg).is_some() {
                            self.out.push(Diagnostic::error(
                                crate::ast::call_diagnostic_span(value),
                                as_written(
                                    value,
                                    "a setting of literals is already static; drop `const(…)`",
                                ),
                            ));
                        }
                    }
                }
                StmtKind::Let { is_var: true, .. } => place = Place::Var,
                StmtKind::State { .. } => place = Place::State,
                _ => {}
            }
            self.place.push(place);
            self.depth += 1;
            crate::ast::walk_stmt(self, s);
            self.depth -= 1;
            self.place.pop();
            if self.depth == 0 {
                self.allowed = None;
            }
        }
        fn visit_expr(&mut self, e: &Expr) {
            if let ExprKind::Call { function, .. } = &e.kind
                && matches!(&function.kind,
                    ExprKind::Ident(f) if f == crate::parse::CONST_ANNOTATION)
            {
                if const_call_arg(e).is_none() {
                    let message = if crate::ast::is_annotation_call(e) {
                        "`@const` takes no arguments: the declared value is the one that must \
                         be constant"
                    } else {
                        "`const(…)` takes one argument, the value that must be constant"
                    };
                    self.out.push(Diagnostic::error(
                        crate::ast::call_diagnostic_span(e),
                        message.to_string(),
                    ));
                } else if self.allowed != Some(e as *const Expr) || self.depth != 1 {
                    let message = match self.place.last() {
                        Some(Place::Var) => {
                            "`const(…)` checks a top-level `let`; a `var` is assigned again by \
                             definition, so it cannot be constant. Drop `const(…)`, or use `let`"
                        }
                        Some(Place::State) => {
                            "`const(…)` checks a top-level `let`; a `state` slot cannot be \
                             constant. Declare `let X = const(…)` and initialise the state \
                             from it"
                        }
                        _ if self.depth > 1 => {
                            "`const(…)` checks a top-level `let`; it cannot be used inside a \
                             function, loop or block. Drop it here"
                        }
                        _ => {
                            "`const(…)` checks a top-level `let`; it must wrap the whole \
                             initializer (`let X = const(…)`), not a part of it"
                        }
                    };
                    self.out.push(Diagnostic::error(
                        crate::ast::call_diagnostic_span(e),
                        as_written(e, message),
                    ));
                }
            }
            crate::ast::walk_expr(self, e);
        }
    }
    /// `message`, which names the call form, naming `@const` where that is
    /// what `call` was written as: an `@const` annotation is dropped, not
    /// `const(…)`.
    fn as_written(call: &Expr, message: &str) -> String {
        if crate::ast::is_annotation_call(call) {
            message
                .replace("`const(…)` checks", "`@const` checks")
                .replace("rop `const(…)`", "rop `@const`")
        } else {
            message.to_string()
        }
    }
    let mut finder = Finder {
        depth: 0,
        allowed: None,
        place: Vec::new(),
        out: Vec::new(),
    };
    for stmt in stmts {
        crate::ast::ExprVisitor::visit_stmt(&mut finder, stmt);
    }
    finder.out
}

/// Warn about the one forward reference hoisting cannot fix: a top-level
/// statement that *runs* a function whose declaration is below it and which
/// could not be hoisted, because its body reads something the file computes.
/// The call reaches a name that is still nil, and without this the only
/// symptom is `Cannot call nil` at run time with no mention of declaration
/// order — the thing that actually went wrong.
///
/// References from inside a function or lambda body are never reported: those
/// run later, by which point the declaration has executed. That is the whole
/// point of the cell, and it is why the visitor stops at every function
/// boundary.
fn late_declaration_warnings(
    stmts: &[Stmt],
    hoistable: &HashSet<String>,
) -> Vec<(String, crate::diagnostic::Diagnostic)> {
    let mut decl_at: HashMap<&str, usize> = HashMap::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if let StmtKind::FnDecl {
            name, class: None, ..
        } = &stmt.kind
        {
            decl_at.entry(name.as_str()).or_insert(i);
        }
    }

    struct Refs<'a> {
        decl_at: &'a HashMap<&'a str, usize>,
        hoistable: &'a HashSet<String>,
        here: usize,
        out: &'a mut Vec<(String, crate::diagnostic::Diagnostic)>,
    }
    impl crate::ast::ExprVisitor for Refs<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            // A lambda body runs later, like a `fn` body.
            if matches!(e.kind, ExprKind::Lambda { .. }) {
                return;
            }
            // Call position only. A bare mention (`let f2 = f`) is sometimes
            // deliberate — capturing a name's *current* meaning before a
            // declaration below shadows it — and the reported failure is
            // always a call.
            if let ExprKind::Call { function, .. } = &e.kind
                && let ExprKind::Ident(name) = &function.kind
                && let Some(&d) = self.decl_at.get(name.as_str())
                && d > self.here
                && !self.hoistable.contains(name)
            {
                self.out.push((
                    name.clone(),
                    crate::diagnostic::Diagnostic::new(
                        function.span,
                        format!(
                            "call to `{name}` before its declaration, which is further down \
                             this file and cannot be hoisted: its body reads a value the file \
                             computes at run time, so at this point `{name}` is still nil. \
                             Move this call below the declaration of `{name}`."
                        ),
                    ),
                ));
            }
            crate::ast::walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            if matches!(s.kind, StmtKind::FnDecl { .. }) {
                return;
            }
            crate::ast::walk_stmt(self, s);
        }
    }

    let mut out = Vec::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if matches!(stmt.kind, StmtKind::FnDecl { .. }) {
            continue;
        }
        let mut v = Refs {
            decl_at: &decl_at,
            hoistable,
            here: i,
            out: &mut out,
        };
        crate::ast::ExprVisitor::visit_stmt(&mut v, stmt);
    }
    out
}

/// Top-level `fn` names that a *hoisted* body references but that are not
/// themselves hoisted — they are bound where they are written, which is after
/// every hoisted declaration, so the reference has to go through a cell to
/// reach them at all. (A hoisted body referencing another hoisted function
/// declared later is already covered by `forward_referenced_fns`.)
fn late_bound_fn_refs(stmts: &[Stmt], hoistable: &HashSet<String>) -> HashSet<String> {
    let top_level_fns: HashSet<&str> = stmts
        .iter()
        .filter_map(|s| match &s.kind {
            StmtKind::FnDecl {
                name, class: None, ..
            } => Some(name.as_str()),
            _ => None,
        })
        .collect();

    let mut needed = HashSet::new();
    for stmt in stmts {
        // Every hoisted body, methods included — each is compiled before the
        // file's first statement, so each one's references are subject to the
        // same rule.
        let StmtKind::FnDecl { name, body, .. } = &stmt.kind else {
            continue;
        };
        if !hoistable.contains(name) {
            continue;
        }
        for id in idents_in_stmts(body) {
            if top_level_fns.contains(id.as_str()) && !hoistable.contains(&id) {
                needed.insert(id);
            }
        }
    }
    needed
}

/// Every name spelled anywhere inside `stmts`, nesting included: plain
/// identifiers, `get x` / `@x`, and the root of an assignment target. Bindings
/// are not tracked, so this is a superset of the free variables — every caller
/// here wants exactly that conservatism, and every *spelling* of a name has to
/// be in it or a body that reads `get hits` looks independent of `var hits`.
fn idents_in_stmts(stmts: &[Stmt]) -> HashSet<String> {
    struct Idents<'a>(&'a mut HashSet<String>);
    impl crate::ast::ExprVisitor for Idents<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            match &e.kind {
                ExprKind::Ident(name) | ExprKind::CellGet(name) => {
                    self.0.insert(name.clone());
                }
                _ => {}
            }
            crate::ast::walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            // An assignment's target root is a name the statement touches but
            // never an `Ident` expression, so `walk_stmt` would not show it.
            // (`walk_stmt` covers the object/index expressions of the other
            // two target forms, whose roots are ordinary identifiers.)
            if let StmtKind::Assign {
                target: crate::ast::AssignTarget::Name(name),
                ..
            }
            | StmtKind::Set {
                target: crate::ast::AssignTarget::Name(name),
                ..
            } = &s.kind
            {
                self.0.insert(name.clone());
            }
            crate::ast::walk_stmt(self, s);
        }
    }
    let mut names = HashSet::new();
    let mut v = Idents(&mut names);
    for stmt in stmts {
        crate::ast::ExprVisitor::visit_stmt(&mut v, stmt);
    }
    names
}

/// The top-level `fn` names in `stmts` that are *used before they are
/// declared* — the ones that need hoisting.
///
/// A name qualifies when it appears as an identifier anywhere in a statement
/// that precedes its first declaration, which includes the body of a function
/// declared above it: that is exactly the mutual-recursion case (`fn a` calls
/// `b`, `fn b` calls `a` — `b` is forward-referenced, `a` is not).
///
/// Deliberately an over-approximation: it does not track shadowing, so a local
/// `b` inside an earlier function also marks the top-level `b`. The cost of a
/// false positive is one indirection on reads of that name; the cost of a false
/// negative is a call to nil, so the analysis errs toward hoisting. Names never
/// mentioned before their declaration keep their direct binding and are
/// completely unaffected.
///
/// Method declarations (`fn Point.scaled(...)`, whose bound name is
/// `"Point.scaled"`) can never match: that name has no identifier spelling.
/// Method registration therefore keeps its source-order behaviour.
/// Top-level overloaded `fn` names that one of their own variants' bodies
/// references (see the call site in `prescan_emit`).
fn self_referencing_overloads(
    stmts: &[Stmt],
    overloaded: &HashMap<String, usize>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    for stmt in stmts {
        if let StmtKind::FnDecl {
            name,
            class: None,
            body,
            ..
        } = &stmt.kind
            && overloaded.contains_key(name)
            && idents_in_stmts(body).contains(name)
        {
            out.insert(name.clone());
        }
    }
    out
}

fn forward_referenced_fns(stmts: &[Stmt]) -> HashSet<String> {
    // First declaration index per top-level fn name.
    let mut decl_at: HashMap<&str, usize> = HashMap::new();
    for (i, stmt) in stmts.iter().enumerate() {
        if let StmtKind::FnDecl {
            name, class: None, ..
        } = &stmt.kind
        {
            decl_at.entry(name.as_str()).or_insert(i);
        }
    }
    if decl_at.is_empty() {
        return HashSet::new();
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut forward = HashSet::new();
    for (i, stmt) in stmts.iter().enumerate() {
        for (name, &d) in &decl_at {
            if d == i && seen.contains(*name) {
                forward.insert((*name).to_string());
            }
        }
        seen.extend(idents_in_stmts(std::slice::from_ref(stmt)));
    }
    forward
}

#[cfg(test)]
mod prescan_tests {
    use super::collect_fn_signatures;
    use crate::rewrite::parse_ast;
    use crate::types::{FnSignature, Type};

    fn sigs(src: &str) -> std::collections::HashMap<(String, usize), FnSignature> {
        let (_, stmts) = parse_ast(src).expect("parse");
        collect_fn_signatures(&stmts, &crate::classes::ClassTable::new())
    }

    #[test]
    fn collects_param_and_return_types() {
        let table = sigs("fn area(r: float) -> float\n  r * r\nend");
        assert_eq!(
            table.get(&("area".to_string(), 1)),
            Some(&FnSignature {
                params: vec![Some(Type::Float)],
                ret: Some(Type::Float),
                optional: 0,
            })
        );
    }

    #[test]
    fn un_annotated_and_unknown_slots_are_none() {
        // `b` un-annotated, `banana` unrecognized, no return annotation.
        let table = sigs("fn f(a: int, b, c: banana)\n  a\nend");
        assert_eq!(
            table.get(&("f".to_string(), 3)),
            Some(&FnSignature {
                params: vec![Some(Type::Int), None, None],
                ret: None,
                optional: 0,
            })
        );
    }

    #[test]
    fn arity_overloads_get_distinct_entries() {
        let table =
            sigs("fn g(x: int) -> int\n  x\nend\nfn g(x: int, y: int) -> int\n  x + y\nend");
        assert_eq!(table.len(), 2);
        assert_eq!(table[&("g".to_string(), 1)].params, vec![Some(Type::Int)]);
        assert_eq!(
            table[&("g".to_string(), 2)].params,
            vec![Some(Type::Int), Some(Type::Int)]
        );
    }

    #[test]
    fn no_functions_yields_empty_table() {
        assert!(sigs("let x: int = 5\nprint(x)").is_empty());
    }

    fn param_names(src: &str) -> std::collections::HashMap<(String, usize), Vec<String>> {
        let (_, stmts) = parse_ast(src).expect("parse");
        super::collect_fn_param_names(&stmts)
    }

    #[test]
    fn collects_param_names_by_arity() {
        let table = param_names("fn g(x)\n  x\nend\nfn g(x, limit: int)\n  x\nend");
        assert_eq!(table[&("g".to_string(), 1)], vec!["x".to_string()]);
        assert_eq!(
            table[&("g".to_string(), 2)],
            vec!["x".to_string(), "limit".to_string()]
        );
    }

    #[test]
    fn collects_method_names_under_the_qualified_name() {
        let table = param_names("class R\n  w: int\nend\nfn R.grow(r, by)\n  r\nend");
        assert_eq!(
            table[&("R.grow".to_string(), 2)],
            vec!["r".to_string(), "by".to_string()]
        );
    }

    #[test]
    fn no_functions_yields_no_param_names() {
        assert!(param_names("let x = 5\nprint(x)").is_empty());
    }
}

#[cfg(test)]
mod hoisting_tests {
    use super::{hoistable_const_lets, hoistable_fn_names, shadow_read_fn_names};
    use crate::rewrite::parse_ast;
    use std::collections::HashSet;

    fn shadow_reads(src: &str) -> Vec<String> {
        let (_, stmts) = parse_ast(src).expect("parse");
        let mut v: Vec<String> = shadow_read_fn_names(&stmts).into_iter().collect();
        v.sort();
        v
    }

    /// `hoistable_fn_names` with the rule `prescan_emit` uses: a name is
    /// protected only when it is already in scope *and* read above its own
    /// declaration. `in_scope` lists the names a host prelude or builtin set
    /// would have bound before the file starts.
    fn hoistable(src: &str, in_scope: &[&str]) -> Vec<String> {
        let (_, stmts) = parse_ast(src).expect("parse");
        let scope: HashSet<&str> = in_scope.iter().copied().collect();
        let reads = shadow_read_fn_names(&stmts);
        let mut v: Vec<String> = hoistable_fn_names(&stmts, &hoistable_const_lets(&stmts), |n| {
            reads.contains(n) && scope.contains(n)
        })
        .into_iter()
        .collect();
        v.sort();
        v
    }

    #[test]
    fn a_bare_read_above_the_declaration_is_a_shadow_read() {
        assert_eq!(
            shadow_reads(
                "let old = spinner
fn spinner(n)
  n
end"
            ),
            vec!["spinner"]
        );
    }

    #[test]
    fn a_call_above_the_declaration_is_not() {
        // `spinner(1)` wants the function, it does not capture the old
        // meaning — so it must not hold the declaration back.
        assert_eq!(
            shadow_reads(
                "print(spinner(1))
fn spinner(n)
  n
end"
            ),
            Vec::<String>::new()
        );
        // ...but a bare mention in an argument still counts.
        assert_eq!(
            shadow_reads(
                "print(apply(spinner))
fn spinner(n)
  n
end"
            ),
            vec!["spinner"]
        );
    }

    #[test]
    fn a_read_from_a_deferred_body_is_not() {
        // The library-module regression: `go` runs after the whole file has,
        // so its `spinner` must be the module's own, not a prelude's.
        assert_eq!(
            shadow_reads(
                "fn go()
  spinner(1)
end
fn spinner(n)
  n
end"
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            shadow_reads(
                "let f = fn() spinner end
fn spinner(n)
  n
end"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_read_below_the_declaration_is_not() {
        assert_eq!(
            shadow_reads(
                "fn spinner(n)
  n
end
let also = spinner"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_colliding_library_fn_is_hoisted_when_nothing_reads_the_old_meaning() {
        // The regression from applying host implicit imports to every module:
        // `spinner` collides with a prelude export, but no statement in this
        // file reads the prelude's meaning, so both functions hoist and `go`
        // binds to this file's `spinner`.
        let src = "pub fn go()
  spinner(1)
end
fn spinner(n)
  n
end";
        assert_eq!(hoistable(src, &["spinner"]), vec!["go", "spinner"]);
    }

    #[test]
    fn the_shadow_read_idiom_still_blocks_hoisting() {
        // `let _native = spinner` above `fn spinner` is the prelude idiom;
        // blocking is transitive, so `widget` is held back with it.
        let src = "let _native = spinner
fn spinner(r)
  _native(r.a)
end
fn widget()
  spinner({a: 1})
end";
        assert_eq!(hoistable(src, &["spinner"]), Vec::<String>::new());
    }

    fn const_lets(src: &str) -> Vec<String> {
        let (_, stmts) = parse_ast(src).expect("parse");
        let mut v: Vec<String> = hoistable_const_lets(&stmts).into_iter().collect();
        v.sort();
        v
    }

    #[test]
    fn literal_and_derived_lets_are_constants() {
        assert_eq!(
            const_lets(
                "let W = 140
let HALF = W / 2
let NEG = -W
let BG = {r: 1, g: 2, b: 3}
let XS = [1, 2.5, \"a\", nil, true]
let S = \"a\" ++ \"b\""
            ),
            vec!["BG", "HALF", "NEG", "S", "W", "XS"]
        );
    }

    #[test]
    fn computed_rebound_or_early_read_lets_are_not() {
        // A call is not constant; nor is anything built from it.
        assert_eq!(
            const_lets("let a = len([1])\nlet b = a + 1"),
            Vec::<String>::new()
        );
        // Division by a non-literal could fail at run time.
        assert_eq!(const_lets("let a = 1\nlet b = 10 / a"), vec!["a"]);
        // `var`, rebinds, field writes and duplicate declarations.
        assert_eq!(const_lets("var a = 1"), Vec::<String>::new());
        assert_eq!(const_lets("let a = 1\na = 2"), Vec::<String>::new());
        assert_eq!(const_lets("let r = {x: 1}\nr.x = 2"), Vec::<String>::new());
        assert_eq!(const_lets("let a = 1\nlet a = 2"), Vec::<String>::new());
        // A statement above reads the name's earlier meaning.
        assert_eq!(const_lets("print(a)\nlet a = 1"), Vec::<String>::new());
        // A let reading a later one: `b` is not constant, and `a` is read
        // above its declaration so it stays put too.
        assert_eq!(const_lets("let b = a\nlet a = 1"), Vec::<String>::new());
    }

    #[test]
    fn a_fn_reading_only_constant_lets_hoists() {
        let src = "let W = 140
let n = len([1])
fn uses_const() W * 2 end
fn uses_computed() n end
fn calls_computed() uses_computed() end";
        assert_eq!(hoistable(src, &[]), vec!["uses_const"]);
    }

    #[test]
    fn a_shadow_read_of_a_name_that_is_not_in_scope_blocks_nothing() {
        // Nothing to preserve: the read is of this file's own function.
        let src = "let alias = helper
fn helper()
  1
end";
        assert_eq!(hoistable(src, &[]), vec!["helper"]);
    }
}
