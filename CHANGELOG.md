# Changelog

Notable changes to the Petal language, the `petal` CLI, the standard libraries
and the host integrations. Garden has its own releases (`garden-v*` tags) and
is not tracked here.

Changes not yet released sit under "Unreleased". When a release is cut,
rename that heading to the version and date, and start a new "Unreleased"
above it. See [docs/dev/release-checklist.md](docs/dev/release-checklist.md).

## Unreleased

### Added

- **`petal-web-canvas/build-wasm.sh --light`.** A runtime for pages that only
  play sketches, without edit mode and `migrate_old_code`: 3.0 MB (1.1 MB
  gzip) against 4.8 MB (1.7 MB) for the whole build, itself down from 5.8 MB.
  wasm builds no longer embed the `@doc` text of the bundled packages, so
  `fn_info(f).doc` is `nil` there for a bundled function. See
  [docs/usage/embedding-web.md](docs/usage/embedding-web.md#building).
- **`petal lint`: `missing-import`.** Reports a name the file uses with no
  import that exactly one available package exports; `--fix` adds the import,
  and a file whose only errors were missing imports then passes. On by
  default. See [docs/CLI.md](docs/CLI.md#missing-imports).
- **Bit operations.** `bit_and`, `bit_or`, `bit_xor`, `bit_not`, `bit_shl`
  and `bit_shr` on ints, as builtins (there are still no `& | ^ << >>`
  operators). A shift drops the bits it pushes out; a float argument is an
  error. The `glsl` library translates them to GLSL's int operators, so an
  integer hash can be written once and match bit for bit on the CPU and the
  GPU.
- **Component-wise vector math.** `abs`, `sign`, `floor`, `ceil`, `round`,
  `fract`, `sqrt`, `exp`, `log`, `sin` to `atan`, `pow`, `min`, `max`,
  `clamp` and `smoothstep` take a `vec2` or `vec3` and work per component,
  with a number argument standing for every component, as in GLSL. `s / v`
  divides a number by a vector, and `vec2(s)`, `vec3(s)`, `vec3(v, z)` and
  `vec3(x, v)` construct. The checker knows these forms, so a shader
  function for the `glsl` library now also runs, and type-checks, on the
  CPU. One message changes: an argument these builtins refuse is now
  "expected a number or a vector".

- **Handle classes through the C bridge.** `pb_vm_register_handle_class`
  (a liveness callback, an optional description, userdata) and
  `pb_builder_handle` let a C or C++ host give scripts handles to the objects
  it owns, so `is_valid` can tell a destroyed object from a live one; with
  `petal::Vm::handle_class`, `BuilderRef::handle` and `petal::Value::slot`,
  `serial` and `handle_class`. Bridge classes have no methods.
- **The frame gate through the C bridge.** `pb_vm_run_needed` says whether a
  run is needed and why (`pb_run_reason`, with the binding's name when a
  binding changed), so a C or C++ host can skip frames and sleep: a server on
  a fixed tick, an idle tool. With it `pb_vm_invalidate_run`,
  `pb_vm_next_deadline`, `pb_vm_last_run_read` and `pb_vm_unsettled_report`,
  and `petal::Vm` wrappers. Nothing changes for a host that does not ask. A
  bridge test runs a 20 Hz tick loop gated and every tick and finds the same
  output and state on every tick. See
  [docs/usage/embedding-c.md](docs/usage/embedding-c.md#sleeping-the-frame-gate)
  and [docs/proposals/c-bridge-frame-gate.md](docs/proposals/c-bridge-frame-gate.md).

- **`petal mcp`, a built-in MCP server.** The CLI now speaks the Model
  Context Protocol over stdio and offers coding agents `TestSnippet`,
  `LintSnippet`, `ExplainTerm`, `ShowStage`, `TraceEmits` and
  `ProposeEdit`: `{"command": "petal", "args": ["mcp"]}` in an agent's MCP
  config, no Node needed. Each call runs as a child process of the binary,
  killed after 10 s or 1 MiB of output, so a snippet that loops or crashes
  fails only its own call. The tools are the ones `tools/petal-mcp.ts`
  served, with the same names, schemas and results; that server now offers
  only Garden's `DragExplain`. See
  [docs/CLI.md](docs/CLI.md#mcp--serve-the-language-tools-to-coding-agents)
  and [docs/dev/mcp-server.md](docs/dev/mcp-server.md).
- **`petal lint`: `dt-timer`.** A `state` that measures time by summing
  `dt()` (`age += dt()`, `left -= dt()`, `row.age += dt() * 2.0`) is
  reported: the sum changes `state` on every run, so the script never
  settles and a host that sleeps between events has to run it every frame.
  The message gives the timestamp form (`state at = time()`, then
  `time() - at`). Motion (`x += vel * dt()`) is left alone. Report only; a
  program that draws every frame anyway can say
  `# petal-lint-ignore-file dt-timer`.
- **petal-desktop-sdl: `events::wake()`.** Ends an `events::wait` from any
  thread, for work that finishes off the main thread.

- **Clock values: `time()` no longer makes a script run every frame.**
  `time()` returns a float that knows it is moving. Arithmetic with ordinary
  numbers keeps it one (`time() - shown`, `(time() - t0) / d`); a comparison
  or a rounding of it (`<`, `floor`, `int`, `round`, and through `%`,
  `fract`, `abs`, `min`, `max`, `clamp`) is answered now and tells the frame
  gate when the answer will change (`RunReason::Deadline`,
  `Env::next_deadline`); anything else (drawing it, storing it, `sin`) reads
  the clock as before. So `if time() - shown < 2.0` costs one run when the
  two seconds are up, a blinking caret two runs a blink, and a moving shape
  still sixty a second. Values are bit-identical; only when the script runs
  changes. petal-ui's `before`, `after` (new), `phase` and `progress` are
  one-line Petal functions over it, and `elapsed()` returns a clock value.
  A `RunPolicy` switch (`clock`, off in `baseline`). Design:
  [docs/dev/clock-values.md](docs/dev/clock-values.md).

- **Hosts that sleep.** `petal_ui::wake::next_wake(env, stack)` says when the
  next frame has to run: the next frame, at a clock deadline, or not until
  an event. `petal-desktop-sdl` now waits in SDL for that long instead of
  polling every vsync (windowed, timeline off; `PETAL_EVERY_FRAME=1` for the
  old loop). After a sleep `dt()` is one frame's worth and `time()` moves by
  what passed. `Env::last_run_read(stack, sym)` is the query behind it.

- **`--gate-stats` names what keeps a script awake.** When a run ends with
  `state` unsettled, `Env::unsettled_report` gives the `state` write that
  changed (with its line) or the `state var` that did.

- **`petal-batch`: placeholder passes for a batch host.** The new
  `core-sdk/petal-batch` crate lets a native that has no data yet answer a
  harmless stand-in (`push_placeholder(cx, name, value)`, or
  `note_placeholder(name)` and push it yourself), which marks the run
  speculative. `settle(env, stack, max_runs, resolve)` /
  `settle_with(.., &mut impl BatchHost)` re-run the script, fetching every
  name a run asked for in one batch, drop a speculative run's outputs and
  `state` and tolerate its error, and settle on the first run that used only
  real data. `push_loading` answers count as asked too, and failed loads stay
  `push_failed` answers, so `is_error` reads them
  ([README](core-sdk/petal-batch/README.md)).

- **`PetalCxt::origin()` is public again.** A host native reads the call
  site (`Option<TermId>`) of the call invoking it, to attribute what the
  call asked for to the line that asked (a scraper's per-line fetch stats,
  say). It went `pub(crate)` with the pending-values removal below; it is an
  embedder accessor only, and `call_location()` is still the same site as a
  file, line and column.

- **`petal lint` rule `prefer-color-arg`.** A `ui` draw call whose colour is
  unpacked by hand, `clear(BG.r, BG.g, BG.b)` or `draw_line(x1, y1, x2, y2,
  c.r, c.g, c.b, 200)`, becomes `clear(BG)` / `draw_line(x1, y1, x2, y2, c,
  200)` under `--fix`. It covers the 18 draw calls with a flat `r, g, b`
  form; a test draws both spellings of each and compares the commands
  ([CLI.md](docs/CLI.md#rules)).

- **`clear(c)` takes a colour.** Like `draw_rect`, `clear` now takes one
  colour value (a hex literal such as `:101418`, a `{r, g, b}` record or a
  packed int) as well as `clear(r, g, b)`, so a theme colour no longer has
  to be unpacked as `clear(BG.r, BG.g, BG.b)`. Hosts see the same command.

- **`petal::embed_package!` compiles a package directory into a host.**
  `static KIT: EmbeddedPackage = petal::embed_package!("../packages/kit");`
  embeds the `petal.toml` and every module under it (the files Petal's own
  bundled packages embed), and `env.register_embedded_package(&KIT)`
  registers it; `env.provide_embedded_package` also announces it as an
  interface the host provides. A host no longer lists each module with its
  own `include_str!`
  ([Host interface packages](docs/standard-docs/modules/embedding.md#host-interface-packages)).

- **programs-as-documents refuses an output call that can run twice.**
  `Runner::run` and `Runner::evaluate` check a document before running it
  (`check_output_calls`): two calls to its output call on one path, or one
  inside a loop, is an error naming the lines ("canvas(doc, layers) is
  called twice, on line 4 and again on line 9: a document makes its output
  call once"), where the last call used to win silently. Calls in different
  branches of an `if` or `match` are one call; calls inside a declared
  function or lambda are not counted.

- **programs-as-documents reads a document's output call.**
  `OutputSource::Call(OutputCall { native, call, arity })` reads the
  arguments of the last call to the native a document ends in
  (`canvas(doc, layers)` → `native fn canvas_output(doc, layers)`), which the
  `Runner` now registers itself, and errors with "the script never called
  canvas(doc, layers)" when it is missing; `AnyCall` takes the first of
  several the script made and `DocumentRun::output_call` says which.
  `Runner::evaluate` runs without tracing and returns `Evaluated { outputs,
  output_call, log }` as plain JSON, and `props::Props` reads an element's
  attributes from it with defaults
  ([README](core-sdk/programs-as-documents/README.md#api)).

- **`StaticValue::to_plain_json` and `from_plain_json`.** A literal read from
  the source as the plain JSON `value_to_json` gives the value it evaluates
  to (records as objects, elements as `{type: "element", …}`, colours as
  `{r, g, b}`), and back. Beside the lossless wire JSON of
  `static_json::to_json`.

- **petal-sdl paints only what a frame changed.** The default host compares
  each frame's draw commands with the last frame's and repaints, and uploads
  to the window, only the rectangles that changed; an idle or hovered UI
  costs a fraction of a millisecond to paint instead of a full software
  repaint. The pixels are the same as painting the whole frame: a frame is
  painted whole when it does not start with a `Clear` (sketches that leave
  trails), and when it changed and uses offscreen canvases or host commands.
  `PETAL_SDL_DAMAGE=off` paints every frame whole; `PETAL_SDL_DAMAGE=check`
  paints both ways and prints any frame that differs. Hosts get the pieces:
  `petal_ui::damage::DamageTracker` (renderer-independent),
  `petal_sdl::renderer::render_frame_within` and
  `petal_sdl::screen_texture::ScreenTexture`
  ([reactive rendering plan](docs/dev/reactive-rendering-plan.md#p0--what-is-left)).

### Changed

- **Breaking: CLI commands renamed and merged.** Every old name answers with
  its replacement and exits 1.

  | Before | Now |
  |---|---|
  | `petal show-tokens`, `show-ast`, `show-ir`, `show-bytecode`, `show-static` | `petal show tokens`, `show ast`, … |
  | `petal show-graph` | `petal graph --dot`, which also takes `--term` |
  | `petal migrate-old-code` | `petal migrate` |
  | `petal fix-imports` | `petal migrate --only old-imports` to rewrite import lines, `petal lint --fix` to add missing ones |
  | `petal apply-change` | `petal refactor` |

  `fix-imports --check` listed files; `migrate --check` prints a diff (the
  exit code is 1 either way when something would change). `migrate` no longer
  adds missing imports.
- **Breaking: `petal run --report <name>,…`** replaces seven flags:
  `--observe` (`observe`), `--trace-emits` (`emits`), `--profile` (`profile`),
  `--profile-slow <us>` (`profile:<us>`), `--dup-stats` (`dups`),
  `--effect-audit` (`effects`) and `--static-audit` (`static`).
  `petal-ui-run` keeps its own flags.
- **Breaking: `run --json` with `observe` or `emits`, and `explain --json`,
  print one JSON object.** What the program prints is in its `output` field,
  where it used to come first and make stdout unparseable. `observe`'s names
  moved under `observations`. See
  [docs/CLI.md](docs/CLI.md#reports).
- **The transcendental builtins give the same bits on every platform.**
  `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `hypot`, `exp`,
  `log`, `pow` and `rotate` now use the `libm` crate (a pure-Rust port of
  musl's) instead of the platform's math library, whose results differ in
  the last bit between macOS, Linux and WASM. Replays, forks and state
  hashes now agree between a native host and a WASM one. A program may see
  a different last digit from one of these on the platform it ran on
  before. Reported by Legends
  ([docs/feedback/deterministic-math-builtins.md](docs/feedback/deterministic-math-builtins.md)).

- Direct manipulation drops "v2" from its names:
  `examples/direct-manipulation-v2/` is `examples/direct-manipulation/`, and
  the docs are `docs/dev/direct-manipulation-plan.md`,
  `docs/dev/direct-manipulation-study.{md,json}` and
  `docs/proposals/dm-hints.md`.

- **bloom stops keeping apps awake.** `age()` is the time since the callsite
  appeared, as a clock value (it was a sum of `dt()`), so a focused field's
  caret wakes the app twice a blink; tooltips and toasts keep timestamps;
  `ease_to`, `spring`, `enter` and `impulse` read no `dt()` once landed; an
  overlay's `capture` claim and `menu_open` no longer store `frame_count()`
  (an open dialog used to run every frame); `spinner_glyph` steps on
  `phase(0.1)`. A toast record's `age` field is now `born`.

- **`state` in a `map`, `forEach` or `sort_by` callback is kept per
  element.** It used to be an error. Each call of the callback now gets its
  own slots, as an iteration of `for x in xs do f(x)` does, so widgets and
  `stable_id()` work in rows built with `map`, and so do the std helpers
  built on it (`min_by`, `max_by`, `top_k`, `group_by`, `unique_by`,
  `flat_map`). The new `key:` argument of `map` and `forEach` makes the slots
  follow the item when the list reorders: a field name (`key: "id"`) or a
  function of the element (`key: fn(t) t.id`); duplicate keys are an error.
  `state` in a callback of `filter`, `count`, `reduce`, `any`, `all`, `find`
  or a `sort` comparator is still an error, and so is a stateful `map`
  inside one of those. Native call keys inside these callbacks are now per
  element too
  ([Callbacks of `map` and friends](docs/standard-docs/language-guide/inline-state.md#callbacks-of-map-and-friends),
  [design](docs/dev/state-call-paths.md#33-vm)).

- **A value may start on the line after `=`.** When `=` (or `op=`) ends a
  line, the value may start on the next line of code, indented further than
  the statement: `let header =⏎  <text>Settings</text>`. This holds for
  `let`, `var`, `state`, `memo`, `set`, plain and compound assignment. The
  value is one expression, not a block. A next line that is not indented
  further is a new statement, so a half-typed `let a =` above existing code
  is still an error, now ``the value after `=` is missing: …`` instead of
  `Unexpected token: a line break`. No existing program parses differently
  ([Line continuation](docs/standard-docs/syntax/line-continuation.md#after-),
  [proposal](docs/proposals/equals-line-continuation.md)).

- **`core-libs/` is renamed `core-sdk/`.** It holds the Rust crates that
  hosts and tools link alongside `petal`: `gpp`, `petal-query`,
  `petal-ui-headless`, `programs-as-documents` and `petal-pkgman`. Scripts
  can't import any of them. A Cargo path dependency on
  `core-libs/<crate>` becomes `core-sdk/<crate>`. The new
  `core-sdk/README.md` explains how this directory differs from
  `core-stdlib/`.
- **Declarations, writes, rebinds and loop headers have source spans.** In
  the IR, `StateInit` (`state`, `state var`, `memo`), `CellNew` (`var`),
  `StateWrite`, `CellWrite` and the `Copy` an assignment rebinds now cover
  the whole statement; `ForLoop`, `NumericForLoop`, `WhileLoop` and the loop
  variable cover the header through `do`; a function's `MakeClosure` covers
  its declaration even when the name joins an imported overload set. Tools
  that place terms by span (`explain`, provenance, Garden's panels) see
  these terms, and a runtime error's "Caused by:" list can name more of
  them.
- **`petal show-ir --json --user-only` holds only the entry file's terms,
  with readable floats.** An imported module's top-level terms (with
  `import ui`: `ui/...` cells, `_focus_now`, hoisted-function `Constant(nil)`
  seeds) no longer leak into the view, now that they carry their module's
  file. A float constant in this view reads `{"Float": 1.7}` (`"NaN"`,
  `"inf"`, `"-inf"` for the values JSON cannot hold) instead of its bit
  pattern; the interchange `Program` JSON is unchanged. A script that
  decoded the bits from the user-only view reads the number directly.
- **`petal lint --json` and `check --json` diagnostics carry `end_line` and
  `end_column`** (additive).
- **`import ./../lib/x` suggests `../lib/x`, and `petal fix-imports`
  rewrites it.** A `.` or `..` past the start of a relative import path is
  still rejected, but the error now ends "did you mean `../lib/x`?" (the path
  collapsed: `./a/../b` → `./b`), quoted paths included. `petal fix-imports`
  collapses such paths before it parses the file; `migrate-old-code`, which
  needs the file to parse, does not.
- **A `{` that opens an unintended interpolation hole is reported at the
  brace.** `"\\d{1,2}"` reported "Expected string part in interpolation, got
  Comma" at the comma; it is now reported at the `{`, names the failing token
  and its column, and — when the hole reads as a regex quantifier (`{1,2}`,
  `{2,}`, `{,3}`) — says so and spells the pattern as a raw string,
  `"""\d{1,2}"""`. A character the lexer cannot read inside a hole
  (`"^\\{?"`: "Unexpected character '?'") is reported at the brace too. The
  literal-brace help now mentions that a raw string keeps braces and
  backslashes literal. New default lint rule **`quantifier-hole`** (report
  only): a hole holding only a number, `"\\d{4}"`, which parses and inserts
  the number 4. See [docs/standard-docs/language-guide.md](docs/standard-docs/language-guide/strings.md#multi-line-strings-raw-triple-quoted).
- **A keyword used as a name says it is reserved.** `let when = 3` reported
  only "Expected an identifier, got `when`"; it now adds that `when` is a
  reserved word (it starts a `match` arm) and suggests a rename (`at`,
  `when_`). Likewise `end` (closes a block, `end_time`) and every other
  keyword, wherever a name is declared (`let`/`var`/`state`, `fn` names and
  parameters, `for` variables). Keywords are still usable as record fields.
- **Breaking (printed output): a record key that is not an identifier
  prints quoted.** `print({[k]: 1})` with `k = "X-Req"` now shows
  `{ "X-Req": 1 }` instead of `{ X-Req: 1 }`; a key that is a keyword, has
  a space or punctuation, starts with a digit or is empty is quoted and
  escaped like a string literal. Identifier keys stay bare, so most output
  is unchanged. A test or host that matches printed records with such keys
  updates its expected text. (Record literals still take only identifier
  or `[computed]` keys.)
- **Breaking for hosts: an `Env` no longer echoes `print` to stdout by
  default.** Prints are still collected for `take_output`; only the write to
  the process's stdout is off, so an embedder's stdout carries only what it
  writes itself. Migration: a host that wants a script's prints on its
  stdout as they happen calls `env.set_echo(true)` after `Env::new()`, and
  a `set_echo(false)` right after `Env::new()` can go. `petal run` (and
  `pending-report`, `propose-edit`, `explain`) turn echo on, so CLI output is
  unchanged. `petal-sdl`'s agent and headless modes no longer write prints
  into the protocol on stdout (they still reach a response's `output` or
  stderr), and its window mode writes them once, to stderr, instead of to
  both; screenshot and record still echo.
- **Breaking for hosts: `value_to_json` refuses a value that is not fully
  loaded.** `petal::value::value_to_json` now returns
  `Result<serde_json::Value, PendingJsonError>`: a `Value::Pending`, on its own
  or anywhere inside a list, record, map, enum or element, is an `Err` naming
  it and its path (`.rows[1].date`), where it used to become the string
  `"<pending N>"` — which a host saving state or writing JSON would store as
  if it were data. Debug dumps choose a rendering explicitly:
  `value_to_json_lossy` (the old behaviour) or `value_to_json_ctx` (a
  structured pending object). Migrate: data you save or send → handle the
  `Err`; a debug or display dump → `value_to_json_lossy`.
  `petal::value::find_pending` is the walk on its own. `json_stringify` of a
  record with a pending field is now that pending value, like
  `json_stringify` of a pending value, and `petal_ui::drag::take_drops` leaves
  out a drop whose payload is still loading.
- **Breaking for hosts: a setting's label is its `@doc`, not the comment
  above it.** `static_value::StaticBinding` loses `comment`, and
  `pb_source_bindings_json` no longer writes `"comment"`; read `doc` (its
  `body`, or `summary` for a short label) instead. To keep a file's labels,
  run `petal migrate-old-code --only comment-to-doc --settings` on it, which
  turns each setting's comment into its `@doc`. See
  [docs/usage/config-files.md](docs/usage/config-files.md).
- **`@doc()` with nothing in it is an error**, as is `@module_doc()` and
  either one written with no parentheses: "`@doc` with nothing in it
  documents nothing: give it the text, `@doc("What it is.")`, or remove it".
- **The API references are generated from the `@doc`s.** `docs/standard-docs/builtins.md`,
  `core-stdlib/ui/docs/reference.md` and `core-stdlib/bloom/docs/components.md`
  are now written by `npm run reference` (`tools/gen-reference.ts`) from
  `petal doc --json`, with sections in a reading order and `ui`'s grouped by
  topic (`@module_doc(extra: {groups: …})`). Edit the `@doc` or `@module_doc`
  in the source, not the page, then regenerate; CI fails when a page is stale
  (`npm run reference:check`). Many anchors changed (a section is now named
  after its module, an item after itself: `Builtins.md#coredm`, `#sort_by`);
  the links in this repo are updated.
- **`petal-ui` moved into `core-stdlib/ui`**, the first native package
  there: the `ui` package's modules are in `core-stdlib/ui/src` (was
  `core-libs/petal-ui/prelude`), its manifest is `core-stdlib/ui/petal.toml`,
  and the Rust crate `petal-ui` is `core-stdlib/ui/native`. A Cargo `path`
  dependency on `core-libs/petal-ui` becomes `core-stdlib/ui/native`. The
  crate name, its API and `import ui` are unchanged. See
  [docs/proposals/native-packages.md](docs/proposals/native-packages.md).
- **`core-runtime/` is now `core-stdlib/`.** The pure-Petal libraries
  (`bloom`, `text_layout`, `glsl`) moved directory; their package names and
  `import`s are unchanged. A host that registers one of them from a checkout
  path (`env.add_package(".../core-runtime/bloom")`, the C bridge's
  `PETAL_LIBS_DIR`) or a project with a `path` dependency into it updates the
  path.

- **Indentation delimits blocks, and `end` is optional.** A block starts
  after its opener (`then`, `else`, `do`, the `->` of a `match` arm, the
  header of a `fn`, `class`, `enum` or `match`) and ends where the
  indentation ends. A line break after the opener starts an indented block,
  whose statements share one column; code on the opener's line is a one-line
  body that runs to the end of the line (`fn double(x) x * 2`,
  `let s = if c then "a" else "b"`). `end` still closes the innermost open
  block. On a line of its own it must sit at the column of the line that
  opened the block; on the last statement's line it closes a one-liner as
  before. See [docs/syntax/indentation.md](docs/standard-docs/syntax/indentation.md).

  Code whose indentation agrees with its `end`s parses exactly as it did
  (checked over every `.ptl` of the five projects against the parser from
  before the change). Code whose indentation disagrees with them is now a
  parse error, never a different program: "expected an indented block after
  `then`", "unexpected indent", "this line is indented less than its block,
  but more than the enclosing one", "`end` at column 4 does not line up with
  the `for` block opened at line 14 (column 3)". **Run `petal fmt`** on such a
  file: it reads the file by its `end`s and indents it by them. Other
  changes that follow from the rule:
  - A tab in the indentation of a statement is an error (a tab in front of a
    line that only continues a bracket or an expression is not).
  - `if c then a; b` with no `end` is an error (the `;` could end the body or
    continue it); `if c then a; b end` is unchanged.
  - A line that starts with `-`, indented under the line it was meant to
    continue, was a separate statement with a warning and is now an
    "unexpected indent" error with the same advice.
  - A snippet indented as a whole keeps working: the first statement sets
    the left margin. A snippet whose first line is flush and whose other
    lines are indented (a host-language string that starts at the quote) does
    not.
  - "… is unclosed; expected `end`" is gone: a block with no `end` is closed
    by its indentation.

  **Run `petal migrate-old-code`** to drop the `end` lines: its new
  `end-lines` migration formats a file (indenting it by its `end`s where the
  two disagree), then deletes each `end` that is alone on its line, and turns
  `end)` into `)`. It keeps an `end` on the line of its block, `end,`,
  `end |> f`, and any `end` the program needs, and writes only a file that
  parses to the same AST. `--except end-lines` keeps the `end`s.
- **`petal migrate-old-code` migrates a whole project in one run.** A tree
  that has run none of the recent migrations (`#f80` colors, `//` comments,
  `elsif`, `else if … end end`, `end` lines) is migrated by one
  `petal migrate-old-code .`. New: `--except <migration>` (every migration
  but these); a summary at the end with, per migration, how many sites in
  how many files; a list of the files a gate kept a migration from, which
  now fails the run (exit 1); and `--markdown`, which runs the migrations
  over the ```` ```petal ```` fences of `.md` files (`print(x) // expected`
  becomes `print(x) # expected`; a fence tagged `no-migrate` is left alone).
  The directory walk also skips `temp`, `out` and `dist`. Library API:
  `migrate::migrate_source_checked` returns `MigrateError::Unreadable` or
  `MigrateError::Gate`, `MigrateOptions` gained `except` and `fragment`,
  `MigrateOutcome` gained `ends_removed`, `ends_kept`, `skipped` and
  `fragment`, and `migrate::markdown::migrate_markdown` is the Markdown
  mode.
- **`petal migrate-old-code` fixes found migrating the other projects.**
  - `old-imports` reads `[host]` in the project's `petal.toml`, as `petal
    lint` and `petal lsp` do: a name the host's implicit imports or prelude
    files provide gets no import. And a file that also calls names no
    package in reach exports (a script for a host the run cannot see) gets
    no import at all, with a note that says to pass the host's packages
    with `-I`; it used to get the import of any package that happened to
    export one of its other names.
  - `# petal-lint-ignore-file old-imports` keeps a file's imports as
    written.
  - A `.ptl` file that lexes but does not parse still gets
    `colour-literals`, `hash-comments` and `elsif-to-else-if`, as a Markdown
    fence does. It is still reported and the run still exits 1.
  - `state-key-deprecated` rewrote `state([g.a]) x = g.b` to `memo`: its
    purity check compared names, not what the key holds. It now compares
    access paths, and a key computed from a name (`state(x % 2) v = x`) no
    longer counts as holding it. Such sites are listed for a hand edit.
  - A `//` after an element on its line in element children
    (`<image /> // small`) is text, not a comment; `hash-comments` lists it
    once, in the run that respells the file's comments.
  - Text on stdin keeps the blank lines it starts with.
  - `petal fmt` no longer puts a space into `{/* comment */}` (it wrote
    `{ /* comment */}`).
- **`petal fmt` keeps a line continued by a trailing operator where it
  hangs.** The second line of `let busy = a || b ||` / `    c || d`, and of
  an `import m: a, b,` list, used to move to the block's own column; it now
  keeps its offset from the statement, as a line that starts with an
  operator already did.

  The tools read and write both spellings, and any mix of them:
  - `petal fmt` takes the blocks from the parse, so a block with no `end`
    keeps its extent while every level moves to two columns. It converts
    tabs in indentation to spaces, and adds and removes no `end`. Every
    result must now parse to the same AST as the input, not only lex to the
    same tokens.
  - `petal lint --fix`: `prefer-match` turns a chain with no `end` into a
    `match` with none, and `prefer-repeat` takes a loop with no `end`.
  - `petal lsp` answers `textDocument/foldingRange` from the parse (the same
    folds with and without `end`s), and completion keeps a declaration whose
    body is still being typed.
  - Hot reload: deleting the `end`s that indentation makes redundant is a
    layout-only edit (`SourceChange::None`): nothing is recompiled and
    `state` is untouched. Adding an `end` is the same program but is
    recompiled.
  - Goal edits (`modify_source_with_goals`) and `petal fix-imports` start a
    new top-level statement at the file's left margin.

  Embedder API: `fmt::remove_block_ends` drops the `end`s indentation makes
  redundant (gated on AST equality; `petal fmt` does not run it),
  `fmt::Blocks` says which constructs of a parse no `end` closes, and
  `fmt::reindent::reindent_protected` takes it. `Parser::by_end()` and
  `cst::parse_source_by_end` read source the old way (every block to its
  `end`), for tools that repair old files; `Lexer::token_first_on_line` and
  `Lexer::token_tab_indented` are new, and `Parser::with_tab_indentation`
  takes the latter. docs/tasks/pythonic-syntax.md, P3.

  Hints and suggestions show the new spelling: the state-in-callback help,
  the unknown-class and test-header errors, the `prefer-match` and
  `prefer-repeat` fixes and `petal help` write multi-line blocks with no
  `end`. The language guide, the syntax pages and the writing guide are
  rewritten for it, and their examples carry no multi-line `end`. In short,
  for a project from before these four changes (`end` lines, `elsif`, `//`
  comments, `#f80` colors): **run `petal migrate-old-code <dir>`** once
  (`--check` to preview, `--markdown` for the fences of `.md` files).
- **`else if` continues an `if` chain; `elsif` is deprecated.** `else` and
  `if` on one line (only spaces or tabs between them) are now one keyword,
  which continues the chain exactly as `elsif` did: one `end` closes the whole
  `if … else if … else … end`. `else` at the end of a line with an `if` on
  the next line is unchanged: an `else` block holding a nested `if`, which
  takes its own `end`. `elsif` still works and compiles without a warning;
  `petal lint` reports it (`old-syntax`). **Run `petal migrate-old-code`**:
  `elsif-to-else-if` respells each `elsif` keyword (strings, comments and a
  field named `elsif` stay).

  This changes what `else if` on one line used to mean. Before, it was an
  `if` nested in the `else`, and each took an `end` (`else if c then a else b
  end end`). Read as a chain, the second `end` is one too many, so such code
  is now a parse error (never a different program); the error names the
  `end` and the migration. `migrate-old-code`'s `else-if-nesting` reads the
  old form and rewrites it: where the nested `if` is the `else`'s only
  statement its own `end` is removed, otherwise the `if` moves to the line
  after `else` and stays nested. The rewrite is checked against the compiled
  IR of the original. GLSL `else if` in a `"""` block is not touched.
  `petal fmt` writes the keyword with one space, and `prefer-match` reads
  `else if` chains. Lexer API: the new token is `Token::ElseIf` (its span
  covers both words); `Token::Elsif` remains for the old spelling.
  docs/tasks/pythonic-syntax.md, P2.

- **Comments start with `#`; `//` is deprecated, and `#f80` is now an error.**
  `#` starts a comment that runs to the end of the line, as in Python and
  shell (a `#!` first line is one too). `/* … */` is unchanged. `//` still
  works and compiles without a warning; `petal lint` reports it once per file
  (`old-syntax`). **Run `petal migrate-old-code`**: its new `hash-comments`
  migration rewrites `// note` to `# note` (adding the space when there was
  none, so `//fff` never becomes a `#fff`), carries `// petal-lint-ignore`,
  `// petal-fmt-ignore` and `// petal-fix-imports-ignore` over (both markers
  are read), and leaves a `//` inside a string or a `"""` GLSL block alone.
  In element children a line that starts with `#` is text (`# of items`), so
  there a comment is `{/* … */}`; a `//` line in children still works, is
  deprecated, and is rewritten to the hole form.

  The old color spelling is removed with this: a `#` followed directly by a
  color-shaped hex word (`#f80`, `#ff8800aa`) is an error that says to write
  `:f80` and names `petal migrate-old-code`, so that an unmigrated
  `a ?? #fff` can never turn into `a ??` and a comment. Write `# f80` (with
  the space) for a comment that starts with such a word. `migrate-old-code`
  still reads the old form, with a legacy lexer, and runs `colour-literals`
  before `hash-comments`, so a project that has run neither migrates in one
  pass. Tools that write Petal comments now write `#`; the LSP's hover notes
  are `# static …`. docs/tasks/pythonic-syntax.md, P1b.

- **Color literals are written `:f80`; `#f80` is deprecated.** `#` is becoming
  the line-comment marker (docs/tasks/pythonic-syntax.md), so the color sigil
  moves to `:`: `:f80`, `:f80a`, `:ff8800`, `:ff8800aa`, the same 3, 4, 6 or 8
  hex digits and the same `{r, g, b[, a]}` record. A `:` starts a color only
  when those digits follow it directly and the token before it is not a name
  or a value, so `{x:100}`, `f(a:fff)` and `let c:add` keep their separator
  while `{tint: :000}`, `f(:f80)` and `= :fff` are colors. `#f80` still
  compiles, with a warning tagged `[colour-literals]`. **Run
  `petal migrate-old-code`**: its new `colour-literals` migration respells
  each color token and leaves `"#f80"` strings, `"""` GLSL and comments alone.
  Everything that writes Petal source now writes `:hex`: `StaticValue::to_source`,
  literal edits (DM v2 color drags, `pb_source_set_value`), and
  `pb_source_set`, which respells a `#hex` value it is handed. The JSON form
  keeps its CSS-style string, `{"color": "#ff2e88"}` (new
  `StaticValue::css_hex`), and `color_to_hex` / `color_from_hex` are unchanged.
  `StaticValue::color_hex` reads `:f80`, `#f80` and `f80`.

- **`StaticValue::to_source` writes records unpadded: `{x: 1}`.** It used to
  write `{ x: 1 }`, unlike hand-written Petal and the docs, so a file edited
  by a GUI drifted in style. A literal edit that creates a record in a file
  with no one-line record to copy now uses the same unpadded form (a file
  whose one-line records are mostly padded still gets padding). Tests that
  compared rendered records changed with it. images-followup item 3.

- **Path-edit errors name the step that failed.** For example, "`POST.effects[7].amount`:
  step `[7]` names nothing — the list of 2 elements at `POST.effects` has no
  element 7" replaces "names no literal value", and a malformed path says
  where it went wrong.

- **`vary` lost its `sensitivity` option.** `ui/drag`'s `vary` always uses
  forward differences: the `sensitivity` key is accepted and ignored for one
  release, and the new lint rule `vary-sensitivity` deletes it
  (`PRELUDE_LEVEL` 14). `examples/console/differentiation.ptl` and
  `examples/ui/d2-dial` use the new forms. See
  docs/proposals/differentiation-rewrite.md (Phase 2).

- **bloom owns the widgets; `ui`'s drawn widgets are deprecated.** `ui` keeps
  the primitives and the interaction logic: the parts of the old
  `ui/widgets` that draw nothing (focus, list and scroll state,
  `text_field_update` / `text_area_update`, the popover runtime, drag and
  drop, the load state, colour text) are a new module `ui/interaction`,
  still re-exported by `ui`. Every drawn widget (`button`, `text_field`,
  `context_menu`, `tab_bar`, `modal`, `table`, …) has a bloom replacement
  and stays in `ui/widgets` for a deprecation period; each call from
  outside `ui` warns once per file `[ui-widget-moved]`, naming the bloom
  call. bloom gained `text_area`, `commit_field`, `number_field`,
  `color_field`, `swatches` (module `bloom/fields`), `badge`, `pill`,
  `card`, `empty_state`, `hint_bar`, `section_label`, `scrollbar`,
  `load_view`, `spinner_glyph` (`bloom/display`), `tabs`, `cycle`,
  `splitter`, `table` (`bloom/panes`) and `button`'s `fill` / `ink`
  options. `bloom.text_field` is rebuilt on `ui.text_field_update`
  (selection, clipboard, undo), and bloom's focus is now `ui`'s runtime
  focus, so the two share one keyboard owner. petal-web-canvas builds with
  the `bloom` feature. See core-stdlib/ui/docs/widgets.md for the replacement
  table.

- **`petal bundle` carries the bundled libraries a program imports.** A
  program that imports `bloom`, `text_layout` or `glsl` (directly or through
  other modules) gets that library in its bundle, with the libraries it
  depends on (`bloom` brings `text_layout`) and their `[requires]`, without
  a `[dependencies]` entry, so it loads in a host built without them (the
  wasm runtimes). `core`, `ui` and the builtin packages are still left out.
  `--no-libraries` leaves the libraries out for a host that has them.

- **Old syntax is rewritten only by `petal migrate-old-code`.** The other
  commands carry the current syntax only:
  - `petal lint --fix` no longer rewrites `export`, `const X = e`,
    `config let` or `state(key)`. The rules `prefer-pub`,
    `const-decl-deprecated`, `config-let-deprecated` and
    `state-key-deprecated` left lint (they are migrations now; naming one in
    `--rules-include`/`--rules-exclude` says so). A new report-only rule,
    `old-syntax`, reports the one old form the compiler accepts without a
    word, the `export` spelling of `pub`, as
    "`export` is deprecated; write `pub`; run `petal migrate-old-code`
    [export-to-pub]".
  - `petal fmt` no longer rewrites `export` to `pub`: it is whitespace only.
  - The deprecation warnings for `const X = e`, `config let` and
    `state(key)` end "; run `petal migrate-old-code`", and the errors for the
    removed import forms name it in place of `petal fix-imports`.
    `petal fix-imports` still works: it is the `old-imports` migration on
    its own.
  - `// petal-lint-ignore prefer-pub` is now `// petal-lint-ignore
    export-to-pub` (or `old-syntax` for the lint report alone).

- A class or enum belongs to the module that declares it
  ([proposal](docs/proposals/module-name-collisions.md), part C). Two
  modules may each declare `enum Phase` or `class Box`, private or `pub`, and
  a file may declare a type an import exports (its own wins the bare name;
  `m.Box` still reaches the module's). Before, either was a compile error.
  - The tag of an enum another module declares carries the module:
    `"./config::Kind.park"`, `"ui::Align.left"`; so does a class instance's
    class name. The entry file's tags are unchanged. `print`, `str`, `.name`
    and `type()` leave the module out, so two same-named types print alike.
  - A variant of a module's enum held in `state` by an older build goes stale
    once in a running stack (it equals no current variant). Loaded from a
    `--state-storage` file, or built by a host from a bare tag, it does not:
    a bare tag names the one module enum of that name when the entry file
    declares none.
  - Hosts reading tags of a module's enum get the full tag; compare through
    `petal::program::strip_module`, the new C `pb_enum_tag_display` or C++
    `Value::tag_display()`. See [ffi.md](docs/usage/ffi.md).
  - New checker warning: `==` or `!=` between variants of two different
    enums ("always false").
- Settings and checked constants are written with annotations
  ([plan](docs/tasks/lifecycle-annotation-functions-refactor.md), Phase 3):
  `let X = tunable(v)` for a setting and `let X = const(e)` for a value that
  must be static. `config let X = v` and `const X = e` still work and mean
  the same, but the docs, the examples, Garden's sample panels and the test
  fixtures now use the new forms. `syntax/config-let.md` is now
  [syntax/settings.md](docs/standard-docs/syntax/settings.md) (the old page is a stub),
  and the language guide has an
  [Annotations](docs/standard-docs/language-guide/annotations.md#annotations) section.
  `petal lint --rules-include=state-as-constant` rewrites
  `state X = e` to `let X = const(e)`.
- **Breaking**, petal-ui (the `ui` package is now 0.2.0): focus belongs to
  the runtime, and the threaded focus record is gone
  ([proposal](docs/proposals/input-dispatch.md), Phase 5).
  - The fields lose their leading `fc`: `text_field(id, r, buf, style?)`,
    `text_field_update`, `text_area`, `text_area_update`,
    `commit_field(id, r, current, style?)`, `number_field(id, r, value,
    style?)`, `color_field(id, r, color, style?)`. Their results no longer
    carry `focus`.
  - `focus_next(ids)`, `focus_prev(ids)` and `focus_update(ids)` lose `fc`
    and return nothing.
  - Removed: `focus_state`, `focused(fc, id)` (use `has_focus(id)`),
    `focus_set(fc, id)` and `focus_clear(fc)` (use `focus_request(id)` and
    `focus_request(nil)`), and `menu_blocking(m)` (use `m.open`).
  - A 4-argument call written for the old API, `text_field(fc, id, r,
    buf)`, still matches the new 4-argument overload, so it fails at run
    time rather than at load: search for the old calls.
  - Every example, Garden panel, the SDL examples and the downstream creative suite's
    editors are ported.
  - Fixed: since the fields began reading the runtime focus (Phase 4), an
    example that moves focus with an id of its own no longer put the
    keyboard in the field it named: the email client's `/` and Tab, the
    chat composer it starts in, settings' `/`, stock-trading's `q`. Each
    now hands its moves to the runtime with `focus_request`. The
    calendar's title again arms its undo snapshot when it takes the
    keyboard.
- petal-ui: the fields (`text_field`, `text_area`, `commit_field`,
  `number_field`, `color_field`) take the keyboard from the runtime's
  focus (Phase 5 then removed their `fc`, above). A `focus_request` is
  seen by the rest of the run that made it, so a field opened and focused
  in the same frame stays open. The design editor no longer threads `fc` or
  keeps a `TYPING` flag: its shortcuts are `shortcut(chord)`
  ([proposal](docs/proposals/input-dispatch.md), Phase 4).
- petal-ui's `ui` package is split into modules behind an unchanged facade:
  `ui.ptl` is now a list of `pub import`s over `ui/draw`, `ui/hit`,
  `ui/text`, `ui/layout` and `ui/widgets` (plus `ui/input`, as before), which
  stand on the internal `ui/_native`, `ui/_base`, `ui/_style` and
  `ui/_frame`. `import ui` binds exactly the names it did, with the same
  overloads; no script changes. What a host can see move:
  - Module-qualified names of prelude code follow its new module: the
    prelude's own state cells and function names read `ui/_frame::_floor`,
    `ui/widgets::button` and so on in `state()` maps, observations and
    `Env::call_function`, where they read `ui::…`. A state map saved by an
    older build restores the script's own named state; the prelude's (the
    theme set by `theme_set`, widget animations) starts fresh, as it does
    whenever the prelude changes. The load error of a `ui` script in a
    host without the natives names `ui/_base` and `ui/_native` where it
    named `ui`.
  - `petal_ui::package_modules()` lists twelve modules, not three.
    `petal_ui::prelude_source()` is the concatenated text of every file the
    `ui` module is made of; the new `petal_ui::UI_MODULES` and
    `petal_ui::ui_module_sources()` give the files one by one. The internal
    modules mark their shared helpers `pub`; those are all `_`-prefixed and
    are not re-exported, so a scan for exports skips `_` names (Garden's
    `--version` export list does, and is unchanged).
  - `petal_ui::interface()` reads the native declarations of every module of
    the package.
- A top-level `let X = tunable(…)` is a setting, exactly as `config let`
  was: hosts list it (`static_bindings`, the C bridge's
  `pb_source_bindings_json` with `"config": true` and `"range"`), the path
  `X` names the value (`set_config_value`, `pb_vm_set_tunable`,
  `literal_edit`, reload reports), and every literal in its data is a knob
  to direct manipulation. `tunable` now takes data of any type
  (`tunable("title")`, `tunable(false)`, `tunable({bloom: 0.3})`) and an
  `options:` list of the values a setting can take. This is the first step
  of removing `config let`, which still works and means the same
  ([plan](docs/tasks/lifecycle-annotation-functions-refactor.md)).
  - `tunable` and `rigid` are reserved: binding either name (a `fn`, a
    `let`, a parameter, a loop variable) is a compile error.
  - A plain `let X = tunable(v, …)` used to read as a call to hosts, with
    the value at path `X[0]`. It now reads as `v`, at path `X`.
  - New lints: `tunable-value-not-in-options`, `tunable-on-var`,
    `tunable-not-whole-initializer`. `dm-hint-not-literal` no longer fires
    on a string, bool or record; bounds on one are `dm-hint-bounds`.
  - The checker types `tunable` and `rigid` as the identity, so
    `let s: int = tunable(1.5)` warns.
  - `petal propose-edit --knob-strict` (and `knob_strict` in JSON requests)
    is the new name of `--config-strict`, which still works.

- The C bridge has a `tunable` section for settings
  ([plan](docs/tasks/lifecycle-annotation-functions-refactor.md), Phase 2 of the old proposal). Nothing
  is removed; old hosts keep working after a re-vendor.
  - `pb_source_bindings_json`: each setting carries `"tunable": {…}` with
    the `min`, `max`, `step` and `options` written (`{}` when none are).
    `"config"` and `"range"` are still emitted as deprecated mirrors.
  - `pb_source_set_setting(s, name, value_json)` (C++ `Source::set_setting`)
    sets a setting by name and refuses a binding that is not one.
  - `pb_vm_set_tunable` (C++ `Vm::set_tunable`, Rust `Vm::set_tunable`) is
    the new name of `pb_vm_set_config`, which stays as an alias; the C++
    `set_config` is `[[deprecated]]`.
  - The reload report marks changed values `"tunable"` (`"config"`
    mirrored) and names a changed `let X = tunable(…)` construct
    `"tunable let"` (`source_diff::ConstructKind::TunableLet`).
  - `petal_bridge.h` and `docs/usage/embedding-c.md` have a "Tunables"
    section.

- The package manager left the `petal` library: it is the `petal-pkgman`
  crate (`core-libs/petal-pkgman`), and the `petal` binary is built from a
  new `cli/` crate that links it. Runtimes embedded in other programs (the
  browser, SDL and C hosts) no longer carry it. Build the binary with
  `cd cli && cargo build` (`make build`); it lands at
  `cli/target/debug/petal`, and `cargo install --path cli` installs it.
  `petal::pkgman` is gone. A host that loads on-disk projects with git
  dependencies calls `petal_pkgman::register()` once; without it, path
  dependencies and `vendor/<name>` still resolve and a git dependency is an
  error that says to bundle the package
  ([packages.md](docs/standard-docs/modules/installing.md#install-on-demand)).

- The `creative` package is gone: `lerp`, `map_range`, `distance`, `mag`,
  `smoothstep` and `choose` are declared by `core` now and are in scope in
  every file with no import, like `clamp` and `random_int`. Delete
  `import creative` lines; a script that still has one fails to resolve it.
- The direct-manipulation module `petal::dm_v2` is now `petal::dm`, and
  `petal::cli::dm_v2` is `petal::propose_edit` (it was briefly
  `petal::cli::dm`).
- The `petal` crate's command-line tooling (`cli`, `lsp`, `fix_imports`) is
  behind a default-on `tooling` feature, which the `petal` binary (`cli/`)
  uses. Embedders
  that only run Petal depend on it with `default-features = false`; every
  in-repo host does.
- The petal-web-html runtime is its own crate,
  `integrations/petal-web-html/rust`, and its `web` interface package moved
  to `integrations/petal-web-html/packages/web`. The `petal` crate has no
  `wasm` feature any more, and the built module is `pkg/petal_web_html.js`.
- The GPP wire crate moved from `garden/gpp` to `core-libs/gpp`.
- The Rust measurement harnesses (`rerun_timing`, `reload_timing`,
  `scene_frame`, …) moved from `core/examples/` to
  `test/benchmarks/harness/`; `cd core && cargo run --release --example
  <name>` runs them as before.
- petal-web-canvas hands draw commands to JavaScript in a binary form
  instead of JSON: `take_draw_commands()` is replaced by
  `take_draw_buffer()` (a `Float64Array`) and `draw_strings()`, which
  `decodeDrawCommands` (exported from `petal-web-canvas`) turns into the same
  `{ op, ...fields }` objects as before. `run_speculative()` returns a draw
  buffer too, and `PetalCanvas.runOneFrame` returns the decoded commands
  rather than a JSON string. The encoding is `petal_ui::draw_wire`
  ([embedding-web.md](docs/usage/embedding-web.md)).
- Wasm builds embed the bundled Petal libraries and the std prelude with
  their whole-line comments blanked, about 170 KB less to download.
  Positions in error messages are unchanged; `PETAL_EMBED_COMMENTS=keep`
  at build time keeps the comments ([embedding-web.md](docs/usage/embedding-web.md)).

### Fixed

- **CLI: options that were accepted and ignored.** `show static --deps --json`
  prints JSON; `lint --strict --lenient` and `ir-equal -e` are refused; a
  `--json` error from `explain` or `graph` is a JSON object, with
  `available_terms` when the term is not found; every command's usage line
  comes from its help page; `petal help` has pages for `show`, `help` and
  `version`; the `lint` page lists every rule.
- **`petal migrate` collapses `import ./../x`** before its other migrations
  read the file, which used to fail on it.
- **`petal mcp`:** an argument a tool does not have is an error instead of
  being dropped, and `TestSnippet` runs the snippet's `test` blocks.
- **`lint`'s rewrite check on `-e` and stdin** sees the working directory's
  project, as `petal run -e` does.
- A negative width, height, radius or stroke width in a draw command is 0.
  It wrapped to a huge `u32`, which petal-sdl drew differently for a fill
  and an outline.
- Parse errors name the Petal spelling for three habits from other
  languages: a list spread `[a, ...xs]` (use `[a] ++ xs`), a statement after
  `fn(x) ->` (use the block form), and a quoted record key `{"k": v}` (use
  `{["k"]: v}`).

### Removed

- **Breaking (CLI): `petal propose-edit --v2` is removed.** The current
  engine has been the default since 0.1.0 and `--v2` was accepted and
  ignored; it is now an unknown flag. Drop it from scripts. `--v1` still
  selects the legacy engine. The headless `propose-edit` tool of
  `petal-ui-headless` drops it too, and the MCP `ProposeEdit` tool no longer
  passes it for `engine: "v2"` (its input and the `"engine": "v2"` output
  are unchanged).

- **Breaking: `config let` is removed.** `config let X = v` (and `pub`,
  `export` and annotated forms) is now a parse error that names the fix:
  "`config let` was removed; write `let X = tunable(v)` (`petal
  migrate-old-code` rewrites it)". Run `petal migrate-old-code` (its
  `config-let-deprecated` migration) on old files. `config` is an ordinary
  identifier everywhere. Gone with it: the `[config-let-deprecated]` compile
  warning, `StmtKind::Let.is_config` (and its `is_config` key in the AST
  JSON and `fn_introspect`), `ConstructKind::ConfigLet`, and `config` in the
  tree-sitter grammar, highlights, vim and LSP keyword lists.
  `DeclKind::ConfigLet` is `DeclKind::Setting` (`petal show-static` shows
  `tunable let`), and `StaticBinding.is_config` is `is_setting`. The C
  bridge's names (`pb_vm_set_config`, the `"config"` JSON keys, the
  `config` selector alias) are unchanged. Lifecycle Phase 6, the `config
  let` half ([plan](docs/tasks/lifecycle-annotation-functions-refactor.md)).

- **Breaking: pending values leave the core language for the `query`
  package.** Core no longer has `Value::Pending` or absorption: a value the
  host has not got yet no longer flows through arithmetic, field reads,
  `for`, `len` and draw calls as "still pending". It is now a **pending
  answer** from the new bundled package `query` (`core-stdlib/query`, Rust
  crate `petal-stdlib-query`): `query(kind, arg)`, `invalidate(kind, arg)`,
  `is_ready`, `is_loading`, `is_error` and `error_of`. A pending answer is an
  opaque handle, and using it as data is a runtime error; it is truthy like
  any non-nil value, so test it with `is_ready` before use. `??` is
  nil-coalescing only. A `state` or `memo` initializer is committed whatever
  it produces (the "pending initializer is not committed" rule is gone).
  `value_to_json` never fails now (its error type is `Infallible`) and
  `json_stringify` of anything stringifies, superseding the unreleased
  `PendingJsonError` change above. Removed with it: the builtins `__pending`,
  `__resolve`, `__reject`, `is_pending`, `or_else` and `resource_key`; the
  `JumpIfPending` opcode; the `petal pending-report` subcommand,
  `run --trace-pending` / `PETAL_TRACE_PENDING`, the MCP `PendingReport` tool
  and petal-desktop-sdl's `pending_report` agent command; and for hosts the
  core resource table (`petal::resource_table`), `petal::resource_provider`,
  `Env::run_until_settled`, `Env::advance_frame`, `Env::pending_report`,
  `Env::enable_pending_trace`, `Env::set_native_class` and `NativeClass`,
  `NativeEffects::with_pending` / `EMITS_DEEP` and the row's `pending`
  field, `InputClasses::RESOURCES`, `RunReason::ResourcesChanged`,
  `PetalCxt::push_loading` / `push_failed` / `push_answer` / `resources` /
  `note_absorbed` / `frame`, and `petal_ui::pending`. The C bridge keeps
  `PB_PENDING = 11` reserved (never produced) and accepts
  `PB_FX_PENDING_EFFECTFUL` / `PB_FX_PENDING_ALLOW` as no-ops.

  **Migrate scripts:** `import query` (a Garden panel that does
  `import garden` already has it: `garden` re-exports `query`), and test an
  answer with `is_ready` / `is_loading` / `is_error` before reading it.
  Replace `x ?? fallback` on a pending answer with
  `if is_ready(x) then x else fallback end`, and `or_else` the same way.
  `ui`'s `load_state` / `load_poll` keep working. **Migrate hosts:**
  `ResourceAnswer`, `ResourceProvider`, `Resolution`, `push_answer`,
  `push_loading`, `push_failed` and `run_until_settled(env, stack,
  max_runs, resolve)` are in `petal_stdlib_query`, with requests named by
  strings (`query("user", 7)`) instead of `u64` keys; install a `QueryHost`
  with `petal_stdlib_query::swap_host` to answer `query`, and register the
  package with `petal_stdlib_query::register` (petal-ui's `register_prelude`
  / `register_all` do it). Delete calls to `Env::advance_frame`; drop
  `with_pending(..)` and `set_native_class` from native registrations
  ([core-stdlib/query](core-stdlib/query/README.md)).

- **Breaking: `state(key) name = init` is removed.** Absolute keyed state,
  deprecated since 2026-10-22, is now a compile error (2026-11-13). A keyed
  slot ignored the call path, so it was a shared global hidden inside a
  function, and it broke the rule that state is nested per call path and
  that stateful code is safe to call twice. The error names what to write
  instead:
  - a keyed loop, `for t in tasks key t.id do`, with a plain `state` in its
    body, for state that follows an item of a list;
  - a top-level `state var` holding a `Map()` (`set m[k] = v`), for state
    shared on purpose;
  - `memo(key) name = init`, for a cache whose initializer reads only its
    key;
  - plain `state`, kept per call path, for per-instance state.

  **Run `petal migrate-old-code`**: its `state-key-deprecated` migration
  still reads the removed form. It rewrites to `memo(key)` each one whose
  slot nothing writes and whose initializer is plainly a pure function of
  the key, and lists every other for a hand edit; the other migrations run
  on such a file as before (only `end-lines`, which formats the file, waits
  until the listed sites are edited). `memo(key)` and keyed loops
  (`for … key`) are unchanged. See
  [Removed: `state(key)`](docs/standard-docs/language-guide/inline-state.md#removed-statekey).

  What went with it: the `key` field of the `State` AST node (`show-ast`,
  `--json`), the `key` group of the tree-sitter grammar's
  `state_declaration`, the `[state-key-deprecated]` compile warning (and
  its `petal-lint-ignore`, which now only keeps the migration off a site),
  and, in the IR, a `StateInit` with a key input that is not a `memo`
  (`is_memo`) and a `StateWrite` with a second input: the IR validator
  rejects both. A state document saved with `--state-storage` by an older
  build loads as before; the slots of a `state(key)` in it are reached by
  no declaration any more and are dropped, at load or by the sweep after
  the next run.
  The "stack overflow" message for `state` more than 5,000 calls deep no
  longer suggests `state(key)`.

- **The `@` rebind operator (`f(@x)` for `x = f(x)`) is gone,** so that `@`
  is free for declaration annotations
  ([proposal](docs/proposals/annotation-syntax.md)). An `@` where an
  expression starts is now a parse error: "`@x` is not an expression: the `@`
  rebind operator was removed. Write `x = f(x)` instead of `f(@x)`; run
  `petal migrate-old-code`". **Run `petal migrate-old-code`**: its new
  `at-rebind` migration rewrites each use the way the operator desugared it
  (`double(@a)` → `a = double(a)`; `let r = inc(double(@b))` →
  `b = double(b)` on the line before, then `let r = inc(b)`), and lists for a
  hand edit any `@` the operator could not lift or whose statement shares its
  line with other code. The `AtVar` AST node is gone from `petal ast --json`
  and `fn_ast`, `apply-change convert-to-var` no longer has an `@` refusal,
  and docs/syntax/rebind-operator.md was deleted. No `.ptl` file in this
  repo, the downstream projects or petal-lang.org used it
  outside the one test of the operator itself (removed).

- **Dual numbers are gone.** The value kind that carried a derivative
  through arithmetic, its `dual` type name, and `autodiff`'s `dual`,
  `value_of` and `deriv_of` were removed; `+ - * /`, negation and the math
  builtins (`sin`, `sqrt`, `pow`, `clamp`, `lerp`, `map_range`, `interp`,
  …) take plain numbers only. A call to one of the three in a file that
  imports `autodiff` is a compile error naming the replacement: "`dual` was
  removed from `autodiff` (dual numbers are gone). Use `deriv(f, x)` for a
  derivative, or `solve_step(f, xs, target)` to move inputs toward a goal."
  The usual shapes: `deriv_of(f(dual(x, 1.0)))` is `deriv(f, x).value`, one
  seed per input is `jacobian(f, xs).rows`, and a hand-written Newton step
  is `solve_step` ([guide](docs/standard-docs/language-guide/differentiation.md#migrating-from-dual-value_of-and-deriv_of)).
  The answers are close approximations rather than exact derivatives; exact
  differentiation is planned to return as a symbolic analysis, not a value
  kind. A `--state-storage` file that holds one of the old numbers no longer
  loads. The `dual-deprecated` warning and lint rule went with them.
  **Embedders**: `Value` loses a variant. `Value::Dual`, `DualId`,
  `Heap::get_dual`, `Heap::dual_value`, `Heap::derivative_of`,
  `PetalCxt::push_dual`, `AllocKind::Dual` (the alloc stats have 8 kinds,
  not 9) and DM's `OverrideValue::Dual` are gone, so a `match` on `Value`
  that names `Value::Dual` no longer compiles: delete the arm. The C
  bridge's value view never reported a dual kind of its own (it showed the
  value as a float), so C/C++ hosts need no change. `StateStorageLoad` gained
  `converted`. See docs/proposals/differentiation-rewrite.md (Phase 5).

### Deprecated

- **`const X = e` and `config let X = v`** are deprecated in favour of the
  annotations `let X = const(e)` and `let X = tunable(v)`
  ([plan](docs/tasks/lifecycle-annotation-functions-refactor.md), Phase 5;
  [settings](docs/standard-docs/syntax/settings.md)). Both still compile and mean what
  they did, with a compile-check warning on each top-level declaration
  (`[const-decl-deprecated]`, `[config-let-deprecated]`).
  - `petal migrate-old-code` rewrites them (see "Added"; for a moment
    this was `petal lint --fix`). A multi-line
    initializer gets its closing `)` after its last line, trailing comments
    keep their column, and a `config let X = tunable(…)` only loses
    `config`. Literals are wrapped too: `pub const ART = "art"` becomes
    `pub let ART = const("art")`.
  - The warning ends `run `petal migrate-old-code``.
    `// petal-lint-ignore const-decl-deprecated` (or
    `config-let-deprecated`) silences it and keeps the migration off the
    site.
  - The Petal corpus, Garden's panels and the downstream engine declare neither. The
    two forms are removed one release later (Phase 6): an old file will
    then be a parse error that names the rewrite, and still one
    `petal migrate-old-code` from working.

### Added

- **Hosts choose the state a call runs under.** `Env::call_function_at`
  and `Env::call_closure_at` run a function under host-chosen path parts
  (`StatePart::index`, `StatePart::key` for Rust integers, strings and
  bools, hashed as Petal hashes the equal value, and `StatePart::key_value`
  for a Petal value), so a native table can give each row its own `state`
  and `stable_id()`. `state_under`, `clear_state_under` and
  `keep_state_under` read and drop those slots, which the run-end sweep
  leaves to the host; `begin_keyed` refuses a repeated key in one pass
  ([ffi.md, Retained state](docs/usage/ffi.md#retained-state)).

- **`unique_id()` and `stable_id()`.** `unique_id()` is a new global builtin
  that returns a fresh int each call (1, 2, 3, …) from a counter the VM keeps.
  The counter survives runs and hot reloads, and a speculative run's draws are
  rolled back. `stable_id()`, in the std prelude, is an id for the place it is
  called from. Each call site, call path and loop iteration (by index, or by
  the loop's `key`) gets its own, and it stays the same on every run. It is
  `state id = unique_id()`, so it follows the same rules as `state`. A program
  that declares either name shadows it, as with any builtin.

- **A `natives` table for the dataflow view.** `petal show-ir --json
  --user-only` has a new top-level `natives` key, and petal-web-canvas's
  `dataflow_ir(source)` returns `{ok, ir, natives, diagnostics}`. `natives`
  lists every native the entry file reaches (directly, as a value, or
  through a module or prelude function), by name, with its `NativeEffects`
  row as JSON: `kind`, `reads` (`pointer`, `clock`, `viewport` …), `emits`,
  `effect`, `constant` and the other flags, plus `direct` and `registered`.
  A visualizer classifies host inputs, outputs and pure calls from it
  instead of a hand-kept list. New in core: `NativeEffects::to_json`,
  `Env::native_effects_of_name`, `ir_display::natives_json`.
- **`dataflow_ir` reports compile diagnostics.** `diagnostics` holds each
  warning and error (`message`, `severity`, `line`, `column`, `end_line`,
  `end_column`, `file`), so `let delta = dt()` without `import ui` comes back
  with "unknown function `dt`" instead of a diagram that fails on its first
  run. New in core: `Diagnostic::to_json` and
  `diagnostic::program_diagnostics_json`.
- **Opt-in lint rule `import-overload-merge`** (report only): a top-level
  `fn` in the linted file that the compiler merged by argument count with a
  function of a plainly imported module, such as `fn toggle(label, x, y)`
  beside `import ui`. A call then reaches `ui.toggle` or the file's own by
  its argument count, and an arity the module adds later can take over the
  file's calls. The message suggests a rename or `ui.toggle(…)`. Enable it
  with `--rules-include=import-overload-merge`; silence one with
  `# petal-lint-ignore import-overload-merge`. Not on by default: most such
  merges in existing code are deliberate.

- **An optional `regex` package** (`core-stdlib/regex`): `regex_find`,
  `regex_all`, `regex_test`, `regex_replace`, `regex_split` and
  `regex_escape` over Rust's `regex` crate (linear-time matching: no
  backreferences or look-around, so an untrusted pattern cannot hang a
  script). A match is `{match, start, end, groups}` (plus `named` for named
  groups), positions in characters; a `nil` text is no match, so
  `regex_find(select_one(…)?.text, p)?.groups[0]` needs no guard. A bad
  pattern is an error naming the function, the pattern and the problem.
  Compiled patterns are cached (128, least recently used out). It is
  **opt-in**: neither core, the `petal` command nor Garden links it; a host
  links the crate `petal-regex` (`core-stdlib/regex/native`) and calls
  `petal_regex::register(&mut env)`, which registers the natives and the
  package and provides the `regex` interface.

- **`unique(xs)` and `unique_by(xs, key)`.** The list with the first
  occurrence of each value (`unique`) or of each `key(x)` (`unique_by`), in
  list order, compared with `==` — so `1` and `1.0` are one value, and two
  records with the same fields one record. Linear in the list (hashed, then
  compared with `==` within a bucket). A pending element (or key) makes the
  result that pending value. `unique_by` is a std prelude function over the
  new native `unique_by_keys(xs, keys)`, the `group_by` / `group_by_keys`
  split. Replaces the `keys(group_by(xs, fn(x) -> x))` workaround, which
  also turned every value into a string. A program's own `unique` or
  `unique_by` still wins over the builtin (not breaking).
- **A host runs its scripts' tests through `petal test`'s runner.**
  `test_runner::Options::setup` (set with `Options::with_setup(|env| …)`)
  prepares each `Env` the runner makes — registering the host's natives and
  packages — after the runner's own setup (`-I` paths, inline import dir,
  install-on-demand, the no-memo test policy), so the host's settings win.
  `run_paths`/`run_source` then report, filter and time out as `petal test`
  does, and the new `test_runner::print_report(files, json, show_output)`
  prints the CLI's report and returns whether the run passed;
  `test_runner::make_env(&opts)` is public. A host's test command is about
  ten lines (see the `test_runner` module docs and docs/standard-docs/testing.md). The
  "needs native fns this host does not register" error from `petal test` now
  names the hook. **Breaking (minor):** `Options` has a new field and no
  longer derives `Debug` (it implements it by hand); a struct literal needs
  `..Default::default()` or `setup: None`. Tests that wait for frames
  (`PetalCxt::suspend`) still need the host's own loop.

- **Hosts: a pending policy for natives that need fully loaded arguments.**
  `NativeClass::EffectfulDeep` (the row `NativeEffects::EMITS_DEEP`) makes a
  call a no-op returning `nil` when any argument *contains* a pending value
  at any depth, so `emit({title: t, date: d})` with `d` still loading emits
  nothing instead of a record with a pending field. Other policies keep the
  element-by-element rule (a UI still draws a partly loaded record). The walk
  is skipped while nothing has been fetched. See
  [docs/usage/ffi.md](docs/usage/ffi.md).
- **Hosts: `cx.push_loading(key)` and `cx.push_failed(key, message)`** on
  `PetalCxt` return a loading or errored pending value from a native in one
  call, stamped with the call site and frame, instead of the
  `origin`/`frame`/`get_or_create_loading`/`reject`/`push_value` sequence.
  `petal::resource_table::hash_key` turns a string (or any `Hash` value) into
  the `u64` key. See [docs/usage/ffi.md](docs/usage/ffi.md).
- **Hosts: a resource-provider shape and a settle loop for batch hosts.**
  `petal::resource_provider` has `ResourceAnswer<T>` (`Loading`, `Ready(T)`,
  `Errored(message)`) and the `ResourceProvider` trait (`answer(key)`,
  `invalidate(key)`) a host's data source implements; `cx.push_answer(key,
  answer, to_value)` returns an answer from a native. Garden's `query(kind,
  arg)` provider is now this trait. `Env::run_until_settled(stack, max_runs,
  resolve)` runs a script, hands `resolve` the resource keys the run asked
  for and was answered loading, and runs again until a run asks for nothing
  new, returning a per-run report — the loop a scraper or report builder used
  to write itself. `ResourceTable::unanswered_since(frame)` /
  `Env::unanswered_requests(stack)` are the test it uses
  (`ResourceEntry::last_requested` records each ask), and `Env::resources`,
  `resources_mut` and `frame` reach a stack's table. Fetch policy stays the
  host's. See
  [docs/usage/embedding-guide.md](docs/usage/embedding-guide.md#fetching-until-settled-batch-hosts).
- **Programs as documents: a tidy write-out.** `concretize_with(runner,
  run, node, &ConcretizeOptions { tidy: true })` (and
  `ResolveOptions::concretize_tidy` for step 5) writes the output as a
  person would: no `nil` props or `{nil}` children, a whole float as an int
  (`594.0` → `594`) and a text child with line breaks as lines with
  `<br />`. That form is kept only when every output is the same up to the
  tidying (`tidied` on both sides); otherwise the exact literal is written.
  `concretize` is unchanged.

- **`@doc` in the editor, in `fn_info` and in `static_bindings`.** LSP hover
  shows a declaration's doc under its signature (the body, then parameters,
  options, result, examples and related names, with "Deprecated: …" first)
  for the file's own functions (an undocumented form of an overload set
  shows the set's doc), `fn T.m` methods, classes, enums and bindings, for
  names an import brings in bare or as `m.name`, and for the builtins: hover
  and, once a prefix is typed, completion now reach the `native fn`s of the
  bundled `core` package (`clamp`, `print`), which showed nothing before.
  Hovering a module qualifier (`hud` in `hud.draw`) shows the module's
  `@module_doc`. A completion item carries the summary as its `detail`, the
  signature and doc as Markdown `documentation`, and the deprecated tag.
  Classes hover as `(class) Name class(fields…)` and complete with the class
  kind. `fn_info(f).doc` is the function's doc as a record (`body`,
  `summary`, `params`, `returns`, `options`, `example`, `see`, `deprecated`,
  `hidden`, `extra`), or `nil`; a lambda bound by a documented `let` takes
  the `let`'s, and a doc never changes `code_hash`.
  `static_value::StaticBinding` gains `doc`, and `pb_source_bindings_json`
  a `"doc"` object in the `petal doc --json` shape, so a host can label a
  setting from `@doc("…") @tunable let …`; `comment` stays as it was. See
  [docs/features/function-introspection.md](docs/standard-docs/language-guide/function-introspection.md)
  and [docs/usage/config-files.md](docs/usage/config-files.md).

- **The core libraries are documented with `@doc`.** Every `pub` item of
  the `std` prelude and of the bundled packages `core`, `color`, `vec2`,
  `io`, `json`, `noise` and `autodiff` has a `@doc` (summary, parameters,
  options, returns, examples, related names), and each package root a
  `@module_doc`, so `petal doc core` (or `std`, `vec2`, …) shows the whole
  builtin reference. All the prose and examples of
  [docs/standard-docs/builtins.md](docs/standard-docs/builtins/index.md) now live on the declarations; its
  preamble (named arguments, which builtins need an import) is the
  `@module_doc` of `core`, and each section's introduction the doc of its
  module. Maintainer notes in the file headers stay comments.
  `undocumented-pub`, `doc-params` and `package-description` report nothing
  for these libraries, and a test (`core_docs`) keeps it that way. `push`,
  `pop` and `drag_solve_step` carry `deprecated:`, so `petal lint` now
  warns at their uses (`` `push` is deprecated: use `append`, … ``). The
  four `__enum_*`/`__declare_method` internals, `__record_of` and the
  test-only `__pending`/`__resolve`/`__reject` are `hidden: true`.

- **The `ui` package documents itself.** Every `pub` item of
  `core-stdlib/ui/src` (`ui` and its modules, `ui/input` and
  `ui/drag`) has a `@doc`, and every module a `@module_doc`, so `petal doc
  ui` prints the whole reference and `undocumented-pub` and `doc-params`
  report nothing for it. The per-item prose of `docs/reference.md` and of
  `docs/widgets.md` moved onto the declarations: signatures' parameters,
  the keys of each `style`/`opts` record (`options:`), return records,
  examples and `see:` links. The reference's conventions are `ui`'s
  `@module_doc`. The drawn widgets of `ui/widgets` say `deprecated:` with
  their bloom replacement (the compiler's `ui-widget-moved` warning is
  unchanged). Maintainer notes stay comments, and every module compiles to
  the same IR as before. `tests/reference.rs` now checks that every export
  has a doc with a summary, rather than that `reference.md` names it.

- **`docs/stdlib.json` reads its signatures and docs from `petal doc
  --json`.** `tools/extract-stdlib.ts` keeps only what the declarations
  cannot say from the Rust source (which functions are registered and by
  which runtime, aliases, the implementation's file and line, a category's
  blurb). Each function's call forms, parameter names and types, arity and
  `@doc` now come from its `native fn` (or, for `std`, `fn`) declaration, so
  every function gains `doc` (null while undocumented) and `declaration`
  (module, file, line). Parameter types are the declared ones (`num`,
  `string`, `any` where none is written) instead of what the Rust body reads
  (`int`, `float`, `number`); `arity` is set only for a function with one
  call form and no optional parameter; a `std` parameter with a default is
  `optional`.

- **Generated API references: `npm run reference`.** `tools/gen-reference.ts`
  renders a Markdown reference from `petal doc --json`: the package doc, a
  contents list of modules, and per item every call form with typed
  parameters, its doc body, parameters, options table, returns, examples,
  linked `see:` entries, a deprecated note and its source line. Items of an
  internal module (`ui/_base`) are listed under the public module that
  re-exports them; hidden items are left out. Its targets are
  `docs/standard-docs/builtins.md` (`core`, `std` and the domain packages),
  `core-stdlib/ui/docs/reference.md` and
  `core-stdlib/bloom/docs/components.md`, at the same paths. All three are
  still written by hand, because their prose has not moved into `@doc` yet:
  the tool leaves a file without its do-not-edit line alone,
  `--coverage` lists what replacing it would lose, and `--replace` replaces
  it. `npm run reference:check` (in CI) fails on a stale generated
  reference.

- **Lint rules for `@doc`.** `doc-params`: a `params:` key that no form of
  the overload set takes (with a did-you-mean), and a `see:` entry that names
  nothing the file can reach. `deprecated`: a use of an item whose `@doc` has
  `deprecated:`, across imports, qualified access, `pub import` re-exports
  and builtins, with the doc's replacement text. `package-description`: a
  `petal.toml` `description` that disagrees with the root module's
  `@module_doc`. `undocumented-pub` (opt-in): a `pub` item, or a package root
  module, with no doc. Opt-in rules can now be turned on beside the default
  ones with `petal lint --rules-enable=<rule>,…` or a project's `[lint]
  enable = […]`, and `petal.toml` reads `[package] description`.
  `npm run lint:docs` runs `undocumented-pub` and `doc-params` over Petal's
  own libraries with `--strict`, and CI fails on any finding, now that every
  library is migrated (the doc-annotation proposal is
  [implemented](docs/proposals/doc-annotation.md)). See
  [CLI.md](docs/CLI.md#rules).

- **`petal doc [--json | --brief] [--private] <target>`.** The documented
  public surface of a package (`ui`, `core`, `bloom`, a package directory),
  one module (`ui/input`, `core/math`), a file, or the prelude `std`: every
  `pub` fn (an overload set as one item with all its call forms), `native
  fn`, class, enum and binding, with parameters (name, type, optional,
  default), return type, file and line, and its `@doc`, cleaned and with its
  summary; each module's `@module_doc`; the package's doc (its root
  module's `@module_doc`) and `petal.toml` description. Only the parser
  runs, so host libraries document without a host. `--brief` is a
  one-line-per-item index, `--json` the report described by
  [docs/schemas/petal-doc.schema.json](docs/schemas/petal-doc.schema.json),
  and `hidden: true` items are left out of the text forms and flagged in the
  JSON. See [CLI.md](docs/CLI.md) (`doc`). Alongside: the `[package]
  description` reaches `PackageInfo::description`, each bundled package has
  one, `module::LoadedModule::module_doc` carries every loaded
  file's `@module_doc`, a summary no longer ends inside a `` `code` `` span, and
  `Env::find_package` / `Env::package_of_file` / `Env::memory_module` reach
  a package's sources the way an import does. Most of Petal's own libraries
  still document with comments, so their items have no doc yet.

- **Documentation annotations: `@doc(…)` and `@module_doc(…)`.** `@doc`
  goes before a `fn` (`pub fn`, `fn T.m`, `native fn`), `class`, `enum`,
  `let`, `var`, `state` or `memo` and holds its documentation as literal
  data: a Markdown body and the fields `params`, `returns`, `options`,
  `example`, `see`, `deprecated`, `hidden` and an open `extra: {…}`.
  `@module_doc` is written once at the top of a file. They are the first
  compile-time annotations: they lower to nothing, a program compiles to the
  same IR with or without them, and `doc` stays an ordinary name. A comment
  is not documentation. The parser checks the arguments (literals only, no
  `{…}` interpolation, known fields, one per declaration); `show-ast` shows
  the docs; `petal fmt` and the tree-sitter grammar know both forms. The
  docs are stored on the AST (`Stmt::doc`,
  `petal::cst::parse_source_with_module_doc`) for the tools to come
  (`petal doc`, hover, lints). See
  [Documentation](docs/standard-docs/language-guide/annotations.md#documentation) and
  [docs/proposals/doc-annotation.md](docs/proposals/doc-annotation.md).
  `@tunable` and the other value annotations on a `fn`, `class` or `enum`
  now say "a function takes only `@doc`".

- **`petal migrate-old-code --only comment-to-doc`**, an opt-in migration
  that turns documentation written as comments into `@doc` and
  `@module_doc`. The comment block directly above a `pub` declaration
  (every declaration with `--private`) becomes its `@doc`, and a file's
  opening comment block, followed by a blank line, becomes its
  `@module_doc`. Section rulers, `TODO`/`NOTE`/`FIXME` blocks, licence and
  shebang lines and comments in bodies stay comments; a block that mixes a
  note with text is listed for a hand edit. `--settings` also turns the
  trailing comment of a `tunable` let into its `@doc`. It runs only on the
  paths given, prints each file's diff, leaves every other character as it
  was, and is gated on the parse and on `ir-equal`. See
  [CLI.md](docs/CLI.md#comments-to-docs-comment-to-doc).

- **`bloom`, `text_layout`, `glsl` and Garden's `garden` / `garden_config`
  interfaces are documented with `@doc`.** Every `pub` item has a summary,
  and parameters, `opts` keys, return values, examples and related names
  where they help; each module has a `@module_doc` (bloom's conventions and
  its composition with `ui` are the `bloom` module's). `undocumented-pub`
  and `doc-params` report nothing for them, and `petal doc bloom` is the
  reference that `bloom/docs/components.md` was written by hand. Header
  notes for maintainers stay comments. No code changed: every file compiles
  to IR that `petal ir-equal` reports as equivalent.

- **bloom: `tab_enters_ring(on)`.** With it off, Tab and Shift+Tab with no
  control of the focus ring focused leave focus alone, for an app that
  gives Tab its own meaning then (a downstream design editor steps the canvas selection);
  from a focused control Tab still walks the ring. On by default.

- **Goals that write expressions.** `petal::static_expr::StaticExpr` is an
  expression an edit writes (a name, a member path, an index, a call with
  positional and named arguments, and literals of those), built
  structurally or parsed from exactly one expression; names are checked and
  strings quoted by the renderer, so there is still no raw-source escape
  hatch. `Goal::should_set_path_expr`, `should_insert_expr`,
  `should_append_expr`, `should_set_value_expr` and `should_call_expr`
  write one (`fill={tok.color.ink}`, `shadow(c, radius: 4, y: 3)`), and
  `get_static_expr` reads a binding back as one, named arguments included.
  A record key that is not an identifier is written and read as a quoted
  computed key (`{["label.color"]: v}`) and named in a path as
  `o["label.color"]`; `literal_edit::set_children` sets an element's text in
  place. See [goal-based-editing.md](docs/features/goal-based-editing.md#expression-goals).

  **Breaking:** `Goal` has five new variants (garden's `goal_label` covers
  them), and a record key that is not an identifier renders as
  `["key"]: …` where it used to be written bare (and fail to parse).

- **Programs as documents: an override hook can verify its own override.**
  `OverrideHook::verify(runner, req, edit)` (default `None`: the resolver
  re-runs and compares the output's field, as before) lets a host whose
  overrides take effect outside the program say whether one holds.
  A downstream design editor applies instance overrides in Rust, so the rerun's output
  never shows them; its hook reads the instance's `overrides` back instead,
  and the resolver now offers its override beside editing the component.

- **Programs as documents: derived result values, and new lines at the
  document's indent step.** `Runner::with_derived(indexes)` names result
  values the host's vocabulary derives from the others (a downstream design editor's
  instance expansions, keyed by each instance's path): their elements are
  in the output map, but an edit's rerun does not compare them
  (`DocumentRun::compared_outputs`, `is_derived`), so moving a node that
  shifts an instance's path is not "another output changed". A literal
  lifted for an edit (`splice::lifted`) now lays new lines out by the
  document's indent step (`splice::indent_step`), so the first child of an
  empty element deep in a file goes one step in, not one column-width.
  A downstream design editor now edits pages and nodes through the crate.

- **Programs as documents: references, text, holes, fresh commits.**
  `Intent::SetFieldExpr` writes a field as an expression through the
  ladder, with its names checked by compiling the edited document and its
  value verified by a probe where it is written; `Intent::SetText` sets an
  element's text (literal text, a `{param}` hole's string, a data entry).
  `{…}` holes among an element's children are structural entries, so a
  helper-made element moves into a group; a moved entry keeps its trailing
  comment. `ResolvedEdit::base` and `Document::commit` (now
  `Result<bool, String>`) refuse a choice made against an older source.

  **Breaking:** `ResolvedEdit` has a new field (`base: Option<u64>`; a
  host's own edit passes `None`), `DocumentRun` has a new field
  (`derived`), and `Document::commit` returns `Result<bool, String>`.

- **Programs as documents: edit a script through its output.** The new
  optional crate `core-libs/programs-as-documents` is the write path for an
  application whose saved document is a Petal script. The application states
  an edit against the output (`Intent::SetField`/`RemoveField` on an
  `OutputKey`, or a `StructureIntent`: reorder, move between parents,
  insert, remove, duplicate; or `copy`/`paste`), and `resolve` finds where
  to write it: the literal the value flows from, the element literal that
  built it, a shared literal / data entry / host override (as a
  `NeedsChoice`), a direct-manipulation solve limited to the entry file, or
  with consent the output written out as source. Each edit is verified by
  re-running the script, and `DocumentSession` commits it as one undo step.
  A downstream image editor makes every layer edit this way. See
  [programs-as-documents.md](docs/features/programs-as-documents.md).

  In core, for it and other hosts: element-origin tracing
  (`Env::enable_element_trace`, `Env::element_origin`, `ElementOrigin { term,
  chain, occurrence }`; one bool check in `AllocElement` when off, and the
  static cache and memo are off while it is on), `provenance::trace_value`
  (a prop back to its literal through bindings, arguments and field reads),
  `StaticValue::from_value`, direct-manipulation goals on an element's props
  (`Observable::Element`, `ObsValue::Element`; elements inside emitted
  values are now observed too) and the `entry-file` parameter selector.

- **Edit paths reach element children, XPath-style.**
  `layers[2]/group[0]/image[1].x` names an attribute of the second `<image>`
  in a `<group>`. `/tag[n]` (0-based), `/*[n]` and `/tag` are child steps,
  and `/@x` is an alias for `.x`. Text, comments and `<br />` are not
  counted. Set, insert, append, remove and the new move
  (`literal_edit::move_path`, `Goal::should_move`, `pb_source_move`) are
  minimal splices there: a new child goes on its own line like its siblings,
  and the `//` / `{/* */}` comments and blank lines between tags stay.
  Setting a whole element (or a whole `layers` list) now edits element
  children one at a time instead of rewriting them all. Every existing path
  keeps its meaning. See docs/features/edit-paths.md. images-followup
  item 1.

- **`speculate_value(f, ...args)`**: `speculate(f, ...args).value` without
  building the result record. `speculate` itself got cheaper: what it puts
  back is now logged on first write instead of saved on entry, so a call
  that touches nothing saves nothing (a small pure function's overhead fell
  by about half, a ten-card view's from 1.7 µs to 0.55 µs;
  [speculate.md](docs/standard-docs/language-guide/speculate.md#performance)).
- **Direct manipulation: the best-effort policy.** `petal propose-edit
  --best-effort`, `policy: "best_effort"` in a JSON request (MCP
  `ProposeEdit`, `pb_vm_propose_edit`, `propose_json`) and `Policy::BestEffort`
  on a `DmRequest` answer with one verified edit or an error, for hosts with
  no list of alternatives or line selection: knobs alone when they reach the
  goal, never a `rigid` literal or one that reaches the goal only through a
  `const` binding, the cheapest tier of the rest with the change split
  equally between tied literals, and `DmError::Unreachable` when no edit
  reaches the goal. The `--json` report gains `policy` and each candidate's
  `flags.through_const`. See
  [direct-manipulation.md, "Best effort"](docs/features/direct-manipulation.md#best-effort).
  **Embedders:** `DmError` has a new variant, `Param` a new field
  (`through_const`) and `EligibilityContext` a new field (`exclude_const`).
- **`autodiff` solves by finite differences: `deriv`, `jacobian`,
  `solve_step` and `solve`.** Each takes a function and measures it with its
  inputs nudged, every probe inside `speculate` (or directly when already
  speculating), so the function may touch `state` or draw. Results are
  records carrying the direct-manipulation column quality (`"smooth"`,
  `"kink"`, `"branch_flip"`, `"step"`, `"zero"`, `"errored"`) and the step
  used; `solve_step` / `solve` take `bounds`, `max_step`, `damping`, `mode`,
  `tol` and `max_iter` and report `stuck` inputs. Two natives underneath:
  `fd_column` (DM v2's column rules over a script's samples, shared with
  `dm::jacobian`) and `gn_step`, the Gauss-Newton step `ui/drag`'s `vary`
  uses, renamed from `drag_solve_step` (still there as an alias for one
  release). They replace the dual-number functions (see Removed)
  ([guide](docs/standard-docs/language-guide/differentiation.md),
  [plan](docs/proposals/differentiation-rewrite.md)).

- **`@` declaration annotations**: `@const`, `@tunable` and `@rigid` can be
  written before a declaration, and mean exactly the call around its whole
  initializer, with the declared value as the first argument
  ([guide](docs/standard-docs/language-guide/annotations.md#writing-an-annotation-with-),
  [proposal](docs/proposals/annotation-syntax.md)):

  ```petal
  @tunable(0, 10) let SPEED = 4.0       // let SPEED = tunable(4.0, 0, 10)
  @tunable(min: 3.0, max: 12.0)
  pub let RUN = 7.0                     // pub let RUN = tunable(7.0, min: 3.0, max: 12.0)
  @const
  let KINDS = {sedan: {mass: 1200.0}}   // let KINDS = const({…})
  ```

  An annotation goes on the declaration's line or on lines of its own, before
  `pub`; stacked ones apply bottom-up. It is an alternative spelling: the call
  forms stay valid and neither is preferred, so nothing is migrated or linted
  either way. The parser lowers it to the call, so the IR, `show-static`,
  settings hosts see, direct manipulation and hot reload are the same for
  both (`core/tests/annotation_parity.rs`). `@` before a `fn`, `class` or
  `enum`, `@` in an expression and `@` with a name other than the three are
  parse errors that say what to write. `petal fmt` keeps annotations where
  they are written; the LSP completes and explains them; tree-sitter, vim,
  Garden's DM hint toggler and petal-lang.org read them.
- `tunable`'s bounds can be named, `tunable(4.0, min: 0, max: 10)`, in any
  order and after positional ones, in the call and the `@` form. A
  misspelled one (`minimum:`) now lists every parameter `tunable` takes.

- **`petal migrate-old-code`** rewrites code written in an old syntax into
  the current one, in place ([CLI.md](docs/CLI.md#migrate--rewrite-old-syntax)).
  `--check` (or `--dry-run`) prints the diff and exits 1 if anything would
  change; `--only <migration>` selects; `--list` shows each migration with
  the date it was added. It takes paths like `petal fmt` (directories
  recurse, skipping dot-directories, `node_modules` and `target`), `-e` and
  `-`, and running it twice changes nothing. The migrations:
  `export-to-pub`, `const-decl-deprecated`, `config-let-deprecated`,
  `state-key-deprecated` (a `state(key)` that can be a `memo(key)`; the
  rest are listed for a hand edit) and `old-imports` (what `petal
  fix-imports` does, run last over the whole batch). Future syntax changes
  add a migration here ([docs/dev/migrations.md](docs/dev/migrations.md)).

- **Nullable types**, `T?`: a `T` or `nil`, wherever a type annotation goes
  (`many: string? = nil`, `-> record?`, `lit: int?`, `state var hud: Hud? =
  nil`). `nil` and a `T` fill a `T?` slot; nothing tracks nil flow yet, so a
  `T?` also fills a `T` slot silently. `-> T?` keeps the implicit return
  (only `-> nil` turns it off). `petal suggest` proposes `T?` where the
  evidence is a `T` and a `nil`, counting a `= nil` default. A class or enum
  may no longer be named with a trailing `?`; `int??` is a parse error.
  `fn_info` and `fn_ast` are declared `-> record?`
  ([proposal](docs/proposals/nullable-types.md), phase 1;
  [guide](docs/standard-docs/language-guide/types.md#type-annotations)).
- **Qualified type names**: a type annotation may name an imported class or
  enum through its module qualifier, `fn area(c: sh.Circle)` after `import
  ./shapes as sh`, nullable too (`sh.Circle?`). It names the module's own
  type. An unknown qualifier or a name the module does not export is the
  `unknown type name` warning, which now says which
  ([proposal](docs/proposals/module-name-collisions.md), part A;
  [module system](docs/standard-docs/modules/exporting.md#classes-and-methods)).
- A `class` or `enum` named like a built-in class (`class Rect`) is now a
  compile-check warning: in the entry file it replaces the built-in for the
  whole program, and in a module it hides the built-in there
  ([proposal](docs/proposals/module-name-collisions.md), part B1).
- Methods on enums ([proposal](docs/proposals/enum-methods.md)):
  `fn Kind.describe(k: Kind, …)` is called as `k.describe(…)` on any
  variant, with the class rules (receiver first, overloads by arity, hoisted,
  bound at compile time when the receiver's enum is known, else dispatched on
  the enum named in the variant's tag, module-qualified tags included).
  Before, a method on an enum was a compile error.
  - A method may not take the name of a variant, a payload field or data key
    of its enum, or `name`, `all` or `from` (a compile error citing the
    clash), and may be declared only on an enum of the same file.
  - Enum-level functions (`Kind.parse(s)`) are not part of it.
  - The LSP completes and hovers a variant's methods after `.`.
  - New example `examples/console/enum_methods.ptl`.
- `petal lint --rules-include=const-of-literal`: an opt-in, report-only
  rule for a `const` on literal data, where it checks nothing a reader
  cannot see.
- **Block comments**, `/* … */`. They can sit inside a line or span several,
  and do not nest. `petal fmt` keeps the inside of one as written, and the
  tree-sitter grammar (Garden's highlighter) knows them
  ([syntax overview](docs/standard-docs/syntax/overview.md#comments)).
- **Comments in element children.** A line in element children whose first
  non-blank characters are `//` or `/*` is now a comment; before, it was a
  text child. Anywhere else in the children, `{/* … */}` is a comment, and an
  empty `{}` hole is no child. Text that really starts a line with `//` is
  written `{"//"}`. Across the repo and the downstream projects this changes
  one file in a downstream creative suite's design-editor parity tests, whose two
  comment lines inside `<vstack>` were becoming text
  ([language guide](docs/standard-docs/language-guide/elements.md#jsx-like-elements)).
- A record field written without a value (`{type: "rect", invert}`) now
  says so and names the fix (`invert: true`, or `invert: invert`) instead of
  "Expected ':'". There is still no shorthand.
- C bridge: **checked emitters**, `pb_vm_register_checked_emitter`
  (`petal::Vm::checked_emitter`). The host callback runs in the call and
  may fail it (reported at the script's call), then the call pushes the
  arguments, or with `PB_FX_EMIT_RESULT` the callback's result, like an
  emitter. A memo replay re-pushes without calling the callback. A
  declaration that checks its arguments no longer needs a Petal wrapper
  over a checking native and an emitter.
- C bridge: **class watches**, `pb_vm_watch_class(vm, reads, &counter)`
  (`petal::Vm::watch_class`). The bridge compares a host counter (a physics
  revision, an asset serial) around every effect or command callback and
  before every run, and revises the class when it moved, in the call or
  between runs.
- petal-ui: `draw_segments::DrawSegments`, a drain of a segmented draw
  buffer that keeps each memo segment's commands decoded and copies a
  replayed scope's from the cache; the list equals `take_draw_commands` /
  `take_frame_commands(_snapped)`. Used by `Headless::set_segmented` and by
  the C bridge's `pb_vm_drain_draw` once the host segments
  `"draw_commands"`.
- docs: `embedding-c.md` has sections on both, and what a segment host
  learned (recovery, emit tracing, cuts, in-place frames) plus the
  memo-off/memo-on trace check for effect rows.
- text-layout: `wrap_rows_reference` (`import text_layout/wrap_reference`),
  the Petal specification of the native `text_wrap_rows`; petal-ui's
  `tests/text_wrap_reference.rs` holds the two to the same rows. Not
  re-exported by `text_layout`.
- petal-ui: `take_frame_commands_snapped`, each sub-pixel frame command with
  the `PixelSnap` mode it was drawn under. petal-web-canvas uses it:
  `draw_pixel_snap_indices()`, an optional fourth argument to
  `decodeFrameCommands`, and images and canvases drawn under
  `pixel_snap(true)` render without image smoothing.
- petal-sdl: a sub-pixel fill with fractional numbers (triangle, polygon,
  fan, ellipse, ellipse outline, arc) has antialiased edges.
- petal-ui: `draw_canvas(id, {x, y, w, h})` keeps fractional numbers under
  `pixel_snap(false)`, as the flat form does.
- docs/stdlib.json types a draw native's geometry `number` (was `int`).

- A revisioned input class for a host's frame camera, `CAMERA`
  (`PB_FX_READS_CAMERA`, C++ `petal::fx::ReadsCamera`), and a way to set a
  revisioned class's revision instead of bumping it:
  `Env::set_class_revision` / `pb_vm_set_class_revision` between runs,
  `PetalCxt::set_class_revision` / `pb_call_set_class_revision` in a call.
  A command that changes a revisioned class in its call is recorded with the
  change (`Dep::ClassChange`), and validation follows it, so a memoized scope
  that sets the camera and then reads it replays exactly when it starts from
  the same camera. See docs/dev/native-effects.md.

- **Breaking**, petal-ui (Rust API): the headless tooling moved out of
  `petal-ui` into a new crate, `core-libs/petal-ui-headless`, so a host links
  none of it. `petal_ui::{harness, scenario, drag_trace}` are now
  `petal_ui_headless::{harness, scenario, drag_trace}`, and the
  `petal-ui-run` / `petal-ui-propose-edit` binaries are that crate's.
  - Draining `ui/drag`'s drops is the host contract's and stays:
    `petal_ui::drag::{take_drops, DRAG_DROPS_CHANNEL}` (was
    `petal_ui::drag_trace::…`).
  - `petal_ui::panel_stubs` moved into Garden: `garden_script::headless::
    {register_panel_stubs, set_query_fixtures, parse_query_fixtures}`, and
    the interface constants are `garden_script::{GARDEN_INTERFACE,
    GARDEN_PACKAGE}`. The stubs now use Garden's own palette and manifest.
  - `Headless::panel_from_file_with_paths` is gone. A host's natives are a
    setup hook: `Headless::from_file_with_setup(path, w, h, paths, setup)`
    (and `Headless::with_setup` for source text), run before the script
    loads. `Headless::from_file_with_setup(…,
    garden_script::headless::register_panel_stubs)` is the old call.
  - `petal-ui-run` and `petal-ui-propose-edit` register petal-ui's natives
    only, so a script that does `import garden` no longer loads under them,
    and `--query-fixtures` is gone from them. `garden/garden-panel-run` ships
    `garden-panel-run` and `garden-panel-propose-edit`, the same CLIs with
    Garden's panel stubs and `--query-fixtures`; `tools/verify.ts`, the MCP
    `DragExplain` tool and `tools/oracle-external.ts` use it. The CLIs are
    library entry points (`petal_ui_headless::run_cli::main(name, host)`,
    `propose_edit_cli::main`) over a `CliHost`, for a host that wants its
    own build.
  - The C bridge's `pb_scenario` now uses `petal_ui_headless::scenario`
    (same format).

- petal-ui: the runtime keeps track of focus. `hit::roll` decides once a
  frame, before the script runs, who has the keyboard: the last
  `focus_request(id)`, then a press on a rect that declared `{text: true}`
  or `{focus: true}` (`interact(r, id, wants)`; every text field does). A
  press elsewhere takes the keyboard away, unless it lands on a higher
  layer. `shortcut("cmd+z")` fires only when the focused widget does not
  claim the chord: a text widget claims every key without Cmd/Ctrl and the
  editing chords, so plain-letter tools and Escape are quiet while the user
  types and Cmd+S is not. Also `shortcut(chord, id)`, `has_focus(id)`,
  `focus_owner()`, `Headless::focus()` and `focus::focus`. The threaded
  `fc` API keeps working: `focus_set` and `focus_clear` also make a request.
  `PRELUDE_LEVEL` is 12
  ([proposal](docs/proposals/input-dispatch.md), Phase 2).
- petal-ui: the runtime keeps the one open popover. `popover(id, anchor,
  items)` is a menu with no record to thread, opened by `popover_open(id)`;
  also `popover_close`, `popover_shown`, `popover_owner` and
  `Headless::popover()`. Escape or a press outside closes the open one
  before the frame runs, and that press reaches nothing underneath.
  Opening one closes any other. While one is open, `shortcut(chord)` is
  quiet, and the Escape that closed it is not also the app's.
  `context_menu` and `dropdown` run on it: the press that opens a menu can
  no longer close it, so a menu no longer skips its opening frame, and one
  re-shown every frame still takes input (Phase 3).

- `ui/drag`'s `between` and `vary` (D2 P2). `between(states)` slides the
  dragged element inside the hull of its positions in the states (a segment
  for two, a Delaunay triangulation for more) and blends every placed key —
  rects, numbers, colours — across them; `vary(state, paths, {bounds,
  constraint, sensitivity})` solves the numbers at `paths` each frame so the
  element follows the pointer, with the direct-manipulation solver (now
  generic over a `Lever` trait in `core/src/dm/lever.rs`). New core natives
  `drag_triangulate`, `drag_weights` and `drag_solve_step`. Examples:
  `examples/ui/d2-switch`, `d2-dial`, `d2-scheduler`.

- Declarative-dragging tooling (D2 P4): `ui/drag`'s `drag_debug(d)` overlay
  (drop zones, target table with distances, spec tree) and `drag_explain()`,
  switched by the host's debug key through the new `ui_debug(name)` native
  (F8 in petal-sdl, Cmd/Ctrl+Shift+G or `:DragDebug` in Garden,
  `--ui-debug drag` in `petal-ui-run`); scenario `drag: {target, to,
  frames}` sugar and `--drag-trace` / `--drag-trace-full` in `petal-ui-run`;
  the `DragExplain` MCP tool; and `petal::drop_edit`, which turns a drop on a
  top-level `let` literal into goal edits (`should_remove` /
  `should_insert` / `should_set_path`) that keep the file's comments. In
  Garden's drag mode a drag on a sketch's `ui/drag` draggable writes the drop
  into that literal.

- Multi-generator `for`: `for a in xs, b in ys do … end` is the nested
  loops in one header, the first generator outermost. In value position it
  collects one flat list in that order. Each generator may carry its own
  `key`, `state` in the body is keyed as in the nested loops, and `break` in
  the body is refused
  ([language-guide.md](docs/standard-docs/language-guide/control-flow.md#several-generators)).

- Builtins `get_in(value, path)` and `set_in(value, path, v)`, which read and
  replace a nested value with the path as data (`["meetings", 2, "room"]`).
  `set_in` is the expression form of `value.meetings[2].room = v`. An error
  names the step that failed
  ([language-guide.md](docs/standard-docs/language-guide/records.md#paths-as-data)).

- Builtins `remove_at(list, index)`, a new list without the element at
  `index` (negative counts from the end), and `replace(string, old, new)`,
  the string with every occurrence of `old` replaced. They stand in for the
  `filter(enumerate(…))` and `join(split(…))` patterns programs used instead.

- Implicit keys (L8 of the retained scene plan): a native call can read a
  key made from the call path it runs on, the one that keys `state`, plus
  its own call site (`PetalCxt::call_key`). It is the same every frame and
  across reloads that keep the call path, one per loop iteration, follows
  the item under `for … key`, and is absent in a `map`/`forEach` callback.
  A host can reconcile a declaration the script gave no id by it
  (`body({shape: "box"})` instead of `body("crate{i}", …)`). Memo replays
  keep the keys; a re-issued command gets the key it was recorded with.
  C bridge: `pb_call_key` (`petal::Call::key()`) and `PB_FX_KEYED` on an
  emitter, which puts the key first in the payload
  ([retained-scene-output.md](docs/dev/retained-scene-output.md#l8-implicit-keys-and-keyed-loops-as-built-b5)).

- Record templates (L6 of the retained scene plan): a record literal whose
  fields are mostly static (`{shape: "box", size: 2.0, pos: p}`) is
  compiled to a template plus holes, and each record it builds carries a
  template id naming its static part, stable across frames, reloads and
  processes. Scripts cannot tell; `Env::set_record_templates(false)` /
  `PETAL_RECORD_TEMPLATES=0` turns it off. C bridge: `pb_value::tmpl`
  (`pb_template`), a template's static fields decoded once per VM,
  `pb_snapshot_update_record` (only the holes compared) and
  `pb_vm_set_record_templates`. `pb_value` grew by one pointer: rebuild
  hosts against the new header
  ([retained-scene-output.md](docs/dev/retained-scene-output.md#l6-binding-time-split-of-option-records-as-built-b4)).

- Dependency classes (L5 of the retained scene plan): every term and
  function of a program gets a mask of what it can depend on (`CLOCK`,
  `INPUT`, `VIEWPORT`, `HOST_DATA`, the new `PHYSICS` and `NET`, `STATE`,
  `MODULE_VAR`, …) and of what every call does (`EFFECT`, `COMMAND`,
  `EMIT`, `DECLARE`, `TICKS`). Memoization uses them at compile time: a
  helper with an effect on every call, or one that reads a clock on every
  call outside a recording scope, is not recorded; a call with static
  arguments is not compared, and a constant one is not checked at all.
  `petal show-static --deps` and the opt-in lint rule `never-replays` say
  which helpers never replay and why, down to the native
  ([retained-scene-output.md](docs/dev/retained-scene-output.md#l5-dependency-classes-and-effect-kinds-as-built-b3)).

- Native rows can say `declares` (a keyed declaration, replayed as an
  emit), `command` (a one-shot call re-issued when a memoized scope
  replays) and `ticks` (a read whose answer changes every run), and read the
  revisioned classes `PHYSICS` and `NET` (`NativeEffects::query`), validated
  by their own revisions (`Env::note_class_changed`). petal-ui's `time` and
  `frame_count` tick. C bridge: `PB_FX_DECLARE`, `PB_FX_COMMAND`,
  `PB_FX_TICKS`, `PB_FX_READS_PHYSICS`, `PB_FX_READS_NET`,
  `pb_vm_register_emitter_fx`, `pb_vm_note_host_data_changed`,
  `pb_vm_note_class_changed`, `pb_vm_dep_classes_report`
  ([native-effects.md](docs/dev/native-effects.md#the-four-kinds-of-engine-native)).

- C bridge: option plans (`pb_plan`, `petal::Plan`) read a native's
  options record by position, checking its field names once per record
  shape; a decoded `PB_MAP` now carries its shape id in `integer`
  (`Value::shape()`), and a `PB_HANDLE` its class index in `number`.
  Snapshots (`pb_snapshot`, `petal::Snapshot`) say which options of a keyed
  declaration changed since last frame. Decoding copies a
  shape's keys once rather than per record, and records a host builds with
  the same keys share one shape. In `examples/scene_frame.cpp` the host's
  option reads fall from about 405 to 165 µs a frame
  ([embedding-c.md](docs/usage/embedding-c.md#options-records-read-by-position-with-a-plan)).

- An import path may be a quoted string, so a module whose file or directory
  name is not an identifier can be imported: `import "./my-lib" as lib`,
  `import "../shared-utils/rng"`, `import "kit/extra-bits": knob`. A plain
  import of a path whose last segment is not a name needs an `as`. `petal
  fmt`, `petal fix-imports`, the LSP and the tree-sitter grammar all handle
  the quoted form ([Quoted paths](docs/standard-docs/modules/importing.md#quoted-paths)).

- petal-sdl: `events::ResizeWatch` calls back on each window size change
  from inside SDL, so a host can paint while macOS holds the main loop for a
  live resize. It reads raw events, unlike rust-sdl2's
  `EventSubsystem::add_event_watch`, which frees a dropped file's name that
  the main loop then reads again.

- Docs: `assert` is how a program states a constraint between literals for
  direct manipulation (`assert(x1 >= x0)` keeps a drag from inverting a
  patrol), with an example
  ([Constraints between literals](docs/features/direct-manipulation.md#constraints-between-literals-assert)).

- `petal propose-edit` says why a step was rejected: a speculative run that
  raises an error (a failing `assert`, usually) is not taken, and the
  alternative now lists it, `rejected: assertion failed at level.ptl:41
  (x1 >= x0) · 3 runs, first at ...`; an unverified one's description ends
  in `rejected beyond it: ...`. `--json` adds `rejections` to each
  alternative and `rejected_runs` / `rejections` to `diagnostics`
  ([CLI.md](docs/CLI.md#propose-edit--propose-source-edits-that-change-an-emitted-value)).

- `petal propose-edit` range goals: `--at-most V`, `--at-least V` and
  `--within LO..HI` beside `--to`/`--by` (one per goal; `at_most`,
  `at_least` and `within: [lo, hi]` in a JSON request, so petal-ui hosts and
  `pb_vm_propose_edit` take them too; `DmGoal::at_most`/`at_least`/`between`
  and `GoalTarget::Range` in the API). A range holds anywhere inside its
  bounds: one that already holds at the baseline asks for no edit (alone,
  `the goal already holds at the baseline (coins[0].y = 2.5 ≤ 3)`); one that
  does not is solved to one tolerance inside the bound it is past and
  verified against the bound; one that holds but that the step would break
  joins the step and is kept inside. Descriptions say
  `coins[0].y ≤ 3 (was 3.4, now 3)`. `--json` goals gain `at_most`,
  `at_least`, `within` and `holds_at_baseline`; a range goal's `target` is
  `null` and its `misses` is the distance outside it
  ([CLI reference](docs/CLI.md#propose-edit--propose-source-edits-that-change-an-emitted-value)).

- Direct manipulation for embedders: `petal::cli::dm_v2::propose_json` runs
  `propose-edit` on a host's own `Env` (its natives registered, its frame
  as the checkpoint) from a JSON request with the CLI flags' fields
  (`channel`, `emit`, `native_arg`/`arg`/`value`, `field`, `to`/`by`,
  `allow`/`deny`, `tol`, `pick`, `apply`, `explain`, …) and answers with
  the `propose-edit --json` document; `opts_from_json` reads the request and
  `propose_with_natives` loads a script with a host's natives first
  ([Direct manipulation](docs/usage/ffi.md#direct-manipulation)).

- `petal-ui-propose-edit` (in petal-ui): `petal propose-edit` for scripts
  that `import ui`, which the core CLI cannot load. It runs the app
  headlessly for `--frames N` frames and drags from there; draw calls are
  the `draw_commands` channel, listed by `--trace-emits`
  ([Scripts that draw with `ui`](docs/features/direct-manipulation.md#scripts-that-draw-with-ui)).

- `petal propose-edit --collateral CHANNEL=W[,CHANNEL=W...]` (JSON request
  `"collateral": {"solid": 10, "coin": 1}`): weigh what else moves per
  output channel, so "platforms matter more than coins" no longer needs a
  pin on every platform. A weight above 1 is charged uncompressed (weight 100
  costs ten times weight 10), below 1 discounts the channel, and the solver
  steers away from heavy channels. The report echoes `collateral_weights`
  and each collateral item's `weight`
  ([CLI](docs/CLI.md#propose-edit--propose-source-edits-that-change-an-emitted-value)).

- `petal propose-edit --max-wall SECONDS`: the session's wall-clock budget,
  which was fixed at 5 s (still the default; `max_wall` in a JSON request).
  The report says which budget ended the session: the text header ends in
  `stopped: run budget (…)`, `stopped: wall clock (…)` or `converged within
  budget`, and `--json` has `diagnostics.stopped_by` (`"runs"`, `"wall"`,
  `"converged"`) with the `max_runs` and `max_wall_ms` it ran with.

- `propose-edit` selectors for one literal: `--allow at:FILE:LINE:COL`
  (1-based, any column inside the literal; `FILE` is a path suffix such as
  `core/level.ptl`, or leave it out for the entry file) and `--allow term:N`
  (the `term` id the `--json` report gives each candidate and change). Level
  data no longer needs a `tunable` marker just to be chosen; `--deny` takes
  them too.

- `propose-edit` names where each literal sits: the call argument
  (`thorns(x:)`, by parameter name), the record field (`spawn(cfg:).speed`)
  or the list element under its binding (`rows[3].x`), in the text output
  (`core/level.ptl:41 rows[3].x: 40 -> 43`, paths now relative to the working
  directory), the `--explain` candidate table, and a new `site` field on each
  `--json` change and candidate.

- `propose-edit --apply` without `--pick` applies the only verified
  alternative when the others are unverified (it needed `--pick` whenever
  there was more than one), and says which it applied: `Applied alternative
  2, the only verified one, (set `y` to 23.0 (line 3)) to sketch.ptl.`;
  `--json`'s `applied` gains `picked_by` and `description`. Several verified
  alternatives still need `--pick`.

- `petal propose-edit --frames N` runs `N` frames for real first (`state`
  carrying, as `run --runs` does) and solves frame `N + 1` against the state
  they left, frozen, so a goal can address a value that lives in state or an
  emit that only appears after a few frames. The report echoes `frames`
  (`--json`'s new top-level key; `petal-ui-propose-edit` fills it too).

- C bridge: `pb_vm_propose_edit(vm, request_json, &response_json)` (and
  `petal::Vm::propose_edit` in C++) runs direct manipulation on the host's
  VM with its registered natives, from the frame after the last run;
  `PB_FX_EFFECT` natives without `PB_FX_CONTAINED` are not called by the
  speculative runs ([Direct manipulation](docs/usage/ffi.md#direct-manipulation)).

### Changed

- `Value` is 16 bytes, down from 24, so every list element, record field,
  `map` entry, register and closure capture takes a third less memory (a
  million-int list: 24 MB → 16 MB). `vec2` and dual numbers are now small
  immutable heap objects like `vec3`, and an enum variant's tag is a 4-byte
  index of its (permanently interned) name. Scripts see no difference except
  that `frozen(v)` is true for a vec2 or dual number that `freeze` reached.
  **Embedders**: `Value::Vec2(x, y)` / `Value::Dual { value, derivative }` are
  now `Value::Vec2(Vec2Id)` / `Value::Dual(DualId)` (read with
  `heap.get_vec2` / `heap.get_dual`, build with `heap.vec2_value` /
  `heap.dual_value` or `PetalCxt::push_vec2` / `push_dual`); an
  `EnumVariant`'s `tag` is an `EnumTag` (`heap.tag_str(tag)`,
  `heap.enum_tag_str(name)`); `Value::is_truthy`, `as_f64` and `derivative`
  are replaced by `heap.truthy(v)`, `heap.num_f64(v)` and
  `heap.derivative_of(v)`, and `value::as_num` takes the heap.
- Strings store their text once: short text (up to 22 bytes) sits in the heap
  slot with no allocation, and the intern table no longer keeps a second copy.
  A million short strings: 213 MB → 83 MB.
- `set xs = append(xs, f(x))` on a `var` that no closure captures (and that is
  not a `state var`) updates the list in place whatever `f` is. It copied the
  whole list on every append before, unless `f` was a trivial builtin: 200,000
  appends of `str(i)` took 142 s and now take 0.16 s.

- `petal check` is gone: its compile check is now the first stage of
  `petal lint`, which then runs the lint rules. `petal lint` walks the current
  directory (or the given paths) by default, checking every program and
  skipping the check of a module another linted file imports (its findings
  come through the importer); `--single-file <file>` lints exactly one file
  as its own program, as `petal check <file>` did. `--strict`, `--lenient`,
  `--ir` and `--error-format` moved over. Exit status: 1 on a program that
  does not compile or lower, or has a check error; warnings and rule findings
  now pass unless `--strict` (rule findings used to fail `lint`). `--json`
  is one object per file — `{ok, warnings, findings, requires?}` — or
  `{ok, files: [...]}` over a walk, replacing `lint`'s flat array.
  `--rules-include=` (empty) runs the compile check alone. The MCP tool
  `CheckSnippet` is now `LintSnippet`
  ([`lint`](docs/CLI.md#lint--check-programs-without-running-them)).

- A loose file (one in no package) is the module `./level`, not `level`: its
  name is its path from the entry file written as a relative import. A loose
  file named like a package (`color.ptl` beside `import ui`, which loads the
  bundled `color`) used to stop the program with "two different sources are
  both the module 'color'", and `fix-imports` took a loose `noise.ptl` for
  the `noise` package. **Breaking for hosts and saved state:** names
  qualified by a loose module change (`level::x` is `./level::x` in
  `--term`, `call_function` and state dumps), and `state` saved for a loose
  module by an older build is not restored. Error messages still name the
  file (`level.ptl`), and the qualifier a file binds (`level.spawn()`) is
  unchanged ([Module identity](docs/standard-docs/modules/importing.md#module-identity)).

- petal-sdl internals: `renderer.rs` is split into
  `renderer/{raster,text,surface_fx}.rs`; `run_game` and `run_agent` share
  window setup, reload polling and the frame body. Removed unused public
  items: `input::poll_sdl_events`, `impl TextTarget for Window`, and
  `GameConfig::{agent, headless}`.

- DM v2 internals: `dm_v2/api.rs` is split into
  `api/{request,response,literal,report,rejection,v1_bridge}.rs` (public
  paths unchanged); each `Alternative` carries `misses`, which the CLI no
  longer re-derives; dead helpers (`rank::collateral_shapes`,
  `Jacobian::column`) are gone.

- `petal propose-edit` rounds an answer that stops short of the goal (an
  `assert` in the way, a range, the budget): the value where the solve
  stopped prints as `3.55`, not `3.5546874999999756`. It takes the nicest
  value (an int stays an int; the literal's own decimals, a `tunable` step,
  then the fewest decimals) that a run confirms is no further from the goal
  than one `--tol`.

- A `-` directly followed by a number in negation position is now part of the
  number: `-3` parses as the literal `-3`, not a negation of `3`. Postfix
  operators therefore apply to the signed number: `-3.abs()` is `(-3).abs()`
  (`3`), where it used to be `-(3.abs())` (`-3`). Negating anything else is
  unchanged (`-v.x` is still `-(v.x)`). Every negative literal is now one
  constant, so a hot reload or `set_config_value` takes a value across zero
  without a recompile in any `let`, not only in a `config let`
  ([Negative numbers](docs/features/hot-reload.md#negative-numbers),
  [Unary minus](docs/standard-docs/syntax/commas.md#unary-minus)).

### Fixed

- **A text area's caret no longer snaps back over a trailing space.**
  `text_wrap_rows` trimmed the trailing blanks off every row, including a
  paragraph's last row, so after typing `"one "` the caret was drawn after
  `one`, and End or a click past the row landed before the space. A
  paragraph's last row now runs to its end, trailing blanks included (a line
  of blanks alone is a row of them). Blanks at a soft break are still
  dropped, and plain `text_wrap` still trims. `wrap_rows_reference` follows.
- **A quoted attribute interpolates.** `id="{id}_box"` is
  `id={"{id}_box"}`, as `"…{x}…"` is everywhere else; it was
  `Expected string or {expr} for attribute value, got InterpStart`. A `>` or
  `/>` in the hole (`k="{n > 1}"`) no longer ends the open tag. A quoted
  value with no hole is still a literal, and so still a static value.

- **Bare text in an element inside a `{…}` hole.** An element nested in a
  hole lexes its children as element content, as it does at the top level
  or in a `fn` body. `{pb("Go", <text>G</text>)}`,
  `{for x in xs do <text>Item {x}</text> end}` and an element in an
  attribute hole (`k={<b>text</b>}`) parse. Before, the text was lexed as
  code and failed with `Unexpected token in JSX children` (or
  `Unexpected character` for text starting with a non-ASCII character).

- **A line break after `(` or after a record field's `:`.** Line breaks
  inside brackets are free, as
  [Line continuation](docs/standard-docs/syntax/line-continuation.md) says: a grouping
  paren's expression and a record field's value (also `[key]: value`) may
  start on the next line. `let a = (⏎  <text>hi</text>⏎)` and
  `{x:⏎  1}` were parse errors. `let a =` followed by a line break is still
  one.

- **Programs as documents: a package's text and a tidied float child.**
  `SetText` on a `<text>` written in a package with child elements (or not
  an element literal) is `Refused` as another file's again, not left
  `Unresolved` with the package's line and span. The tidy write-out keeps an
  element's float child as a float (`{2.0}` is shown as "2.0", `{2}` as
  "2"); its props are still tidied.

- **Programs as documents: structural edits on items a `++` of lists and
  loops build.** An element bound to a name and read by one entry of one
  list literal is that entry (`clip` in `[clip] ++ lines ++ [count]`), so
  remove, duplicate and move work on it. A `for i in range(0, len(words))`
  loop's elements are `words`' items. A loop written as an entry of a list
  literal moves as one entry: a literal slide moves before or after all the
  loop's slides, and only a position between them is refused.
  `Template::Value` is laid out like the multi-line entry before it.
  `SetText` reads a `{"…"}` string among text and `<br />`s as text.

- **Programs as documents: `SetText` with line breaks, and through a
  package helper's hole.** `<br />` children are part of an element's text
  (`text_of` reads `\n` for each), and a `\n` in the new text writes
  `<br />` between the lines (through a `{…}` hole, a `\n` in the string).
  A hole in an element a package builds (`<text>{title}</text>` in
  `title_slide`) is followed to the document's string argument or data
  entry, a `for` loop's included, instead of refusing because the element
  literal is in the package.

- **Programs as documents: named arguments, bare attributes, and the
  override hook for a helper used once.** `provenance::trace_value` follows a
  parameter with a default to the argument its call passes (by name or
  position), not stopping at the `p#given` branch, so the resolver edits
  `subtitle: "World"` on a package helper's call. Setting a bare attribute
  (`<text box_lines>`) writes `box_lines={false}` in its place instead of
  the value over its name. Before refusing, an output a call in the
  document made asks the host's `OverrideHook` for a verified override on
  that call.

- **A wasm build's embedded sources keep their `@doc` examples.** The
  comment stripping applied to the bundled `.ptl` files blanked every line
  starting with `# `, including the lines of a `"""` raw string, so a
  `@doc(example: """…""")` lost its comments (and the strings' trailing
  whitespace) in the browser. Lines inside, opening or closing a raw string
  are now kept verbatim.

- **No value an edit writes can spell code.** A `StaticValue` rendered its
  call function, variant names, element tag and attribute names as
  written, so `StaticValue::Call { function: "(launch()) + f" }` given to a
  goal, to `literal_edit` or inside a `StaticExpr` was written as code.
  `static_expr::check_value` (used by `StaticExpr::check`, every
  `literal_edit` value edit and every goal) now refuses a function that is
  not a member path of identifiers, a variant, tag or attribute name that
  is not one, and a NaN or infinite float (which rendered as the names
  `NaN` and `inf`). The binding name of `should_set_value` /
  `should_set_value_expr` and the function of `should_call` are checked
  too (a name `x = 1\nlaunch()\nlet y` was written into the source).
- An edit path's `["key"]` step reads `\n` and `\t` as the newline and
  tab a quoted record key writes, so such a key's path finds it.
- programs-as-documents: a reference (`Intent::SetFieldExpr`) whose name
  is bound differently where it is written (a helper's parameter `tok`
  shadowing the document's `tok`) is refused, where it was written and
  read the parameter. When the expression has a value at the end of the
  document, every value it has at the site must be that one.
- `petal suggest` spells an imported module's class or enum the way the file
  writes it: `k: lv.Kind?` under `import ./level as lv`, where it printed the
  identity `./level::Kind?`, which is not valid in an annotation (and which
  `--apply` then dropped). A type the file cannot name is not suggested.
- `petal suggest --only types` no longer suggests a return type when the
  body returns a value it cannot type: `fn lookup(k)` returning `found` or
  `nil` was offered `-> nil`, which turns the implicit return off and makes
  it return nil always. `--verify` did not catch it.
- Memo: a probe whose answer is large (a `text_wrap_rows` of a document)
  validated against the 512-node argument budget, failed every frame and
  re-ran its scope; a 100k-character `text_area` was 7× slower with the memo
  on. Probes now compare under `PROBE_COMPARE_BUDGET`.
- `test/ui-golden/index.json` re-baselined (70 stale hashes, 37 apps with no
  entry).

- petal-ui: a press that a modal swallowed (the press that closes a menu)
  no longer becomes a click on the button under the menu once the menu is
  gone. The press frame's own rows join the press snapshot only at or
  above the layer that held the press.
- Of overlapping rects on one layer, only the one in front (registered
  last) is hot, is `down` and gets the `click`. They were all hot, so a
  button drawn over a list row clicked the row too. `hit::pointer_owner`
  and `Headless::pointer_owner` say which rect has the pointer.
- A function with default parameters wins every argument count it takes
  when it joins an imported overload set. Only its full count replaced the
  import's, so the kit's `dropdown(r, label, id, opts = {})` lost
  3-argument calls to `ui`'s `dropdown(r, options, current)`. That opened
  a downstream design editor's View menu on every frame and swallowed every click. Two
  plain imports whose counts overlap through a default are now ambiguous,
  as an exact clash was.

- A variant of a file's own overload set that calls its own name (the
  3-argument form forwarding to the 4-argument one) reaches the file's set
  even when an import binds the name too. It reached the import's: bloom's
  `dropdown(r, label, items)` called `ui`'s 4-argument `dropdown` and failed
  with "index_of() on string expects a string". The file's set still joins
  the imported one, so an arity only the import defines stays callable
  ([Sets merge across modules](docs/standard-docs/syntax/function-overloading.md#sets-merge-across-modules)).
- `shadows-builtin` counts only what the imported module exports: a plain
  `import ui` no longer reports a file's own `fn place` or `fn draggable`
  as taking the place of `ui/drag`'s, which `ui` does not re-export.
- The warning on a call through a merged overload set (`score` exported by
  two plain imports with different parameter counts) names the module whose
  set the call reaches, and the qualifier this file binds for it
  (`lv.score` under `import ./level as lv`). It used to suggest the first
  module imported whatever the call's argument count, and it was also printed
  next to the arity error for a count no set takes.

- An ambiguous name reached through a facade (two `pub import`s offering
  `shared`) is reported in terms the using file can act on: it names the
  facade and spells an import of one original module from that file
  (`import ../kit/button: shared`). It used to suggest qualifiers that are
  bound only inside the facade.

- An `import` inside a function, a block or a test is an error. It used to
  be ignored without a word: nothing loaded, nothing bound, and a missing
  path never reported.

- A package nested inside another (its own `petal.toml` below the outer
  package's module directory) is no longer reachable through the outer one:
  `import proj/inner/x` is an error that says to list `inner` as a
  dependency. It used to load the file as a module of `proj`, and as a second
  module when the same file was also imported another way
  ([packages.md](docs/standard-docs/modules/index.md)).

- An error inside an imported module names the entry file in its trace
  frames even when every call was made from the entry file. A bare
  `[line 2, column 12]` under `[m.ptl line 2, …]` read as the module's line.

- A slip after an import path gets an error that names the fix, not one
  about the next statement: `import ./my-mod` says to quote the name,
  `import ui.hud` says to use `/`, `import ./level.ptl` says to drop the
  extension, and `import m: v as w` says a selective import cannot rename.
  An import now ends at the end of its line (or a `;`).

- A state dump lists its variables by name again. Since records started
  keeping their key order in JSON, `Env::get_state_json` (behind
  `--dump-state`, `pb_vm_state_json` and the debug protocol) wrote top-level
  state in hash order, different from run to run. A record's own keys still
  come out in written order.

- Records keep their key order when they cross into JSON. `value_to_json`
  (what a host reads natives' arguments, element `props` and state dumps
  through), `json_stringify` and `json_parse` used to sort keys, so
  `{x, y, w, h}` reached a host as `{h, w, x, y}`, and a host that writes
  values back to source reordered the user's file. Core now turns on
  serde_json's `preserve_order`. Output that showed sorted keys now shows
  them in written order.

- `petal lint --fix` no longer rewrites a `state(key)` into a `memo` that
  changes what the program does. A `memo` is shared by every caller with an
  equal key and recomputed after a reload, so the old fix turned
  `state(k) v = k * scale` into a value every caller shares, and
  `state(id) tint = random(0.0, 1.0)` into one redrawn on each reload. The
  `state-key-deprecated` fix now applies only to an initializer that is
  plainly built from its key (no calls, no `get`, no other names). Every
  other site is reported without a fix
  ([Removed: `state(key)`](docs/standard-docs/language-guide/inline-state.md#removed-statekey)).

- petal-ui: `FrameCore` no longer panics on `wasm32-unknown-unknown`. It
  started on the wall clock (`Instant::now()`, which has no clock to read
  there); a web build now starts virtual and the host sets `time()` each
  frame. This is what lets Garden's panel host run in the browser
  (`garden/garden-web`, behind petal-lang.org's direct manipulation gallery).

- petal-sdl: windows hear about resizes again under sdl2-compat (Homebrew's
  `sdl2`, on SDL3). `input::suppress_untranslated_events` disabled the SDL3
  window events that sdl2-compat builds every `SDL_WINDOWEVENT` from, so a
  resizable window never learned its new size. It is replaced by
  `events::next_event` / `events::poll_iter`, which skip those ids while
  polling instead; `poll_sdl_events` uses them.

- A value reassigned in a nested branch (an `elsif` arm, an `if` inside an
  `if`/`else` arm or a `match` arm, a loop inside an arm) is now visible to
  the dataflow graph. The program always ran correctly, but the IR joined
  the arm's entry value instead of the nested branch's, so `petal
  propose-edit` failed with "nothing can move the goals" and `petal explain`
  / `petal graph --slice` stopped short of the nested assignment.
- Direct manipulation v2: adding a pin (`--by 0`) to a request no longer
  hides the single-literal or tuple answers it had. With three goals that one
  literal could do, a fourth goal pinning a platform left only a
  least-squares mix of several literals; tuple sizes now count only the goals
  that move, and single literals are tried at any number of goals.
- Direct manipulation v2: collateral now reads numbers inside containers (a
  list of records, a record inside a record), so an edit that also moves,
  say, a row of icons emitted as a list is no longer reported as "moves
  nothing else" and ranked first. Each collateral item names the number that
  moved most (`lives[0].2.x`), in the description, the text output and new
  `--json` fields (`emit`, `arg`, `path`, `moved`, `label`)
  ([CLI](docs/CLI.md#propose-edit--propose-source-edits-that-change-an-emitted-value)).
- Direct manipulation v2: on a program with many literals in reach of the
  goal (a whole level laid out piece after piece), screening no longer spends
  the run budget before reaching the literal that matters. A field-sensitive
  reach measures the literals the goal's own fields depend on first, knobs
  that only other fields read wait, a `--by 0` goal (one that holds its value)
  no longer makes every literal that moves it look like an answer, and a
  column that measures zero gives its place to the next candidate. The
  `--json` candidates gain `focus`
  ([CLI](docs/CLI.md#propose-edit--propose-source-edits-that-change-an-emitted-value)).

## 0.1.0 - 2026-10-23

What the first release contains, written from the git history (January to
October 2026). The "Changed" section lists the breaking changes made along the
way, for code written against an earlier checkout.

### Language

- Block syntax with keywords and `end` (`fn … end`, `if … then … end`,
  `for … do … end`, `match`), optional semicolons, string interpolation
  (`"hello {name}"`), and triple-quoted raw strings.
- Bindings: `let` for dataflow values, `var` for a mutable slot (written with
  `set`, read with `get`), and `state` for values kept across runs and hot
  reloads.
- `const NAME = expr` is a `let` whose value must be static: a function of
  the source text alone, depending on no `state`, no `var`, no dynamic native
  and no function that reads or prints. A `const` that is not is a compile
  error carrying the chain of reasons (`A calls build`, `build calls print`),
  which `petal check` fails on and `petal run` refuses to start with. It is
  top level only, never assigned, holds data rather than a function, exports
  as `pub const`, and is otherwise evaluated, hoisted and hot-reloaded as the
  `let` it is. Whether a host's native is constant is the host's to say, so
  `petal check` and the language server report nothing for a `const` built
  from natives they do not have, and its host reports the error on load. See
  [Constants](docs/standard-docs/language-guide/variables.md#const--a-value-that-must-be-constant).
- `f(...args)` calls a function with arguments that are data: a list
  supplies them by position, a record by parameter name, after any positional
  arguments written first (`f(a, ...rest)`). Defaults are honoured, and an
  unknown name, a missing required parameter or a parameter given twice is
  the error the written call would give. Functions, closures, overload sets,
  module members, constructors, methods and builtins (by their declared
  parameter names) all take one. With `fn_info`, a table of functions is
  callable from data with each one declared once. See
  [Calling with a list or record of arguments](docs/standard-docs/language-guide/functions.md#calling-with-a-list-or-record-of-arguments).
- Computed record keys: `{[expr]: value}` names a field by a string that is
  computed, among the other fields and under the same override rule. See
  [Computed keys](docs/standard-docs/language-guide/records.md#computed-keys).
- A `map` type: `Map()` / `Map(pairs)` builds a lookup table keyed by any
  value — numbers, strings, lists, records, maps, enum variants — compared by
  content with the rule `==` uses, so a rebuilt `[1, 2]` finds the entry
  stored under another, and `2` and `2.0` are one key. `m[k]` reads (`nil`
  when absent), `m[k] = v` and `set m[k] = v` write (in place, as for a list),
  and `len`, `keys`, `values`, `contains` (by key), `remove`, the new
  `entries` and `for k in m` take one, in insertion order. Functions, pending
  values and NaN are rejected as keys. `type()` and the annotation are
  `map`; JSON and state storage carry it as a tagged `{"type": "map",
  "entries": [[k, v], …]}`, read back as a map. The C bridge decodes it as
  `PB_DICT` and builds one with `pb_builder_begin_dict`. See
  [Maps](docs/standard-docs/language-guide/maps.md#maps).
- `state` slots are keyed by the call path that reaches them, so two calls to
  the same function keep separate state. Loops get per-iteration state, with
  optional explicit keys.
- `memo(key) name = init` caches a pure result per key value: the
  initializer runs only on a miss, and every caller asking for an equal key
  (lists and records compare by content) shares the entry, whatever its call
  path. The binding cannot be reassigned. An entry is a cache, not state: it
  is dropped after a run that does not touch it, left out of host state
  dumps, `--state-storage` and snapshots, and cleared by a reload that
  changes the program. A key or value that holds a pending value is
  computed and never cached, and a value that holds a `var` cell (a closure
  over a local `var`) is a runtime error. `memo` is now a keyword. See
  [Cached results: `memo`](docs/standard-docs/language-guide/memo.md).
- Value semantics: lists, records and arrays are immutable values. Appending,
  index assignment and field assignment produce a new value, and the compiler
  mutates in place where it can prove the old value is dead.
- Functions: multi-arity overloading, default parameter values, named call
  arguments (for user functions, builtins and host natives), argless
  `fn … end` lambdas, the `@` in-out argument (`f(@x)` means `x = f(x)`), and
  `-> nil` to turn off a function's implicit return.
- Operators: the pipe `|>`, method call syntax `obj.method(args)`, `++` for
  concatenation, compound assignment (`+=`, `-=`, `*=`, `/=`, `%=`, `++=`,
  `??=`), the coalescing `??`, optional chaining `?.`, and scalar-over-list
  broadcasting for `+ - * /`.
- `for` loops are expressions that collect their body's values.
  `for x in range(a, b)` runs without allocating the range.
- Enums and pattern matching, records with spread syntax, and classes with
  user-defined methods (plus a built-in `Rect`).
- Enum variants are members of their enum (`Color.red`,
  `Color.custom(1, 2, 3)`, `when Color.red ->`), may carry payload fields and
  `key: expr` constant data (`park(shape: "area")`, read as `k.shape`), and
  answer `k.name`, `type(k)`, `Kind.all` and `Kind.from("park")`.
- An enum's name is the type of its variants. `fn f(k: Kind) -> Kind` is
  checked like a class-typed signature: `petal check` warns when another
  enum's variant, or a value that is no variant, reaches the slot, and when
  a field is read that no variant of the enum has (`k.shap`,
  `Kind.park.colour`).
- `match` is the control-flow statement as well as an expression: an arm's
  body after `->` is a statement list (to the next `when` or the match's
  `end`), `when a | b ->` matches either alternative, a match over the
  variants of one enum must cover them all or it does not compile, and
  `petal check` warns about an arm that can never run.
- Optional type annotations on `let`, `state`, parameters and return values,
  including `num` (int or float). Programs can be typed, untyped or mixed.
- Native value types for creative coding: `vec2`, `vec3`, colors, and a flat
  unboxed `f64_array`.
- Pending values: a value that is not ready yet (a fetch, a resource) flows
  through operators, conditions, loops and `match` without special handling.
- JSX-like element syntax for hosts that render a tree.
- Modules: a plain `import m` binds every export of the module bare and the
  qualifier `m` (`import m as x` renames it); `import m: a, b` binds only
  those names. Import paths are relative to the importing file (`./level`,
  `../shared/rng`) or start with a package name (`bloom/menu`); `pub` makes
  a symbol visible to importers, `pub import m` re-exports a module's
  surface, and a `petal.toml` makes a directory a package. A module's
  identity is canonical, so one file reached by two spellings is one module.
- Projects and packages: a `petal.toml` names a package, its
  `[dependencies]` (path or git; the key is the import name) and the host
  interfaces it `[requires]`. Every command and the language server find the
  nearest one from the file they are given. See
  [docs/standard-docs/packages.md](docs/standard-docs/modules/index.md).
- A bare name is resolved in tiers: a declaration in the file, a selective
  import, a plain import, the core builtins and `std`. Two plain imports offering the same
  name are an error only where the name is used bare; qualified access
  always works.
- `test "name" do … end` declares a test at the top level of any file. The
  body is a function body that nothing calls in an ordinary run; `petal test`
  and a host's test runner find the blocks and run them. `test` is a keyword
  only in that position (the start of a top-level statement, before a
  string), so existing uses of the name are unaffected. `petal fmt`, `check`,
  `lint` and the language server read the body as the function it is, and
  the tree-sitter grammar and the vim syntax know the form. See
  [docs/standard-docs/testing.md](docs/standard-docs/testing.md).
- Keyed loops: `for t in tasks key t.id do` keys each iteration's `state`
  (and the state of everything the body calls) by the key's value instead of
  by position, so it follows the item through a reorder, an insert ahead of
  it or a removal before it, and a removed item's slots are dropped like any
  slot a run does not reach. The key is relative to the loop at its call
  path, so a function running a keyed loop and called twice still holds two
  sets of slots. Keys compare as Map keys do, a duplicate within one run of
  the loop is a runtime error, and `while` has no key. `key` is a keyword only
  in that position. A memoized row keeps replaying after its list reorders,
  and a state dump names a keyed slot by its value (`[key=7]/row/open`). See
  [Keyed loops](docs/standard-docs/language-guide/inline-state.md#loops).
- JSX-like elements: an open tag can put its attributes on separate lines
  (and `petal fmt` indents them a step under the `<`), a bare attribute is
  `true` (`<video muted />`), and an attribute name can be a keyword, as a
  record key can (`<video in={2.0} />`). See
  [JSX-like Elements](docs/standard-docs/language-guide/elements.md#jsx-like-elements).

### Runtime

- `[1] + [2]` still errors, and the message now says to use `++` to
  concatenate lists, as the one for two strings does.
- A bytecode VM is the only execution engine. It has a frame pool, copy
  propagation, record shapes with an inline cache for field reads, and a
  straight-line fast path for the hot instructions.
- A `match` on string literals, int literals or enum variants is entered
  through a jump table, so its cost does not grow with the number of arms
  (a 40-arm match in a loop runs about five times faster).
- Calls of the trivial builtins `float`, `int`, `min`, `max`, `clamp`,
  `abs`, `floor`, `len` and `type` no longer go through the native call
  path: the VM computes them inline, for about 1 to 5 ns where a call was
  50 ns (`float(i)` in a loop of a million went from 66 ms to 19 ms). The
  results, errors and profile attribution are unchanged, and a user or host
  function of the same name is still what gets called. One of them inside a
  written value (`set xs = append(xs, float(i))`) no longer makes the write
  copy its list. Every other native call is about 7 ns cheaper, having lost
  an allocation. `--policy fast-intrinsics` runs with the inline forms off.
  See [Inline builtins](docs/dev/performance.md#inline-builtins).
- Reading an enum variant's constant data costs about what a record field
  read costs: `k.code` went from 51 ns to 3.5 ns over an empty loop and
  `K.v.code` from 71 ns to 6.6 ns, against 1.7 ns for a record field. Each
  declared variant has a slot in a table the running stack keeps, found by
  the variant tag's id, so a read no longer splits and hashes the tag.
  `Kind.all` is one list per stack and no longer allocates per read (228 ns
  to 19 ns for an eight-variant enum), and declaring an enum's data costs a
  run about 40% less (150 ns to 93 ns per variant). Nothing changes for a
  program: the list cannot be written through, a variable that starts as
  `Kind.all` and is rewritten in a loop gets its own copy at the read and
  is then updated in place as before, and a variant a host built or one
  kept in `state` across an edit reads as before. See
  [docs/dev/performance.md](docs/dev/performance.md#enum-data-reads).
- A `state` declaration that finds its slot costs about 40% less at the top
  level (74 ns to 44 ns) and 30% less inside a function (214 ns to 149 ns):
  the state table and the per-run set of touched keys hash with a small
  multiplicative hasher instead of SipHash. Nothing changes for a program.
  For an embedder, `Env::snapshot_state` and `get_all_state` now return a
  `petal::stack::StateMap` (a `HashMap` with that hasher), and
  `restore_state` takes any collection of `(RuntimeStateKey, Value)`, so a
  plain `HashMap` still passes. See
  [docs/dev/performance.md](docs/dev/performance.md#a-state-hit).
- Escape and last-use analyses turn value-semantic updates into in-place writes
  (loop accumulators, `state`-backed containers, `var` cells).
- A generational heap with a mark-and-sweep collector paced by bytes allocated.
- A frozen heap generation for data that lives as long as the program:
  `freeze(value)` makes a value and everything it holds permanent, so the
  collector neither traces nor frees it, and `frozen(value)` asks. With a
  rooted table of 100,000 records the pause per collection goes from 13.5 ms
  to 0.24 ms, and a collection with nothing to free from 2.1 ms to 0.009 ms:
  the sweep skips frozen slots through a bit index instead of reading them. Freezing is one-way (a frozen value is never freed), a value holding
  a function or a `var` cell is refused, and an update of a frozen value
  copies. See [docs/standard-docs/builtins.md](docs/standard-docs/builtins/collections/typed-and-frozen-builtins.md#freeze).
- Static values: a top-level value that depends on no dynamic data (a
  literal table, a table built from one by constant builtins or by
  functions that read no `state`, input or clock) is built on the first run
  and kept on the stack for the next ones, where it used to be rebuilt on
  every run. Nothing changes in the source and nothing changes in what a
  program does: the code that builds the value is still there and is jumped
  over when the value is already held, a value that is written to anywhere
  is left alone, a top-level `assert` and an unused binding that raises
  keep doing so on every run, and a kept value that something tries to
  update in place is copied instead. Over the 55 example panels a frame runs 0% to 30% fewer
  instructions (median 5%) and makes 1% to 49% fewer allocations (median
  25%), and a large `let` table passed to a memoized function no longer
  makes that call miss on every frame. It is part of the `fast` and
  `replay` policies and off under `baseline` and `explain`, while the
  per-term trace is on, and for `petal run`, which runs a script once. It
  stays on while a host observes (`Env::observations_mut().enable()`, which
  every Garden panel does): a skipped stretch of static code reports the
  names it bound when it last ran, the locals of the functions it called
  included, so `Env::get_observations_json` reads the same with the cache
  on and off. Garden's panels and GPP drawers run 2% to 18% fewer
  instructions a frame for it and make 10% to 29% fewer allocations, and a
  panel reload now prints the `[hot-reload] constants: …` and `stale seed`
  lines the SDL host prints (`PanelHost::last_reload_report` returns
  them), and a value that cannot be kept is reported once per load. `--policy fast-static` (or
  `Env::set_static_cache(false)`) turns it off; `Env::static_values` lists
  what a stack holds. The one thing a program can tell is `frozen`: a kept
  table passed to `freeze` is frozen once and stays frozen, where the table
  rebuilt on every run was a new unfrozen one each time. See
  [docs/dev/performance.md](docs/dev/performance.md#static-values).
- Static values inside function bodies: a value a function builds that
  depends on nothing of the call (a record or list of literals, constant
  arguments of a call, a table built from kept top-level values by pure
  functions and constant builtins, a loop over constants) is built by the
  first call that reaches it and loaded by every later one, where each
  call used to build its own. It is the same cache and the same rule as
  for top-level values, with one more condition: the value may read no
  parameter, no loop or pattern variable (unless the whole loop or `match`
  is constant), no capture of a per-call value, no `state` and no `var`.
  Nothing changes in the source or in what a program does. A value that
  is written to is left alone, and so is whatever a function returns when
  a caller writes to it (`let a = build()`, then `a[i] = v`: the caller
  keeps writing in place). Over the example panels that is 7% fewer
  allocations on top of the top-level values (0.3% fewer instructions),
  and about a quarter of a frame's allocations where a function builds a
  table per cell, character or pixel. Not kept where a host observes
  (Garden's panels keep their top-level values only), and every reload
  that changes a value or recompiles rebuilds these once each, at their
  next use. `--policy fast-fnstatic`
  (`OptFlags::static_in_functions`) turns this part off alone;
  `StaticValues::in_functions` lists what a stack holds;
  `Env::set_static_check(true)` or `PETAL_STATIC_CHECK=1` makes the cache
  check these values against what the code builds on every call
  (`StaticValues::mismatches`). `freeze(f())` freezes the one kept value,
  so `frozen(f())` is then true: the same difference as at the top level.
  Under the environment variable a value built different prints a `static
  check failure:` line, and one that differs only in having been frozen a
  `static check note:` line, so a program that freezes what its functions
  return can be run under the check and read for failures.
  See [docs/dev/performance.md](docs/dev/performance.md#static-values).
- A reload follows the diff through the static values: `reload_program` and
  `set_config_value` keep the ones the edit cannot have changed and the next
  run rebuilds the rest, where every reload used to rebuild all of them. A
  value is kept when it is not written inside a statement the edit changed,
  nothing it depends on is (a function it calls, a table it is built from,
  every method of a name it calls, an enum it reads), and after a recompile
  the same declaration depends on the same names; so a new import, a
  shadowing declaration, an added overload and an added method rebuild what
  they could affect. A literal inside a function body rebuilds what calls
  the function. A rebuilt value that comes out as it was keeps its old heap
  value. Each value that something outside its own statement reads is
  built and stored on its own: a rebuilt table leaves the tables written
  around it kept, and holds the kept tables it is built from themselves,
  so which objects two values share is the same as after a rebuild of
  everything (`freeze` through one name is seen through the other). A value
  is kept only together with the values it was built from. A table that
  stands alone between two function declarations is kept too.
  Everything is rebuilt when the diff cannot say what changed, when
  top-level statements changed order, and when the set of source files
  changed. Only the stack the reload was asked of keeps anything;
  another stack of the program, or a fork, rebuilds on its next run. `ReloadReport::statics` reports constants kept and rebuilt and
  **stale seeds**, the `state` cells that kept a value although their
  initializer read something the edit changed (the initializer, not the
  statements that assign the cell afterwards); the SDL host and Garden
  print it (`constants: 2 rebuilt (TILES, WIDTHS), 41 kept`) and
  `pb_vm_last_reload_json` carries it under `statics`. While
  `set_config_value` is driven continuously, a static value whose last
  build took 4 ms or more waits for a 150 ms pause before it is rebuilt
  (`Env::set_static_debounce`, `Env::flush_static_rebuilds`); the dragged
  value itself never waits, nor does a cheap value written beside a slow
  one, and a slow table that only one other value reads is timed with it. `Env::set_static_follow(false)` is the old
  behaviour. From C: `pb_vm_set_static_debounce`,
  `pb_vm_flush_static_rebuilds`, `pb_vm_set_static_follow`. A reload that follows static values lowers the new program
  itself, which the next frame used to do. On a large downstream game the frame after a
  reload runs 2,642 instructions where it ran 8,353, and 2,681 after an
  edit to one table (2,558 and 2,600 for 35,292 with its constant tables as
  `const`); the recompile is the same half second.
  See [docs/features/hot-reload.md](docs/features/hot-reload.md#static-values-across-a-reload).
- An enum's constant data is a static value where its expressions are
  static: the per-variant records are published by the first run after a
  load, or after a reload that reaches the enum, and left in place by the
  runs after it, where every run
  used to build and publish them again (about 100 ns a variant; 9 ns now).
  Data that calls a function reading `state` is published on every run as
  before.
- A static value that cannot be kept (one holding a function, a `var` cell,
  a host handle or a pending result) is built on every run, and the host is
  told once per load: `Env::take_static_warnings` hands out the lines,
  `petal run` and the SDL host print them, and a `const` says it was one. A
  program is classified once per recompile, for the `const` check, the
  cache, the audit and `Env::static_report` together, and not at all by a
  reload that does not recompile (14 ms on a 15,000-line game, 48 ms on a
  34,000-line one).
- The collector's budget counts live objects plus a small cost per slot, where
  it charged the full trace cost for free slots too: a program allocating at a
  steady rate now reaches a steady heap instead of growing its slot count and
  its pauses (30 ms to 17 ms a collection in the same 100,000-record
  benchmark, before freezing).
- Hot reload: recompile a running program and carry its `state` over.
- Hot reload does only the work an edit calls for. `Env::reload_program` diffs
  each source file's syntax tree against what the program was compiled from:
  a whitespace or comment edit only moves source positions, an edit of literal
  values (`0.35` to `0.4`, also inside records, lists and function bodies)
  writes the constants into the running program, and anything else recompiles
  and transfers state as before. The result is the same on every path, which
  `core/tests/hot_reload.rs` checks against a full recompile. On a
  15,000-line game a value edit takes 1.0 ms where a recompile takes 187 ms.
  A reload parses only text it has not seen: the parse of the text each
  reload ends on is kept for the next one (edited files only, two versions
  of each at most, 2 MiB in all; `Env::clear_reload_parses` drops them).
  `Env::set_config_value` sets one value by binding path without the file
  changing. See [docs/features/hot-reload.md](docs/features/hot-reload.md).
- An enum can be edited while its variants are held in `state`: an edit to
  constant data is patched in place, and a variant whose enum, variant or
  payload has since changed stays a value that is read through the current
  declaration (a missing field or an unmatched `match` is an ordinary runtime
  error, never a crash).
- A recompile is about 2.7 times cheaper on a large program (300 ms to 110 ms
  on the same game): copy propagation solves per basic block over bit sets
  instead of per instruction over hash maps, and a reload re-parses only the
  files whose text changed.
- Forked and speculative execution: run an isolated copy of a program side by
  side, with a step budget.
- The frame gate skips a frame whose inputs did not change, and memoized scopes
  replay a call whose inputs did not change. Named run policies (`fast`,
  `baseline`, `explain`, `replay`) choose which of these are on.
- Forward-mode automatic differentiation with dual numbers, through the
  arithmetic operators and the math builtins.
- Runaway recursion stops with a `Stack overflow` error and a collapsed stack
  trace instead of exhausting memory. The call depth limit is 20,000 frames
  (5,000 for a function that declares path-keyed `state`; `state(key)` is not
  limited).
- Memoization is bounded: no memo scope opens deeper than 96 frames, and the
  table is capped at 96 MB of records, so recursion no longer fills memory
  with records (naive `fib(27)` went from 541 MB to under 5 MB).
- The frame gate settles when a loop stores the values a `state` list or
  record already holds (`xs[i] = v` with an equal `v`), as it already did for
  the same stores outside a loop.
- Integer overflow and modulo by zero are reported as errors.
- Runtime errors print the source line with a caret.

### Builtins and standard library

- `config let` and `tunable` compose: `config let SPEED = tunable(4.0, 0, 10)`
  is a setting with a range. `static_bindings` (and `pb_source_bindings_json`,
  `petal show-static --json`) report the inner value and text plus a new
  `range` (`min`/`max`/`step`, positional or named, each only when written).
  The path `SPEED` names the value in `set_config_value` /
  `pb_vm_set_config`, the path edits and the reload report, so a slider sets
  it live without a reload, across zero too. The range is advice: nothing
  clamps to it. A plain `let X = tunable(…)` is unchanged
  ([Giving a setting a range](docs/standard-docs/syntax/settings.md#ranges-and-options),
  proposal: `git show d6fd8291:docs/proposals/config-let-vs-tunable.md`).
- Every literal in a `config let` record, list or call is config to direct
  manipulation (the config weight, the `config` selector of `--allow`,
  Garden's `:DragAllow config` and `--config-strict`), not only a scalar
  initializer. `--config-strict` (`Prefer::ConfigStrict`) also takes effect in
  a program whose only knobs are `tunable` literals.
- `dm-hint-not-literal` on `tunable(true)`, `tunable("title")` or
  `tunable({x: 140})` says what the value is and points to `config let`,
  instead of calling it computed. A new lint, `config-not-data`, reports a
  `config let` whose initializer needs evaluating (`level.SPAWN`), so hosts
  see no value.
- `tunable(value, min?, max?, step?)` and `rigid(value)` are hints for direct
  manipulation: both return `value`; `tunable` marks a literal as a preferred
  target within a range, and `rigid` keeps a literal from moving and stops
  feedback through the call. Lints `dm-hint-not-literal`, `dm-hint-bounds`
  and `dm-hint-state-init` report misuse
  ([Builtins.md](docs/standard-docs/builtins/dm.md)).
- `expect(condition, message?)`, `expect_eq(actual, expected, message?)` and
  `expect_near(actual, expected, tolerance, message?)` check something and,
  when it does not hold, record the failure (file, line, column, both values)
  and carry on, where `assert` and `assert_eq` raise. Each returns whether it
  held. A test reports every failure it recorded; outside a test `petal run`
  prints them when the run ends and exits 1.

- The helpers a large program otherwise writes by hand, each of which the
  a large downstream game had two to four copies of: `fill(n, v)`; `argmin`, `argmax` and
  `top_indices` over a list of numbers, with `min_by`, `max_by` and
  `top_k(xs, k, key?)` for the element by a key; `group_by(xs, key)` (linear,
  over the native `group_by_keys`); `flat_map`; `interp(table, x)`, a
  piecewise-linear table read by bisection; `ord` and `chr`; `plural(n, one,
  many?)` and `list_and(xs, word?)`; and `lerp` of two records, field by
  field. `hash_int(a, b?, c?, d?)`, `hash01` and `hash_str(text, salt?)` are
  stateless hashes with a documented, fixed algorithm (a downstream game
  engine's, value for value).
- `any`, `all` and `find` are natives instead of `std` prelude functions.
  They still stop at the deciding element and keep their `xs` / `pred`
  parameter names, and now take method syntax (`xs.any(f)`). A program's own
  `find` still shadows the builtin.
- A builtin can be passed where a function is expected: `map(words, upper)`,
  `sort_by(names, lower)`, `reduce(xs, 0, max)`. It was `Expected a function,
  got function`.
- `docs/standard-docs/builtins.md` now documents the formatting builtins (`fixed`,
  `commas`, `pad_start`, `pad_end`, `format`) and the Petal prelude (`sum`,
  `any`, `find`, `take`, …), none of which it listed, and
  `docs/writing-petal-guide.md` has a one-page "Before you write a helper"
  index. A format spec in a hole (`"{x:.1f}"`) is still a parse error, which
  now names `fixed` and `commas`.
- Collections: `map`, `filter`, `reduce`, `sort`, `sort_by`, `reverse`,
  `enumerate`, `zip`, `slice`, `flat`, `prepend`, `concat`, `last`,
  `drop_last`, and `range(a, b, step)` with negative steps.
- Strings: `split`, `join`, `upper`, `lower`, `repeat`, `starts_with`,
  `ends_with`, `trim`, formatting helpers, and failable number parsing.
  `len`, `slice` and `s[i]` count characters (code points); `byte_len` and
  `byte_slice` work in UTF-8 bytes.
- The everyday builtins are in scope everywhere; the domain sets are
  bundled packages a file imports (`import creative`, `noise`, `color`,
  `vec2`, `autodiff`, `json`, `io`). See
  [docs/standard-docs/builtins.md](docs/standard-docs/builtins/index.md#which-builtins-need-an-import).
- Math: `lerp` on numbers, colors and number lists, `clamp` and `round` that
  keep ints as ints, `asin`/`acos`/`atan`/`hypot`, `safe_div`, `random()` in
  several arities, and `rotate(v, angle)` on `vec2`.
- JSON: `json_parse` and `json_stringify`.
- Colors: `hsv()`/`hsl()` take hue in `[0, 1)`; `hsv_deg`/`hsl_deg` take
  degrees.
- A core prelude written in Petal, loaded only when a program refers to it.
- Every native declares its effects (what it reads and writes), which the
  memoizer and the `--effect-audit` runtime check both use.
- Function introspection (experimental): `fn_info(f)` describes a function
  value (parameter names, annotations, defaults, declared return type,
  captures, and a `code_hash` that survives reloads), and `fn_ast(f)` returns
  its syntax tree as records and lists. See
  [docs/features/function-introspection.md](docs/standard-docs/language-guide/function-introspection.md).
- `glsl` (experimental), a library in `core-stdlib/`: `to_glsl(lambda)`
  translates a Petal function in the pure numeric subset to GLSL, refuses
  anything else with a line and column, and caches by code hash so a script
  that calls it every frame translates once per change. See
  [docs/game-engine-features/petal-to-glsl.md](docs/game-engine-features/petal-to-glsl.md).

### CLI

- `petal check` reports arithmetic the type pass proves raises: `+`, `-`,
  `*`, `/` or `%` on two lists, and `+` on two strings, with the runtime's
  message (`use ++ to concatenate lists`). `petal lint`'s
  `prefer-compound-assign` no longer folds such a statement, nor `xs = xs + e`
  where `xs` is a list and `e` is not proven a number, which is how a
  concatenation spelled `+` looks; `xs += e` would fail the same way and read
  as a fix.
- `petal --version` says which build it is: the version, the git commit it
  was built from (marked `-dirty`, or `-vendored` for a copy inside another
  repository) with that commit's date, and the build date. The same is
  `petal::version` for an embedder. A stale binary on the `PATH` gave no sign
  before.
- `petal run --profile` reports three things by source line: native time by
  the line that made the call, the native calls of a microsecond or longer
  (`--profile-slow <us>` moves the threshold), and heap allocations by line
  and kind. The library has them as `VmProfile::native_sites`,
  `slow_native_sites` and `alloc_sites`, and `Env::profile_report` prints
  them for a host.
- `petal test [<path>...]` finds the test blocks of the files and
  directories given (the current directory by default), runs each on a fresh
  stack after the file's top level, and prints a line per test and a summary;
  the exit status is 1 when anything failed. `--filter <text>`, `--list`,
  `--show-output`, `--timeout <seconds>` (default 60) and `--json`. Each file
  is the entry of its own program, with its imports and `petal.toml`
  resolved as for `run`, and only the tests written in that file run.

- `petal check` and `petal run` agree on more scripts. `check` now reports a
  call to a builtin or host native with an argument count its `native fn`
  declaration does not take, a call through a plain import with a count the
  module it resolved to does not take, method syntax on a plain value that
  needs a packaged builtin the file has not imported, and every deferred
  compile error (a qualifier read as a value, a member a module does not
  export). `petal run` refuses a script with a name nothing defines before
  the first line runs, instead of failing if and when the line is reached.
  Assigning through a module qualifier (`hud.score = 5`) is a compile error.
- Method syntax reaches a packaged builtin or a host native only in a file
  that has it in scope; another file's import no longer enables it
  program-wide.
- `import ../x` works when the entry file is named with no directory
  (`petal run esc.ptl`); it used to fail with "climbs above the filesystem
  root".
- `petal fix-imports` rewrites `import color` to `import ./color` when a
  `color.ptl` sits beside the file and the file takes names the `color`
  package does not export; `-e` code sees the working directory's project
  dependencies.
- `petal run --ir` links the program (every native its calls name must be
  registered) before any line runs.
- The prelude-shadow warning is skipped only for the bundled copy of a
  first-party package, not for any package that takes a bundled name.
- The web runtimes' TypeScript wrappers (`PetalCanvas`, `PetalWeb`) expose
  `registerModule`, `registerPackage`, `registerBundle`, `provides`,
  `providedInterfaces` and `verifyInterface`.
- `petal fix-imports [--check] [--diff] <paths…>` migrates code written for
  the earlier import rules: a sibling file imported by a bare name becomes
  `./name`, `import m: *` becomes `import m`, a selective import whose
  qualifier is still used gains a plain import, and a bare name that exactly
  one available package exports gets its `import` line. Idempotent, and safe
  on migrated files.
- The language server resolves a document's imports from its own path (and
  from other open documents' unsaved text), and offers completion, hover and
  go-to-definition for imported names, `qualifier.` members and import
  paths.
- `petal run`, with `--trace`, `--observe` (dump every named value the run
  bound), `--profile`, `--policy`, `--seed`/`PETAL_SEED`, and `--ir` to run a
  serialized IR file. `--observe` reports a value-position loop
  (`let xs = for … end`) under its own name.
- `petal run --state-storage <file>` keeps `state` between runs in a JSON
  file. Without it, a script that declares `state` gets a warning on stderr,
  since its state lasts one process.
- `petal check` type-checks and lowers a program without running it. Unknown
  names and impossible calls are errors; `--strict` also fails on type
  warnings. It consults no host: a script for a host imports the host's
  interface package, found bundled, through the project's `petal.toml`, or
  with `-I`.
- `petal check` warns on three programs that compile but are silently wrong: a
  line starting with `-` under the line it was meant to continue, a bare
  operator expression whose value is discarded (`n + 1`), and a call to a
  builtin's name that reaches a plain value.
- Argument errors name the problem: a mistyped command gets a suggestion
  instead of "Error reading file", an unclosed block names its opener, and a
  stack trace that crosses modules names the entry file.
- `petal fmt` formats source. `petal lint` reports rule-based findings and can
  fix them, with `--verify` proving a rewrite left the IR equivalent. The
  `prefer-repeat` rule rewrites a string-repeat loop to `repeat(s, n)`, and
  `prefer-match` turns an `if`/`elsif` chain that compares one subject against
  literals — numbers included, since `when 1` matches what `== 1` does — into
  a `match`.
- `petal lint` rules from a large downstream game's debrief. `no-redundant-cast` also
  removes `float(n)` on an int beside a float operand (`float(i) * 0.5`), and
  a `for` variable over `range` of ints is an `int` to the type checker.
  `prefer-compound-assign` also folds a field or element written twice (`set
  xs[i] = get xs[i] + d` to `set xs[i] += d`). New: `prefer-field-set` (`set
  X = {...get X, f: v}` to `set X.f = v`), `neg-zero-sub` (`0 - x` to `-x`),
  `prefer-any` (`len(filter(xs, p)) > 0` to `any(xs, p)`), `dead-alias` (a
  `let` that renames an unchanging local), `shadows-builtin` and
  `reimplements-builtin` (report only), and `int-division` (opt-in, report
  only). A rule now fixes only what it can show to be the same program and
  reports the rest: `--fix` prints what it left and exits 1, and `--json`
  has a `fixable` field.
- `petal check` warns about a literal division that drops a remainder (`1 /
  2` is 0), and reports a qualified call to a member a module does not
  export (`hud.hidden()`, `hud.nope(1)`) as an error with its position; it
  used to pass and fail when the line ran. `petal run` refuses such a
  program, as it does any other check error.
- A `const` that is constant and is still built on every run, because the
  list it is built from is handed to `append` (which may write in place), is
  a compile warning that names the list. `const X = append(for … end, Y)`
  used to cost a frame the comprehension with no word from any tool.
- The reload report names a stale cache (`StaticReload::stale_caches`, a
  `stale cache:` line, `stale_caches` in the JSON): a `state` that code
  fills behind a test of the cell itself or of a key remembered beside it,
  when a constant or a function its cached value is built from was changed
  by the edit. The stale-seed line could not name these, since their
  initializer reads nothing.
- `ReloadReport::new_diagnostics` (with `Env::render_diagnostics` and
  `Env::diagnostics`): the warnings and errors a reload's compile found that
  the program before the edit did not have, for a host to print after each
  reload.
- `petal lint` rule `state-as-constant`: a plain top-level `state` that
  nothing in the program assigns, and whose initializer is static, is
  reported, and `--fix` rewrites it to `const`. The rule compiles its own
  rewrite and keeps only what the compiler accepts as constant. It is the
  first opt-in rule: it runs only with `--rules-include=state-as-constant`,
  because a cell a host writes by name looks the same to it. A `pub state`
  qualifies (importers cannot write an export) and becomes a `pub const`.
- `petal lint` rule `state-key-deprecated`: every `state(key)`, reported;
  `--fix` rewrites the ones whose slot nothing writes to `memo(key)`,
  keeping a rewrite only when it compiles (a `memo` rejects every write).
- `petal show-static` lists a `const` under that keyword and says when one is
  not constant or cannot be verified without its host (`const_check` in
  `--json`). The language server shows a top-level declaration's class on
  hover (`// static`, `// dynamic: <the first reason>`, `// function,
  static-pure`), reports a `const` that is not constant as an error, and
  lists a `const` as a constant in the outline. A static declaration the
  static-value cache gives a slot reads `// static, kept between runs`. The
  class is worked out by the first hover after a change, not on every
  keystroke.
- `petal suggest` proposes the type annotations and safe refactors a program
  implies.
- `petal bench` reports the per-call cost of named functions.
- `petal graph` walks the dataflow graph forward or backward from a term,
  `petal show-graph` exports it as DOT, and `petal explain` traces a value
  back to the code that produced it.
- `petal propose-edit` and `petal apply-change` rewrite source toward a goal
  while preserving formatting and comments.
- `petal propose-edit` uses direct manipulation v2 by default: it re-runs the program
  speculatively (escaping effects suppressed, `state` frozen, random draws
  replayed by call site, the unmodified program run twice and compared), with
  each candidate literal nudged, and solves for the literals that put an
  emitted value at a goal, through function calls, loops, records and math.
  Every alternative is verified by a run of the rounded edit and ranked
  (knobs first, then by how little else moves). Goals
  are `--arg`, `--native-arg` (the emitting native's raw argument) or
  `--value`, with `--field`, `--to` or `--by`, on one emit or several;
  `--allow`/`--deny` say which literals may move (`name`, `line:N`,
  `fn:NAME`, `config` or its alias `knob`, …); `--explain` prints the candidate table;
  `--apply --pick N` writes the chosen alternative to every file it touches;
  `--json` is a frozen shape. The seed is pinned (`--seed`, default 0) and
  echoed. The legacy v1 engine answers only with `--v1` (see "Changed").
  `petal run --trace-emits` now reports each emit's `key`
  and its native's raw arguments, and the dev MCP server's `ProposeEdit` and
  `TraceEmits` take the same options
  ([features/direct-manipulation.md](docs/features/direct-manipulation.md)).
- Stage dumps: `show-tokens`, `show-ast`, `show-ir`, `show-bytecode`, each with
  a JSON form. `petal ir-equal` compares two programs' IR.
- The language server knows enums: completion after `Kind.` offers the
  variants, `all` and `from`, and after a variant value its payload fields,
  constant data and `name`; hover and go-to-definition work on `Kind` and on
  `Kind.park`, through an import as well; and it answers
  `textDocument/documentSymbol` with the file's outline. Completion works on
  a line that does not parse yet. Completion item kinds and diagnostic
  severities are sent as the protocol's numbers (they were sent as names).
- `petal lsp` runs the language server. An MCP server under `tools/` exposes
  the same tooling to coding agents (see `docs/dev/mcp-server.md`).
- The language server agrees a `positionEncoding` with the client (UTF-16
  unless the client offers only UTF-8 or UTF-32) and converts columns, so a
  line with an emoji no longer puts positions one column off. A diagnostic
  found in an imported module goes on the `import` line that brings it in,
  named and linked to its place (`relatedInformation`), instead of at the
  module's line in the importing file. A project's `petal.toml` can describe
  what its host puts in scope without an import, under `[host]` (`imports`
  bound like a host prelude, `prelude` files joined ahead of each script),
  and the server analyzes its scripts that way
  ([docs/standard-docs/packages.md](docs/standard-docs/modules/manifest.md#host)). `petal check` reads `[host]`
  the same way, reporting on the script's own lines; a relative import in a
  prelude file resolves beside that file; and an implicit import whose only
  named export is a re-exported one (`key_pressed`, re-exported by `ui` from
  `ui/input`) is now loaded.
- Per-command help pages (`petal <command> --help`).
- Prebuilt binaries for macOS (arm64, x86_64) and Linux (x86_64, arm64, static
  musl), installed by `curl -fsSL https://petal-lang.org/install.sh | sh`.
  The installer compares the archive's sha256 with the published one itself,
  and refuses a checksum file that does not hold a hash.

### Embedding and integrations

- The web runtimes (petal-web-canvas, petal-web-html) log a Rust panic's
  message, location and stack to the console instead of trapping with a bare
  `RuntimeError: unreachable`. A static build no longer traps on wasm32 (the
  static cache read `Instant::now`, which has no clock there), and
  `core/clippy.toml` disallows `Instant::now` and `SystemTime::now`, enforced
  for the wasm32 build in CI, so a new clock read must be cfg'd or justified.
- The web wasm builds are smaller. petal-web-canvas now builds with LTO and
  one codegen unit, 3.94 MB to 3.69 MB with frames no slower, and
  `build-wasm.sh --size` (either integration) builds at `opt-level = "z"`:
  2.26 MB, 0.85 MB gzipped, frames about 1.5x slower. `pkg/BUILD_INFO` records
  which (`profile=speed|size`). See
  [embedding-web.md](docs/usage/embedding-web.md#building).
- `tools/wasm-smoke.ts` runs scripts through both built wasm pkgs in Node, and
  CI runs it after the web builds. Each `build-wasm.sh` stamps
  `pkg/BUILD_INFO` with the commit, a dirty flag and the build time.
- `PetalCanvas`: `stop()` disconnects the canvas's `ResizeObserver`; an error
  with no `errorEl` to show it in goes to `console.error` instead of nowhere;
  the TypeScript imports are extensionless, so Turbopack (Next.js) accepts
  them as well as Vite and tsc.
- `petal_ui::input::register_input_module` registers exactly what
  `ui/input` declares (input, timing, the frame), without the hit-testing
  natives that `register_input` adds for the `ui` module. A host whose
  scripts import only `ui/input` (fantasy-nes, petal-fps) uses it, so its
  `verify_interface(&[.., "ui/input"])` drift test passes again; it had failed
  since hit testing landed.

- Element literals are static values: `StaticValue::Element { tag, props,
  children }` reads `<text y={400}>Hi</text>` out of a file without running
  it, renders back (`<br />` children end a line), and travels as
  `{"element": …, "props": {…}, "children": […]}` in the JSON form. Goal-based
  editing steps into attributes with `.name` paths (`items[0].start`), sets,
  adds and removes them in the written style, and rewrites only the children
  that changed. See
  [docs/features/source-preservation.md](docs/features/source-preservation.md#elements).

- A host runs a program's tests with its own natives present:
  `Env::tests(program)` lists the blocks (`TestDecl`: name, module, file,
  line, function), `Env::test_begin(stack, function)` starts one, and
  `Env::test_resume(stack)` runs it to `TestStep::Finished(TestResult)` or
  `TestStep::Suspended`. A native suspends the test it is called from with
  `PetalCxt::suspend()`, which is how a host writes `wait_frames(n)`: the
  test's frames are set aside, the host runs its ordinary frames on the same
  stack, and the next `test_resume` carries on from the following line.
  `test_resume_bounded`, `test_abort` and `run_test` complete the set.
  `Env::take_expect_failures(stack)` returns what expectations outside tests
  recorded, and `PetalCxt::fail_expectation`, `pass_expectation` and
  `call_location` let a native record checks of its own. See
  [docs/standard-docs/testing.md](docs/standard-docs/testing.md#running-tests-from-a-host).

- `Env::resolve_import(path, importer)` (the canonical name an import
  resolves to), `Env::exports_of(path)`, `Env::importable_paths()`, and
  `Env::set_inline_import_dir(dir)` (where `./x` leads for a program loaded
  with no path). `Program::imports` records every module's exports and the
  entry file's imports for tools. `petal::fix_imports::ImportFixer` is the
  migration as a library, for a host that wants its own packages known.
- Packages compiled into the binary are importable by name with nothing
  registered, after everything the host and the search path offer: `core`
  (`import core` binds the qualifier, `core.len(xs)`), the builtin packages
  (`noise`, `color`, `vec2`, `autodiff`, `json`, `io`, `creative`), `ui` (the
  petal-ui interface; `ui/input` is its input half), `bloom`, `text_layout`
  and `glsl`.
  `core/build.rs` embeds them and fails the build if a source directory is
  missing. `petal check` therefore resolves `import ui` and `import bloom`
  with no host and no `-I`.
- Each host binding carries a revision, bumped when `set_binding` binds a
  value other than the very one already bound. `PetalCxt::binding_revision`
  lets a native keep what it decoded from a binding until the binding is set
  again (petal-ui's text natives keep font metrics this way), and the frame
  gate does not fingerprint a binding again that has not been set since the
  last run.
- A `petal.toml` that does not parse is a load error for every program under
  it, whether or not the program imports anything.
- `petal.toml` names dependencies and required host interfaces.
  `[dependencies]` maps an import name to `{ path = "…" }`, `{ git = "…", tag
  = "…" }` / `{ git, rev }` or a registry version string; path dependencies
  and git dependencies resolve, and a registry version is a
  "registries are not supported yet" error where it is imported. `[requires]`
  names host interfaces with a version range (`ui = ">=0.1"`).
- Every command that compiles, and the language server, finds the nearest
  `petal.toml` by walking up from the file: a project needs no `-I`. The
  example trees carry manifests naming the host interface packages they
  import (`garden`, `garden_config`, `sdl`, `web`, `fps`, `nes`).
- Hosts announce what they provide: `Env::provides(name, version)` and
  `Env::provides_package(name)` (`pb_vm_provides`, `pb_vm_provides_package`,
  `Vm::provides`; `provides` on the wasm runtimes). Loading a program whose
  packages require an interface the host lacks, or has at an incompatible
  version, is a load error. `petal check` reports the required interfaces and
  does not fail on them. bloom and text_layout require `ui`.
- A package manager. `petal init`, `add`, `remove`, `install`, `update`,
  `vendor` and `bundle` manage a project's `[dependencies]`. Git dependencies
  are fetched (with `git`) into a content-addressed cache under
  `~/.petal/cache` (`PETAL_HOME`); `petal.lock` pins each package's source,
  commit and tree hash, and fetches are verified against it. A program holds
  exactly one version of each package, chosen by minimal version selection
  (the highest tag anyone asks for; no solver), with a conflict error for
  pins that cannot be ordered. `vendor/<name>` at the project root is used in
  preference to the cache. `petal bundle <entry>` emits the whole graph in
  the in-memory form `register_package` accepts. `check` and `run` install on
  demand when a program imports a git dependency (`PETAL_OFFLINE=1` forbids
  it); hosts and the language server never fetch
  (`Env::set_install_on_demand`).
- `petal packages [path]` shows the project's resolved dependency graph, the
  host interfaces it requires, and the bundled packages, as well as the
  search path.
- `petal fix-imports` adds the import of a `[dependencies]` package of the
  file's project, and the language server completes and resolves them.
- `petal fix-imports` adds `import ui` (and, with a host's package on `-I`,
  `import garden`, `import sdl`, …) for names a script used through a host's
  implicit prelude, picking the package the others are built on when several
  export a name. `// petal-fix-imports-ignore` in a file keeps imports from
  being added to it.
- Host interface packages: each host ships the `native fn` declarations of its
  natives as a package beside its Rust code and registers it in memory —
  petal-ui `ui`, Garden panels `garden`, Garden's config host `garden_config`,
  petal-desktop-sdl `sdl`, the wasm element-tree runtime `web`. The stock CLI
  checks a host's scripts through `-I <the package's directory>`, with no
  knowledge of the host in `core/`. Registering a package gives the natives
  already registered the parameter names it declares.
- `Env::verify_interface(packages) -> Result<(), InterfaceMismatch>`: every
  native the named packages declare is registered and every native registered
  beyond the builtins is declared. Each host's drift test is this one call. A
  name may be a package, one module of it (`ui/input`), or an in-memory module.
- C bridge: `pb_vm_override_file` (`vm.override_file` in C++) compiles as if
  a file on disk held other text, wherever an import resolves to it. A
  relative import is a file, so a registered module cannot replace one.
- C bridge: `pb_vm_register_package` (a package from memory),
  `pb_vm_verify_interface`, `pb_vm_set_check_only`,
  `pb_vm_set_inline_import_dir`, and their `petal::Vm` methods. wasm:
  `register_package(name, modules_json)`, `verify_interface(packages)`,
  `set_check_only(on)`; the web-canvas runtime gained `register_module`,
  `register_package` and `verify_interface`.
- petal-ui: `Headless::with_ui(body)` (a script behind `import ui`),
  `Headless::panel_from_file_with_paths` (the Garden panel stubs and the
  `garden` package registered before the load), `petal_ui::raw_declarations()`
  and `script_for(env, source)` for tests that call the raw natives,
  `package_modules()`, `input_source()`, `INTERFACE_PACKAGES`.
- `ui`: layers and hit testing. `ui_layer(n)` / `with_layer(n, body)` /
  `ui_overlay(n, body)` put what follows on a layer, which orders both the
  drawing (the drain sorts a frame by layer) and the pointer; `ui_modal()`
  makes every lower layer inert; `interact(rect, id?)` returns `{hover, down,
  pressed, released, click}` and respects layers, modals and the clip in
  force; `pointer_captured()` says whether the UI has the pointer, exactly,
  on the frame a panel opens under it. Every prelude widget goes through
  them. `tooltip` and `context_menu` draw on their own layers and outside
  every clip, and `modal` makes what is under it inert without the app
  guarding its own input.
- `ui`: named targets. A registered rect can carry an id (`interact(r, id)`,
  `ui_target(id, r)`; `button`, `checkbox`, tabs and radio rows use their
  label, or `style.id`). `ui_target_rect(id)` reads it back in a script;
  `petal_ui::hit::targets(env)`, `Headless::click_target(id)`,
  `pb_vm_ui_target`, a scenario's `{"at": N, "click_target": "id"}` and
  `petal-ui-run --targets` read it from the host.
- `ui`: retained drawing. `cached_layer(key, rect, body)` runs its body only
  when `key` or the rect's size changes; `draw_rects(rects, palette?)` is one
  command for many rects. Both are lowered to the existing draw commands
  unless a host asks for them (`petal_ui::compose::set_host_caps`,
  `pb_vm_set_draw_caps`), in which case it receives `Rects` and `CacheBegin` /
  `CacheEnd` / `CacheDraw` and can keep a texture. A layer drawn only by
  another layer's kept content (a nested `cached_layer` while its parent is
  replayed) is kept as long as the parent is; it used to be let go after one
  frame, and drew nothing from the third.
- `ui`: `draw_rect` is one native in all three shapes, and `draw_polyline`
  no longer tests its colour's type in Petal; both accept a packed int colour
  (`r * 65536 + g * 256 + b`). A `draw_rect(x, y, w, h, c, a)` call costs
  about half what it did.
- `ui`: `draw_image(source, rect, {tint, src, slice, a, radius})` for
  tinting, atlas cells and nine-slice; `image_load(source)` and
  `image_size(source)`.
- `ui`: a text style takes `shadow`, `outline` and `tracking`.
- `ui`: flow layout (`flow_begin`, `flow_next`, `flow_space`, `flow_rest`,
  `flow_used`, `flow_end`) and `ui_measure(body)`, which runs a piece of UI
  without drawing or registering it.
- [docs/ui-reference.md](core-stdlib/ui/docs/reference.md) lists every name `import ui`
  exports, and a test fails when one is missing from it.
  [docs/ui-host-contract.md](core-stdlib/ui/docs/host-contract.md) is what a host does
  for them.

- Native interfaces: `native fn name(a: int, b?, ...rest) -> type = "host_name"`
  declares a function the host implements — its parameter names, arity,
  parameter types and result type — in Petal source. A declared name binds to
  the host native (the same name, or the one after `=`), can be exported with
  `pub`, and can share an overload set with Petal `fn`s of other arities. The
  checker reads its signatures from these declarations; the builtins' live in
  the `core` package compiled into the binary (`core/packages/core`), and
  petal-ui's at the top of its `ui` module. `Env::declare_natives(source)`
  gives a host's registered natives the declared parameter names.
- Linking: loading a program into an `Env` fails before any line runs when a
  declared native the program refers to is not registered there
  (`module 'ui' needs native fns this host does not register: mouse_x, …, +38
  more`). `Env::set_check_only(true)` compiles without linking, which is what
  `petal check`, the LSP and `petal suggest` do.
- A Rust embedding API on `Env`: call a named Petal function, register native
  functions and host classes, pass opaque handles, read and restore state as
  JSON, run with a step budget, and watch source files for changes.
- `petal-c-bridge`: a C ABI and C++20 wrapper for embedding Petal, including
  native `vec3` across the boundary and source reading and editing by path.
- Source edits keep the file's formatting. `Goal::should_set_path`,
  `should_insert`, `should_append` and `should_remove` change one place inside
  a binding's literal (`POST.effects[2].amount`), and `should_set_value`
  rewrites only what differs: unchanged values keep their text and comments, a
  changed number or color keeps its token's spelling habits, and new elements
  are formatted like their siblings. The C bridge exposes them as
  `pb_source_set_value`, `_insert`, `_append` and `_remove`, taking values as
  JSON. See [docs/features/source-preservation.md](docs/features/source-preservation.md).
- A config file can hold enum variants: `Mode.dark` and `Shape.circle(2)`, of
  an enum the file declares, read as `StaticValue::Variant`, are written back
  as they were spelled, and cross the C bridge as `{"variant": "Mode.dark"}`.
- `petal-c-bridge`: `pb_vm_save_state` / `pb_vm_load_state` (and `_file`
  forms, `vm.save_state()` / `vm.load_state()` in C++) write the whole
  `state` as a `--state-storage` document and put one back, into the same VM
  later or another one running the program: save points, undo and forks
  without a replay. `pb_vm_state_report_json` names what was left out.
  `Env::restore_state_storage` is the Rust call.
- `petal-c-bridge`: `pb_vm_call_json` calls a function with JSON arguments,
  by position (an array) or by parameter name (an object), converting a whole
  number to a float and a fraction-less float to an int where the parameter's
  annotation says so and rejecting an argument of the wrong kind;
  `pb_vm_function_json` returns a function's declared parameters, and
  `pb_vm_diagnostics_json` the compile's findings as data. In Rust:
  `Env::call_function_named`, `Env::function_params`.
- `ui`: `text_ellipsize` leaves alone a text that `text_width` says fits.
  `text_width` rounds to the nearest pixel and `text_ellipsize` held the
  unrounded advance to the box, so a label in a box sized by `text_width`
  could come back cut.
- `petal-c-bridge`: a host runs the script's `test` blocks:
  `pb_vm_tests_json`, `pb_vm_test_begin` / `pb_vm_test_resume` /
  `pb_vm_test_abort`, `pb_vm_test_result_json`, `pb_vm_run_test`,
  `pb_vm_test_in_progress`, and `pb_vm_take_expect_failures_json` for
  expectations that failed outside tests. A native suspends the test it is
  called from with `pb_call_suspend` (a `wait_frames(n)`), records an
  expectation of its own with `pb_call_expect`, and learns where it was called
  with `pb_call_location`. `pb_vm_set_profile_slow_native_us` sets the
  profile report's slow-call threshold. (`vm.tests_json()`, `vm.test_begin()`,
  …, `call.suspend()`, `call.expect()`, `call.location()` in C++.)
- `petal-c-bridge`: `pb_vm_new_diagnostics_text` (`vm.new_diagnostics_text()`)
  returns the warnings and errors the last reload introduced, and
  `pb_vm_last_reload_json` lists them as `new_diagnostics`.
- `petal-c-bridge`: a variant built with `enum_("Shape.box", …)` is that
  variant of the script's enum (it matches its patterns and reads its data).
- IR import validates the `enums` table, each variant construction and
  pattern against it, and every match arm's blocks. `show-ir` lists a
  program's enums.
- Natives can be declared constant functions: `NativeEffects::CONST`
  (`PB_FX_CONST` in the C bridge, `petal::fx::Const` in C++) says the same
  arguments give the same result for the life of the program and that the
  native reads no dynamic input at all. It is separate from `PURE`, opt-in,
  and off for every native that does not ask for it; `Env::native_constness`
  answers it. The core builtins are audited (arithmetic, strings, collections,
  colours, vectors and formatting are constant; `noise`, `is_valid`,
  `fn_info`, `fn_ast` and the random builtins are not). The static-value
  cache relies on it: a top-level table built by a `CONST` native is kept
  between runs, so a native wrongly declared constant is a stale value
  until the next reload (`Env::clear_static_values` drops them by hand).
  See "Constant natives" in `docs/usage/ffi.md`.
- `petal show-static` classifies every top-level declaration as static data,
  a function (static-pure or not) or dynamic, with the chain of reasons for a
  dynamic one, whether dynamic code reads a static one, and the declarations
  each depends on (`--json` for tools, `--all` for imported modules). It is
  the classifier the static-value cache lowers against, and it shows what a
  host that runs the script every frame may build once and keep. A native
  counts as static only if registered `CONST`, so a host's
  natives are dynamic under the plain CLI. `Env::static_report` is the same
  answer against a host's own natives. See
  [docs/CLI.md](docs/CLI.md#show-static--static-declarations).
- `petal run --runs <n>` runs a script n times on one stack, the way a host
  runs it every frame: `state`, memo records and static values carry from
  each run to the next. Run policies take `+static` / `-static`
  (`--policy fast-static`) and `+fnstatic` / `-fnstatic` for the values
  kept inside function bodies alone, and `PETAL_POLICY=fast petal show-bytecode`
  shows the `static_skip` / `static_store` instructions of the static-value
  cache, which a plain `show-bytecode`, like a plain `run`, leaves out.
- `petal run --static-audit` (and `petal-ui-run --static-audit`) checks the
  classifier and the `CONST` registrations against a real run: while a
  top-level term that `show-static` calls static is being evaluated, it
  watches the host bindings, host data, resources, output, effects, the
  random stream and `state`, and any call of a native that is not constant,
  and fails naming the declaration, the input and the call if one is touched.
  `--static-only` evaluates only the static top-level statements and skips
  the rest, which builds a script's constant tables without its host.
  Embedders turn it on with `Env::set_static_audit` and read
  `Env::static_audit_report`. See
  [docs/CLI.md](docs/CLI.md#checking-the-answer---report-static).
- `petal-c-bridge`: `pb_vm_diagnostics_text(vm, errors_only)`
  (`diagnostics_text()` in C++) returns what the compile of the loaded
  program found and did not stop for, as `petal check` prints it. A `const`
  that is not constant is such an error: the program runs with the binding
  built on every run, and only the host, which has the natives, can report
  it.
- `petal-c-bridge`: `pb_vm_set_static_cache` / `pb_vm_static_cache` switch
  the static-value cache, `pb_vm_clear_static_values` drops what it holds
  (for a host that changed something a `PB_FX_CONST` native answers from),
  and `pb_vm_static_values_json` returns its counters, the values that could
  not be kept and the warnings not yet handed out. In C++: `set_static_cache`,
  `static_cache`, `clear_static_values`, `static_values_json`.
- `petal-c-bridge`: `pb_vm_reload` takes layout and value edits without
  recompiling, and `pb_vm_last_reload_kind` / `pb_vm_last_reload_json` say
  what a reload did. `pb_vm_set_config` sets one config value in the running
  program without a file write (`PB_ERR_NEEDS_RELOAD` when the type or shape
  differs), and `pb_vm_source_text` returns the running text to write when a
  drag ends.
- `petal-desktop-sdl`: an SDL2 desktop host with hot reload, antialiased
  drawing, audio, gamepads, procedural sound effects, and a debug protocol for
  agents (screenshots, typed input, state queries).
- `petal-web-canvas` and `petal-web-html`: WebAssembly hosts that draw to a
  canvas or patch the DOM.
- `petal-ui`: the shared input and draw contract, a widget prelude, a component
  library, text measurement from real font metrics, gradients, shadows, clips,
  offscreen canvases, and a headless driver (`petal-ui-run`) with scenario
  files.
- `petal-ui` text editing: `text_field` and `text_field_update` have a
  selection (shift+arrows, drag, double- and triple-click, select all),
  cut/copy/paste through `clipboard_get()` / `clipboard_set(text)`, undo and
  redo, word and line movement, and horizontal scrolling.
  `text_wrap_rows(s, style, w)` returns each wrapped row with its character
  range, and `text_range_rects(s, style, a, b)` the rects covering a range.
  Garden and the SDL host connect the system clipboard.
- `petal-ui` multi-line text: `text_area(fc, id, r, buf, style?)` wraps to
  its box, takes Return as a line break, moves by row with the arrows and
  Home/End, keeps line breaks through the clipboard, shares `text_field`'s
  selection and undo, and scrolls with the wheel when the text overflows.
  `text_area_update` / `draw_text_area` are its halves and
  `text_area_height` sizes a box that grows.
- Headless Garden panels: `POST /tick` puts a panel on a virtual clock, so
  `dt()` and `time()` advance by the ticks sent rather than by wall time (and
  stay virtual across `/panel/reset`); `POST /mouse` takes `"pane": <n>` for
  coordinates local to a pane.
- `petal-query`: a data-fetching layer for panels (queries, mutations,
  navigation).
- `bloom`, a UI component library written in Petal, and `text_layout`, text
  placement by font metrics.
- Editor support: a tree-sitter grammar and Vim syntax highlighting. Both
  know enum variants with payload fields and constant data, qualified variant
  patterns, or-patterns and statement-list `match` arms.

### Changed

Breaking changes made during development, newest first. For the import and
package changes below, `petal fix-imports` does the rewriting and
[docs/standard-docs/packages.md](docs/standard-docs/modules/migrating.md#migrating-with-petal-migrate) is the short guide.

- Direct manipulation v2 has one knob tier: a literal marked by `config let`
  (including the literals of a config record or list), by `tunable(...)`, or
  by both weighs 0.5. A `tunable` literal used to weigh 0.25, so it is no
  longer preferred over a `config let` one; `tunable` keeps its bounds. The
  `config` selector (`--allow`/`--deny`, MCP, Garden's `:DragAllow`) also
  answers to `knob`, and `--config-strict`, `config_only` and the `[config]`
  tag mean "a knob"; flags and the JSON shape are unchanged. The DM v2 study
  is unchanged in every outcome and top edit
  (open question 2 of the removed proposal, `git show d6fd8291:docs/proposals/config-let-vs-tunable.md`).
- In `config let X = tunable(v, …)`, the binding path `X` now names `v`
  rather than the whole `tunable(…)` call, in `static_bindings` (`value`,
  `text`), the path edits, `pb_source_expr` / `pb_source_set`,
  `set_config_value` and the reload report's value paths. `X[0]` on such a
  binding no longer reaches `v`. A plain `let X = tunable(…)` keeps the old
  addressing.

- `petal propose-edit` defaults to the v2 engine, and so does the dev MCP
  server's `ProposeEdit`. Before, a request using only v1's flags
  (`--arg … --to`, `--configurable`, `--static`) was answered by v1; it is
  now answered by v2, whose text output (`engine v2 · seed 0 · …`, ranked
  alternatives) and `--json` object (`{engine, seed, goals, alternatives,
  candidates, diagnostics, …}`) differ from v1's (`N proposals:`,
  `{goals, proposals, …}`). A script that parses v1's output passes `--v1`
  (MCP: `engine: "v1"`), which keeps it byte for byte; `--v2` is still
  accepted. Without `--v1`, `--configurable x` / `--static x` mean
  `--allow x` / `--deny x`, which are stricter (an `--allow` naming literals
  is exact), and int literals stay ints unless `--allow-respell` is given, so
  `--to 42.5` on `let x = 20` lands on 43 (unverified) where v1 proposed
  `32.5`. The examples study
  ([dev/direct-manipulation-v2-study.md](docs/dev/direct-manipulation-study.md))
  is the evidence for the switch.
- `state` in a callback of a higher-order builtin is an error. Declaring
  `state` or `state var` while a callback of `map`, `filter`, `reduce`,
  `forEach`, `sort_by`, `sort` with a comparator, `any`, `all` or `find` is
  running (in its body, a function it calls, or a loop inside either) now
  raises `` `state n` cannot be used inside a callback of `map` ``, at the
  declaration, with a note at the builtin's call and a help line naming the
  two fixes. Before, every element of the call shared one slot, a hidden
  accumulator that also carried over between runs. Use a `for` loop (keyed
  to follow items) for a value per element, and `reduce`'s accumulator for a
  value carried from one element to the next. Reading top-level `state`,
  `set` on a top-level `state var`, `memo`, host calls and callbacks that
  your own higher-order functions call (petal-ui's `with_layer` bodies) are
  unaffected. `petal check` reports the cases it can prove, under the rule id
  `[state-in-callback]`, so `petal run` refuses to start them. Nothing in the
  ecosystem relied on the shared slot; the C-bridge test fixture now uses a
  `for` loop, which embedders that vendor Petal pick up when they re-vendor.
  See [State is not allowed in callbacks](docs/standard-docs/language-guide/inline-state.md#callbacks-of-map-and-friends).
- `glsl` caches its translations in a `memo` instead of keyed `state`. A
  hot reload that changes the program drops memo entries, so a script that
  calls `to_glsl` every frame now translates once more after each such edit
  (one translation, then cache hits again), where before only an edit to the
  function, a helper or a captured int did.
- `state(key) name = init` is deprecated. It still works, but each
  declaration is now a compile warning (`petal check`, `petal run`, the
  language server, a host's diagnostics) carrying the rule id
  `[state-key-deprecated]`: a keyed slot ignores the call path, so it is a
  global hidden inside a function. Use `memo(key)` for a pure cache, a keyed
  loop (`for t in tasks key t.id`) for state that must follow an item, a
  top-level `state var` holding a Map (`set m[k] = v`) for state shared on
  purpose, or plain `state`, kept per call path, for per-instance state.
  `petal lint` reports the same sites under that rule, and `--fix` rewrites a
  keyed `state` whose slot nothing writes (not `state(k) var`, not
  `pub state(k)`) to `memo(key)`. Silence a site with
  `// petal-lint-ignore state-key-deprecated`, which the compile warning
  honours too. Bundled first-party packages are not warned about.
- JSX text over several lines keeps the whitespace beside a `{hole}` or a
  nested tag, as React does: `<p>⏎  Hi {name}⏎</p>` is `["Hi ", name]`. Before,
  every line of a multi-line run was trimmed on both sides, so the text read
  `"Hi"` and ran into the hole. Text on one line is unchanged. Printing an
  element now shows a non-string attribute in braces (`<t y={1} />`), as it is
  written, rather than quoted.
- Pending values: `&&` and `||` with a pending value on the left now evaluate
  to that pending value without running the right side, as an `if` condition
  does. Before, a pending left side counted as true, so `u && x` was `x` and
  `u || x` was `true`, and `if user.admin || override then` ran its branch
  while `user` was loading. Calling a pending value (`u(x)`, `u(...xs)`, or a
  method no builtin answers, `u.greet()`) now also evaluates to it instead of
  raising `Cannot call pending`
  (`docs/features/pending-values.md`, since removed).
- `petal-ui`: a press outside a focused `text_field` clears its focus (the
  `focus` it returns), unless a higher layer took the press; and
  `interact().click` goes only to a rect that was under the press point when
  the button went down, so a click that opens a panel no longer clicks the
  panel's row that appears under the pointer.
- A builtin or host function with no derivative rule raises an error when
  given a dual number (`Expected float at arg N, got dual: …`) instead of
  reading its value and dropping the derivative; `vec2` and `vec3` refuse a
  dual component by name. `exp`, `log`, `pow`, `atan2`, `hypot`, `clamp`,
  `fract`, `sign`, `radians`, `degrees`, `interp`, `lerp`, `map_range`,
  `smoothstep` and the scalar `mag`/`distance` gained derivative rules and
  return a dual for a dual. Pass `value_of(x)` where the value alone was
  meant.
- `is_valid` and handle method calls count as host-data reads: a frame-gated
  host re-runs a run that used them once it calls
  `Env::note_host_data_changed`, and a memoized scope that called `is_valid`
  is not replayed across that call. A gating host that lets scripts reach
  handles must report object changes that way.
- `any(xs, p)` and `all(xs, p)` stop at the element that decides: `p` is no
  longer called on the elements after it (they were `count(xs, p) > 0` and
  `count(xs, p) == len(xs)`). A predicate with effects, or one that would
  raise on a later element, sees the difference.
- `petal test --timeout` also covers the file's top level, which used to be
  able to hang the run; `petal run --profile` names a one-file program's lines
  by its file instead of `<entry>`; a frame petal-ui sorts by layer ends with
  the clip stack the frame as drawn left.

- A `state` that holds a function (directly or inside a record or list) is
  dropped by a hot reload that recompiles or patches the program, and starts
  from its initializer again. It used to be kept, and calling the function
  afterwards failed inside the VM, since its closure belonged to the program
  that was replaced.
- A host call that fails (`Env::call_function`, `pb_vm_call`) no longer
  leaves its frames on the stack, so the stack trace of a later failure does
  not repeat them; the C bridge also clears the frames of a run that failed
  before the next call.
- `petal run` starts with the check `petal check` does and does not run a
  program that fails it. Any check error (an unknown name, an argument count
  no overload takes, a bad named argument, method syntax that needs an import)
  stops the program before its first line, whether or not the line would
  have been reached; before, only unknown names did, and the other errors
  were printed while the program ran. The output is `check`'s, and `--json`
  reports `"phase": "check"`. `bench`, `pending-report` and `propose-edit`
  do the same. The check is `Env::check_program` for embedders, the language
  server reports the same findings, and petal-sdl and `petal-ui-run` print
  them on load and reload.
- `const` is a keyword and can no longer name a binding, a parameter or a
  function. It is still a record key and a field name (`{const: 1}`,
  `r.const`). No script in this repository or the projects built on it used
  the name. `ConstructKind` (the kind of a changed top-level construct in a
  reload report) and the classifier's `DeclKind` gain a `Const` variant, and
  `StmtKind::Let` an `is_const` field, for embedders that match on them.
- `petal check` no longer warns about the `export` spelling of `pub`;
  `petal lint` (rule `prefer-pub`) reports it and `petal fmt` rewrites it.
- `petal lint-fix` is removed; write `petal lint --fix`.
- `petal show-provenance`, `show-dependents` and `show-slice` are removed;
  `petal graph` is the one command (`--direction forward` for dependents,
  several `--term`s or `--slice` for a slice). Its JSON carries
  `target_terms` in place of the aliases' `root`, `ancestors`, `dependents`
  and `slice` keys.
- A `match` whose arms are all variants of one enum is now a compile error
  unless it has an arm for every variant or a catch-all (`when _ ->`). A
  guarded arm, or one whose payload patterns can fail, does not cover its
  variant. Add the missing arms or the catch-all. A single `|` is now a token
  (the or-pattern separator) and a `when … ->` arm with nothing after the
  arrow is a parse error. A `match` in which no arm matches stops the run
  with `No matching pattern for value: …`; it does not evaluate to `nil`, so
  a match that is meant to do nothing for other values needs `when _ -> nil`.
- Enum variants are no longer top-level names. Write `Color.red` where a bare
  `red` used to resolve, in expressions and in `match` patterns
  (`when Color.custom(r, g, b) ->`); a bare name is now undefined, and the
  error says which enum declares it. A bare identifier in a pattern is always
  a binding. `pub enum` exports the enum's name instead of its variants, so
  `import ./shapes: Circle` becomes `import ./shapes: Shape`. A variant prints
  as `Color.red` and `type()` of one is its enum's name (`"Color"`) instead of
  `"enum"`. `enum` is top-level only, an enum name may be declared once in a
  program, and inside a variant's parens `key: expr` is now constant data, not
  a type annotation. The `petal check` warnings about a variant declared by
  two enums, or named like another top-level declaration, are gone with the
  collisions they described. To migrate, run `petal check`: each bare variant
  is an `Undefined variable` error that names the enum to put in front
  (`did you mean Color.red?`), and a pattern written `when Circle(r)` is an
  error that says the same. A pattern that was a bare payload-free variant
  (`when Red ->`) is the one silent case: it now binds the value to `Red` and
  matches everything. `petal check` reports the arms after it as
  unreachable, and reports nothing when it was the last arm, so search for
  those by hand. State saved with `--state-storage` before the change holds
  the old unqualified tags, which equal no variant now.
  See [Enums](docs/standard-docs/language-guide/enums.md#enums) and
  [Pattern Matching](docs/standard-docs/language-guide/match.md#pattern-matching).
- The domain builtins are behind imports. What reads as language stays global
  (`print`, `len`, `str`, `range`, the casts, the collection and string
  functions, the plain math including `clamp`, `pow`, `fract`, `radians`,
  `random_int`); the rest is declared by packages bundled in the binary, and a
  file names the one it uses:
  - `import creative`: `lerp`, `map_range`, `distance`, `mag`, `smoothstep`,
    `choose`.
  - `import noise`: `noise`, `noise_seed`.
  - `import color`: `hsv`, `hsl`, `hsv_deg`, `hsl_deg`, `color_lerp`.
  - `import vec2`: `vec2`, `vec3`, `normalize`, `dot`, `cross`, `limit`,
    `rotate`.
  - `import autodiff`: `dual`, `value_of`, `deriv_of`.
  - `import json`: `json_stringify`, `json_parse`.
  - `import io`: `symbol`, `push_output`, `binding`.

  After the import the names work bare, qualified (`noise.noise_seed(1)`) and
  with method syntax (`v.normalize()`). Without it a call is an error that
  names the import (`Unknown function: lerp — … add \`import creative\``),
  from `petal check` and at run time alike. `petal fix-imports` adds the
  imports, method-syntax uses included. The natives themselves are registered
  in every Env as before, in the same order; a host needs no change beyond
  its scripts. A host module or package registered under one of these names
  (`color`, `io`, …) replaces the bundled one.
- Hosts have no implicit imports and no global natives. Run
  `petal fix-imports` over old scripts, with `-I` for the directory of any
  host package that is not bundled (`-I garden/garden-script/packages`,
  `-I integrations/petal-desktop-sdl/packages`).
  - A script that uses petal-ui names starts with `import ui`; a Garden
    panel adds `import garden`; `init.ptl` and layout scripts say
    `import garden_config`; petal-desktop-sdl's extras are `import sdl`.
    bloom's and text_layout's modules import `ui` themselves.
  - A native is reachable only through a `native fn` declaration in scope.
    A native a host registers and nothing declares cannot be called, by name
    or by method syntax; an unknown callee is `Unknown function: x` (it used
    to be looked up among the host's natives and fail with
    `Unknown builtin: x`). An embedder that calls `register_native` also
    registers a package (or module) declaring it, and its scripts import it.
  - `Env::set_implicit_imports`, `pb_vm_add_implicit_import`,
    `petal::Vm::add_implicit_import` and the wasm `set_implicit_imports` are
    removed.
  - `petal check --host`, `--native`, and `--host` on `suggest`,
    `apply-change`, `ir-equal` and `bench` are removed, with
    `typecheck::globals::HostProfile` and its name lists. `check` and `run`
    agree on every script: `petal run` of a script that imports `ui` fails at
    load with the natives it lacks and the advice to use a petal-ui runner.
  - `petal_ui::register_prelude` registers the package `ui` (modules `ui` and
    `ui/input`) instead of a module plus an implicit import; the input,
    timing and frame declarations moved from `prelude/ui.ptl` to
    `prelude/input.ptl`, which `ui` re-exports. `Headless::new` takes a
    script with its own `import ui`.
  - Garden: an `init.ptl` without `import garden_config` no longer loads;
    saving a layout or a setting adds the import when it is missing.
  - `petal ir-equal`, `suggest` and `apply-change` compile check-only, so
    they work on a script written for a host this process does not provide.
- Imports changed meaning. Run `petal fix-imports` over old code.
  - A plain `import m` binds every export of `m` bare, as well as the
    qualifier. A file's own declarations and selective imports still win;
    two plain imports that offer one name make it an error to use that name
    bare (`m.name` always works).
  - `import m: a, b` no longer binds the qualifier `m`.
  - `import m: *` is removed; `pub import m` re-exports every export of `m`
    (it used to re-export the qualifier, which nothing does now).
  - A bare first path segment is always a package: `import level` no longer
    finds `level.ptl` beside the importer (write `import ./level`), and
    `-I`/`PETAL_PATH`/`Env::add_module_path` find packages only, not loose
    files.
  - A module's name is canonical. A file under a package's module directory
    is `<package>/<path>` however it was imported, so `state` keys and
    qualified function names of a module that used to be imported flat
    (`motion::x`) are now package-qualified (`bloom/motion::x`).
  - `ModuleResolver::resolve` takes the path as written and an `Importer`
    and returns a `Result`; `ModuleSource.name` is the canonical name.
    `ImportDecl.star` is still parsed, but only so the loader can reject it.

- The hand-kept signature tables are gone: `builtins::BUILTIN_PARAMS`,
  `typecheck::globals::PETAL_UI_NATIVE_PARAMS` and `host_native_signatures`,
  and `typecheck::builtin_types::{builtin_return_type, builtin_param_slots,
  builtin_arg_order}`. Signatures come from `native fn` declarations
  (`petal::native_decl`). The checker no longer knows a petal-ui native by
  name alone: it knows the ones a module of the program declares.
- A script that uses the `ui` prelude no longer loads into an `Env` that
  lacks a petal-ui native the prelude or the script refers to; it used to
  load and fail at the first call (`Unknown builtin`). A host that composes
  its own registration has to register the input natives as well as the draw
  ones before `register_prelude`.
- `native` is a keyword directly before `fn`.

- A color literal reads as `StaticValue::Color`, not as an `{r, g, b}`
  record, and `pb_source_bindings_json` writes it as `{"color": "#ff2e88"}`.
  `Goal::should_set_value` on a list of calls in an existing binding indents
  its elements from the binding's line (two spaces, closing bracket at the
  margin) instead of four and two.
- `petal run` no longer memoizes calls by default (its policy
  is `fast-memo`): a script that runs once has no later run to replay a
  record in. Output is unchanged; pass `--policy fast` for the old behavior.
  Hosts that run a script every frame still default to `fast`.
- `petal run`, `bench`, `check` and the `show-*` and query
  commands reject an unknown option or a second source file instead of taking
  it as the file to run.
- Path-keyed `state` declared more than 5,000 calls deep is an
  error with its own message. Plain recursion may now go 20,000 deep (was
  5,000).
- `petal check --strict` fails on the four new warnings listed
  under CLI, and no longer fails on the `export` deprecation alone.
- petal-ui's `text_wrap` no longer collapses a run of spaces
  inside a row, so every row is a contiguous run of its source.
- The prelude's `wrap`, `preview` and `truncate_*` measure
  `max_chars` in characters, following `len` and `slice` (next item), so text
  with multibyte characters breaks at a different column than before.
- String offsets count characters (Unicode code points) instead of UTF-8
  bytes: `len("Óscar")` is 5 and `slice("Óscar", 0, 1)` is `"Ó"`. `s[i]` now
  indexes a string. `byte_len` and `byte_slice` keep the byte unit. See
  [String offsets](docs/standard-docs/builtins/collections/index.md#string-offsets).
- `pub` replaces `export`. `export` still parses as a deprecated spelling.
- Assigning to a binding from an outer function is a compile error. Use `var`
  and `set` for a slot that several functions write.
- `state` slots are keyed by call path instead of by name alone, so functions
  that used to share one slot through several call sites no longer do.
- `petal check` fails on unknown names and impossible calls without
  `--strict`.
- Commas are required between the elements of every delimited list.
- Modules must mark a symbol `pub` for importers to see it. The `_` prefix no
  longer makes a name private.
- The read-a-field builtin `get` was removed; `get` now reads a `var` cell.
  The `f64_array` builtin `set` was renamed `set_at`.
- `let` shadowing is lexical: a local that reuses an outer name is a new
  binding.
- List and record mutation builtins (`append`, `pop`, `set`, `swap`, `remove`)
  return a new value instead of changing their argument.
- `hsv()`/`hsl()` take hue in `[0, 1)` instead of degrees.
- The surface syntax moved from braces to keyword-and-`end` blocks.
- The graph evaluator was removed in favor of the bytecode VM.
- The top-level `petal -e` shorthand was removed; use `petal run -e`.
- `ui` widgets are not hot over the part of their rect that a clip hides,
  under a rect registered on a higher layer, or below a modal layer. A
  script that tested `hovered(r)` beside a widget to mirror its hover should
  use `ui_hot(r)`; `hovered` and `clicked` are still the raw tests.
- petal-ui hosts: `DrawCommand::Image` has three more fields (`tint`, `src`,
  `slice`) and the enum has six more variants (`Rects`, `Layer`, `Mute`,
  `CacheBegin`, `CacheEnd`, `CacheDraw`). A host that drains with
  `take_draw_commands` is never handed the six unless it asks; an exhaustive
  `match` needs an arm for them all the same. `Scenario` has a
  `target_clicks` field and `Scenario::apply` returns the target ids it could
  not find.

### Known issues

The open items are ranked in [docs/tasks/todo.md](docs/tasks/todo.md).
