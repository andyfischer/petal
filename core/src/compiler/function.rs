//! Function compilation: fn declarations (incl. arity overloads), lambdas,
//! enum constructors, and closure-capture tracking.

use crate::cold_sort::ColdSort;
use super::*;

/// What the compiler knows about the function values it has emitted, kept
/// across module boundaries so a later module can merge its own arity into an
/// overload set an earlier one built.
///
/// Only `fn` declarations are recorded. A native, a lambda, a `let` bound to
/// something else — anything not in here — is unknown, and an unknown binding
/// shadows wholesale exactly as it always did.
#[derive(Default)]
pub(super) struct OverloadIndex {
    /// Closure term → its parameter count.
    arity: HashMap<TermId, usize>,
    /// Closure term → how many of its trailing parameters have defaults.
    optional: HashMap<TermId, usize>,
    /// `MakeOverloadSet` term → the variant closure terms it joins.
    members: HashMap<TermId, Vec<TermId>>,
    /// Function value term (closure or set) → the module that declared it
    /// (`None` = the entry file).
    module: HashMap<TermId, Option<String>>,
    /// Hoisted-`fn` cell term → the function value the declaration writes into
    /// it, so a binding that holds the cell can still be read as a function.
    cell_value: HashMap<TermId, TermId>,
}

impl Compiler {
    /// Note a compiled `fn` closure and the module it belongs to.
    fn record_fn_closure(&mut self, tid: TermId, arity: usize, optional: usize) {
        self.overload_index.arity.insert(tid, arity);
        self.overload_index.optional.insert(tid, optional);
        self.overload_index
            .module
            .insert(tid, self.current_module.clone());
    }

    /// How many trailing parameters of the closure `tid` have defaults: it
    /// takes every argument count from `arity - optional` to `arity`.
    pub(super) fn optional_params(&self, tid: TermId) -> usize {
        self.overload_index.optional.get(&tid).copied().unwrap_or(0)
    }

    /// Note an emitted overload set and the variants it joins.
    pub(super) fn record_fn_set(&mut self, tid: TermId, members: Vec<TermId>) {
        self.overload_index.members.insert(tid, members);
        self.overload_index
            .module
            .insert(tid, self.current_module.clone());
    }

    /// The arity structure of a binding, when it is a function this compiler
    /// built: the declaring module, plus one `(arity, closure term)` pair per
    /// variant. `None` for anything else — a native, a lambda, a record, a
    /// `var`, a name bound to a call's result.
    pub(super) fn overload_view(
        &self,
        tid: TermId,
    ) -> Option<(Option<String>, Vec<(usize, TermId)>)> {
        // A hoisted `fn` binds its cell; the function value is what the
        // declaration wrote into it.
        let tid = self
            .overload_index
            .cell_value
            .get(&tid)
            .copied()
            .unwrap_or(tid);
        let module = self.overload_index.module.get(&tid)?.clone();
        let variants = match self.overload_index.members.get(&tid) {
            Some(members) => members
                .iter()
                .filter_map(|m| self.overload_index.arity.get(m).map(|a| (*a, *m)))
                .collect(),
            None => vec![(*self.overload_index.arity.get(&tid)?, tid)],
        };
        Some((module, variants))
    }

    /// The argument counts a call through the binding `tid` can be written
    /// with, as `(fewest, most)` per variant — when `tid` is a function set
    /// **another module** declared. Those are complete by the time an
    /// importer compiles, so a count none of them takes fails whenever the
    /// line runs. `None` for the file's own functions (the checker's pass
    /// over the file answers for them) and for anything not a `fn`.
    pub(super) fn imported_arities(&self, tid: TermId) -> Option<Vec<(usize, usize)>> {
        let (module, variants) = self.overload_view(tid)?;
        if module == self.current_module || variants.is_empty() {
            return None;
        }
        Some(
            variants
                .into_iter()
                .map(|(arity, variant)| {
                    let optional = self.overload_index.optional.get(&variant).copied().unwrap_or(0);
                    (arity.saturating_sub(optional), arity)
                })
                .collect(),
        )
    }

