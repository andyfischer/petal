//! `petal --help`, `petal help`, `petal help <command>` and
//! `petal help <topic>`.
//!
//! A topic is a guide from the repository's `docs/standard-docs/`, which the
//! build embeds whole (`core/build.rs`, [`STANDARD_DOCS`]) so that the docs
//! travel with the binary: an agent in any project can read them with no
//! checkout of this repository. A command's page wins over a topic of the
//! same name; any other word names the guide whose file name contains it.
//!
//! The top-level page is a one-line-per-command index, grouped by what the
//! user is trying to do; everything a command actually accepts lives on its
//! own page, reached with `petal help <command>` or `petal <command> --help`.
//! The layout follows `git help`: a short usage line, grouped summaries, and
//! man-page-shaped NAME / SYNOPSIS / DESCRIPTION / OPTIONS sections per
//! command.

use std::process;

/// The top-level command index. Each entry is a command name and the
/// one-line summary shown next to it; the groups are the sections of the
/// index page.
const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "run and check programs",
        &[
            ("run", "Execute a program"),
            (
                "lint",
                "Check programs without running them, and report better spellings",
            ),
            ("test", "Run the test blocks of files and directories"),
            ("bench", "Measure what a call of a named function costs"),
            ("lsp", "Serve the language server over stdio"),
            ("mcp", "Serve the language tools to coding agents over MCP"),
        ],
    ),
    (
        "manage a project's packages",
        &[
            ("init", "Start a project: write a petal.toml"),
            ("add", "Add a dependency and install it"),
            ("remove", "Remove a dependency"),
            ("install", "Fetch dependencies and write petal.lock"),
            ("update", "Re-resolve locked dependencies"),
            ("vendor", "Copy git dependencies into vendor/"),
            ("bundle", "Emit a program's packages as one JSON document"),
            (
                "packages",
                "Show the project's dependency graph and available libraries",
            ),
            (
                "doc",
                "Show the documented public surface of a package, module or file",
            ),
        ],
    ),
    (
        "tidy and compare source",
        &[
            ("fmt", "Rewrite files in the canonical layout"),
            (
                "migrate",
                "Rewrite old syntax and old imports into the current form",
            ),
            ("suggest", "Suggest safe refactors for a file"),
            (
                "refactor",
                "Carry out a refactor that changes behaviour",
            ),
            ("ir-equal", "Compare two files' compiled IR for equivalence"),
        ],
    ),
    (
        "explore changes without touching the working tree",
        &[(
            "session",
            "Work in a named overlay of the project; commit it when ready",
        )],
    ),
    (
        "inspect the compiler's work",
        &[
            (
                "show",
                "Display one stage: tokens, ast, ir, bytecode or static",
            ),
        ],
    ),
    (
        "trace values and dataflow",
        &[
            ("explain", "Show the value chain that produced a term"),
            ("graph", "Walk the dataflow graph from terms, or draw it as DOT"),
            (
                "propose-edit",
                "Propose source edits that change an emitted value",
            ),
        ],
    ),
];

/// Print the top-level index. `to_stdout` is true when help was asked for and
/// false when it is the reaction to a bad command line.
pub(super) fn print_usage(to_stdout: bool) {
    let mut out = String::from(
        "usage: petal [--version] [--help] <command> [<options>] <file>\n\n\
         These are the Petal commands used in various situations:\n",
    );
    for (group, commands) in GROUPS {
        out.push_str(&format!("\n{group}\n"));
        for (name, summary) in *commands {
            out.push_str(&format!("   {name:<16} {summary}\n"));
        }
    }
    out.push_str(
        "\n\
         'petal <file>' is shorthand for 'petal run <file>', and every command\n\
         that compiles also takes '-e <code>' in place of a file and '-I <dir>'\n\
         to add a directory of packages. The nearest petal.toml above a file\n\
         is found without a flag. Any command runs in a session with\n\
         '--session <name>' or PETAL_SESSION=<name>.\n\n\
         See 'petal help <command>' to read about a specific command.",
    );
    if !STANDARD_DOCS.is_empty() {
        out.push_str("\n\nGuides, printed by 'petal help <topic>' (any part of the name will do):\n");
        for (name, text) in STANDARD_DOCS {
            out.push_str(&format!("   {:<16} {}\n", topic_to_ask(name), doc_title(text)));
        }
        out.pop();
    }
    let packages: Vec<&str> = crate::bundled::BUNDLED_PACKAGES.iter().map(|p| p.name).collect();
    if !packages.is_empty() {
        out.push_str(&format!(
            "\n\nPackage documentation is 'petal doc <package>' ('--brief' for an index),\n\
             for the built-in packages ({}) and any other.",
            packages.join(", ")
        ));
    }
    if to_stdout {
        println!("{out}");
    } else {
        eprintln!("{out}");
    }
}

/// Print `petal help <command>`, or explain that there is no such command.
/// Exits the process either way — help is always the whole invocation.
pub(super) fn print_command_help(name: &str) -> ! {
    if let Some(message) = removed_command(name) {
        eprintln!("{message}");
        process::exit(1);
    }
    match page(name) {
        Some(text) => {
            let mut out = text.replace("{COMMON}", COMMON).trim_end().to_string();
            let guides = matching_docs(name);
            if !guides.is_empty() {
                let names: Vec<String> =
                    guides.iter().map(|(n, _)| format!("'petal help {}'", topic_to_ask(n))).collect();
                out.push_str(&format!("\n\nGUIDES\n       {}", names.join(", ")));
            }
            print_page(&out);
            process::exit(0);
        }
        None => {
            let matches = matching_docs(name);
            // A short word is part of many names ('ui' is in 'guide'): a
            // package of that name wins over a guide that only contains it.
            let exact = matches.len() == 1 && is_exact_topic(matches[0].0, name);
            if !exact && crate::bundled::package(name).is_some() {
                eprintln!(
                    "petal: '{name}' is a package. Its documentation is 'petal doc {name}' \
                     ('petal doc --brief {name}' for one line per item)."
                );
                process::exit(1);
            }
            match matches.as_slice() {
                [(_, text)] => {
                    print_page(&guide_text(text));
                    process::exit(0);
                }
                [] => {}
                several => {
                    eprintln!("petal: '{name}' names more than one guide:");
                    for (n, _) in several {
                        eprintln!("   {}", topic_name(n));
                    }
                    process::exit(1);
                }
            }
            match closest_command(name) {
                Some(c) => eprintln!(
                    "petal: '{name}' is not a petal command or guide. Did you mean '{c}'? See 'petal help'."
                ),
                None => eprintln!("petal: '{name}' is not a petal command or guide. See 'petal help'."),
            }
            process::exit(1);
        }
    }
}

/// Print a help page or guide to stdout. A reader that stops early
/// (`petal help language | head`) closes the pipe: that ends the output
/// quietly instead of panicking as `println!` would.
fn print_page(text: &str) {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{text}").and_then(|_| stdout.flush());
}

/// The guides `docs/standard-docs/` held at build time: `(file name, text)`,
/// sorted by file name.
pub(super) static STANDARD_DOCS: &[(&str, &str)] =
    include!(concat!(env!("OUT_DIR"), "/standard_docs.rs"));

/// Whether `word` names guide `file` exactly (its topic or its file name).
fn is_exact_topic(file: &str, word: &str) -> bool {
    let word = word.to_lowercase();
    topic_name(file).to_lowercase() == word || file.to_lowercase() == word
}

/// A guide's topic: its file name without the extension.
fn topic_name(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// A guide's one-line description: its first Markdown heading, else its
/// first non-empty line.
fn doc_title(text: &str) -> &str {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && *l != "---");
    let first = lines.next().unwrap_or("");
    text.lines()
        .find_map(|l| l.strip_prefix("# "))
        .unwrap_or(first)
        .trim()
}

/// The guides `word` names. A topic equal to the word (case aside) is the
/// only match; otherwise every guide whose file name contains it.
fn matching_docs(word: &str) -> Vec<(&'static str, &'static str)> {
    matching_in(STANDARD_DOCS, word)
}

fn matching_in(
    docs: &[(&'static str, &'static str)],
    word: &str,
) -> Vec<(&'static str, &'static str)> {
    let word = word.to_lowercase();
    if word.is_empty() {
        return Vec::new();
    }
    if let Some(exact) = docs
        .iter()
        .find(|(n, _)| topic_name(n).to_lowercase() == word || n.to_lowercase() == word)
    {
        return vec![*exact];
    }
    let by_name: Vec<_> =
        docs.iter().filter(|(n, _)| n.to_lowercase().contains(&word)).copied().collect();
    if !by_name.is_empty() {
        return by_name;
    }
    // No file name has it: a guide's title may ('modules' is in "Modules
    // and packages", the guide packages.md).
    docs.iter().filter(|(_, t)| doc_title(t).to_lowercase().contains(&word)).copied().collect()
}

/// How to ask for guide `file` by name: its topic, or its file name when a
/// command of the same name would take the topic (`packages`).
fn topic_to_ask(file: &str) -> &str {
    let topic = topic_name(file);
    if page(topic).is_some() { file } else { topic }
}

/// A guide as printed: without the Markdown comment lines (`[//]: # "…"`)
/// a generated guide opens with.
fn guide_text(text: &str) -> String {
    let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with("[//]: #")).collect();
    kept.join("\n").trim().to_string()
}

/// Is `name` a command with a help page? Used to decide whether a bare
/// `petal help <word>` is a topic or a typo.
pub(super) fn is_command(name: &str) -> bool {
    page(name).is_some()
}

/// What to say about a command that had another name or place: the command
/// line that does its work now. `None` for any other word.
pub(super) fn removed_command(name: &str) -> Option<String> {
    let now = match name {
        "check" => {
            return Some(
                "'petal check' is now part of 'petal lint', which compiles and checks each \
                 program before running its rules. Use 'petal lint --single-file <file>' \
                 for one file, 'petal lint' for the current directory, or \
                 'petal lint -e <code>'. See 'petal help lint'."
                    .to_string(),
            );
        }
        "fix-imports" => {
            return Some(
                "'petal fix-imports' is two commands now. 'petal migrate --only old-imports' \
                 rewrites old import lines, and 'petal lint --fix' adds missing imports. \
                 See 'petal help migrate' and 'petal help lint'."
                    .to_string(),
            );
        }
        "migrate-old-code" => "migrate",
        "apply-change" => "refactor",
        "show-tokens" => "show tokens",
        "show-ast" => "show ast",
        "show-ir" => "show ir",
        "show-bytecode" => "show bytecode",
        "show-static" => "show static",
        "show-graph" => "graph --dot",
        _ => return None,
    };
    let page = now.split(' ').next().unwrap_or(now);
    Some(format!("'petal {name}' is now 'petal {now}'. See 'petal help {page}'."))
}

