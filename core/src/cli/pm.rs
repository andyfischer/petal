//! The package-manager commands: `init` and `package add`, `remove`, `install`,
//! `update`, `vendor`, `bundle` — their arguments. Running
//! them takes the package manager, which is not part of this crate: the
//! `petal` binary (`cli/`) handles [`Command::Pm`] with `petal-pkgman`
//! before handing everything else to [`super::execute`].

use std::process;

use super::{CliArgs, Command};

/// Where `petal package add` takes a dependency from.
pub enum AddSource {
    Path(String),
    Git {
        url: String,
        tag: Option<String>,
        rev: Option<String>,
    },
}

/// One package-manager invocation.
pub enum PmCommand {
    Init {
        dir: Option<String>,
        name: Option<String>,
    },
    Add {
        name: String,
        source: AddSource,
    },
    Remove {
        names: Vec<String>,
    },
    Install {
        locked: bool,
    },
    Update {
        names: Vec<String>,
    },
    Vendor,
    Bundle {
        entry: String,
        output: Option<String>,
        /// `--no-libraries`: leave out the bundled libraries the program
        /// imports, for a host built with them.
        no_libraries: bool,
    },
}

fn usage_exit(usage: &str, problem: &str) -> ! {
    eprintln!("{problem}");
    eprintln!("Usage: {usage}");
    process::exit(1);
}

/// The value after the flag at `args[*i]`.
fn value<'a>(args: &'a [String], i: &mut usize, usage: &str) -> &'a str {
    let flag = &args[*i];
    *i += 1;
    match args.get(*i) {
        Some(v) => v,
        None => usage_exit(usage, &format!("Expected a value after {flag}")),
    }
}

pub(super) fn parse(command: &str, args: &[String]) -> CliArgs {
    let mut positional: Vec<String> = Vec::new();
    let mut flags: Vec<(String, String)> = Vec::new();
    let mut switches: Vec<String> = Vec::new();
    let (usage, value_flags, switch_flags): (&str, &[&str], &[&str]) = match command {
        "init" => ("petal init [<dir>] [--name <name>]", &["--name"], &[]),
        "add" => (
            "petal package add <name> (--path <dir> | --git <url> (--tag <tag> | --rev <rev>))",
            &["--path", "--git", "--tag", "--rev"],
            &[],
        ),
        "remove" => ("petal package remove <name>...", &[], &[]),
        "install" => ("petal package install [--locked]", &[], &["--locked"]),
        "update" => ("petal package update [<name>...]", &[], &[]),
        "vendor" => ("petal package vendor", &[], &[]),
        "bundle" => (
            "petal package bundle <entry> [-o <file>] [--no-libraries]",
            &["-o", "--output"],
            &["--no-libraries"],
        ),
        other => unreachable!("'{other}' is not a package-manager command"),
    };
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if value_flags.contains(&arg) {
            let v = value(args, &mut i, usage).to_string();
            flags.push((arg.to_string(), v));
        } else if switch_flags.contains(&arg) {
            switches.push(arg.to_string());
        } else if arg.starts_with('-') {
            usage_exit(usage, &format!("Unknown option '{arg}'"));
        } else {
            positional.push(arg.to_string());
        }
        i += 1;
    }
    let flag = |name: &str| {
        flags
            .iter()
            .find(|(f, _)| f == name)
            .map(|(_, v)| v.clone())
    };
    let at_most = |n: usize| {
        if positional.len() > n {
            usage_exit(usage, &format!("Unexpected argument '{}'", positional[n]));
        }
    };
    CliArgs::without_source(Command::Pm(match command {
        "init" => {
            at_most(1);
            PmCommand::Init {
                dir: positional.first().cloned(),
                name: flag("--name"),
            }
        }
        "add" => {
            at_most(1);
            let Some(name) = positional.first().cloned() else {
                usage_exit(usage, "Expected the dependency's name");
            };
            let source = match (flag("--path"), flag("--git"), flag("--tag"), flag("--rev")) {
                (Some(path), None, None, None) => AddSource::Path(path),
                (None, Some(url), Some(tag), None) => AddSource::Git {
                    url,
                    tag: Some(tag),
                    rev: None,
                },
                (None, Some(url), None, Some(rev)) => AddSource::Git {
                    url,
                    tag: None,
                    rev: Some(rev),
                },
                (None, None, None, None) => usage_exit(
                    usage,
                    "Say where the package comes from: --path <dir>, or --git <url> with --tag \
                     or --rev (registries are not supported yet)",
                ),
                (None, Some(_), None, None) => {
                    usage_exit(usage, "A git dependency needs --tag <tag> or --rev <rev> to pin it")
                }
                _ => usage_exit(
                    usage,
                    "Give either --path, or --git with exactly one of --tag and --rev",
                ),
            };
            PmCommand::Add { name, source }
        }
        "remove" => {
            if positional.is_empty() {
                usage_exit(usage, "Expected the name of a dependency to remove");
            }
            PmCommand::Remove { names: positional }
        }
        "install" => {
            at_most(0);
            PmCommand::Install {
                locked: !switches.is_empty(),
            }
        }
        "update" => PmCommand::Update { names: positional },
        "vendor" => {
            at_most(0);
            PmCommand::Vendor
        }
        "bundle" => {
            at_most(1);
            let Some(entry) = positional.first().cloned() else {
                usage_exit(usage, "Expected the entry file of the program to bundle");
            };
            PmCommand::Bundle {
                entry,
                output: flag("-o").or_else(|| flag("--output")),
                no_libraries: switches.iter().any(|s| s == "--no-libraries"),
            }
        }
        _ => unreachable!(),
    }))
}
