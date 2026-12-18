# Petal Documentation

Each topic has one file that owns it. Other files summarize and link there.
When you add to the docs, extend the owner and link to it from elsewhere.

| Folder | What is in it |
|--------|---------------|
| (this folder) | Getting started, the Writing Petal tutorial and the CLI reference |
| [standard-docs/](standard-docs/) | Guides built into the `petal` binary: `petal help <topic>` prints any file here (any part of its name will do; `language-guide/maps.md` is `petal help language-guide/maps`). The [start-here tutorial](standard-docs/start-here/index.md), the [language guide](standard-docs/language-guide/index.md), the [builtins reference](standard-docs/builtins/index.md) (generated from the `@doc`s), [testing](standard-docs/testing.md), [modules and packages](standard-docs/modules/index.md), the [syntax pages](standard-docs/syntax/index.md) (one per piece of syntax that needs more than a paragraph) and [sessions](standard-docs/sessions.md) |
| [features/](features/) | The features that cut across the language, the runtime and the tools: hot reload, provenance, direct manipulation, sessions (the language features `state`, `memo`, static values, `speculate` and differentiation are in [standard-docs/language-guide/](standard-docs/language-guide/index.md)) |
| [usage/](usage/) | Building real applications: hosts, embedding, configuration |
| [game-engine-features/](game-engine-features/) | Features that exist for game engines |
| [internals/](internals/) | Developer guides to one internal system each |
| [dev/](dev/) | Architecture, contributor guides, design records. The records are working documents and may carry point-in-time status |
| [proposals/](proposals/) | Researched proposals for language and core-design changes, with what was decided |
| [skills/](skills/) | Step-by-step procedures for agents and contributors |
| [aspirational-ideas/](aspirational-ideas/README.md) | Directions not yet built: design notes and sketches |
| [tasks/](tasks/) | Open work (see below) |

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
- [CLI Reference](CLI.md): every `petal` subcommand and flag, plus the JSON
  output formats.

## Open work

[tasks/todo.md](tasks/todo.md) is the ranked list of everything still open,
re-checked against the source on its date. The other files in
[tasks/](tasks/) hold the detail it links to: per-area follow-ups, debriefs
and migration notes. Each one records the state of things on its date. When
an item ships, take it out of todo.md and out of its detail file, and delete
the detail file once nothing in it is open.
