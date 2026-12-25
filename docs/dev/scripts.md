# Developer Scripts & Commands

The commands used to build, run, test, and benchmark Petal during
development.

## Make targets

The [`Makefile`](../../Makefile) wraps the most common tasks. Run `make` (or
`make help`) to list them.

| Command | Description |
|---------|-------------|
| `make build` | Build the Petal compiler (debug). Binary lands at `cli/target/debug/petal`. |
| `make install` | Install the `petal` binary (release) from this checkout into cargo's bin dir (`cargo install --force --path cli`). |
| `make -C garden install` | Install `garden` and its GPP clients (release) into cargo's bin dir, and seed `~/.garden` if it is missing. [`garden/Makefile`](../../garden/Makefile) has Garden's own targets. |
| `make test` | Build, then run the full vitest suite (which also runs every `examples/console/*.ptl`). |
| `make test-core` | Run the `petal` crate's Rust tests twice, without and with `--features libraries`; uses [cargo-nextest](https://nexte.st) when installed (plus `cargo test --doc`). See [AGENTS.md](../../AGENTS.md#running-the-rust-tests). |
| `make test-examples` | Pass/fail golden check of every `examples/console/*.ptl` (`tools/test-examples.ts`): optimizer on and off and the static-value cache on and off, and the `fast` and `baseline` policies must agree, and match `test/example-golden/`. CI runs it. |
| `make test-policies` | Every UI example under the `fast`, `replay` and `baseline` run policies (`tools/test-policies.ts`): 60 frames of scripted random input must give the same trace. About a minute. |
| `make test-ui-corpus` | Run the core-feature tests over the panel corpus in `test/ui-corpus` (frame gate, memo, static cache, effect audit, direct manipulation). See [`test/README.md`](../../test/README.md). |
| `make test-c-bridge` | Build `integrations/petal-c-bridge` (the C/C++ embedding bridge) with CMake + Ninja and run its `ctest` suite: C++ tests, plain-C smoke test, example, and the crate's Rust unit tests. Needs CMake, Ninja and a C++20 compiler. See [embedding-c.md](../usage/embedding-c.md). |
| `make expensive_lint_tests` | Run the four `#[ignore]`d sweeps that hold `petal fmt`, `petal lint` and the CST projection to every `.ptl` in the repo. Minutes of CPU; `PETAL_TEST_JOBS=<n>` caps the threads. Not part of `cargo test`. See [testing.md](testing.md#what-the-rust-suite-costs). |
| `make extensive-tests` | Run the Rust suites no CI job runs (`tools/extensive-tests.sh`): `core-sdk/{programs-as-documents,petal-query,gpp,petal-batch}`, `core-stdlib/query/native`, `integrations/petal-desktop-sdl`, `integrations/petal-web-canvas/rust` (native), `editor-support/tree-sitter-petal`, `examples/custom-apps/petal-fantasy-nes` and the Garden workspace. Every suite runs even after a failure; a pass/fail summary comes last and the exit status is non-zero if any failed. Slow (each crate has its own `target/`), so not part of CI; run it by hand, or start the `Extensive tests` workflow (`gh workflow run extensive-tests.yml`). Needs SDL2, SDL2_image and SDL2_ttf (`brew install sdl2 sdl2_image sdl2_ttf`; the script adds `/opt/homebrew/lib` to `LIBRARY_PATH` on macOS) and a C compiler. Extra arguments go to every `cargo test`: `tools/extensive-tests.sh --no-run` only builds. See [testing.md](testing.md#suites-outside-ci). |
| `make prove` | Run the Kani proof harnesses (`cargo kani`) for the core numeric semantics. Needs Kani installed; see [formal-verification.md](formal-verification.md). |
| `make clean` | Remove Rust build artifacts: `cargo clean` in every crate or workspace of the repo (any tracked `Cargo.toml`) that has a `target/` dir. |

## Building & running

| Command | Description |
|---------|-------------|
| `cd cli && cargo build` | Build the debug binary. |
| `cd cli && cargo build --release` | Build the optimized binary at `cli/target/release/petal` (used by the benchmarks). |
| `cd core && cargo test` | Run the language's Rust tests. |
| `cd cli && cargo test` | Run the CLI's tests, which drive the `petal` binary (package manager included). |
| `cd core-sdk/petal-pkgman && cargo test` | Run the package manager's unit tests. |
| `./tools/run-petal.ts run <file.ptl>` (or `npm run petal -- run <file.ptl>`) | Run Petal locally: rebuilds the binary if needed, then forwards all arguments to `petal`. |
| `./tools/run-petal.ts run -e '<expr>'` | Run a one-liner. |
| `cli/target/debug/petal run <file.ptl>` | Run the binary directly (no auto-rebuild). |

## Testing

See [testing.md](testing.md) for the full guide.

| Command | Description |
|---------|-------------|
| `npm test` | Run the vitest suite once, from the repo root. |
| `npm run test:watch` | Vitest in watch mode. |
| `npx vitest run test/vitest/ir-basics.test.ts` | Run one test file. |
| `cd core && cargo test --test all script_cases::` | Run the script regression cases under `test/<case>/` (a `main.ptl` plus an `expects` file). See [`test/README.md`](../../test/README.md). |
| `cd core && cargo kani --solver cadical` | Prove the contracts of `core/src/numeric.rs` for every input. `--harness <name>` runs one. See [formal-verification.md](formal-verification.md). |
| `PETAL_SMALL_SCOPE_TOKENS=4 cargo test --release --test all small_scope::` | Run the small-scope exhaustive check over every program of up to 4 tokens (6.3M programs, about a minute). The default `cargo test` covers 2. |
| `./tools/test-examples.ts` (or `npm run test-examples`) | Run every `examples/console/*.ptl` with the optimizer on and off (`--no-opt`), require identical output between the two, require two runs on one stack to print the same with the static-value cache on and off (`--runs 2` under `replay` and `replay-static`), require four runs to print the same under `fast` and `baseline`, and require the single run to match the golden corpus in `test/example-golden/`. |
| `./tools/test-examples.ts --full` | Same, but print full output rather than an 8-line preview. |
| `./tools/gen-example-golden.ts` | Re-baseline `test/example-golden/` from the current output. Run deliberately: a golden update asserts that the intended behavior changed. |
| `cd core-sdk/petal-ui-headless && cargo run --bin petal-ui-run -- <app.ptl> [flags]` | Run a **UI** app headlessly for N frames and write a JSONL trace of draw commands, `state`, prints, and errors. Deterministic given `--seed` and `--scenario`. See [headless-ui-run.md](headless-ui-run.md). |
| `petal-ui-run <app.ptl> --scenario monkey:7 --frames 120 --out trace.jsonl` | The same, driven by a generated pseudo-random input scenario. |
| `petal-ui-run <app.ptl> --gate-stats` | Frames run vs skipped by the frame gate, with a histogram of why frames ran — the first thing to check when a panel that should idle keeps running. `--no-gate` runs every frame. See [frame-gate.md](../internals/frame-gate.md). |
| `petal-ui-run <app.ptl> --memo-stats` | The memo's counters (scopes replayed, re-run, recorded, folded, effectful) — the first thing to check when a widget that should replay keeps running. `--no-memo` runs every call. See [memo-scopes.md](../internals/memo-scopes.md). |
| `petal-ui-run <app.ptl> --effect-audit` | Watch what every native does over the run and report each one whose behavior differs from its declared effect row: under-declared (a staleness bug the memo cannot see; exit 3) or over-declared (a facet this run never took). `petal run --report effects` does the same for a plain script; `cd test/ui-corpus && cargo test --test effect_audit -- --nocapture` runs it over the whole corpus. See [Catching it with the effect audit](../usage/ffi.md#catching-it-with-the-effect-audit). |
| `petal run --report static <file>` / `petal-ui-run <app.ptl> --static-audit` | Hold `petal show static` against a run: report every dynamic input (binding, host data, resource, output, effect, random stream, `state`, non-constant native) touched while a term classified static was being evaluated, naming the declaration, the input and the call. The oracle for `CONST` registrations. `--static-only` evaluates just the static top-level statements, so it builds a script's constant tables without its host. Exit 1 (`petal run`) or 4 (`petal-ui-run`) on a failure. |
| `PETAL_OPT_STATS=1 PETAL_POLICY=fast petal show bytecode <file> >/dev/null` | What the static-value cache makes of a script: candidate stretches, the ones a frame can skip and the segments they are cut into (one per stored value), slots (one line each, by declaration), and how many root instructions and allocations a frame that skips them all leaves out. Needs no host. `Env::static_values(stack)` is the same for a running stack, with what each slot holds. |
| `cd test/ui-corpus && cargo test --release --test static_cache -- --ignored --nocapture measure` | Instructions and allocations per frame over the panel corpus with the static-value cache off and on, as a table. |
| `PETAL_STATIC_AUDIT=watch cargo test --no-fail-fast -- --nocapture` | Run any test suite with the static audit on in every `Env`; each finding is a `static audit failure:` line on stderr. Search for those lines and do not read the exit code: the audit turns the static-value cache off, so every test that asserts the cache kept or skipped something fails under it (all in the `static_*` suites, `const_decl`, `hot_reload` and the fuzzers' "the generator reaches" tests), as does the one that checks the variable is off by default. `core/tests/all/static_audit.rs` plants natives that lie and prints 11 findings on purpose; a finding from any other binary is a bug. |
| `PETAL_STATIC_CHECK=1 cargo test --no-fail-fast -- --nocapture` | Run any test suite with the cache checking the values it keeps for function bodies (`Env::set_static_check`) in every `Env`: the code runs on every call and a value built different from the one kept prints a `static check failure:` line on stderr, naming the function and line. A kept value that differs only in having been frozen (the program froze something that holds what the function returned) prints a `static check note:` line instead: the contents are the same and the cache did nothing wrong. Three tests of `core/tests/all/static_in_functions.rs` fail under it by design, two that count skips and the one that pins what `freeze` can tell, which also prints the one expected note (`mk (line 2)`); any `static check failure:` line is a bug in the cache. |
| `./tools/verify.ts --plan <plan> --before <ref\|dir> --after <dir>` | Prove a refactor was behavior-preserving by running a plan of checks over a corpus. Use `--before-bin`/`--after-bin` to compare two binaries instead. Plans live in `test/verify-plans/` and name in-repo roots only; add projects outside the repo with `--external <dir>` or `PETAL_EXTERNAL_CORPORA=dir1:dir2`. See [testing.md](testing.md#verifying-a-refactor). |
| `./tools/verify.ts --plan compiler ... --update-golden` | Re-baseline `test/ui-golden/index.json` (a sha256 per UI app trace) from the after side. Run deliberately. |

## Benchmarking

| Command | Description |
|---------|-------------|
| `petal bench <file> --fn <name> [--fn <name>]...` | What one call of a named function costs, over the calls the script itself makes: calls, instructions and ms per call (min / median / p95, inclusive and self), allocations, list/record copies and collections per call, with the optimizer on and off side by side. Re-runs the file for about a second per side (`--iters N` pins the count); `--json` for a machine-readable report. Core-host scripts only. See `petal help bench`. |
| `./tools/bench-opts.ts` | Time every [`test/benchmarks/`](../../test/benchmarks/)`*.ptl` with the optimizer on and off (release build) and report per-file medians plus the speedup. |
| `./tools/bench-opts.ts --runs=10` | Use more repetitions per file (default 5). |
| `cd core-stdlib/ui/native && cargo run --release --example bench_panel -- <file.ptl> [frames] [WxH]` | Per-frame cost of a **panel** script under the headless harness, which is the shape of work a Garden pane does. Add `--report observe` to mirror a real panel (Garden leaves observation on) and `--profile` for the counters below. Frames run under the frame gate, so add `--wiggle` (pointer moves every frame) for an interactive frame or `--no-gate` for the script alone. Calls are memoized unless `--no-memo`; the memo's counters are printed either way. |
| `./tools/bench-gc-pause.ts` | The garbage-collection pause a big rooted table adds, frozen (`freeze`) and not: runs `test/benchmarks/micro/gc_rooted_table.ptl` on the release build for 10,000 and 100,000 records and reports collections, total GC time and pause per collection for the allocation phase. `--n=…` picks the sizes, `--runs=…` the repetitions, `--petal=<binary>` measures another build. |
| `petal bench --iters 30 test/benchmarks/micro/enum_reads.ptl --fn empty_loop --fn record_read --fn local_read --fn path_read --fn payload_read --fn all_read --fn all_walk` | What a read of enum data costs (`k.code`, `K.v.code`, a payload field, `K.all`) against a record field read and an empty loop. Each function is 200,000 reads; subtract `empty_loop`'s minimum and divide. Figures in [performance.md](performance.md#enum-data-reads). |
| `petal bench --iters 30 test/benchmarks/micro/intrinsics.ptl --fn empty_loop --fn float_call --fn int_call --fn min_call --fn max_call --fn clamp_call --fn abs_call --fn floor_call --fn len_call --fn type_call --fn sqrt_call` | What a call of a trivial builtin costs now that the VM runs it inline, with `sqrt` (still a native call) as the control. Each function is 200,000 calls; subtract `empty_loop`'s minimum and divide. `petal run --policy fast-intrinsics <file>` runs a script with the inline forms off. Figures in [performance.md](performance.md#inline-builtins). |
| `cd core && cargo run --release --example rerun_timing -- <file.ptl>...` | What one run of a script costs on a stack that is kept between runs (20,000 runs; minimum and median). `petal bench` starts every run from scratch, so work a run does or skips because of what the run before left behind is only visible here. Written for `test/benchmarks/micro/enum_decl_data.ptl` against `enum_decl_plain.ptl`: the per-run cost of declaring 50 variants' constant data. |
| `cd core && cargo run --release --example static_frame -- <file.ptl> [frames]` | What the static part of a frame costs with the static-value cache off and on, for a script whose host is not here: the static-only build run on one stack, instructions and allocations (by kind) of the first frame and of a later one. See "Static values" in [performance.md](performance.md). |
| `cd core && cargo run --release --example static_survey -- <file.ptl>...` | What each script builds inside function bodies that could only ever come out the same, counted from its text (nothing is run, so a host's script works): the invariant expressions, and the slots, stretches and instructions the static-value cache makes of them. A native the script's host would register counts as dynamic, so the numbers are floors. How often each one runs is the other half: `cd test/ui-corpus && cargo test --release --test static_in_functions -- --ignored --nocapture` prints that for the panel corpus, and what keeping them saves. See "Inside function bodies" in [performance.md](performance.md#static-values). |
| `cd core && cargo run --release --example reload_timing -- <entry.ptl> [<file-to-edit.ptl>]` | What a hot reload costs, by the path it takes. See [Lowering cost](performance.md#lowering-cost). |
| `cd core && cargo run --release --example layout_corpus -- check <baseline> <dir>...` | Corpus invariance for the layout parser: every `.ptl` under the directories must parse to the AST recorded in a baseline written by an older build (`write`), or fail with an indentation error. `time <dir>...` reports lex and parse time over the same files. See the file's header and docs/standard-docs/syntax/indentation.md |
| `cd core && cargo run --example old_syntax_scan -- scan <dir>...` | What is left of the old syntax under the directories, counted from tokens and trivia (never from text, so strings, `"""` GLSL and comment text do not count): `#f80` colors, `//` comments, `elsif`, and `end`s alone on a line, plus the files that do not lex or parse. Exits 1 if any old form or unreadable file is found. `same <a.ptl> <b.ptl>` says whether two files parse to the same AST, the first read by its `end`s if need be: how a file from before `petal migrate` is held to its migrated self. |
| `cd core && cargo run --release --example reload_follow -- <file.ptl> [cycles]` | What a reload costs when it follows the diff and when it rebuilds every static value, for a script whose host is not here. See "Static values" in [performance.md](performance.md#static-values). |
| `cd core && cargo run --release --example gc_pause -- [records …]` | One collection with a table of that many records as the only root and nothing to free, rooted and then frozen: the cost the table itself adds to every collection. |

The `cargo run --example` harnesses above live in `test/benchmarks/harness/`
and are declared as `[[example]]`s in `core/Cargo.toml`.

See [performance.md](performance.md) for how to read these numbers.

## Profiling

| Command | Description |
|---------|-------------|
| `petal run --report profile <file>` | Count what the run executed (instructions per opcode, builtin calls by name, user calls, collections) and print the histogram to stderr. Works in any build, including a shipped release binary. |
| `petal run --report dups <file>` | Value-duplication and heap-allocation counters. A runtime switch, so it works in any build; the `dup-stats` cargo feature only makes it the default (as it is in debug builds). |
| `PETAL_OPT_STATS=1 petal run <file>` | Report what the bytecode optimizer did: instructions before/after, moves removed, reads rewritten, jumps threaded. |
| `PETAL_POLICY=<name> petal run <file>` | Run under a named [run policy](../internals/run-policies.md) (`fast`, `baseline`, `explain`, `replay`, with modifiers like `fast-memo`), for every command and embedder. Same as `--policy <name>`; `PETAL_OPT=off` and `--no-opt` mean `baseline`. |
| `cd cli && cargo build --profile profiling` | Release codegen with symbols kept, at `cli/target/profiling/petal`, for a sampling profiler (`sample <pid>`, `perf`, `samply`). |

## Other tooling

| Command | Description |
|---------|-------------|
| `npm run scan-secrets` | Scan the full git history for leaked credentials with gitleaks (mirrors the CI "Secret scan" job). Run before a push or public release. |
| `./tools/oracle-external.ts [--manifest <file.json>]` | Run the frame-gate/memo differential oracle over UI code that lives outside this repo, described by a local, never checked-in JSON manifest (`--manifest` or `PETAL_ORACLE_EXTERNAL`; format in the script's header). Without one it says so and exits 0. Garden's half runs in CI as part of the cargo corpus. |
| `./tools/native-effect-audit.ts` | Static approximation of `--effect-audit` over the source of every registration site, including natives no corpus app calls: which bodies report what they do through `PetalCxt`, and which reach outside their arguments (the filesystem, a thread-local, the clock) without reporting anything — the natives whose rows want a second look. Exits non-zero if any does. `--all` lists every native, `--json` for machine-readable output. See [Declaring native effects honestly](../usage/ffi.md#declaring-native-effects-honestly). |
| `tools/run-example.ts <slug>` | Launch an example panel app (`examples/<category>/<slug>/`) in Garden; extra arguments go to Garden, `--list` shows the examples. Refuses a Garden binary that is behind the checkout. See [examples/AUTHORING.md](../../examples/AUTHORING.md). |
| `tools/panel-test.sh` | Shell helpers for the headless panel test loop: `panel_start <slug>`, `click`/`move`/`drag`/`scroll` (pane-local coordinates), `key`, `tick`, `obs`, `shot`, `panel_reset`, `panel_stop`. `source` it, or run `tools/panel-test.sh <command> …` one command at a time. Needs `curl` and `jq`. See [examples/AUTHORING.md](../../examples/AUTHORING.md#running-it). |
| `npm run stdlib:json` | Write `docs/stdlib.json`, the manifest of every builtin (`tools/extract-stdlib.ts`): the registrations, aliases and implementation lines read from Rust, joined with each builtin's declared call forms and `@doc` from `petal package doc --json`. CI fails when the committed file is stale. |
| `npm run reference [-- <id>…]` | Regenerate the Markdown API references from the sources' `@doc` / `@module_doc` through `petal package doc --json` (`tools/gen-reference.ts`): `builtins` → `docs/standard-docs/builtins/` (`core`, `std` and the domain packages: `index.md` and a page per module; the directory is the generator's, so `--check` also fails on a page it no longer writes), `ui` → `core-stdlib/ui/docs/reference.md`, `bloom` → `core-stdlib/bloom/docs/components.md`. All three are generated: each starts with a do-not-edit line, so to change one edit the `@doc` / `@module_doc` and rerun this. A target's file without that line (a reference still written by hand) is left alone. `-- --coverage [<id>] [--verbose]` lists what a hand-written reference has that no `@doc` carries (paragraphs, code blocks, and names whose item has no doc); once its prose has a home, `-- --replace <id>` replaces it. `-- --out-dir <dir>` writes every target under `<dir>` for a look. `npm run reference:check` exits 1 when a generated reference is stale; CI runs it. |
| `npm run lint:links` | Check every relative link in the tracked Markdown files (`tools/check-doc-links.ts`): the target file exists, and a `#anchor` into a Markdown file matches one of its headings under GitHub's slug rules. Links in fenced code, inline code and HTML comments, and `http(s)`/`mailto` links, are skipped. Prints `file:line: message` per broken link and exits 1 if there are any; CI runs it. |
| `npm run tsc` | Type-check the vitest suite and the `tools/` scripts (`tsc --noEmit`). `cd tools && npm run tsc` also covers the TypeScript MCP servers (run `npm install` there once; they need it to run too). |

## MCP introspection

`petal mcp`, the CLI's built-in MCP server, exposes tools that run snippets
and inspect their tokens, AST, IR, and bytecode; `tools/petal-mcp.ts` serves
the Garden-dependent `DragExplain`. `.mcp.json` starts both. See
[mcp-server.md](mcp-server.md).
