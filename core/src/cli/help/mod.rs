//! `petal --help`, `petal help`, `petal help <command>` and
//! `petal help <topic>`.
//!
//! A topic is a page under the repository's `docs/standard-docs/`, which
//! the build embeds whole, at any depth (`core/build.rs`, [`STANDARD_DOCS`]),
//! so that the docs travel with the binary: an agent in any project can read
//! them with no checkout of this repository. A command's page wins over a
//! topic of the same name; any other word is looked up among the topics and
//! their headings (`docs.rs` has the order).
//!
//! The top-level page is a one-line-per-command index, grouped by what the
//! user is trying to do; everything a command actually accepts lives on its
//! own page, reached with `petal help <command>` or `petal <command> --help`.
//! The layout follows `git help`: a short usage line, grouped summaries, and
//! man-page-shaped NAME / SYNOPSIS / DESCRIPTION / OPTIONS sections per
//! command.

use std::process;

mod docs;

/// The top-level command index. Each entry is a command name and the
/// one-line summary shown next to it; the groups are the sections of the
/// index page.
const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "run and check programs",
        &[
            ("run", "Execute a program"),
            ("test", "Run the test blocks of files and directories"),
            (
                "lint",
                "Check programs without running them, and report better spellings",
            ),
        ],
    ),
    (
        "find out why a value is wrong, and what to change",
        &[
            ("why", "Show where a value, a printed line or an error came from"),
            ("affects", "List the lines a change to a value can reach"),
            ("solve", "Find the numbers that make the output what you want"),
        ],
    ),
    (
        "measure, and serve editors and agents",
        &[
            ("bench", "Measure what a call of a named function costs"),
            ("lsp", "Serve the language server over stdio"),
            ("mcp", "Serve the language tools to coding agents over MCP"),
        ],
    ),
    (
        "manage a project's packages",
        &[
            ("init", "Start a project: write a petal.toml and an AGENTS.md"),
            (
                "package",
                "List, add, install, bundle and document packages",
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
            ("graph", "Walk the dataflow graph from terms, or draw it as DOT"),
        ],
    ),
];

/// Print the top-level index. `to_stdout` is true when help was asked for and
/// false when it is the reaction to a bad command line.
pub(super) fn print_usage(to_stdout: bool) {
    let mut out = String::from("usage: petal [--version] [--help] <command> [<options>] <file>\n");
    let top = docs::top_level(STANDARD_DOCS);
    if top.iter().any(|t| t.name == START_HERE) {
        out.push_str(&format!(
            "\nNew to Petal? Begin with `petal help {START_HERE}`, a tutorial for programmers.\n"
        ));
    }
    out.push_str("\nThese are the Petal commands used in various situations:\n");
    for (group, commands) in GROUPS {
        out.push_str(&format!("\n{group}\n"));
        for (name, summary) in *commands {
            out.push_str(&format!("   {name:<16} {summary}\n"));
        }
    }
    out.push_str(
        "\n\
         `petal <file>` is shorthand for `petal run <file>`, and every command\n\
         that compiles also takes '-e <code>' in place of a file and '-I <dir>'\n\
         to add a directory of packages. The nearest petal.toml above a file\n\
         is found without a flag. Any command runs in a session with\n\
         '--session <name>' or PETAL_SESSION=<name>.\n\n\
         See `petal help <command>` to read about a specific command.",
    );
    if !top.is_empty() {
        out.push_str(
            "\n\nGuides. `petal help <topic>` prints one; a directory topic prints its\n\
             contents, and '--toc' lists a topic's pages or sections:\n",
        );
        for t in &top {
            let marker = if t.name == START_HERE { "  <- start here" } else { "" };
            out.push_str(&format!("   {:<16} {}{marker}\n", topic_to_ask(&t.name), t.title()));
        }
        out.push_str(
            "\n`petal help <name>` also finds a page or a heading by name anywhere in\n\
             the guides (`petal help split`, `petal help maps`); a word that names\n\
             nothing exactly lists the places it appears.",
        );
    }
    let packages = crate::env::Env::bundled_packages();
    if !packages.is_empty() {
        out.push_str(
            "\n\nPackages in this binary. `import <name>` to use one; `petal package doc <name>`\n\
             documents it, or any other package ('--brief' for an index):",
        );
        for p in &packages {
            let line = format!("   {:<16} {}", p.name, p.description.as_deref().unwrap_or(""));
            out.push('\n');
            out.push_str(line.trim_end());
        }
    }
    if to_stdout {
        print_page(&out);
    } else {
        eprintln!("{out}");
    }
}

/// The tutorial a newcomer should read first.
const START_HERE: &str = "start-here";

/// How `petal help` prints what it finds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// The whole page, or the section a heading names.
    Full,
    /// `--toc`: a topic's pages or sections, one `petal help …` per line.
    Toc,
    /// `--brief`: a page's sections, a directory's pages with what each is
    /// about, or a command's NAME and SYNOPSIS.
    Brief,
}

/// The options `petal help` takes, for the message about any other.
const HELP_OPTIONS: &str = "--toc, --brief";

