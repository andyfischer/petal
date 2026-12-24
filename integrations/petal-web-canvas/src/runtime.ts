/** PetalCanvas — wraps PetalRuntime for canvas-based frame-loop execution. */

import init, { PetalRuntime } from "../pkg/petal_web_canvas.js";
import { onImageLoad, renderCommands, type DrawCommand } from "./canvas-renderer";
import { decodeDrawCommands, decodeFrameCommands } from "./draw-wire";
import { InputTracker } from "./input";
import { bindFontMetrics } from "./text-metrics";

/** How a `PetalCanvas` is built. Every field defaults to the old behaviour. */
export interface PetalCanvasOptions {
  /**
   * Keep a script's fractional coordinates (default false: every coordinate
   * is truncated to whole pixels, as ever). Curves, strokes and polygons then
   * draw at sub-pixel positions; the rect family (rects, gradients, shadows,
   * images, text positions, offscreen-canvas draws) stays whole pixels so
   * touching rects meet without a seam. A script changes that with
   * `pixel_snap(true)` (snap everything: pixel art) or `pixel_snap(false)`
   * (snap nothing). See core-stdlib/ui/docs/host-contract.md,
   * "Sub-pixel coordinates".
   */
  subpixel?: boolean;
}

export class PetalCanvas {
  runtime: PetalRuntime | null = null;
  /** Built with `{ subpixel: true }`: frames drain with fractions. */
  readonly subpixel: boolean;
  private stackId: number | null = null;
  canvas: HTMLCanvasElement | null = null;
  private ctx: CanvasRenderingContext2D | null = null;
  private input = new InputTracker();
  private animId: number | null = null;
  private resizeObserver: ResizeObserver | null = null;
  frameCount = 0;
  private lastTime = 0;
  private errorEl: HTMLElement | null = null;
  private currentSource = "";
  private errored = false;

  // --- Host→script prop feed (built on set_state_json) ---
  //
  // A generic, one-way data channel: the host stages named props, and each
  // frame — just before the run — every prop whose value changed is pushed
  // into the script's like-named `state` variable. This is the "controlled
  // prop" model: the host owns the value, the script reads it. Because
  // `set_state` writes committed state and `reset_stack` preserves it, a prop
  // set before the first run also wins over the script's `state x = <init>`
  // initializer, so the script never flashes a default.
  //
  //   host (TS):    canvas.setProp("cubeState", cube)   // any JSON value
  //   script (ptl): state cubeState = {}                // read each frame
  //
  /** Last JSON pushed per prop — the dirty-check baseline. */
  private propBaseline = new Map<string, string>();
  /** Props changed since the last flush, awaiting the next frame. */
  private propPending = new Map<string, string>();
  /** Prop names already warned about (missing `state` var), to avoid spam. */
  private propWarned = new Set<string>();

  /**
   * Optional frame gate. Given the real elapsed dt, return the dt to run the
   * frame with, or `null` to skip the frame body while keeping the rAF loop
   * alive. Defaults to clamping dt at 0.1s. Hosts (e.g. a debug pause/step
   * controller) can override it.
   */
  frameGate: ((realDt: number) => number | null) | null = null;

  /** Optional callback invoked after each frame renders (debug panels use it). */
  onFrameComplete: (() => void) | null = null;
  /** The most recent frame's draw commands; served again by a gated frame. */
  private lastCommands: DrawCommand[] = [];
  /** The pointer's shape the script last asked for (`set_cursor`). */
  private cursor = "default";
  /** Frames that ran the script / frames the gate skipped. */
  framesRun = 0;
  framesSkipped = 0;

  constructor(options: PetalCanvasOptions = {}) {
    this.subpixel = options.subpixel ?? false;
  }

  async init(): Promise<void> {
    await init();
    this.runtime = this.subpixel ? PetalRuntime.with_subpixel(true) : new PetalRuntime();
    this.input.setRuntime(this.runtime);
    // Teach the runtime what the browser's fonts actually measure, so
    // `text_width()` agrees with what `fillText` draws.
    bindFontMetrics(this.runtime);
  }

