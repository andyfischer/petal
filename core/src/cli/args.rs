//! Command-line argument parsing: subcommand dispatch and the per-command
//! `parse_*` functions that build a `CliArgs`.

use std::process;

use super::help;
use super::{CliArgs, Command, ErrorFormat, GraphQuery, ProposeEditOpts, RunOpts, SourceInput};

/// The "no source given" message shared by the show/query commands.
const MISSING_SOURCE: &str = "Expected a file path or -e <code>";

/// Parse a `--seed` value: decimal, or hex with a `0x` prefix (the same two
/// spellings `PETAL_SEED` accepts). Unlike the env var, a bad value here is a
/// hard error — the user typed it on this command line and meant it.
fn parse_seed(text: &str) -> u64 {
    let text = text.trim();
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse::<u64>().ok(),
    };
    match parsed {
        Some(v) => v,
        None => {
            eprintln!(
                "Invalid --seed value '{}': expected a u64 (decimal or 0x-hex)",
                text
            );
            process::exit(1);
        }
    }
}

/// Parse a `--error-format` value.
fn parse_error_format(text: &str) -> ErrorFormat {
    match text {
        "full" => ErrorFormat::Full,
        "bare" => ErrorFormat::Bare,
        other => {
            eprintln!(
                "Invalid --error-format '{}': expected 'full' or 'bare'",
                other
            );
            process::exit(1);
        }
    }
}

/// Consume and return the value following a flag, exiting with `expected`
/// when the command line ends first.
fn take<'a>(args: &'a [String], i: &mut usize, expected: &str) -> &'a str {
    *i += 1;
    if *i >= args.len() {
        eprintln!("{expected}");
        process::exit(1);
    }
    &args[*i]
}

/// The command being parsed, for the "see `petal help <command>`" pointer in
/// [`parse_source_args`]'s errors. Set once by [`dispatch_args`]; `run` when
/// the command line used the `petal <file>` shorthand.
static COMMAND: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Exit over an argument no parser recognized, with the command's usage line
/// (when it has one) and a pointer to its help page.
fn reject_argument(problem: String, usage: &str) -> ! {
    let command = COMMAND.get().copied().unwrap_or("run");
    eprintln!("{problem}");
    if usage.starts_with("Usage:") {
        eprintln!("{usage}");
    }
    eprintln!("See `petal help {command}`.");
    process::exit(1);
}

/// The argument loop shared by every source-taking command: `-e <code>`
/// becomes an inline source, and every other token is offered to `on_flag`,
/// which returns whether it recognized `args[*i]` (advancing `i` past a
/// flag's value via [`take`]). An unrecognized token is the file path, or an
/// error when it looks like an option or a source was already given. A lone
/// `-` is a path (stdin).
/// Exits with `usage` when no source was given.
fn parse_source_args(
    args: &[String],
    usage: &str,
    mut on_flag: impl FnMut(&[String], &mut usize) -> bool,
) -> SourceInput {
    let mut source: Option<SourceInput> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-e" {
            let code = take(args, &mut i, "Expected code after -e");
            if source.is_some() {
                reject_argument(
                    "Unexpected '-e': a source was already given (one file or one -e <code>)"
                        .to_string(),
                    usage,
                );
            }
            source = Some(SourceInput::Inline(code.to_string()));
        } else if !on_flag(args, &mut i) {
            let arg = &args[i];
            if arg.starts_with('-') && arg != "-" {
                reject_argument(format!("Unknown option '{arg}'"), usage);
            }
            if source.is_some() {
                reject_argument(
                    format!(
                        "Unexpected argument '{arg}': a source was already given (one file or \
                         one -e <code>)"
                    ),
                    usage,
                );
            }
            source = Some(SourceInput::File(arg.clone()));
        }
        i += 1;
    }
    source.unwrap_or_else(|| {
        eprintln!("{usage}");
        process::exit(1);
    })
}

/// What to say about a first word that is neither a command nor a file:
/// `None` when it should be run as a file after all. A word that names an
/// existing path, ends in `.ptl`, or is an option (`-e`, `--json`, `-`) keeps
/// the `petal <file>` shorthand, so a missing `script.ptl` is still reported
/// as a missing file.
fn unknown_command_message(word: &str) -> Option<String> {
    if word.starts_with('-') || word.ends_with(".ptl") || crate::source_fs::exists(word) {
        return None;
    }
    let mut msg = format!("petal: '{word}' is not a petal command or a file.");
    // Commands people reach for from other toolchains, which have no namesake
    // here but do have an answer.
    let pointer = match word {
        "repl" | "eval" | "exec" => {
            Some("petal has no REPL; `petal run -e <code>` runs a snippet.".to_string())
        }
        "tests" | "spec" => Some("Did you mean `petal test`?".to_string()),
        "build" | "compile" | "vet" => {
            Some("Did you mean `petal lint` (compile and check without running)?".to_string())
        }
        "format" => Some("Did you mean `petal fmt`?".to_string()),
        _ => help::closest_command(word).map(|c| format!("Did you mean `petal {c}`?")),
    };
    if let Some(pointer) = pointer {
        msg.push(' ');
        msg.push_str(&pointer);
    }
    msg.push_str(" See `petal help`.");
    Some(msg)
}

