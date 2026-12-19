//! `petal lint`: the compile check, then the lint rules.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process;

use crate::apply_change::ptl_files_under;
use crate::cli::handlers::{FindingKey, ModuleFindings, check_program_stage, make_env};
use crate::cli::{LintArgs, SourceInput, print_json, set_error_format};
use crate::lint::{self, LintOptions, LintOutcome, RuleFilter};
use crate::source_fs::EditReason;

use super::{Input, collect_inputs};

/// Exit code for "the rewrite could not be proven equivalent" — distinct from
/// the plain "problems found" exit 1.
const VERIFY_FAILED_EXIT: i32 = 3;

pub(in crate::cli) fn handle_lint(opts: &LintArgs, include_dirs: &[PathBuf]) {
    if opts.list_rules {
        list_rules(opts);
        return;
    }

    set_error_format(opts.error_format);
    let mut tally = RuleTally::default();
    let inputs = collect_inputs(
        &opts.paths,
        opts.inline.as_deref(),
        ptl_files_under,
        &mut tally.errors,
    );
    // One source on its own (`--single-file`, stdin, `-e`) is checked as a
    // program whatever imports it, and reports as one object; a walk skips
    // the check of a module, which the programs importing it check.
    let single = opts.single_file || opts.inline.is_some();
    let modules = if single {
        HashSet::new()
    } else {
        imported_by_others(&inputs, include_dirs)
    };

    let mut file_reports: Vec<serde_json::Value> = Vec::new();
    let mut warnings = 0usize;
    // Of those, the ones printed: a module's are printed once however many
    // programs import it.
    let mut shown_warnings = 0usize;
    let mut programs = 0usize;
    let mut failed_programs: Vec<&str> = Vec::new();
    let mut requires: Vec<String> = Vec::new();
    let mut project_rules = ProjectRules::default();
    // The compile findings already printed, so a module imported by several
    // programs (or a finding the check reports twice) is reported once.
    let mut seen: HashSet<FindingKey> = HashSet::new();

    for input in &inputs {
        let is_module = input
            .path
            .as_deref()
            .is_some_and(|p| modules.contains(&crate::module::canonical_path(p)));

        let rules = project_rules.for_input(opts, input);

        // Stage 1: the compile check — what `petal run` refuses to start on.
        let mut report = serde_json::json!({});
        let mut file_ok = true;
        let mut broken = false;
        if !is_module {
            programs += 1;
            let origin = match &input.path {
                Some(p) => SourceInput::File(p.display().to_string()),
                None => SourceInput::Inline(String::new()),
            };
            let check = |text: &str, seen: &mut HashSet<FindingKey>| {
                check_program_stage(opts.json, opts.ir, text, &origin, include_dirs, seen)
            };
            let seen_before = seen.clone();
            let mut stage = check(&input.source, &mut seen);
            // A name with no import is a check error that --fix repairs: the
            // answer is about the file with its imports added.
            if opts.fix
                && !stage.broken
                && stage.errors > 0
                && let Some(text) = with_imports_added(&rules, input, include_dirs)
            {
                seen = seen_before;
                stage = check(&text, &mut seen);
            }
            broken = stage.broken;
            warnings += stage.warnings;
            shown_warnings += stage.shown_warnings;
            if stage.broken || (stage.errors > 0 && !opts.lenient) {
                file_ok = false;
                failed_programs.push(&input.name);
            }
            // An imported module's findings go under its own name, once:
            // `seen` drops what an earlier program already reported.
            for module in &stage.module_text {
                eprintln!("==> {} <==", module_display_name(module, &inputs));
                eprint!("{}", module.text);
            }
            if !stage.text.is_empty() {
                if !single || !stage.module_text.is_empty() {
                    eprintln!("==> {} <==", input.name);
                }
                eprint!("{}", stage.text);
            }
            if !stage.broken {
                requires = stage.requires;
            }
            report = stage.json;
        } else {
            report["module"] = serde_json::json!(true);
        }

        // Stage 2: the rules. `--ir` has no source to read them off, and
        // `--rules-include=` (no rules) asks for the compile check alone.
        let mut rows: Vec<serde_json::Value> = Vec::new();
        if !opts.ir && rules.any_enabled() {
            file_ok &= lint_rules(
                opts,
                &rules,
                input,
                include_dirs,
                broken,
                &mut rows,
                &mut tally,
            );
        }

        if opts.json {
            report["ok"] = serde_json::json!(file_ok);
            report["findings"] = serde_json::Value::Array(rows);
            if !single {
                report["file"] = serde_json::json!(input.name);
            }
            file_reports.push(report);
        }
    }

    let failed = tally.errors > 0 || !failed_programs.is_empty();
    if opts.json {
        let out = if single && file_reports.len() == 1 {
            file_reports.pop().unwrap_or_default()
        } else {
            serde_json::json!({ "ok": !failed, "files": file_reports })
        };
        print_json(&out);
    } else {
        tally.print_summary(opts.fix);
        if !single && !failed_programs.is_empty() {
            eprintln!(
                "check failed for {} of {} program(s): {}",
                failed_programs.len(),
                programs,
                failed_programs.join(", ")
            );
        }
        // A lint that found nothing to act on says so, on stdout as `petal
        // test` reports a pass (stderr stays empty for a clean program, and
        // stdout holds no finding lines when there are none).
        if !failed && tally.remaining == 0 && !tally.printed_source {
            println!("{}", success_line(inputs.len(), shown_warnings, tally.fixed));
        }
        // Silent on success but for one line saying which host interfaces
        // the program's packages require: the check passes with no host
        // present, and a run will need them. Said when one program was
        // checked (`petal lint app.ptl` as much as `--single-file`), since
        // `requires` holds only the last program's.
        if programs == 1 && failed_programs.is_empty() && !requires.is_empty() {
            println!("requires host interfaces: {}", requires.join(", "));
        }
    }
    // Errors fail the lint; `--strict` extends that to warnings and to
    // findings left unfixed (for CI). The output above is the same either way.
    if failed || (opts.strict && (warnings > 0 || tally.remaining > 0)) {
        process::exit(1);
    }
}