  /**
   * Stage a host-owned prop for the script. `value` is any JSON-serializable
   * value; it's pushed into the script's `state <name>` variable just before
   * the next frame runs. Pushes are deduped by serialized value, so calling
   * this every frame with an unchanged value costs nothing. Safe to call
   * before `load()` — staged props flush on the first frame.
   *
   * The script must declare `state <name> = <default>`; if it doesn't, the
   * push is skipped and warned once (the script simply won't see the prop).
   */
  setProp(name: string, value: unknown): void {
    const json = JSON.stringify(value ?? null);
    if (this.propBaseline.get(name) === json) {
      this.propPending.delete(name); // reverted to the last-pushed value
      return;
    }
    this.propPending.set(name, json);
  }

  /** Stage several props at once — `setProp` for each key. */
  setProps(props: Record<string, unknown>): void {
    for (const [name, value] of Object.entries(props)) this.setProp(name, value);
  }

  /**
   * Read the script's committed state back as a plain object keyed by state
   * variable name. The inverse of `setProp`, for hosts that need to observe
   * script-owned state (debug panels, two-way sync). Returns `{}` before a
   * program is loaded.
   */
  getState(): Record<string, unknown> {
    if (!this.runtime || this.stackId === null) return {};
    try {
      return JSON.parse(this.runtime.get_state_json());
    } catch {
      return {};
    }
  }

  /**
   * Push every pending prop into the script's committed state. Called once per
   * frame, before `reset_and_run` (which preserves state). A prop naming a
   * non-existent `state` var throws from the runtime; we warn once and drop it
   * so one bad name can't stall the others or spam the console.
   */
  private flushProps(): void {
    if (!this.runtime || this.stackId === null || this.propPending.size === 0) return;
    for (const [name, json] of this.propPending) {
      try {
        this.runtime.set_state_json(name, json);
        this.propBaseline.set(name, json);
      } catch (err) {
        if (!this.propWarned.has(name)) {
          this.propWarned.add(name);
          console.warn(`[petal] setProp("${name}") skipped: ${String(err)}`);
        }
      }
    }
    this.propPending.clear();
  }

  // --- Packages and host interfaces -------------------------------------
  //
  // The page has no filesystem, so libraries reach a script from memory.
  // Call these after `init()` and before `load()`. See docs/standard-docs/modules/index.md
  // ("Bundles") and docs/standard-docs/modules/embedding.md ("Host interface packages").

  /** Register one in-memory module: later programs can `import <name>`. */
  registerModule(name: string, source: string): void {
    if (!this.runtime) throw new Error("Runtime not initialized");
    this.runtime.register_module(name, source);
  }

  /**
   * Register a whole package from memory. `modules` maps package-relative
   * module names (`menu`, `ui/menu`) to source text; a `"petal.toml"` entry
   * is the package's manifest. This is the shape of each
   * `packages[i].modules` object `petal package bundle` emits.
   */
  registerPackage(name: string, modules: Record<string, string>): void {
    if (!this.runtime) throw new Error("Runtime not initialized");
    this.runtime.register_package(name, JSON.stringify(modules));
  }

  /**
   * Register every package of a `petal package bundle` output (the parsed JSON), so
   * its entry can then be passed to `load()`.
   */
  registerBundle(bundle: {
    packages: { name: string; modules: Record<string, string> }[];
  }): void {
    for (const pkg of bundle.packages) this.registerPackage(pkg.name, pkg.modules);
  }

  /**
   * Announce that this page provides the host interface `name` at `version`
   * (`"0.4.0"`). A package whose manifest says `[requires] name = ">=…"`
   * loads only where the interface is provided.
   */
  provides(name: string, version: string): void {
    if (!this.runtime) throw new Error("Runtime not initialized");
    this.runtime.provides(name, version);
  }

  /** The interfaces this runtime provides, name to version (always `core`). */
  providedInterfaces(): Record<string, string> {
    if (!this.runtime) return {};
    return JSON.parse(this.runtime.provided_interfaces());
  }

