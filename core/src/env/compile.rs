//! Compiling and loading programs: the front end, the compile-time checks
//! run over a compiled program, diagnostics, and loading JSON IR.

use super::*;

impl Env {
    /// Resolve imports and compile: the shared back half of
    /// [`load_program`](Self::load_program) / [`compile_program`](Self::compile_program).
    /// `origin` is the entry source's file path when it has one — the anchor
    /// for resolving imports relative to the importing file.
    fn compile_source(
        &self,
        program_id: ProgramId,
        source: &str,
        origin: Option<&std::path::Path>,
    ) -> Result<Program, crate::error::LoadError> {
        self.compile_count.set(self.compile_count.get() + 1);
        let modules = crate::module::load_modules(
            source,
            origin,
            &self.modules,
            &self.modules.base_implicit_imports,
        )?;
        let mut program =
            Compiler::new().compile_modules(&modules, program_id, &self.native_fns)?;
        self.scan_unresolved(&mut program);
        self.check_consts(&mut program);
        program.warnings.extend(crate::migrate::elsif_warnings(source));
        program.warnings.extend(crate::lexer::escape_warnings(source));
        if !self.check_only {
            self.check_requires(&program)?;
            self.link_program(&program)?;
        }
        Ok(program)
    }

    /// The name scan that ends every compile: each call to, or read of, a
    /// name nothing defines, and each named argument a native cannot take,
    /// joins the program's diagnostics as an error
    /// ([`unresolved_globals`](crate::typecheck::globals::unresolved_globals)).
    /// The compiler leaves these to fail when their line runs; with the scan
    /// done here, everything that reads a program's `warnings` — `petal
    /// check`, `petal run`, the LSP, a host — sees the same findings.
    fn scan_unresolved(&self, program: &mut Program) {
        let found = crate::typecheck::globals::unresolved_globals(program, |name| {
            self.native_signatures(name)
        });
        program.warnings.extend(found);
    }

