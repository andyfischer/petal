# Petal Documentation

Each topic has one file that owns it. Other files summarize and link there.
When you add to the docs, extend the owner and link to it from elsewhere.

| Folder | What is in it |
|--------|---------------|
| (this folder) | Getting started, the CLI reference, [design.md](design.md) (why the language works the way it does) and the [roadmap](roadmap.md) |
| [standard-docs/](standard-docs/) | Everything a Petal author needs, built into the `petal` binary: `petal help <topic>` prints any file here (any part of its name will do; `language-guide/maps.md` is `petal help language-guide/maps`). The [start-here tutorial](standard-docs/start-here/index.md), the [language guide](standard-docs/language-guide/index.md), the [syntax pages](standard-docs/syntax/index.md), the [builtins reference](standard-docs/builtins/index.md) (generated from the `@doc`s), [modules and packages](standard-docs/modules/index.md), [testing](standard-docs/testing.md), [debugging](standard-docs/debugging.md) and [sessions](standard-docs/sessions.md). These pages link only to each other, because a reader may have nothing but the binary |
| [features/](features/) | For people working on Petal itself: major features, full stack (usage, implementation and expected behavior). What a script author needs of them is in standard-docs/. Hot reload, provenance, direct manipulation, time travel, programs as documents, how sessions work |
| [usage/](usage/) | Building applications with Petal: hosts, embedding, configuration |
| [game-engine-features/](game-engine-features/) | Features that exist for game engines |
| [internals/](internals/) | How one system of Petal works, for people changing it: the [architecture](internals/Architecture.md), the frame gate, static values, the type checker, the linter |
| [dev/](dev/) | Working on this repo: testing, scripts, performance work, migrations, releasing |
| [proposals/](proposals/) | Language and core-design changes that are not decided or not finished |
| [skills/](skills/) | Step-by-step procedures for agents and contributors |

The `ui` and `bloom` packages, the integrations and the examples document
themselves next to their code: see the [petal-ui README](../core-stdlib/ui/README.md),
[`integrations/`](../integrations/) and [`examples/`](../examples/README.md).

## Start here

- [Getting Started](Getting_Started.md): install the CLI, run your first
  program, and find what to read next.
- [Writing Petal](standard-docs/start-here/index.md): a tutorial for programmers new to
  Petal: how programs are shaped, what is different, and how to use the
  tooling.
- [Language Guide](standard-docs/language-guide/index.md): the full tour of the language.
- [Builtins Reference](standard-docs/builtins/index.md): every built-in function, with signatures
  and examples.
- [CLI Reference](CLI.md): every `petal` command, exit codes and environment
  variables. The options of a command are in `petal help <command>`, and the JSON
  output formats in [cli-json.md](internals/cli-json.md).

## Open work

[roadmap.md](roadmap.md) says what is planned and what is not. Changes that
are written up but not decided are in [proposals/](proposals/).

**When work ships, its planning doc goes.** Move what a Petal author needs
into [standard-docs/](standard-docs/) and what a maintainer needs into
[features/](features/) or [internals/](internals/), then delete the proposal.
