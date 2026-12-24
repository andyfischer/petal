# Petal

Petal is a programming language for creative coding. A Petal program stays
open to inspection and editing while it runs: you can change the code and keep
the running state, or drag something in the output and let the runtime work
out the code change.

```petal
import ui

# `state` survives from frame to frame, and across live edits.
state t = 0.0

clear(14, 14, 24)

let cx = screen_width() / 2
let cy = screen_height() / 2

# A five-petal flower that slowly turns.
for i in range(0, 150) do
  let angle = float(i) * 0.042
  let reach = 110.0 + 90.0 * cos(angle * 5.0 + t)
  draw_circle(
    cx: cx + int(reach * cos(angle + t * 0.2)),
    cy: cy + int(reach * sin(angle + t * 0.2)),
    radius: 5, r: 255, g: 110 + i / 2, b: 170)

t += dt()
```

![The sketch above: a pink five-petal flower on a dark background](docs/img/readme-sketch.png)

Change `5.0` to `7.0` while this runs and the flower grows two more petals
without restarting, because `t` is `state` and the reload keeps it.

- **Website:** [petal-lang.org](https://petal-lang.org)
- **Start here:** [Getting Started](docs/Getting_Started.md), then the [Language Guide](docs/standard-docs/language-guide/index.md)
- **See more:** [examples/](examples/README.md) has games, dashboards and productivity apps

> Petal is early and experimental. Large backwards-incompatible changes are
> still happening.

## Install

Install the `petal` CLI as a prebuilt binary (macOS Apple Silicon or Intel,
Linux x86_64 or arm64):

```bash
curl -fsSL https://petal-lang.org/install.sh | sh
petal run -e 'print("hello, world!")'
```

This puts `petal` in `~/.petal/bin` and adds it to your PATH. It needs no
`sudo` and no dependencies. To uninstall, run
`curl -fsSL https://petal-lang.org/uninstall.sh | sh`.

The `petal` CLI runs console programs. A sketch like the one above needs a
host that gives it a window; [Building Apps](docs/usage/building-apps.md)
lists them.

## Build from source

```bash
make build                                              # the compiler and CLI
cli/target/debug/petal run examples/console/fizzbuzz.ptl
make install                                            # release build into ~/.cargo/bin

cd integrations/petal-desktop-sdl                       # the desktop runner (needs SDL2)
cargo run -- path/to/sketch.ptl
```

For the full list of developer commands, see
[Developer Scripts & Commands](docs/dev/scripts.md).

## Why Petal works this way

Most programming languages act like a black box at runtime. The author
writes code, compiles it, runs it, observes the result, then goes back
to modify the code, based on an assumed understanding of how it works.
With Petal, the running program is something that can be inspected and
modified. Authors can modify the output instead of the source code,
and the runtime helps connect the dots to turn their action into a code change.

## Goals

At a high level, the project's goals are:

 - Easy to use, batteries-included for creative applications.
 - Supports live coding.
 - Supports coding by direct manipulation and other outcome-based coding.
 - High introspection and debuggability.
 - Pragmatic instead of principled.

## The ideas behind it

 - **Pure functional semantics.** Values are immutable and effects are known to the
   runtime, so a program can be re-run and replayed safely.
 - **`state` is part of the language.** A value that persists is declared where it is
   used, which is what makes the features below work.
 - **Immediate-mode code.** A program reads top to bottom and describes the current
   frame.
 - **Live editing.** Change the code and the running program keeps its state.
 - **Time travel and speculation.** The runtime can snapshot a program, rewind it, or
   try a change without disturbing the original.
 - **Direct manipulation.** Drag a shape, and Petal works out which numbers in the
   source to change.
 - **Provenance.** Ask where any value came from.

[Why Petal works this way](docs/design.md) explains each one, with the research
behind it. [The roadmap](docs/roadmap.md) says what is planned.

## Repository layout

| Directory | Description |
|-----------|-------------|
| [`core/`](core/) | The core language implementation: lexer, parser, compiler, IR, bytecode VM |
| [`cli/`](cli/) | The `petal` command-line tool |
| [`core-stdlib/`](core-stdlib/README.md) | Standard Petal packages that scripts `import`: the `ui` interface, the `bloom` widgets, text layout, regex. A native package keeps its Rust crate in `native/` |
| [`core-sdk/`](core-sdk/README.md) | Rust crates for building programs around Petal: the pane protocol and its async data client, the headless UI runner, programs-as-documents, and the package manager. Scripts can't import them; hosts and tools link them |
| [`integrations/`](integrations/) | A few native hosts for using Petal in real programs, including: SDL desktop, web HTML, web canvas, and the C bridge |
| [`garden/`](garden/README.md) | Text editor and IDE built with and for Petal |
| [`examples/`](examples/README.md) | Collection of runnable examples |
| [`docs/`](docs/README.md) | Documentation |
| [`editor-support/`](editor-support/README.md) | Files for IDEs, syntax definitions, etc. |
| [`tools/`](tools/) | Scripts and tooling for development |
| [`test/`](test/README.md) | Test suite |

## Documentation

| Document | Description |
|----------|-------------|
| [Getting Started](docs/Getting_Started.md) | Install the CLI, run your first program, and find what to read next |
| [Language Guide](docs/standard-docs/language-guide/index.md) | The full language reference |
| [Inline State](docs/standard-docs/language-guide/inline-state.md) | The `state` keyword: persistent values declared where they are used |
| [Hot Reload](docs/features/hot-reload.md) | What reloading a running program keeps and costs |
| [Sessions](docs/standard-docs/sessions.md) | Named overlays on a project: explore, fork and replay state without touching the working tree, then see what a change can reach |
| [Builtins Reference](docs/standard-docs/builtins/index.md) | Every built-in function |
| [CLI Reference](docs/CLI.md) | Every `petal` command, exit codes and environment variables |
| [Testing](docs/standard-docs/testing.md) | Test blocks, expectations and `petal test` |
| [Modules and Packages](docs/standard-docs/modules/index.md) | `import`, module resolution, `petal.toml`, dependencies, the lockfile and the package commands |
| [Architecture](docs/internals/Architecture.md) | How the implementation works |
| [Changelog](CHANGELOG.md) | What each release contains |

[docs/README.md](docs/README.md) explains how the docs are organized, folder
by folder.

## License

Petal is released under the [MIT License](LICENSE).