pub(super) fn dispatch_args(args: &[String]) -> CliArgs {
    let first = &args[0];
    if let Some(message) = help::removed_command(first) {
        eprintln!("{message}");
        process::exit(1);
    }
    let _ = COMMAND.set(help::command_name(first).unwrap_or("run"));

    // `petal <command> --help` reads as a request for that command's page,
    // wherever the flag sits — the parsers below would otherwise take it for
    // a file path.
    if args.len() > 1
        && help::is_command(first)
        && args[1..].iter().any(|a| a == "--help" || a == "-h")
    {
        let sub = (first == "package").then(|| help::package_command(&args[1])).flatten();
        help::print_command_help(sub.unwrap_or(first));
    }

    match first.as_str() {
        "help" | "--help" | "-h" => match args.get(1) {
            Some(_) => help::print_help(&args[1..]),
            None => {
                help::print_usage(true);
                process::exit(0);
            }
        },
        "version" | "--version" | "-V" => {
            // The commit and the build date too: a stale binary on the PATH
            // looks exactly like a current one without them.
            println!("{}", crate::version::describe());
            process::exit(0);
        }
        "run" => parse_run_args(&args[1..]),
        "bench" => parse_bench_args(&args[1..]),
        "lsp" => parse_lsp_args(&args[1..]),
        "mcp" => parse_mcp_args(&args[1..]),
        "init" => super::pm::parse(first, &args[1..]),
        "package" => parse_package_args(&args[1..]),
        "session" => super::session::parse(&args[1..]),
        "fmt" => parse_fmt_args(&args[1..]),
        "lint" => parse_lint_args(&args[1..]),
        "test" => parse_test_args(&args[1..]),
        "migrate" => parse_migrate_args(&args[1..]),
        "suggest" => parse_suggest_args(&args[1..]),
        "refactor" => parse_refactor_args(&args[1..]),
        "why" => parse_why_args(&args[1..]),
        "affects" => parse_affects_args(&args[1..]),
        "explain" => parse_explain_args(&args[1..]),
        "ir-equal" => parse_ir_equal_args(&args[1..]),
        "show" => parse_show_args(&args[1..]),
        "graph" => parse_graph_args(&args[1..]),
        "solve" => parse_propose_edit_args(&args[1..], true),
        "propose-edit" => parse_propose_edit_args(&args[1..], false),
        _ => {
            // Shorthand: `petal <file> [flags]` runs the file (same as
            // `petal run <file> [flags]`). Parse the full arg list so flags
            // like `--no-opt` are honored, not silently dropped. A word that
            // is no file either is a mistyped command, and says so rather
            // than failing later with "Error reading file 'repl'".
            if let Some(msg) = unknown_command_message(first) {
                eprintln!("{msg}");
                process::exit(1);
            }
            parse_run_args(args)
        }
    }
}

/// The reports `petal run --report` takes.
const REPORTS: &str = "observe, emits, profile, profile:<us>, dups, effects, memo, static";

/// The flag each report had before `--report`, and its name there now.
fn renamed_report(flag: &str) -> Option<&'static str> {
    Some(match flag {
        "--observe" => "observe",
        "--trace-emits" => "emits",
        "--profile" => "profile",
        "--profile-slow" => "profile:<us>",
        "--dup-stats" => "dups",
        "--effect-audit" => "effects",
        "--static-audit" => "static",
        _ => return None,
    })
}

/// `--report <name>[,<name>...]`: turn on each named report.
fn parse_reports(list: &str, o: &mut RunOpts) {
    use crate::static_audit::StaticAuditMode;
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        match name {
            "observe" => o.observe = true,
            "emits" => o.trace_emits = true,
            "profile" => o.profile = true,
            "dups" => o.dup_stats = true,
            "effects" => o.effect_audit = true,
            "memo" => o.memo_report = true,
            // `--static-only` audits already, and more narrowly.
            "static" if o.static_audit == StaticAuditMode::Off => {
                o.static_audit = StaticAuditMode::Watch
            }
            "static" => {}
            other => {
                let Some(text) = other.strip_prefix("profile:") else {
                    reject_argument(format!("Unknown report '{other}': expected {REPORTS}"), "");
                };
                let us = text.parse::<f64>().ok().filter(|us| us.is_finite() && *us >= 0.0);
                o.profile_slow_us = Some(us.unwrap_or_else(|| {
                    reject_argument(
                        format!(
                            "Invalid report 'profile:{text}': expected a number of microseconds \
                             (profile:0.5, profile:250)"
                        ),
                        "",
                    )
                }));
                o.profile = true;
            }
        }
    }
}

