# Building Apps

There are three ways to build an application on Petal:

1. **Write a pure Petal app** — only `.ptl` scripts, run by an existing integration.
2. **Extend an integration** — depend on an existing host as a library and add
   your app's delta (a custom renderer, extra native functions, an editor shell).
3. **Embed Petal in a new host** — write a new integration for your platform,
   building on the `petal` and `petal-ui` crates directly
   ([ffi.md](ffi.md) is the embedding API and
   [embedding-guide.md](embedding-guide.md) the patterns), or from C or C++
   through `petal-c-bridge` ([embedding-c.md](embedding-c.md)).

This doc explains the layering that makes those paths work and walks through
the concrete mechanics of each, using the apps in this repo as worked examples.

## The three tiers

Petal is layered so each tier depends only on the tier above it:

```
Petal Core  →  Integrations  →  Apps
```

| Tier | What lives here | Crates / packages |
|------|-----------------|-------------------|
| **Petal Core** | The language (compiler, IR, bytecode VM) and the shared interactivity layer (normalized input, the draw-command vocabulary, the `ui` package scripts import). | [`core/`](../../core/) (`petal`), [`core-stdlib/ui/`](../../core-stdlib/ui/) (`petal-ui`) |
| **Integrations** | Reusable *hosts* that embed Petal Core for one platform. Own platform *policy* (windowing, event loop, rasterization, file IO). | [`integrations/petal-desktop-sdl`](../../integrations/petal-desktop-sdl/) (native SDL2), [`integrations/petal-web-canvas`](../../integrations/petal-web-canvas/) (WASM + canvas), [`integrations/petal-web-html`](../../integrations/petal-web-html/) (WASM + DOM), [`integrations/petal-c-bridge`](../../integrations/petal-c-bridge/) (C ABI and C++ wrapper, for a host that brings its own platform) |
| **Apps** | Full runnable applications that load Petal source: your programs, built on top of an integration. [`examples/custom-apps/`](../../examples/custom-apps/) holds worked examples, and [Garden](../../garden/README.md) is the largest app in the repo. | [`examples/custom-apps/`](../../examples/custom-apps/), [`garden/`](../../garden/README.md) |

Each integration documents itself in a README next to its code under
[`integrations/`](../../integrations/), and
[examples/README.md](../../examples/README.md) lists the runnable apps.

**The rule:** an app depends on an integration (and, through it, on Core). It
should not re-implement host code an integration already provides, and it
should not embed Petal Core directly when an integration for its platform
exists.

## Two shapes of app

Pick the lightest shape that works.

### Shape A — Pure-Petal app (no host code)

Your app is only `.ptl` files (plus assets and a launch script). It runs on an
integration's **existing binary/host unchanged**; all app logic is in Petal.
This is the ideal — zero host code to maintain.

`examples/custom-apps/side-scroller` is the model. It has no Rust and no TS: `game.ptl`,
`editor.ptl`, level files, and a launch script that points the `petal-sdl`
binary at its script:

```bash
# examples/custom-apps/side-scroller/run-game.sh (abridged)
SDL_DIR="$REPO/integrations/petal-desktop-sdl"
BIN="$SDL_DIR/target/debug/petal-sdl"
[ -x "$BIN" ] || ( cd "$SDL_DIR" && cargo build )   # build the integration if needed
exec "$BIN" side-scroller/game.ptl --width 960 --height 600 --title "Petal Runner"
```

**Choose Shape A when** the integration already exposes every native the app
needs (drawing, input, timing, and whatever app-specific natives it registers).
Most 2D games and canvas sketches fit here.

The script says what it uses with imports: `import ui` for drawing and input,
the integration's own package for its extras (`import sdl` on petal-sdl,
`import garden` in a Garden panel), bundled libraries such as `import bloom`,
and the builtin packages (`import vec2`, `import noise`, …). Give the app
directory a `petal.toml` that lists the integration's interface package as a
path dependency and the stock `petal lint` and the language server check the
scripts with no flag ([Modules and packages](../standard-docs/modules/index.md)); `petal run` itself cannot
run a script that imports a host interface.

### Shape B — App that extends an integration (thin host delta)

Your app needs host capabilities the integration doesn't provide — a different
renderer, extra native functions, an editor/debug shell. It **depends on the
integration as a library/package** and adds only its delta on top. It never
copies the integration's shared code.

`examples/custom-apps/diagram-canvas` is the model on the web side: it consumes
`petal-web-canvas` for the WASM runtime, canvas renderer, and input plumbing,
and adds only a CodeMirror editor and a pause/step debug protocol.

**Choose Shape B when** you need custom host code, but design it so the *shared*
part stays in the integration and only the *specific* part lives in the app.

