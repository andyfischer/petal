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
    if let Some(exact) = docs.iter().find(|(n, _)| is_exact_topic(n, &word)) {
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

/// Whether `name` is a command with a help page.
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
    PAGES.iter().find(|(n, _)| *n == name).map(|(_, text)| *text)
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
    "lint",
    "test",
    "bench",
    "lsp",
    "mcp",
    "init",
    "add",
    "remove",
    "install",
    "update",
    "vendor",
    "bundle",
    "packages",
    "doc",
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

/// The `-I` / `-e` section every compiling command's page ends with.
const COMMON: &str = include_str!("common.txt");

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
            // The index's own text covers these two.
            if !["help", "version"].contains(name) {
                assert!(listed.contains(name), "'{name}' has a page but is unlisted");
            }
        }
    }

    /// Every page substitutes its {COMMON} placeholder, if it has one, and
    /// none is left with a stray unsubstituted brace.
    #[test]
    fn pages_render_without_placeholders() {
        for (name, text) in PAGES {
            let text = text.replace("{COMMON}", COMMON);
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
        for (name, _) in PAGES {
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
}