fn parse_run_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("run");
    // `--host <name>`: the rest of the arguments are that host's to read.
    if let Some(at) = args.iter().position(|a| a == "--host" || a.starts_with("--host=")) {
        let (host, skip) = match args[at].strip_prefix("--host=") {
            Some(name) => (name.to_string(), 1),
            None => match args.get(at + 1) {
                Some(name) => (name.clone(), 2),
                None => reject_argument("Expected a host name after --host".to_string(), usage),
            },
        };
        if let Err(message) = super::hosts::find(&host) {
            reject_argument(message, usage);
        }
        let rest: Vec<String> = args[..at].iter().chain(&args[at + skip..]).cloned().collect();
        return CliArgs::without_source(Command::RunHost { host, args: rest });
    }
    let mut o = RunOpts::default();
    let source = parse_source_args(args, usage, |args, i| {
        match args[*i].as_str() {
            "--json" => o.json = true,
            "--trace" => reject_argument(
                "'--trace' was removed: it printed nothing. Use '--record-trace <file>' \
                 to save the trace, or `petal explain --term <name>` for one value's chain"
                    .to_string(),
                "",
            ),
            "--why" => {
                o.why = Some(
                    take(args, i, "Expected a name, file.ptl:LINE, or printed text after --why")
                        .to_string(),
                )
            }
            "--steps" => {
                let text = take(args, i, "Expected a number of steps after --steps");
                o.why_steps = Some(text.parse::<usize>().ok().filter(|n| *n > 0).unwrap_or_else(|| {
                    reject_argument(format!("Invalid --steps value '{text}': expected a count of at least 1"), "")
                }))
            }
            "--vars" => {
                o.observe = true;
                o.vars = true;
            }
            "--from" => {
                o.state_from = Some(take(args, i, "Expected a state file after --from").to_string())
            }
            "--save" => {
                o.state_save = Some(take(args, i, "Expected a file path after --save").to_string())
            }
            "--report" => {
                let list = take(args, i, &format!("Expected a list of reports after --report: {REPORTS}"));
                parse_reports(list, &mut o);
            }
            other if other.starts_with("--report=") => {
                parse_reports(&other["--report=".len()..], &mut o)
            }
            "--ir" => o.ir = true,
            "--static-only" => {
                o.static_audit = crate::static_audit::StaticAuditMode::StaticOnly;
            }
            "--no-opt" => o.policy = Some(crate::policy::RunPolicy::BASELINE),
            "--policy" => {
                let spec = take(args, i, "Expected a run policy after --policy");
                o.policy = Some(crate::policy::RunPolicy::parse(spec).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    process::exit(1)
                }))
            }
            "--record-trace" => {
                o.record_trace =
                    Some(take(args, i, "Expected path after --record-trace").to_string())
            }
            "--seed" => o.seed = Some(parse_seed(take(args, i, "Expected a number after --seed"))),
            "--runs" => {
                let text = take(args, i, "Expected a run count after --runs");
                o.runs = Some(text.parse::<u32>().ok().filter(|n| *n > 0).unwrap_or_else(|| {
                    eprintln!("Invalid --runs value '{text}': expected a count of at least 1");
                    process::exit(1)
                }))
            }
            "--state-storage" => {
                o.state_storage =
                    Some(take(args, i, "Expected a file path after --state-storage").to_string())
            }
            "--state" => {
                o.state_name = Some(take(args, i, "Expected a state name after --state").to_string())
            }
            "--no-state" => o.no_state = true,
            "--error-format" => {
                o.error_format = parse_error_format(take(
                    args,
                    i,
                    "Expected 'full' or 'bare' after --error-format",
                ))
            }
            other => {
                if let Some(report) = renamed_report(other) {
                    reject_argument(format!("'{other}' is now '--report {report}'"), "");
                }
                return false;
            }
        }
        true
    });

    CliArgs::new(Command::Run(o), source)
}

/// `bench --fn <name> [--fn <name>]... [--iters N] [--seed <n>]
/// [--json] <file>` — measure what a call of each named function costs.
fn parse_bench_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("bench");
    let mut o = super::BenchOpts::default();
    let source = parse_source_args(args, usage, |args, i| {
        match args[*i].as_str() {
            "--json" => o.json = true,
            "--fn" => o
                .fns
                .push(take(args, i, "Expected a function name after --fn").to_string()),
            "--iters" => {
                let text = take(args, i, "Expected a run count after --iters");
                match text.parse::<u32>() {
                    Ok(n) if n > 0 => o.iters = Some(n),
                    _ => {
                        eprintln!("Invalid --iters value '{text}': expected a positive integer");
                        process::exit(1);
                    }
                }
            }
            "--seed" => o.seed = Some(parse_seed(take(args, i, "Expected a number after --seed"))),
            _ => return false,
        }
        true
    });
    if o.fns.is_empty() {
        eprintln!("bench needs at least one --fn <name>. {usage}");
        process::exit(1);
    }

    CliArgs::new(Command::Bench(o), source)
}

