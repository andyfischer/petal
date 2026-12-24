//! Intents: edits stated against a document's *output*, and the resolution
//! ladder that turns one into a source edit.
//!
//! An [`Intent`] names an output element by its [`OutputKey`] and says what
//! should hold of it ("`#logo` has `x = 300`"). [`resolve`] finds where in
//! the program that can be made true, trying the most direct strategy first:
//!
//! 1. **Direct literal.** The field's value flows unchanged from one literal
//!    (`x={300}`, `let m = 96` … `x={m}`, a helper called with `x: 300`).
//!    Edit that literal.
//! 2. **Single site.** The field is not written, and the element literal that
//!    built the output built only it (fan-out 1). Add the attribute there,
//!    wherever that literal is.
//!
//! 3. **Shared site, chosen scope.** The literal or site built other outputs
//!    too. The scopes that verify come back as a
//!    [`Resolution::NeedsChoice`]: edit the shared literal (all of them
//!    change), edit the data entry a `map` or `for` read the value from, or
//!    write an override through the host's [`OverrideHook`]. A
//!    [`ScopePolicy`] can pick one instead ([`crate::scope`]).
//! 4. **Solve.** The field is computed: Petal's direct-manipulation solver
//!    finds which numbers of the document to change, holding the fields in
//!    [`ResolveOptions::hold`] ([`crate::solve`]). A value read per item
//!    from a data list is edited in the data first (step 3's data scope).
//! 5. **Concretize.** With the caller's consent
//!    ([`ResolveOptions::concretize`]), the call that made the output is
//!    replaced by the literal of its value, and the intent applied to that
//!    ([`crate::concretize`]).
//! 6. **Refuse with a reason** that names the place to edit by hand, unless
//!    the output was made by a call in the document and the host's
//!    [`OverrideHook`] writes a verified override on that call (a helper
//!    used once has no shared site, so step 3 never asked it):
//!    [`Resolution::Unresolved`] (nothing applies), or
//!    [`Resolution::Refused`] (the edit lands in another file, or does not
//!    do what was asked when run).
//!
//! Every edit is verified by running the edited source: the intent must hold
//! in the new output, and no other output may change (an edit that changes
//! others too is reported as a choice, not made).

use petal::source_map::{FileId, SourceSpan};
use petal::static_expr::StaticExpr;
use petal::static_value::StaticValue;

use std::path::PathBuf;
use std::rc::Rc;

use crate::output_map::{FieldProvenance, LiteralSource, OutputKey, OutputNode, PathSeg, path_string};
use crate::run::{DocumentRun, PROBE, Runner};
use crate::scope::{OverrideHook, OverrideRequest, Scope, ScopePolicy, data_entry, use_site};
use crate::splice::{LiteralEdit, edit_span};

/// What the user wants to be true of the output.
#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    /// Output `target` has `field` (dotted for a field inside a record prop:
    /// `style.fill`) equal to `value`.
    SetField { target: OutputKey, field: String, value: StaticValue },
    /// Output `target` has no `field`.
    RemoveField { target: OutputKey, field: String },
    /// Output `target`'s `field` is written as the expression `expr`
    /// ("`fill` reads `tok.color.ink`"): a reference intent. The expression
    /// is written where the field's value comes from (the literal, the
    /// attribute on the element literal, or a shared site's scope), its
    /// names must be in scope there, and the rerun must show the field
    /// holding the value the expression has at that place.
    SetFieldExpr { target: OutputKey, field: String, expr: StaticExpr },
    /// Output `target`'s text (its text children, with `\n` for each
    /// `<br />`) is `text`, written as literal text between its tags, or in
    /// the string literal or data entry a `{…}` hole among its children
    /// reads it from (which may be in a package's helper).
    SetText { target: OutputKey, text: String },
}

impl Intent {
    pub fn target(&self) -> &OutputKey {
        match self {
            Intent::SetField { target, .. }
            | Intent::RemoveField { target, .. }
            | Intent::SetFieldExpr { target, .. }
            | Intent::SetText { target, .. } => target,
        }
    }

    /// The field the intent is about (`""` for [`Intent::SetText`]).
    pub fn field(&self) -> &str {
        match self {
            Intent::SetField { field, .. } | Intent::RemoveField { field, .. } | Intent::SetFieldExpr { field, .. } => {
                field
            }
            Intent::SetText { .. } => "",
        }
    }

    /// The same intent about output `target`.
    pub fn retarget(&self, target: OutputKey) -> Intent {
        match self.clone() {
            Intent::SetField { field, value, .. } => Intent::SetField { target, field, value },
            Intent::RemoveField { field, .. } => Intent::RemoveField { target, field },
            Intent::SetFieldExpr { field, expr, .. } => Intent::SetFieldExpr { target, field, expr },
            Intent::SetText { text, .. } => Intent::SetText { target, text },
        }
    }
}

/// What an edit writes for an intent that sets something: a value or an
/// expression.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Content<'a> {
    Value(&'a StaticValue),
    Expr(&'a StaticExpr),
}

impl<'a> Content<'a> {
    pub(crate) fn of(intent: &'a Intent) -> Option<Content<'a>> {
        match intent {
            Intent::SetField { value, .. } => Some(Content::Value(value)),
            Intent::SetFieldExpr { expr, .. } => Some(Content::Expr(expr)),
            _ => None,
        }
    }

    pub(crate) fn edit(self, path: &'a str) -> LiteralEdit<'a> {
        match self {
            Content::Value(value) => LiteralEdit::Set { path, value },
            Content::Expr(expr) => LiteralEdit::SetExpr { path, expr },
        }
    }

    pub(crate) fn show(self) -> String {
        match self {
            Content::Value(v) => v.to_source(),
            Content::Expr(e) => e.to_string(),
        }
    }
}

/// A hash of a document's source text, which a [`ResolvedEdit`] carries so
/// that it is only committed onto the source it was resolved against
/// ([`crate::Document::commit`]).
pub fn source_hash(source: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut h);
    h.finish()
}

/// The hash of a document's source and the imported files it is run with
/// ([`crate::Runner::with_files`]): [`source_hash`] when there are none.
pub fn sources_hash(source: &str, files: &[(PathBuf, String)]) -> u64 {
    use std::hash::{Hash, Hasher};
    if files.is_empty() {
        return source_hash(source);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut h);
    files.hash(&mut h);
    h.finish()
}

/// Which rung of the ladder an edit came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Step 1: the literal the field flows from.
    DirectLiteral,
    /// Step 2: the element literal that built the output, in place.
    SingleSite,
    /// Step 3: an edit in a chosen scope (the shared literal, the data
    /// entry, an override).
    Scope(Scope),
    /// Step 4: numbers the direct-manipulation solver chose.
    Solve,
    /// Step 5: the output written out as source, then edited.
    Concretize,
    /// A structural edit of the entries of list or element literals the
    /// outputs are written as ([`crate::structure`]).
    Entries,
    /// A structural edit of the data list a `map` or `for` turns into the
    /// outputs ([`crate::structure`]).
    DataList,
}

/// A verified source edit.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedEdit {
    /// The whole new source.
    pub source: String,
    /// The imported files the edited document runs with, as new text (by
    /// absolute path): the ones the run it was resolved against had, with
    /// the edit's own laid over them. Empty for an edit of the document
    /// alone, against a run of the files on disk. Only written when
    /// [`ResolveOptions::allow_other_files`] is on; a host commits them with
    /// the source ([`crate::DocumentSession::commit_files`]).
    pub files: Vec<(PathBuf, String)>,
    pub step: Step,
    /// The literal that was edited, in the old source.
    pub span: SourceSpan,
    /// What the edit does, for the user ("set `96` on line 1 to `120`").
    pub description: String,
    /// The other outputs (or fields of this one) the edit changes too, as
    /// the rerun saw them: empty for an edit that changes only what was
    /// asked. A solve or an edit of a shared literal may change others.
    pub also_changes: Vec<String>,
    /// The [`sources_hash`] of the source (and files) the edit was resolved against: set
    /// on every edit the resolver returns, so a choice made after the
    /// document changed is refused instead of undoing the change
    /// ([`crate::Document::commit`]). `None` for an edit a host built itself.
    pub base: Option<u64>,
}

