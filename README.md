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

## Language design decisions

### Pure functional semantics

The language embraces pure functional semantics in order to have safe replayability,
where the runtime knows how to re-run a program in a way that has no outside effects.

This means:
 - Most functions are pure.
 - The runtime understands which functions have effects. Functions with effects do not return values.
 - Certain functions like `random()` are special-cased and can be replayed deterministically.
 - Values are immutable.
 - Most code uses dataflow semantics, without circular references.
 - The language does pragmatically allow `var` which is a standard variable slot.

Most programs can be traced as a dataflow diagram, which allows for very high program
introspection.

#### References and research

 - Wadge and Ashcroft, *Lucid, the Dataflow Programming Language* (1985)
 - Halbwachs, Caspi, Raymond and Pilaud, *The synchronous data flow programming language LUSTRE* (Proceedings of the IEEE, 1991)
 - Elliott and Hudak, [*Functional Reactive Animation*](http://conal.net/papers/icfp97/) (ICFP 1997)
 - Czaplicki and Chong, *Asynchronous Functional Reactive Programming for GUIs* (PLDI 2013), the Elm paper

### First-class state declarations

The language has a first-class way of declaring persisted state, using the `state` keyword.
State values persist across time. This is a foundational feature which enables a lot
of interesting editing flows, listed in more detail below.

#### References and research

 - React Hooks ([useState](https://overreacted.io/why-do-hooks-rely-on-call-order/))
 - Jetpack Compose's [positional memoization](https://newsletter.jorgecastillo.dev/p/positional-memoization-in-jetpack)

### Immediate-mode coding

Immediate-mode is a style of coding where the program is a series of procedural function
calls that have an implicit effect of creating a retained data structure. The term was originally
coined in game development as an easy way to create GUIs.

Petal highly embraces and supports immediate-mode style. The `state` language keyword (mentioned above)
helps immediate-mode by giving an easy way to declare persisted state.

#### References and research

 - Casey Muratori, [*Immediate-Mode Graphical User Interfaces*](https://caseymuratori.com/blog_0001) (2005), the talk that named IMGUI
 - [Dear ImGui](https://github.com/ocornut/imgui), the most widely used immediate-mode UI library

### Live code editing

Also called hot reloading, this is a feature where a change to the source code is immediately
visible in the running program.

Petal has great support for live editing, also thanks to the `state` keyword. When the program
is modified live, the Petal runtime will extract all the `state` values from the old code,
and then migrate them into the new code. The use of immediate-mode coding style also helps
Petal programs to be easier to live edit.

#### References and research

 - Tanimoto, *VIVA: A Visual Language for Image Processing* (1990), the source of the "levels of liveness"
 - Bret Victor, [*Learnable Programming*](https://worrydream.com/LearnableProgramming/) (2012)
 - McDirmid, *Living It Up with a Live Programming Language* (OOPSLA 2007)
 - Rein, Ramson, Lincke, Hirschfeld and Pape, [*Exploratory and Live, Programming and Coding*](https://arxiv.org/abs/1807.08578) (The Art, Science, and Engineering of Programming, 2019), a survey of liveness across the research
 - [React Fast Refresh](https://reactnative.dev/docs/fast-refresh)

### Time travel debugging

With time-travel debugging, the runtime can take snapshots of old program states, and these can be
restored and replayed later. This feature is also thanks to `state` declarations and
the pure-functional semantics.

#### References and research

 - Bil Lewis, [*Debugging Backwards in Time*](https://arxiv.org/abs/cs/0310016) (2003)
 - Elm's [time-traveling debugger](https://elm-lang.org/news/time-travel-made-easy) (2014)
 - Dan Abramov, [*Live React: Hot Reloading with Time Travel*](https://www.youtube.com/watch?v=xsSnOQynTHs) (2015)

### Speculative execution

With speculative execution, we can safely re-run the same program, maybe with slight variations,
to explore or predict something. The Petal runtime knows how to freeze and duplicate state,
so the speculative runs are each isolated.

#### References and research

 - Warth, Ohshima, Kaehler and Kay, [*Worlds: Controlling the Scope of Side Effects*](https://tinlizzie.org/VPRIPapers/tr2011001_final_worlds.pdf) (ECOOP 2011)
 - Harris, Marlow, Peyton Jones and Herlihy, *Composable Memory Transactions* (PPoPP 2005), whose undo-log approach Petal's speculative execution resembles
 - Horowitz, Blinn and Heer, *Declarative Dragging* (UIST '26), which renders each candidate state speculatively

### Outcome-based programming

Outcome-based programming is an umbrella term for a few strategies for modifying
a program's code based on its output.

Usually when modifying code, the author works directly with the source code, and they have to
use their imagination and a mental model to predict how their code change will
affect the program's eventual behavior.

With outcome-based programming, we can have edit operations that use the program's actual observed output
as a reference point. And based on that, the author can express 'desired' or 'goal' outcomes.
The runtime can then work backwards to resolve those goals against the program's structure,
and figure out a code modification that satisfies them.

It's not a foolproof technique. There
are a lot of situations where solving a goal might be ambiguous or unsolvable. In most
cases there are several possible solutions, so it becomes a back-and-forth process where the author
needs to give restrictions on which part of the program is eligible to be modified. But
it generally works pretty well, and often has less cognitive load than traditional programming.

Here are some examples:

#### Programming by direct manipulation

In this feature, the author interacts with the running program, often by clicking and dragging
objects, and the runtime translates the drag gesture into a change to the source code.

For example, dragging a circle on the canvas rewrites the numbers passed to the
`draw_circle` call that drew it.
Only literal values change; the rest of the file keeps its formatting
and comments.

The *Declarative Dragging* paper showed that this needs no differentiation
built into the language: re-running the code and watching what moves is enough.

##### References and research

 - Bret Victor, [*Inventing on Principle*](https://vimeo.com/906418692) (2012)
 - Horowitz, Blinn and Heer, *Declarative Dragging* (UIST '26)
 - Chugh, Hempel, Spradlin and Albers, [*Programmatic and Direct Manipulation, Together at Last*](https://arxiv.org/abs/1507.02988) (PLDI 2016), the Sketch-n-Sketch paper
 - Shneiderman, *Direct Manipulation: A Step Beyond Programming Languages* (IEEE Computer, 1983)

#### How goals get solved

Petal works a goal back to the source with three tools:

 - **Algebraic inversion.** When the value runs through a chain of `+ - * /`, the
   literal that makes it hit the goal can be solved for exactly, with no iteration.
 - **Measured sensitivities and Gauss-Newton steps.** In general, Petal re-runs the
   code with each candidate literal nudged, measures how the output moved (finite
   differences), and takes damped Gauss-Newton steps toward the goal, re-running to
   verify each one. Each measurement also says how far to trust it: smooth, a kink,
   a branch that flipped, a step. Scripts get the same machinery through the
   `autodiff` package (`deriv`, `jacobian`, `solve_step`, `solve`).
 - **Speculative search.** Every probe runs speculatively: its `state` writes and
   drawing are put back afterwards, so a whole view or simulation step can be tried
   as a candidate without disturbing the running program.

Exact derivatives are planned to come back as a symbolic analysis of the program's
term graph, with differences as the fallback for what it can't differentiate.

##### References and research

 - Spreadsheet goal seek and `scipy.optimize`, which default to finite differences
 - Nocedal and Wright, *Numerical Optimization* (Springer, 2006), for Gauss-Newton and damping
 - Baydin, Pearlmutter, Radul and Siskind, [*Automatic Differentiation in Machine Learning: a Survey*](https://arxiv.org/abs/1502.05767) (JMLR 2018), for the symbolic route

### Provenance

Provenance means looking at a value and answering the question, "where did this value come from?".
When a program is represented as a dataflow graph, it's straightforward to find an output's
provenance. This helps with introspection and debuggability.

#### References and research

 - Ko and Myers, *Designing the Whyline: A Debugging Interface for Asking Questions about Program Behavior* (CHI 2004), which answers "why did" and "why didn't" questions about a run
 - Weiser, *Program Slicing* (ICSE 1981), on finding the parts of a program that a value depends on
 - Perera, Acar, Cheney and Levy, *Functional Programs that Explain Their Work* (ICFP 2012)
 - Buneman, Khanna and Tan, *Why and Where: A Characterization of Data Provenance* (ICDT 2001)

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
| [Sessions](docs/features/sessions.md) | Named overlays on a project: explore, fork and replay state without touching the working tree, then see what a change can reach |
| [Builtins Reference](docs/standard-docs/builtins/index.md) | Every built-in function |
| [CLI Reference](docs/CLI.md) | Every `petal` subcommand and flag |
| [Testing](docs/standard-docs/testing.md) | Test blocks, expectations and `petal test` |
| [Modules and Packages](docs/standard-docs/modules/index.md) | `import`, module resolution, `petal.toml`, dependencies, the lockfile and the package commands |
| [Architecture](docs/dev/Architecture.md) | How the implementation works |
| [Changelog](CHANGELOG.md) | What each release contains |

[docs/README.md](docs/README.md) explains how the docs are organized, folder
by folder.

## License

Petal is released under the [MIT License](LICENSE).