/// A command's usage, read off its page's SYNOPSIS so that the two cannot
/// disagree: `Usage: petal fmt …`, with the further forms on lines of their
/// own. Empty for a name with no page.
pub(super) fn usage(name: &str) -> String {
    let Some((_, rest)) = page(name).and_then(|p| p.split_once("SYNOPSIS\n")) else {
        return String::new();
    };
    let synopsis = rest.split("\nDESCRIPTION").next().unwrap_or(rest).trim();
    format!("Usage: {synopsis}")
}

fn page(name: &str) -> Option<&'static str> {
    Some(match name {
        "run" => RUN,
        "help" => HELP,
        "version" => VERSION,
        "bench" => BENCH,
        "fmt" => FMT,
        "lint" => LINT,
        "test" => TEST,
        "migrate" => MIGRATE,
        "suggest" => SUGGEST,
        "refactor" => REFACTOR,
        "ir-equal" => IR_EQUAL,
        "explain" => EXPLAIN,
        "show" => SHOW,
        "graph" => GRAPH,
        "propose-edit" => PROPOSE_EDIT,
        "lsp" => LSP,
        "mcp" => MCP,
        "packages" => PACKAGES,
        "doc" => DOC,
        "init" => super::pm::INIT,
        "add" => super::pm::ADD,
        "remove" => super::pm::REMOVE,
        "install" => super::pm::INSTALL,
        "update" => super::pm::UPDATE,
        "vendor" => super::pm::VENDOR,
        "bundle" => super::pm::BUNDLE,
        "session" => super::session::SESSION,
        _ => return None,
    })
}

/// The `-I` / `-e` paragraph every compiling command repeats.
const COMMON: &str = "\
COMMON OPTIONS
       -e <code>
              Read the program from the command line instead of a file.

       -I <dir>
              Add a directory to search for packages: a directory holding a
              petal.toml, or a directory of such packages. Repeatable; the
              PETAL_PATH directories are searched the same way. No flag is
              needed for a dependency named in the nearest petal.toml above
              the file, for a bundled package (ui, bloom, vec2, ...), or
              for a file imported relatively ('import ./x').
";

const BENCH: &str = "\
NAME
       petal-bench - Measure what a call of a named function costs

SYNOPSIS
       petal bench --fn <name> [--fn <name>]... [<options>] <file>
       petal bench --fn <name> [--fn <name>]... [<options>] -e <code>

DESCRIPTION
       Runs <file> the way 'petal run' does, repeatedly, and reports for each
       named function what one call cost, over the calls the script itself
       makes: how many there were, instructions per call, and milliseconds
       per call (mean, minimum, median, 95th percentile), then heap
       allocations, list/record copies, and garbage collections per call.

       Everything is measured twice, with the optimizer on and with it off,
       and the last column is the optimized figure relative to the
       unoptimized one. The two runs differ only in the optimizer: memoization
       and every other part of the run policy are the same on both sides, and
       the first is optimized even when PETAL_OPT=off or PETAL_POLICY=baseline
       is set.

       Each figure comes in two forms. The headline is inclusive: the
       function and everything it calls. 'self' leaves out the user functions
       it calls (builtins it calls stay in). For a recursive function the
       inclusive figures are per outermost call, so nothing is counted twice,
       and the self figures are per call.

       The file is run once as a warm-up, then again until about one second
       has passed, for each of the two measurements. Every run starts from
       scratch, as a separate 'petal run' would. The script's own output is
       not printed. A run that fails ends the command with the error and no
       report.

       <name> is a function's name as written in the source, wherever it is
       declared: at the top level, inside another function, or in an imported
       module. A bare method name selects that method on every class
       ('area'); 'Class.method' selects one. Several functions with the same
       name are reported separately, each with the file and line it is
       declared at. A name that matches nothing is an error; a function that
       exists and is never called is reported as such.

       Timing a call is not free: about 50 ns for each call of a benched
       function and for each user function it calls directly. The report
       states the figure measured on this machine. It is inside the times
       shown, so a function that does only a few instructions' work reads
       as mostly overhead; its instruction count is exact regardless.

OPTIONS
       --fn <name>
              A function to measure. Repeatable; at least one is required.

       --iters <n>
              Run the file exactly <n> times per measurement (after the
              warm-up) rather than for about a second.

       --json
              Print the report as one JSON object: 'runs' (per measurement:
              policy, run count, ms per run, ms to lower, instructions per
              run), 'timer_overhead_ns', and 'functions', each with 'opt',
              'no_opt' and 'delta_pct'. Per-call values are null for a
              function that was never called. Errors are JSON too.

       --seed <n>
              Seed every run's PRNG, so a script that calls random() makes
              the same calls on each run. Decimal or 0x-hex.

{COMMON}";

/// The canonical `&'static` spelling of a command name, for messages that
/// outlive the argument vector. `None` when `name` is not a command.
pub(super) fn command_name(name: &str) -> Option<&'static str> {
    command_names().find(|c| *c == name)
}

/// Every command in the index, in index order.
fn command_names() -> impl Iterator<Item = &'static str> {
    GROUPS
        .iter()
        .flat_map(|(_, commands)| commands.iter().map(|(name, _)| *name))
}

/// The command `word` is most plausibly a typo of: the nearest by edit
/// distance, when it is near enough (a third of the word, at least one edit)
/// to be a slip rather than a different word. A unique command that `word` is
/// a prefix of counts too (`sugg`).
pub(super) fn closest_command(word: &str) -> Option<&'static str> {
    let mut prefixed = command_names().filter(|c| word.len() >= 3 && c.starts_with(word));
    if let (Some(only), None) = (prefixed.next(), prefixed.next()) {
        return Some(only);
    }
    crate::diagnostic::closest(word, command_names(), (word.chars().count() / 3).max(1))
}

const HELP: &str = "\
NAME
       petal-help - List the commands, explain one, or print a guide

SYNOPSIS
       petal help [<command> | <topic>]

DESCRIPTION
       With no argument, lists every command with a line about it, then the
       guides. With a command, prints its page, as 'petal <command> --help'
       does, and names any guide about it.

       Any other word prints a guide: one of the Markdown files built into
       the binary from the Petal repository's docs/standard-docs/. The word
       may be any part of the guide's file name: 'petal help language' prints
       language-guide.md. A word that matches several guides lists them.
";

const VERSION: &str = "\
NAME
       petal-version - Print the version of this binary

SYNOPSIS
       petal version

DESCRIPTION
       Prints the version with the commit and the date it was built from.
       'petal --version' and 'petal -V' do the same.
";

const RUN: &str = "\
NAME
       petal-run - Execute a program

SYNOPSIS
       petal run [<options>] <file>
       petal run [<options>] -e <code>
       petal <file>

DESCRIPTION
       Checks <file>, then runs it. 'petal <file>' with no subcommand is
       shorthand for this command, and accepts the same options.

       The check is the compile check 'petal lint' does, and its findings
       are printed the same way. A program with a check error is not run: no line of it
       executes, whether or not the line at fault would have been reached.
       Warnings are printed and the program runs.

       This command provides the core builtins and the builtin packages
       (vec2, noise, color, json, io, autodiff) only. A script that
       imports a host's interface, such as 'ui', checks clean but is refused
       here before it starts, naming the natives or the interface this host
       lacks: run it with that host's runner (petal-sdl for 'ui').

       The nearest petal.toml is found by walking up from <file>, and its
       [dependencies] are importable by their keys with no flag. A git
       dependency the program imports is installed first if it is missing
       or petal.lock is out of date (see 'petal help install';
       PETAL_OFFLINE=1 forbids it).

OPTIONS
       --json
              Print one JSON object on stdout and nothing else: 'output'
              (what the program printed), 'observations' and 'channels' with
              --report observe or emits, and the error's fields ('message',
              'phase', 'line', ...) if the run failed. An error found before
              the run starts is the error object alone.

       --record-trace <path>
              Write the execution trace to <path>.

       --ir   Load <file> as JSON IR ('show ir --json' output) rather than
              source. Use '-' to read the IR from stdin.

       --report <name>[,<name>...]
              Report on the run after it ends. Repeatable.

              observe  (stdout) the last value bound to every named
                       variable, keyed by function-qualified name: an
                       fn-local 'x' inside 'fn f' reads as 'f.x'. The
                       prelude's bindings are left out. Printed even when
                       the run errors.
              emits    (stdout) every buffered emit (push_output, draw
                       commands) with the call that produced it, its
                       location and per-argument edit info.
              profile  (stderr) instructions, builtin calls and collections,
                       counted from the first instruction: the opcode and
                       builtin histograms, instructions per function, native
                       time by native and by calling line, the native calls
                       of a microsecond or longer, and heap allocations by
                       line. 'profile:<us>' lists the native calls that took
                       at least that many microseconds instead.
              dups     (stderr) copy-on-write duplications and heap
                       allocations.
              effects  (stderr) each native whose behavior differs from the
                       effect row it declared at registration:
                       under-declared (a bug) or over-declared. See
                       docs/usage/ffi.md#catching-it-with-the-effect-audit.
              static   (stderr) the static audit: watches the dynamic inputs
                       (host bindings, host data, resources, output,
                       effects, the random stream, state, and any native not
                       registered constant) while each top-level term that
                       'petal show static' calls static is evaluated, and
                       names the declaration, the input and the call of
                       every one touched. Exits with status 1 if there was
                       one.

       --static-only
              Evaluate only the top-level statements that are static, skipping
              every other one, under the same audit. Static code calls no host
              native, so this builds the constant tables of a script whose
              host is not there. An error raised by the build is a failure.

       --policy <name>
              Run under a named run policy: fast, baseline (no optimizer,
              no memoization), explain, or replay, optionally followed by
              modifiers such as -memo, +gate or -static. Without the flag
              (and without PETAL_POLICY), run uses fast-memo-static: a script
              that runs once and exits has no later run for a memoized call
              to be replayed in or a kept static value to be reused in. With
              --runs the default is fast. Output must be
              identical under every policy, so a difference is a bug in the
              layer the two policies differ by. PETAL_POLICY=<name> does the
              same for every command and embedder; the flag wins.

       --no-opt
              Same as --policy baseline.

       --runs <n>
              Run the script n times on one stack, each from the top, the way
              a host runs it every frame: state, memo records and static
              values carry from one run to the next, and the default policy
              is fast. The first run that fails ends the session.

       --seed <n>
              Seed the PRNG so random() replays. Decimal or 0x-hex.
              PETAL_SEED=<n> does the same for every command; the flag wins.

       --state-storage <file>
              Keep 'state' between runs: load every state value from <file>
              before the run and save them to it after, creating the file if
              needed. Run 'state hits = 0; hits += 1; print(hits)' twice with
              the same file and it prints 1, then 2. The file is JSON. A value
              that cannot be stored (a function, a host handle) is left out
              with a warning; a file that is not valid state storage, or that
              another script wrote, is an error and is left untouched. A run
              that fails does not write the file.

              Without this option every run starts from the initial values,
              and a script that declares any 'state' gets a warning on stderr
              saying so. Under a session the file is read and written
              through the session, like any project file.

       --state <name>, --no-state
              Under a session (--session or PETAL_SESSION) a run keeps its
              state in the session without --state-storage: the state called
              <name> ('default' when absent) is loaded before the run and
              saved after one that finishes, unless it is frozen, in which
              case every run replays from it. --no-state runs from the
              initial values and saves nothing. See 'petal help session'.

       --error-format full|bare
              'bare' prints only the error message on stderr, with no
              [line N, column M] suffix and no echoed source line or caret,
              so two sources differing only in layout fail identically.