impl Resolution {
    /// The resolution with every edit in it stamped with the hash of
    /// `source` (see [`ResolvedEdit::base`]).
    pub fn stamped(self, source: &str) -> Resolution {
        self.stamped_hash(source_hash(source))
    }

    /// [`stamped`](Self::stamped) with the texts `run` was run from (its
    /// source and imported files).
    pub fn stamped_run(self, run: &DocumentRun) -> Resolution {
        self.stamped_hash(sources_hash(&run.source, &run.files))
    }

    fn stamped_hash(self, hash: u64) -> Resolution {
        let base = Some(hash);
        match self {
            Resolution::Edit(e) => Resolution::Edit(ResolvedEdit { base, ..e }),
            Resolution::NeedsChoice { reason, options } => Resolution::NeedsChoice {
                reason,
                options: options
                    .into_iter()
                    .map(|c| Choice { edit: c.edit.map(|e| ResolvedEdit { base, ..e }), ..c })
                    .collect(),
            },
            other => other,
        }
    }
}

/// One way to go on when an intent needs the user's say.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub label: String,
    /// The scope this choice edits in.
    pub scope: Scope,
    /// The edit that makes the intent hold this way, verified to make it
    /// hold (but it changes other outputs too). `None` for a choice the host
    /// carries out some other way.
    pub edit: Option<ResolvedEdit>,
}

/// The outcome of [`resolve`].
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// Apply this edit (it is verified).
    Edit(ResolvedEdit),
    /// The intent already holds; nothing to do.
    AlreadyHolds,
    /// The intent can be satisfied, but only by changing other outputs too,
    /// or in a way the user should pick.
    NeedsChoice { reason: String, options: Vec<Choice> },
    /// No strategy of steps 1 and 2 applies (the value is computed, the
    /// element has no recorded origin).
    Unresolved { reason: String, at: Option<SourceSpan> },
    /// The edit would land outside what may be written, or did not do what
    /// was asked when run.
    Refused { reason: String },
}

/// Limits on where [`resolve`] may write, and how it chooses.
#[derive(Clone)]
pub struct ResolveOptions {
    /// Allow edits outside the document's own file: in an imported module
    /// on disk (`import ../library/kit`), not a package held in memory
    /// ([`DocumentRun::writable`]). The edit's new text for each such file
    /// is in [`ResolvedEdit::files`], verified by running the document with
    /// it. Off by default: such an edit is refused with a reason naming the
    /// file.
    pub allow_other_files: bool,
    /// How a shared site's scope is chosen (step 3): ask (the default), or
    /// take the first verified scope of a list.
    pub scope_policy: ScopePolicy,
    /// The host's way of writing a per-instance override, if it has one.
    pub overrides: Option<Rc<dyn OverrideHook>>,
    /// Solve computed numeric fields with direct manipulation (step 4). On
    /// by default; a solve re-runs the document many times.
    pub solve: bool,
    /// Fields of the target to keep where they are while solving (a drag
    /// along `x` holds `y`).
    pub hold: Vec<String>,
    /// The caller's consent to write the output out as source when nothing
    /// else applies (step 5). Off by default.
    pub concretize: bool,
    /// Write step 5's literal tidied ([`crate::concretize::tidied`]: no
    /// `nil` props or children, whole floats as ints, `<br />` lines) when
    /// the outputs stay the same up to that. Off by default.
    pub concretize_tidy: bool,
}

impl Default for ResolveOptions {
    fn default() -> Self {
        ResolveOptions {
            allow_other_files: false,
            scope_policy: ScopePolicy::Ask,
            overrides: None,
            solve: true,
            hold: Vec::new(),
            concretize: false,
            concretize_tidy: false,
        }
    }
}

impl std::fmt::Debug for ResolveOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolveOptions")
            .field("allow_other_files", &self.allow_other_files)
            .field("scope_policy", &self.scope_policy)
            .field("overrides", &self.overrides.is_some())
            .field("solve", &self.solve)
            .field("hold", &self.hold)
            .field("concretize", &self.concretize)
            .field("concretize_tidy", &self.concretize_tidy)
            .finish()
    }
}

/// Resolve `intent` against `run`, the latest run of `source` with `runner`.
pub fn resolve(runner: &Runner, run: &DocumentRun, intent: &Intent, opts: &ResolveOptions) -> Resolution {
    let runner = &runner.over(run);
    let res = match resolve_in_place(runner, run, intent, opts) {
        res @ (Resolution::Unresolved { .. } | Resolution::Refused { .. }) => {
            last_resort_override(runner, run, intent, opts).unwrap_or(res)
        }
        res => res,
    }
    .stamped_run(run);
    if !opts.concretize || !matches!(res, Resolution::Unresolved { .. }) {
        return res;
    }
    match concretize_and_apply(runner, run, intent, opts) {
        Ok(r) => r,
        Err(why) => match res {
            Resolution::Unresolved { reason, at } => Resolution::Unresolved { reason: format!("{reason}; {why}"), at },
            other => other,
        },
    }
}

/// Step 5 on its own: write the output `intent` names out as source (the
/// caller's consent is calling this), then resolve the intent against the
/// written-out document. The edit returned does both.
pub fn concretize_and_apply(
    runner: &Runner,
    run: &DocumentRun,
    intent: &Intent,
    opts: &ResolveOptions,
) -> Result<Resolution, String> {
    let runner = &runner.over(run);
    let node = run.map.find(intent.target()).ok_or_else(|| format!("the document has no output {}", intent.target()))?;
    let written = crate::concretize::concretize_with(
        runner,
        run,
        node,
        &crate::concretize::ConcretizeOptions { tidy: opts.concretize_tidy },
    )?;
    let after = runner.run(&written.source)?;
    let Some(new_node) = after.map.at_path(&node.path) else {
        return Err("the written-out document lost the output".into());
    };
    let retarget = intent.retarget(new_node.key.clone());
    let inner = ResolveOptions { concretize: false, ..opts.clone() };
    let wrap = |e: ResolvedEdit| ResolvedEdit {
        source: e.source,
        files: e.files,
        step: Step::Concretize,
        span: written.span,
        description: format!("{}, then {}", written.description, e.description),
        also_changes: e.also_changes,
        base: None,
    };
    Ok(match resolve_in_place(runner, &after, &retarget, &inner) {
        Resolution::Edit(e) => Resolution::Edit(wrap(e)),
        Resolution::AlreadyHolds => Resolution::Edit(ResolvedEdit {
            source: written.source,
            files: run.files.clone(),
            step: Step::Concretize,
            span: written.span,
            description: written.description,
            also_changes: Vec::new(),
            base: None,
        }),
        Resolution::NeedsChoice { reason, options } => Resolution::NeedsChoice {
            reason,
            options: options.into_iter().map(|c| Choice { edit: c.edit.map(wrap), ..c }).collect(),
        },
        other => other,
    }
    .stamped_run(run))
}