/// The closing line of a lint with no errors and no findings left:
/// `lint: 3 files, no problems`, or the count of compile warnings printed
/// above it.
fn success_line(files: usize, warnings: usize, fixed: usize) -> String {
    let files = plural(files, "file");
    match (warnings, fixed) {
        (0, 0) => format!("lint: {files}, no problems"),
        (0, _) => format!("lint: {files}, no problems left"),
        (w, _) => format!("lint: {files}, {}", plural(w, "warning")),
    }
}

fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// `petal lint --rules`.
fn list_rules(opts: &LintArgs) {
    let width = lint::RULES.iter().map(|r| r.name.len()).max().unwrap_or(0);
    let rules = opts.rules.with_enabled(&opts.rules_enable);
    for rule in lint::RULES {
        let on = if rules.enabled(rule.name) {
            ""
        } else if rule.opt_in && !rules.exclude.iter().any(|r| r == rule.name) {
            " (opt-in: --rules-enable)"
        } else {
            " (disabled)"
        };
        let fixes = match rule.fixes {
            lint::Fixes::All => "",
            lint::Fixes::Provable => " [fixed where provably the same]",
            lint::Fixes::None => " [report only]",
        };
        println!("{:width$}  {}{}{}", rule.name, rule.summary, fixes, on);
    }
}

/// The rules each file's project turns on in its `petal.toml`
/// (`[lint] enable = […]`), read once per manifest.
#[derive(Default)]
struct ProjectRules {
    by_manifest: std::collections::HashMap<PathBuf, Vec<String>>,
}

impl ProjectRules {
    /// The rules that run over `input`: the command line's, plus the
    /// `--rules-enable` ones, plus its project's `[lint] enable` unless
    /// `--rules-include` named the rules outright.
    fn for_input(&mut self, opts: &LintArgs, input: &Input) -> RuleFilter {
        let mut enable = opts.rules_enable.clone();
        if opts.rules.include.is_none()
            && let Some(manifest) = input
                .path
                .as_deref()
                .and_then(crate::package::find_manifest)
        {
            let listed = self.by_manifest.entry(manifest.clone()).or_insert_with(|| {
                let dir = manifest.parent().unwrap_or(Path::new("."));
                let listed = crate::package::Manifest::load(dir)
                    .map(|m| m.lint_enable)
                    .unwrap_or_default();
                for r in listed.iter().filter(|r| !lint::is_rule(r)) {
                    eprintln!(
                        "warning: {}: [lint] enable names '{r}', which is not a lint rule \
                         (see 'petal lint --rules')",
                        manifest.display()
                    );
                }
                listed
            });
            enable.extend(listed.iter().cloned());
        }
        opts.rules.with_enabled(&enable)
    }
}

