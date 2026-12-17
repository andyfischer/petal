//! `petal migrate`: the text migrations file by file, then `old-imports`
//! over the whole batch.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process;

use crate::cli::MigrateArgs;
use crate::fix_imports::{Fixed, ImportFixer, collapse_relative_import_paths};
use crate::migrate::{self, Finding, MIGRATIONS, MigrateError, MigrateOptions, OLD_IMPORTS};
use crate::module::canonical_path;
use crate::source_fs::EditReason;

use super::{Input, collect_inputs};

/// `petal migrate`: every selected migration ([`crate::migrate`])
/// over the inputs, the text migrations per file and then `old-imports` over
/// the batch (and the text migrations once more over a file whose imports
/// it changed, for the rewrites that need the file to compile). Rewrites
/// files in place; `--check` prints the diff instead and
/// exits 1 if anything would change. Sites a migration leaves for a hand
/// edit are reported on stderr either way. With `--markdown` the inputs are
/// Markdown files and the migrations run over their `petal` fences
/// ([`crate::migrate::markdown`]). It ends with a summary: per migration,
/// how many sites in how many files, and every file a gate kept a migration
/// from (which fails the run).
pub(in crate::cli) fn handle_migrate(opts: &MigrateArgs, include_dirs: &[PathBuf]) {
    if opts.list {
        list_migrations();
        return;
    }

    let imports_on = opts
        .only
        .as_ref()
        .is_none_or(|o| o.iter().any(|r| r == OLD_IMPORTS))
        && !opts.except.iter().any(|r| r == OLD_IMPORTS);
    let mut errors = 0usize;
    let mut summary = MigrateSummary::default();
    let ext = if opts.markdown { "md" } else { "ptl" };
    let inputs = collect_inputs(
        &opts.paths,
        opts.inline.as_deref(),
        |dir| files_under(dir, ext),
        &mut errors,
    );
    let is_markdown = |input: &Input| match &input.path {
        Some(path) => path.extension().and_then(|e| e.to_str()) == Some("md"),
        None => opts.markdown,
    };
    let options = |input: &Input| MigrateOptions {
        include_dirs: include_dirs.to_vec(),
        origin: input.path.clone(),
        only: opts.only.clone(),
        except: opts.except.clone(),
        fragment: false,
        doc_private: opts.private,
        doc_settings: opts.settings,
    };
    // `comment-to-doc` writes prose into the source: every file it changes
    // is shown as a diff, written or not, for the review it needs.
    let show_diff = opts
        .only
        .as_ref()
        .is_some_and(|o| o.iter().any(|m| m == migrate::COMMENT_TO_DOC));

    // The text migrations, file by file.
    let passes: Vec<TextPass> = inputs
        .iter()
        .map(|input| {
            // `import ./../x` does not parse, and the text migrations need a
            // parse: the part of `old-imports` that fixes it goes first.
            let collapsed = (imports_on && !is_markdown(input))
                .then(|| collapse_relative_import_paths(&input.source))
                .filter(|(_, changes)| !changes.is_empty());
            let (text, path_changes) = match collapsed {
                Some((text, changes)) if !ignores_old_imports(&text) => (text, changes),
                _ => (input.source.clone(), Vec::new()),
            };
            let mut pass = migrate_text(
                input,
                &text,
                &options(input),
                is_markdown(input),
                &mut summary,
                &mut errors,
            );
            pass.path_changes = path_changes;
            pass
        })
        .collect();

    // `old-imports`, over the whole batch as the text migrations left it.
    let imports: Vec<Option<Fixed>> = if imports_on {
        fix_batch_imports(&inputs, &passes, is_markdown, include_dirs, &mut errors)
    } else {
        inputs.iter().map(|_| None).collect()
    };

    let mut changed = 0usize;
    let mut written = 0usize;
    let mut left = 0usize;
    for ((input, pass), fixed) in inputs.iter().zip(&passes).zip(imports) {
        let Some(text) = &pass.text else {
            continue;
        };
        let (mut ends_removed, mut ends_kept) = pass.ends;
        let mut import_changes = pass.path_changes.clone();
        let mut output = match fixed {
            Some(f) => {
                import_changes.extend(f.changes);
                f.source
            }
            None => text.clone(),
        };
        // A text migration that needs the file to compile (`state(key)` →
        // `memo`) could not prove its rewrite while an old import, which is
        // now an error, was still in the file. With the imports fixed, give
        // the text migrations a second pass, so one run does the whole job
        // and the next is a no-op.
        let mut found = pass.findings.clone();
        if output != *text
            && found.iter().any(|f| !f.fixable)
            && let Ok(again) = migrate::migrate_source(&output, &options(input))
            && again.output != output
        {
            // The second pass reports every site still in an old form;
            // the first pass's report of the ones it left is replaced.
            found.retain(|f| f.fixable);
            found.extend(again.findings);
            found.sort_by_key(|f| (f.line, f.column));
            ends_removed += again.ends_removed;
            ends_kept = again.ends_kept;
            output = again.output;
        }
        for f in found.iter().filter(|f| !f.fixable) {
            left += 1;
            eprintln!(
                "{}:{}:{}: {}: {} (left for a hand edit)",
                input.name, f.line, f.column, f.rule, f.message
            );
        }
        let touched = output != input.source;
        if touched {
            summary.count(&found, ends_removed, ends_kept);
            if !import_changes.is_empty() {
                let entry = summary.counts.entry(OLD_IMPORTS).or_default();
                entry.0 += import_changes.len();
                entry.1 += 1;
            }
        }
        let Some(path) = &input.path else {
            output = with_leading_blank_lines_of(&input.source, output);
            let touched = output != input.source;
            if !opts.check {
                print!("{output}");
            } else if touched {
                changed += 1;
                input.print_diff(&output, "migrated");
            }
            continue;
        };
        if !touched {
            continue;
        }
        changed += 1;
        if opts.check {
            input.print_diff(&output, "migrated");
            continue;
        }
        let why = EditReason::new("migrate", "migrate to current syntax");
        if !input.write(path, &output, &why, &mut errors) {
            continue;
        }
        written += 1;
        if show_diff {
            input.print_diff(&output, "migrated");
        }
        println!("{}", input.name);
        for f in found.iter().filter(|f| f.fixable) {
            println!("  {}:{}: {}: {}", f.line, f.column, f.rule, f.message);
        }
        for change in &import_changes {
            println!("  {OLD_IMPORTS}: {change}");
        }
    }

    let files = inputs.iter().filter(|i| i.path.is_some()).count();
    if left > 0 {
        eprintln!("{left} site(s) in an old form are left for a hand edit");
    }
    if opts.check {
        if files > 0 {
            eprintln!(
                "{changed} of {files} file(s) need migrating{}",
                match (changed > 0, show_diff) {
                    (false, _) => "",
                    (true, false) => " (run `petal migrate`)",
                    // An opt-in run: the same command without `--check`.
                    (true, true) => " (run it again without --check)",
                }
            );
            summary.print(true);
        }
        if changed > 0 || errors > 0 {
            process::exit(1);
        }
    } else if files > 0 {
        eprintln!("migrated {written} of {files} file(s)");
        summary.print(false);
    }
    if errors > 0 {
        process::exit(1);
    }
}