    /// The `const` check that ends every compile: a declaration written
    /// `const` whose value is not static data joins the program's diagnostics
    /// as an error carrying the classifier's reason chain
    /// ([`crate::static_classify`]). The binding itself compiles and runs as
    /// the `let` it otherwise is.
    ///
    /// The answer is this `Env`'s: a native counts as constant only when it
    /// is registered `CONST` here. A `const` that is dynamic only because of
    /// natives nothing here registers (`petal lint` and the language server
    /// on a script written for a host) is not reported: it cannot be verified
    /// here, and the host that has those natives reports it if it is wrong.
    /// The classifier runs only for a program that declares a `const`.
    fn check_consts(&self, program: &mut Program) {
        use crate::static_classify::{ConstCheck, DeclClass};
        if !program.terms.iter().any(|t| t.is_const) {
            return;
        }
        let analysis = crate::static_classify::analyze(program, &self.native_fns);
        let report = analysis.report.clone();
        // A `const` that is static data and is still built again on every
        // run, in whole or in part: something may write into it in place, so
        // it gets no slot. A warning, since the value is right either way.
        let decl_terms: std::collections::HashSet<crate::program::TermId> = report
            .declarations
            .iter()
            .flat_map(|d| d.defs.iter().copied().chain(std::iter::once(d.term)))
            .collect();
        let mut unkept: Vec<crate::diagnostic::Diagnostic> = Vec::new();
        {
            let analysis = &analysis;
            for d in &report.declarations {
                if d.const_check != Some(ConstCheck::Constant) || d.class == DeclClass::Function {
                    continue;
                }
                let mut stop = decl_terms.clone();
                stop.remove(&d.term);
                let span = program
                    .source_map
                    .get(d.term)
                    .copied()
                    .unwrap_or(crate::source_map::ZERO_SPAN);
                let Some(part) =
                    crate::static_cache::unkept_part(program, analysis, d.term, &stop)
                else {
                    // The classifier's own answer, which follows the same
                    // aliases; either one leaves the declaration out.
                    if let Some(m) = &d.mutated_by {
                        let said = format!(
                            "`{}` is declared `const` but is built again on every run: {} {}",
                            d.name, m.subject, m.text
                        );
                        const NEVER: &str =
                            "and a value that may be written in place is never kept.";
                        unkept.push(match m.span {
                            Some(at) => crate::diagnostic::Diagnostic::citing(
                                span,
                                format!("{said} on line {{line}}, {NEVER}"),
                                at,
                            ),
                            None => crate::diagnostic::Diagnostic::new(
                                span,
                                format!("{said}, {NEVER}"),
                            ),
                        });
                    }
                    continue;
                };
                let (why, instead) = match part.writer.as_deref() {
                    Some(w) => (
                        format!("is handed to `{w}`, which may update its argument in place"),
                        match w {
                            "append" | "push" => {
                                " Build the new list without writing into the old one: \
                                 `concat(xs, [v])` or `xs ++ [v]`"
                            }
                            _ => "",
                        },
                    ),
                    None => ("is written into (an element or a field is assigned)".to_string(), ""),
                };
                const NEVER: &str = "and a value that may be written in place is never kept.";
                // The classifier's reason names the place of the write by
                // line: cite it, so the message follows a layout edit.
                let with_reason = |head: String, m: Option<&crate::static_classify::ReasonStep>| {
                    let Some(m) = m else {
                        return crate::diagnostic::Diagnostic::new(
                            span,
                            format!("{head}it {why}, {NEVER}{instead}"),
                        );
                    };
                    let advice = if m.text.contains("append") {
                        " Build the new list without writing into the old one: \
                         `concat(xs, [v])` or `xs ++ [v]`"
                    } else {
                        ""
                    };
                    let said = format!("{head}{} {}", m.subject, m.text);
                    match m.span {
                        Some(at) => crate::diagnostic::Diagnostic::citing(
                            span,
                            format!("{said} on line {{line}}, {NEVER}{advice}"),
                            at,
                        ),
                        None => crate::diagnostic::Diagnostic::new(
                            span,
                            format!("{said}, {NEVER}{advice}"),
                        ),
                    }
                };
                if part.term == d.term {
                    unkept.push(with_reason(
                        format!(
                            "`{}` is declared `const` but is built again on every run: ",
                            d.name
                        ),
                        d.mutated_by.as_ref(),
                    ));
                    continue;
                }
                // A reference to another declaration: a `const` answers for
                // itself above; any other is named here.
                let mut origin = part.term;
                while let Some(t) = program.terms.get(origin.0 as usize)
                    && matches!(t.op, crate::program::TermOp::Copy)
                    && let Some(&from) = t.inputs.first()
                {
                    origin = from;
                }
                if let Some(other) = report
                    .declarations
                    .iter()
                    .find(|o| o.term == origin || o.defs.contains(&origin))
                {
                    if other.const_check.is_some() {
                        continue;
                    }
                    unkept.push(with_reason(
                        format!(
                            "`{}` is declared `const`, but `{}`, which it is built from, is \
                             built again on every run: ",
                            d.name, other.name
                        ),
                        other.mutated_by.as_ref(),
                    ));
                    continue;
                }
                let template = format!(
                    "`{}` is declared `const`, but part of what builds it is built again on \
                     every run: the value written on line {{line}} {why}, {NEVER}{instead}",
                    d.name
                );
                unkept.push(match program.source_map.get(part.term).copied() {
                    Some(cited) => crate::diagnostic::Diagnostic::citing(span, template, cited),
                    None => crate::diagnostic::Diagnostic::new(
                        span,
                        template.replace(" written on line {line}", " it is given"),
                    ),
                });
            }
        }
        // The lowering that follows this compile wants the same answer.
        program.static_analysis = Some(crate::static_classify::KeptAnalysis::new(
            program,
            &self.native_fns,
            analysis,
        ));
        program.warnings.append(&mut unkept);
        for d in &report.declarations {
            if d.const_check != Some(ConstCheck::NotConstant) {
                continue;
            }
            // Dynamic because of an error the compile has already reported:
            // that error is the finding.
            if d.reason.last().is_some_and(|r| r.compile_error) {
                continue;
            }
            let span = program
                .source_map
                .get(d.term)
                .copied()
                .unwrap_or(crate::source_map::ZERO_SPAN);
            if d.class == DeclClass::Function {
                program.warnings.push(crate::diagnostic::Diagnostic::error(
                    span,
                    format!(
                        "`{}` is declared `const` but is a function, not a constant value; \
                         declare it with `fn` or `let`",
                        d.name
                    ),
                ));
                continue;
            }
            let mut template = format!("`{}` is declared `const` but is not constant", d.name);
            let mut cited = Vec::new();
            for step in &d.reason {
                template.push_str(&format!("\n  = {} {}", step.subject, step.text));
                let Some(at) = step.span else { continue };
                let line = match cited.len() {
                    0 => "{line}".to_string(),
                    n => format!("{{line:{n}}}"),
                };
                match &step.file {
                    Some(file) => template.push_str(&format!(" at {file}:{line}")),
                    None => template.push_str(&format!(" at line {line}")),
                }
                cited.push(at);
            }
            program.warnings.push(crate::diagnostic::Diagnostic::error_citing(
                span, template, cited,
            ));
        }
    }