  /**
   * Check the runtime's registered natives against its interface packages:
   * every declared native is registered and vice versa. Returns `""` when
   * they agree, else a description of what differs.
   */
  verifyInterface(packages: string[]): string {
    if (!this.runtime) throw new Error("Runtime not initialized");
    return this.runtime.verify_interface(packages.join(","));
  }

  load(source: string): void {
    if (!this.runtime) throw new Error("Runtime not initialized");
    this.currentSource = source;

    // A previous WASM panic poisons the module — surface a clear message.
    if (this.errored) {
      this.showError(
        "Previous script panicked — reload the page to recover.\n(WASM cannot be re-entered after an unreachable trap.)",
      );
      return;
    }

    try {
      const programId = this.runtime.load_program(source);
      this.stackId = this.runtime.create_stack(programId);
    } catch (err: any) {
      this.showError(String(err));
      return;
    }

    // A fresh stack starts with empty state, so re-stage every known prop to
    // push onto it. Clear the missing-var warnings too — the reloaded program
    // may now declare a `state` var it previously lacked.
    for (const [name, json] of this.propBaseline) this.propPending.set(name, json);
    this.propBaseline.clear();
    this.propWarned.clear();

    this.errored = false;
    this.frameCount = 0;
    this.lastTime = performance.now();
    this.clearError();

    if (this.animId === null) this.loop();
  }

  start(canvas: HTMLCanvasElement, errorEl?: HTMLElement): void {
    if (canvas !== this.canvas) this.cursor = "default";
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d")!;
    this.errorEl = errorEl ?? null;
    this.input.attach(canvas);
    this.resizeCanvas();

    this.resizeObserver?.disconnect();
    this.resizeObserver = new ResizeObserver(() => this.resizeCanvas());
    this.resizeObserver.observe(canvas.parentElement ?? canvas);

    // An image that finishes loading changes what an unchanged frame draws,
    // so the gate must let the next one repaint.
    onImageLoad(() => {
      if (this.runtime && this.stackId !== null) this.runtime.invalidate_frame(this.stackId);
    });

    this.lastTime = performance.now();
    this.loop();
  }

  resize(): void {
    this.resizeCanvas();
  }

  /**
   * Make the next frame run and repaint even if the frame gate would skip
   * it (something the runtime cannot see changed: edit mode turned emit
   * tracing on and needs a traced frame).
   */
  invalidate(): void {
    if (this.runtime && this.stackId !== null) this.runtime.invalidate_frame(this.stackId);
  }

  /** The draw commands of the frame on screen. */
  get commands(): DrawCommand[] {
    return this.lastCommands;
  }

  private resizeCanvas(): void {
    if (!this.canvas) return;
    // Assigning a canvas size clears it, so a frame the gate would otherwise
    // skip (a script that never reads the dimensions) must repaint.
    if (this.runtime && this.stackId !== null) this.runtime.invalidate_frame(this.stackId);
    const wrap = this.canvas.parentElement;
    if (wrap) {
      this.canvas.width = wrap.clientWidth;
      this.canvas.height = wrap.clientHeight;
    } else {
      this.canvas.width = window.innerWidth;
      this.canvas.height = window.innerHeight;
    }
  }

  private loop = (): void => {
    this.animId = requestAnimationFrame(this.loop);

    if (!this.runtime || this.stackId === null || !this.ctx || !this.canvas) return;
    if (this.errored) return;

    const now = performance.now();
    const realDt = (now - this.lastTime) / 1000;
    this.lastTime = now;

    const dt = this.frameGate ? this.frameGate(realDt) : Math.min(realDt, 0.1);
    if (dt === null) return; // gated off (e.g. paused) — skip body, keep rAF alive

    this.runFrame(dt);
  };

  /**
   * Run one frame with an explicit dt and return its draw commands.
   * Used by the loop and by debug stepping (which drives frames while the
   * loop is gated off). Bypasses the frame gate.
   */
  runOneFrame(dt: number): DrawCommand[] {
    return this.runFrame(dt);
  }