/// Steps 1 to 4 and 6.
fn resolve_in_place(runner: &Runner, run: &DocumentRun, intent: &Intent, opts: &ResolveOptions) -> Resolution {
    let Some(node) = run.map.find(intent.target()) else {
        return Resolution::Unresolved {
            reason: format!("the document has no output {}", intent.target()),
            at: None,
        };
    };
    if let Intent::SetText { text, .. } = intent {
        return crate::text::set_text(runner, run, node, intent, text, opts);
    }
    let (head, rest) = split_field(intent.field());
    if let Some(r) = already_holds(run, node, intent) {
        return r;
    }
    let tag = &node.tag;
    let Some(site) = &node.site else {
        return Resolution::Unresolved {
            reason: format!("<{tag}> at {} was not built by an element literal, so it has no source to edit", path_string(&node.path)),
            at: None,
        };
    };
    let field = node.field(head);
    match (intent, field.map(|f| &f.provenance)) {
        // Step 1: the literal the value flows from.
        (Intent::SetField { value, .. }, Some(FieldProvenance::Literal(lit))) => {
            if lit.constant.is_some() && !rest.is_empty() {
                return Resolution::Refused {
                    reason: format!(
                        "`{head}` is {} (line {}), which has no field `{}`",
                        lit.constant.as_ref().map(StaticValue::to_source).unwrap_or_default(),
                        lit.span.start.line,
                        rest.trim_start_matches('.')
                    ),
                };
            }
            direct_literal(runner, run, node, intent, lit, LiteralEdit::Set { path: rest, value }, opts)
        }
        (Intent::RemoveField { .. }, Some(FieldProvenance::Literal(lit))) if !rest.is_empty() => {
            if lit.constant.is_some() {
                return Resolution::AlreadyHolds;
            }
            direct_literal(runner, run, node, intent, lit, LiteralEdit::Remove { path: rest }, opts)
        }
        (Intent::SetField { value, .. }, Some(FieldProvenance::Computed { at, reason })) => {
            computed(runner, run, node, intent, value, reason, *at, opts)
        }
        (Intent::RemoveField { .. }, Some(FieldProvenance::Computed { at, reason })) if !rest.is_empty() => {
            Resolution::Unresolved {
                reason: format!("{reason}; edit it by hand"),
                at: *at,
            }
        }
        // Step 2: on the element literal itself. Setting a field it does not
        // write, or removing an attribute.
        (Intent::SetField { value, .. }, None) => {
            let value = nest(rest, value.clone());
            let path = format!(".{head}");
            single_site(runner, run, node, intent, LiteralEdit::Set { path: &path, value: &value }, opts)
        }
        (Intent::RemoveField { .. }, _) => {
            let path = format!(".{head}");
            let _ = site;
            single_site(runner, run, node, intent, LiteralEdit::Remove { path: &path }, opts)
        }
        // A reference: at the literal the value flows from, when it is in
        // the document and the value is that literal's whole (not a part
        // read out of a record or list, which is what a token is: binding
        // the field to another token must not rewrite the first one).
        (Intent::SetFieldExpr { expr, .. }, Some(FieldProvenance::Literal(lit)))
            if (lit.file() == FileId(0) || opts.allow_other_files && run.writable(lit.file()).is_some())
                && lit.within.is_none() =>
        {
            if lit.constant.is_some() && !rest.is_empty() {
                return Resolution::Refused {
                    reason: format!(
                        "`{head}` is {} (line {}), which has no field `{}`",
                        lit.constant.as_ref().map(StaticValue::to_source).unwrap_or_default(),
                        lit.span.start.line,
                        rest.trim_start_matches('.')
                    ),
                };
            }
            match direct_literal(runner, run, node, intent, lit, LiteralEdit::SetExpr { path: rest, expr }, opts) {
                // Not in scope there (a parameter of the element's helper,
                // say): on the element literal instead.
                refused @ Resolution::Refused { .. } if rest.is_empty() => {
                    let path = format!(".{head}");
                    match single_site(runner, run, node, intent, LiteralEdit::SetExpr { path: &path, expr }, opts) {
                        Resolution::Refused { .. } => refused,
                        other => other,
                    }
                }
                other => other,
            }
        }
        // Not written, computed, or read out of a token: the attribute on
        // the element literal is what reads it, so that is where the
        // expression goes, unless the value is read per item from a data
        // list, whose entry then takes it (only this output changes).
        (Intent::SetFieldExpr { expr, .. }, prov) => {
            if let Some(FieldProvenance::Computed { .. }) = prov
                && let Ok(entry) = data_entry(run, node, head)
                && let Ok(DataEdit::Edit(e)) = data_edit(runner, run, node, intent, &entry, rest, Content::Expr(expr), opts)
                && e.also_changes.is_empty()
            {
                return Resolution::Edit(e);
            }
            if prov.is_some() && !rest.is_empty() {
                let why = match prov {
                    Some(FieldProvenance::Computed { reason, .. }) => reason.clone(),
                    _ => format!("`{head}` is read from another file"),
                };
                return Resolution::Unresolved {
                    reason: format!(
                        "{why}, so `{}` inside it cannot be written on its own; set the whole `{head}` instead",
                        rest.trim_start_matches('.')
                    ),
                    at: None,
                };
            }
            let expr = nest_expr(rest, expr.clone());
            let path = format!(".{head}");
            single_site(runner, run, node, intent, LiteralEdit::SetExpr { path: &path, expr: &expr }, opts)
        }
        (Intent::SetText { .. }, _) => unreachable!("handled above"),
    }
}

/// `expr` under the record path `rest` (`.a.b`): `{a: {b: expr}}`.
fn nest_expr(rest: &str, expr: StaticExpr) -> StaticExpr {
    rest.split('.')
        .filter(|s| !s.is_empty())
        .rev()
        .fold(expr, |e, k| StaticExpr::Record(vec![(k.to_string(), e)]))
}