    /// Merge the overload set a name already has in scope with the one about to
    /// take it over, when both are function sets **from different modules**.
    /// The incoming (higher-precedence) binding wins every arity it defines;
    /// the arities only the outgoing one defines stay reachable instead of
    /// vanishing with it. Returns the merged set's term, or `None` when there
    /// is nothing to merge and the caller should bind as it always did:
    ///
    /// - either side is not a known function set (a non-function binding
    ///   shadows wholesale),
    /// - both come from the same module (a second declaration of the same
    ///   arity replaces the first — docs/standard-docs/syntax/function-overloading.md), or
    /// - the incoming set already covers every arity the outgoing one had.
    pub(super) fn merge_overload_binding(
        &mut self,
        name: &str,
        existing: TermId,
        incoming: TermId,
    ) -> Option<TermId> {
        let (outgoing_module, outgoing) = self.overload_view(existing)?;
        let (incoming_module, incoming_vars) = self.overload_view(incoming)?;
        if outgoing_module == incoming_module {
            return None;
        }
        let mut by_arity: std::collections::BTreeMap<usize, TermId> =
            outgoing.into_iter().collect();
        for (arity, tid) in &incoming_vars {
            // A variant with defaults takes every count from its required
            // parameters up to all of them, so it replaces the outgoing set's
            // variants at each of those counts, not only at its full arity:
            // kit's `dropdown(r, label, id, opts = {})` must win a 3-argument
            // call over ui's `dropdown(r, options, current)`.
            let optional = self.optional_params(*tid);
            for covered in arity.saturating_sub(optional)..*arity {
                by_arity.remove(&covered);
            }
            by_arity.insert(*arity, *tid);
        }
        if by_arity.len() == incoming_vars.len() {
            // Nothing survived from the outgoing set: an ordinary shadow.
            return None;
        }
        let members: Vec<TermId> = by_arity.values().copied().collect();
        let inputs: SmallVec<[TermId; 4]> = members.iter().copied().collect();
        let display = self.qualified_name(name);
        let set_tid = self.emit_term(TermOp::MakeOverloadSet, inputs, Some(display));
        self.record_fn_set(set_tid, members);
        Some(set_tid)
    }
    /// `fn name(params) { body }`. Overloaded functions (same name declared
    /// with several arities) compile each variant under an internal
    /// "name#arity" and are joined into an overload set once all variants
    /// have been seen.
    /// Returns the term the name is now bound to, or `None` when this was one
    /// variant of an overload set that is not complete yet (the set's term
    /// appears only once every arity has been compiled). Callers that need the
    /// *callable value* — method registration — must use the returned term, not
    /// the individual variant.
    /// `optional` is how many trailing `params` have a default value.
    /// `tail_value` is false for a declaration written `-> nil` (see
    /// [`Self::compile_function`]).
    pub(super) fn compile_fn_decl(
        &mut self,
        name: &str,
        params: &[String],
        optional: usize,
        body: &[Stmt],
        decl_span: SourceSpan,
        tail_value: bool,
    ) -> Option<TermId> {
        let def_end = decl_span.end.offset;
        // `overloaded_fns` is collected from a module's *top-level* statements
        // only, but every `fn` declaration reaches this point. A nested
        // declaration that happens to share a name with a top-level overload set
        // is not one of its variants, so it must not be counted as one: doing so
        // both discarded the nested function (its variant never completed the
        // set, so nothing was bound) and, when the nested one compiled first,
        // built a `MakeOverloadSet` over a term from the enclosing function's
        // block. `fn_name_chain` is empty only at module scope, which is exactly
        // where the prescan looked.
        let overloaded = self
            .overloaded_fns
            .get(name)
            .filter(|_| self.fn_name_chain.is_empty());
        let Some(&expected_count) = overloaded else {
            let closure_tid = self.compile_function(
                Some(name.to_string()),
                params,
                optional,
                body,
                Some(def_end),
                tail_value,
                Some(decl_span),
            );
            // Module functions carry a qualified display name ("ui::button")
            // so root-frame harvesting exposes them to `Env::call_function`
            // without colliding with the entry file's names. The scope
            // binding stays bare — in-module references are unqualified.
            self.terms[closure_tid.0 as usize].name = Some(self.qualified_name(name));
            // The closure is where the declaration is written, even when the
            // name ends up bound to something else (a set it joins, the cell
            // a hoisted declaration fills) that the caller places instead.
            self.source_map.add(closure_tid, decl_span);
            self.record_fn_closure(closure_tid, params.len(), optional);
            return Some(self.bind_fn_result(name, closure_tid, decl_span, decl_span));
        };

        // Overloaded function: compile with internal name "name#arity"
        let internal_name = format!("{}#{}", name, params.len());
        let closure_tid = self.compile_function(
            Some(internal_name),
            params,
            optional,
            body,
            Some(def_end),
            tail_value,
            Some(decl_span),
        );
        self.record_fn_closure(closure_tid, params.len(), optional);
        // The caller locates the term this returns, which for an overloaded
        // name is the set (and only once it is complete). Each variant is
        // written somewhere too, and that is where a tool reporting on one of
        // them (`petal bench`) has to point.
        self.source_map.add(closure_tid, decl_span);
        self.overload_variants
            .entry(name.to_string())
            .or_default()
            .push(closure_tid);

        // Once all variants are compiled, emit the overload set
        let compiled_count = self.overload_variants[name].len();
        if compiled_count == expected_count {
            let members: Vec<TermId> = self.overload_variants[name].clone();
            let inputs: SmallVec<[TermId; 4]> = members.iter().copied().collect();
            let set_tid = self.emit_term(
                TermOp::MakeOverloadSet,
                inputs,
                Some(self.qualified_name(name)),
            );
            self.source_map.add(set_tid, decl_span);
            self.record_fn_set(set_tid, members);
            // The set is bound where its last variant is declared; a report
            // about the name points at the first.
            let first_span = self
                .source_map
                .get(self.overload_variants[name][0])
                .copied()
                .unwrap_or(decl_span);
            return Some(self.bind_fn_result(name, set_tid, decl_span, first_span));
        }
        None
    }