/// Split `petal help`'s arguments into the words of the topic and the
/// mode. Options may stand anywhere (`petal help builtins --brief`); an
/// unknown one is an error, as the message.
fn parse_help_args(args: &[String]) -> Result<(Vec<&str>, Mode), String> {
    let mut mode = Mode::Full;
    let mut words = Vec::new();
    for a in args {
        match a.as_str() {
            "--toc" => mode = Mode::Toc,
            "--brief" if mode != Mode::Toc => mode = Mode::Brief,
            "--brief" => {}
            "--help" | "-h" => {}
            flag if flag.starts_with('-') && flag.len() > 1 => {
                return Err(format!(
                    "petal help: unknown option '{flag}'. Its options are {HELP_OPTIONS} \
                     (see `petal help help`)."
                ));
            }
            word => words.push(word),
        }
    }
    Ok((words, mode))
}

/// `petal help <args>`: a command's page, a guide, a section of one, or the
/// places a word appears. `args` are the words after `help`: several words
/// are one path (`petal help language-guide maps`), and `--toc` or
/// `--brief`, anywhere, list a topic's pages or headings instead of
/// printing it. Exits the process — help is always the whole invocation.
pub(super) fn print_help(args: &[String]) -> ! {
    let (words, mode) = parse_help_args(args).unwrap_or_else(|e| {
        eprintln!("{e}");
        process::exit(1);
    });
    if words.is_empty() {
        print_usage(true);
        process::exit(0);
    }
    // A command that moved under `petal package` gives its word back to the
    // guides: `petal help remove` is the builtin now.
    let moved = (words.len() == 1)
        .then(|| moved_to_package(words[0]))
        .flatten()
        .filter(|_| guides_answer(STANDARD_DOCS, words[0]));
    if words.len() == 1 && moved.is_none() {
        if let Some(message) = removed_command(words[0]) {
            eprintln!("{message}");
            process::exit(1);
        }
    }
    if mode != Mode::Toc {
        // `petal help package add` is a page of its own.
        let name = words.join(" ");
        if let Some(text) = page(&name) {
            print_command_page(&name, text, mode);
        }
    }
    let joined = words.join("/");
    let (word, frag) = match joined.split_once('#') {
        Some((w, f)) => (w.to_string(), Some(f.to_string())),
        None => (joined.clone(), None),
    };
    let (code, mut out) = lookup(
        STANDARD_DOCS,
        &word,
        frag.as_deref(),
        mode,
        &|w| crate::bundled::package(w).is_some(),
        &|w| super::handlers::builtin_help(w, mode == Mode::Brief),
    );
    if let Some(now) = moved.filter(|_| code == 0) {
        out.push_str(&format!("\n\nAlso: the command `petal {now}` — petal help {now}"));
    }
    if code == 0 {
        print_page(&out);
    } else {
        eprintln!("{out}");
    }
    process::exit(code);
}

/// Print `petal help <command>`: its page, the guides about it, and what
/// else answers to its name. With `--brief`, its NAME and SYNOPSIS only.
fn print_command_page(name: &str, text: &str, mode: Mode) -> ! {
    let mut out = text.replace("{COMMON}", COMMON).trim_end().to_string();
    if mode == Mode::Brief {
        let short = out.split("\nDESCRIPTION").next().unwrap_or(&out).trim_end();
        print_page(&format!("{short}\n\n`petal help {name}` prints the whole page."));
        process::exit(0);
    }
    let guides = related_guides(STANDARD_DOCS, name);
    if !guides.is_empty() {
        let names: Vec<String> = guides.iter().map(|t| format!("`petal help {t}`")).collect();
        out.push_str(&format!("\n\nGUIDES\n       {}", names.join(", ")));
    }
    let also = command_also(STANDARD_DOCS, name, &guides);
    if !also.is_empty() {
        out.push_str("\n\n");
        out.push_str(&also.join("\n"));
    }
    print_page(&out);
    process::exit(0);
}

/// What else answers to command `name` in the guides, one "Also: …" line
/// each: a builtin of that name (`remove`), a heading the name opens, and
/// a page of that name the GUIDES line (`guides`) does not already name.
/// The command's page takes the word, so without these lines the others
/// would be unreachable by it.
fn command_also(docs: &docs::Docs, name: &str, guides: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let topics = match docs::resolve_topic(docs, name) {
        docs::TopicMatch::One(t) => vec![t],
        docs::TopicMatch::Several(ts) => ts,
        docs::TopicMatch::None => Vec::new(),
    };
    for t in topics {
        let ask = topic_to_ask(&t);
        if guides.contains(&ask) || guides.contains(&t) {
            continue;
        }
        let title = docs::find_topic(docs, &t).map(|t| t.title()).unwrap_or_default();
        out.push(format!("Also: the guide '{title}' — petal help {ask}"));
    }
    for m in docs::heading_matches(docs, name).iter().filter(|m| m.tier < 2).take(3) {
        out.push(also_heading(docs, m, name));
    }
    out
}

/// The "Also:" line for heading `m`, found by `word`: how to print its
/// section, with the call form when it is a builtin's.
fn also_heading(docs: &docs::Docs, m: &docs::HeadingMatch, word: &str) -> String {
    let page_title = page_title(docs, m.path);
    let ask = topic_to_ask(&format!("{}#{}", m.topic, m.anchor));
    if m.is_builtin() && m.title.eq_ignore_ascii_case(word) {
        let sig = m.signature(word).unwrap_or_else(|| m.title.clone());
        return format!("Also: the builtin {sig} ({page_title}) — petal help {ask}");
    }
    format!("Also: '{}' in {page_title} — petal help {ask}", m.title)
}

fn page_title(docs: &docs::Docs, path: &str) -> String {
    docs::title_of(docs.iter().find(|(p, _)| *p == path).map_or("", |d| d.1))
}