/// A computed field: the data entry it was read from (step 3's data scope,
/// which changes only this output), then a solve (step 4), else a reason.
#[allow(clippy::too_many_arguments)]
fn computed(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    value: &StaticValue,
    reason: &str,
    at: Option<SourceSpan>,
    opts: &ResolveOptions,
) -> Resolution {
    let mut why = vec![reason.to_string()];
    let (head, rest) = split_field(intent.field());
    if let Some(r) = edit_data(runner, run, node, intent, head, rest, value, opts) {
        match r {
            Ok(res) => return res,
            Err(e) => why.push(e),
        }
    }
    // A value the program chose among literals (an `if`'s arm, a list
    // entry read at a computed index): the literal it holds.
    // A number that changes other outputs too is left to the solver below,
    // which says what else moves.
    match computed_candidates(runner, run, node, intent, head, rest, Content::Value(value), opts) {
        Some(r @ Resolution::Edit(_)) => return r,
        Some(r) if !opts.solve || crate::solve::number(value).is_none() => return r,
        _ => {}
    }
    if opts.solve {
        match crate::solve::number(value) {
            None => why.push(format!("{} is not a number, so it cannot be solved for", value.to_source())),
            Some(target) => {
                match crate::solve::solve_field(runner, run, node, intent.field(), target, &opts.hold, opts.allow_other_files) {
                    Ok(s) => {
                        let edit = ResolvedEdit {
                            source: s.source,
                            files: s.files,
                            step: Step::Solve,
                            span: s.span,
                            description: s.description,
                            also_changes: Vec::new(),
                            base: None,
                        };
                        let others = match verify(&runner.with_files(&edit.files), run, node, intent, &edit.source) {
                            Verified::Holds { others } => others,
                            Verified::Fails(f) => {
                                return Resolution::Refused {
                                    reason: format!("the solver's edit ({}) fails: {f}", edit.description),
                                };
                            }
                        };
                        let edit = ResolvedEdit { also_changes: others, ..edit };
                        if edit.also_changes.is_empty() {
                            return Resolution::Edit(edit);
                        }
                        // It changes other outputs too: when the host can
                        // write an override for this one alone, that is a
                        // choice.
                        let more = other_scopes(runner, run, node, intent, opts);
                        if more.is_empty() {
                            return Resolution::Edit(edit);
                        }
                        let reason = format!("solving moves {} too", edit.also_changes.join(", "));
                        let mut options =
                            vec![Choice { label: "Change them all".into(), scope: Scope::EditShared, edit: Some(edit) }];
                        options.extend(more);
                        return choose(reason, options, &opts.scope_policy);
                    }
                    Err(e) => why.push(e),
                }
            }
        }
    }
    let place = at.map(|s| format!(" on line {}", s.start.line)).unwrap_or_default();
    Resolution::Unresolved { reason: format!("{}; edit it by hand{place}", why.join("; ")), at }
}

/// A computed value that equals a literal the program may have read it from
/// ([`crate::trace::candidates`]: an `if`'s arm, a `??`'s side, an entry of
/// a list read at a computed index, an item a `map` callback reads): edit
/// each candidate literal in turn with `content` (at `rest` inside it) and
/// take the first edit the rerun shows makes the intent hold, changing
/// nothing else; one that changes others too is offered as a choice when
/// no candidate does better. `None` when no candidate verifies.
#[allow(clippy::too_many_arguments)]
pub(crate) fn candidate_edit(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    start: petal::program::TermId,
    current: &StaticValue,
    content: Content<'_>,
    rest: &str,
    opts: &ResolveOptions,
) -> Option<Resolution> {
    let mut shared: Option<(ResolvedEdit, Vec<String>, String)> = None;
    for c in crate::trace::candidates(run, node, start, current) {
        if file_check(run, c.span.file, "", opts).is_some() {
            continue;
        }
        let Some(file_text) = run.text(c.span.file) else { continue };
        let text = literal_text(run, &c.span);
        let what = format!("`{text}` {}", place(run, &c.span));
        let apply = |e: LiteralEdit<'_>| edit_span(file_text, &c.span, e);
        let edit = content.edit(rest);
        let Ok(((source, files), Verified::Holds { others })) =
            edit_and_verify(runner, run, node, intent, edit, c.span.file, &apply, &what)
        else {
            continue;
        };
        let description = describe_edit(edit, &format!("`{text}`"), &place(run, &c.span));
        let e = ResolvedEdit { source, files, step: Step::DirectLiteral, span: c.span, description, also_changes: Vec::new(), base: None };
        if others.is_empty() {
            return Some(Resolution::Edit(e));
        }
        if shared.is_none() {
            shared = Some((e, others, what));
        }
    }
    let (e, others, what) = shared?;
    Some(finish_verified(runner, run, node, intent, e, Verified::Holds { others }, 1, &what, opts))
}

/// [`candidate_edit`] for field `head` of `node`, written at `rest`
/// inside it: from the term the element literal reads the field with, and
/// the value the field has now.
#[allow(clippy::too_many_arguments)]
fn computed_candidates(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    head: &str,
    rest: &str,
    content: Content<'_>,
    opts: &ResolveOptions,
) -> Option<Resolution> {
    let program = run.program();
    let origin = run.env.element_origin(node.element)?;
    let term = petal::provenance::element_prop_term(program, origin.term, head)?;
    let el = run.observed_node(node);
    let current = field_of(&el, head)?.clone();
    candidate_edit(runner, run, node, intent, term, &current, content, rest, opts)
}

/// Step 3's data scope: the entry of the data list the field was read from.
/// `None` when the field is not read from one; `Some(Err)` says why the
/// entry could not be edited.
#[allow(clippy::too_many_arguments)]
fn edit_data(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    head: &str,
    rest: &str,
    value: &StaticValue,
    opts: &ResolveOptions,
) -> Option<Result<Resolution, String>> {
    let entry = data_entry(run, node, head).ok()?;
    let edit = match data_edit(runner, run, node, intent, &entry, rest, Content::Value(value), opts) {
        Ok(e) => e,
        Err(e) => return Some(Err(e)),
    };
    Some(Ok(match edit {
        DataEdit::Refused(r) => r,
        DataEdit::Edit(e) if e.also_changes.is_empty() => Resolution::Edit(e),
        DataEdit::Edit(e) => Resolution::NeedsChoice {
            reason: format!("changing {} also changes {}", e.description, e.also_changes.join(", ")),
            options: vec![Choice { label: "Change the data entry".into(), scope: Scope::EditData, edit: Some(e) }],
        },
    }))
}