    /// Publish a compiled `fn`'s value under its name. A hoisted function was
    /// already bound to a cell by the prescan, and every reference — including
    /// the ones compiled before this point — resolves through that cell, so the
    /// declaration *writes* it rather than rebinding the name.
    /// Returns the term the name now means — the merged set when this
    /// declaration joined one another module owns, otherwise `value`.
    /// Every term this emits is placed at `decl_span`, the declaration.
    /// `report_span` is where a report that it joined an imported module's
    /// set points ([`Self::note_import_merge`]): the first variant of an
    /// overloaded function, otherwise the declaration.
    fn bind_fn_result(
        &mut self,
        name: &str,
        value: TermId,
        decl_span: SourceSpan,
        report_span: SourceSpan,
    ) -> TermId {
        // Only a *hoisted* declaration writes a cell, and hoisting happens at
        // module scope only — a nested `fn` binds where it is written. Without
        // the scope test, `binding_is_fn_cell` walks outward past the function
        // boundary, so a nested declaration sharing a name with a top-level one
        // overwrote the enclosing cell (capturing a root-block term into this
        // function) instead of shadowing it.
        let cell = self
            .scope_lookup(name)
            .filter(|tid| self.own_fn_cells.contains(tid));
        if self.fn_name_chain.is_empty()
            && self.binding_is_fn_cell(name)
            && let Some(cell) = cell
        {
            let display = self.qualified_name(name);
            let incoming = value;
            let value = match self.cell_shadows.get(&cell).copied() {
                Some(existing) => match self.merge_overload_binding(name, existing, value) {
                    Some(merged) => {
                        self.source_map.add(merged, decl_span);
                        merged
                    }
                    None => value,
                },
                None => value,
            };
            self.note_import_merge(name, report_span, incoming, value);
            let write = self.emit_term(TermOp::CellWrite, smallvec![cell, value], Some(display));
            self.source_map.add(write, decl_span);
            self.overload_index.cell_value.insert(cell, value);
            return value;
        }
        // A top-level declaration over a name another module put in scope
        // *joins* that overload set rather than replacing it, so a library can
        // add an arity to a name the host prelude owns. Same-module and nested
        // declarations, and anything that is not a function set, are unchanged.
        let existing = if self.fn_name_chain.is_empty() {
            self.scope_lookup(name)
        } else {
            None
        };
        let bound = existing
            .and_then(|existing| self.merge_overload_binding(name, existing, value))
            .unwrap_or(value);
        self.note_import_merge(name, report_span, value, bound);
        self.scope_bind(name.to_string(), bound);
        bound
    }

