# Petal CLI Reference

The `petal` binary runs programs, checks them, tidies source, shows what the
compiler made of them, and answers questions about where a value came from.

Each command documents itself. The help text is the reference for its options:

```
petal help                    # the commands, and the guides
petal help <command>          # everything about one command (same as petal <command> --help)
petal help <topic>            # a guide built into the binary: 'sessions', 'language-guide/maps'
petal help <name>             # a builtin, or a name that a bundled package exports: 'split'
```

This page lists the commands and what they have in common. What they print for
tools is in [CLI output formats](internals/cli-json.md). To set up Petal and run
a first program, start with [Getting started](Getting_Started.md).

## Usage

```
petal <command> [<options>] <file>
petal <command> [<options>] -e '<code>'
petal <file>                  # same as petal run <file>
```

- A first word that ends in `.ptl` or names a file is a file to run. Any other
  first word has to be a command; for an unknown one, `petal` suggests the
  nearest (`petal lintt` → ``Did you mean `petal lint`?``).
- A command that compiles a program takes one source: a file, or `-e` with the
  code. It also takes `-I <dir>`, which adds a directory of
  [packages](standard-docs/modules/index.md), and it finds the nearest
  `petal.toml` above the file without a flag.
- Every command takes `--session <name>`, which runs it in a
  [session](standard-docs/sessions.md): a named overlay of the project instead
  of the files on disk.
- Most commands take `--json`. The exceptions are `lsp`, `mcp`, `fmt`,
  `migrate`, `refactor`, `init`, and the `package` commands other than `list`
  and `doc`.
- An option that a command does not know is an error.

## Commands

| Command | What it does | Help |
|---|---|---|
| **Run and check** | | |
| `run` | Execute a program | `petal help run` |
| `test` | Run the `test` blocks of files and directories | `petal help test` |
| `lint` | Check programs without running them, and report better spellings; `--fix` applies them | `petal help lint` |
| **Find out why a value is wrong** | | |
| `why` | Show where a value, a printed line or an error came from | `petal help why` |
| `affects` | List the lines a change to a value can reach | `petal help affects` |
| `solve` | Find the numbers that make the output what you want | `petal help solve` |
| **Measure, and serve editors and agents** | | |
| `bench` | Measure what a call of a named function costs | `petal help bench` |
| `lsp` | Serve the language server over stdio | `petal help lsp` |
| `mcp` | Serve the language tools to coding agents over MCP | `petal help mcp` |
| **Manage packages** | | |
| `init` | Start a project: write a `petal.toml` | `petal help init` |
| `package list` | Show the project's dependencies and the libraries available | `petal help package list` |
| `package doc` | Show the documented surface of a package, module or file | `petal help package doc` |
| `package add` | Add a dependency and install it | `petal help package add` |
| `package remove` | Remove a dependency | `petal help package remove` |
| `package install` | Fetch the dependencies and write `petal.lock` | `petal help package install` |
| `package update` | Resolve locked dependencies from their sources again | `petal help package update` |
| `package vendor` | Copy the git dependencies into `vendor/` | `petal help package vendor` |
| `package bundle` | Print a program's packages as one JSON document | `petal help package bundle` |
| **Tidy and compare source** | | |
| `fmt` | Rewrite files in the canonical layout | `petal help fmt` |
| `migrate` | Rewrite old syntax and old imports into the current form | `petal help migrate` |
| `suggest` | Suggest safe refactors for a file | `petal help suggest` |
| `refactor` | Carry out a refactor that changes behaviour | `petal help refactor` |
| `ir-equal` | Say whether two files compile to the same program | `petal help ir-equal` |
| **Explore without touching the working tree** | | |
| `session` | Work in a named overlay of the project; commit it when ready | `petal help session` |
| **Inspect the compiler and the dataflow** | | |
| `show` | Print one stage: `tokens`, `ast`, `ir`, `bytecode` or `static` | `petal help show` |
| `graph` | Walk the dataflow graph back or forward from a term, or draw it | `petal help graph` |
| `explain` | Show the chain of terms that produced a value (`why` answers in source lines) | `petal help explain` |
| `propose-edit` | The older name of `solve`, with goals given by position | `petal help propose-edit` |
| **About the binary** | | |
| `help` | Print the commands, a command's page or a guide | `petal help help` |
| `version` | Print the version, and the commit it was built from | `petal help version` |

A command that was renamed says what it is called now, and exits 1.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | The command succeeded |
| 1 | It did not: a bad command line, an error in the program, a failed test, a check that found something (`lint` with errors, `fmt --check`, `migrate --check`), `ir-equal` on two different programs |
| 2 | `ir-equal`: a file does not compile, so there is no answer. `run --host ui-headless`: the script did not load |
| 3 | `lint --verify`, `suggest --apply` and `suggest --verify`: a rewrite could not be proved safe |

Warnings and lint findings do not change the exit code, unless `lint --strict` is
given.

## Environment variables

A flag wins over the variable that does the same thing; `-I` adds to `PETAL_PATH`.

| Variable | Effect |
|---|---|
| `PETAL_PATH` | Directories to search for packages, as with `-I` |
| `PETAL_HOME` | Replaces `~/.petal`, which holds the package cache |
| `PETAL_OFFLINE` | When set, nothing is fetched: no git dependencies and no install on demand |
| `PETAL_SESSION` | Runs every command in the named session, as `--session <name>` does |
| `PETAL_AUTHOR` | Who made an edit, for `petal session log` |
| `PETAL_SEED` | Seeds the random numbers, as `run --seed <n>` does |
| `PETAL_POLICY` | The [run policy](internals/run-policies.md), as `run --policy <name>` does. It applies to embedders too. A value that does not parse is reported on stderr and ignored |
| `PETAL_OPT` | `off`, `none` or `0` is the same as `PETAL_POLICY=baseline`. Read only when `PETAL_POLICY` is not set |

For work on Petal itself:

| Variable | Effect |
|---|---|
| `PETAL_STATIC_AUDIT` | `watch` starts every `Env` under the [static audit](standard-docs/language-guide/static-values.md#tools) and prints each finding on stderr |
| `PETAL_STATIC_CHECK` | `1` rebuilds and compares the static values kept for function bodies, instead of trusting them ([performance.md](dev/performance.md#static-values)) |
| `PETAL_OPT_STATS` | When set, prints what the copy-propagation pass changed and the layout of the static-value cache |

## See also

- [CLI output formats](internals/cli-json.md): the `--json` objects, the state
  file, and the dumps of `petal show`.
- [Debugging](standard-docs/debugging.md): which command answers which question.
- [Testing](standard-docs/testing.md), [Sessions](standard-docs/sessions.md) and
  [Packages](standard-docs/modules/index.md): the guides behind `test`, `session`
  and `package`.
- [Provenance](features/provenance.md) and
  [Direct manipulation](features/direct-manipulation.md): what `why`, `explain`,
  `graph` and `solve` are built on.
- [Changing programs with tools](features/program-modification.md): `fmt`, `lint`,
  `suggest`, `refactor` and `migrate` side by side.