/// What [`lint_rules`] counted, across files.
#[derive(Default)]
struct RuleTally {
    errors: usize,
    /// Findings left in the source.
    remaining: usize,
    /// Of those, the ones `--fix` would fix.
    fixable: usize,
    fixed: usize,
    files_with_findings: usize,
    /// `--fix` printed a fixed source to stdout (stdin, `-e`): stdout is
    /// that source alone, so no summary line joins it.
    printed_source: bool,
}

impl RuleTally {
    fn print_summary(&self, fix: bool) {
        let RuleTally {
            remaining,
            fixable,
            fixed,
            files_with_findings: files,
            ..
        } = self;
        if *fixed > 0 {
            eprintln!("fixed {fixed} problem(s) in {files} file(s)");
        }
        if *remaining == 0 {
            return;
        }
        if fix {
            eprintln!("{remaining} problem(s) in {files} file(s) have no automatic fix");
        } else if *fixable == 0 {
            eprintln!("found {remaining} problem(s) in {files} file(s)");
        } else if fixable == remaining {
            eprintln!(
                "found {remaining} problem(s) in {files} file(s); \
                 run `petal lint --fix` to fix them"
            );
        } else {
            eprintln!(
                "found {remaining} problem(s) in {files} file(s); \
                 `petal lint --fix` fixes {fixable} of them"
            );
        }
    }
}

/// `input` with only the `missing-import` fixes of `rules` applied; `None`
/// when there are none.
fn with_imports_added(
    rules: &RuleFilter,
    input: &Input,
    include_dirs: &[PathBuf],
) -> Option<String> {
    use crate::lint::{MISSING_IMPORT, lint_source};
    if !rules.enabled(MISSING_IMPORT) {
        return None;
    }
    let opts = LintOptions {
        include_dirs: include_dirs.to_vec(),
        origin: input.path.clone(),
        rules: RuleFilter {
            include: Some(vec![MISSING_IMPORT.to_string()]),
            exclude: Vec::new(),
        },
    };
    let outcome = lint_source(&input.source, &opts).ok()?;
    (outcome.fixable() > 0).then_some(outcome.output)
}

/// Run the rules over one input: print (or collect, under `--json`) its
/// findings and, under `--fix`, write the fixes. `broken` says the compile
/// check already reported that the file does not load, so a parse failure
/// here is not news. Returns whether the file is still ok.
fn lint_rules(
    opts: &LintArgs,
    rules: &RuleFilter,
    input: &Input,
    include_dirs: &[PathBuf],
    broken: bool,
    rows: &mut Vec<serde_json::Value>,
    tally: &mut RuleTally,
) -> bool {
    let lint_opts = LintOptions {
        include_dirs: include_dirs.to_vec(),
        origin: input.path.clone(),
        rules: rules.clone(),
    };
    let outcome = match lint::lint_source(&input.source, &lint_opts) {
        Ok(o) => o,
        Err(_) if broken => return true,
        Err(e) => {
            if !opts.json {
                eprintln!("error: {}: {}", input.name, e);
            }
            tally.errors += 1;
            return false;
        }
    };
    if opts.fix && !opts.json {
        for note in &outcome.import_notes {
            eprintln!("note: {}: {note}", input.name);
        }
    }
    if outcome.findings.is_empty() {
        return true;
    }
    tally.files_with_findings += 1;

    // Verification runs before any write, so `--verify` with and without
    // `--fix` agree on whether the rewrite is acceptable at all.
    if let Some(mode) = opts.verify {
        verify(mode, &input.name, &input.source, &outcome, &lint_opts);
    }

    for f in &outcome.findings {
        if opts.json {
            rows.push(serde_json::json!({
                "file": input.name,
                "line": f.line,
                "column": f.column,
                "rule": f.rule,
                "message": f.message,
                "fixable": f.fixable,
                "fixed": opts.fix && f.fixable,
            }));
        } else if !opts.fix || !f.fixable {
            // Under `--fix`, what is left to print is what has no fix.
            println!(
                "{}:{}:{}: {}: {}",
                input.name, f.line, f.column, f.rule, f.message
            );
        }
    }

    if !opts.fix {
        tally.remaining += outcome.findings.len();
        tally.fixable += outcome.fixable();
        return true;
    }
    tally.remaining += outcome.findings.len() - outcome.fixable();
    if outcome.fixable() == 0 {
        return true;
    }
    match &input.path {
        None => {
            print!("{}", outcome.output);
            tally.printed_source = true;
        }
        Some(path) => {
            let why = EditReason::new("lint --fix", format!("{} fix(es)", outcome.fixable()));
            if !input.write(path, &outcome.output, &why, &mut tally.errors) {
                return false;
            }
            if !opts.json {
                println!("fixed {}: {}", input.name, summarize(&outcome));
            }
        }
    }
    tally.fixed += outcome.fixable();
    true
}