    /// When the entry file's declaration `incoming` of `name` was merged into
    /// `bound` with variants a plainly imported module declared, record it
    /// for the `import-overload-merge` lint. A call then dispatches by its
    /// argument count between the file's function and the module's, so a
    /// later arity added to the module changes what the file's calls reach.
    /// A host prelude (implicit import) joining arities is by design and is
    /// not recorded, nor is a merge inside any module but the entry file.
    fn note_import_merge(&mut self, name: &str, decl_span: SourceSpan, incoming: TermId, bound: TermId) {
        if bound == incoming || self.current_module.is_some() {
            return;
        }
        let Some(members) = self.overload_index.members.get(&bound) else {
            return;
        };
        let own: HashSet<TermId> = match self.overload_index.members.get(&incoming) {
            Some(own) => own.iter().copied().collect(),
            None => std::iter::once(incoming).collect(),
        };
        // The surviving variants another module declared, by the plain
        // import of this file that reaches that module (itself, or a facade
        // that re-exports it).
        let mut by_import: Vec<(String, String, Vec<usize>)> = Vec::new();
        for member in members.iter().filter(|m| !own.contains(m)) {
            let Some(Some(declared_in)) = self.overload_index.module.get(member) else {
                continue;
            };
            let Some(arity) = self.overload_index.arity.get(member).copied() else {
                continue;
            };
            let Some((module, qualifier)) = self
                .plain_imports
                .iter()
                .find(|(m, _)| {
                    m == declared_in
                        || self.import_closure.get(m).is_some_and(|reach| reach.contains(declared_in))
                })
                .cloned()
            else {
                continue;
            };
            match by_import.iter_mut().find(|(m, _, _)| *m == module) {
                Some((_, _, arities)) => arities.push(arity),
                None => by_import.push((module, qualifier, vec![arity])),
            }
        }
        for (module, qualifier, mut imported_arities) in by_import {
            imported_arities.cold_sort();
            self.import_overload_merges.push(crate::program::ImportOverloadMerge {
                name: name.to_string(),
                span: decl_span,
                module,
                qualifier,
                imported_arities,
            });
        }
    }

    /// `class Name` compiles to a constructor function taking one parameter per
    /// declared field, in order, and allocating the record tagged with the
    /// class name. Deliberately the same shape as an enum variant's
    /// constructor (`Compiler::enum_fn`) — a class is a
    /// named product type, and `Point(1, 2)` is an ordinary call.
    ///
    /// Built-in classes take the other road: their constructors are natives
    /// (`crate::builtins::classes`), so a program that never mentions `Rect`
    /// pays nothing for it.
    pub(super) fn compile_class_constructor(
        &mut self,
        name: &str,
        fields: &[ClassFieldDecl],
    ) -> TermId {
        let field_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
        let (body_block, saved_block) = self.begin_function_scope(&field_names, 0);

        let inputs: SmallVec<[TermId; 4]> = field_names
            .iter()
            .map(|f| self.scope_lookup(f).expect("constructor parameter"))
            .collect();
        let keys: Vec<ConstantId> = field_names
            .iter()
            .map(|f| self.constants.intern(ConstantValue::String(f.clone())))
            .collect();
        // Instances carry the class's identity, which names the declaring
        // module for any file but the entry (`./shapes::Circle`).
        let identity = self.classes.qualify(name);
        let class_const = self.constants.intern(ConstantValue::String(identity));
        self.emit_term(
            TermOp::AllocMap {
                fields: keys,
                class: Some(class_const),
            },
            inputs,
            None,
        );

        let ctor = self.end_function_scope(
            Some(name.to_string()),
            &field_names,
            0,
            body_block,
            saved_block,
            None,
        );
        self.class_terms.insert(ctor, self.classes.qualify(name));
        ctor
    }

