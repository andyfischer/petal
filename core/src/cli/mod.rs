//! CLI argument parsing and subcommand dispatch.
//!
//! Argument parsing lives in [`args`]; the per-subcommand handlers live in
//! [`handlers`]. This module owns the shared vocabulary ([`Command`],
//! [`SourceInput`], [`CliArgs`]), the two public entry points [`parse_args`]
//! and [`execute`], and the error-reporting helpers ([`die`] / [`die_plain`]).

use std::path::PathBuf;
use std::process;

// propose-edit's request/report layer is a library module, so embedders that
// build without the `tooling` feature (the C bridge, petal-ui-run) share it.
use crate::propose_edit;
pub(crate) use crate::error_json::{error_json_value, parse_line_column};
pub use mcp::McpOpts;

mod args;
mod bench;
mod handlers;
mod help;
mod mcp;
pub mod pm;
pub mod session;
mod source_tools;

/// How human-readable (non-`--json`) errors are printed.
///
/// `Bare` exists for differential testing: two sources that differ only in
/// indentation or blank lines must produce byte-identical error output, which
/// the position suffix and the echoed source line break. See
/// docs/dev/refactor-verification.md.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ErrorFormat {
    /// `Error: msg [line N, column M]` plus the caret snippet (the default).
    #[default]
    Full,
    /// Just the message text — no `Error:` prefix, no position, no snippet.
    Bare,
}

