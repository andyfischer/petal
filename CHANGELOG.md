# Changelog

Notable changes to the Petal language, the `petal` CLI, the standard libraries
and the host integrations. Garden has its own releases (`garden-v*` tags) and
is not tracked here.

Changes not yet released sit under "Unreleased". When a release is cut,
rename that heading to the version and date, and start a new "Unreleased"
above it. See [docs/dev/releasing.md](docs/dev/releasing.md).

## Unreleased

### Added

- `petal init` also writes `AGENTS.md`, Petal in one page, unless the project
  has one. `petal help primer` prints the same page.
- `petal run --host ui-headless --layout` reports text that leaves the window,
  runs out of its button or overlaps other text, and every text line has its
  width.
- `petal help undo`: how to undo, rewind and snapshot a program's state.
- A warning for `xs[i] ?? y` where `xs` is known to be a list: an index past
  the end is an error, which `??` does not catch.

### Changed

- Memoization decides per call site whether it pays, by what replays saved
  against what recording and checking cost, and leaves a call alone for longer
  and longer while it does not. A simulation where every hour is new data runs
  as fast as with memoization off (it took 1.6 times as long), and the UI
  examples keep their gains. `petal run --report memo` shows the ledger.
- A run starts and ends faster: which registers hold builtins, and which names
  can be functions, is worked out once for a program and not on every run. A
  console simulation with short runs takes about 28% less time.

### Fixed

- `petal solve --apply` failed with "no source given for file 0" on a program
  of one file, and its report left out the file and the old value.
- `--save` and `--state-storage` into a folder that does not exist are refused
  before the program runs, not after.
- Memoization (`--runs`, and every host frame loop) could give wrong results:
  a function re-run on trial, to see whether its caller could be replayed,
  applied its writes, prints, random draws and new `state` slots, and the
  caller then did them a second time; and it read cells its caller was about
  to write before they were written. A trial now leaves no trace
  ([memoized scopes](docs/internals/memo-scopes.md)).
- `Env::run_speculative` no longer calls natives whose effect escapes the run,
  or clears the live observations. `Env::set_speculative` does the same for a
  fork a host drives by hand; the web canvas and SDL hosts use it.
- Forking a program whose last run raised an error no longer panics.
- A drag in a host that draws at fractions of a pixel (Garden, the website's
  gallery) accepts an answer within half a pixel again, so a whole-number
  literal can answer it.

## 0.1.0 - 2026-12-24

The first public release. Petal is early and experimental, and large
backwards-incompatible changes are still happening.

What it contains:

- **The language.** Indentation-delimited blocks, `let` dataflow values, `var`
  slots, `state` that persists across frames and live edits, pattern matching,
  records, enums, modules and test blocks. See the
  [Language Guide](docs/standard-docs/language-guide/index.md) and the
  [Builtins Reference](docs/standard-docs/builtins/index.md).
- **The runtime.** A bytecode VM with hot reload that keeps state, snapshots
  and rewind, provenance for any value (`petal why`), and direct
  manipulation, which turns a drag in the output into a source edit. See
  [Why Petal works this way](docs/design.md).
- **The `petal` CLI.** `run`, `test`, `lint`, `fmt`, `migrate`, sessions and
  the package commands. `petal help` is the reference, and
  [docs/CLI.md](docs/CLI.md) is the index.
- **Standard packages.** The `ui` interface, the `bloom` widgets, text layout
  and regex, in [core-stdlib/](core-stdlib/README.md).
- **Hosts.** SDL desktop, web HTML, web canvas and the C bridge, in
  [integrations/](integrations/), plus the Rust crates for building your own
  in [core-sdk/](core-sdk/README.md).
- **Prebuilt binaries** for macOS (Apple Silicon and Intel) and Linux (x86_64
  and arm64), installed by `curl -fsSL https://petal-lang.org/install.sh | sh`.

A build tagged 0.1.0 was published for testing in October 2026. To bring a
project written against it up to date, run `petal migrate .` (`--check`
previews), then `petal lint --fix .`.