    /// Emit the root-block statement that publishes `fn Class.method` into the
    /// VM's per-run method table, which is what `value.method(...)` consults.
    /// A builtin call rather than an instruction of its own: registration is a
    /// side effect on runtime state, exactly what the native boundary is for.
    /// Whether `class.method` is a language built-in rather than something a
    /// `fn Class.method` statement declares. A built-in is a native registered
    /// before the program starts, so a call may bind to it from anywhere.
    pub(super) fn is_builtin_method(&self, class: &str, method: &str) -> bool {
        self.classes
            .lookup_anywhere(class)
            .and_then(|id| self.classes.get(id).method(method))
            .is_some_and(|m| m.builtin)
    }

    pub(super) fn emit_declare_method(&mut self, class: &str, method: &str, func: TermId) {
        // `class` is as the declaration wrote it; the method attaches to the
        // class or enum that name means here (see `collect_type_decls`), and
        // is published under its identity — which is also the enum half of
        // the tags its variants carry (`./level::Phase.idle`).
        let class = self
            .classes
            .declared_type(class)
            .and_then(|ty| self.classes.type_identity(ty))
            .map_or_else(|| class.to_string(), str::to_string);
        let class = class.as_str();
        // From here on, a `recv.method()` site the checker pinned to this class
        // may bind straight to the declaration instead of dispatching on the
        // receiver's tag. Recorded at *emission* order, which is source order,
        // because nothing hoists.
        self.declared_methods
            .insert(crate::classes::qualified_method_name(class, method));
        let class_c = self
            .constants
            .intern(ConstantValue::String(class.to_string()));
        let method_c = self
            .constants
            .intern(ConstantValue::String(method.to_string()));
        let class_tid = self.emit_term(TermOp::Constant(class_c), smallvec![], None);
        let method_tid = self.emit_term(TermOp::Constant(method_c), smallvec![], None);
        let name_c = self
            .constants
            .intern(ConstantValue::String(DECLARE_METHOD_BUILTIN.to_string()));
        self.emit_call_term(
            TermOp::BuiltinCall(name_c),
            smallvec![class_tid, method_tid, func],
            DECLARE_METHOD_BUILTIN,
            SmallVec::new(),
        );
    }