/// Set by [`execute`] from `--error-format`, read by the `die*` helpers.
/// A global rather than a parameter because every handler already funnels its
/// failures through `die`/`die_with`/`die_error`, and threading a mode through
/// all of them would touch far more code than it explains.
static BARE_ERRORS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn set_error_format(format: ErrorFormat) {
    BARE_ERRORS.store(
        format == ErrorFormat::Bare,
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub(super) fn bare_errors() -> bool {
    BARE_ERRORS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Every flag `petal run` accepts, carried as one struct from the parser to
/// [`handlers::handle_run`].
#[derive(Default)]
pub struct RunOpts {
    pub json: bool,
    pub trace: bool,
    pub record_trace: Option<String>,
    /// Load the input as JSON IR (`show ir --json` output) instead of source.
    pub ir: bool,
    pub dup_stats: bool,
    /// Count instructions, builtin calls and collections during the run and
    /// print the histogram to stderr afterwards (see `crate::profile`).
    pub profile: bool,
    /// `--report profile:<µs>`: how long a native call must take to be listed
    /// among the slow ones in the profile (the default is one microsecond).
    pub profile_slow_us: Option<f64>,
    /// Bracket every native call with activity snapshots and print, after
    /// the run, each native whose observed behavior differs from its declared
    /// effect row (see `crate::effect_audit`).
    pub effect_audit: bool,
    /// `--report static` / `--static-only`: watch the dynamic inputs while the
    /// top-level terms the classifier calls static are evaluated, and fail if
    /// one is touched (see `crate::static_audit`). `--static-only` evaluates
    /// those statements and nothing else.
    pub static_audit: crate::static_audit::StaticAuditMode,
    /// `--policy <name>` (or `--no-opt`, which is `baseline`); `None` keeps
    /// the env's own, from `PETAL_POLICY`.
    pub policy: Option<crate::policy::RunPolicy>,
    /// Record the last value bound to every named term and dump the lot
    /// after the run — "what is everything right now", including after a
    /// runtime error.
    pub observe: bool,
    /// Trace every buffered emit back to its call site and dump the values
    /// with their resolved source attribution after the run — the
    /// observation half of direct manipulation (docs/features/direct-manipulation.md).
    pub trace_emits: bool,
    /// Seed the run's PRNG (`--seed N`), so `random()` replays. Overrides
    /// `PETAL_SEED`; without either, the seed comes from the clock.
    pub seed: Option<u64>,
    /// `--runs <n>`: run the script this many times on one stack, the way a
    /// host runs it every frame: `state`, memo records and static values
    /// carry from each run to the next. `None` is once.
    pub runs: Option<u32>,
    /// How errors are printed (`--error-format full|bare`).
    pub error_format: ErrorFormat,
    /// `--state-storage <file>`: load every `state` value from this JSON file
    /// before the run and save them back after it, so state carries from one
    /// `petal run` to the next. Without it each run starts from the initial
    /// values (see `env/state_storage.rs`).
    pub state_storage: Option<String>,
    /// `--state <name>`: under a session, the named state the run loads and
    /// saves (`session::DEFAULT_STATE` when absent). Refused without one.
    pub state_name: Option<String>,
    /// `--no-state`: under a session, run from the initial values and save
    /// nothing.
    pub no_state: bool,
}

/// The arguments of one `petal bench` invocation (see [`Command::Bench`]).
#[derive(Default)]
pub struct BenchOpts {
    pub json: bool,
    /// The functions to measure (`--fn <name>`, repeatable).
    pub fns: Vec<String>,
    /// Measured runs of the file per variant (`--iters N`); `None` re-runs it
    /// until the time budget is spent.
    pub iters: Option<u32>,
    /// Seed every run's PRNG (`--seed N`), so a script that calls `random()`
    /// makes the same calls each time.
    pub seed: Option<u64>,
}

/// The arguments of one `petal propose-edit` invocation (see
/// [`Command::ProposeEdit`]).
pub struct ProposeEditOpts {
    pub json: bool,
    /// Output channel the emit was pushed into (e.g. "draw_commands").
    pub channel: String,
    /// 0-based index of the emit within the channel's buffer.
    pub emit: usize,
    /// The goals, one per `--arg <k> --to <value>` pair: 0-based argument
    /// position and the value it should evaluate to, as source-ish text
    /// (`55`, `2.5`, `true`, `hello`).
    pub goals: Vec<(usize, String)>,
    /// Variables the host prefers to edit (`--configurable name`).
    pub configurable: Vec<String>,
    /// Variables that must not be edited (`--static name`).
    pub pinned: Vec<String>,
    /// Apply the edit to the file in place — only when exactly one
    /// proposal remains after policy filtering.
    pub apply: bool,
    /// `Some` selects the current engine (the default; `None` only under
    /// `--v1`); it then carries every goal and option, and the legacy fields
    /// above are unused.
    pub v2: Option<propose_edit::V2Opts>,
}

/// Which dataflow walk `petal graph` runs. Chosen at parse time from
/// `--direction`, `--slice` and the number of `--term`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphQuery {
    /// Backward from one term: its ancestors.
    Provenance,
    /// Forward from one or more terms: their dependents.
    Dependents,
    /// Backward from several terms (or one, with `--slice`): the conservative
    /// slice.
    Slice,
}

pub enum Command {
    Run(RunOpts),
    /// `bench` — run a file repeatedly and report what a call of each named
    /// function costs, with the optimizer on and off.
    Bench(BenchOpts),
    /// `suggest` — suggest safe refactors for a file: type annotations the
    /// program already implies, and named arguments for long positional
    /// calls. Report-only unless `--apply`; nothing here ever warns or fails
    /// a build.
    Suggest(SuggestArgs),
    /// `refactor` — a refactor that changes what the program does
    /// (`crate::apply_change`). Takes its own file argument, since an
    /// operation may rewrite several files.
    Refactor(RefactorArgs),
    /// `fmt` — canonical layout (`crate::fmt`). Rewrites files in place;
    /// `--check` only lists the ones that would change.
    Fmt {
        paths: Vec<String>,
        inline: Option<String>,
        check: bool,
        diff: bool,
    },
    Lint(LintArgs),
    /// `test` — find the `test "name" do … end` blocks under the given paths
    /// and run them (`crate::test_runner`).
    Test(TestArgs),
    /// `migrate` — rewrite source in an old syntax into the current
    /// one (`crate::migrate`). Rewrites files in place; `--check` prints the
    /// diff instead.
    Migrate(MigrateArgs),
    /// Compare two source files' compiled IR, ignoring everything positional
    /// (spans, comments, whitespace). Exit 0 when equivalent, 1 when not,
    /// 2 when a side fails to compile. The `<file>` in `CliArgs::source` is
    /// the original; `other` is the rewritten side.
    IrEqual {
        json: bool,
        other: String,
        /// `--named-args`: accept calls that differ only in writing an
        /// argument by name instead of by position, where both provably bind
        /// alike.
        named_args: bool,
    },
    Explain {
        json: bool,
        term: String,
    },
    ShowIr {
        json: bool,
        all: bool,
        /// With `--json`: emit the filtered user-only view (phantom builtin
        /// terms and prelude/module content removed). A debugging view, not
        /// loadable by `run --ir`.
        user_only: bool,
    },
    ShowBytecode {
        json: bool,
    },
    /// `petal show static`: every top-level declaration's static class.
    ShowStatic {
        json: bool,
        /// Include the declarations of imported modules (the prelude too).
        all: bool,
        /// Print the dependency classes of every function and the
        /// `never-replays` findings instead (`static_classify::dep_classes`).
        deps: bool,
    },
    ShowAst {
        json: bool,
    },
    ShowTokens {
        json: bool,
    },
    /// `petal graph`: one dataflow query, one result shape.
    Graph {
        json: bool,
        /// `--dot`: draw the terms the query reached, as Graphviz DOT.
        dot: bool,
        terms: Vec<String>,
        query: GraphQuery,
    },
    /// `petal graph --dot` with no `--term`: the whole graph as DOT.
    GraphDot {
        /// Include phantom builtin terms.
        all: bool,
    },
    /// Run the program with emit tracing, then answer one or more
    /// manipulation goals — "this argument of the call that produced emit N
    /// should be VALUE" — with candidate source edits (see
    /// `crate::direct_manipulation`). Repeated `--arg`/`--to` pairs form a
    /// batch that must resolve consistently (a drag changes x and y at once).
    ProposeEdit(ProposeEditOpts),
    /// Serve the language server over stdio. Takes no source file — documents
    /// arrive over the protocol.
    Lsp,
    /// Serve the language tools to coding agents as an MCP server over stdio
    /// (see [`mcp`]). Takes no source file — snippets arrive over the protocol.
    Mcp(McpOpts),
    /// Show the project (the nearest `petal.toml`) with its dependency graph
    /// and required host interfaces, the packages the `-I` directories and
    /// `PETAL_PATH` make available, and the bundled ones (see
    /// `crate::package`). `path` is a file or directory of the project;
    /// the working directory when absent.
    Packages {
        json: bool,
        path: Option<String>,
    },
    /// `doc` — the public surface of a package, a module or a file, with
    /// its `@doc`s (`crate::api_doc`). Reads source only; nothing compiles.
    Doc(DocArgs),
    /// The package-manager commands (`init`, `add`, `remove`, `install`,
    /// `update`, `vendor`, `bundle`), run by the `petal` binary with
    /// `petal-pkgman` (see [`pm`]).
    Pm(pm::PmCommand),
    /// `petal session …`, run by the `petal` binary with `petal-session`
    /// (see [`session`]).
    Session(session::SessionCommand),
}

/// Every argument `petal doc` accepts.
#[derive(Default)]
pub struct DocArgs {
    /// `--json`: the report as JSON (docs/schemas/petal-doc.schema.json).
    pub json: bool,
    /// `--brief`: one line per item.
    pub brief: bool,
    /// `--private`: items written without `pub` too.
    pub private: bool,
    /// The package, module or file.
    pub target: String,
}

/// Every flag `petal suggest` accepts.
#[derive(Default)]
pub struct SuggestArgs {
    pub json: bool,
    /// Write the suggestions into the file. Refused unless every one of them
    /// passes its proof (see `handlers::handle_suggest`).
    pub apply: bool,
    /// Run the `--apply` proofs and report, without writing anything.
    pub verify: bool,
    /// Extra entry points to compile purely for their call sites — a
    /// library module compiled alone has no callers.
    pub from: Vec<PathBuf>,
    /// Which kinds of suggestion to look for (`--only`).
    pub kinds: crate::suggest::Kinds,
}

/// Every argument `petal refactor` accepts.
#[derive(Default)]
pub struct RefactorArgs {
    /// The operation name (`convert-to-var`). `None` lists the operations.
    pub operation: Option<String>,
    /// The file the target lives in.
    pub file: Option<String>,
    /// `--target <path>`: which binding, as a `crate::apply_change::target`
    /// path.
    pub target: Option<String>,
    /// `--from <file>`: entry files whose import graphs are searched for
    /// importers of the target, and compiled by the gate.
    pub from: Vec<PathBuf>,
    /// Print the diff and write nothing.
    pub dry_run: bool,
}

/// Every flag `petal test` accepts.
#[derive(Default)]
pub struct TestArgs {
    pub paths: Vec<String>,
    pub inline: Option<String>,
    pub json: bool,
    /// `--filter <text>`: only the tests whose name contains the text.
    pub filter: Option<String>,
    /// `--list`: name the tests and run none.
    pub list: bool,
    /// `--show-output`: print what passing tests printed, too.
    pub show_output: bool,
    /// `--timeout <seconds>` per test; 0 is no limit. `None` is the default.
    pub timeout: Option<f64>,
}

/// Every flag `petal migrate` accepts.
#[derive(Default)]
pub struct MigrateArgs {
    pub paths: Vec<String>,
    pub inline: Option<String>,
    /// Print the diff and exit 1 if anything would change; write nothing.
    pub check: bool,
    /// `--list`: list the migrations and exit.
    pub list: bool,
    /// `--only <name>` (repeatable, or comma-separated): run just these.
    pub only: Option<Vec<String>>,
    /// `--except <name>` (repeatable, or comma-separated): do not run these.
    pub except: Vec<String>,
    /// `--markdown`: the inputs are Markdown files (directories are searched
    /// for `.md`), and the migrations run over their `petal` fences.
    pub markdown: bool,
    /// `--private` (`comment-to-doc`): convert every declaration's comment
    /// block, not only a `pub` one's.
    pub private: bool,
    /// `--settings` (`comment-to-doc`): a `tunable` let's trailing comment
    /// becomes its `@doc`.
    pub settings: bool,
}

/// Every flag `petal lint` accepts.
#[derive(Default)]
pub struct LintArgs {
    pub paths: Vec<String>,
    pub inline: Option<String>,
    pub fix: bool,
    pub json: bool,
    /// `--rules`: list the rules and exit.
    pub list_rules: bool,
    pub rules: crate::lint::RuleFilter,
    /// `--rules-enable=<r,..>`: opt-in rules to run as well as the others
    /// (`crate::lint::RuleFilter::with_enabled`).
    pub rules_enable: Vec<String>,
    /// Prove the rewrite before writing it: compile the original and the
    /// fixed text and compare their IR (`crate::ir_equiv`). A rewrite that
    /// cannot be accepted is never written; see `handle_lint`.
    pub verify: Option<crate::lint::VerifyMode>,
    /// `--strict`: fail on warnings and style findings too, not only on
    /// errors.
    pub strict: bool,
    /// `--lenient`: fail only when a program does not compile or lower;
    /// checker errors are reported and pass.
    pub lenient: bool,
    /// `--single-file`: lint exactly one file (or `-`), as its own program,
    /// with no directory walk and no module skipping.
    pub single_file: bool,
    /// `--ir`: the one input is JSON IR (`show ir --json` output); only the
    /// compile check runs. Implies `single_file`.
    pub ir: bool,
    /// How errors are printed (`--error-format full|bare`).
    pub error_format: ErrorFormat,
}

pub enum SourceInput {
    File(String),
    Inline(String),
}

pub struct CliArgs {
    pub command: Command,
    pub source: SourceInput,
    /// Module search directories from `-I <dir>` (see docs/standard-docs/packages.md).
    pub include_dirs: Vec<PathBuf>,
}

pub fn parse_args() -> CliArgs {
    let mut raw: Vec<String> = std::env::args().skip(1).collect();

    // `--session <name>` first: any command may run in a session.
    session::set_select(session::extract_select(&mut raw));

    // Extract `-I <dir>` / `-I<dir>` module search paths uniformly, wherever
    // they appear; every subcommand that compiles accepts them.
    let mut args: Vec<String> = Vec::new();
    let mut include_dirs: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    // `petal session` takes no `-I`, and its `--old`/`--new`/`--content`
    // values are arbitrary text (`-Infinity`).
    let takes_includes = raw.first().map(String::as_str) != Some("session");
    while i < raw.len() {
        if !takes_includes {
            args.push(raw[i].clone());
        } else if raw[i] == "-I" {
            i += 1;
            if i >= raw.len() {
                eprintln!("Expected directory after -I");
                process::exit(1);
            }
            include_dirs.push(PathBuf::from(&raw[i]));
        } else if let Some(dir) = raw[i].strip_prefix("-I").filter(|d| !d.is_empty()) {
            include_dirs.push(PathBuf::from(dir));
        } else {
            args.push(raw[i].clone());
        }
        i += 1;
    }

    if args.is_empty() {
        help::print_usage(false);
        process::exit(1);
    }

    let mut cli = args::dispatch_args(&args);
    cli.include_dirs = include_dirs;
    cli
}

fn read_source(input: &SourceInput) -> String {
    match input {
        // "-" reads from stdin (e.g. `show ir --json -e ... | petal run --ir -`).
        SourceInput::File(path) if path == "-" => {
            use std::io::Read;
            let mut buf = String::new();
            if let Err(e) = std::io::stdin().read_to_string(&mut buf) {
                eprintln!("Error reading stdin: {}", e);
                process::exit(1);
            }
            buf
        }
        SourceInput::File(path) => match crate::source_fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Error reading file '{}': {}", path, e);
                process::exit(1);
            }
        },
        SourceInput::Inline(code) => code.clone(),
    }
}