  /** Stop the animation loop and stop watching the canvas for resizes. */
  stop(): void {
    if (this.animId !== null) {
      cancelAnimationFrame(this.animId);
      this.animId = null;
    }
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
  }

  private runFrame(dt: number): DrawCommand[] {
    if (!this.runtime || this.stackId === null || !this.ctx || !this.canvas) return [];
    if (this.errored) return [];

    try {
      // Stage timing/dimensions first (begin_frame advances the input clock by
      // dt to promote this frame's pending input edges), then run.
      // Absolute clock in seconds since page load (monotonic, read fresh — not
      // an accumulation of dt), backing time()/elapsed() in the script.
      const time = performance.now() / 1000;
      this.runtime.set_frame_info(
        dt,
        time,
        this.frameCount,
        this.canvas.width,
        this.canvas.height,
      );
      this.runtime.begin_frame();
      // Push host-owned props into committed state, then run. reset_and_run's
      // reset preserves state, so the values reach this frame's run.
      this.flushProps();
      // The frame gate: if nothing the last run read has changed, the last
      // frame's commands are this frame's — skip the run and the repaint
      // (the canvas keeps what it shows).
      if (!this.runtime.frame_needed(this.stackId)) {
        this.frameCount++;
        this.framesSkipped++;
        this.onFrameComplete?.();
        return this.lastCommands;
      }
      this.runtime.reset_and_run(this.stackId);
      this.showCursor(this.runtime.take_cursor());
      this.frameCount++;
      this.framesRun++;

      const commands = this.subpixel
        ? decodeFrameCommands(
            this.runtime.take_draw_buffer_subpixel(),
            this.runtime.draw_strings(),
            this.runtime.draw_sub_indices(),
            this.runtime.draw_pixel_snap_indices(),
          )
        : decodeDrawCommands(this.runtime.take_draw_buffer(), this.runtime.draw_strings());
      this.lastCommands = commands;
      renderCommands(this.ctx, commands, this.canvas.width, this.canvas.height);

      this.clearError();
      this.onFrameComplete?.();
      return commands;
    } catch (err: any) {
      this.showError(String(err));
      this.errored = true;
      return [];
    }
  }

  /**
   * Give the canvas the pointer shape the script asked for. Only a change
   * touches the style, and the default shape clears it, so a page's own
   * cursor stands under a script that never asks for one.
   */
  private showCursor(name: string): void {
    if (!this.canvas || name === this.cursor) return;
    this.cursor = name;
    this.canvas.style.cursor = name === "default" ? "" : name;
  }

  private showError(msg: string): void {
    // With nowhere on the page to show it, a broken script would be invisible.
    if (!this.errorEl) {
      console.error(`[petal] ${msg}`);
      return;
    }

    const match = msg.match(/\[line (\d+)(?:, column (\d+))?\]/);
    const line = match ? parseInt(match[1], 10) : null;

    if (line !== null && this.currentSource) {
      const lines = this.currentSource.split("\n");
      const start = Math.max(0, line - 4);
      const end = Math.min(lines.length, line + 3);

      let snippetHtml = "";
      for (let i = start; i < end; i++) {
        const lineNum = i + 1;
        const escaped = lines[i]
          .replace(/&/g, "&amp;")
          .replace(/</g, "&lt;")
          .replace(/>/g, "&gt;");
        const cls = lineNum === line ? ' class="error-line"' : "";
        snippetHtml += `<div${cls}><span class="line-num">${String(lineNum).padStart(3)}</span> ${escaped}</div>`;
      }
      const cleanMsg = msg.replace(/\s*\[line \d+(?:, column \d+)?\]/, "");
      this.errorEl.innerHTML =
        `<div class="error-header">${cleanMsg.replace(/</g, "&lt;")} <span class="error-loc">line ${line}</span></div>` +
        `<div class="error-source">${snippetHtml}</div>`;
    } else {
      this.errorEl.textContent = msg;
    }
    this.errorEl.style.display = "block";
  }

  private clearError(): void {
    if (this.errorEl) this.errorEl.style.display = "none";
  }
}