{COMMON}
SEE ALSO
       petal help lint, petal help install, petal help show,
       petal help modules
";


const MIGRATE: &str = "\
NAME
       petal-migrate - Rewrite old syntax and old imports into the current
       form

SYNOPSIS
       petal migrate [--check] [--markdown] [--only <migration>[,...]]...
                     [--except <migration>[,...]]... [-I <dir>]...
                     [<path>...]
       petal migrate --only comment-to-doc [--private] [--settings]
                     <path>...
       petal migrate -e <code>
       petal migrate -
       petal migrate --list

DESCRIPTION
       When the language changes a form, this command rewrites code written
       in the old form into the new one. The other commands (fmt, lint --fix,
       refactor) only handle the current syntax, so code in an old form
       is migrated first. A compile warning about a deprecated form, and the
       error for a removed one, say to run this command.

       Migrates every .ptl file under the given paths (directories are
       searched recursively, skipping dot-directories, node_modules, target,
       temp, out and dist; the default is the current directory) and
       rewrites them in place, printing each file it changed and what it did
       there, then a summary: per migration, how many sites in how many
       files. Each migration rewrites only its old form and leaves
       everything else as written (re-padding a trailing comment it would
       push out of its column); the result is not reformatted, except by
       end-lines, which formats the file first.

       One run at the root of a project migrates code that has run none of
       the migrations (old #f80 colors, // comments, elsif, end lines): the
       old forms are read with a lexer and a parser of their own.

       The migrations run in this order ('petal migrate --list'
       shows each with the date it was added and what it replaces):

       colour-literals
              a color literal is written :f80: each #f80 color token becomes
              :f80. Strings, raw strings and comments are not tokens and are
              left as written. A # color directly after a value or a name
              (fn bg() #fff end), where a ':' would be a separator, is
              reported and left for a hand edit: write (:fff). The old form
              is an error now (# starts a comment), so this runs first
       hash-comments
              a line comment starts with #: '// note' becomes '# note' (a
              space is added when there was none, '/// doc' becomes
              '## doc', and petal-lint-ignore and the other directives
              follow). A // in a string or a raw string is left as written,
              and so is a /* ... */ comment. A // comment line in element
              children becomes a hole that holds a /* ... */ comment, since
              a # line there is text; one between two lines of text is
              reported and left for a hand edit. A // after an element on
              its line never was a comment: it is text, stays, and is
              reported once
       else-if-nesting
              'else if' continues the if chain, so the old nesting form
              'else if ... end end' (an if inside an else, each with its
              end) has an end too many and no longer parses. Where the
              nested if is all the else holds, its own end is removed; where
              the else holds more, the if moves to the line after 'else',
              where it stays nested. The compiled program must be the same,
              or nothing is written
       elsif-to-else-if
              the deprecated keyword 'elsif' becomes 'else if'
       at-rebind
              the removed rebind operator: f(@x) becomes x = f(x). An @x
              inside a larger expression lifts its call into an assignment
              on the line before the statement (let r = g(f(@x)) becomes
              x = f(x), then let r = g(x)), as the operator did. An @ that
              was not liftable (two in one call, a while condition, a match
              arm), or whose statement shares its line with other code, is
              reported and left for a hand edit
       export-to-pub
              the deprecated modifier 'export' becomes 'pub'
       const-decl-deprecated
              const X = e becomes let X = const(e)
       config-let-deprecated
              config let, which was removed: config let X = v becomes
              let X = tunable(v), or only config is dropped when v is
              already a tunable(...) call
       state-key-deprecated
              state(key), which was removed: state(key) x = e becomes
              memo(key) x = e when nothing writes x and e is built from its
              key alone (no calls). Any other state(key) is reported and left
              for a hand edit: a keyed loop (for t in xs key t.id do), a
              top-level state var holding a Map, or plain state (kept per
              call path)
       comment-to-doc
              opt-in: runs only when --only names it, on the paths given.
              The whole-line comment block directly above a pub declaration
              (any top-level declaration with --private) becomes its
              @doc(...), and a file's opening comment block, followed by a
              blank line, its @module_doc(...). Section rulers, TODO, NOTE
              and FIXME blocks, licence and shebang lines, and comments in
              bodies stay comments; a block that mixes a note with text is
              reported and left for a hand edit. One line with no braces,
              quotes or backslashes is a plain string, anything else a raw
              string. Every file it changes is printed as a diff. The output
              must compile to IR equivalent to the input's
       end-lines
              indentation closes a block, so the 'end' on a line of its own
              goes. The file is formatted first (as 'petal fmt' does: a file
              whose indentation disagrees with its ends is indented by
              them), then each 'end' alone on its line is deleted, and
              'end)', 'end]' and 'end}' keep the bracket. A comment after a
              deleted 'end' stays, on its own line. Kept: an 'end' on the
              line of its block (if c then a else b end), 'end,' between two
              arguments, 'end |> f', the 'end' of an empty block, an 'end'
              before a line that starts with an operator, and any other
              'end' the parse needs. The result must parse to the same AST,
              or the file keeps its ends and is listed as skipped. 'end'
              is still the language: this migration is a change of layout,
              and '--except end-lines' leaves it out
       old-imports
              import lines for the current module system. It runs last, over
              the whole batch, so it sees every file already migrated:

              'import level' becomes 'import ./level' when level.ptl sits
              beside the importing file and no package is called 'level'; a
              loose file found through -I <dir> becomes the relative path to
              it ('import ../shared/rng').

              'import ./../lib/x' becomes 'import ../lib/x'. The parser
              rejects the first spelling, so this is done before the other
              migrations read the file.

              'import m: *' becomes 'import m', which binds every export.

              'import m: a' in a file that also writes 'm.b' gains a plain
              'import m': a selective import no longer binds the qualifier.

              'import creative' is deleted: core declares those builtins.

              A path that resolves as a package is never rewritten. Adding
              an import a file is missing is not a migration: 'petal lint
              --fix' does that.

       Running it again changes nothing. If a file compiles before it is
       migrated, it must compile after, or nothing is written for it and the
       error is reported (a migration bug). A file that does not parse is
       reported and skipped.

       A file that a gate keeps a migration from is listed after the
       summary, with the migration and the reason, and the command exits 1.
       Nothing is written for such a file, except that a file only
       end-lines could not convert is written as the other migrations left
       it.

       With --markdown the migrations run over the ```petal fences of
       Markdown files. A fence that parses gets every selected migration;
       one that only lexes (it elides code) gets colour-literals,
       hash-comments and elsif-to-else-if; one that does not lex is left as
       written. 'print(x) // expected' becomes 'print(x) # expected'. A
       fence tagged no-migrate ('```petal ignore no-migrate') is left alone.

       To keep one site in its old form, put
       '# petal-lint-ignore <migration>' on the line before it or at the
       end of its line ('# petal-lint-ignore-file <migration>' for a whole
       file): the same comment that silences the compiler's warning there.

OPTIONS
       --check, --diff, -d, --dry-run
              Write nothing. Print what would change as a unified diff and
              exit 1 if any file would change.

       --only <migration>[,<migration>...]
              Run only the named migrations. Repeatable.

       --except <migration>[,<migration>...]
              Run every migration but the named ones. Repeatable.

       --private
              comment-to-doc: convert the comments of every top-level
              declaration, not only the pub ones.

       --settings
              comment-to-doc: the trailing comment of a tunable let
              (let g = tunable(9.8)   # m/s^2) becomes its @doc, written
              before it on its line.

       --markdown
              Migrate the ```petal fences of Markdown files: directories are
              searched for .md files instead of .ptl. A .md file named on
              the command line is read as Markdown without the flag.

       --list List the migrations and exit.

       -I <dir>
              A directory of packages (or a package), as for 'petal run':
              the compile check and old-imports resolve against it.

       -e <code>
              Migrate the given code and print the result (with --check, the
              diff).

EXIT STATUS
       0 on success; 1 when a file could not be read, parsed or migrated
       (a gate kept a migration from it), or, with --check, when a file
       would change. Sites left for a hand
       edit are listed on stderr and do not change the status.

EXAMPLES
       petal migrate .
       petal migrate --check src/
       petal migrate --only const-decl-deprecated,config-let-deprecated game/
       petal migrate --except end-lines .
       petal migrate --markdown docs/
       petal migrate --only comment-to-doc --check lib/
       petal migrate -e 'const N = 4'

SEE ALSO
       petal help lint, petal help modules, docs/dev/migrations.md
";

const FMT: &str = "\
NAME
       petal-fmt - Rewrite files in the canonical layout

SYNOPSIS
       petal fmt [--check] [--diff] [<path>...]
       petal fmt -e <code>
       petal fmt -

DESCRIPTION
       Formats every .ptl file under the given paths (directories are
       searched recursively, skipping dot-directories, node_modules and
       target; the default is the current directory) and rewrites them in
       place. There are no style options: one layout, like gofmt.

       What it changes is whitespace only: indentation (2 spaces per open
       construct), spacing within a line (one space around binary operators
       and after commas and colons, none inside brackets or before commas),
       trailing whitespace, runs of blank lines (at most one), and the final
       newline. It never wraps lines, reorders code, or touches the inside of
       strings or JSX text. Choices about which code to write belong to
       'petal lint', and rewriting an old syntax (the deprecated modifier
       'export', say) to 'petal migrate'.

       Annotations stay where they were written: '@tunable(0, 10) let x = 4'
       on one line, '@const' on a line of its own above a long table. The
       '@' is kept tight to its name and the arguments are spaced like a
       call's; fmt never moves an annotation onto or off its declaration's
       line.

       Alignment is kept. A run of spaces that lines a token up with one on
       the line above or below (a table of records, a column of =), a
       repeated double space that groups arguments, a trailing comment's
       column, and a continuation line lined up under its open bracket all
       survive, moving only as far as the code they hang from moves.

       Indentation delimits blocks, so fmt keeps the block structure the
       file parses to and only normalises how deep each level is indented.
       A block closed by 'end' and one closed by its indentation are laid
       out the same; fmt adds and removes no 'end'. Tabs in indentation
       become spaces. A file whose indentation disagrees with its 'end's
       (code from before indentation delimited blocks) is indented by them.

       Every result is checked before it is written: the formatted text must
       lex to exactly the original tokens and parse to the same program. A
       file that does not parse is reported and left alone.

       To keep lines exactly as written, put '# petal-fmt-ignore' on the
       line before one line, or wrap a region in '# petal-fmt-off' and
       '# petal-fmt-on'. '# petal-fmt-ignore-file' anywhere in a file skips
       the whole file.

OPTIONS
       --check
              Write nothing; list the files that would change and exit 1 if
              there are any. For CI.

       --diff, -d
              Write nothing; print a unified diff of what would change. Exits
              1 if anything would.

       -e <code>
              Format inline code and print the result.

       -      Read source from stdin and print the result.

SEE ALSO
       petal help lint
";

const TEST: &str = "\
NAME
       petal-test - Run the test blocks of files and directories

SYNOPSIS
       petal test [--filter <text>] [--json] [--list] [--show-output]
                  [--timeout <seconds>] [<path>...]
       petal test [<options>] -e <code>

DESCRIPTION
       A test is a block at the top level of a file:

              test \"a hit costs one life\" do
                expect_eq(after_hit(3), 2)

       'petal run' never runs it. 'petal test' finds the test blocks of
       every .ptl file under the given paths (the default is the current
       directory; a file with no test block is passed over), runs each one,
       and prints a line per test and a summary. It exits 1 when a test
       fails, raises or times out, or a file with tests cannot be run, and
       0 otherwise.

       Each test runs in isolation: the file's top level runs first, on a
       stack of its own, so its functions and its var and state bindings
       exist with their initial values, and then the test's body. Nothing
       one test writes reaches another. A file is run as the entry of its
       own program, with its imports and its project's petal.toml resolved
       as 'petal run' resolves them; only the tests written in that file
       are run, so a test in a module runs once, when the module's own file
       is reached.

       Inside a test, expect(condition, message?), expect_eq(actual,
       expected, message?) and expect_near(actual, expected, tolerance,
       message?) record a failure with its file and line and both values,
       and the test carries on to its end. assert and assert_eq, and any
       runtime error, stop the test where they are and are reported as an
       error. What a test prints is shown when it fails.

       A file whose imports need a host (ui, a game engine's package) cannot
       be run here and is reported as such; run its tests with that host's
       test runner.

OPTIONS
       --filter <text>
              Run only the tests whose name contains <text>.

       --list
              Print the tests that would run, and run nothing.

       --show-output
              Print what every test printed, not only the failing ones.

       --timeout <seconds>
              Stop a test that runs longer than this and report it as an
              error. The default is 60; 0 is no limit.

       --json
              Print one JSON document on stdout instead of the report:
              a summary, and per file its tests with their status
              (passed, failed, error), failures (file, line, column,
              check, message, actual, expected), error, output and
              duration_ms. The exit status is unchanged.

{COMMON}
SEE ALSO
       petal help testing
";

const LINT: &str = "\
NAME
       petal-lint - Check programs without running them, and report better
       spellings

SYNOPSIS
       petal lint [<options>] [<path>...]
       petal lint --single-file [<options>] <file>
       petal lint [<options>] -e <code>
       petal lint --ir [--json] <file>
       petal lint --rules

       <options>: [--fix [--verify[=ir|strict]]] [--json] [--strict | --lenient]
                  [--rules-include=<rules>] [--rules-exclude=<rules>]
                  [--rules-enable=<rules>] [--error-format full|bare] [-I <dir>]...

DESCRIPTION
       The one command that asks whether code is right without running it.
       Every .ptl file under the given paths is linted (the default is the
       current directory; dot-directories, node_modules and target are
       skipped), in two stages:

       1. The compile check. Each program is lexed, parsed, compiled,
          type-checked and lowered to bytecode, exactly as 'petal run' does
          before it starts, and stops there. Its findings print to stderr
          with a source caret. An error is a line that fails whenever it
          runs, such as a call to or read of a name nothing defines, or a
          call whose argument count no overload accepts; 'run' refuses a
          program that has one. Everything else (a type mismatch against an
          annotation, a discarded result) is a warning.

       2. The rules. Named rules over the file's text, each a spelling with
          a better alternative, print one line per finding to stdout:

              file:line:column: rule: message

       Exits 1 when any program does not compile or lower, has a check
       error, or a file cannot be read or linted. Warnings and rule findings
       are reported and do not change the exit code unless --strict is
       given, so a plain 'petal lint' is the cheap gate for editors and CI.

       A file that another linted file imports is a module: it is checked as
       part of the programs that import it, whose report includes what is
       found in it, and not again on its own. The rules still run over it.

       Over a walk, the compile check's output for each file is headed
       '==> <file> <==', and a closing line names the programs that failed.
       --single-file lints exactly one file, checked as its own program
       whether or not something imports it, with no headers; '-' (stdin)
       and -e are linted the same way.

       A name is defined by a declaration in the file, by an import, or by
       being a core builtin; no host is consulted. A script written for a
       host imports the host's interface package ('import ui'), whose
       'native fn' declarations are all the check needs: 'ui' and the
       bundled libraries ('bloom', 'text_layout' and 'glsl' in the petal
       command; 'petal packages' lists what this binary has) need no flag,
       and any other host's package is found through the project's
       petal.toml (a path under [dependencies]) or with -I (for Garden:
       -I garden/garden-script/packages). A script that imports 'ui' passes
       the check and is then refused by 'petal run', because 'run' registers
       the core builtins only.

       The nearest petal.toml is found by walking up from each file, as in
       every command that compiles: its [dependencies] are importable by
       their keys with no flag, and a file whose project declares [host] is
       checked as that host compiles it. A git dependency the program
       imports is installed first if it is missing or petal.lock is out of
       date (see 'petal help install'; PETAL_OFFLINE=1 forbids it). When the
       packages a single file's program loads state [requires], a passing
       lint prints one line naming those host interfaces ('requires host
       interfaces: ui >=0.1 (bloom)'; a 'requires' array with --json). It
       never fails on them: it has no host. A run in a host that does not
       provide one fails at load.

       Most rules carry a fix, and --fix applies them in place; a fixed file
       is then formatted with 'petal fmt', since a rewrite can move code
       between lines. Layout is not lint's business: an unformatted file
       with no findings is clean.

       A rule fixes only what it can show to be the same program. A finding
       it cannot is reported and left. 'petal lint --rules' says which rules
       fix everything, which fix where provable, and which only report.

       Each fix is gated: if the file compiled before, it must compile after,
       or nothing is written.

       Rules (see 'petal lint --rules'):

       missing-import
              a bare name that no declaration or import provides, and that
              exactly one available package exports, gets its 'import
              <package>' line after the imports already there. 'Available'
              is the bundled packages, the project's [dependencies], and the
              packages under -I and PETAL_PATH. This is how a script that
              used a host's names with no import gets its 'import ui'. When
              several packages export the name and the others are built on
              one of them (bloom's 'button' over ui's), that one is
              imported. A method call that can only be a packaged builtin
              ('v.normalize()', from vec2) counts too. Nothing is added to a
              file that also uses a name no package here exports: it is
              written for a host this run cannot see. A file with the
              comment '# petal-fix-imports-ignore' on a line of its own is
              left alone, as with '# petal-lint-ignore-file missing-import'
       prefer-let
              a var that no nested function shares becomes a let
       no-redundant-cast
              int(n), float(x) or str(s) on a value already of that type;
              and float(n) on an int beside a float operand of + - * / %,
              which converts n the same way. A cast beside an int operand
              stays: / on two ints truncates
       prefer-match
              an if/else if chain testing one value against literals becomes
              a match
       prefer-repeat
              a loop appending one string n times becomes repeat(s, n)
       prefer-field-set
              a record assigned a spread of itself with fields changed
              (set X = a literal of ...get X and f: v) becomes set X.f = v,
              where the file shows X to hold a plain record (spreading nil
              gives a record; a field write to nil fails). Otherwise
              reported
       prefer-compound-assign
              x = x + e becomes x += e; set xs[i] = get xs[i] + d becomes
              set xs[i] += d
       neg-zero-sub
              0 - x becomes -x for a proven int x. 0.0 - x is reported
              only: it differs from -x in the sign of a zero result
       prefer-any
              len(filter(xs, p)) > 0 becomes any(xs, p), and == 0 becomes
              !any(xs, p), where p is an in-place lambda with no side
              effect. Otherwise reported: any stops at the first match
       prefer-color-arg
              clear(c.r, c.g, c.b) becomes clear(c), and so for the other ui
              draw calls: each takes the color whole
       vary-sensitivity
              a sensitivity key in vary's options: ui/drag removed the
              option and ignores it; the key is deleted
       dead-alias
              let a = v in a function, where a is only read and the local v
              does not change afterwards: the let goes and v is read
       shadows-builtin (report only)
              a fn that takes the place of a builtin, a prelude function or
              a function of a package the file imports whole
       reimplements-builtin (report only)
              a fn that only forwards its arguments to a builtin
       quantifier-hole (report only)
              an interpolation hole holding only a number: a regex
              quantifier that lost its braces, the number inserted in their
              place; write the pattern as a raw string
       dm-hint-not-literal (report only)
              tunable(e) on a computed e, which marks nothing for direct
              manipulation; on a string, bool, record or list it points to
              a setting, let X = tunable(v), which takes any data
       dm-hint-bounds (report only)
              a tunable bound (min, max, step) that is not a literal, or a
              min above the max
       dm-hint-state-init (report only)
              state x = tunable(...): a drag cannot move a running state's
              initial value
       tunable-value-not-in-options (report only)
              a tunable whose value is not one of its own options:
       tunable-on-var (report only)
              a top-level var X = tunable(...): a var is not a setting, so
              hosts do not list it
       tunable-not-whole-initializer (report only)
              a top-level let with a tunable inside an operator: only a
              whole let X = tunable(...) is a setting
       never-replays (opt-in, report only)
              a function whose calls are never replayed from the memo table,
              and why: an effect, a ticking input or a top-level var on
              every call
       dt-timer (report only)
              a state that measures time by summing dt(): it changes on
              every run, so the script never settles. Store a time() and
              subtract
       config-not-data (report only)
              a setting, let X = tunable(e), where e needs evaluating
              (level.SPAWN, 2 * W): hosts read settings without running the
              program, so they see none
       int-division (opt-in, report only)
              a / b on two ints, truncated, then used as a float. Opt-in
              because a row or column index scaled by a float is the same
              shape. A literal 1 / 2 is a compile-check warning instead
       import-overload-merge (opt-in, report only)
              a top-level fn merged by argument count with a function of
              the same name a plain import offers: which one a call runs
              depends on how many arguments it passes. Opt-in because a
              game's modules share names like draw and update on purpose
       const-of-literal (opt-in, report only)
              a const on literal data, where it checks nothing a reader
              cannot see
       state-as-constant (opt-in)
              a top-level state that nothing assigns and whose initializer
              is static becomes let NAME = const(init). Runs only when
              --rules-include names it, because the fix is a judgement: a
              host can write a state by name, and a state keeps its value
              across a hot reload where a const(...) is rebuilt
       doc-params (report only)
              a @doc params: key that no form of the overload set takes,
              or a see: entry that names nothing the file can reach
       deprecated (report only)
              a use of an item whose @doc says deprecated:, here or in an
              imported module, with the doc's text
       package-description (report only)
              a petal.toml description that disagrees with the first
              sentence of the package root module's @module_doc
       undocumented-pub (opt-in, report only)
              a pub item with no @doc on any form, or a package root module
              with no @module_doc
       old-syntax (report only)
              a deprecated form the compiler accepts without a warning (the
              'export' spelling of 'pub'). Rewriting old syntax is 'petal
              migrate', not --fix; the deprecated forms the compile
              check warns about (const X = e) and the removed forms are
              the same command's

       To silence a rule, put '# petal-lint-ignore <rule> [<rule>...]' on
       the line before the finding or at the end of its line; with no rule
       names it silences them all. '# petal-lint-ignore-file [<rule>...]'
       does the same for a whole file. Text after '--' is a reason. A
       silenced finding's fix is not applied.

OPTIONS
       --fix  Apply the fixes in place. With -e, print the fixed code. Missing
              imports go in first, so a file whose only errors were missing
              imports passes the compile check.

       --verify[=ir|strict]
              Prove the rewrite before writing it, by compiling both sides
              and comparing their IR. Not provably acceptable means no write
              and exit 3. --verify=ir (the default) accepts the rules that
              change the IR by design and proves the rest; --verify=strict
              demands IR equality of the whole rewrite.

       --json Print one object. For one file (--single-file, '-', -e) it has
              'ok'; 'warnings', the compile check's findings, each with
              message, severity ('error' or 'warning'), line, column and
              file (null for the file itself); 'findings', the rules',
              each with file, line, column, rule, message, fixable and
              fixed; and 'requires' when the packages state any. A program
              that does not compile or lower is the error object 'petal run
              --json' prints ('error', 'phase', 'message', 'errors', ...)
              with 'ok' false and 'findings' added. Over a walk: an object
              with 'ok' and 'files', each entry being one file's object plus
              its 'file'; a module's entry has 'module': true and no
              'warnings'.

       --strict
              Exit 1 when there are warnings or rule findings too. After
              --fix, a finding that was fixed no longer counts.

       --lenient
              Report check errors but exit 0 unless a program fails to
              compile or lower. For tools that only ask whether a file
              compiles, such as a corpus sweep over scripts for several
              hosts.

       --single-file
              Lint exactly one file as its own program: no directory walk,
              no module skipping, and the output of a single file.

       --ir   Check <file> as JSON IR ('show ir --json' output) rather than
              source; '-' reads it from stdin. Only the compile check runs:
              there is no source for the rules. Implies --single-file.

       --error-format full|bare
              'bare' prints only each error's message, with no position
              suffix and no source snippet. Same flag as 'run'.

       --rules
              List the rules and exit.

       --rules-include=<rule>,...
              Run only these rules. An empty list (--rules-include=) runs
              none: the compile check alone.

       --rules-exclude=<rule>,...
              Run every rule but these.

       --rules-enable=<rule>,...
              Run these opt-in rules as well as the others. A project's
              petal.toml can do the same: [lint] enable = [\"undocumented-pub\"].

{COMMON}
SEE ALSO
       petal help run, petal help fmt, petal help ir-equal
";

const SUGGEST: &str = "\
NAME
       petal-suggest - Suggest safe refactors for a file

SYNOPSIS
       petal suggest [--only <kind>[,<kind>]] [--apply | --verify]
                     [--json] [--from <file>]... <file>
       petal suggest [<options>] -e <code>

DESCRIPTION
       Proposes changes to a file that make it say more, each with the reason
       behind it. Four kinds:

       types
              Type annotations the program already implies, read from its
              own call sites and function bodies.

       named-args
              Named arguments for calls that pass three or more arguments by
              position: 'draw_rect(0, 0, 320, 48, panel)' becomes
              'draw_rect(x: 0, y: 0, w: 320, h: 48, c: panel)'.

       return-types
              A return type for a function that ends in a loop and declares
              none: '-> list' where a caller uses the list the loop collects,
              '-> nil' where none does.

       advice
              Comments on code that looks like it could be something simpler,
              where what to write instead is the author's call: a loop that
              is a hand-written sort, say. Advice is a heuristic and carries
              no rewrite, so --apply never acts on it.

       This is a suggestion channel, not a check. Nothing here runs during an
       ordinary compile, nothing here can fail a build, and nothing is
       written unless --apply is given. 'petal lint' remains the tool that
       warns; this is the tool that proposes.

       Most suggestions leave the compiled program exactly as it was, but that
       is not a property of the command: a '-> nil' return type changes what
       its function compiles to, on purpose. See RETURN TYPES.

TYPE ANNOTATIONS
       What counts as evidence, for a parameter: the types callers actually
       pass; the declared type of a slot the parameter is forwarded into; and
       a field read, which proves the value is record-shaped (a plain record
       has the same fields a class does, so the class itself is reported as a
       hint rather than written). For a return type: the body's tail
       expression and every explicit return.

       Numbers are treated differently in the two slots. A parameter is a
       precondition, so numeric evidence always proposes 'num' — the callers
       this compile can see are not the callers there are. A return type is a
       promise the body actually keeps, so it stays precise.

       A nil among the evidence makes the slot nullable rather than vetoing
       it: a 'record' tail with a 'return nil' proposes '-> record?', and
       callers passing a 'string' and a nil propose 'string?'. A '= nil'
       default counts as a nil, but never proposes 'nil' itself — the
       parameter is optional, not always nil. A tail or return this pass
       cannot type still vetoes the return type, nil or not.

       Suggestions compound: an applied annotation is evidence for the next
       pass. Re-running until it reports nothing is the intended workflow.

NAMED ARGUMENTS
       A call is rewritten only where its callee is known for certain and
       accepts names: a fn (each overload variant by itself), a lambda held
       in a let, a class constructor, a function of an imported module
       (a host's interface package included), a method call the checker pinned to one class, and
       a builtin that declares its parameter names. A parameter or any other
       value that merely holds a function, a method dispatched at runtime,
       and a variadic builtin (print) are left alone.

       The rewritten call must be the same call: it selects the same
       overload variant under the name-aware rule, every argument fills the
       slot it filled, and the arguments stay in the order written, so they
       are evaluated in the same order. A call is also left alone when two
       variants both take that many arguments and call them different things
       — the ui prelude's draw_line takes seven as (x1, y1, x2, y2, r, g, b)
       and as (x1, y1, x2, y2, c, a, width) — since only one of the two
       readings could be written down.

       Positional arguments must come first, so the choice is where the names
       start. They start as early as they can, after:

       o  the receiver of a method call or the piped value of 'x |> f(...)';
       o  placeholder parameters, whose names say nothing: a name starting
          with '_', neighbours that only count from 'a' ('a, b', 'a, b, c'),
          and neighbours numbered on one stem ('p1, p2', 'c0, c1');
       o  the subject, when the first parameter is the thing operated on
          (self, this, value, list, collection, string, record, array, text,
          rect, or a short form: s, str, txt, v, val, xs, lst, arr, items,
          and r unless a g follows it): 'clamp(v, lo: 0, hi: 1)';
       o  arguments already spelled like their parameter: 'box(x, y, w: 3,
          h: 4)', not 'box(x: x, y: y, ...)'.

       Arguments already named are kept as written, and an applied file
       yields no further suggestion.

       Three calls are left alone because the names would only repeat what
       the call already says: a bare colour, whose arguments are the channels
       (r, g, b) or (r, g, b, a) and nothing else — 'clear(18, 20, 28)'; a
       function literal that would get a one-letter name — 'reduce(xs, 0,
       fn(a, b) -> a + b)', not 'f: fn(a, b) -> ...'; and a call where more
       of the names would echo their own argument than add to it —
       'hash(ix: ix + 1, iy: iy, seed: seed)'.

RETURN TYPES
       A 'for' in tail position collects a list, and that list is the
       function's implicit return. A function that ends in a loop and
       declares no return type therefore builds a list on every call whether
       or not anyone wants it. Declaring '-> nil' turns the implicit return
       off: the tail becomes an ordinary statement and the loop allocates
       nothing. Declaring '-> list' says the list is the point.

       Which one applies is read from the calls in view:

       o  some call uses the result: '-> list' is suggested;
       o  called, and no call uses the result: '-> nil' is suggested;
       o  never called, or 'pub': both options are reported under 'choose:'
          and --apply skips it, since the callers that would settle it (a
          host calling by name, an importing module) cannot be seen.

       A result is used when the call is bound, passed, returned or
       collected, and unused when the call is a statement. A call that is
       another un-annotated function's tail is used exactly when that
       function's result is. A function read as a value rather than called
       ('map(xs, f)') is treated as 'never called', and so is one whose
       name a local binding shadows somewhere. --from <file> adds that
       file's calls.

       Only loop tails are covered. A function that also has a 'return
       <value>' of its own is left alone, and one where only some branches
       end in a loop is offered '-> nil' or nothing.

       '-> nil' is not IR-preserving and is not held to the IR; it rests on
       the calls that were read. '-> list' is, and --apply proves it.

ADVICE
       Advice is for what can be noticed but not rewritten. Each piece names
       a place, says what it looks like, and stops there: detection is a
       heuristic ('looks like'), the right replacement depends on what the
       code was meant to do, and nothing could prove the two alike. So there
       is no 'suggest:' line, --apply writes nothing for it, and --verify
       does not count it. The rules:

       hand-written-sort
              A loop that inserts each element into place by rebuilding the
              list — an insertion sort written out by hand. 'sort(list,
              compare)' and 'sort_by(list, key)' do it in one call.

OPTIONS
       --only <kind>[,<kind>]
              Look for these kinds only: 'types', 'named-args',
              'return-types', 'advice'. All four by default.

       --apply
              Write the suggestions into the file, each kind behind its own
              proof. An annotation is kept when the annotated source still
              compiles and gains no type-checker warning the original did not
              already have. A named-argument rewrite is kept when the
              rewritten source compiles to the same IR — the comparison of
              'petal ir-equal --named-args', in which a call may differ only
              in how its arguments are written and only where both provably
              bind alike — and gains no warning either. A '-> list' return
              type is kept when the rewritten source compiles to the same IR
              and gains no warning; a '-> nil' one when it compiles and gains
              no warning, the IR being what it is there to change. A
              suggestion that fails is dropped and named on stderr; exit 3,
              with no write, when none passes.

       --verify
              Run the --apply proofs and report, writing nothing. Exit 3 if
              any suggestion fails its proof.

       --from <file>
              Also compile <file> for its call sites. A library module
              compiled on its own has no callers, so its parameters have no
              call-site evidence; point this at an app that uses the library.
              Repeatable. Type annotations and return types.

       --json Emit the suggestions as JSON, in source order. Each has a
              'kind' ('type-annotation', 'named-args', 'return-type' or
              'advice'), its reason, and its 'edits': the insertion offsets
              and the exact text to insert. A return type has a 'usage'
              ('used', 'unused', 'unknown'), a 'type' that is null when the
              choice is the author's (its 'edits' is then empty), and
              'preserves_ir'. Advice has a 'rule' and a 'message' and its
              'edits' is always empty.

{COMMON}
SEE ALSO
       petal help lint, petal help ir-equal
";

const REFACTOR: &str = "\
NAME
       petal-refactor - Carry out a refactor that changes behaviour

SYNOPSIS
       petal refactor <operation> <file> [<options>]
       petal refactor convert-to-var <file> --target <path>
                          [--from <file>]... [--dry-run]
       petal refactor

DESCRIPTION
       Carries out a change the author has decided on, everywhere it has to
       be made, across every file it reaches. Unlike 'petal lint --fix' and
       'petal suggest --apply', which are held to leaving the program the
       same, an operation here changes what the program does. That is its
       purpose.

       What it promises instead: it edits only the mentions that resolve to
       the target named on the command line; it refuses, with the lines
       responsible, rather than guess at a rewrite it does not have; and it
       writes nothing unless the result compiles. Everything it does not
       touch, comments and layout included, is left as it was.

       With no operation, lists the operations.

OPERATIONS
       convert-to-var
              Turn a 'let' into a 'var', or a 'state' into a 'state var': the
              change from a dataflow binding to a mutable cell that a
              function can write. It is the fix for \"`x` is bound outside
              this function\".

              The declaration's keyword changes. Every '=' write on the
              binding gains 'set' ('x = e', 'x += e', 'x.f = e', 'x[i] = e'),
              in the declaring function and in nested ones. Every read inside
              a nested function or lambda gains 'get'; a read in the
              declaring function stays bare. A function that mentions the
              binding stops reading the value captured where it was written
              and reads the live cell, so a program that relied on the
              snapshot behaves differently afterwards.

              Shadowing is respected: where the name is bound again, by
              another declaration, a parameter, a 'for' variable or a match
              pattern, those mentions belong to that binding and are left
              alone.

              Refused when the binding is a setting (let X = tunable(...)),
              and when a file that imports it writes it.

TARGET PATHS
       --target names one binding by the declarations it is written inside,
       outermost first, joined by '/':

              step/vx                'vx', declared in the function 'step'
              build_view/row/out[2]  the second 'out' in 'row', in 'build_view'
              /score                 the module-level 'score'

       A segment names a declaration: a named 'fn' ('Class.method' for a
       method) or a 'let', 'var', 'state' or 'state var' binding. A
       declaration encloses whatever is written inside its text, so a
       function encloses its body and 'let row = fn(i) ...' encloses the
       lambda's body. Control flow and anonymous functions are transparent: a
       'let' inside an 'if', a loop or a callback belongs to the nearest
       declaration around it. Parameters, 'for' variables and pattern
       bindings are not declarations and cannot be named.

       A leading '/' starts the path at module level. Without one, the path
       matches any binding whose full path ends with it, so 'vx' alone is
       enough when there is only one.

       'name[n]' is the n-th declaration called 'name' directly inside its
       parent, counting from 1 in source order over every kind of
       declaration. A segment without an index matches all of them.

       The path has to match exactly one binding. When it matches none, or
       several, the error lists the full paths of the candidates, each with
       its line.

IMPORTERS
       A module-level binding declared 'pub' is visible to other files, so
       the change follows it there. An importer may read an exported 'var'
       but never write it: a bare read inside one of the importer's functions
       gains 'get', a qualified read ('m.x') needs nothing, and an importer
       that assigns the name ('x = e', 'm.x = e') stops the whole
       change.

       Importers are looked for in one of two places, and the report says
       which, and names every importer it found:

       --from <file>
              The entry file of a program that uses the module. Its imports
              are followed, and every file reached is considered. Repeatable.
              The same flag, with the same meaning, as 'petal suggest
              --from'.

       With no --from, every '.ptl' file under the target's project root is
       considered: the nearest directory at or above the target that holds a
       'petal.toml', or the target's own directory when there is none. An
       importer outside that directory is not found; name its program with
       --from.

OPTIONS
       --target <path>
              The binding to change. Required by convert-to-var.

       --from <file>
              See IMPORTERS. Each --from file is also compiled by the gate.

       --dry-run
              Print the change as a unified diff on stdout and write nothing.
              Everything else, the gate included, runs as usual.

       -I <dir>
              Add a directory to search for packages. Repeatable.

THE GATE
       Before anything is written, every file that would change and every
       --from file is compiled with all the edits in place. Each must
       compile. A file that already failed to compile may keep the compile
       errors it had, and gain none: that is what lets a file with several
       bindings to convert be fixed one at a time. It is named in a 'note:'.

EXIT STATUS
       0 when the change was written (or, with --dry-run, would have been),
       1 when it was refused or failed. On 1 no file has been touched.

SEE ALSO
       petal help lint, petal help suggest
";

const IR_EQUAL: &str = "\
NAME
       petal-ir-equal - Compare two files' compiled IR for equivalence

SYNOPSIS
       petal ir-equal [--json] [--named-args] <a.ptl> <b.ptl>

DESCRIPTION
       Compiles both files and compares their IR, ignoring everything
       positional: spans, comments and whitespace. <a.ptl> is the original,
       and its spans are what reported differences point at; <b.ptl> is the
       rewritten side.

       Exits 0 when the two are equivalent, 1 with the first difference, and
       2 when a side fails to compile.

       The names a call writes its arguments with are part of the IR, so
       'f(1, 2)' and 'f(x: 1, y: 2)' differ: whether they mean the same
       depends on what 'f' is. --named-args answers that instead of refusing.

OPTIONS
       --json
              Emit the comparison result as structured JSON.

       --named-args
              Accept two calls that differ only in writing an argument by
              name instead of by position, where the callee is known for
              certain on both sides and both calls select the same overload
              variant and put every argument in the same parameter. A callee
              that cannot be pinned down (a parameter, a method dispatched at
              runtime) is still a difference. This is the proof 'petal
              suggest --apply' holds its named-argument rewrites to.

       -I <dir>
              Add a directory to search for packages. Repeatable.

SEE ALSO
       petal help lint, petal help suggest, petal help show
";

const EXPLAIN: &str = "\
NAME
       petal-explain - Show the value chain that produced a term

SYNOPSIS
       petal explain --term <name_or_id> [--json] <file>

DESCRIPTION
       Runs the program with tracing on, then prints the chain of values
       that produced <term> — what it was computed from, and what those were
       computed from, back to the source.

OPTIONS
       --term <name_or_id>
              The term to explain, by name or by IR id. Required.

       --json
              Emit the chain, and any errors, as structured JSON: one
              object, with what the program printed in 'output'.

{COMMON}
SEE ALSO
       petal help graph
";

const SHOW: &str = "\
NAME
       petal-show - Display one stage of the compiler's work

SYNOPSIS
       petal show tokens [--json] <file>
       petal show ast [--json] <file>
       petal show ir [--json] [--all | --user-only] <file>
       petal show bytecode [--json] <file>
       petal show static [--json] [--deps] [--all] <file>

DESCRIPTION
       Takes the program as far as one stage and prints what came out.
       Nothing is run. For the dataflow graph, see 'petal help graph'.

       tokens    The lexer's token stream, useful when a syntax error does
                 not say what you expected.

       ast       The syntax tree, before any compilation or lowering. A
                 declaration's @doc(…) shows above it (as `doc` in JSON); a
                 file's @module_doc(…) opens the dump (in JSON the output is
                 then an object with `module_doc` and `stmts`).

       ir        The compiled IR. Text output hides builtin phantom terms and
                 the auto-loaded prelude and imported modules. 'show ir
                 --json' is also Petal's interchange format: its output loads
                 back into 'petal run --ir' and 'petal lint --ir'.

       bytecode  The IR lowered to bytecode: what the VM executes.

       static    Whether each top-level declaration is static or dynamic, as
                 described below.

STATIC DECLARATIONS
       'show static' reports, for every top-level declaration,
       whether its value is static: whether its initializer can only ever
       produce one value for this source text. This is the
       classification the static-value cache works from: a host that runs a
       script every frame (the fast and replay policies, and 'petal run
       --runs') builds a static value on the first run and keeps it for the
       next ones. See docs/features/static-values.md.

       Each declaration is one of:

       static    Data that depends on nothing dynamic: literals, lists and
                 records of static parts, operators, other static
                 declarations, settings ('tunable(...)'), calls of constant
                 builtins, and calls of static-pure functions with static
                 arguments. The
                 line says whether dynamic code reads it (an operand of
                 dynamic code, a closure capture, or a free-standing
                 top-level statement) or only other static declarations do.

       function  A function value. It is static-pure when its body reads no
                 state, no 'var' but its own, and no dynamic native, prints
                 nothing, and calls only static-pure functions.

       dynamic   Everything else, followed by the chain of reasons down to
                 the term that makes it so:

                     dynamic   let LAB_W   line 784
                                 = LAB_W calls build_label_w at app.ptl:784
                                 = build_label_w calls text_width, which is
                                   not declared constant at app.ptl:382

       A loop, a branch or a match is static only as a whole. A name that is
       assigned again ('xs[i] = v', 'xs = append(xs, v)') is dynamic. A value
       that would hold a function is dynamic. A method call is static only
       if every method of that name is.

       A host native is static only if the host registered it as constant.
       This command knows the natives the petal CLI registers and no host's,
       so a 'native fn' of a host is dynamic here: a host may report more as
       static than this does, never less.

       A declaration written 'let X = const(e)' (or '@const let X = e', or
       the deprecated 'const X = e') must be static. One that is not carries
       a '!' line: 'declared const but not constant: a compile error', or
       'declared const: cannot be verified without its host's natives' when
       the only thing in the way is a native this command does not register.

OPTIONS
       --json
              Emit the stage as structured JSON. For ir, the complete Program
              object rather than the text view. For static,
              an object with 'summary' and 'declarations'. Each
              declaration has name, qualified (the module-qualified name),
              kind, file, line, class ('static', 'function' or 'dynamic'),
              static_pure (functions), reason (the chain; each link has
              subject, text, file and line), read_by_dynamic and readers
              (static data), depends_on (every declaration its value can
              depend on, by qualified name), direct_depends_on, and for a
              'const' const_check ('constant', 'not_constant' or
              'unverified').

       --all  ir: include phantom builtin terms and prelude / module content.
              static: include the declarations of imported modules and of
              the prelude, under their qualified names.

       --user-only
              ir, with --json: emit a filtered debugging view, with phantoms,
              prelude content and prelude-only constants removed, float
              constants as numbers, and a top-level 'natives' table (the
              effect row of each native the program reaches). Not
              loadable by 'run --ir'. Requires --json, and is mutually
              exclusive with --all.

       --deps static: instead, print each function's dependency classes:
              what a call may depend on and what it does on every call, by
              input class (CLOCK, INPUT, VIEWPORT, ...), by the program's
              own sources of change (STATE, VAR, ...) and by effect (EFFECT,
              EMIT, ...), then the functions whose memo record can never
              replay, and why. Entry-file functions only unless --all. With
              --json: 'functions' and 'findings'.

{COMMON}
SEE ALSO
       petal help run, petal help graph, petal help lint,
       petal help ir-equal
";

const GRAPH: &str = "\
NAME
       petal-graph - Walk the dataflow graph back or forward from terms, or
       draw it

SYNOPSIS
       petal graph --term <name_or_id> [--term <name2>]...
                   [--direction back|forward] [--slice] [--json | --dot]
                   <file>
       petal graph --dot [--all] <file>

DESCRIPTION
       One dataflow query with one result shape. The program is compiled,
       never run.

       --direction back with one --term: everything the term was computed
       from (its ancestors).

       --direction back with several --terms, or with --slice: the slice of
       the program the targets need, closed over every write to any var
       they read.

       --direction forward: everything that depends on the terms, including
       may-edges through var cells and method dispatch.

       The JSON result always has the fields direction, targets,
       target_terms, terms, edges, frontier, complete and minimal.
       complete and minimal are false when the walk met a var cell: backward
       it stopped there, forward it crossed a may-edge. frontier lists each
       such cell with every write that could supply it.

       --dot prints DOT, ready to pipe into Graphviz: the whole graph with no
       --term, or the targets and the terms the query reached.

OPTIONS
       --term <name_or_id>
              A target term, by name or by IR id. Repeatable; at least one
              is required unless --dot is given.

       --direction back|forward
              Which way to walk. Defaults to back.

       --slice
              Compute the slice even for a single --term, where the default
              is its provenance. Backward only.

       --json
              Emit the result, or an error, as structured JSON.

       --dot  Emit Graphviz DOT.

       --all  With --dot and no --term: include phantom builtin terms.

{COMMON}
SEE ALSO
       petal help explain, petal help show
";

const PROPOSE_EDIT: &str = "\
NAME
       petal-propose-edit - Propose source edits that change an emitted value

SYNOPSIS
       petal propose-edit [--v1] --channel <name> --emit <n>
                          ((--arg <k> | --native-arg <k> | --value)
                           [--field <path>] (--to <value> | --by <delta>
                           | --at-most <v> | --at-least <v> | --within <lo>..<hi>))...
                          [--allow <sel>]... [--deny <sel>]...
                          [--configurable <var>]... [--static <var>]...
                          [--alternatives N] [--explain] [--knob-strict]
                          [--best-effort] [--tol T] [--max-runs N] [--max-wall S] [--max-screen N]
                          [--allow-respell] [--seed N] [--frames N]
                          [--collateral CHANNEL=W[,CHANNEL=W...]]...
                          [--apply [--pick N]] [--json] <file>

DESCRIPTION
       Works backwards from an emitted value: given what the user dragged
       something to, propose the source edits that would make it so. This is
       the writing half of direct manipulation.

       By default it re-runs the program speculatively, with each candidate
       literal nudged, effects suppressed and random draws replayed, and
       measures how the goal moves. It solves through function calls, loops,
       records and math, verifies every answer by running it, and ranks the
       alternatives (knobs first: settings and tunable literals, one tier;
       then by how little else they move). See
       docs/features/direct-manipulation.md.

       --v1 selects the legacy literal-only engine, which runs the program
       once with emit tracing and inverts the arguments of the call that
       produced the emit: a literal, a binding, or + - * / arithmetic. It
       proposes nothing for a value that comes out of a function call, and
       refuses the flags marked (not --v1) below. Its text and JSON output
       keep their old shape.

       A speculative run that raises an error is not taken, so an assert
       between literals (assert(x1 >= x0)) is a constraint the solver
       respects. The report says which one ruled runs out, under the
       alternative: rejected: assertion failed at level.ptl:41 (x1 >= x0).
       --json has it as the alternative's rejections and
       diagnostics.rejected_runs.

GOALS
       --channel <name> --emit <n>
              Which emit: the output channel (e.g. draw_commands) and the
              0-based index in it. A goal binds to the channel and emit given
              last before it, so goals may address several emits (not --v1).

       --arg <k>
              Argument <k> (0-based) of the user-file call that made the emit.

       --native-arg <k>
              (not --v1) Raw argument <k> of the native that made the emit,
              before any conversion (a draw native truncates to ints; this
              does not).

       --value
              (not --v1) The emitted value itself.

       --field <path>
              (not --v1) A path into the addressed value: center.0,
              points.2.x.

       --to <value>
              The goal value, as source-ish text: 55, 2.5, true, hello. A
              non-number is answered by the --v1 engine.

       --by <delta>
              (not --v1) The goal is the baseline value plus <delta>. --by 0
              pins the value: the edit must keep it, and the pin does not
              count toward how many literals an answer may need (three goals
              and a pin still get the one-literal answers three goals get).

       --at-most <v>, --at-least <v>, --within <lo>..<hi>
              (not --v1) A range goal: anywhere up to <v>, from <v> up, or
              from <lo> to <hi> inclusive (--within 0..1280). One of --to,
              --by and these per goal. A range that already holds at the
              baseline asks for no edit (alone, the report says the goal
              already holds); one that does not is solved to one tolerance
              inside its bound and verified against the bound itself (--tol is
              that margin).

FILTERS
       --allow <sel>, --deny <sel>
              (not --v1) Which literals may move. Selectors: a binding NAME,
              line:N, fn:NAME, knob (alias config: every literal of a
              setting, `let X = tunable(...)`, and every tunable literal), user (all user code); one literal:
              at:FILE:LINE:COL (1-based, anywhere in its text; FILE is a
              path suffix such as core/level.ptl, left out for the entry
              file: at:LINE:COL) or term:N (the term id --json reports for a
              candidate or a change); and to lift a default exclusion:
              state-init, structural, rng, path-deps, lib (screened for the
              report only). Repeatable. An --allow naming literals is exact,
              and one naming a place (NAME, line:, at:, term:, fn:) also
              lifts the default exclusions for it.

       --configurable <var>, --static <var>
              The --v1 engine's spellings. By default they mean
              --allow <var> / --deny <var>; under --v1, a variable to prefer /
              never edit.

       --knob-strict (alias --config-strict)
              (not --v1) The --v1 engine's rule: once the program has a knob
              (a setting `let X = tunable(...)`, or a tunable that marks a
              literal), only knobs move when they can.

       --best-effort
              (not --v1) One answer or an error, for a host with no list of
              alternatives: knobs only when they can reach the goal; never a
              rigid literal or one that reaches the goal only through a
              const binding; the cheapest tier of the rest, with the change
              split equally when several tie; verified by re-running. A goal
              no edit reaches is an error, and nothing is written.

OPTIONS
       --alternatives N
              (not --v1) Return up to N alternatives (default 3).

       --explain
              (not --v1) Add the pipeline log and the candidate table: every
              literal found, why it was excluded, its measured sensitivity.

       --tol T
              (not --v1) How close is close enough, for every goal (default:
              half a pixel for a draw native's raw argument, else 1e-6
              relative).

       --max-runs N, --max-screen N
              (not --v1) The speculative-run budget (default 200) and how many
              literals are screened at most (default 256).

       --max-wall SECONDS
              (not --v1) The session's wall-clock budget (default 5). The
              report says which budget ended the session: the header line ends
              in stopped: run budget, stopped: wall clock, or converged within
              budget; --json's diagnostics.stopped_by is runs, wall or
              converged.

       --allow-respell
              (not --v1) Let an int literal become a float (10 -> 10.5).

       --collateral CHANNEL=W[,CHANNEL=W...]
              (not --v1) How much what else moves on a channel counts (default
              1; repeatable, the last weight for a channel wins). Other emits
              count by how far they moved relative to the drag, and the sum is
              compressed above 1; a weight W > 1 adds (W - 1) per emit moved
              as far as the drag, uncompressed, so solid=10 makes one platform
              cost 10 and solid=100 makes it cost 100. A weight below 1
              discounts the channel; 0 ignores it. The solver also steers away
              from heavy channels.

       --frames N
              (not --v1) Run N frames first, for real (each from the top with
              state carrying, as run --runs N does; prints not echoed), and
              solve frame N + 1 against the state frame N left, frozen. A
              goal can then address a value that lives in state, or an emit
              that only appears after a few frames. The emit indices are
              those of frame N + 1. Default 0: a fresh stack.

       --seed N
              (not --v1) The random seed (default PETAL_SEED, else 0). It is
              echoed; pass the same --seed to run --report emits so the emit
              indices agree.

       --apply [--pick N]
              Write the edit to the file in place. v1: only when every goal
              resolves to exactly one proposal. Otherwise the one --pick names
              (1-based); without --pick, the only alternative or the only
              verified one (it says which it applied), else it refuses. It
              must be verified. Every file it touches is written.

       --json
              Emit the result as structured JSON.

{COMMON}
SEE ALSO
       petal help run (--report emits)
";

const LSP: &str = "\
NAME
       petal-lsp - Serve the language server over stdio

SYNOPSIS
       petal lsp

DESCRIPTION
       Speaks the Language Server Protocol over stdio, as Content-Length-
       framed JSON-RPC. Editors spawn this; it takes no file and no options,
       because documents arrive over the protocol.

SEE ALSO
       petal help lint
";

const MCP: &str = "\
NAME
       petal-mcp - Serve the language tools to coding agents over MCP

SYNOPSIS
       petal mcp [--rebuild <Cargo.toml>]

DESCRIPTION
       A Model Context Protocol server over stdio (one JSON-RPC message per
       line). An agent's MCP client spawns it: in the client's server
       config, the command is petal and its arguments are [\"mcp\"]. It
       offers six tools, each a wrapper of a petal command run on a snippet:

           TestSnippet   run (stdout, stderr, exit code; trace: true adds
                         the per-term trace of --record-trace), then
                         test when the snippet has test blocks
           LintSnippet   lint --json --single-file
           ExplainTerm   explain --json --term <term>
           ShowStage     show <stage>
           TraceEmits    run --report emits --json
           ProposeEdit   propose-edit --json

       Each of them takes an optional session argument. Eight more work on
       sessions ('petal help sessions'): SessionStart, SessionRead,
       SessionEdit, SessionWrite, SessionStatus, SessionCommit, SessionDiff
       and SessionInterfere, each wrapping the 'petal session' command of
       the same name.

       Each call writes the snippet to a temporary file and runs the command
       as a child process of this binary, killed after 10 seconds or once it
       prints more than 1 MiB; a snippet that loops or crashes fails its call
       and nothing else. A program that fails is a tool result marked
       isError, not a protocol error. Logs go to stderr; stdout carries only
       protocol messages. The server exits at end of input.

OPTIONS
       --rebuild <Cargo.toml>
              Run 'cargo build --quiet --manifest-path <Cargo.toml>' before
              every call, for a server started from a Petal checkout with
              'cargo run': the calls then run the code as it is now, not as
              it was when the server started. A failed build is the call's
              (isError) result.

SEE ALSO
       petal help run, petal help lint, petal help propose-edit,
       docs/dev/mcp-server.md
";

const DOC: &str = "\
NAME
       petal-doc - Show the documented public surface of a package, a module
       or a file

SYNOPSIS
       petal doc [--json | --brief] [--private] [-I <dir>]... <target>

DESCRIPTION
       Lists every pub item of <target> - functions with all their call forms
       (an overload set is one item), native fns, classes, enums and pub
       let/var/state bindings - with its parameters (name, type, optional),
       return type, source line and its @doc(...). Each module's
       @module_doc(...) comes with it, and for a package the root module's
       @module_doc (the package's doc) and petal.toml's description.

       Only the parser runs: nothing is compiled, so a library that needs a
       host (ui, bloom) is documented without one. A comment is never
       documentation; an item without @doc has no doc.

       <target> is, in this order:
       - a .ptl file (a module of the package it is in, or a loose file);
       - a package directory (one holding a petal.toml);
       - a package name (ui, core, bloom), found the way an import in the
         working directory finds it: the project, its dependencies, -I and
         PETAL_PATH packages, then the bundled ones;
       - one module of a package (ui/input, core/math);
       - a module registered in memory, such as the core prelude, std.

OPTIONS
       --json
              Print the report as JSON. The shape is described by
              docs/schemas/petal-doc.schema.json; items with `hidden: true`
              in their doc are included and flagged.

       --brief
              Print one line per item: its signature and its doc's summary
              (first sentence). Hidden items are left out.

       --private
              Include items written without pub.

       -I <dir>
              Add a directory of packages to search.

       Without --json or --brief, the report is printed as Markdown: each
       item's signatures, doc body, parameters, options, examples and file
       and line. Hidden items are left out. A package reads in order: its
       root module first (the package's doc, with the conventions the rest
       assumes), then the modules it re-exports in its own order, then the
       others, and internal modules (ui/_base) last. --json keeps the order
       the modules were found in.

EXAMPLES
       petal doc --brief ui
       petal doc --json core/math
       petal doc --private lib/util.ptl

SEE ALSO
       petal help packages; docs/standard-docs/language-guide.md (Documentation)
";

const PACKAGES: &str = "\
NAME
       petal-packages - Show the project's dependencies and required host
       interfaces, and the libraries available to it

SYNOPSIS
       petal packages [--json] [-I <dir>]... [path]

DESCRIPTION
       A Petal package is a directory holding a petal.toml manifest:

           [package]
           name = \"marble\"
           version = \"0.1.0\"
           modules = \"src\"      # optional; defaults to src/ when it exists

           [dependencies.text_layout]   # the name is the import name
           path = \"../text-layout\"

           [dependencies.tween]
           git = \"https://example.org/tween\"
           tag = \"v1.2.0\"

           [requires]             # host interfaces the runner must provide
           ui = \">=0.1\"

       Every command that compiles, and the language server, finds the
       nearest petal.toml by walking up from the file it is given; no flag is
       needed inside a project. This command prints what that manifest
       resolves to:

       - the project (the nearest petal.toml at or above <path>, or above the
         working directory), its dependency graph as it resolves, and the
         host interfaces the project and its dependencies require;
       - the libraries the -I directories and PETAL_PATH make available (each
         directory itself, and each directory directly under it);
       - the packages bundled in this binary.

       A dependency may also be written on one line as an inline table
       (name = path/git/tag/rev pairs in braces; see 'petal help packages.md').
       A path dependency is resolved against the manifest's directory. A git
       dependency is shown at the commit petal.lock pins it to, and marked
       when it comes from vendor/; one that is not installed is listed as
       unresolved ('petal install' fetches it - this command never does). A
       registry version (name = \"0.3\") is not supported yet.

       A petal.toml that will not parse is an error here, and in every
       command that takes -I — a library the user pointed at and that failed
       to load should say so, not go quietly missing.

OPTIONS
       --json
              Emit the report as structured JSON: project (with locked,
              dependencies - each git one with commit, tree and vendored -
              and required_interfaces), packages, bundled, errors.

       -I <dir>
              A directory to search for libraries. Repeatable.

SEE ALSO
       petal help install, petal help run, petal help lint,
       petal help packages.md
";

#[cfg(test)]
mod tests {
    use super::*;

    /// Every command in the index has a page, and every page is reachable
    /// from the index — the two lists drift apart silently otherwise.
    #[test]
    fn the_index_and_the_pages_agree() {
        let mut listed: Vec<&str> = Vec::new();
        for (_, commands) in GROUPS {
            for (name, _) in *commands {
                assert!(page(name).is_some(), "'{name}' is listed with no page");
                listed.push(name);
            }
        }
        for name in ALL_PAGES {
            assert!(listed.contains(name), "'{name}' has a page but is unlisted");
        }
    }

    /// Every page substitutes its {COMMON} placeholder, if it has one, and
    /// none is left with a stray unsubstituted brace.
    #[test]
    fn pages_render_without_placeholders() {
        for name in ALL_PAGES {
            let text = page(name).unwrap().replace("{COMMON}", COMMON);
            assert!(!text.contains('{'), "'{name}' has an unsubstituted brace");
            assert!(
                text.starts_with("NAME\n       petal-"),
                "'{name}' does not open with a NAME section"
            );
        }
    }

    /// `petal help lint` and `petal help migrate` describe their rules in
    /// prose, beside the tables; a new rule must reach both.
    #[test]
    fn the_lint_and_migrate_pages_name_every_rule() {
        let names = |text: &str, name: &str| {
            text.lines().any(|l| l.trim_start().split(' ').next() == Some(name))
        };
        for rule in crate::lint::RULES {
            assert!(names(LINT, rule.name), "help lint omits '{}'", rule.name);
        }
        for m in crate::migrate::MIGRATIONS {
            assert!(names(MIGRATE, m.name), "help migrate omits '{}'", m.name);
        }
    }

    /// A parser's usage line is its page's SYNOPSIS.
    #[test]
    fn every_page_has_a_usage_line() {
        for name in ALL_PAGES {
            let usage = usage(name);
            assert!(usage.starts_with(&format!("Usage: petal {name}")), "{usage}");
        }
    }

    /// The guides are built in, and each one opens with a heading the index
    /// can show.
    #[test]
    fn the_standard_docs_are_embedded() {
        assert!(STANDARD_DOCS.iter().any(|(n, _)| *n == "sessions.md"));
        assert!(STANDARD_DOCS.iter().any(|(n, _)| *n == "language-guide.md"));
        for (name, text) in STANDARD_DOCS {
            assert!(!doc_title(text).is_empty(), "{name} has no title");
        }
    }

    /// A guide whose topic is also a command is asked for by its file name,
    /// since the command's page takes the topic.
    #[test]
    fn a_guide_named_like_a_command_is_asked_for_by_file_name() {
        assert_eq!(topic_to_ask("packages.md"), "packages.md");
        assert_eq!(topic_to_ask("sessions.md"), "sessions");
        assert_eq!(guide_text("[//]: # \"GENERATED\"\n\n# Title\nbody\n"), "# Title\nbody");
    }

    /// An exact topic wins; otherwise any part of the file name matches.
    #[test]
    fn a_topic_is_any_part_of_a_file_name() {
        let docs: &[(&str, &str)] = &[
            ("language-guide.md", "# L"),
            ("sessions.md", "# S"),
            ("session-merge.md", "# M"),
            ("packages.md", "# Modules and packages"),
        ];
        let names = |w: &str| -> Vec<&str> { matching_in(docs, w).iter().map(|(n, _)| *n).collect() };
        assert_eq!(names("language"), ["language-guide.md"]);
        assert_eq!(names("GUIDE"), ["language-guide.md"]);
        assert_eq!(names("sessions"), ["sessions.md"]);
        assert_eq!(names("session"), ["sessions.md", "session-merge.md"]);
        assert_eq!(names("sessions.md"), ["sessions.md"]);
        assert!(names("nothing").is_empty());
        // No file name has it, so the titles are searched.
        assert_eq!(names("modules"), ["packages.md"]);
    }

    const ALL_PAGES: &[&str] = &[
        "run",
        "fmt",
        "lint",
        "test",
        "migrate",
        "refactor",
        "ir-equal",
        "explain",
        "show",
        "graph",
        "propose-edit",
        "lsp",
        "mcp",
        "packages",
        "init",
        "add",
        "remove",
        "install",
        "update",
        "vendor",
        "bundle",
        "session",
    ];
}