/// Print the page of `name`, a command or a `package <command>`, for
/// `petal <command> --help`.
pub(super) fn print_command_help(name: &str) -> ! {
    print_help(&name.split(' ').map(str::to_string).collect::<Vec<_>>())
}

/// At most this many "Also:" lines, and listed pages, follow an answer.
const MAX_ALSO: usize = 5;
const MAX_PAGES: usize = 10;
/// How many of the listed pages show the line that uses the word.
const SNIPPETS: usize = 3;
/// A page longer than this many lines opens with a tip about `--toc`.
const LONG_PAGE: usize = 400;

/// The answer to `petal help <word>[#frag] [--toc | --brief]` among the
/// guides, as (exit code, text): 0 with text for stdout, 1 with text for
/// stderr. `is_package` says whether a word is a bundled package, whose
/// documentation is `petal package doc`, not a guide. `item` documents a name a
/// bundled package exports (`draw_rect`), for the names the guides have no
/// heading for. Where several things answer,
/// the best is printed and the rest named under "Also:" (`docs.rs` has the
/// ranking).
fn lookup(
    docs: &docs::Docs,
    word: &str,
    frag: Option<&str>,
    mode: Mode,
    is_package: &dyn Fn(&str) -> bool,
    item: &dyn Fn(&str) -> Option<String>,
) -> (i32, String) {
    // `petal help #frag` alone is nothing to look in.
    let (topic, others) = match docs::resolve_topic(docs, word) {
        docs::TopicMatch::One(name) => (docs::find_topic(docs, &name), Vec::new()),
        docs::TopicMatch::Several(names) => {
            let best = docs::find_topic(docs, &names[0]);
            (best, names[1..].to_vec())
        }
        docs::TopicMatch::None => (None, Vec::new()),
    };
    if let Some(topic) = topic {
        let (code, mut out) = print_topic(docs, &topic, frag, mode);
        if code != 0 {
            return (code, out);
        }
        let mut also: Vec<String> = others
            .iter()
            .map(|n| {
                let ask = match frag {
                    Some(f) => format!("{n}#{f}"),
                    None => n.clone(),
                };
                let title = docs::find_topic(docs, n).map(|t| t.title()).unwrap_or_default();
                format!("Also: petal help {:<36} {title}", topic_to_ask(&ask))
            })
            .collect();
        // A bare word that named a page may name a builtin or a heading too.
        if frag.is_none() && !word.contains('/') {
            let own = topic.doc.map(|d| d.0);
            for m in docs::heading_matches(docs, word)
                .iter()
                .filter(|m| m.tier == 0 && Some(m.path) != own)
            {
                also.push(also_heading(docs, m, word));
            }
        }
        push_also(&mut out, also);
        return (0, out);
    }
    // A short word is part of many names ('ui' is in 'guide'): a package of
    // that name points at its documentation instead.
    if frag.is_none() && is_package(word) {
        return (
            1,
            format!(
                "petal: '{word}' is a package. Its documentation is `petal package doc {word}` \
                 (`petal package doc --brief {word}` for one line per item)."
            ),
        );
    }
    let name = match frag {
        // `petal help nothing#x`: look for `x` alone.
        Some(f) if word.is_empty() => f,
        _ => word,
    };
    // A heading with exactly this name wins; a looser match gives way to a
    // bundled package's own item.
    let named = docs::heading_matches(docs, name)
        .first()
        .is_some_and(|m| m.tier == 0 && m.exact_case);
    if !named && let Some(out) = item(name) {
        return (0, out);
    }
    if let Some(out) = heading_answer(docs, name) {
        return (0, out);
    }
    if mode != Mode::Full || frag.is_none() {
        if let Some(t) = docs::single_topic_containing(docs, name).and_then(|t| docs::find_topic(docs, &t)) {
            return print_topic(docs, &t, None, mode);
        }
    }
    let pages = docs::ranked_pages(docs, name);
    if !pages.is_empty() {
        let mut out = format!(
            "No guide or heading is called '{name}'. The pages that use it, best first:"
        );
        for (i, p) in pages.iter().take(MAX_PAGES).enumerate() {
            out.push_str(&format!("\n   petal help {:<38}  {}", topic_to_ask(&p.ask), p.title));
            if i < SNIPPETS && !p.snippet.is_empty() {
                out.push_str(&format!("\n         \"{}\"", p.snippet));
            }
        }
        if pages.len() > MAX_PAGES {
            out.push_str(&format!("\n   ({} more pages use it.)", pages.len() - MAX_PAGES));
        }
        return (0, out);
    }
    let commands: Vec<&str> = command_names().collect();
    let close = docs::close_matches(docs, name, &commands);
    let mut out = format!("petal: '{name}' is not a command, guide or heading.");
    if !close.is_empty() {
        let asks: Vec<String> = close.iter().map(|c| format!("`petal help {c}`")).collect();
        out.push_str(&format!(" Did you mean {}?", asks.join(", ")));
    }
    out.push_str(" See `petal help` for the commands and guides.");
    (1, out)
}

/// The section under the best heading named `name`, introduced by the page
/// it is from and followed by the other headings of that name under
/// "Also:". `None` when no heading has the name.
fn heading_answer(docs: &docs::Docs, name: &str) -> Option<String> {
    let found = docs::heading_matches(docs, name);
    let best = found.first()?;
    let mut out = String::new();
    if docs::tied(&found, name) {
        out.push_str(&format!(
            "('{name}' is a heading in {} places that rank the same: the first is \
             printed, the others are under \"Also:\" at the end.)\n",
            found.len()
        ));
    }
    out.push_str(&format!(
        "(from {}: `petal help {}` prints the whole page)\n\n{}",
        page_title(docs, best.path),
        topic_to_ask(&best.topic),
        docs::render(docs, best.path, &best.section)
    ));
    let also = found[1..].iter().map(|m| also_heading(docs, m, name)).collect();
    push_also(&mut out, also);
    Some(out)
}