pub(crate) enum DataEdit {
    Edit(ResolvedEdit),
    Refused(Resolution),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn data_edit(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    entry: &crate::scope::DataEntry,
    rest: &str,
    content: Content<'_>,
    opts: &ResolveOptions,
) -> Result<DataEdit, String> {
    let line = entry.span.start.line;
    if let Some(r) = file_check(run, entry.span.file, &format!("the data `{}`", entry.path.trim_start_matches('.')), opts) {
        return Ok(DataEdit::Refused(r));
    }
    let path = format!("{}{rest}", entry.path);
    let what = format!("the data entry `{path}` on line {line}");
    let text = run.text(entry.span.file).ok_or("the data's file is not in the program")?;
    let apply = |e: LiteralEdit<'_>| edit_span(text, &entry.span, e);
    let ((source, files), verified) = edit_and_verify(runner, run, node, intent, content.edit(&path), entry.span.file, &apply, &what)
        .map_err(|e| format!("could not edit {what}: {e}"))?;
    let description = format!("set {what} to `{}`", content.show());
    match verified {
        Verified::Fails(f) => Err(format!("editing {what} does not work: {f}")),
        Verified::Holds { others } => Ok(DataEdit::Edit(ResolvedEdit {
            source,
            files,
            step: Step::Scope(Scope::EditData),
            span: entry.span,
            description,
            also_changes: others,
            base: None,
        })),
    }
}

/// Apply `edit` with `apply` and verify it. An expression is verified with
/// a probe: the same edit with the expression wrapped in [`PROBE`], so the
/// value it has where it is written is read, and the rerun's field must be
/// that value. `what` names the place for a refusal.
///
/// `apply` gives file `file` of the program its new text (the document's
/// source for file 0, an imported module's text for another): the edit is
/// verified by running the document with it, and comes back as the
/// document's new source and the imported files laid over disk
/// ([`DocumentRun::change`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_and_verify(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    edit: LiteralEdit<'_>,
    file: FileId,
    apply: &dyn Fn(LiteralEdit<'_>) -> Result<String, String>,
    what: &str,
) -> Result<((String, crate::run::Files), Verified), String> {
    let (source, files) = run.change(file, apply(edit)?)?;
    let with = runner.with_files(&files);
    let verified = match edit {
        LiteralEdit::SetExpr { path, expr } => {
            let probe = probed(expr);
            let probe_change = apply(LiteralEdit::SetExpr { path, expr: &probe }).and_then(|t| {
                // A module declares the probe native itself to call it.
                let t = if file == FileId(0) { t } else { format!("{t}\nnative fn {PROBE}(v)\n") };
                run.change(file, t)
            });
            let at_top = file == FileId(0);
            match verify_expr_in(&with, run, node, intent, &source, probe_change, at_top) {
                Verified::Fails(f) => Verified::Fails(format!("{f} (written at {what})")),
                ok => ok,
            }
        }
        _ => verify(&with, run, node, intent, &source),
    };
    Ok(((source, files), verified))
}

/// `expr` wrapped in a call of the probe native.
fn probed(expr: &StaticExpr) -> StaticExpr {
    StaticExpr::Call { callee: Box::new(StaticExpr::Name(PROBE.into())), args: vec![expr.clone()], named: Vec::new() }
}

/// Verify a [`Intent::SetFieldExpr`] edit: run `probe_source` (the edit with
/// the expression probed) for the values the expression has where it is
/// written, then check the rerun of `new_source` has the field equal to one
/// of them (the one this output read, for a site that runs more than once).
fn verify_expr(
    runner: &Runner,
    before: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    new_source: &str,
    probe_source: Result<String, String>,
) -> Verified {
    let probe = probe_source.map(|p| (p, runner.files().to_vec()));
    verify_expr_in(runner, before, node, intent, new_source, probe, true)
}

/// [`verify_expr`] with the probed edit as texts (the document's source and
/// the imported files), and whether to check the expression against its
/// value at the top of the document (not for one written in a module,
/// whose top-level names are its own).
fn verify_expr_in(
    runner: &Runner,
    before: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    new_source: &str,
    probe: Result<(String, crate::run::Files), String>,
    at_top: bool,
) -> Verified {
    let Intent::SetFieldExpr { target, field, expr } = intent else {
        return verify(runner, before, node, intent, new_source);
    };
    let values = match probe.and_then(|(p, files)| runner.with_files(&files).probe(&p)) {
        Ok(v) => v,
        Err(e) => return Verified::Fails(not_in_scope(&e).unwrap_or_else(|| format!("the edited document does not run: {e}"))),
    };
    let mut distinct: Vec<StaticValue> = Vec::new();
    for v in values {
        if !distinct.iter().any(|d| same(d, &v)) {
            distinct.push(v);
        }
    }
    if distinct.is_empty() {
        return Verified::Fails(format!("`{expr}` is never evaluated where it is written"));
    }
    // A name bound at the top of the document that something else (a
    // parameter, a local) shadows where the expression is written: the
    // compiler takes it, but it reads another value there. When the
    // expression has a value at the end of the document, every value it has
    // where it is written must be that one.
    if at_top
        && let Ok(top) = runner.probe(&format!("{new_source}\n{}\n", probed(expr)))
        && let Some(top) = top.last()
        && let Some(other) = distinct.iter().find(|v| !same(v, top))
    {
        return Verified::Fails(format!(
            "`{expr}` means something else where it is written ({}) than at the top of the document ({}): \
             a name in it is bound differently there; nothing was changed",
            other.to_source(),
            top.to_source()
        ));
    }
    let mut last = None;
    for v in distinct.into_iter().take(4) {
        let as_value = Intent::SetField { target: target.clone(), field: field.clone(), value: v };
        match verify(runner, before, node, &as_value, new_source) {
            Verified::Holds { others } => return Verified::Holds { others },
            Verified::Fails(f) => last = Some(f),
        }
    }
    Verified::Fails(last.unwrap_or_default())
}

/// A load error that says a name is not bound, as a reason.
fn not_in_scope(error: &str) -> Option<String> {
    let name = if let Some(rest) = error.split("undefined variable `").nth(1) {
        rest.split('`').next()?
    } else {
        let rest = error.split("Undefined variable: ").nth(1)?;
        rest.split(|c: char| !(c.is_alphanumeric() || c == '_')).next()?
    };
    Some(format!("`{name}` is not in scope where the expression is written; nothing was changed"))
}

/// `style.fill` → (`style`, `.fill`).
fn split_field(field: &str) -> (&str, &str) {
    match field.find('.') {
        Some(i) => (&field[..i], &field[i..]),
        None => (field, ""),
    }
}

/// `value` under the record path `rest` (`.a.b`): `{a: {b: value}}`.
fn nest(rest: &str, value: StaticValue) -> StaticValue {
    rest.split('.')
        .filter(|s| !s.is_empty())
        .rev()
        .fold(value, |v, k| StaticValue::Record(vec![(k.to_string(), v)]))
}

fn already_holds(run: &DocumentRun, node: &OutputNode, intent: &Intent) -> Option<Resolution> {
    let el = run.observed_node(node);
    let current = field_of(&el, intent.field());
    let holds = match intent {
        Intent::SetField { value, .. } => current.is_some_and(|c| same(c, value)),
        Intent::RemoveField { .. } => current.is_none(),
        Intent::SetFieldExpr { field, expr, .. } => crate::text::written_as(run, node, field, expr),
        Intent::SetText { text, .. } => text_of(&el).as_deref() == Some(text.as_str()),
    };
    holds.then_some(Resolution::AlreadyHolds)
}

/// `None` when an edit may be written in file `file`: the document's own,
/// or (with [`ResolveOptions::allow_other_files`]) an imported module on
/// disk. Otherwise the refusal, naming the file.
pub(crate) fn file_check(run: &DocumentRun, file: FileId, what: &str, opts: &ResolveOptions) -> Option<Resolution> {
    if file == FileId(0) || opts.allow_other_files && run.writable(file).is_some() {
        return None;
    }
    let name = run.file_label(file);
    let reason = if opts.allow_other_files {
        format!("{what} is written in {name}, a package this document can't write; edit it there by hand")
    } else {
        format!("{what} is written in {name}, not in this document; edit it there by hand")
    };
    Some(Resolution::Refused { reason })
}

fn literal_text(run: &DocumentRun, span: &SourceSpan) -> String {
    let t = petal::provenance::span_text(run.program(), span).unwrap_or_default();
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 40 { format!("{}…", t.chars().take(40).collect::<String>()) } else { t }
}

fn direct_literal(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    lit: &LiteralSource,
    edit: LiteralEdit<'_>,
    opts: &ResolveOptions,
) -> Resolution {
    let text = literal_text(run, &lit.span);
    let field = intent.field();
    if let Some(r) = file_check(run, lit.file(), &format!("`{field}`'s value `{text}`"), opts) {
        return r;
    }
    let what = format!("`{text}` {}", place(run, &lit.span));
    let (head, _) = split_field(field);
    let bare = is_bare_attribute(run, lit, head);
    let Some(file_text) = run.text(lit.file()) else {
        return Resolution::Refused { reason: format!("{what} is in a file the program doesn't hold") };
    };
    let apply = |e: LiteralEdit<'_>| {
        if bare {
            bare_attribute_edit(file_text, &lit.span, head, e)
        } else {
            edit_span(file_text, &lit.span, e)
        }
    };
    let ((source, files), verified) = match edit_and_verify(runner, run, node, intent, edit, lit.file(), &apply, &what) {
        Ok(s) => s,
        Err(e) => return Resolution::Refused { reason: format!("could not edit `{text}` on line {}: {e}", lit.span.start.line) },
    };
    let description = describe_edit(edit, &format!("`{text}`"), &place(run, &lit.span));
    let edit = ResolvedEdit { source, files, step: Step::DirectLiteral, span: lit.span, description, also_changes: Vec::new(), base: None };
    finish_verified(runner, run, node, intent, edit, verified, lit.shared, &what, opts)
}