/// Parse args for `propose-edit`, the goal-based direct-manipulation query.
///
/// Every goal is `--channel <name> --emit <n>`, an address (`--arg <k>`, and
/// except under `--v1` also `--native-arg <k>` or `--value`, optionally
/// `--field <path>`), then `--to <value>` (or, except under `--v1`,
/// `--by <delta>`, `--at-most <v>`, `--at-least <v>` or
/// `--within <lo>..<hi>`). Goals repeat; each binds to the channel and emit
/// given last before it.
///
/// Two engines answer it. By default the current engine re-runs the program
/// speculatively and solves through function calls
/// (docs/internals/direct-manipulation-design.md §4.2); its flags are parsed by
/// [`super::propose_edit::V2Parser`]. `--v1` selects the legacy literal-only engine,
/// which inverts the arithmetic of the emitting call's arguments. Under
/// `--v1`, `--configurable` / `--static` name preferred / pinned variables;
/// otherwise they read as `--allow` / `--deny`, which take any selector.
///
/// `solve` is the command's name now: goals by name (`--want "moon.x = 616"`,
/// `--keep europa`), several literals moved together, and a short report. It
/// takes every flag above too. With no goal it lists what can be named.
fn parse_propose_edit_args(args: &[String], solve: bool) -> CliArgs {
    let usage = &help::usage(if solve { "solve" } else { "propose-edit" });
    if !solve {
        eprintln!("`petal propose-edit` is now `petal solve`");
    }
    let mut v1 = false;
    let mut parser = super::propose_edit::V2Parser::new();
    parser.opts.solve = solve;
    let mut configurable: Vec<String> = Vec::new();
    let mut pinned: Vec<String> = Vec::new();

    let source = parse_source_args(args, usage, |args, i| {
        match args[*i].as_str() {
            "--v1" => {
                v1 = true;
                return true;
            }
            // The --v1 engine's spellings; the default engine reads them as
            // --allow / --deny.
            "--configurable" => {
                let v = take(args, i, "Expected a value after --configurable").to_string();
                parser.opts.allow.push(v.clone());
                configurable.push(v);
                return true;
            }
            "--static" => {
                let v = take(args, i, "Expected a value after --static").to_string();
                parser.opts.deny.push(v.clone());
                pinned.push(v);
                return true;
            }
            // Run N frames before the checkpoint (the CLI host does it, in
            // `handle_propose_edit_v2`).
            "--frames" => {
                let v = take(args, i, "Expected a value after --frames").to_string();
                match v.parse::<usize>() {
                    Ok(n) => parser.opts.frames = n,
                    Err(_) => {
                        eprintln!("--frames takes a frame count, not `{v}`. {usage}");
                        process::exit(1);
                    }
                }
                if !parser.v2_only.iter().any(|f| f == "--frames") {
                    parser.v2_only.push("--frames".into());
                }
                return true;
            }
            _ => {}
        }
        match parser.flag(args, i) {
            Ok(consumed) => consumed,
            Err(e) => {
                eprintln!("{e} {usage}");
                process::exit(1);
            }
        }
    });

    let v2_only = parser.v2_only.clone();
    let multi_emit = parser.multi_emit;
    let v2 = match parser.finish() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}. {usage}");
            process::exit(1);
        }
    };
    // The current engine is the default.
    let use_v2 = !v1;
    if v1 {
        if let Some(flag) = v2_only.first() {
            eprintln!("{flag} is not supported by the legacy --v1 engine (drop --v1). {usage}");
            process::exit(1);
        }
        if multi_emit {
            eprintln!("v1 answers goals on one emit only (drop --v1 for several). {usage}");
            process::exit(1);
        }
    }

    if v1 && !(v2.wants.is_empty() && v2.keeps.is_empty()) {
        reject_argument("--want and --keep are not supported by the legacy --v1 engine (drop --v1)".to_string(), usage);
    }

    let first = v2.goals.first();
    let mut goals: Vec<(usize, String)> = Vec::new();
    if !use_v2 {
        for g in &v2.goals {
            match (&g.addr, &g.value) {
                (super::propose_edit::GoalAddr::Arg(k), super::propose_edit::GoalValue::To(t)) => goals.push((*k, t.clone())),
                _ => unreachable!("goal forms --v1 lacks are refused above"),
            }
        }
    }

    let opts = ProposeEditOpts {
        json: v2.json,
        channel: first.map(|g| g.channel.clone()).unwrap_or_default(),
        emit: first.map_or(0, |g| g.emit),
        goals,
        configurable,
        pinned,
        apply: v2.apply,
        v2: use_v2.then_some(v2),
    };
    CliArgs::new(Command::ProposeEdit(opts), source)
}

fn parse_lsp_args(args: &[String]) -> CliArgs {
    if let Some(unexpected) = args.first() {
        eprintln!("Unexpected argument '{}'. Usage: petal lsp", unexpected);
        process::exit(1);
    }

    CliArgs::without_source(Command::Lsp)
}

/// `--timeout-ms` is hidden: it exists so tests need not wait out the 10 s.
fn parse_mcp_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("mcp");
    let mut opts = super::McpOpts::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--rebuild" => {
                opts.rebuild = Some(std::path::PathBuf::from(take(
                    args,
                    &mut i,
                    "Expected a Cargo.toml after --rebuild",
                )));
            }
            "--timeout-ms" => {
                let v = take(args, &mut i, "Expected milliseconds after --timeout-ms");
                match v.parse::<u64>() {
                    Ok(ms) if ms > 0 => opts.timeout_ms = Some(ms),
                    _ => {
                        eprintln!("--timeout-ms takes a positive number of milliseconds, not `{v}`. {usage}");
                        process::exit(1);
                    }
                }
            }
            other => {
                eprintln!("Unexpected argument '{other}'. {usage}");
                process::exit(1);
            }
        }
        i += 1;
    }

    CliArgs::without_source(Command::Mcp(opts))
}

/// `package <command> …`: the commands about a project's packages.
fn parse_package_args(args: &[String]) -> CliArgs {
    let usage = help::usage("package");
    let Some(sub) = args.first().map(String::as_str) else {
        reject_argument("package needs a command".to_string(), &usage);
    };
    let rest = &args[1..];
    match sub {
        "list" => parse_package_list_args(rest),
        "doc" => parse_doc_args(rest),
        "add" | "remove" | "install" | "update" | "vendor" | "bundle" => {
            super::pm::parse(sub, rest)
        }
        "init" => reject_argument("The command is `petal init`".to_string(), ""),
        other => {
            let mut problem = format!("Unknown package command '{other}'.");
            if let Some(close) = help::closest_package_command(other) {
                problem.push_str(&format!(" Did you mean `petal package {close}`?"));
            }
            reject_argument(problem, &usage)
        }
    }
}

fn parse_package_list_args(args: &[String]) -> CliArgs {
    let mut json = false;
    let mut path: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other if !other.starts_with('-') && path.is_none() => path = Some(other.to_string()),
            other => {
                eprintln!(
                    "Unexpected argument '{}'. Usage: petal package list [--json] [-I <dir>]... [path]",
                    other
                );
                process::exit(1);
            }
        }
    }

    CliArgs::without_source(Command::Packages { json, path })
}