/// End `out` with the "Also:" lines, at most [`MAX_ALSO`] of them.
fn push_also(out: &mut String, also: Vec<String>) {
    if also.is_empty() {
        return;
    }
    out.push('\n');
    let n = also.len();
    for line in also.into_iter().take(MAX_ALSO) {
        out.push('\n');
        out.push_str(&line);
    }
    if n > MAX_ALSO {
        out.push_str(&format!("\n({} more.)", n - MAX_ALSO));
    }
}

/// Print one topic: its page (or a directory's contents), the section `frag`
/// names, or with `--toc` / `--brief` its pages or headings. A long page
/// opens with a tip about `--toc`.
fn print_topic(
    docs: &docs::Docs,
    topic: &docs::Topic,
    frag: Option<&str>,
    mode: Mode,
) -> (i32, String) {
    match mode {
        Mode::Toc => return (0, docs::toc(docs, topic)),
        Mode::Brief => return (0, docs::brief(docs, topic)),
        Mode::Full => {}
    }
    let Some((path, text)) = topic.doc else {
        return (0, docs::synthesized_index(docs, topic));
    };
    match frag.filter(|f| !f.is_empty()) {
        None => {
            let body = docs::render(docs, path, text);
            if text.lines().count() > LONG_PAGE {
                let ask = topic_to_ask(&topic.name);
                (0, format!("(Long page: `petal help {ask} --toc` lists its sections.)\n\n{body}"))
            } else {
                (0, body)
            }
        }
        Some(f) => match docs::find_fragment(text, f) {
            Some(h) => (
                0,
                format!(
                    "(from {}: `petal help {}` prints the whole page)\n\n{}",
                    docs::title_of(text),
                    topic_to_ask(&topic.name),
                    docs::render(docs, path, &docs::section(text, &h))
                ),
            ),
            None => (
                1,
                format!(
                    "petal: {} has no section '#{f}'. `petal help {} --toc` lists its sections.",
                    topic.name,
                    topic_to_ask(&topic.name)
                ),
            ),
        },
    }
}

/// The guides to name under a command's page: the top-level topics whose
/// name contains the command's (`session` → `sessions`), and the guide a
/// command shares its name with by another name (`package` → `modules`).
fn related_guides(docs: &docs::Docs, command: &str) -> Vec<String> {
    let mut out = Vec::new();
    for t in docs::top_level(docs) {
        if t.name.contains(command) {
            out.push(topic_to_ask(&t.name).to_string());
        }
    }
    for (cmd, guide) in COMMAND_GUIDES {
        if *cmd == command && docs::find_topic(docs, guide).is_some() {
            let ask = topic_to_ask(guide).to_string();
            if !out.contains(&ask) {
                out.push(ask);
            }
        }
    }
    out
}

/// Commands whose guide goes by another name.
const COMMAND_GUIDES: &[(&str, &str)] = &[("package", "modules")];

/// Print a help page or guide to stdout. A reader that stops early
/// (`petal help language | head`) closes the pipe: that ends the output
/// quietly instead of panicking as `println!` would.
fn print_page(text: &str) {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{text}").and_then(|_| stdout.flush());
}

/// The pages `docs/standard-docs/` held at build time: `(path relative to
/// it, text)` for every `.md` file at any depth, sorted by path.
pub(super) static STANDARD_DOCS: &[(&str, &str)] =
    include!(concat!(env!("OUT_DIR"), "/standard_docs.rs"));

/// How to ask for topic `name` (with any `#section`): the topic, or its
/// file name when a command of the same name would take the topic
/// (`test.md`, `test.md#blocks`).
fn topic_to_ask(name: &str) -> String {
    let (topic, frag) = match name.split_once('#') {
        Some((t, f)) => (t, Some(f)),
        None => (name, None),
    };
    let topic = if page(topic).is_some() { format!("{topic}.md") } else { topic.to_string() };
    match frag {
        Some(f) => format!("{topic}#{f}"),
        None => topic,
    }
}

/// Whether the guides have something called `name`: a topic, or a
/// builtin's heading.
fn guides_answer(docs: &docs::Docs, name: &str) -> bool {
    !matches!(docs::resolve_topic(docs, name), docs::TopicMatch::None)
        || docs::heading_matches(docs, name).iter().any(|m| m.tier == 0 && m.is_builtin())
}

/// The `package <command>` that a former top-level command became.
fn moved_to_package(name: &str) -> Option<&'static str> {
    let sub = if name == "packages" { "list" } else { name };
    package_command(sub).filter(|_| name != "list")
}

/// The full name (`package add`) of the `petal package` command `sub`.
pub(super) fn package_command(sub: &str) -> Option<&'static str> {
    PACKAGE_PAGES
        .iter()
        .map(|(name, _)| *name)
        .find(|name| name.strip_prefix("package ") == Some(sub))
}

/// The `petal package` command `word` is most plausibly a typo of.
pub(super) fn closest_package_command(word: &str) -> Option<&'static str> {
    let names = PACKAGE_PAGES.iter().filter_map(|(name, _)| name.strip_prefix("package "));
    crate::diagnostic::closest(word, names, (word.chars().count() / 3).max(1))
}