    /// Check a loaded program: will it run? The findings of its compile
    /// (which include the name scan), plus whether it lowers to bytecode
    /// under the policy in effect. See [`crate::check`].
    ///
    /// The lowering is the one a run would do and is kept, so checking a
    /// program before running it costs nothing extra. Nothing is linked: a
    /// program written for a host this `Env` is not can still pass; a run
    /// follows a passed check with [`link`](Self::link).
    pub fn check_program(&mut self, pid: ProgramId) -> crate::check::CheckReport {
        let lower_error = self.ensure_bytecode(pid).err();
        crate::check::CheckReport {
            diagnostics: self
                .programs
                .get(&pid)
                .map(|p| p.warnings.clone())
                .unwrap_or_default(),
            lower_error,
        }
    }

    /// Every finding of `pid`'s compile, rendered as `petal lint` prints
    /// them (empty when there are none). For a host that has no diagnostics
    /// surface of its own: print this to stderr after a load or a reload.
    pub fn diagnostics_text(&self, pid: ProgramId) -> String {
        self.programs
            .get(&pid)
            .map(|p| crate::check::render_diagnostics(p, &p.warnings, false))
            .unwrap_or_default()
    }

    /// `diagnostics` rendered as `petal lint` prints findings, against
    /// `pid`'s source: the position line and the caret snippet of each. For
    /// a subset of the program's findings, such as the ones a reload
    /// introduced
    /// ([`ReloadReport::new_diagnostics`](crate::env::ReloadReport::new_diagnostics)).
    pub fn render_diagnostics(
        &self,
        pid: ProgramId,
        diagnostics: &[crate::diagnostic::Diagnostic],
    ) -> String {
        self.programs
            .get(&pid)
            .map(|p| crate::check::render_diagnostics(p, diagnostics, false))
            .unwrap_or_default()
    }

    /// Every finding of `pid`'s compile, warnings and errors, in the order
    /// the compile reported them (the list
    /// [`check_program`](Self::check_program) reports, without lowering).
    /// Empty for an unknown program.
    pub fn diagnostics(&self, pid: ProgramId) -> &[crate::diagnostic::Diagnostic] {
        self.programs
            .get(&pid)
            .map(|p| p.warnings.as_slice())
            .unwrap_or(&[])
    }

    /// [`diagnostics_text`](Self::diagnostics_text) with the warnings left
    /// out: the errors a compile reports and still finishes with, of which a
    /// `const` that is not constant is the one a running host must not miss
    /// (the binding runs as the `let` it otherwise is, on every frame).
    pub fn error_diagnostics_text(&self, pid: ProgramId) -> String {
        self.programs
            .get(&pid)
            .map(|p| {
                let errors: Vec<_> = p
                    .warnings
                    .iter()
                    .filter(|d| d.severity == crate::diagnostic::Severity::Error)
                    .cloned()
                    .collect();
                crate::check::render_diagnostics(p, &errors, false)
            })
            .unwrap_or_default()
    }

    /// Link a program that was loaded [check-only](Self::set_check_only):
    /// the host interfaces it requires and the natives it declares must be
    /// this `Env`'s ([`check_requires`](Self::check_requires),
    /// [`link_program`](Self::link_program)). A load that is not check-only
    /// has already done this.
    pub fn link(&self, pid: ProgramId) -> Result<(), crate::error::LoadError> {
        let Some(program) = self.programs.get(&pid) else {
            return Ok(());
        };
        self.check_requires(program)?;
        self.link_program(program)
    }

    /// Compile for `petal suggest`: the evidence every module's type checker
    /// observed, plus the class table the suggestions are spelled against.
    ///
    /// Separate from the ordinary compile because collecting is pure overhead
    /// for a program that is going to run — see
    /// [`Compiler::collecting_inferences`]. The `Program` is dropped: this
    /// path only ever reads what the front end learned on the way.
    pub fn compile_collecting(
        &self,
        source: &str,
        origin: Option<&std::path::Path>,
    ) -> Result<
        (
            crate::typecheck::infer::Inferences,
            crate::classes::ClassTable,
        ),
        crate::error::LoadError,
    > {
        let (_program, inferences, classes) = self.compile_collecting_program(source, origin)?;
        Ok((inferences, classes))
    }