Natives the app adds are reachable from scripts only through a declaration,
so the delta includes an **interface package**: a directory with a
`petal.toml` and a `.ptl` file of `pub native fn` declarations (plus anything
the host writes in Petal over them), registered after the natives and
announced with `env.provides_package(name)`. `petal-fps` keeps its in
`packages/fps/`; scripts write `import fps`. See
[Host interface packages](../standard-docs/modules/embedding.md#host-interface-packages).

## Mechanism: Web (WASM + TypeScript)

Web integrations are a Rust WASM crate (built with `wasm-pack`) plus a
TypeScript host, wired together by Vite. Apps consume them as an npm package —
in this repo, through an **npm workspace**; an out-of-tree app can depend on
the integration package the same way. The `PetalRuntime` API the TypeScript
hosts drive is in [embedding-web.md](embedding-web.md).

### How `diagram-canvas` consumes `petal-web-canvas`

**1. Workspace wiring.** The root `package.json` lists both the integration and
the app as workspaces, so the integration is symlinked into `node_modules` and
importable by name:

```jsonc
// package.json (repo root)
"workspaces": [
  "integrations/petal-web-canvas",
  "examples/custom-apps/diagram-canvas"
]
```

**2. The integration publishes an entry point.** It adds an `exports` map and a
barrel `src/index.ts`. The `pkg/*` subpath exposes the built WASM so consumers
get it transitively:

```jsonc
// integrations/petal-web-canvas/package.json
"exports": {
  ".": "./src/index.ts",
  "./pkg/*": "./pkg/*"
}
```

```ts
// integrations/petal-web-canvas/src/index.ts
export { PetalCanvas } from "./runtime.js";
export { renderCommands } from "./canvas-renderer.js";
export { InputTracker } from "./input.js";
export { default as initRuntime, PetalRuntime } from "../pkg/petal_web_canvas.js";
```

**3. The app depends on it and imports by name.** No relative reach across the
tree:

```jsonc
// examples/custom-apps/diagram-canvas/package.json
"dependencies": { "petal-web-canvas": "*" }
```

```ts
// examples/custom-apps/diagram-canvas/src/main.ts
import { PetalCanvas } from "petal-web-canvas";
```

The app keeps **no** WASM crate, renderer, or input code of its own. Vite
(with `vite-plugin-wasm`) transpiles the linked workspace source and bundles the
integration's `.wasm` transitively — no extra config was needed.

### Extension hooks, not forks

When the app needs to influence the integration's frame loop, add small,
**backward-compatible, default-inert hooks** to the integration rather than
letting the app fork the loop. `diagram-canvas` needs pause/step and a
per-frame callback, so `PetalCanvas` grew:

```ts
// on the shared PetalCanvas — no-ops unless a host sets them
frameGate: ((realDt: number) => number | null) | null = null;  // return null to skip a frame
onFrameComplete: (() => void) | null = null;
runOneFrame(dt: number): string { /* drive one frame, bypassing the gate */ }
stop(): void { /* halt the rAF loop */ }
```

The app wires them from the outside; `petal-web-canvas`'s own app leaves them
unset and behaves exactly as before:

```ts
const debug = new DebugController();
const petal = new PetalCanvas();
petal.frameGate = (dt) => debug.shouldRunFrame(dt);   // pause/step gating
petal.onFrameComplete = () => panel.refreshIfVisible();
```

Guideline: a hook must be a no-op when unset, and must not change the
integration app's behavior. If you can't express the app's need as an inert
hook, that's a signal the capability belongs *in* the integration for everyone.

### Building (web)

- `npm ci` at the **repo root** installs the whole workspace.
- Build the integration's WASM first, then your app:
  ```bash
  npm run build:wasm --workspace integrations/petal-web-canvas
  npm run build      --workspace integrations/petal-web-canvas
  npm run build      --workspace examples/custom-apps/diagram-canvas
  ```

## Mechanism: Desktop (Rust + SDL) — the SDL track

`petal-desktop-sdl` is a lib + bin crate. The library is the reusable host; the
`petal-sdl` binary is a thin CLI over it. Three apps in this repo build on it:

- `side-scroller` is **Shape A** — it launches the binary unchanged.
- `petal-fps` is **Shape B** — it depends on the library and adds only its
  delta (a software-framebuffer 3D rasterizer and the `triangle3d` native
  family): one small `Host` impl plus its rasterizer and font.
- [`petal-fantasy-nes`](../../examples/custom-apps/petal-fantasy-nes/) is **Shape B at the
  integration tier** — an NES-style fantasy console whose "carts" are `.ptl`
  scripts. Its delta is two emulated chips (a PPU-shaped tile/sprite rasterizer
  and an APU-shaped sound chip), the natives that feed them, and a Petal-source
  package its carts import (`import nes`); the window, loop, timing, input,
  hot reload and agent/headless/screenshot modes are all inherited. It is a
  *reusable host for many scripts* rather than one app, and it is the example
  to read for two things `petal-fps` does not exercise: a host that owns
  **audio** (`on_sdl_init` to open the device, `end_frame` to fill it, and
  Petal functions called *by* the host to synthesize samples), and a host that
  ships a **library written in Petal** rather than in Rust. See its
  [design](../../examples/custom-apps/petal-fantasy-nes/docs/design.md) and
  [LANGUAGE_NOTES](../../examples/custom-apps/petal-fantasy-nes/LANGUAGE_NOTES.md).

### The design: one `Host` trait over a generic loop

**1. lib + bin split.** The crate has a `lib.rs`; `main.rs` is a thin CLI:

```toml
# integrations/petal-desktop-sdl/Cargo.toml
[lib]
name = "petal_sdl"
path = "src/lib.rs"

[[bin]]
name = "petal-sdl"
path = "src/main.rs"
```

The library owns everything reusable: `GameConfig`, the run entry points
(`run_game`/`run_agent`/`run_headless`/`run_screenshot`/`run_record`), SDL event
→ `petal_ui` input translation, the agent JSON protocol, PNG encoding, the
hot-reload watcher, and the font ladder + SDL-canvas renderer.

**2. The `Host` trait is the app seam** (`src/game_loop.rs`). One `Host` bundles the axes apps actually vary — the natives a script can call, how
a live frame is painted, and how a frame is captured to pixels/JSON — with inert
defaults for the rest (browser hooks, per-frame prep, draw stats):

```rust
pub trait Host {
    fn register(&mut self, env: &mut Env);                       // natives + their interface package
    fn present(&mut self, canvas: &mut Canvas<Window>, env: &mut Env) -> Result<(), String>;
    fn render_image(&mut self, env: &mut Env, stack: StackKey, w: u32, h: u32)
        -> Result<RgbImage, String>;                             // screenshot/record/agent
    // + default-inert hooks: on_sdl_init, default_source, on_program_loaded,
    //   prepare_frame, frame_gating, draw_commands_json, draw_stats, on_escape,
    //   after_frame, end_frame, and present_commands / render_commands_image /
    //   supports_timeline for a host that can draw a recorded command list,
    //   and subpixel / present_frame / render_frame_image for one that draws
    //   fractional coordinates
}
```

A host that draws at fractional positions answers `true` from
`subpixel()`: it registered the draw natives with
`DrawOptions { subpixel: true, .. }` and renders `FrameCommand`s (see
"Sub-pixel coordinates" in
[`core-stdlib/ui/docs/host-contract.md`](../../core-stdlib/ui/docs/host-contract.md)).
The timeline then records each frame with `take_frame_commands_traced` and
hands the host `present_frame` (a recorded frame, for the window) and
`render_frame_image` (the same, to pixels, for a frozen `screenshot`) in
place of `present_commands` and `render_commands_image`. Both default to
truncating the frame to whole pixels and calling the whole-pixel method, so
a host only overrides them to draw the fractions. The binary's `--subpixel`
flag turns this on for `DefaultHost`.

The generic loop drives it:

```text
poll events → input.begin_frame(dt) → bind frame_info/input → [frame gate] → env.run → host.present
```

The frame gate is the runtime's `Env::run_needed`: with every input bound, a
frame whose inputs are what the last run read (and whose last run settled) is
skipped and the last frame is presented again. Every host does this the same
way; see [../dev/frame-gate.md](../dev/frame-gate.md) for what is recorded and what
a host that feeds a native from its own data must report.

`DefaultHost` (the binary)
renders `petal-ui` draw commands to an SDL canvas and adds the example browser +
file I/O; `FpsHost` renders its framebuffer through a streaming texture and
registers its 3D natives. Both leave the loop untouched.

**3. The frame contract is identical to the web hosts'**, so behavior is
portable.

### Extend the shared layer, don't special-case the app

Example: `petal-fps` needed relative-mouse deltas (mouselook) and pointer grab —
neither existed in `petal-ui`. Because those are generally useful (any
pointer-locked game wants them), they went **into `petal-ui`**, not into the
app: an `InputEvent::MouseRelative`, `mouse_dx()`/`mouse_dy()` natives, and
`grab_mouse()`/`release_mouse()` with a `take_mouse_grab` drain the loop honors
via SDL relative-mouse mode. Every host — web included — now gets them for free.
The general rule: a capability an app needs belongs in the layer below it
(§"Extension hooks, not forks").

`petal-fantasy-nes` added three more hooks the same way: `Host::on_sdl_init(&sdl)`
so a host can open the audio device, `Host::end_frame(&mut env)`, called in
*every* run mode so a host can drain its own buffers with no window, and SDL
`GameController` events folded into the existing normalized key stream. All
three default to inert, and gamepad support arrives for free in every
`petal-sdl` app.

### What is shared vs. custom in petal-fps (scope guide)

| Concern | Shared (`petal-sdl` lib / `petal-ui`) | Custom (stays in `petal-fps`) |
|---------|----------------------------------|-------------------------------|
| Window + event loop | ✅ | |
| SDL event → input translation (incl. relative mouse) | ✅ | |
| Agent protocol / headless / screenshot / record | ✅ | |
| Hot-reload file watcher | ✅ | |
| Input / timing / grab natives | ✅ (`petal-ui`) | |
| Renderer | default SDL-canvas impl (`DefaultHost`) | framebuffer + 3D rasterizer (`FpsHost::present`/`render_image`) |
| Draw native functions | default `petal-ui` set | `triangle3d`/`sky_gradient`/… (`native_fns`) |
| Camera / projection / scene | | ✅ (in Petal) |

### Building (desktop)

- The crates are standalone (`cargo build --manifest-path <crate>/Cargo.toml`),
  not a Cargo workspace. A Shape B app carries a path (or git) dependency on
  the integration — e.g. `petal-fps` declares
  `petal-sdl = { path = "../../../integrations/petal-desktop-sdl" }` and
  `petal-ui = { path = "../../../core-stdlib/ui/native" }` — and building the app builds the
  library transitively.
- Building either crate needs SDL2; on Homebrew macOS, set
  `LIBRARY_PATH=/opt/homebrew/lib` for the linker (see the petal-sdl notes).

## Choosing an approach for a new app — checklist

1. **Does an integration for this platform already exist?**
   - Yes, and it exposes every native you need → **Shape A**: write `.ptl` + a
     launch script. Stop.
   - Yes, but you need custom host code → **Shape B**: depend on the integration
     (npm package for web; `path`/git lib dep for Rust) and add only the delta.
   - No integration for the platform → you are writing a *new integration*, not
     an app. Build on the `petal` + `petal-ui` crates, model it on an existing
     integration, and see [ffi.md](ffi.md) for the embedding API (natives,
     values, host channels, the per-frame contract). A C or C++ engine does
     the same through [`petal-c-bridge`](embedding-c.md).
2. **Is a capability you need generally useful?** Add it to the integration
   (or to `petal-ui`, if it's cross-platform — e.g. a new draw command belongs
   in `core-stdlib/ui/native/src/draw.rs`, not one host). Don't special-case it in the app.
3. **Can the app's influence on the host be an inert hook?** If yes, add the
   hook to the integration. If no, the capability probably belongs in the
   integration for all consumers.

## Verifying your app

Build proves compilation; it does not prove the app still *renders*. Exercise
the real runtime after any structural change:

- **petal-web-canvas / diagram-canvas** — `npm run dev --workspace <app>`, open
  the page, and drive it. `diagram-canvas` exposes a debug WebSocket that the
  `petal-diagram-canvas` MCP tools speak (`DiagramStep`, `DiagramScreenshot`,
  `DiagramCaptureDrawCommands`, `DiagramState`); use them to confirm live
  frames, speculative capture, and state introspection. Note: `requestAnimationFrame`
  is throttled in a backgrounded tab, so a live frame counter may sit at 0 in
  headless checks — drive frames with `DiagramStep` to bypass it.
- **petal-desktop-sdl / SDL apps** — run headless/agent mode over the stdin
  JSON protocol, or `--screenshot out.png` to render N frames and write a PNG.
  See [agent-protocol.md](../../integrations/petal-desktop-sdl/docs/agent-protocol.md).

A subtle regression to watch for: capabilities that only your app exercises.
If a code path in the integration only ever runs when your app drives it, test
it from your app — and when you find a bug there, fix it in the integration
(where every consumer benefits), not with a workaround in the app.

## Related docs

- [FFI / Embedding](ffi.md) — the Rust embedding API: registering natives, the value model, host channels.
- [Embedding guide](embedding-guide.md) — host patterns built on that API.
- [Embedding in C and C++](embedding-c.md) — the `petal-c-bridge` C ABI and C++ wrapper.
- [Text and fonts](text-and-fonts.md) — what a host publishes so scripts can measure text.
- [Architecture](../dev/Architecture.md) — Core internals (IR, bytecode VM, state).
- [petal-ui](../../core-stdlib/ui/) — the shared input and draw contract every host implements, and the `ui` package scripts import.
- [Modules and packages](../standard-docs/modules/index.md) — imports, interface packages, `petal.toml` and dependencies.
- [petal-desktop-sdl agent protocol](../../integrations/petal-desktop-sdl/docs/agent-protocol.md) and [game-dev guide](../../integrations/petal-desktop-sdl/docs/game-dev-guide.md).
- [Debug protocol](../dev/debug-protocol.md) — shared by petal-sdl and petal-diagram-canvas.