/// Whether `lit`, the literal field `head` flows from, is a bare attribute
/// (`<text box_lines>`): its span is the attribute's name, which stands for
/// `true`, so an edit writes `name={value}` in its place, not the value over
/// the name.
fn is_bare_attribute(run: &DocumentRun, lit: &LiteralSource, head: &str) -> bool {
    let Some(text) = run.text(lit.file()) else { return false };
    lit.within.is_none()
        && head != "true"
        && lit.constant == Some(StaticValue::Bool(true))
        && crate::splice::byte_range(text, &lit.span).is_some_and(|r| text[r] == *head)
}

/// "on line 3", or "on line 29 of ../kit.ptl" for a span in an imported
/// file: where an edit's description says it was made.
pub(crate) fn place(run: &DocumentRun, span: &SourceSpan) -> String {
    if span.file == FileId(0) {
        format!("on line {}", span.start.line)
    } else {
        format!("on line {} of {}", span.start.line, run.file_label(span.file))
    }
}

/// `edit` to the bare attribute `name` written at `span`: the attribute
/// written out as `name={value}` (or `name={expr}`).
fn bare_attribute_edit(source: &str, span: &SourceSpan, name: &str, edit: LiteralEdit<'_>) -> Result<String, String> {
    let range = crate::splice::byte_range(source, span).ok_or("the attribute's position is outside the source")?;
    let value = match edit {
        LiteralEdit::Set { path: "", value } => value.to_source(),
        LiteralEdit::SetExpr { path: "", expr } => expr.to_string(),
        _ => return Err(format!("`{name}` is written as a bare attribute, which has no fields")),
    };
    Ok(format!("{}{name}={{{value}}}{}", &source[..range.start], &source[range.end..]))
}

/// "set `x` on <rect> (line 3) to `40`", for the user.
pub(crate) fn describe_edit(edit: LiteralEdit<'_>, on: &str, at: &str) -> String {
    match edit {
        LiteralEdit::Set { path: "", value } => format!("set {on} {at} to `{}`", value.to_source()),
        LiteralEdit::Set { path, value } => {
            format!("set `{}` of {on} {at} to `{}`", path.trim_start_matches('.'), value.to_source())
        }
        LiteralEdit::SetExpr { path: "", expr } => format!("write `{expr}` for {on} {at}"),
        LiteralEdit::SetExpr { path, expr } => format!("write `{}` = `{expr}` on {on} {at}", path.trim_start_matches('.')),
        LiteralEdit::Remove { path } => format!("remove `{}` from {on} {at}", path.trim_start_matches('.')),
        LiteralEdit::SetChildren { children, .. } => {
            let text: String = children.iter().filter_map(|c| match c {
                StaticValue::Str(s) => Some(s.as_str()),
                c if is_line_break(c) => Some("\\n"),
                _ => None,
            }).collect();
            format!("set the text of {on} {at} to \"{text}\"")
        }
    }
}

fn single_site(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    edit: LiteralEdit<'_>,
    opts: &ResolveOptions,
) -> Resolution {
    let site = node.site.as_ref().expect("checked by resolve");
    let tag = &node.tag;
    let Some(span) = site.span else {
        return Resolution::Unresolved { reason: format!("<{tag}>'s element literal has no source position"), at: None };
    };
    if let Some(r) = file_check(run, span.file, &format!("<{tag}>"), opts) {
        return r;
    }
    let what = format!("<{tag}> {}", place(run, &span));
    let Some(file_text) = run.text(span.file) else {
        return Resolution::Refused { reason: format!("{what} is in a file the program doesn't hold") };
    };
    let apply = |e: LiteralEdit<'_>| edit_span(file_text, &span, e);
    let ((source, files), verified) = match edit_and_verify(runner, run, node, intent, edit, span.file, &apply, &what) {
        Ok(s) => s,
        Err(e) => return Resolution::Refused { reason: format!("could not edit {what}: {e}") },
    };
    let at = if span.file == FileId(0) { format!("(line {})", span.start.line) } else { format!("({})", place(run, &span)) };
    let description = describe_edit(edit, &format!("<{tag}>"), &at);
    let edit = ResolvedEdit { source, files, step: Step::SingleSite, span, description, also_changes: Vec::new(), base: None };
    finish_verified(runner, run, node, intent, edit, verified, site.fan_out, &what, opts)
}

/// Verify `edit`, and turn it into a resolution: the edit, a choice when it
/// (statically or by rerun) changes other outputs, or a refusal.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish_verified(
    runner: &Runner,
    run: &DocumentRun,
    node: &OutputNode,
    intent: &Intent,
    edit: ResolvedEdit,
    verified: Verified,
    shared: usize,
    what: &str,
    opts: &ResolveOptions,
) -> Resolution {
    match verified {
        Verified::Fails(reason) => Resolution::Refused { reason },
        Verified::Holds { others } if shared > 1 || !others.is_empty() => {
            let reason = if shared > 1 {
                format!("{what} makes {shared} outputs, so changing it changes all of them")
            } else {
                format!("changing {what} also changes {}", others.join(", "))
            };
            let label = if shared > 1 { format!("Change all {shared}") } else { "Change them all".to_string() };
            let shared_edit = ResolvedEdit { step: Step::Scope(Scope::EditShared), also_changes: others, ..edit };
            let mut options = vec![Choice { label, scope: Scope::EditShared, edit: Some(shared_edit) }];
            options.extend(other_scopes(runner, run, node, intent, opts));
            choose(reason, options, &opts.scope_policy)
        }
        Verified::Holds { .. } => Resolution::Edit(edit),
    }
}

/// The scopes besides editing the shared site that make `intent` hold:
/// the data entry, and the host's override.
fn other_scopes(runner: &Runner, run: &DocumentRun, node: &OutputNode, intent: &Intent, opts: &ResolveOptions) -> Vec<Choice> {
    let mut out = Vec::new();
    let (head, rest) = split_field(intent.field());
    let data = match intent {
        Intent::SetText { .. } => crate::text::text_data_edit(runner, run, node, intent, opts),
        _ => match (Content::of(intent), data_entry(run, node, head)) {
            (Some(content), Ok(entry)) => data_edit(runner, run, node, intent, &entry, rest, content, opts).ok(),
            _ => None,
        },
    };
    if let Some(DataEdit::Edit(e)) = data {
        out.push(Choice { label: "Change only this one's data".into(), scope: Scope::EditData, edit: Some(e) });
    }
    if let Some(hook) = &opts.overrides {
        let req = OverrideRequest { run, node, intent, use_site: use_site(run, node) };
        if let Some(Ok(o)) = hook.write_override(&req)
            && let Verified::Holds { others } =
                hook.verify(runner, &req, &o).unwrap_or_else(|| verify(runner, run, node, intent, &o.source))
        {
            let edit = ResolvedEdit {
                source: o.source,
                files: run.files.clone(),
                step: Step::Scope(Scope::Override),
                span: o.span,
                description: o.description,
                also_changes: others,
                base: None,
            };
            out.push(Choice { label: "Override this one".into(), scope: Scope::Override, edit: Some(edit) });
        }
    }
    out
}