/// Whether `name` is a command with a help page.
pub(super) fn is_command(name: &str) -> bool {
    page(name).is_some()
}

/// What to say about a command that had another name or place: the command
/// line that does its work now. `None` for any other word.
pub(super) fn removed_command(name: &str) -> Option<String> {
    if let Some(now) = moved_to_package(name) {
        let builtins = if name == "doc" {
            " One builtin's documentation is `petal help <name>`."
        } else {
            ""
        };
        return Some(format!(
            "`petal {name}` is now `petal {now}`. See `petal help {now}`.{builtins}"
        ));
    }
    let now = match name {
        "check" => {
            return Some(
                "`petal check` is now part of `petal lint`, which compiles and checks each \
                 program before running its rules. Use `petal lint --single-file <file>` \
                 for one file, `petal lint` for the current directory, or \
                 `petal lint -e <code>`. See `petal help lint`."
                    .to_string(),
            );
        }
        "fix-imports" => {
            return Some(
                "`petal fix-imports` is two commands now. `petal migrate --only old-imports` \
                 rewrites old import lines, and `petal lint --fix` adds missing imports. \
                 See `petal help migrate` and `petal help lint`."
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
    Some(format!("`petal {name}` is now `petal {now}`. See `petal help {page}`."))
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
    PAGES
        .iter()
        .chain(PACKAGE_PAGES)
        .find(|(n, _)| *n == name)
        .map(|(_, text)| *text)
}

/// Each named command with its page, `help/<command>.txt`. In a page,
/// `{COMMON}` stands for [`COMMON`].
macro_rules! pages {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!($name, ".txt")))),*]
    };
}

const PAGES: &[(&str, &str)] = pages![
    "run",
    "why",
    "affects",
    "solve",
    "lint",
    "test",
    "bench",
    "lsp",
    "mcp",
    "init",
    "package",
    "session",
    "fmt",
    "migrate",
    "suggest",
    "refactor",
    "ir-equal",
    "explain",
    "show",
    "graph",
    "propose-edit",
    "help",
    "version",
];

/// The pages of the `petal package` commands, `help/package/<command>.txt`.
const PACKAGE_PAGES: &[(&str, &str)] = &[
    ("package list", include_str!("package/list.txt")),
    ("package doc", include_str!("package/doc.txt")),
    ("package add", include_str!("package/add.txt")),
    ("package remove", include_str!("package/remove.txt")),
    ("package install", include_str!("package/install.txt")),
    ("package update", include_str!("package/update.txt")),
    ("package vendor", include_str!("package/vendor.txt")),
    ("package bundle", include_str!("package/bundle.txt")),
];

/// The `-I` / `-e` section every compiling command's page ends with.
const COMMON: &str = include_str!("common.txt");