/// Pretty-print a serializable value to stdout — the one spelling of "emit
/// this command's `--json` output".
///
/// Under a session an object gets a `"session"` key (see
/// [`session::tag_json`]).
fn print_json(value: &impl serde::Serialize) {
    let mut value = serde_json::to_value(value).unwrap();
    session::tag_json(&mut value);
    println!("{}", serde_json::to_string_pretty(&value).unwrap());
}

/// Print an error and exit(1). In `--json` mode the error is emitted as a JSON
/// object tagged with `phase`; otherwise as a plain `Error: …` line on stderr.
fn die(json: bool, err: &str, phase: &str) -> ! {
    die_with(json, err, phase, serde_json::Value::Null)
}

/// `die`, plus a `warnings` array on the JSON error object. Diagnostics
/// describe the source and do not depend on the phase that failed, so a
/// command that dies late (lowering, say) still reports them — otherwise a
/// broken file measures as warning-free.
fn die_with(json: bool, err: &str, phase: &str, warnings: serde_json::Value) -> ! {
    if json {
        let mut obj = error_json_value(err, phase);
        if !warnings.is_null() {
            obj["warnings"] = warnings;
        }
        print_json(&obj);
    } else {
        eprint_error(err);
    }
    process::exit(1);
}

/// Print an error the way [`die_with`] does without `--json`: `Error: …`, or
/// the message alone under `--error-format bare`.
fn eprint_error(err: &str) {
    eprintln!("{}", error_text(err));
}