/// The end of the ladder, before refusing: an output a call in the document
/// made (a helper used once, say, whose field is computed or defaulted in a
/// package) can still take the host's override on that call. Verified like
/// any other edit; only an override that changes no other output is taken.
fn last_resort_override(runner: &Runner, run: &DocumentRun, intent: &Intent, opts: &ResolveOptions) -> Option<Resolution> {
    let hook = opts.overrides.as_ref()?;
    let node = run.map.find(intent.target())?;
    let site = use_site(run, node)?;
    let req = OverrideRequest { run, node, intent, use_site: Some(site) };
    let o = hook.write_override(&req)?.ok()?;
    let verified = hook.verify(runner, &req, &o).unwrap_or_else(|| verify(runner, run, node, intent, &o.source));
    match verified {
        Verified::Holds { others } if others.is_empty() => Some(Resolution::Edit(ResolvedEdit {
            source: o.source,
            files: run.files.clone(),
            step: Step::Scope(Scope::Override),
            span: o.span,
            description: o.description,
            also_changes: Vec::new(),
            base: None,
        })),
        _ => None,
    }
}

/// Apply `policy` to the verified `options`.
fn choose(reason: String, options: Vec<Choice>, policy: &ScopePolicy) -> Resolution {
    if let ScopePolicy::Prefer(order) = policy {
        for scope in order {
            let pick = options.iter().find(|c| {
                c.scope == *scope
                    && c.edit.as_ref().is_some_and(|e| *scope == Scope::EditShared || e.also_changes.is_empty())
            });
            if let Some(Choice { edit: Some(e), .. }) = pick {
                return Resolution::Edit(e.clone());
            }
        }
    }
    Resolution::NeedsChoice { reason, options }
}

/// The outcome of re-running an edited source.
#[derive(Debug, Clone, PartialEq)]
pub enum Verified {
    /// The intent holds in the new output. `others` lists the other outputs
    /// that changed too (empty when none did).
    Holds { others: Vec<String> },
    /// It does not hold, or the edited source does not run; why.
    Fails(String),
}

/// Run `new_source` and check that `intent` holds of the output `node` of
/// `before` names, and which other outputs changed.
///
/// An [`Intent::SetFieldExpr`] is checked against the value its expression
/// has at the end of the edited document (so only an expression of
/// top-level names can be verified this way; the resolver probes it where
/// it is written instead).
pub fn verify(runner: &Runner, before: &DocumentRun, node: &OutputNode, intent: &Intent, new_source: &str) -> Verified {
    if let Intent::SetFieldExpr { expr, .. } = intent {
        let probe = format!("{new_source}\n{}\n", probed(expr));
        return verify_expr(runner, before, node, intent, new_source, Ok(probe));
    }
    let after = match runner.run(new_source) {
        Ok(a) => a,
        Err(e) => return Verified::Fails(format!("the edited document does not run: {e}")),
    };
    // Setting `id` renames the output.
    let key = match intent {
        Intent::SetField { field, value, .. } if field == "id" => match value {
            StaticValue::Str(s) => OutputKey::Id(s.clone()),
            StaticValue::Int(n) => OutputKey::Id(n.to_string()),
            _ => OutputKey::Path(node.path.clone()),
        },
        Intent::RemoveField { field, .. } if field == "id" => OutputKey::Path(node.path.clone()),
        _ => node.key.clone(),
    };
    let Some(new_node) = after.map.find(&key) else {
        return Verified::Fails(format!("the edited document no longer has the output {key}"));
    };
    let el = after.observed_node(new_node);
    if let Intent::SetText { text, .. } = intent {
        let got = text_of(&el);
        if got.as_deref() != Some(text.as_str()) {
            let got = got.map_or_else(|| "not text".to_string(), |t| format!("\"{t}\""));
            return Verified::Fails(format!("after the edit <{}>'s text is {got}, not \"{text}\"; nothing was changed", node.tag));
        }
        return Verified::Holds { others: changed_others(before, &after, node, &key, intent) };
    }
    let got = field_of(&el, intent.field());
    let ok = match intent {
        Intent::SetField { value, .. } => got.is_some_and(|g| same(g, value)),
        Intent::RemoveField { .. } => got.is_none(),
        Intent::SetFieldExpr { .. } | Intent::SetText { .. } => unreachable!("handled above"),
    };
    if !ok {
        let got = got.map(StaticValue::to_source).unwrap_or_else(|| "no value".into());
        let want = match intent {
            Intent::SetField { value, .. } => value.to_source(),
            _ => "no value".into(),
        };
        return Verified::Fails(format!(
            "after the edit <{}>'s `{}` is {got}, not {want}; nothing was changed",
            node.tag,
            intent.field()
        ));
    }
    Verified::Holds { others: changed_others(before, &after, node, &key, intent) }
}

/// The outputs other than `node` whose value differs between the runs,
/// described for the user, or a general note when the result changed in a
/// way no element accounts for.
fn changed_others(
    before: &DocumentRun,
    after: &DocumentRun,
    node: &OutputNode,
    new_key: &OutputKey,
    intent: &Intent,
) -> Vec<String> {
    let mut out = Vec::new();
    // The target's other fields (found by its key after the edit, which an
    // `id` edit changes).
    if let (Some(mut want), Some(m)) = (shallow(before, node), after.map.find(new_key)) {
        apply_intent(&mut want, intent);
        if let (StaticValue::Element { props: p1, .. }, Some(StaticValue::Element { props: p2, .. })) =
            (&want, shallow(after, m))
        {
            for (k, v) in p1 {
                let other = p2.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v);
                if !other.is_some_and(|o| same(o, v)) {
                    out.push(format!("`{k}` of the same <{}>", node.tag));
                }
            }
        }
    }
    for n in &before.map.nodes {
        if n.key == node.key || n.path == node.path || before.is_derived(&n.path) {
            continue;
        }
        // The target's own `<br />`s are its text, which the intent sets.
        if matches!(intent, Intent::SetText { .. }) && n.tag == "br" && n.path.starts_with(&node.path) {
            continue;
        }
        let Some(m) = after.map.find(&n.key) else {
            out.push(format!("<{}> {}", n.tag, n.key));
            continue;
        };
        if let (Some(a), Some(b)) = (shallow(before, n), shallow(after, m))
            && !same(&a, &b)
        {
            out.push(format!("<{}> {}", n.tag, n.key));
        }
    }
    if out.is_empty() {
        // Anything outside the elements (a project record, text).
        let (mut want, mut got) = (before.compared_outputs(), after.compared_outputs());
        if let Some(el) = node_at_mut(&mut want, &node.path) {
            apply_intent(el, intent);
            if matches!(intent, Intent::SetText { .. }) {
                text_as_lines(el);
            }
        }
        // The target's text was verified; a line break in it is written as
        // `<br />` or as `\n` in the string a hole reads, which read alike.
        if matches!(intent, Intent::SetText { .. })
            && let Some(m) = after.map.find(new_key)
            && let Some(el) = node_at_mut(&mut got, &m.path)
        {
            text_as_lines(el);
        }
        if want.len() != got.len() || want.iter().zip(&got).any(|(a, b)| !same(a, b)) {
            out.push("other values in the result".into());
        }
    }
    out
}