/// The canonical `&'static` spelling of a command name, for messages that
/// outlive the argument vector. `None` when `name` is not a command.
pub(super) fn command_name(name: &str) -> Option<&'static str> {
    command_names()
        .chain(PAGES.iter().map(|(n, _)| *n))
        .find(|c| *c == name)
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
        for (name, _) in PAGES {
            // The index's own text covers the first two; the others are the
            // old names of `why` and `solve`.
            if !["help", "version", "explain", "propose-edit"].contains(name) {
                assert!(listed.contains(name), "'{name}' has a page but is unlisted");
            }
        }
        let package = page("package").unwrap();
        for (name, _) in PACKAGE_PAGES {
            let sub = name.strip_prefix("package ").unwrap();
            assert!(
                package.lines().any(|l| l.split_whitespace().next() == Some(sub)),
                "`petal help package` omits '{sub}'"
            );
        }
    }

    /// Every page substitutes its {COMMON} placeholder, if it has one, and
    /// none is left with a stray unsubstituted `{NAME}` placeholder. (Other
    /// braces are text: the JSON of a `run --host ui-headless` scenario.)
    #[test]
    fn pages_render_without_placeholders() {
        for (name, text) in PAGES.iter().chain(PACKAGE_PAGES) {
            let text = text.replace("{COMMON}", COMMON);
            let placeholder = text.split('{').skip(1).find(|rest| {
                rest.split_once('}').is_some_and(|(word, _)| {
                    !word.is_empty() && word.chars().all(|c| c.is_ascii_uppercase() || c == '_')
                })
            });
            assert!(placeholder.is_none(), "'{name}' has an unsubstituted placeholder");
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
        let lint = page("lint").unwrap();
        let migrate = page("migrate").unwrap();
        for rule in crate::lint::RULES {
            assert!(names(lint, rule.name), "help lint omits '{}'", rule.name);
        }
        for m in crate::migrate::MIGRATIONS {
            assert!(names(migrate, m.name), "help migrate omits '{}'", m.name);
        }
    }

    /// A parser's usage line is its page's SYNOPSIS.
    #[test]
    fn every_page_has_a_usage_line() {
        for (name, _) in PAGES.iter().chain(PACKAGE_PAGES) {
            let usage = usage(name);
            assert!(usage.starts_with(&format!("Usage: petal {name}")), "{usage}");
        }
    }

    /// The guides are built in, and each one opens with a heading the index
    /// can show.
    #[test]
    fn the_standard_docs_are_embedded() {
        assert!(!STANDARD_DOCS.is_empty());
        for (name, text) in STANDARD_DOCS {
            assert!(name.ends_with(".md"), "{name} is not Markdown");
            assert!(!name.contains('\\'), "{name}: paths use '/'");
            assert!(!docs::title_of(text).is_empty(), "{name} has no title");
        }
        assert!(docs::find_topic(STANDARD_DOCS, "language-guide").is_some());
        assert!(docs::find_topic(STANDARD_DOCS, "sessions").is_some());
    }

    /// THE DOCS LAYOUT CONTRACT: every relative link in a page under
    /// docs/standard-docs/ lands on another page there (and on a heading of
    /// it, when it names one), so that `petal help` can open it. A link to a
    /// repository doc outside docs/standard-docs/ means nothing to a reader
    /// with only the binary: move the text in, or mention it in plain text.
    ///
    /// While the docs are still the old single-file guides
    /// (`language-guide.md`), links that leave docs/standard-docs/ are not
    /// checked; once the guide is a directory they are.
    #[test]
    fn docs_contract_every_relative_link_resolves_to_an_embedded_page() {
        let pre_split = STANDARD_DOCS.iter().any(|(p, _)| *p == "language-guide.md");
        let mut broken = Vec::new();
        for (path, text) in STANDARD_DOCS {
            for (line, link) in docs::links(text) {
                if !docs::is_relative(link.target) {
                    continue;
                }
                let at = format!("{path}:{}: [{}]({})", line + 1, link.text, link.target);
                let Some((target, frag)) = docs::resolve_link(path, link.target) else {
                    if !pre_split {
                        broken.push(format!("{at} leaves docs/standard-docs"));
                    }
                    continue;
                };
                let Some((_, target_text)) = STANDARD_DOCS.iter().find(|(p, _)| *p == target) else {
                    if !pre_split {
                        broken.push(format!("{at}: no page {target}"));
                    }
                    continue;
                };
                if let Some(f) = frag.filter(|f| !f.is_empty()) {
                    if docs::find_fragment(target_text, &f).is_none() {
                        broken.push(format!("{at}: {target} has no heading #{f}"));
                    }
                }
            }
        }
        assert!(broken.is_empty(), "{} broken links:\n{}", broken.len(), broken.join("\n"));
    }

    /// A guide whose topic is also a command is asked for by its file name,
    /// since the command's page takes the topic.
    #[test]
    fn a_guide_named_like_a_command_is_asked_for_by_file_name() {
        assert_eq!(topic_to_ask("test"), "test.md");
        assert_eq!(topic_to_ask("sessions"), "sessions");
        assert_eq!(topic_to_ask("test#blocks"), "test.md#blocks");
        assert_eq!(topic_to_ask("syntax/var#x"), "syntax/var#x");
        let docs: &docs::Docs = &[("modules.md", "# Modules and packages\n"), ("sessions.md", "# S\n")];
        assert_eq!(related_guides(docs, "package"), ["modules"]);
        assert_eq!(related_guides(docs, "session"), ["sessions"]);
        assert!(related_guides(docs, "run").is_empty());
    }

    const DOCS: &docs::Docs = &[
        ("start-here.md", "# Writing Petal\n\nRead [maps](language-guide/maps.md).\n"),
        ("language-guide/index.md", "# Language Guide\n\n- [Maps](maps.md): maps\n"),
        (
            "language-guide/maps.md",
            "# Maps\n\nA map.\n\n## Reading\n\nread body\n\n## Writing\n\nwrite body\n",
        ),
        ("builtins/index.md", "# Builtins\n"),
        ("builtins/strings.md", "# Strings\n\n## `split`\n\nSplits.\n\n## `map`\n"),
        ("builtins/lists.md", "# Lists\n\n## `map`\n\nMaps a list.\n"),
        ("modules.md", "# Modules and packages\n"),
    ];

    fn ask(word: &str, frag: Option<&str>, toc: bool) -> (i32, String) {
        ask_in(DOCS, word, frag, if toc { Mode::Toc } else { Mode::Full })
    }

    fn ask_in(docs: &docs::Docs, word: &str, frag: Option<&str>, mode: Mode) -> (i32, String) {
        lookup(docs, word, frag, mode, &|w| w == "ui", &|w| {
            (w == "draw_rect").then(|| "fn draw_rect(r, c)".to_string())
        })
    }

    #[test]
    fn lookup_an_exact_topic_or_its_last_segment() {
        let (code, out) = ask("language-guide/maps", None, false);
        assert_eq!(code, 0);
        assert!(out.starts_with("# Maps"), "{out}");
        assert_eq!(ask("maps", None, false), (0, out));
        let (code, out) = ask("language-guide", None, false);
        assert_eq!(code, 0);
        assert!(out.contains("- Maps (petal help language-guide/maps): maps"), "{out}");
        // An old file name finds the page that took its place.
        let (code, out) = ask("packages.md", None, false);
        assert_eq!((code, out.as_str()), (0, "# Modules and packages"));
    }

    #[test]
    fn lookup_a_fragment_prints_its_section() {
        let (code, out) = ask("language-guide/maps", Some("reading"), false);
        assert_eq!(code, 0);
        assert!(out.contains("## Reading\n\nread body"), "{out}");
        assert!(!out.contains("write body"), "{out}");
        assert!(out.starts_with("(from Maps: `petal help language-guide/maps`"), "{out}");
        let (code, out) = ask("language-guide/maps", Some("nope"), false);
        assert_eq!(code, 1);
        assert!(out.contains("--toc"), "{out}");
    }

    #[test]
    fn lookup_a_heading_by_name() {
        let (code, out) = ask("split", None, false);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("(from Strings: `petal help builtins/strings`"), "{out}");
        assert!(out.ends_with("## `split`\n\nSplits."), "{out}");
        // Two equally good headings: the first printed, the other under
        // "Also:", exit 0.
        let (code, out) = ask("map", None, false);
        assert_eq!(code, 0);
        assert!(out.starts_with("('map' is a heading in 2 places that rank the same"), "{out}");
        assert!(out.contains("(from Strings: `petal help builtins/strings`"), "page order: {out}");
        assert!(out.ends_with("Also: the builtin map (Lists) — petal help builtins/lists#map"), "{out}");
    }

    #[test]
    fn lookup_a_package_points_at_petal_doc() {
        let (code, out) = ask("ui", None, false);
        assert_eq!(code, 1);
        assert!(out.contains("`petal package doc ui`"), "{out}");
    }

    /// A bundled package's export with no heading of its own is documented
    /// from the package; a heading of exactly the name still wins.
    #[test]
    fn lookup_a_bundled_packages_item() {
        assert_eq!(ask("draw_rect", None, false), (0, "fn draw_rect(r, c)".to_string()));
        let docs: &docs::Docs = &[("a.md", "# A\n\n## `draw_rect`\n\nHeading.\n")];
        assert!(ask_in(docs, "draw_rect", None, Mode::Full).1.contains("Heading."));
    }

    #[test]
    fn a_moved_command_names_its_new_place() {
        for (old, new) in [("add", "package add"), ("packages", "package list")] {
            let m = removed_command(old).unwrap();
            assert!(m.starts_with(&format!("`petal {old}` is now `petal {new}`.")), "{m}");
        }
        assert!(removed_command("doc").unwrap().contains("`petal help <name>`"));
        assert!(removed_command("init").is_none());
        assert!(removed_command("list").is_none());
        assert!(guides_answer(STANDARD_DOCS, "remove"), "a builtin");
        assert!(!guides_answer(STANDARD_DOCS, "vendor"));
    }

    #[test]
    fn lookup_lists_what_mentions_a_word_or_suggests_spellings() {
        // One topic (with only its own pages) holds the word: it is printed.
        let (code, out) = ask("language", None, false);
        assert_eq!(code, 0);
        assert!(out.starts_with("# Language Guide"), "{out}");
        let (code, out) = ask("writ", None, false);
        assert_eq!(code, 0);
        assert!(out.contains("The pages that use it, best first:"), "{out}");
        assert!(out.contains("petal help language-guide/maps#writing"), "{out}");
        assert!(out.contains("petal help start-here"), "{out}");
        let (code, out) = ask("splt", None, false);
        assert_eq!(code, 1);
        assert!(out.contains("not a command, guide or heading"), "{out}");
        assert!(out.contains("`petal help split`"), "{out}");
        assert!(out.contains("See `petal help`"), "{out}");
    }

    #[test]
    fn lookup_toc_lists_pages_or_sections() {
        let (code, out) = ask("language-guide", None, true);
        assert_eq!(code, 0);
        assert!(out.contains("petal help language-guide/maps"), "{out}");
        let (_, out) = ask("maps", None, true);
        assert!(out.contains("petal help language-guide/maps#reading"), "{out}");
        assert!(out.contains("petal help language-guide/maps#writing"), "{out}");
    }

    /// Options stand anywhere; an unknown one is refused with the list.
    #[test]
    fn help_options_parse_anywhere() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = args(&["builtins", "--brief"]);
        assert_eq!(parse_help_args(&a).unwrap(), (vec!["builtins"], Mode::Brief));
        let a = args(&["--toc", "language-guide", "maps"]);
        assert_eq!(parse_help_args(&a).unwrap(), (vec!["language-guide", "maps"], Mode::Toc));
        let a = args(&["maps", "--brief", "--toc"]);
        assert_eq!(parse_help_args(&a).unwrap().1, Mode::Toc);
        let a = args(&["maps", "--short"]);
        let e = parse_help_args(&a).unwrap_err();
        assert!(e.contains("'--short'") && e.contains("--toc, --brief"), "{e}");
    }

    #[test]
    fn brief_prints_a_directorys_contents_list() {
        let (code, out) = ask_in(DOCS, "language-guide", None, Mode::Brief);
        assert_eq!(code, 0);
        assert!(out.contains("petal help language-guide/maps") && out.contains("maps"), "{out}");
        assert!(!out.contains("# Language Guide"), "{out}");
    }

    /// Pages that share a last segment: the guide is printed, the
    /// reference named after it.
    #[test]
    fn a_shared_page_name_prints_the_guide_and_names_the_rest() {
        let docs: &docs::Docs = &[
            ("builtins/classes.md", "# core/classes builtins\n"),
            ("language-guide/classes.md", "# Classes and methods\n\nBody.\n"),
        ];
        let (code, out) = ask_in(docs, "classes", None, Mode::Full);
        assert_eq!(code, 0);
        assert!(out.starts_with("# Classes and methods"), "{out}");
        assert!(out.contains("Also: petal help builtins/classes"), "{out}");
    }

    /// A page named by a bare word names a builtin of that name after it.
    #[test]
    fn a_page_names_the_builtin_of_its_name() {
        let docs: &docs::Docs = &[
            ("syntax/var.md", "# var\n\nCells.\n"),
            ("builtins/core.md", "# Core\n\n### var\n\n```petal\nvar(x)\n```\n"),
        ];
        let (_, out) = ask_in(docs, "var", None, Mode::Full);
        assert!(out.starts_with("# var"), "{out}");
        assert!(out.ends_with("Also: the builtin var(x) (Core) — petal help builtins/core#var"), "{out}");
    }

    #[test]
    fn a_long_page_opens_with_a_tip_about_toc() {
        let long: &'static str = Box::leak(format!("# Long\n\n{}", "line\n".repeat(LONG_PAGE)).into_boxed_str());
        let docs: &'static docs::Docs = Box::leak(vec![("long.md", long), ("short.md", "# Short\n")].into_boxed_slice());
        let (_, out) = ask_in(docs, "long", None, Mode::Full);
        assert!(out.starts_with("(Long page: `petal help long --toc` lists its sections.)\n\n# Long"), "{out}");
        let (_, out) = ask_in(docs, "short", None, Mode::Full);
        assert_eq!(out, "# Short");
    }

    #[test]
    fn a_word_in_many_pages_lists_ten_with_snippets() {
        let pages: Vec<(&'static str, &'static str)> = (0..13)
            .map(|i| {
                let path: &'static str = Box::leak(format!("p{i:02}.md").into_boxed_str());
                let text: &'static str =
                    Box::leak(format!("# P{i}\n\n{}\n", "uses frob. ".repeat(13 - i)).into_boxed_str());
                (path, text)
            })
            .collect();
        let docs: &'static docs::Docs = Box::leak(pages.into_boxed_slice());
        let (code, out) = ask_in(docs, "frob", None, Mode::Full);
        assert_eq!(code, 0);
        let listed = out.lines().filter(|l| l.trim_start().starts_with("petal help")).count();
        assert_eq!(listed, MAX_PAGES, "{out}");
        assert_eq!(out.lines().filter(|l| l.trim_start().starts_with('"')).count(), SNIPPETS, "{out}");
        assert!(out.lines().nth(1).unwrap().contains("petal help p00"), "most uses first: {out}");
        assert!(out.ends_with("(3 more pages use it.)"), "{out}");
    }

    /// A command's name that is also a builtin or a heading names it after
    /// the command's page.
    #[test]
    fn a_command_page_names_the_builtin_of_its_name() {
        let docs: &docs::Docs = &[
            ("builtins/collections.md", "# core/collections builtins\n\n### remove\n\n```petal no-check\nremove(record, key)\n```\n"),
            ("syntax/overview.md", "# Syntax overview\n\n### `test` (test block)\n\nA test.\n"),
            ("modules.md", "# Modules and packages\n"),
        ];
        assert_eq!(
            command_also(docs, "remove", &[]),
            ["Also: the builtin remove(record, key) (core/collections builtins) — petal help builtins/collections#remove"]
        );
        assert_eq!(
            command_also(docs, "test", &[]),
            ["Also: '`test` (test block)' in Syntax overview — petal help syntax/overview#test-test-block"
                .replace('`', "")]
        );
        // The guide the GUIDES line names already is not named again.
        assert!(command_also(docs, "package", &["modules".to_string()]).is_empty());
        assert!(command_also(docs, "lint", &[]).is_empty());
    }

    /// The same, against the real guides: every command whose name is a
    /// builtin says so.
    #[test]
    fn every_command_named_like_a_builtin_names_it() {
        for name in command_names() {
            let builtin = docs::heading_matches(STANDARD_DOCS, name)
                .iter()
                .any(|m| m.tier == 0 && m.is_builtin());
            if builtin {
                let guides = related_guides(STANDARD_DOCS, name);
                let also = command_also(STANDARD_DOCS, name, &guides);
                assert!(
                    also.iter().any(|l| l.starts_with("Also: the builtin ")),
                    "{name}: {also:?}"
                );
            }
        }
        let also = command_also(STANDARD_DOCS, "remove", &[]);
        assert!(also.iter().any(|l| l.starts_with("Also: the builtin remove(record, key)")), "{also:?}");
    }

    /// The words the agent eval stumbled on, against the real guides.
    #[test]
    fn real_docs_rank_the_eval_words() {
        let real = |w: &str, mode: Mode| lookup(STANDARD_DOCS, w, None, mode, &|_| false, &|_| None);
        let (code, out) = real("map", Mode::Full);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("### map\n"), "the lowercase builtin: {out}");
        assert!(out.contains("Also:"), "{out}");
        let (code, out) = real("keys", Mode::Full);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("(from core/collections builtins"), "{out}");
        assert!(out.contains("Also: 'Keys'"), "{out}");
        let (code, out) = real("classes", Mode::Full);
        assert_eq!(code, 0, "{out}");
        assert!(!out.contains("(from"), "a page, not a heading: {out}");
        assert!(out.starts_with("# Classes"), "the language-guide page: {out}");
        // The builtins page is class-builtins, so the name no longer collides.
        let (code, out) = real("class-builtins", Mode::Full);
        assert_eq!(code, 0, "{out}");
        let (code, out) = real("builtins", Mode::Brief);
        assert_eq!(code, 0, "{out}");
        assert!(out.starts_with("builtins — pages:"), "{out}");
        assert!(out.contains("petal help builtins/collections"), "{out}");
        // A deprecated builtin's heading carries a tag; the word still finds it.
        let (code, out) = real("push", Mode::Full);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("### push [deprecated]"), "{out}");
        assert!(out.contains("use `append`"), "{out}");
        // A page over 400 lines opens with the tip.
        let (_, out) = real("debugging", Mode::Full);
        assert!(out.starts_with("(Long page: `petal help debugging --toc`"), "{out}");
    }
}