    /// [`compile_collecting`](Self::compile_collecting), keeping the
    /// `Program` too — for the half of `petal suggest` that reads the IR
    /// (which function a call resolves to) rather than the checker's evidence.
    #[allow(clippy::type_complexity)]
    pub fn compile_collecting_program(
        &self,
        source: &str,
        origin: Option<&std::path::Path>,
    ) -> Result<
        (
            Program,
            crate::typecheck::infer::Inferences,
            crate::classes::ClassTable,
        ),
        crate::error::LoadError,
    > {
        let modules = crate::module::load_modules(
            source,
            origin,
            &self.modules,
            &self.modules.base_implicit_imports,
        )?;
        let (mut program, inferences, classes) = Compiler::new()
            .collecting_inferences()
            .compile_modules_collecting(&modules, ProgramId(0), &self.native_fns)?;
        self.scan_unresolved(&mut program);
        self.check_consts(&mut program);
        program.warnings.extend(crate::migrate::elsif_warnings(source));
        program.warnings.extend(crate::lexer::escape_warnings(source));
        Ok((program, inferences, classes))
    }

    /// Compile source code into a Program without loading it.
    /// Use this to prepare a program for `transfer_state`.
    pub fn compile_program(&self, program_id: ProgramId, source: &str) -> Result<Program, String> {
        self.compile_program_diag(program_id, source, None)
            .map_err(|e| e.to_string())
    }

    /// [`compile_program`](Self::compile_program) /
    /// [`compile_program_at`](Self::compile_program_at) with a *typed* error —
    /// the recompile half of a hot reload, as
    /// [`load_program_diag`](Self::load_program_diag) is of a first load. A
    /// host that shows compile errors structurally (phase, file, line and
    /// column per diagnostic) uses this rather than recompiling through
    /// `load_program_diag` to recover them. `origin` is the entry file's path
    /// when it has one: imports resolve relative to its directory first.
    pub fn compile_program_diag(
        &self,
        program_id: ProgramId,
        source: &str,
        origin: Option<&std::path::Path>,
    ) -> Result<Program, crate::error::LoadError> {
        self.compile_source(program_id, source, origin)
    }

    /// [`compile_program`](Self::compile_program) for source that lives at a
    /// filesystem path: imports resolve relative to `origin`'s directory
    /// first. Hosts hot-reloading a script file should use this.
    pub fn compile_program_at(
        &self,
        program_id: ProgramId,
        source: &str,
        origin: &std::path::Path,
    ) -> Result<Program, String> {
        self.compile_program_diag(program_id, source, Some(origin))
            .map_err(|e| e.to_string())
    }

    /// Load a program from source code
    pub fn load_program(&mut self, source: &str) -> Result<ProgramId, String> {
        self.load_program_diag(source, None)
            .map_err(|e| e.to_string())
    }

    /// [`load_program`](Self::load_program) for source read from a file:
    /// imports resolve relative to `origin`'s directory first.
    pub fn load_program_at(
        &mut self,
        source: &str,
        origin: &std::path::Path,
    ) -> Result<ProgramId, String> {
        self.load_program_diag(source, Some(origin))
            .map_err(|e| e.to_string())
    }

    /// [`load_program`](Self::load_program) with a *typed* error: which phase
    /// of the front end rejected the program, and each diagnostic separately
    /// (see [`crate::error::LoadError`]). The `String`-returning methods above
    /// are this one plus `.to_string()`, so the public facade is unchanged;
    /// only tools that need structure (the CLI's `--json` output) use this.
    pub fn load_program_diag(
        &mut self,
        source: &str,
        origin: Option<&std::path::Path>,
    ) -> Result<ProgramId, crate::error::LoadError> {
        let id = ProgramId(self.next_program_id);
        let program = self.compile_source(id, source, origin)?;
        self.next_program_id += 1;
        // A host may build a variant of a module's enum by its bare tag
        // before the program first runs (a binding, a queued event), so the
        // bare names are known from load on; each run re-installs them from
        // the layout it runs (`EnumTable::sync`).
        let aliases = crate::enum_table::host_aliases(program.enums.keys().map(String::as_str));
        if !aliases.is_empty() {
            self.heap_mut().set_enum_aliases(std::sync::Arc::new(aliases));
        }
        self.programs.insert(id, program);
        Ok(id)
    }