/// An element node's own value: its tag, props and text, without its child
/// elements (they are nodes of their own).
fn shallow(run: &DocumentRun, n: &OutputNode) -> Option<StaticValue> {
    match run.observed_node(n) {
        StaticValue::Element { tag, props, children } => Some(StaticValue::Element {
            tag,
            props: props.into_iter().filter(|(_, v)| !holds_element(v)).collect(),
            children: children.into_iter().filter(|c| !holds_element(c)).collect(),
        }),
        _ => None,
    }
}

/// Element value `el` with its text, when it has only text, as a run per
/// line and `<br />` between them.
fn text_as_lines(el: &mut StaticValue) {
    if let Some(t) = text_of(el)
        && let StaticValue::Element { children, .. } = el
    {
        *children = crate::text::text_children(&t);
    }
}

/// Whether `v` is a line break, `<br />`.
pub(crate) fn is_line_break(v: &StaticValue) -> bool {
    matches!(v, StaticValue::Element { tag, props, children } if tag == "br" && props.is_empty() && children.is_empty())
}

fn holds_element(v: &StaticValue) -> bool {
    match v {
        StaticValue::Element { .. } => true,
        StaticValue::List(xs) => xs.iter().any(holds_element),
        StaticValue::Record(fs) => fs.iter().any(|(_, v)| holds_element(v)),
        _ => false,
    }
}

fn node_at_mut<'a>(outputs: &'a mut [StaticValue], path: &[PathSeg]) -> Option<&'a mut StaticValue> {
    let (PathSeg::Index(first), rest) = path.split_first()? else { return None };
    let mut cur = outputs.get_mut(*first)?;
    for seg in rest {
        cur = match (seg, cur) {
            (PathSeg::Index(i), StaticValue::List(xs)) => xs.get_mut(*i)?,
            (PathSeg::Field(k), StaticValue::Record(fs)) => fs.iter_mut().rev().find(|(n, _)| n == k).map(|(_, v)| v)?,
            (PathSeg::Prop(k), StaticValue::Element { props, .. }) => {
                props.iter_mut().rev().find(|(n, _)| n == k).map(|(_, v)| v)?
            }
            (PathSeg::Child(i), StaticValue::Element { children, .. }) => children.get_mut(*i)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// Make `intent` hold of the element value `el`. (A
/// [`Intent::SetFieldExpr`] is verified as the [`Intent::SetField`] of its
/// value, so it never reaches here.)
fn apply_intent(el: &mut StaticValue, intent: &Intent) {
    let StaticValue::Element { props, children, .. } = el else { return };
    let parts: Vec<&str> = intent.field().split('.').collect();
    match intent {
        Intent::SetField { value, .. } => set_in(props, &parts, value.clone()),
        Intent::RemoveField { .. } => remove_in(props, &parts),
        Intent::SetFieldExpr { .. } => {}
        Intent::SetText { text, .. } => {
            children.retain(|c| holds_element(c) && !is_line_break(c));
            children.splice(0..0, crate::text::text_children(text));
        }
    }
}

/// The text of element value `el`: its text children run together, with a
/// line break (`\n`) for each `<br />`, or `None` when it has other child
/// elements or other values among its children.
pub fn text_of(el: &StaticValue) -> Option<String> {
    let StaticValue::Element { children, .. } = el else { return None };
    children
        .iter()
        .map(|c| match c {
            StaticValue::Str(s) => Some(s.as_str()),
            c if is_line_break(c) => Some("\n"),
            _ => None,
        })
        .collect::<Option<Vec<&str>>>()
        .map(|parts| parts.concat())
}

fn set_in(fields: &mut Vec<(String, StaticValue)>, parts: &[&str], value: StaticValue) {
    let Some((k, rest)) = parts.split_first() else { return };
    let slot = fields.iter_mut().rev().find(|(n, _)| n == k);
    match (slot, rest.is_empty()) {
        (Some((_, v)), true) => *v = value,
        (Some((_, StaticValue::Record(inner))), false) => set_in(inner, rest, value),
        (Some((_, v)), false) => {
            let mut inner = Vec::new();
            set_in(&mut inner, rest, value);
            *v = StaticValue::Record(inner);
        }
        (None, true) => fields.push((k.to_string(), value)),
        (None, false) => {
            let mut inner = Vec::new();
            set_in(&mut inner, rest, value);
            fields.push((k.to_string(), StaticValue::Record(inner)));
        }
    }
}

fn remove_in(fields: &mut Vec<(String, StaticValue)>, parts: &[&str]) {
    let Some((k, rest)) = parts.split_first() else { return };
    if rest.is_empty() {
        fields.retain(|(n, _)| n != k);
    } else if let Some((_, StaticValue::Record(inner))) = fields.iter_mut().rev().find(|(n, _)| n == k) {
        remove_in(inner, rest);
    }
}

/// Field `field` (dotted) of element value `el`.
pub fn field_of<'a>(el: &'a StaticValue, field: &str) -> Option<&'a StaticValue> {
    let StaticValue::Element { props, .. } = el else { return None };
    let mut parts = field.split('.');
    let first = parts.next()?;
    let mut cur = props.iter().rev().find(|(k, _)| k == first).map(|(_, v)| v)?;
    for p in parts {
        let StaticValue::Record(fs) = cur else { return None };
        cur = fs.iter().rev().find(|(k, _)| k == p).map(|(_, v)| v)?;
    }
    Some(cur)
}

/// Whether two values are the same as far as an output is concerned: an
/// integer and a float of equal value are, a color and the `{r, g, b}`
/// record it is at run time are, and record fields may be in any order.
pub fn same(a: &StaticValue, b: &StaticValue) -> bool {
    use StaticValue as S;
    match (a, b) {
        (S::Int(x), S::Float(y)) | (S::Float(y), S::Int(x)) => (*x as f64) == *y,
        (S::Color { .. }, _) => same(&color_record(a), b),
        (_, S::Color { .. }) => same(a, &color_record(b)),
        (S::List(xs), S::List(ys)) => xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same(x, y)),
        (S::Record(xs), S::Record(ys)) => records_same(xs, ys),
        (S::Element { tag: t1, props: p1, children: c1 }, S::Element { tag: t2, props: p2, children: c2 }) => {
            t1 == t2 && records_same(p1, p2) && c1.len() == c2.len() && c1.iter().zip(c2).all(|(x, y)| same(x, y))
        }
        _ => a == b,
    }
}

fn records_same(xs: &[(String, StaticValue)], ys: &[(String, StaticValue)]) -> bool {
    let last = |fs: &[(String, StaticValue)], k: &str| fs.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let keys = |fs: &[(String, StaticValue)]| {
        let mut ks: Vec<String> = fs.iter().map(|(k, _)| k.clone()).collect();
        ks.sort();
        ks.dedup();
        ks
    };
    let (kx, ky) = (keys(xs), keys(ys));
    kx == ky && kx.iter().all(|k| matches!((last(xs, k), last(ys, k)), (Some(a), Some(b)) if same(&a, &b)))
}

fn color_record(c: &StaticValue) -> StaticValue {
    match c {
        StaticValue::Color { r, g, b, a } => {
            let mut fs = vec![
                ("r".to_string(), StaticValue::Int(*r as i64)),
                ("g".to_string(), StaticValue::Int(*g as i64)),
                ("b".to_string(), StaticValue::Int(*b as i64)),
            ];
            if let Some(a) = a {
                fs.push(("a".to_string(), StaticValue::Int(*a as i64)));
            }
            StaticValue::Record(fs)
        }
        other => other.clone(),
    }
}