    /// `def_end` is the source offset just past this closure's declaration —
    /// the point at which it froze whatever module bindings it captures — or
    /// `None` for a lambda, which the capture-lag rule exempts. See
    /// [`crate::compiler::capture_lag`].
    ///
    /// `optional` is how many trailing `params` have a default value. The
    /// defaults themselves are already the head of `body` (the desugar pass put
    /// them there); all this does is give each one the flag it tests.
    ///
    /// `tail_value` says the body's last statement is the function's implicit
    /// return value. It is false only for a `fn` declared `-> nil`, whose body
    /// is compiled entirely in statement position and yields nil (see
    /// docs/standard-docs/syntax/implicit-return-values.md). A lambda has no return-type slot, so it
    /// always passes true.
    ///
    /// `span` is where the function is written (the whole declaration or
    /// lambda), kept on its [`FunctionDef`] for `fn_info` / `fn_ast`.
    pub(super) fn compile_function(
        &mut self,
        name: Option<String>,
        params: &[String],
        optional: usize,
        body: &[Stmt],
        def_end: Option<u32>,
        tail_value: bool,
        span: Option<SourceSpan>,
    ) -> TermId {
        self.closure_def_ends.push(def_end);
        // Names the body's `state` declarations by their enclosing functions
        // (see `Compiler::state_key_for`).
        self.push_fn_name_chain(name.as_deref());
        // Loop nesting is per-function: a body's loops are the only ones whose
        // `Index` parts land on this function's frame path, so a `state` write
        // inside one measures its depth from the function's own entry — not
        // from a loop the *declaration of this function* happens to sit in.
        let saved_loop_depth = std::mem::take(&mut self.loop_depth);
        let (body_block, saved_block) = self.begin_function_scope(params, optional);
        if optional > 0 {
            self.check_default_references(params, body);
        }

        // Self-reference phantom for recursion (if named)
        let self_ref_register = if let Some(ref fn_name) = name {
            let self_ref = self.emit_phantom_term(fn_name.clone());
            self.scope_bind(fn_name.clone(), self_ref);
            Some(self.terms[self_ref.0 as usize].register)
        } else {
            None
        };

        // Compile body (this may discover captures). The last statement is in
        // value position: a function with no explicit `return` yields its body
        // block's last term.
        self.compile_stmts(body, tail_value);
        // A `-> nil` function has no implicit return: nothing in its body was
        // compiled in value position (so a trailing `for` built no list), and
        // the body block ends in a nil of its own rather than in whatever the
        // last statement happened to leave behind. A body that already ends in
        // `return` never reaches this point, so it gets no dead constant.
        if !tail_value && !matches!(body.last().map(|s| &s.kind), Some(StmtKind::Return(_))) {
            let nil_cid = self.constants.intern(ConstantValue::Nil);
            self.emit_term(TermOp::Constant(nil_cid), smallvec![], None);
        }

        self.closure_def_ends.pop();
        self.pop_fn_name_chain();
        self.loop_depth = saved_loop_depth;
        let closure_tid = self.end_function_scope(
            name,
            params,
            optional,
            body_block,
            saved_block,
            self_ref_register,
        );
        if let Some(def) = self.functions.last_mut() {
            def.span = span;
        }
        closure_tid
    }

