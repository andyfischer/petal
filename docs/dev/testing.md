# Testing

Petal's tests are split between the Rust suite (`cd core && cargo test`: unit
tests in `core/src/`, integration tests in `core/tests/all/`) and a vitest
integration suite in `test/vitest/` that shells out to the compiled `petal`
binary and asserts on its output. This document covers both and the tooling
built around them. The commands are listed in [scripts.md](scripts.md#testing);
the layout of `test/` is in [`test/README.md`](../../test/README.md).

## Tests written in Petal

A test about what a program *evaluates to* can be written in Petal, as
`test "name" do … end` blocks checked with `expect_eq` and friends
([docs/standard-docs/testing.md](../standard-docs/testing.md)). `test/ptl/` holds such files, and a few
examples carry tests beside their code (`examples/console/fibonacci.ptl`,
`examples/console/text_utils.ptl`,
`examples/games/physics-playground/physics.ptl`).

```bash
petal test test/ptl examples/console     # run them directly
cd cli && cargo test --test ptl_tests    # the same files, held by cargo test
```

`cli/tests/ptl_tests.rs` runs them through the runner behind `petal test`
and also covers the command itself; `core/tests/all/test_blocks.rs` covers the
syntax, the expectations and the host API. Reach for a Petal test when the
case is "this expression has this value". A test of an error message, of the
IR or of a tool's output stays in Rust or vitest: a Petal test cannot catch
a runtime error.

## Integration tests (vitest)

Run from the repo root (`npm test` runs everything once):

```bash
npx vitest run                     # run everything once
npx vitest                         # watch mode
npx vitest test/vitest/ir-basics.test.ts  # one file
npx vitest -t "emits Add"          # tests matching a name
```

The binaries are built once per test session by `test/vitest/global-setup.ts`
(wired through `globalSetup` in `vitest.config.ts`): `petal`, the headless UI
driver `petal-ui-run` and Garden's `garden-panel-run`, the same three CI's
vitest job builds. On a fresh checkout the first run spends a few minutes
building the two drivers; later runs only rebuild what changed.

Each file in `test/vitest/*.test.ts` covers one language area or one command:
`ir-*.test.ts` check the shape of the compiled IR (constants, control flow,
functions, state, ...), and the rest exercise builtins, syntax, error
formatting, modules, the dataflow query commands, and so on. Browse the
directory for the current set.

### Helpers (`test/vitest/helpers.ts`)

The helpers export `PETAL`, the path of the built binary, and
`petalCapture(args, input?)`, the argv-based spawn every other helper builds
on. The ones most tests use:

- `runPetal(code)` / `runPetalError(code)` — run a snippet, return stdout, or
  stderr for an expected failure.
- `runPetalFile(path)` — run a file; throws if it fails.
- `checkJson(code)` / `checkStrict(code)` — `petal lint --json` / `--strict`.
- `showIrJson(code)`, `showAstJson(code)`, `showTokensJson(code)`,
  `showBytecodeJson(code)` — parsed `--json` dumps.
- `graphJson(code, terms, direction?, slice?)`, and the shorthands over it
  `showProvenanceJson`, `showDependentsJson`, `showSliceJson`, plus
  `explainJson` — the dataflow query commands.
- `runIr(irJson)` / `runIrFile(path)` — run JSON IR through `run --ir`.
- `userTerms(ir)` — the IR's terms minus builtin phantoms.
- `termByName(ir, name)`, `termById(ir, id)`, `termsByOp(ir, op)` — term
  lookup.

### Example programs

`test/vitest/test-samples.test.ts` runs every `examples/console/*.ptl` file and
asserts it exits without error. It is part of the normal vitest run:

```bash
npx vitest run test/vitest/test-samples.test.ts
```

For a stronger check, `./tools/test-examples.ts` (`npm run test-examples`)
runs each example with the optimizer on and off (`--no-opt`) and requires
identical output between the two, runs it twice on one stack with the
static-value cache on and off (`--runs 2` under the `replay` and
`replay-static` policies) and four times under `fast` and `baseline`, requires
those to agree, and requires the single
run to match the golden corpus in `test/example-golden/`. Add `--full` to see
full output instead of an 8-line preview. `./tools/gen-example-golden.ts`
re-baselines the corpus; run it deliberately, since a golden update asserts
that behavior was meant to change.

`./tools/test-policies.ts` (`make test-policies`) does the policy half of that
for the UI examples: each gets 60 frames of the same scripted random input
under `fast`, `replay` and `baseline`, and the traces must be the same.

### Documentation snippets

`test/vitest/doc-snippets.test.ts` compiles every ```` ```petal ```` code block
in `docs/` with `petal lint --lenient`, and runs the blocks that
carry `print(...) # expected` comments and compares the output. A block
tagged ```` ```petal ignore ```` is skipped. Pages under `docs/dev/` are
not checked.

## Rust tests

`cd core && cargo test` runs the unit tests inside `core/src/` and the
integration tests in `core/tests/all/`, one file per area (`hot_reload.rs`,
`state_call_paths.rs`, `modules.rs`, ...). Those files are modules of one test
binary, `all` (`core/tests/all/main.rs` lists them), so a run builds and links
one binary rather than ninety; `cargo test --test all hot_reload::` runs one
file's tests. A new file goes in `core/tests/all/` with a `mod` line in
`main.rs`. Only a test that changes process-wide state (an environment
variable, a registered package manager) gets a binary of its own, as
`core/tests/static_audit_env.rs` does. The differential
tests that hold the optimizer to the unoptimized baseline are in
`core/src/backend/bytecode/tests.rs` and the fuzzers beside it. What the suite
costs, and the sweeps that are not part of it, are under
[What the Rust suite costs](#what-the-rust-suite-costs).

`core/tests/all/script_cases.rs` runs the script regression cases: every
`test/<case>/` directory with a `main.ptl` and an `expects` file, which gives
the expected output and ceilings on copies and allocations. The format is in
[`test/README.md`](../../test/README.md#script-regression-cases).

The UI library has its own suite (`cd core-stdlib/ui/native && cargo test`), which
tests `petal-ui` itself: input, hit testing, layers, widgets. The headless
tooling has its own (`cd core-sdk/petal-ui-headless && cargo test`: the
harness clock, scenarios, the `petal-ui-run` and `petal-ui-propose-edit` CLIs),
and Garden's panel stubs and runner theirs (`cd garden && cargo test -p
garden-script -p garden-panel-run`).
The core features that need a UI host to exercise — the frame gate, memoized
scopes, the static-value cache, the effect audit and direct manipulation — are
tested over the panel corpus by `test/ui-corpus/` (`make test-ui-corpus`, or
`cd test/ui-corpus && cargo test`), under the headless harness; see
[headless-ui-run.md](headless-ui-run.md) and
[`test/README.md`](../../test/README.md#testui-corpus). Its `dm_study` test drags every
goal of `examples/direct-manipulation/` through direct manipulation and
checks the edit by hot reload. It is slow in a debug build, so run it with
`--release`. The ignored `full_study` regenerates
[direct-manipulation-study.md](../internals/direct-manipulation-study.md); the
command is in that file's §7.

### Suites outside CI

Some crates have Rust suites that no CI job runs, because CI time is kept for
what changes most. `make extensive-tests` (`tools/extensive-tests.sh`) runs
them all with one command: `core-sdk/programs-as-documents`,
`core-sdk/petal-query`, `core-sdk/gpp`, `core-sdk/petal-batch`,
`core-sdk/petal-session`,
`core-stdlib/query/native`, `integrations/petal-desktop-sdl`,
`integrations/petal-web-canvas/rust` (its native tests),
`editor-support/tree-sitter-petal`, `examples/custom-apps/petal-fantasy-nes`
and the Garden workspace (`cd garden && cargo test`). Every suite runs even
after one fails, and a pass/fail line per suite comes at the end; the exit
status is non-zero if any failed. Each crate has its own `target/`, so a first
run builds `petal` several times over: expect a long run. Run it before a
release, after a change to the embedding API, or when one of these crates is
touched. The `Extensive tests` GitHub workflow runs the same target, only when
started by hand (`gh workflow run extensive-tests.yml`).

It needs SDL2, SDL2_image and SDL2_ttf (`brew install sdl2 sdl2_image
sdl2_ttf`, or `libsdl2-dev libsdl2-image-dev libsdl2-ttf-dev`; on macOS the
script adds `/opt/homebrew/lib` to `LIBRARY_PATH`), a C compiler for
tree-sitter, and on Linux GTK 3 and xkbcommon headers for Garden. Arguments
are passed to every `cargo test`: `tools/extensive-tests.sh --no-run` only
builds the tests.

## Proofs and exhaustive checks

The core numeric semantics (checked arithmetic, `==` and `<` across int and
float, the `sort` order, state-key hashing, index and slice resolution) are
proven for every input with the Kani model checker, and `core/tests/all/small_scope.rs`
checks every small program end to end. See
[formal-verification.md](formal-verification.md).

## Deterministic runs

Two knobs make a run byte-reproducible, which is what before/after diffing of
a refactor needs (see [refactor-verification.md](refactor-verification.md)):

- **`petal run --seed <n>`** (or `PETAL_SEED`, or `Env::set_seed` in an
  embedder) fixes the `random` / `random_int` / `choose` stream.
- **`petal run --error-format bare`** (also on `lint`) prints the error
  message without its position, so a re-indenting refactor does not show up
  as an output diff. The verifier treats a warnings-only difference as a note
  rather than a failure.

Both flags, with what each leaves alone, are in
`petal help run`.

Covered by `test/vitest/seed.test.ts`, `test/vitest/error-format.test.ts`, and the
`env::tests::seed_tests` / `cli::tests` Rust unit tests.

## Verifying a refactor

A large mechanical change — `petal lint --fix` over the tree, an optimizer
pass, a prelude rewrite — wants proof that it preserved behavior.
`tools/verify.ts` provides it: it runs a *plan* of cheapest-first checks
(`compiles`, `ir-equal`, `control-run`, `run-diff`, `golden`) over a corpus of
`.ptl` files, on two sides that differ along exactly one axis.

```sh
# source A/B — the same binaries over two source trees
./tools/verify.ts --plan lint-fix --before ab3304a~1 --after .

# binary A/B — the same sources under two `petal` builds
./tools/verify.ts --plan compiler --before-bin old/petal --after-bin cli/target/debug/petal
```

`--before` takes a git ref (materialized with `git archive` under the
artifacts dir) or a directory. Each file gets one row: its `kind` (`console`,
`ui`, `module`, `unsupported`, classified by evidence rather than a hand
list) and a verdict (`identical-ir`, `identical-trace`, `nondeterministic`,
`changed`, `compile-error`, `driver-error`, `unsupported`, `module`). The
process exits non-zero if anything is `changed`, `compile-error`, or
`driver-error`.

`driver-error` means the driver binary never launched, as opposed to running
and failing. It is reported separately because both sides of a spawn failure
emit the same empty output, which compares equal; without it a missing
`petal-ui-run` would report every UI app as `identical-trace` and exit 0. A UI
corpus checks for the driver up front (`cd garden && cargo build -p
garden-panel-run`).

A failure leaves a replay bundle under
`.temp/verify-runs/<plan>-<timestamp>/<file>/`: the resolved `plan.json`, the
`scenario.json` and `seed` used, both traces, and a `repro.sh` that
reproduces the diff from any working directory. Useful flags: `--only
<substring|glob>`, `--jobs N`, `--frames N`, `--update-golden`.

`test/ui-golden/index.json` is the UI analogue of `test/example-golden/`: the
sha256 of each UI app's 60-frame `monkey:1`, seed-1 trace. Only the hashes are
checked in (the traces total ~72 MB), so a golden mismatch is a signal to
re-run the app and diff locally. Re-baseline it deliberately with
`--update-golden`.

A switch of the UI driver can be the axis too: give one side a wrapper
script. This runs every UI app in the plan with the static-value cache off
on one side and on on the other:

```sh
printf '#!/bin/sh\nexec %s/garden/target/debug/garden-panel-run --policy fast-static "$@"\n' "$PWD" > /tmp/ui-run-nocache.sh
chmod +x /tmp/ui-run-nocache.sh
./tools/verify.ts --plan compiler \
    --before-bin cli/target/debug/petal --after-bin cli/target/debug/petal \
    --before-ui-bin /tmp/ui-run-nocache.sh \
    --after-ui-bin garden/target/debug/garden-panel-run
```

The `golden` step needs no such help: `petal-ui-run` runs the default policy,
cache included.

Plans live in `test/verify-plans/`. A plan's `exclude` list drops directories
from its corpus roots (the vitest fixtures under `test/vitest`). A plan's `include` list names module search
directories (relative to each side's root) handed as `-I` to every side of the
run — the UI driver, `petal lint`, and `petal run` alike — so corpus apps that
import a shared Petal library (`core-stdlib`, which ships the `bloom` package)
still compile. A step that dropped the `-I` would write such an app off as
`unsupported` and silently skip its golden hash. The design is in
[refactor-verification.md](refactor-verification.md).

## The static-value cache

Every test of the cache is a differential: the cache on against off, a reload
that follows the diff against one that rebuilds everything, and the cache
checking itself (`PETAL_STATIC_CHECK=1`). The oracles, the test files and the
fuzzers (`static_fuzz`, `static_fn_fuzz`, `enum_all_fuzz`;
`PETAL_FUZZ_ITERS=<n>` for a soak) are listed in
[static-values.md](../internals/static-values.md#tests-fuzzers-and-oracles).

When a cache differential fails, suspect both sides. A kept value is
immutable, so the run with the cache can be the correct one and an in-place
rewrite in the other the bug.

## IR equivalence

`petal::ir_equiv::ir_equivalent(a, b)` answers "are these two compiled
programs the same program?", ignoring everything positional: spans, file ids,
the source map, comments, whitespace, and the numeric ids of terms, blocks,
and constants (constants compare by value). It is exposed as `petal ir-equal
<a> <b>` (exit 0 equal / 1 different / 2 a side failed to compile) and used
by `petal lint --fix --verify`, which refuses to write a rewrite it cannot
prove equivalent (exit 3).

Its unit tests live in `core/src/ir_equiv.rs`; the CLI and lint contracts are
covered by `test/vitest/ir-equal.test.ts`. The load-bearing tests are
`fmt::tests::fmt_is_ir_equal_and_idempotent_over_repo_corpus` (every `.ptl` in
the repo that compiles standalone formats to identical IR, and formatting is a
fixed point) and `fmt::tests::fmt_undoes_mangled_indentation_over_repo_corpus`
(every file with three extra spaces on every line formats back to the same
text). Those are the properties that make `petal fmt` safe to run over the
whole corpus.

### What the Rust suite costs

`make test-core` runs both feature configs, with cargo-nextest (every test in
its own process, the test binaries side by side) or plain `cargo test`
(binaries in turn). Expect several minutes. Build and test parallelism are
capped at six and the targets run under `nice`; the limits and how to lift
them are in AGENTS.md.

Four unit tests sweep every `.ptl` file in the repository (found by
`test_corpus::repo_ptl_files`, which skips `node_modules`, `target`
and dot-directories) in a debug build, and cost more than the rest of the
suite put together. They are `#[ignore]`d, so `cargo test` does not run them;
`make expensive_lint_tests` does, and CI runs it on every push, in its own job
beside the main test run. Run it yourself after changing `petal fmt`, a lint
rule, the lexer or parser, or the CST:

- `lint::tests::lint_preserves_compilation_over_repo_corpus` (the longest)
- `fmt::tests::fmt_is_ir_equal_and_idempotent_over_repo_corpus`
- `fmt::tests::fmt_undoes_mangled_indentation_over_repo_corpus`
- `cst_project::tests::projected_ast_matches_parser_over_repo_corpus`

Together they take minutes. Each fans out over the corpus on half the
machine's cores; `PETAL_TEST_JOBS=<n>` sets the number.

A debug build checks that the AST projected from the CST is the parser's own
(`cst/driver.rs`), once per distinct source text per process, by comparing
hashes. Keep a debug-only check of that kind cheap per call: the suite parses
the stdlib once per `Env`.

```bash
make expensive_lint_tests                       # the four sweeps
PETAL_TEST_JOBS=2 make expensive_lint_tests     # the same, on two threads
cd core
cargo test --lib                                # every unit test but the sweeps
cargo test --lib typecheck::                    # one module's unit tests
cargo test --test all hot_reload::              # one integration test file
cargo test --lib fmt_is_ir_equal -- --ignored   # one sweep
```

The vitest suite is light by comparison. `npx vitest run --maxWorkers=2
--minWorkers=1` limits it to two workers.

## The C/C++ bridge

`integrations/petal-c-bridge` (see [embedding-c.md](../usage/embedding-c.md)) is
built against the in-repo `core/`, `core-stdlib/ui/` and `core-sdk/petal-query/` crates, so
it is the first thing to break when an `Env` or petal-ui API it uses changes
shape. `make test-c-bridge` configures it with CMake + Ninja under
`integrations/petal-c-bridge/build/` and runs `ctest`: the C++ suite
(`tests/bridge_tests.cpp`, filterable by name:
`integrations/petal-c-bridge/build/petal_bridge_tests reload`), a plain-C
smoke test that keeps the header valid C, the `hello` example, and the
crate's Rust unit tests. CI runs the same in the `c-bridge` job.