/// `petal migrate --list`.
fn list_migrations() {
    let width = MIGRATIONS.iter().map(|m| m.name.len()).max().unwrap_or(0);
    for m in MIGRATIONS {
        let partial = if m.partial {
            " [some sites left for a hand edit]"
        } else {
            ""
        };
        let opt_in = if m.opt_in { " (opt-in: --only)" } else { "" };
        println!(
            "{:width$}  {}  {}{}{}",
            m.name, m.added, m.summary, partial, opt_in
        );
        println!("{:width$}              replaces {}", "", m.replaces);
    }
}

/// Text with no file is often a piece of something else (Petal in a
/// host-language string): the blank lines it starts with, which `end-lines`
/// formats away, are the caller's.
fn with_leading_blank_lines_of(source: &str, output: String) -> String {
    let lead = |s: &str| s.len() - s.trim_start_matches(['\n', '\r']).len();
    let (had, has) = (lead(source), lead(&output));
    if had == has || source.trim().is_empty() || output.trim().is_empty() {
        return output;
    }
    format!("{}{}", &source[..had], &output[has..])
}

// --- inputs --------------------------------------------------------------

/// Directories the walk does not enter, besides dot-directories:
/// dependencies and build output, which a project does not own or
/// regenerates.
const SKIP_DIRS: &[&str] = &["node_modules", "target", "temp", "out", "dist"];