    /// The module manifest of a loaded program: one entry per source file it
    /// was compiled from (entry file first). Hosts use this to answer "does
    /// editing file X invalidate program P?" and to watch every file a
    /// program depends on, not just its entry (see petal-sdl's watcher).
    /// Single-file programs get their one entry with `origin: None` — the
    /// host already knows the entry path it loaded from.
    pub fn module_manifest(&self, program_id: ProgramId) -> Vec<ModuleManifestEntry> {
        let Some(program) = self.programs.get(&program_id) else {
            return Vec::new();
        };
        let hash = |s: &str| {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            s.hash(&mut h);
            h.finish()
        };
        if program.source_map.files.is_empty() {
            return vec![ModuleManifestEntry {
                name: "<entry>".to_string(),
                origin: None,
                content_hash: hash(&program.source),
            }];
        }
        program
            .source_map
            .files
            .iter()
            .map(|f| ModuleManifestEntry {
                name: f.name.clone(),
                origin: f.origin.clone(),
                content_hash: hash(&f.source),
            })
            .collect()
    }

    /// Every file on disk a loaded program was compiled from: `entry` (the
    /// path the host loaded it from, if any) first, then each module in the
    /// [`module_manifest`](Self::module_manifest) that has a filesystem
    /// origin. Deduped by filesystem identity (two spellings of one file
    /// collapse, the first spelling kept). Modules registered in memory
    /// ([`register_module`](Self::register_module), the `std` prelude) and
    /// modules of in-memory or bundled packages (`ui`, `io`, …) have no file
    /// and are not listed. These are the files a hot-reloading host
    /// watches; [`watch_program_sources`](Self::watch_program_sources)
    /// snapshots them.
    pub fn program_source_paths(
        &self,
        program_id: ProgramId,
        entry: Option<&std::path::Path>,
    ) -> Vec<std::path::PathBuf> {
        let origins = self
            .module_manifest(program_id)
            .into_iter()
            .filter_map(|m| m.origin)
            // A module of a package held in memory (bundled: `ui`, `io`, …;
            // or host-registered) carries a path that names no file.
            .filter(|path| !self.modules.is_memory_origin(path));
        crate::source_watch::dedup_paths(entry.map(|p| p.to_path_buf()).into_iter().chain(origins))
    }

    /// A [`SourceWatch`](crate::source_watch::SourceWatch) over
    /// [`program_source_paths`](Self::program_source_paths), stamped now.
    /// Take it right after compiling; poll
    /// [`changed`](crate::source_watch::SourceWatch::changed) to decide when
    /// to recompile; take a fresh one from the new program after a reload.
    pub fn watch_program_sources(
        &self,
        program_id: ProgramId,
        entry: Option<&std::path::Path>,
    ) -> crate::source_watch::SourceWatch {
        crate::source_watch::SourceWatch::with_fs(
            self.program_source_paths(program_id, entry),
            self.source_fs(),
        )
    }

    /// Load a program from its JSON IR form (the shape `show ir --json` emits)
    /// rather than from source. Validates the graph and assigns it a fresh
    /// ProgramId. See `docs/internals/ir-as-target.md`.
    pub fn load_program_ir(&mut self, json: &str) -> Result<ProgramId, String> {
        let mut program = Program::from_json(json)?;
        // Serialized IR does not carry the program's `native fn` links, so
        // they are read back off its calls: every native a `BuiltinCall`
        // names must be registered here, or the load fails before any line
        // runs — the same linking a compile from source does.
        if !self.check_only {
            let mut seen = std::collections::HashSet::new();
            let mut links = Vec::new();
            for term in &program.terms {
                let crate::program::TermOp::BuiltinCall(cid) = term.op else {
                    continue;
                };
                let Some(name) = program.get_string_constant(cid) else {
                    continue;
                };
                if !seen.insert(name) {
                    continue;
                }
                let module = program
                    .source_map
                    .get(term.id)
                    .and_then(|span| program.source_map.file_name_for_span(span))
                    .map(|file| file.trim_end_matches(".ptl"))
                    .unwrap_or(crate::module::INLINE_ENTRY_NAME)
                    .to_string();
                links.push(crate::native_decl::NativeLink {
                    host: name.to_string(),
                    module,
                    signatures: Vec::new(),
                });
            }
            let missing = crate::native_decl::missing_natives_message(
                &links,
                |name| self.native_fns.lookup_name(name).is_some(),
                &[],
            );
            if let Some(message) = missing {
                return Err(message);
            }
        }
        self.scan_unresolved(&mut program);
        self.check_consts(&mut program);
        let id = ProgramId(self.next_program_id);
        self.next_program_id += 1;
        program.id = id;
        self.programs.insert(id, program);
        Ok(id)
    }
}