/// The line(s) [`eprint_error`] prints for `err`, without the newline.
fn error_text(err: &str) -> String {
    if bare_errors() {
        bare_error_text(err)
    } else {
        format!("Error: {}", err)
    }
}

/// Reduce a rendered error to just its message text: drop the `Caused by:` /
/// `Stack trace:` sections, drop the echoed source line and caret, and strip
/// the `[line N, column M]` suffix from every line that has one.
///
/// Position stripping reuses [`parse_line_column`], the same function the
/// `--json` error object uses for its `message` field, so the two views never
/// drift apart.
fn bare_error_text(err: &str) -> String {
    let head = err
        .split("\nCaused by:")
        .next()
        .unwrap_or(err)
        .split("\nStack trace:")
        .next()
        .unwrap_or(err);
    head.lines()
        .filter(|line| !is_snippet_line(line))
        .map(|line| parse_line_column(line).0)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Is this one of the three lines `format_source_snippet` emits (`  |`,
/// `2 | source`, `  |   ^^^`)? Everything before the gutter bar is a line
/// number or blanks, which no message line looks like.
fn is_snippet_line(line: &str) -> bool {
    match line.split_once('|') {
        Some((gutter, _)) => gutter.chars().all(|c| c.is_ascii_digit() || c == ' '),
        None => false,
    }
}

/// [`die_with`] for a typed front-end failure ([`crate::error::LoadError`]).
///
/// The phase is read off the error rather than guessed from its text (the old
/// `classify_load_error`, which tagged every compiler diagnostic `"parse"`).
/// Everything else about the output is unchanged: `message`, `line` and
/// `column` still come from rendering the error and stripping the trailing
/// position suffix, so `line`/`column` name the *last* diagnostic exactly as
/// the old `rfind` did. The one addition is `errors`, an array with one entry
/// per diagnostic — the structure a caller needs when the compiler reports
/// several at once.
fn die_error(
    json: bool,
    err: &crate::error::LoadError,
    warnings: serde_json::Value,
    source: &str,
) -> ! {
    if json {
        print_json(&load_error_json(err, warnings));
    } else {
        eprint_error(&render_load_error(err, source));
    }
    process::exit(1);
}

/// A front-end failure as human output: each diagnostic, with the same caret
/// block a runtime error and a type warning get. A parse error used to be the
/// odd one out: a bare `[line N, column M]` with nothing to look at.
///
/// Only entry-file items can be underlined — a module's own source is not
/// what was handed to the command, and the span indexes it.
fn render_load_error(err: &crate::error::LoadError, source: &str) -> String {
    let mut rendered = String::new();
    for (i, item) in err.items.iter().enumerate() {
        if i > 0 {
            rendered.push('\n');
        }
        rendered.push_str(&item.to_string());
        if item.file.is_none()
            && let Some(span) = &item.span
            && let Some(snippet) = crate::backend::errors::format_source_snippet(source, span)
        {
            rendered.push('\n');
            rendered.push_str(&snippet);
        }
    }
    rendered
}

/// A front-end failure as the `--json` error object [`die_error`] prints.
fn load_error_json(err: &crate::error::LoadError, warnings: serde_json::Value) -> serde_json::Value {
    let mut obj = error_json_value(&err.to_string(), err.phase.as_str());
    if !warnings.is_null() {
        obj["warnings"] = warnings;
    }
    obj["errors"] = serde_json::Value::Array(
        err.items
            .iter()
            .map(|item| {
                serde_json::json!({
                    "message": item.message,
                    "line": item.span.map(|s| s.start.line),
                    "column": item.span.map(|s| s.start.column),
                    "file": item.file,
                })
            })
            .collect(),
    );
    obj
}

/// Print a plain `Error: …` line and exit(1), for commands with no JSON mode.
fn die_plain(err: &str) -> ! {
    if bare_errors() {
        eprintln!("{}", bare_error_text(err));
        process::exit(1);
    }
    eprintln!("Error: {}", err);
    process::exit(1);
}

pub fn execute(cli: CliArgs) {
    let CliArgs {
        command,
        source: source_input,
        include_dirs,
    } = cli;

    // `lsp` has no source file to read — and reading stdin here would eat the
    // very stream the server needs.
    if let Command::Lsp = command {
        handlers::handle_lsp();
        return;
    }
    if let Command::Mcp(opts) = &command {
        mcp::handle_mcp(opts);
        return;
    }
    // `fmt` and `lint` take any number of paths (or `-e`), not one source.
    if let Command::Fmt {
        paths,
        inline,
        check,
        diff,
    } = &command
    {
        source_tools::handle_fmt(paths, inline.as_deref(), *check, *diff);
        return;
    }
    if let Command::Lint(opts) = &command {
        source_tools::handle_lint(opts, &include_dirs);
        return;
    }
    if let Command::Test(opts) = &command {
        handlers::handle_test(opts, &include_dirs);
        return;
    }
    if let Command::Migrate(opts) = &command {
        source_tools::handle_migrate(opts, &include_dirs);
        return;
    }
    // `refactor` reads (and writes) its files itself.
    if let Command::Refactor(opts) = &command {
        source_tools::handle_refactor(opts, &include_dirs);
        return;
    }
    // Package-manager commands are run by the `petal` binary, which links
    // the package manager (`cli/`, `petal-pkgman`) and handles them before
    // calling `execute`. A host that reuses this CLI without it cannot.
    if let Command::Session(_) = &command {
        eprintln!(
            "Error: this command needs the session store, which this build of petal does not \
             include"
        );
        process::exit(1);
    }
    if let Command::Pm(_) = &command {
        eprintln!(
            "Error: this command needs the package manager, which this build of petal does not \
             include"
        );
        process::exit(1);
    }
    // `packages` reports on the search path itself; there is no program.
    if let Command::Packages { json, path } = command {
        handlers::handle_packages(json, path.as_deref(), &include_dirs);
        return;
    }
    // `doc` resolves its own target, which may be a package name.
    if let Command::Doc(opts) = &command {
        handlers::handle_doc(opts, &include_dirs);
        return;
    }

    let source = read_source(&source_input);

    match command {
        Command::Run(opts) => {
            set_error_format(opts.error_format);
            handlers::handle_run(&opts, &source, &source_input, &include_dirs);
        }
        Command::Bench(opts) => {
            bench::handle_bench(&opts, &source, &source_input, &include_dirs);
        }
        Command::ProposeEdit(opts) => {
            handlers::handle_propose_edit(&opts, &source, &source_input, &include_dirs);
        }
        Command::Explain { json, term } => {
            handlers::handle_explain(json, &term, &source, &source_input, &include_dirs);
        }
        Command::Fmt { .. }
        | Command::Lint(_)
        | Command::Test(_)
        | Command::Refactor(_)
        | Command::Migrate(_) => {
            unreachable!("dispatched above")
        }
        Command::Suggest(args) => {
            handlers::handle_suggest(&args, &source, &source_input, &include_dirs);
        }
        Command::IrEqual {
            json,
            other,
            named_args,
        } => {
            handlers::handle_ir_equal(
                json,
                &other,
                named_args,
                &source,
                &source_input,
                &include_dirs,
            );
        }
        Command::ShowTokens { json } => {
            handlers::handle_show_tokens(json, &source);
        }
        Command::ShowAst { json } => {
            handlers::handle_show_ast(json, &source);
        }
        Command::ShowIr {
            json,
            all,
            user_only,
        } => {
            handlers::handle_show_ir(json, all, user_only, &source, &source_input, &include_dirs);
        }
        Command::ShowBytecode { json } => {
            handlers::handle_show_bytecode(json, &source, &source_input, &include_dirs);
        }
        Command::ShowStatic { json, all, deps } => {
            handlers::handle_show_static(json, all, deps, &source, &source_input, &include_dirs);
        }
        Command::Graph { json, dot, terms, query } => {
            handlers::handle_graph(
                json,
                dot,
                &terms,
                query,
                &source,
                &source_input,
                &include_dirs,
            );
        }
        Command::GraphDot { all } => {
            handlers::handle_graph_dot(all, &source, &source_input, &include_dirs);
        }
        // Handled above, before the source read.
        Command::Lsp
        | Command::Mcp(_)
        | Command::Packages { .. }
        | Command::Doc(_)
        | Command::Pm(_)
        | Command::Session(_) => {
            unreachable!()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_error_drops_position_snippet_and_sections() {
        let full = "Cannot access field 'foo' on int [line 2, column 7]\n  |\n2 | print(x.foo.bar)\n  |       ^^^^^\nCaused by:\n  x [line 1, column 9]";
        assert_eq!(bare_error_text(full), "Cannot access field 'foo' on int");
    }

    #[test]
    fn bare_error_keeps_every_diagnostic_of_a_multi_error_render() {
        let full = "Unexpected token: '=' [line 1, column 9]\n  |\n1 | let x = =\n  |         ^\nUnexpected token: ')' [line 3, column 2]";
        assert_eq!(
            bare_error_text(full),
            "Unexpected token: '='\nUnexpected token: ')'"
        );
    }

    #[test]
    fn bare_error_leaves_a_positionless_message_alone() {
        assert_eq!(bare_error_text("Stack not found"), "Stack not found");
    }
}