/// The files under `dir` with extension `ext`, sorted, skipping
/// dot-directories and [`SKIP_DIRS`].
fn files_under(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(mut entries) = crate::source_fs::list_dir(dir) else {
        return out;
    };
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    for entry in entries {
        let path = entry.path;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if entry.is_dir {
            if !name.starts_with('.') && !SKIP_DIRS.contains(&name) {
                out.extend(files_under(&path, ext));
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(path);
        }
    }
    out
}

// --- the text migrations -------------------------------------------------

/// Whether `# petal-lint-ignore-file old-imports` keeps a file's imports as
/// written.
fn ignores_old_imports(text: &str) -> bool {
    crate::lint::Ignores::scan_legacy(text).is_ok_and(|i| i.ignores_file(migrate::OLD_IMPORTS))
}

/// What the text migrations made of one input.
#[derive(Default)]
struct TextPass {
    /// `import ./../x` paths collapsed before anything read the file.
    path_changes: Vec<String>,
    /// The migrated text; `None` when the input could not be migrated.
    text: Option<String>,
    findings: Vec<Finding>,
    /// `end-lines`: (removed, kept).
    ends: (usize, usize),
    /// The file does not parse and got the token migrations only.
    unparsed: bool,
}

/// Run the text migrations over one input of `petal migrate`,
/// reporting its skipped gates and failures into `summary` and `errors`.
fn migrate_text(
    input: &Input,
    source: &str,
    options: &MigrateOptions,
    markdown: bool,
    summary: &mut MigrateSummary,
    errors: &mut usize,
) -> TextPass {
    if markdown {
        let out = migrate::markdown::migrate_markdown(source, options);
        for (line, skipped) in &out.skipped {
            eprintln!(
                "error: {}:{line}: {}: {}",
                input.name, skipped.migration, skipped.reason
            );
            summary.gated.push(format!(
                "{}:{line}: {}: {}",
                input.name, skipped.migration, skipped.reason
            ));
            *errors += 1;
        }
        summary.fragments += out.fragments;
        summary.fences_left += out.unreadable.len();
        return TextPass {
            text: Some(out.output),
            findings: out.findings,
            ends: (out.ends_removed, out.ends_kept),
            ..TextPass::default()
        };
    }
    let e = match migrate::migrate_source_checked(source, options) {
        Ok(out) => {
            for skipped in &out.skipped {
                eprintln!(
                    "error: {}: {}: {}",
                    input.name, skipped.migration, skipped.reason
                );
                summary.gated.push(format!(
                    "{}: {}: {}",
                    input.name, skipped.migration, skipped.reason
                ));
                *errors += 1;
            }
            return TextPass {
                text: Some(out.output),
                findings: out.findings,
                ends: (out.ends_removed, out.ends_kept),
                ..TextPass::default()
            };
        }
        Err(e) => e,
    };
    eprintln!("error: {}: {}", input.name, e);
    *errors += 1;
    match &e {
        MigrateError::Unreadable(reason) => {
            let first = reason.lines().next().unwrap_or("");
            // A file that lexes but does not parse still gets the
            // migrations that read tokens alone, as a Markdown fence does:
            // a `#f80` left in it is a hard error, where the parse error
            // may be years old (a stale generated file). It is still
            // reported and still fails the run.
            let tokens = MigrateOptions {
                fragment: true,
                ..options.clone()
            };
            if let Ok(out) = migrate::migrate_source_checked(source, &tokens)
                && out.fragment
                && out.changed(source)
            {
                summary.token_only.push(format!("{}: {first}", input.name));
                return TextPass {
                    text: Some(out.output),
                    findings: out.findings,
                    unparsed: true,
                    ..TextPass::default()
                };
            }
            summary.unreadable.push(format!("{}: {first}", input.name));
        }
        MigrateError::Gate { migration, reason } => {
            summary
                .gated
                .push(format!("{}: {migration}: {reason}", input.name));
        }
    }
    TextPass::default()
}

// --- old-imports ---------------------------------------------------------

/// `old-imports` over the batch as the text migrations left it: per input,
/// its fixed text, or `None` when its imports are left alone.
fn fix_batch_imports(
    inputs: &[Input],
    passes: &[TextPass],
    is_markdown: impl Fn(&Input) -> bool,
    include_dirs: &[PathBuf],
    errors: &mut usize,
) -> Vec<Option<Fixed>> {
    // A file with an `@` rebind left for a hand edit does not parse yet;
    // its sites are reported, and its imports wait for the next run.
    // A Markdown file has no imports to resolve.
    let parseable: Vec<Option<String>> = passes
        .iter()
        .zip(inputs)
        .map(|(pass, input)| {
            let text = &pass.text;
            let stuck = pass
                .findings
                .iter()
                .any(|f| f.rule == migrate::AT_REBIND && !f.fixable);
            // `# petal-lint-ignore-file old-imports` keeps a file's
            // imports as written (a fixture of an import that must not
            // resolve), as it keeps any other migration out of a file.
            let ignored = text.as_deref().is_some_and(ignores_old_imports);
            // A `state(key)` left for a hand edit keeps the file from
            // parsing too, but its imports can still be fixed: on the
            // file with each key group read as nothing (the same
            // exports, so its importers compile against it), and the
            // keys go back below.
            if stuck || ignored || pass.unparsed || is_markdown(input) {
                None
            } else {
                text.as_deref().map(migrate::blank_state_keys)
            }
        })
        .collect();
    rewrite_import_lines(inputs, &parseable, include_dirs, errors)
        .into_iter()
        .zip(passes)
        .zip(inputs)
        .map(|((fixed, pass), input)| {
            let (mut fixed, text) = (fixed?, pass.text.as_deref()?);
            match migrate::restore_state_keys(text, &fixed.source) {
                Some(source) => {
                    fixed.source = source;
                    Some(fixed)
                }
                None => {
                    eprintln!(
                        "note: {}: its imports wait for the next run: a `state(key)` is left for a \
                         hand edit, and the import fix moved more than import lines",
                        input.name
                    );
                    None
                }
            }
        })
        .collect()
}

/// The `old-imports` migration over a batch: per input (with `texts[i]` its
/// current text, `None` to skip it), the import rewrites, or `None` when its
/// imports could not be read (reported here, and counted in `errors`). Their
/// notes are printed here. Each rewritten file is staged in memory, so the
/// next ones resolve against it whether or not anything is written.
fn rewrite_import_lines(
    inputs: &[Input],
    texts: &[Option<String>],
    include_dirs: &[PathBuf],
    errors: &mut usize,
) -> Vec<Option<Fixed>> {
    let include_dirs: Vec<PathBuf> = include_dirs.iter().map(|d| canonical_path(d)).collect();
    let mut fixer = ImportFixer::new(&include_dirs);

    // `-e` code and stdin have no file. They are fixed as a file in the
    // working directory would be, so `./x` and the project's `[dependencies]`
    // (the nearest petal.toml) mean what they mean to `petal run -e`.
    let inline_file = std::env::current_dir()
        .ok()
        .map(|dir| canonical_path(&dir).join(crate::module::INLINE_ENTRY_NAME));
    let file_of = |input: &Input| -> Option<PathBuf> {
        match input.path.as_deref() {
            Some(path) => Some(canonical_path(path)),
            None => inline_file.clone(),
        }
    };
    let mut staged: Vec<Option<Fixed>> = Vec::new();
    for (input, text) in inputs.iter().zip(texts) {
        let Some(text) = text else {
            staged.push(None);
            continue;
        };
        let file = file_of(input);
        match fixer.rewrite_import_lines(text, file.as_deref()) {
            Ok(mut fixed) => {
                if input.path.is_some()
                    && let Some(file) = &file
                {
                    fixer.stage(file, &fixed.source);
                }
                // What this stage could not decide is always worth a line,
                // sweep or not: the import may mean something else now.
                for note in fixed.notes.drain(..) {
                    eprintln!("note: {}: {note}", input.name);
                }
                staged.push(Some(fixed));
            }
            Err(e) => {
                eprintln!("error: {}: {}", input.name, e);
                *errors += 1;
                staged.push(None);
            }
        }
    }

    staged
}

// --- the summary ---------------------------------------------------------

/// What `petal migrate` did, for the summary it ends with.
#[derive(Default)]
struct MigrateSummary {
    /// Per migration: (sites rewritten, files they were in).
    counts: BTreeMap<&'static str, (usize, usize)>,
    ends_kept: usize,
    /// Files (or fences) a gate kept a migration from: nothing was written
    /// for that migration there.
    gated: Vec<String>,
    /// Files that could not be read at all.
    unreadable: Vec<String>,
    /// Files that lex but do not parse: only the migrations that read
    /// tokens ran on them.
    token_only: Vec<String>,
    /// Markdown: fences migrated by their tokens alone, and fences left as
    /// written because they do not lex.
    fragments: usize,
    fences_left: usize,
}

impl MigrateSummary {
    fn count(&mut self, findings: &[Finding], ends_removed: usize, ends_kept: usize) {
        let mut per_file: BTreeMap<&'static str, usize> = Default::default();
        for f in findings.iter().filter(|f| f.fixable) {
            *per_file.entry(f.rule).or_default() += 1;
        }
        if let Some(n) = per_file.get_mut(migrate::END_LINES) {
            *n = ends_removed;
        }
        for (rule, n) in per_file {
            let entry = self.counts.entry(rule).or_default();
            entry.0 += n;
            entry.1 += 1;
        }
        self.ends_kept += ends_kept;
    }

    fn print(&self, check: bool) {
        use crate::migrate::END_LINES;
        let width = MIGRATIONS.iter().map(|m| m.name.len()).max().unwrap_or(0);
        for m in MIGRATIONS {
            let Some((sites, files)) = self.counts.get(m.name) else {
                continue;
            };
            let what = match m.name {
                END_LINES => "`end`(s)",
                // Reported once per file, however many comments it has.
                migrate::HASH_COMMENTS => "report(s)",
                _ => "site(s)",
            };
            let kept = if m.name == END_LINES && self.ends_kept > 0 {
                format!("; {} kept (the program needs them)", self.ends_kept)
            } else {
                String::new()
            };
            eprintln!(
                "  {:width$}  {sites} {what} in {files} file(s){kept}",
                m.name
            );
        }
        if self.fragments > 0 {
            eprintln!(
                "{} fence(s) do not parse: only the migrations that read tokens ran on them",
                self.fragments
            );
        }
        if self.fences_left > 0 {
            eprintln!(
                "{} fence(s) do not lex as Petal and are left as written",
                self.fences_left
            );
        }
        if !self.unreadable.is_empty() {
            eprintln!(
                "{} file(s) could not be read and are left as they were:",
                self.unreadable.len()
            );
            for line in &self.unreadable {
                eprintln!("  {line}");
            }
        }
        if !self.token_only.is_empty() {
            eprintln!(
                "{} file(s) do not parse: only the migrations that read tokens {} them \
                 (`colour-literals`, `hash-comments`, `elsif-to-else-if`):",
                self.token_only.len(),
                if check { "would run on" } else { "ran on" }
            );
            for line in &self.token_only {
                eprintln!("  {line}");
            }
        }
        if !self.gated.is_empty() {
            eprintln!(
                "{} skipped by a gate ({} for the migration named):",
                self.gated.len(),
                if check {
                    "nothing would be written"
                } else {
                    "nothing was written"
                }
            );
            for line in &self.gated {
                eprintln!("  {line}");
            }
        }
    }
}