/// `package doc [--json | --brief | --all] [--private] <package|module|file>`.
fn parse_doc_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("package doc");
    let mut opts = super::DocArgs::default();
    let mut target: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => opts.json = true,
            "--brief" => opts.brief = true,
            "--all" => opts.all = true,
            "--private" => opts.private = true,
            other if !other.starts_with('-') && target.is_none() => {
                target = Some(other.to_string())
            }
            other => {
                eprintln!("Unexpected argument '{other}'. {usage}");
                process::exit(1);
            }
        }
    }
    if opts.json && opts.brief {
        eprintln!("--json and --brief are two output forms; pick one. {usage}");
        process::exit(1);
    }
    let Some(target) = target else {
        eprintln!("Missing the package, module or file to document. {usage}");
        process::exit(1);
    };
    opts.target = target;
    CliArgs::without_source(Command::Doc(opts))
}

/// `suggest [--only <kinds>] [--apply | --verify] [--json]
/// [--from <file>]... <file>` — suggest safe refactors. `--from` is
/// repeatable: each names another entry point to compile for its call sites,
/// which is how a library module (whose own compile has no callers) learns
/// what its parameters are passed.
fn parse_suggest_args(args: &[String]) -> CliArgs {
    let mut opts = super::SuggestArgs::default();
    let source = parse_source_args(
        args,
        "Usage: petal suggest [--only types|named-args|return-types|advice] [--apply | --verify] \
         [--json] [--from <file>]... <file>  |  \
         petal suggest -e <code>",
        |args, i| {
            match args[*i].as_str() {
                "--json" => opts.json = true,
                "--apply" => opts.apply = true,
                "--verify" => opts.verify = true,
                "--from" => {
                    opts.from.push(std::path::PathBuf::from(take(
                        args,
                        i,
                        "--from needs a file path",
                    )));
                }
                "--only" => {
                    let list = take(
                        args,
                        i,
                        "--only needs a kind: 'types', 'named-args', 'return-types' or 'advice'",
                    );
                    opts.kinds = crate::suggest::Kinds::parse(list).unwrap_or_else(|e| {
                        eprintln!("{e}");
                        process::exit(1);
                    });
                }
                _ => return false,
            }
            true
        },
    );

    CliArgs::new(Command::Suggest(opts), source)
}

/// `refactor <operation> <file> [--target <path>] [--from <file>]...
/// [--dry-run]` — a refactor that changes behaviour. The first
/// bare word is the operation and the second the file; which flags an
/// operation needs is its own business (`handle_refactor`).
fn parse_refactor_args(args: &[String]) -> CliArgs {
    let mut opts = super::RefactorArgs::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => opts.dry_run = true,
            "--target" => {
                opts.target = Some(take(args, &mut i, "--target needs a path, e.g. step/vx").into());
            }
            "--from" => {
                opts.from.push(std::path::PathBuf::from(take(
                    args,
                    &mut i,
                    "--from needs a file path",
                )));
            }
            flag if flag.starts_with("--") => {
                eprintln!("Unknown option '{flag}'. See `petal help refactor`.");
                process::exit(1);
            }
            word if opts.operation.is_none() => opts.operation = Some(word.to_string()),
            word if opts.file.is_none() => opts.file = Some(word.to_string()),
            word => {
                eprintln!("Unexpected argument '{word}'. See `petal help refactor`.");
                process::exit(1);
            }
        }
        i += 1;
    }

    CliArgs::without_source(Command::Refactor(opts))
}

/// Split a `--flag=a,b` / `--flag a,b` list value.
fn rule_list(value: &str) -> Vec<String> {
    let rules: Vec<String> = value
        .split(',')
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    for r in &rules {
        if !crate::lint::is_rule(r) {
            // A rule that rewrote old syntax is a migration now.
            let moved = if r == "prefer-pub" {
                Some(crate::migrate::EXPORT_TO_PUB)
            } else {
                crate::migrate::migration(r).map(|m| m.name)
            };
            match moved {
                Some(m) => eprintln!(
                    "'{r}' is not a lint rule: rewriting old syntax is \
                     `petal migrate` (migration '{m}'). See `petal migrate --list`."
                ),
                None => eprintln!("Unknown lint rule '{r}'. See `petal lint --rules`."),
            }
            process::exit(1);
        }
    }
    rules
}