/// The name to report an imported module's findings under: the walked
/// input's name when the lint walked that file, else its path on disk, else
/// the name the importing program's source map gives it.
fn module_display_name(module: &ModuleFindings, inputs: &[Input]) -> String {
    let Some(path) = &module.path else {
        return module.name.clone();
    };
    let canonical = crate::module::canonical_path(path);
    inputs
        .iter()
        .find(|i| {
            i.path
                .as_deref()
                .is_some_and(|p| crate::module::canonical_path(p) == canonical)
        })
        .map(|i| i.name.clone())
        .unwrap_or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|cwd| crate::module::canonical_path(&cwd))
                .and_then(|cwd| canonical.strip_prefix(cwd).ok().map(Path::to_path_buf))
                .unwrap_or_else(|| path.clone())
                .display()
                .to_string()
        })
}

/// The walked files that another walked file imports: modules, checked as
/// part of the programs that import them rather than each on its own.
fn imported_by_others(inputs: &[Input], include_dirs: &[PathBuf]) -> HashSet<PathBuf> {
    let env = make_env(include_dirs);
    let mut modules = HashSet::new();
    for input in inputs {
        if let Some(path) = &input.path {
            modules.extend(env.imported_files(&input.source, Some(path)));
        }
    }
    modules
}

/// `3 prefer-let, 1 no-redundant-cast`.
fn summarize(outcome: &LintOutcome) -> String {
    lint::RULES
        .iter()
        .filter_map(|r| {
            let n = outcome
                .findings
                .iter()
                .filter(|f| f.rule == r.name && f.fixable)
                .count();
            (n > 0).then(|| format!("{n} {}", r.name))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Run `--verify` over a computed rewrite. Returns only when the file may be
/// written; otherwise reports the diff and exits [`VERIFY_FAILED_EXIT`].
fn verify(
    mode: lint::VerifyMode,
    name: &str,
    source: &str,
    outcome: &LintOutcome,
    opts: &LintOptions,
) {
    use crate::lint::VerifyVerdict;
    match lint::verify_rewrite(source, outcome, mode, opts) {
        Ok(VerifyVerdict::Unchanged) => {}
        Ok(VerifyVerdict::Equal) => {
            eprintln!("verify: {name}: IR unchanged — the rewrite is provably equivalent");
        }
        Ok(VerifyVerdict::SemanticChange { diff }) => {
            // Expected, not a failure: these rules exist to change the IR.
            // Say so plainly rather than dressing it up as a proof.
            eprintln!(
                "verify: {name}: rewrite changed IR ({}); formatting was proven IR-equal. \
                 First difference:\n{}\n\
                 verify: run-diff verification needed for the semantic rules \
                 (docs/dev/refactor-verification.md §5); use --verify=strict to refuse this file.",
                summarize(outcome),
                diff
            );
        }
        Err(failure) => {
            eprintln!("verify: {name}: {}", failure.message);
            if let Some(diff) = &failure.diff {
                eprintln!("{}", diff);
            }
            eprintln!("verify: refusing to write.");
            process::exit(VERIFY_FAILED_EXIT);
        }
    }
}