    /// Reject a default value that reads its own parameter or one declared
    /// after it. Defaults run left to right as the call starts, so such a
    /// parameter has no value yet — and since every parameter is in scope for
    /// the whole body, the read would otherwise compile, and quietly see
    /// whatever the caller did or did not pass.
    fn check_default_references(&mut self, params: &[String], body: &[Stmt]) {
        struct Reads<'a> {
            later: Vec<&'a String>,
            found: Option<(String, SourceSpan)>,
        }
        impl crate::ast::ExprVisitor for Reads<'_> {
            fn visit_expr(&mut self, e: &Expr) {
                match &e.kind {
                    ExprKind::Ident(n) | ExprKind::CellGet(n)
                        if self.found.is_none() && self.later.contains(&n) =>
                    {
                        self.found = Some((n.clone(), e.span));
                    }
                    // A lambda's own parameter of that name is a different
                    // binding altogether; the rest of its body is still held
                    // to the rule.
                    ExprKind::Lambda { params, .. }
                        if params.iter().any(|p| self.later.contains(&&p.name)) =>
                    {
                        let outer = self.later.clone();
                        self.later
                            .retain(|n| !params.iter().any(|p| &p.name == *n));
                        crate::ast::walk_expr(self, e);
                        self.later = outer;
                    }
                    _ => crate::ast::walk_expr(self, e),
                }
            }
        }
        for stmt in body {
            let Some((name, default)) = crate::desugar::as_param_default(stmt) else {
                break;
            };
            let Some(index) = params.iter().position(|p| p == name) else {
                continue;
            };
            let mut reads = Reads {
                later: params[index..].iter().collect(),
                found: None,
            };
            crate::ast::ExprVisitor::visit_expr(&mut reads, default);
            if let Some((read, span)) = reads.found {
                let message = if read == name {
                    format!(
                        "The default value of parameter '{name}' refers to '{name}' itself \
                         — a default can only use the parameters declared before it"
                    )
                } else {
                    format!(
                        "The default value of parameter '{name}' refers to '{read}', which is \
                         declared after it — a default can only use the parameters declared \
                         before it"
                    )
                };
                self.error_at(span, message);
            }
        }
    }

    /// Enter a new function body scope. Returns (body_block, saved_block).
    /// After calling this, compile the body, then call `end_function_scope`.
    ///
    /// The last `optional` parameters have defaults: each gets a hidden
    /// was-it-passed flag, bound as `name#given` and seated in the registers
    /// straight after the parameters, where the call writes it.
    pub(super) fn begin_function_scope(&mut self, params: &[String], optional: usize) -> (BlockId, BlockId) {
        let body_block = self.new_block(None);
        let flags: Vec<String> = params[params.len() - optional.min(params.len())..]
            .iter()
            .map(|p| crate::ast::arg_given_name(p))
            .collect();
        self.blocks[body_block.0 as usize].param_names =
            params.iter().chain(flags.iter()).cloned().collect();

        let saved_block = self.set_block(body_block);
        self.push_scope(true); // function boundary
        self.capture_stack.push(Vec::new());
        self.function_body_blocks.push(body_block);

        // Bind params as phantom terms
        for param in params.iter().chain(flags.iter()) {
            let param_tid = self.emit_phantom_term(param.clone());
            self.scope_bind(param.clone(), param_tid);
        }

        (body_block, saved_block)
    }

    /// End a function scope, collect captures, create FunctionDef, and emit
    /// MakeClosure. Returns the TermId of the MakeClosure term.
    pub(super) fn end_function_scope(
        &mut self,
        name: Option<String>,
        params: &[String],
        optional: usize,
        body_block: BlockId,
        saved_block: BlockId,
        self_ref_register: Option<RegisterIndex>,
    ) -> TermId {
        self.finalize_block(body_block);
        let body_reg_count = self.blocks[body_block.0 as usize].register_count;

        self.function_body_blocks.pop();
        let captures = self.capture_stack.pop().unwrap_or_default();
        let capture_names: Vec<String> = captures.iter().map(|c| c.name.clone()).collect();
        let capture_outer_tids: SmallVec<[TermId; 4]> =
            captures.iter().map(|c| c.outer_tid).collect();
        let capture_registers: Vec<RegisterIndex> = captures
            .iter()
            .map(|c| self.terms[c.local_phantom.0 as usize].register)
            .collect();

        self.pop_scope();
        self.set_block(saved_block);

        // Compute fn_id now, after body compilation so inner functions have
        // already been added to self.functions.
        let fn_id = FunctionId(self.functions.len() as u32);

        self.functions.push(FunctionDef {
            id: fn_id,
            name: name.clone(),
            params: params.to_vec(),
            optional_params: optional as u16,
            body_block,
            capture_names,
            capture_registers,
            self_ref_register,
            register_count: body_reg_count,
            span: None,
        });

        self.emit_term(TermOp::MakeClosure(fn_id), capture_outer_tids, name)
    }

    // -----------------------------------------------------------------------
    // Capture tracking
    // -----------------------------------------------------------------------

    /// Check if a name's binding is from an outer function scope (needs capture).
    pub(super) fn needs_capture(&self, name: &str) -> bool {
        if self.function_boundaries.is_empty() {
            return false;
        }
        let current_fn_boundary = *self.function_boundaries.last().unwrap();
        // Search from innermost scope outward
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if scope.contains_key(name) {
                // Found it — is it below the current function boundary?
                return i < current_fn_boundary;
            }
        }
        false
    }

    /// Is `name` bound outside the function currently being compiled?
    ///
    /// Unlike [`Self::needs_capture`] this stays true after the capture has
    /// been created. A capture phantom is bound *in* the function's boundary
    /// scope (so later reads resolve to it directly), which makes
    /// `needs_capture` report `false` from the second reference onward — fine
    /// for capture bookkeeping, wrong for diagnosing assignment, which must
    /// fire at every site regardless of what the body read first.
    pub(super) fn is_outer_function_binding(&self, name: &str) -> bool {
        let Some(&boundary) = self.function_boundaries.last() else {
            return false;
        };
        // A phi / seed copy / reassignment standing in for the outer binding
        // (see `cross_fn_terms`) is bound locally but is still that binding.
        if self
            .scope_lookup(name)
            .is_some_and(|tid| self.cross_fn_terms.contains(&tid))
        {
            return true;
        }
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if scope.contains_key(name) {
                return i < boundary
                    // At the boundary scope itself, params and locals sit
                    // alongside capture phantoms; only the latter stand in for
                    // a binding from an enclosing function.
                    || (i == boundary
                        && self
                            .capture_stack
                            .last()
                            .is_some_and(|caps| caps.iter().any(|c| c.name == name)));
            }
        }
        false
    }

    /// Get or create a capture phantom for a cross-function variable reference.
    ///
    /// When the binding lives several function boundaries out from the
    /// reference (e.g. a lambda nested in a `fn` that references a top-level
    /// function), a single capture on the innermost function is not enough:
    /// its `outer_tid` would point at a term living in a block that the
    /// intermediate functions don't own, which the graph runtime reads as
    /// nil and the bytecode lowerer rejects outright. Instead we thread the
    /// value through *every* enclosing function between the binding and the
    /// reference, chaining each level's capture source to the previous
    /// level's local phantom. Returns the innermost function's phantom.
    pub(super) fn get_or_add_capture(&mut self, name: &str, outer_tid: TermId) -> TermId {
        // Locate the scope that binds `name` (innermost binding). The caller
        // has already confirmed via `scope_lookup`/`needs_capture` that it
        // exists and crosses at least one function boundary.
        let Some(binding_scope_idx) = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find(|(_, scope)| scope.contains_key(name))
            .map(|(i, _)| i)
        else {
            return outer_tid;
        };

        // A captured `var` stays a `var` inside the capturing function: the
        // captured value is the cell id, so the phantom denotes the same box.
        // Without this the phantom would bind as an ordinary `let` and `set x`
        // inside the closure would be rejected as "not a `var`" — and, worse,
        // a read would forward the raw cell instead of dereferencing it.
        let is_var = self.var_scopes[binding_scope_idx].contains(name);
        // Same for a hoisted `fn`: the captured value is the cell id, so the
        // phantom denotes the same box and a read inside the closure sees
        // whatever the declaration wrote — which is the whole point, since the
        // capture happens before the declaration has run.
        let is_fn_cell = self.fn_cell_scopes[binding_scope_idx].contains(name);

        // Every enclosing function whose boundary sits *inside* the binding
        // scope must capture the value and forward it inward.
        let mut source_tid = outer_tid;
        for level in 0..self.function_boundaries.len() {
            if self.function_boundaries[level] <= binding_scope_idx {
                // At or above the binding: this function sees it directly.
                continue;
            }
            source_tid = self.add_capture_at_level(level, name, source_tid, is_var, is_fn_cell);
        }
        source_tid
    }

    /// Register a capture of `name` (sourced from `source_tid` in the
    /// enclosing frame) on the function at stack `level`, returning the local
    /// phantom that stands in for the value inside that function. Reuses an
    /// existing capture for the same name when one is already present.
    fn add_capture_at_level(
        &mut self,
        level: usize,
        name: &str,
        source_tid: TermId,
        is_var: bool,
        is_fn_cell: bool,
    ) -> TermId {
        if let Some(cap) = self.capture_stack[level].iter().find(|c| c.name == name) {
            return cap.local_phantom;
        }

        // Create the capture phantom in this function's body block, where the
        // runtime deposits captured values at call time — capture_registers
        // must reference registers in that block.
        let body_block = self.function_body_blocks[level];
        let saved_block = self.current_block;
        self.current_block = body_block;
        let phantom = self.emit_phantom_term(name.to_string());
        self.current_block = saved_block;

        self.capture_stack[level].push(CaptureInfo {
            outer_tid: source_tid,
            local_phantom: phantom,
            name: name.to_string(),
        });

        // Bind in this function's boundary scope so later references (and
        // deeper captures) resolve to the local phantom rather than
        // re-reaching the outer term.
        let boundary_scope = self.function_boundaries[level];
        self.scopes[boundary_scope].insert(name.to_string(), phantom);
        if is_var {
            self.var_scopes[boundary_scope].insert(name.to_string());
        }
        if is_fn_cell {
            self.fn_cell_scopes[boundary_scope].insert(name.to_string());
        }
        phantom
    }
}