/// `migrate [--check] [--only <name>]… [--list] [<path>…]` — shaped
/// like `fmt`.
fn parse_migrate_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("migrate");
    let mut opts = super::MigrateArgs::default();
    let mut only: Vec<String> = Vec::new();
    let mut only_given = false;
    let mut except: Vec<String> = Vec::new();
    let p = parse_path_args(args, usage, |args, i| {
        let arg = args[*i].as_str();
        let (flag, value) = if arg == "--only" || arg == "--except" {
            let message = format!("Expected a migration after {arg}");
            (arg.to_string(), Some(take(args, i, &message).to_string()))
        } else if let Some(v) = arg.strip_prefix("--only=") {
            ("--only".to_string(), Some(v.to_string()))
        } else if let Some(v) = arg.strip_prefix("--except=") {
            ("--except".to_string(), Some(v.to_string()))
        } else {
            (String::new(), None)
        };
        if let Some(value) = value {
            for name in value.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                if !crate::migrate::is_migration(name) {
                    eprintln!(
                        "Unknown migration '{name}'. See `petal migrate --list`."
                    );
                    process::exit(1);
                }
                if flag == "--only" {
                    only.push(name.to_string());
                } else {
                    except.push(name.to_string());
                }
            }
            only_given |= flag == "--only";
            return true;
        }
        match arg {
            "--check" | "--dry-run" | "--diff" | "-d" => opts.check = true,
            "--list" => opts.list = true,
            "--markdown" => opts.markdown = true,
            "--private" => opts.private = true,
            "--settings" => opts.settings = true,
            _ => return false,
        }
        true
    });
    opts.except = except;
    opts.paths = p.paths;
    opts.inline = p.inline;
    if only_given {
        opts.only = Some(only);
    }
    // `comment-to-doc` is opt-in per file or directory: it runs only when
    // `--only` names it, on the paths given, and its flags need it.
    let docs = opts.only.as_ref().is_some_and(|o| o.iter().any(|m| m == crate::migrate::COMMENT_TO_DOC));
    if (opts.private || opts.settings) && !docs {
        eprintln!("--private and --settings are flags of `--only comment-to-doc`. {usage}");
        process::exit(1);
    }
    if docs && opts.paths.is_empty() && opts.inline.is_none() && !opts.list {
        eprintln!(
            "comment-to-doc runs on the files and directories named: give a path (or `-` for stdin). {usage}"
        );
        process::exit(1);
    }
    CliArgs::without_source(Command::Migrate(opts))
}

/// The paths and `-e` code shared by `fmt` and `lint`. Any argument that is
/// not a flag is a path (a file, or a directory searched for `.ptl` files);
/// `-` reads stdin.
struct PathArgs {
    paths: Vec<String>,
    inline: Option<String>,
}

fn parse_path_args(
    args: &[String],
    usage: &str,
    mut on_flag: impl FnMut(&[String], &mut usize) -> bool,
) -> PathArgs {
    let mut out = PathArgs {
        paths: Vec::new(),
        inline: None,
    };
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-e" {
            out.inline = Some(take(args, &mut i, "Expected code after -e").to_string());
        } else if !on_flag(args, &mut i) {
            if args[i].starts_with('-') && args[i] != "-" {
                eprintln!("Unexpected option '{}'. {}", args[i], usage);
                process::exit(1);
            }
            out.paths.push(args[i].clone());
        }
        i += 1;
    }
    if out.inline.is_some() && !out.paths.is_empty() {
        eprintln!("-e takes no paths. {usage}");
        process::exit(1);
    }
    out
}

/// `fmt [--check] [--diff] [<path>…]` — gofmt/deno-fmt shaped: rewrite in
/// place by default, `.` when no path is given.
fn parse_fmt_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("fmt");
    let mut check = false;
    let mut diff = false;
    let p = parse_path_args(args, usage, |args, i| {
        match args[*i].as_str() {
            "--check" => check = true,
            "--diff" | "-d" => diff = true,
            _ => return false,
        }
        true
    });
    CliArgs::without_source(Command::Fmt {
        paths: p.paths,
        inline: p.inline,
        check,
        diff,
    })
}

fn parse_lint_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("lint");
    let mut opts = super::LintArgs::default();
    let p = parse_path_args(args, usage, |args, i| {
        let arg = args[*i].as_str();
        let value = |i: &mut usize, flag: &str| -> String {
            match arg.split_once('=') {
                Some((_, v)) => v.to_string(),
                None => take(args, i, &format!("Expected a rule list after {flag}")).to_string(),
            }
        };
        match arg {
            "--fix" => opts.fix = true,
            "--json" => opts.json = true,
            "--rules" => opts.list_rules = true,
            "--strict" => opts.strict = true,
            "--lenient" => opts.lenient = true,
            "--single-file" => opts.single_file = true,
            "--ir" => {
                opts.ir = true;
                opts.single_file = true;
            }
            "--error-format" => {
                opts.error_format = parse_error_format(take(
                    args,
                    i,
                    "Expected 'full' or 'bare' after --error-format",
                ))
            }
            "--verify" | "--verify=ir" => opts.verify = Some(crate::lint::VerifyMode::Ir),
            "--verify=strict" => opts.verify = Some(crate::lint::VerifyMode::Strict),
            other if other.starts_with("--verify=") => {
                eprintln!(
                    "Unknown --verify mode '{}' (expected 'ir' or 'strict')",
                    &other["--verify=".len()..]
                );
                process::exit(1);
            }
            other if other == "--rules-include" || other.starts_with("--rules-include=") => {
                opts.rules.include = Some(rule_list(&value(i, "--rules-include")));
            }
            other if other == "--rules-exclude" || other.starts_with("--rules-exclude=") => {
                opts.rules.exclude = rule_list(&value(i, "--rules-exclude"));
            }
            other if other == "--rules-enable" || other.starts_with("--rules-enable=") => {
                opts.rules_enable.extend(rule_list(&value(i, "--rules-enable")));
            }
            _ => return false,
        }
        true
    });
    opts.paths = p.paths;
    opts.inline = p.inline;
    if opts.strict && opts.lenient {
        reject_argument(
            "--strict and --lenient are opposites; pick one".to_string(),
            usage,
        );
    }
    // stdin is one source with no directory around it to walk.
    if opts.paths.iter().any(|p| p == "-") {
        if opts.paths.len() > 1 {
            reject_argument("'-' (stdin) can only be linted on its own".to_string(), usage);
        }
        opts.single_file = true;
    }
    if opts.single_file && opts.inline.is_none() && opts.paths.len() != 1 {
        reject_argument(
            format!(
                "--single-file takes one file (or '-' for stdin), got {}",
                opts.paths.len()
            ),
            usage,
        );
    }
    if opts.single_file
        && let Some(path) = opts.paths.first()
        && crate::source_fs::is_dir(path)
    {
        reject_argument(format!("--single-file takes a file, and '{path}' is a directory"), usage);
    }
    if opts.ir && opts.fix {
        reject_argument("--ir checks JSON IR, which --fix cannot rewrite".to_string(), usage);
    }
    CliArgs::without_source(Command::Lint(opts))
}

/// `test [--filter <text>] [--json] [--list] [--show-output] [--timeout <s>]
/// [<path>…]` — `.` when no path is given.
fn parse_test_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("test");
    let mut opts = super::TestArgs::default();
    let p = parse_path_args(args, usage, |args, i| {
        let arg = args[*i].as_str();
        let value = |i: &mut usize, flag: &str, what: &str| -> String {
            match arg.split_once('=') {
                Some((_, v)) => v.to_string(),
                None => take(args, i, &format!("Expected {what} after {flag}")).to_string(),
            }
        };
        match arg {
            "--json" => opts.json = true,
            "--why" => opts.why = true,
            "--list" => opts.list = true,
            "--show-output" => opts.show_output = true,
            other if other == "--host" || other.starts_with("--host=") => {
                let name = value(i, "--host", "a host name");
                if let Err(message) = super::hosts::find(&name) {
                    reject_argument(message, usage);
                }
                opts.host = Some(name);
            }
            other if other == "--filter" || other.starts_with("--filter=") => {
                opts.filter = Some(value(i, "--filter", "text"));
            }
            other if other == "--timeout" || other.starts_with("--timeout=") => {
                let text = value(i, "--timeout", "a number of seconds");
                match text.parse::<f64>() {
                    Ok(s) if s >= 0.0 && s.is_finite() => opts.timeout = Some(s),
                    _ => {
                        eprintln!("--timeout takes a number of seconds (0 for none), got '{text}'");
                        process::exit(1);
                    }
                }
            }
            _ => return false,
        }
        true
    });
    opts.paths = p.paths;
    opts.inline = p.inline;
    CliArgs::without_source(Command::Test(opts))
}

/// `ir-equal [--json] [--named-args] <a.ptl> <b.ptl>` — the
/// two-file IR comparison. The first path is the original (its spans are what
/// diffs point at), the second the rewritten side.
fn parse_ir_equal_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("ir-equal");
    let mut json = false;
    let mut named_args = false;
    let mut paths: Vec<String> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "--named-args" => named_args = true,
            other if other.starts_with('-') => {
                eprintln!("Unexpected option '{}'. {}", other, usage);
                process::exit(1);
            }
            other => paths.push(other.to_string()),
        }
    }
    if paths.len() != 2 {
        eprintln!("ir-equal takes exactly two files. {}", usage);
        process::exit(1);
    }
    let command = Command::IrEqual {
        json,
        other: paths[1].clone(),
        named_args,
    };
    CliArgs::new(command, SourceInput::File(paths[0].clone()))
}

/// The stages `petal show` takes, in pipeline order.
const STAGES: &str = "tokens, ast, ir, bytecode or static";

/// `show <stage> [<options>] <file>`: the stage is the first word, and each
/// stage has its own options.
fn parse_show_args(args: &[String]) -> CliArgs {
    let usage = help::usage("show");
    let Some(stage) = args.first().map(String::as_str) else {
        reject_argument(format!("show needs a stage: {STAGES}"), &usage);
    };
    let rest = &args[1..];
    let flags: &[&str] = match stage {
        "tokens" | "ast" | "bytecode" => &["--json"],
        "ir" => &["--json", "--all", "--user-only"],
        "static" => &["--json", "--all", "--deps"],
        "graph" => {
            reject_argument(
                "The dataflow graph is `petal graph --dot <file>`".to_string(),
                "",
            )
        }
        other => reject_argument(format!("Unknown stage '{other}': expected {STAGES}"), &usage),
    };
    let mut given: Vec<&str> = Vec::new();
    let source = parse_source_args(rest, MISSING_SOURCE, |args, i| {
        match flags.iter().find(|f| **f == args[*i]) {
            Some(flag) => {
                given.push(flag);
                true
            }
            None => false,
        }
    });
    let has = |flag: &str| given.contains(&flag);
    let json = has("--json");
    let all = has("--all");
    let command = match stage {
        "tokens" => Command::ShowTokens { json },
        "ast" => Command::ShowAst { json },
        "bytecode" => Command::ShowBytecode { json },
        "static" => Command::ShowStatic { json, all, deps: has("--deps") },
        _ => {
            let user_only = has("--user-only");
            if user_only && !json {
                eprintln!(
                    "--user-only requires --json (text output is already filtered; use --all to see everything)"
                );
                process::exit(1);
            }
            if user_only && all {
                eprintln!("--user-only and --all are mutually exclusive");
                process::exit(1);
            }
            Command::ShowIr { json, all, user_only }
        }
    };
    CliArgs::new(command, source)
}

/// `petal why <query> [<run options>] <file>`. The query is the first word
/// that is not an option; the rest is a `petal run` command line.
fn parse_why_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("why");
    const WITH_VALUE: &[&str] = &[
        "-e", "-I", "--seed", "--runs", "--state-storage", "--state", "--from", "--save", "--steps", "--policy",
        "--term",
    ];
    let mut rest: Vec<String> = Vec::new();
    let mut query: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--term" || (query.is_none() && !a.starts_with('-')) {
            if a == "--term" {
                query = Some(take(args, &mut i, "Expected a name after --term").to_string());
            } else {
                query = Some(a.clone());
            }
        } else {
            rest.push(a.clone());
            if WITH_VALUE.contains(&a.as_str()) && i + 1 < args.len() {
                i += 1;
                rest.push(args[i].clone());
            }
        }
        i += 1;
    }
    let Some(mut query) = query else {
        reject_argument("Expected what to ask about and a file".to_string(), usage)
    };
    let has_source = rest.iter().any(|a| a == "-e" || a.ends_with(".ptl") || a == "-");
    if query.ends_with(".ptl") {
        // `petal why main.ptl total`
        match rest.iter().position(|a| !a.starts_with('-') && !a.ends_with(".ptl")) {
            Some(at) if !has_source => {
                let file = std::mem::replace(&mut query, rest.remove(at));
                rest.push(file);
            }
            _ => reject_argument(
                "Expected what to ask about: a name, file.ptl:LINE, or text the program printed"
                    .to_string(),
                usage,
            ),
        }
    } else if !has_source
        && let Some((file, _)) = query.rsplit_once(':')
        && file.ends_with(".ptl")
        && crate::source_fs::exists(file)
    {
        // `petal why main.ptl:12`: the file is the program.
        rest.push(file.to_string());
    }
    let parsed = parse_run_args(&rest);
    let Command::Run(opts) = parsed.command else {
        reject_argument(
            "`petal why` does not run UI apps yet; `petal run --host ui-headless <file>` shows \
             what each frame drew and its state"
                .to_string(),
            "",
        )
    };
    let mut cli = CliArgs::new(Command::Why { query, opts }, parsed.source);
    cli.include_dirs = parsed.include_dirs;
    cli
}

/// `petal affects <name> [--json] [--all] <file>`.
fn parse_affects_args(args: &[String]) -> CliArgs {
    let usage = &help::usage("affects");
    let mut json = false;
    let mut all = false;
    let mut query: Option<String> = None;
    let source = parse_source_args(args, usage, |args, i| {
        match args[*i].as_str() {
            "--json" => json = true,
            "--all" => all = true,
            a if query.is_none() && !a.starts_with('-') && !a.ends_with(".ptl") => {
                query = Some(a.to_string())
            }
            _ => return false,
        }
        true
    });
    let Some(query) = query else {
        reject_argument("Expected the name of a binding or function, and a file".to_string(), usage)
    };
    CliArgs::new(Command::Affects { json, query, all }, source)
}

fn parse_explain_args(args: &[String]) -> CliArgs {
    let mut json = false;
    let mut term: Option<String> = None;
    let source = parse_source_args(args, MISSING_SOURCE, |args, i| {
        match args[*i].as_str() {
            "--json" => json = true,
            "--term" => {
                term = Some(take(args, i, "Expected term name or id after --term").to_string());
            }
            _ => return false,
        }
        true
    });

    let term = term.unwrap_or_else(|| {
        eprintln!("Expected --term <name_or_id>");
        process::exit(1);
    });

    CliArgs::new(Command::Explain { json, term }, source)
}

/// `petal graph`. The query follows from `--direction`, `--slice` and how
/// many `--term`s were given.
fn parse_graph_args(args: &[String]) -> CliArgs {
    let mut json = false;
    let mut terms: Vec<String> = Vec::new();
    let mut forward: Option<bool> = None;
    let mut slice = false;
    let mut dot = false;
    let mut all = false;
    let source = parse_source_args(args, MISSING_SOURCE, |args, i| {
        match args[*i].as_str() {
            "--json" => json = true,
            "--term" => {
                terms.push(take(args, i, "Expected term name or id after --term").to_string());
            }
            "--slice" => slice = true,
            "--dot" => dot = true,
            "--all" => all = true,
            "--direction" => {
                let dir = take(args, i, "Expected back or forward after --direction");
                forward = Some(match dir {
                    "back" | "backward" => false,
                    "forward" => true,
                    other => {
                        eprintln!("Unknown --direction '{other}' (expected back or forward)");
                        process::exit(1);
                    }
                });
            }
            _ => return false,
        }
        true
    });

    if dot && json {
        eprintln!("--dot and --json are two output forms; pick one");
        process::exit(1);
    }
    if all && !(dot && terms.is_empty()) {
        eprintln!("--all goes with --dot and no --term: it adds builtin terms to the whole graph");
        process::exit(1);
    }
    if terms.is_empty() {
        if !dot {
            eprintln!("Expected at least one --term <name_or_id>, or --dot for the whole graph");
            process::exit(1);
        }
        if slice || forward.is_some() {
            eprintln!("--slice and --direction need a --term to start from");
            process::exit(1);
        }
        return CliArgs::new(Command::GraphDot { all }, source);
    }
    if slice && forward == Some(true) {
        eprintln!("--slice is a backward query; it cannot be combined with --direction forward");
        process::exit(1);
    }

    let query = match (forward.unwrap_or(false), terms.len()) {
        (true, _) => GraphQuery::Dependents,
        (false, 1) if !slice => GraphQuery::Provenance,
        (false, _) => GraphQuery::Slice,
    };

    CliArgs::new(Command::Graph { json, dot, terms, query }, source)
}
