//! The generic desktop game loop, shared by every SDL host.
//!
//! The loop owns *platform policy* — SDL init, the window and canvas, the event
//! pump, frame timing, the agent/headless/screenshot/record entry points, hot
//! reload, and pointer-grab handling — and drives a [`Host`] for the parts that
//! vary between apps: which natives a script can call, how a frame is painted,
//! and how a frame is captured to pixels/JSON. The default binary supplies
//! [`crate::default_host::DefaultHost`] (an SDL-canvas renderer over the
//! `petal-ui` draw vocabulary); other apps (e.g. `petal-fps`) supply their own
//! `Host` and drop all of this scaffolding.
//!
//! Every host follows the same frame contract as the web hosts, so behavior is
//! portable:
//!
//! ```text
//! poll events → input.begin_frame(dt) → bind frame_info/input → [gate]
//!   → env.run → host.end_frame → host.present
//! ```

use std::path::Path;
use std::sync::mpsc;
use std::time::Instant;

use image::RgbImage;
use sdl2::render::Canvas;
use sdl2::video::Window;

use petal::env::Env;
use petal::program::ProgramId;
use petal::stack::StackKey;

use petal_ui::draw::{DrawCommand, FrameCommand, clear_draw_commands};
use petal_ui::input::{InputState, bind_frame_info, bind_input, bind_time, dimensions, take_mouse_grab};
use petal_ui::wake::Wake;

use crate::timeline::Timeline;

use crate::input::{Gamepads, poll_sdl_events_with_gamepads};
use crate::protocol::{self, ClockSource, Command, Response};
use crate::watcher::{check_hot_reload, setup_watcher};

/// Window + mode configuration shared by every run entry point.
pub struct GameConfig {
    pub width: u32,
    pub height: u32,
    pub title: String,
    pub hot_reload: bool,
    /// Record a timeline of forked executions for rewind / scrub / replay
    /// (see [`crate::timeline`]). Needs a host that can present a command
    /// list ([`Host::present_commands`]).
    pub timeline: bool,
    /// How many frames the timeline keeps.
    pub history: usize,
}

impl GameConfig {
    pub fn new(width: u32, height: u32, title: impl Into<String>) -> Self {
        Self {
            width,
            height,
            title: title.into(),
            hot_reload: true,
            timeline: true,
            history: DEFAULT_HISTORY,
        }
    }
}

/// Ten seconds at 60 fps.
pub const DEFAULT_HISTORY: usize = 600;

/// A request to (re)load a different script into the running host — the
/// mechanism behind an example browser's "launch" and "return to browser".
pub struct ScriptSwitch {
    pub source: String,
    /// The on-disk path, when the source came from a file (so it can `import`
    /// siblings and hot-reload). `None` for an embedded source (e.g. a browser).
    pub path: Option<String>,
}

/// What the Escape key does in windowed interactive mode.
pub enum EscapeAction {
    Quit,
    Switch(ScriptSwitch),
}

/// The per-app seam. Everything a host must provide to run on this loop; every
/// method beyond the three required ones has an inert default, so a minimal
/// host is small. Hosts must not re-implement the loop, event translation,
/// protocol, or watcher — those live here.
pub trait Host {
    /// Register this host's natives, prelude, and modules into a fresh `Env`.
    /// Called once, before any program is loaded.
    fn register(&mut self, env: &mut Env);

    /// Called immediately after `sdl2::init()`, in the run modes that create an
    /// SDL context at all (windowed interactive and windowed agent). This is
    /// where a host opens subsystems the loop doesn't own — an audio device
    /// ([`crate::audio::AudioOutput`]), haptics, extra windows — without having
    /// to re-implement the loop to get at the `Sdl` handle. The headless,
    /// screenshot, and record modes never init SDL and never call this, so
    /// anything opened here must be optional to the host's operation.
    fn on_sdl_init(&mut self, _sdl: &sdl2::Sdl) {}

    /// Whether the window should get a full-resolution drawable on a HiDPI
    /// screen (`allow_highdpi`). Answer `true` only if `present` paints at the
    /// drawable size with the frame scaled to it (see [`crate::hidpi`]); a
    /// host that draws in window points into a 2× drawable fills only its
    /// top-left quarter. Default: `false`, the 1× drawable macOS magnifies.
    fn high_dpi(&self) -> bool {
        false
    }

    /// Paint the live frame's draw output (drained from `env`'s default draw
    /// buffer) to the window and present. Windowed modes only.
    fn present(&mut self, canvas: &mut Canvas<Window>, env: &mut Env) -> Result<(), String>;

    /// Paint an already-drained command list and present. The timeline drains
    /// the frame itself (it needs the emit attribution alongside the commands)
    /// and hands the host the list plus its overlay, so a host that renders the
    /// `petal-ui` vocabulary implements this and answers `true` from
    /// [`supports_timeline`](Self::supports_timeline). The default declines.
    fn present_commands(
        &mut self,
        _canvas: &mut Canvas<Window>,
        _commands: Vec<DrawCommand>,
    ) -> Result<(), String> {
        Err("this host cannot present a command list".to_string())
    }

    /// Whether this host drains sub-pixel frames: it registered the draw
    /// natives with `DrawOptions { subpixel: true, .. }` and renders
    /// [`FrameCommand`]s. When `true`, the timeline records each frame with
    /// `take_frame_commands_traced` and hands the host
    /// [`present_frame`](Self::present_frame) /
    /// [`render_frame_image`](Self::render_frame_image) instead of the
    /// whole-pixel methods. Default: `false`.
    fn subpixel(&self) -> bool {
        false
    }

    /// [`present_commands`](Self::present_commands) for a sub-pixel frame.
    /// Default: truncate it to whole pixels and present that.
    fn present_frame(
        &mut self,
        canvas: &mut Canvas<Window>,
        commands: Vec<FrameCommand>,
    ) -> Result<(), String> {
        self.present_commands(canvas, commands.iter().map(FrameCommand::to_px).collect())
    }

    /// [`render_commands_image`](Self::render_commands_image) for a sub-pixel
    /// frame. Default: truncate it to whole pixels and render that.
    fn render_frame_image(
        &mut self,
        commands: &[FrameCommand],
        width: u32,
        height: u32,
    ) -> Result<RgbImage, String> {
        let px: Vec<DrawCommand> = commands.iter().map(FrameCommand::to_px).collect();
        self.render_commands_image(&px, width, height)
    }

    /// Whether [`present_commands`](Self::present_commands) is implemented, which
    /// is what the loop needs to run the timeline on this host.
    fn supports_timeline(&self) -> bool {
        false
    }

    /// Rasterize a command list with no window — a recorded timeline frame plus
    /// its overlay, for the agent `screenshot` command while frozen.
    fn render_commands_image(
        &mut self,
        _commands: &[DrawCommand],
        _width: u32,
        _height: u32,
    ) -> Result<RgbImage, String> {
        Err("this host cannot render a command list".to_string())
    }

    /// Rasterize `stack`'s pending draw output into an RGB image, with no
    /// window — used by `--screenshot`/`--record` and the agent `screenshot`
    /// command. `stack` is a speculative fork; drain it with the host's
    /// vocabulary (`take_draw_commands_for`).
    fn render_image(
        &mut self,
        env: &mut Env,
        stack: StackKey,
        width: u32,
        height: u32,
    ) -> Result<RgbImage, String>;

    /// The program to run when the CLI got no path (e.g. an example browser).
    /// `None` (the default) makes "no source file" a usage error.
    fn default_source(&mut self) -> Option<ScriptSwitch> {
        None
    }

    /// Bind host state after each (re)load of a program — dimensions are
    /// already bound. `path` is the loaded program's path (`None` for embedded
    /// sources). The default host binds text metrics and its example list here.
    fn on_program_loaded(&mut self, _env: &mut Env, _path: Option<&str>) {}

    /// Reset per-frame host bindings right before the script runs (both live
    /// and speculative frames) — e.g. the offscreen-canvas id counter.
    fn prepare_frame(&mut self, _env: &mut Env) {}

    /// Whether the loop may skip a frame the runtime's frame gate says would
    /// reproduce the last one (`Env::run_needed`), when the env's run policy
    /// gates at all (`PETAL_POLICY=replay` or `baseline` turns it off). On a skipped frame nothing
    /// between `prepare_frame` and `end_frame` runs; `present` is still called
    /// so a vsync'd window keeps its pacing, with an empty draw buffer — the
    /// default host's persistent framebuffer re-blits the last frame. A host
    /// whose `prepare_frame`/`end_frame` pair does per-frame work the script
    /// must feed every frame (a fantasy console pumping audio from the
    /// frame's output) answers `false`.
    fn frame_gating(&self) -> bool {
        true
    }

    /// Serialize `stack`'s pending draw output as JSON for the agent
    /// `capture_draw_commands` response. Default: JSON `null`.
    fn draw_commands_json(&mut self, _env: &mut Env, _stack: StackKey) -> serde_json::Value {
        serde_json::Value::Null
    }

    /// Optional per-frame draw statistics for the agent `draw_stats` command.
    /// Default: `None` (the command reports "unsupported").
    fn draw_stats(&mut self, _env: &mut Env, _stack: StackKey) -> Option<serde_json::Value> {
        None
    }

    /// Windowed interactive Escape behavior. Default: quit the app.
    fn on_escape(&mut self, _env: &mut Env) -> EscapeAction {
        EscapeAction::Quit
    }

    /// After each interactive frame, optionally request a script switch (an
    /// example browser drains its `launch_script` channel here). Default: none.
    fn after_frame(&mut self, _env: &mut Env) -> Option<ScriptSwitch> {
        None
    }

    /// Called once after every *committed* frame, in every run mode — windowed,
    /// windowed-agent, headless `step`, screenshot, and record — so a host can
    /// drain output it accumulated during the script run even when there is no
    /// window and nothing will ever be presented (pushing a frame of audio, for
    /// instance).
    ///
    /// Ordering within a frame:
    ///
    /// ```text
    /// prepare_frame → env.run → drain print output → end_frame → [after_frame → present]
    /// ```
    ///
    /// `present` is windowed-only and runs after this; `end_frame` is the hook
    /// that is guaranteed everywhere. It is *not* called for **speculative**
    /// frames (the forked runs behind `--screenshot`'s final capture and the
    /// agent's `screenshot` / `capture_draw_commands` commands): those exist to
    /// be read and thrown away, and their side effects are discarded with the
    /// fork, so emitting them would double up a frame of a host's output.
    fn end_frame(&mut self, _env: &mut Env) {}
}

/// A loaded program + its stack, path, and file watcher. Threaded through the
/// interactive loop so a browser "launch"/"return" can swap it wholesale.
struct Loaded {
    program_id: ProgramId,
    stack_id: StackKey,
    path: Option<String>,
    reloader: Reloader,
}

/// Owns the hot-reload watcher + its receiver. `poll` is a no-op when disabled
/// or when the program has no on-disk path (an embedded browser can't reload).
struct Reloader {
    rx: mpsc::Receiver<()>,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl Reloader {
    fn disabled() -> Self {
        let (_tx, rx) = mpsc::channel();
        Self { rx, _watcher: None }
    }

    fn start(env: &Env, program_id: ProgramId, path: Option<&str>, enabled: bool) -> Self {
        if !enabled {
            return Self::disabled();
        }
        match path {
            Some(p) => {
                let (tx, rx) = mpsc::channel();
                match setup_watcher(env, program_id, p, tx) {
                    Ok(w) => Self { rx, _watcher: w },
                    Err(e) => {
                        eprintln!("[hot-reload] {}", e);
                        Self::disabled()
                    }
                }
            }
            None => Self::disabled(),
        }
    }

    /// Returns `true` when a new program was installed.
    fn poll(
        &self,
        env: &mut Env,
        loaded_program: ProgramId,
        stack_id: StackKey,
        path: Option<&str>,
    ) -> bool {
        match path {
            Some(p) => check_hot_reload(&self.rx, p, env, loaded_program, stack_id),
            None => false,
        }
    }
}

// --- Windowed interactive mode ---

/// The game window: centered, at the configured size in points, with a
/// full-resolution drawable when the host paints one.
fn build_window(
    video: &sdl2::VideoSubsystem,
    config: &GameConfig,
    high_dpi: bool,
) -> Result<Window, String> {
    let mut builder = video.window(&config.title, config.width, config.height);
    builder.position_centered();
    if high_dpi {
        builder.allow_highdpi();
    }
    builder.build().map_err(|e| e.to_string())
}

/// What both windowed modes open before loading a program: SDL (with the
/// host's `on_sdl_init` hook run and the clipboard attached), a vsync'd canvas
/// on the game window, the event pump, and the gamepads.
struct Windowed {
    sdl: sdl2::Sdl,
    canvas: Canvas<Window>,
    event_pump: sdl2::EventPump,
    gamepads: Gamepads,
}

impl Windowed {
    fn open<H: Host>(config: &GameConfig, host: &mut H) -> Result<Self, String> {
        let sdl = sdl2::init()?;
        host.on_sdl_init(&sdl);
        let video = sdl.video()?;
        attach_clipboard(&video);

        let window = build_window(&video, config, host.high_dpi())?;

        let canvas = window
            .into_canvas()
            .accelerated()
            .present_vsync()
            .build()
            .map_err(|e| e.to_string())?;

        let event_pump = sdl.event_pump()?;
        let gamepads = Gamepads::new(&sdl);
        Ok(Self {
            sdl,
            canvas,
            event_pump,
            gamepads,
        })
    }
}

pub fn run_game<H: Host>(
    source_path: Option<&str>,
    config: GameConfig,
    host: &mut H,
) -> Result<(), String> {
    let Windowed {
        sdl,
        mut canvas,
        mut event_pump,
        mut gamepads,
    } = Windowed::open(&config, host)?;

    let mut env = Env::new();
    host.register(&mut env);
    let mut current = load_initial(&mut env, source_path, &config, host)?;

    let timeline_on = config.timeline && host.supports_timeline();
    let mut timeline = start_timeline(&mut env, &config, timeline_on, host.subpixel());

    let mut last_frame = Instant::now();
    // The script's `time()`: simulated seconds, so a rewind rewinds it too.
    let mut sim_time: f64 = 0.0;
    let mut frame_count: i64 = 0;
    let mut input = InputState::default();
    let mut mouse_grabbed = false;
    // Sleeping between frames (see `petal_ui::wake`): on when the frame gate
    // is, since it is the gate's answer that says a frame can be slept
    // through. `PETAL_EVERY_FRAME=1` polls and presents on every vsync, as
    // before, for comparing the two.
    let sleeps = host.frame_gating() && !timeline_on && !every_frame();
    let mut wake = Wake::NextFrame;

    'game: loop {
        // Nothing is due until `wake`: wait for an event instead of the next
        // vsync. An idle app wakes a few times a second all the same, so a
        // changed source file or a host timer is noticed.
        let mut slept = false;
        // Whether the wait ended with nothing in the queue.
        let mut quiet = false;
        if sleeps && env.policy().gate {
            let limit = match wake.sleep_for(sim_time) {
                Some(s) if s < MIN_SLEEP => None,
                Some(s) => Some(s.min(IDLE_POLL)),
                None => Some(IDLE_POLL),
            };
            if let Some(limit) = limit {
                slept = true;
                quiet = !crate::events::wait(Some(std::time::Duration::from_secs_f64(limit)));
            }
        }
        match poll_sdl_events_with_gamepads(&mut event_pump, &mut input, &mut gamepads) {
            crate::input::PollResult::Quit => break 'game,
            crate::input::PollResult::Escape => match host.on_escape(&mut env) {
                EscapeAction::Quit => break 'game,
                EscapeAction::Switch(sw) => {
                    perform_switch(
                        &mut env,
                        sw,
                        &config,
                        host,
                        &mut current,
                        &mut timeline,
                        &mut frame_count,
                        &mut last_frame,
                        &mut sim_time,
                    );
                    continue;
                }
            },
            crate::input::PollResult::None => {}
        }

        let now = Instant::now();
        let elapsed = now.duration_since(last_frame).as_secs_f64();
        last_frame = now;
        // The clock moves by what really passed. `dt()` is a frame's worth
        // at most after a sleep: to the script the frames slept through were
        // skipped, not one long frame.
        let dt = if slept { elapsed.min(NOMINAL_DT) } else { elapsed };
        input.begin_frame(dt);
        handle_debug_keys(&mut input);

        if timeline_on {
            handle_timeline_keys(
                &mut timeline,
                &mut env,
                &current,
                &input,
                &mut frame_count,
                &mut sim_time,
            );
        }

        poll_reload(&mut env, &current, timeline_on.then_some(&mut timeline), host);

        // Frozen: nothing runs. Present the cursor frame and its overlay.
        if timeline_on && timeline.is_frozen() {
            // Edit mode works on the frozen frame: the pointer picks and
            // drags drawn items (the script never sees it).
            if let Some(line) = crate::edit_mode::handle_input(
                &mut timeline,
                &mut env,
                current.program_id,
                current.stack_id,
                current.path.as_deref(),
                host,
                &input,
            ) {
                eprintln!("[edit] {}", line);
            }
            present_timeline(&mut timeline, &mut env, &current, &mut canvas, host)?;
            continue;
        }

        frame_count += 1;
        sim_time += elapsed;
        bind_frame_info(&mut env, dt, frame_count);
        bind_time(&mut env, sim_time);
        bind_input(&mut env, &input);

        // The frame gate: with every input bound, skip the run if nothing the
        // last run read has changed (the timeline records every frame's
        // commands, so it runs ungated).
        let skip = env.policy().gate
            && host.frame_gating()
            && !timeline_on
            && !env.run_needed(current.stack_id);
        if !skip {
            run_live_frame(&mut env, current.stack_id, host)?;
        } else if quiet {
            // A wait that timed out and found nothing to do (no deadline
            // reached, no file changed): back to sleep, with the window as
            // it is.
            continue;
        }
        wake = if sleeps { petal_ui::wake::next_wake(&mut env, current.stack_id) } else { Wake::NextFrame };

        // Honor the script's pointer grab/release requests (pointer lock for
        // mouselook). Set once when it changes, so we don't thrash SDL.
        if let Some(want_grab) = take_mouse_grab(&mut env) {
            if want_grab != mouse_grabbed {
                sdl.mouse().set_relative_mouse_mode(want_grab);
                mouse_grabbed = want_grab;
            }
        }

        if let Some(sw) = host.after_frame(&mut env) {
            perform_switch(
                &mut env,
                sw,
                &config,
                host,
                &mut current,
                &mut timeline,
                &mut frame_count,
                &mut last_frame,
                &mut sim_time,
            );
            continue;
        }

        if timeline_on {
            if let Err(e) =
                timeline.record(&mut env, current.stack_id, frame_count, dt, sim_time, &input)
            {
                eprintln!("[timeline] {}", e);
            }
            present_timeline(&mut timeline, &mut env, &current, &mut canvas, host)?;
        } else {
            host.present(&mut canvas, &mut env)?;
        }
    }

    Ok(())
}

/// Waits shorter than this are not worth a trip through SDL: the next vsync
/// comes first.
const MIN_SLEEP: f64 = 0.004;
/// The longest an idle app sleeps without looking at its file watcher.
const IDLE_POLL: f64 = 0.25;
/// What `dt()` reads on the first frame after a sleep.
const NOMINAL_DT: f64 = 1.0 / 60.0;

/// `PETAL_EVERY_FRAME=1`: poll and present on every vsync, never sleep.
fn every_frame() -> bool {
    std::env::var("PETAL_EVERY_FRAME").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// The debug-overlay keys, read from the frame's input edges before the
/// script runs: F8 switches `ui/drag`'s `drag_debug` (the script reads it as
/// `ui_debug("drag")`), so a drag can be inspected in any app that drags with
/// `ui/drag`, with no code in the app. The key still reaches the script.
pub(crate) fn handle_debug_keys(input: &mut InputState) {
    if input.was_key_pressed("f8") {
        let on = input.toggle_debug("drag");
        eprintln!("[ui] drag debug {}", if on { "on (F8 hides)" } else { "off" });
    }
}

/// The windowed timeline chords, read from the frame's input edges before the
/// script runs: F5 freeze / resume, F6 trail on/off, F7 track the shape under
/// the pointer, and while frozen `,` / `.` scrub (hold for real-time, shift
/// for 5x).
fn handle_timeline_keys(
    timeline: &mut Timeline,
    env: &mut Env,
    current: &Loaded,
    input: &InputState,
    frame_count: &mut i64,
    sim_time: &mut f64,
) {
    if input.was_key_pressed("f9") {
        match crate::edit_mode::toggle(timeline) {
            crate::edit_mode::Toggled::Entered => eprintln!(
                "[edit] edit mode on, timeline frozen: click a shape to name its call, drag it to edit the code, z undoes, F9 leaves"
            ),
            crate::edit_mode::Toggled::Left { resume } => {
                eprintln!("[edit] edit mode off");
                if resume {
                    resume_timeline(timeline, env, current, frame_count, sim_time);
                }
            }
        }
    }
    if input.was_key_pressed("f5") {
        // F5 resumes the game, which ends edit mode too.
        if timeline.edit.is_on() {
            crate::edit_mode::toggle(timeline);
        }
        if timeline.is_frozen() {
            resume_timeline(timeline, env, current, frame_count, sim_time);
        } else {
            timeline.freeze();
            eprintln!(
                "[timeline] frozen — {} frames recorded; , and . scrub, F5 resumes",
                timeline.len()
            );
        }
    }
    if input.was_key_pressed("f6") {
        timeline.show_trail = !timeline.show_trail;
    }
    if input.was_key_pressed("f7") {
        match timeline.track_at(env, current.program_id, input.mouse_x, input.mouse_y) {
            Some(site) => eprintln!(
                "[timeline] tracking {} at line {}",
                site.callee.as_deref().unwrap_or("<call>"),
                site.span.map_or(0, |s| s.start.line)
            ),
            None => {
                timeline.untrack();
                eprintln!("[timeline] nothing attributable under the pointer");
            }
        }
    }
    if timeline.is_frozen() {
        let step = if input.is_key_down("shift") { 5 } else { 1 };
        if input.is_key_down("comma") {
            timeline.scrub_by(-step);
        }
        if input.is_key_down("period") {
            timeline.scrub_by(step);
        }
    }
}

/// Unfreeze at the cursor and move the windowed loop's clock to it.
fn resume_timeline(
    timeline: &mut Timeline,
    env: &mut Env,
    current: &Loaded,
    frame_count: &mut i64,
    sim_time: &mut f64,
) {
    match timeline.unfreeze(env, current.stack_id) {
        Ok(Some((fc, t))) => {
            *frame_count = fc;
            *sim_time = t;
            eprintln!("[timeline] resumed at frame {}", fc);
        }
        Ok(None) => {}
        Err(e) => eprintln!("[timeline] {}", e),
    }
}

/// A hot reload landed. Old frames keep their attribution ids; when frozen,
/// re-simulate the cursor frame and everything after it (from the frame
/// before the cursor) through the edited program so the future on screen is
/// the one the new code produces.
fn after_reload<H: Host>(timeline: &mut Timeline, env: &mut Env, current: &Loaded, host: &mut H) {
    timeline.on_reload(env, current.program_id);
    if let Some(c) = timeline.cursor {
        match timeline.replay(env, current.program_id, current.stack_id, c, host) {
            Ok(n) => eprintln!("[timeline] replayed {} frames through the new code", n),
            Err(e) => eprintln!("[timeline] replay failed: {}", e),
        }
    }
}

/// Present the timeline's current frame (the cursor while frozen, else the
/// frame just recorded) plus its overlay.
fn present_timeline<H: Host>(
    timeline: &mut Timeline,
    env: &mut Env,
    current: &Loaded,
    canvas: &mut Canvas<Window>,
    host: &mut H,
) -> Result<(), String> {
    let (w, h) = dimensions(env);
    if timeline.subpixel {
        let cmds = timeline.frame_commands_with_overlay(env, current.program_id, w as i32, h as i32);
        return host.present_frame(canvas, cmds);
    }
    let cmds = timeline.frame_with_overlay(env, current.program_id, w as i32, h as i32);
    host.present_commands(canvas, cmds)
}

// --- Windowed agent mode (hybrid: interactive window + stdin protocol) ---

pub fn run_agent<H: Host>(
    source_path: Option<&str>,
    config: GameConfig,
    host: &mut H,
) -> Result<(), String> {
    let Windowed {
        sdl: _sdl,
        mut canvas,
        mut event_pump,
        mut gamepads,
    } = Windowed::open(&config, host)?;

    let mut env = Env::new();
    host.register(&mut env);
    let current = load_initial(&mut env, source_path, &config, host)?;
    let timeline_on = config.timeline && host.supports_timeline();
    let mut timeline = start_timeline(&mut env, &config, timeline_on, host.subpixel());

    let cmd_rx = protocol::spawn_stdin_reader();
    let mut paused = false;
    let mut last_frame = Instant::now();
    // The script's `time()`: simulated seconds that live frames advance by
    // their real dt and steps by 1/60, so a rewind rewinds it too — the same
    // clock the plain windowed loop keeps.
    let mut clock = ClockSource::Sim(0.0);
    let mut frame_count: i64 = 0;
    let mut input = InputState::default();

    protocol::send_response(&Response {
        frame: Some(0),
        paused: Some(false),
        ..Response::ok()
    });

    'game: loop {
        while let Ok(cmd) = cmd_rx.try_recv() {
            // Share the live loop's clock so a Step interleaved with the live
            // frames below keeps `time()` monotonic (until a rewind).
            handle_command(
                cmd,
                &mut env,
                &current,
                &mut paused,
                &mut input,
                &mut frame_count,
                &mut clock,
                host,
                timeline_on.then_some(&mut timeline),
            );
        }

        match poll_sdl_events_with_gamepads(&mut event_pump, &mut input, &mut gamepads) {
            crate::input::PollResult::Quit | crate::input::PollResult::Escape => break 'game,
            crate::input::PollResult::None => {}
        }

        if !paused {
            let now = Instant::now();
            let dt = now.duration_since(last_frame).as_secs_f64();
            last_frame = now;
            frame_count += 1;

            input.begin_frame(dt);
            handle_debug_keys(&mut input);
            bind_frame_info(&mut env, dt, frame_count);
            let t = clock.tick(frame_count, dt);
            bind_time(&mut env, t);
            poll_reload(&mut env, &current, timeline_on.then_some(&mut timeline), host);
            bind_input(&mut env, &input);

            run_live_frame(&mut env, current.stack_id, host)?;
            if timeline_on {
                if let Err(e) =
                    timeline.record(&mut env, current.stack_id, frame_count, dt, t, &input)
                {
                    eprintln!("[timeline] {}", e);
                }
            }
        }

        if timeline_on {
            // Presents the cursor frame while frozen, the latest otherwise —
            // and the retained frame while merely paused.
            present_timeline(&mut timeline, &mut env, &current, &mut canvas, host)?;
        } else {
            // Always present (shows the retained frame when paused).
            host.present(&mut canvas, &mut env)?;
        }
    }

    Ok(())
}

// --- Headless agent mode: no window, purely protocol-driven ---

pub fn run_headless<H: Host>(
    source_path: Option<&str>,
    config: GameConfig,
    host: &mut H,
) -> Result<(), String> {
    let mut env = Env::new();
    host.register(&mut env);
    let current = load_initial(&mut env, source_path, &config, host)?;
    // Headless has no presenter, so the timeline needs no host support: it
    // only records, rewinds and replays.
    let timeline_on = config.timeline;
    let mut timeline = start_timeline(&mut env, &config, timeline_on, host.subpixel());

    let cmd_rx = protocol::spawn_stdin_reader();
    let mut paused = true; // Headless starts paused — the agent drives frames.
    let mut input = InputState::default();
    let mut frame_count: i64 = 0;
    let mut clock = ClockSource::Fixed;

    protocol::send_response(&Response {
        frame: Some(0),
        paused: Some(true),
        ..Response::ok()
    });

    loop {
        let cmd = match cmd_rx.recv() {
            Ok(cmd) => cmd,
            Err(_) => break, // stdin closed
        };
        poll_reload(&mut env, &current, timeline_on.then_some(&mut timeline), host);
        // Headless is fully scripted (no real-clock loop), so frames step on the
        // deterministic clock for reproducibility.
        handle_command(
            cmd,
            &mut env,
            &current,
            &mut paused,
            &mut input,
            &mut frame_count,
            &mut clock,
            host,
            timeline_on.then_some(&mut timeline),
        );
    }

    Ok(())
}

// --- Screenshot mode: run N frames headlessly, save a PNG, exit ---

pub fn run_screenshot<H: Host>(
    source_path: Option<&str>,
    config: GameConfig,
    output_path: &str,
    frames: u32,
    host: &mut H,
) -> Result<(), String> {
    let mut env = Env::new();
    // No protocol owns stdout here, so the script's prints go to the
    // terminal as they happen (an `Env` collects them silently by default).
    env.set_echo(true);
    host.register(&mut env);
    let current = load_initial(&mut env, source_path, &config, host)?;

    let mut input = InputState::default();
    let mut frame_count: i64 = 0;
    for _ in 0..frames {
        run_committed_frame(
            &mut env,
            current.stack_id,
            &mut input,
            &mut frame_count,
            host,
        )?;
    }

    let (img, output) = capture_image(
        &mut env,
        current.stack_id,
        &input,
        config.width,
        config.height,
        host,
    )?;
    for line in output {
        eprintln!("{}", line);
    }
    crate::screenshot::save_png(&img, output_path)?;
    eprintln!("Screenshot saved to {}", output_path);
    Ok(())
}

// --- Record mode: write a PNG per frame into a directory (flipbook) ---

pub fn run_record<H: Host>(
    source_path: Option<&str>,
    config: GameConfig,
    out_dir: &str,
    frames: u32,
    warmup: u32,
    host: &mut H,
) -> Result<(), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;

    let mut env = Env::new();
    // No protocol owns stdout here, so the script's prints go to the
    // terminal as they happen (an `Env` collects them silently by default).
    env.set_echo(true);
    host.register(&mut env);
    let current = load_initial(&mut env, source_path, &config, host)?;

    let mut input = InputState::default();
    let mut frame_count: i64 = 0;
    for _ in 0..warmup {
        run_committed_frame(
            &mut env,
            current.stack_id,
            &mut input,
            &mut frame_count,
            host,
        )?;
    }
    for i in 0..frames {
        run_committed_frame(
            &mut env,
            current.stack_id,
            &mut input,
            &mut frame_count,
            host,
        )?;
        let (img, _) = capture_image(
            &mut env,
            current.stack_id,
            &input,
            config.width,
            config.height,
            host,
        )?;
        let path = format!("{}/frame_{:04}.png", out_dir, i);
        crate::screenshot::save_png(&img, &path)?;
    }
    eprintln!("[record] wrote {} frames to {}", frames, out_dir);
    Ok(())
}

// --- Shared helpers ---

/// Load the initial program: the CLI path when given, else the host's default
/// source (e.g. a browser). Errors if neither is available.
fn load_initial<H: Host>(
    env: &mut Env,
    source_path: Option<&str>,
    config: &GameConfig,
    host: &mut H,
) -> Result<Loaded, String> {
    let switch = match source_path {
        Some(sp) => {
            let source =
                std::fs::read_to_string(sp).map_err(|e| format!("Failed to read {}: {}", sp, e))?;
            ScriptSwitch {
                source,
                path: Some(sp.to_string()),
            }
        }
        None => host
            .default_source()
            .ok_or_else(|| "no source file provided".to_string())?,
    };
    load_switch(env, switch, config, host)
}

/// Load + install a program: compile, create its stack, bind dimensions, let
/// the host bind its per-program state, and start a watcher. Shared by the
/// initial load and every browser switch.
fn load_switch<H: Host>(
    env: &mut Env,
    switch: ScriptSwitch,
    config: &GameConfig,
    host: &mut H,
) -> Result<Loaded, String> {
    let program_id = match &switch.path {
        Some(sp) => env.load_program_at(&switch.source, Path::new(sp))?,
        None => env.load_program(&switch.source)?,
    };
    // What `petal lint` says about the script, where its author is looking.
    eprint!("{}", env.diagnostics_text(program_id));
    let stack_id = env.create_stack(program_id)?;
    petal_ui::input::bind_dimensions(env, config.width as i32, config.height as i32);
    bind_frame_info(env, 0.0, 0);
    host.on_program_loaded(env, switch.path.as_deref());

    let reloader = Reloader::start(env, program_id, switch.path.as_deref(), config.hot_reload);
    Ok(Loaded {
        program_id,
        stack_id,
        path: switch.path,
        reloader,
    })
}

/// Perform a browser switch requested by a host hook. The timeline is cleared
/// and the simulated clock restarts either way; on success, swaps in the new
/// program and resets the frame counter/clock; on failure, logs and keeps the
/// current program running (a bad launch must not kill the window).
#[allow(clippy::too_many_arguments)]
fn perform_switch<H: Host>(
    env: &mut Env,
    switch: ScriptSwitch,
    config: &GameConfig,
    host: &mut H,
    current: &mut Loaded,
    timeline: &mut Timeline,
    frame_count: &mut i64,
    last_frame: &mut Instant,
    sim_time: &mut f64,
) {
    timeline.clear(env);
    *sim_time = 0.0;
    match load_switch(env, switch, config, host) {
        Ok(next) => {
            *current = next;
            *frame_count = 0;
            *last_frame = Instant::now();
        }
        Err(e) => eprintln!("[browser] switch failed: {}", e),
    }
}

/// A timeline holding `config.history` frames, with the emit trace it reads
/// turned on when the session records one.
fn start_timeline(env: &mut Env, config: &GameConfig, on: bool, subpixel: bool) -> Timeline {
    if on {
        env.enable_emit_trace(true);
    }
    let mut timeline = Timeline::new(config.history);
    timeline.subpixel = subpixel;
    timeline
}

/// Install a hot reload if one landed, and let a recording timeline follow it.
fn poll_reload<H: Host>(
    env: &mut Env,
    current: &Loaded,
    timeline: Option<&mut Timeline>,
    host: &mut H,
) {
    let reloaded = current.reloader.poll(
        env,
        current.program_id,
        current.stack_id,
        current.path.as_deref(),
    );
    if let Some(timeline) = timeline.filter(|_| reloaded) {
        after_reload(timeline, env, current, host);
    }
}

/// Run one live (windowed) frame on bindings the caller has already made:
/// `prepare_frame → env.run → drain print output → end_frame`. A script error
/// is printed, not returned, so a half-typed edit doesn't close the window.
fn run_live_frame<H: Host>(env: &mut Env, stack_id: StackKey, host: &mut H) -> Result<(), String> {
    clear_draw_commands(env);
    host.prepare_frame(env);
    env.reset_stack(stack_id)?;
    if let Err(e) = env.run(stack_id) {
        eprintln!("[petal error] {}", e);
    }
    drain_output(env);
    host.end_frame(env);
    Ok(())
}

/// Capture a speculative frame as an RGB image (screenshot/record). Sets up the
/// frame's bindings, forks so live state is untouched, and asks the host to
/// rasterize the fork's draw output.
fn capture_image<H: Host>(
    env: &mut Env,
    stack_id: StackKey,
    input: &InputState,
    width: u32,
    height: u32,
    host: &mut H,
) -> Result<(RgbImage, Vec<String>), String> {
    host.prepare_frame(env);
    bind_input(env, input);
    let (img, output) = protocol::with_speculative_frame(env, stack_id, |env, fork| {
        host.render_image(env, fork, width, height)
    })?;
    Ok((img?, output))
}

/// Run one committed frame on the deterministic clock and fire the host's
/// end-of-frame hook. The non-interactive modes (screenshot, record, agent
/// `step`) all go through here so `Host::end_frame` has exactly the same
/// per-frame guarantee it has in the interactive loop.
fn run_committed_frame<H: Host>(
    env: &mut Env,
    stack_id: StackKey,
    input: &mut InputState,
    frame_count: &mut i64,
    host: &mut H,
) -> Result<i64, String> {
    let fc = protocol::run_one_frame(env, stack_id, input, frame_count, &mut ClockSource::Fixed, host)?;
    host.end_frame(env);
    Ok(fc)
}

fn drain_output(env: &mut Env) {
    for line in env.take_output() {
        eprintln!("{}", line);
    }
    // A static value the stack could not keep is rebuilt on every frame:
    // said once per load, and once more after each reload.
    for warning in env.take_all_static_warnings() {
        eprintln!("[petal warning] {}", warning);
    }
    // What the script copied this frame (`clipboard_set`) goes to the
    // clipboard attached below, or stays in memory when headless.
    petal_ui::clipboard::flush_clipboard(env);
}

/// Put the system clipboard behind the `ui` prelude's `clipboard_get` /
/// `clipboard_set`, so `text_field`'s cut, copy and paste reach other
/// applications. Windowed modes only: a headless run keeps petal-ui's
/// in-memory clipboard and leaves the user's alone.
fn attach_clipboard(video: &sdl2::VideoSubsystem) {
    let (reader, writer) = (video.clipboard(), video.clipboard());
    petal_ui::clipboard::set_clipboard_provider(Some(petal_ui::clipboard::ClipboardProvider {
        get: Box::new(move || reader.clipboard_text().unwrap_or_default()),
        set: Box::new(move |text| {
            let _ = writer.set_clipboard_text(text);
        }),
    }));
}

/// Dispatch one agent-protocol command. Shared by windowed-agent and headless.
/// `clock` is the session's single `time()` source — simulated seconds shared
/// with the live loop in windowed-agent mode (so a `Step` interleaved with it
/// stays monotonic, and a rewind moves it back), a deterministic per-frame
/// clock in headless mode.
///
/// `step` and the timeline commands are driven here rather than in `protocol`
/// so that each stepped frame gets the same `Host::end_frame` call a live
/// frame gets and is recorded; everything else is pure protocol and is
/// delegated unchanged.
#[allow(clippy::too_many_arguments)]
fn handle_command<H: Host>(
    cmd: Command,
    env: &mut Env,
    current: &Loaded,
    paused: &mut bool,
    input: &mut InputState,
    frame_count: &mut i64,
    clock: &mut ClockSource,
    host: &mut H,
    timeline: Option<&mut Timeline>,
) {
    // A screenshot of a frozen (or overlay-requested) timeline is the picture
    // the window shows: the recorded frame plus trail and scrub bar.
    if let Command::Screenshot { overlay } = &cmd {
        if let Some(t) = timeline.as_deref() {
            if *overlay || t.is_frozen() {
                let (w, h) = dimensions(env);
                let image = if t.subpixel {
                    let cmds = t.frame_commands_with_overlay(env, current.program_id, w as i32, h as i32);
                    host.render_frame_image(&cmds, w, h)
                } else {
                    let cmds = t.frame_with_overlay(env, current.program_id, w as i32, h as i32);
                    host.render_commands_image(&cmds, w, h)
                };
                match image {
                    Ok(img) => protocol::send_response(&Response {
                        screenshot: Some(crate::screenshot::to_base64(&img)),
                        ..Response::ok()
                    }),
                    Err(e) => protocol::send_response(&Response::err(e)),
                }
                return;
            }
        }
    }
    match cmd {
        Command::Step { n } => step_frames(
            n,
            env,
            current.stack_id,
            input,
            frame_count,
            clock,
            host,
            timeline,
        ),
        Command::Timeline
        | Command::Freeze
        | Command::Unfreeze
        | Command::Scrub { .. }
        | Command::Rewind { .. }
        | Command::Replay
        | Command::Track { .. }
        | Command::Trail
        | Command::EditMode { .. }
        | Command::EditPick { .. }
        | Command::EditDrag { .. }
        | Command::EditUndo => match timeline {
            Some(t) => timeline_command(cmd, t, env, current, paused, frame_count, clock, host),
            None => protocol::send_response(&Response::err(
                "the timeline is off for this session (--no-timeline, or a host without it)"
                    .to_string(),
            )),
        },
        // With a timeline, `state` while frozen reads the cursor frame, and
        // `set_state` is filed against the frame on screen so replays keep it.
        Command::State if timeline.as_deref().is_some_and(Timeline::is_frozen) => {
            let t = timeline.as_deref().expect("checked");
            protocol::send_response(&Response {
                state: t.frozen_state_json(env, current.program_id),
                ..Response::ok()
            });
        }
        Command::SetState { name, value } if timeline.is_some() => {
            let t = timeline.expect("checked");
            match t.set_state(env, current.program_id, current.stack_id, &name, &value, host) {
                Ok(n) => protocol::send_response(&Response {
                    replayed: t.is_frozen().then_some(n),
                    ..Response::ok()
                }),
                Err(e) => protocol::send_response(&Response::err(e)),
            }
        }
        cmd => protocol::handle_command(
            cmd,
            env,
            current.program_id,
            current.stack_id,
            paused,
            input,
            frame_count,
            clock,
            host,
        ),
    }
}

/// The agent-protocol face of the timeline. Every command answers with the
/// timeline's status (`timeline`), plus the command's own field.
fn timeline_command<H: Host>(
    cmd: Command,
    timeline: &mut Timeline,
    env: &mut Env,
    current: &Loaded,
    paused: &mut bool,
    frame_count: &mut i64,
    clock: &mut ClockSource,
    host: &mut H,
) {
    let mut resp = Response::ok();
    match cmd {
        Command::Timeline => {}
        Command::Freeze => {
            timeline.freeze();
            *paused = true;
            resp.paused = Some(true);
        }
        Command::Unfreeze => {
            let restored = timeline.unfreeze(env, current.stack_id);
            if let Err(e) = restore_clock(restored, frame_count, clock) {
                return protocol::send_response(&Response::err(e));
            }
        }
        Command::Scrub { to } => {
            if !timeline.is_frozen() {
                timeline.freeze();
                *paused = true;
                resp.paused = Some(true);
            }
            timeline.scrub_to(to);
        }
        Command::Rewind { frames } => {
            let restored = timeline.rewind(env, current.stack_id, frames as usize);
            match restore_clock(restored, frame_count, clock) {
                Ok(true) => {}
                Ok(false) => return protocol::send_response(&Response::err("nothing recorded yet".to_string())),
                Err(e) => return protocol::send_response(&Response::err(e)),
            }
        }
        Command::Replay => {
            let from = timeline.cursor.unwrap_or(1);
            match timeline.replay(env, current.program_id, current.stack_id, from, host) {
                Ok(n) => {
                    resp.replayed = Some(n);
                    // Not frozen: the live execution is now the replayed end.
                    if timeline.cursor.is_none() {
                        if let Some(rec) = timeline.current() {
                            *frame_count = rec.frame_count;
                            clock.rewind_to(rec.time);
                        }
                    }
                }
                Err(e) => return protocol::send_response(&Response::err(e)),
            }
        }
        Command::Track { x, y } => match timeline.track_at(env, current.program_id, x, y) {
            Some(site) => {
                resp.site = Some(serde_json::json!({
                    "callee": site.callee,
                    "line": site.span.map(|s| s.start.line),
                    "column": site.span.map(|s| s.start.column),
                    "term": site.term.0,
                }));
            }
            None => {
                timeline.untrack();
                return protocol::send_response(&Response::err(
                    "nothing attributable under that point".to_string(),
                ));
            }
        },
        Command::Trail => {
            let points = timeline.trail(env, current.program_id);
            resp.trail = Some(serde_json::to_value(points).unwrap_or(serde_json::Value::Null));
        }
        Command::EditMode { on } => {
            if on != Some(timeline.edit.is_on()) {
                if let crate::edit_mode::Toggled::Left { resume: true } = crate::edit_mode::toggle(timeline) {
                    let restored = timeline.unfreeze(env, current.stack_id);
                    if let Err(e) = restore_clock(restored, frame_count, clock) {
                        return protocol::send_response(&Response::err(e));
                    }
                }
            }
            if timeline.is_frozen() {
                *paused = true;
                resp.paused = Some(true);
            }
            resp.edit = Some(timeline.edit.status_json());
        }
        Command::EditPick { x, y } => {
            let r = crate::edit_mode::pick(timeline, env, current.program_id, x, y);
            *paused = true;
            return send_edit(r.map(|label| ("picked", serde_json::json!(label))), timeline, *frame_count);
        }
        Command::EditDrag { x, y, dx, dy } => {
            let r = crate::edit_mode::drag(
                timeline,
                env,
                current.program_id,
                current.stack_id,
                current.path.as_deref(),
                host,
                (x, y),
                (dx, dy),
            );
            *paused = true;
            let r = r.map(|a| ("applied", serde_json::to_value(a).unwrap_or_default()));
            return send_edit(r, timeline, *frame_count);
        }
        Command::EditUndo => {
            let r = crate::edit_mode::undo(timeline).map(|m| ("undone", serde_json::json!(m)));
            return send_edit(r, timeline, *frame_count);
        }
        _ => unreachable!("not a timeline command"),
    }
    resp.frame = Some(*frame_count);
    resp.timeline = Some(timeline.status_json());
    protocol::send_response(&resp);
}

/// Answer an edit-mode command: `edit` carries edit mode's status plus the
/// command's own key (`picked`, `applied`, `undone`); an error is an error
/// response that still carries the status (`edit.error` is the reason).
fn send_edit(
    result: Result<(&str, serde_json::Value), String>,
    timeline: &Timeline,
    frame: i64,
) {
    let mut status = timeline.edit.status_json();
    let mut resp = match result {
        Ok((key, value)) => {
            status[key] = value;
            Response::ok()
        }
        Err(e) => Response::err(e),
    };
    resp.edit = Some(status);
    resp.frame = Some(frame);
    resp.timeline = Some(timeline.status_json());
    protocol::send_response(&resp);
}

/// Follow a timeline unfreeze or rewind: move the frame counter and `time()`
/// to the frame it restored. `Ok(false)` when there was nothing to restore.
fn restore_clock(
    restored: Result<Option<(i64, f64)>, String>,
    frame_count: &mut i64,
    clock: &mut ClockSource,
) -> Result<bool, String> {
    let Some((fc, t)) = restored? else {
        return Ok(false);
    };
    *frame_count = fc;
    clock.rewind_to(t);
    Ok(true)
}

/// The agent `step` command: run `n` committed frames, then reply with the
/// final frame number and everything the script printed across them.
#[allow(clippy::too_many_arguments)]
fn step_frames<H: Host>(
    n: u32,
    env: &mut Env,
    stack_id: StackKey,
    input: &mut InputState,
    frame_count: &mut i64,
    clock: &mut ClockSource,
    host: &mut H,
    mut timeline: Option<&mut Timeline>,
) {
    let mut last_frame = 0i64;
    // A step while frozen resumes from the cursor first, so stepping out of a
    // rewound moment continues from that moment.
    if let Some(t) = timeline.as_deref_mut()
        && t.edit.is_on()
    {
        crate::edit_mode::toggle(t);
    }
    if let Some(t) = timeline.as_deref_mut()
        && let Err(e) = restore_clock(t.unfreeze(env, stack_id), frame_count, clock)
    {
        protocol::send_response(&Response::err(e));
        return;
    }
    for _ in 0..n {
        match protocol::run_one_frame(env, stack_id, input, frame_count, clock, host) {
            Ok(fc) => last_frame = fc,
            Err(e) => {
                protocol::send_response(&Response::err(e));
                return;
            }
        }
        host.end_frame(env);
        if let Some(t) = timeline.as_deref_mut() {
            let time = clock.now(*frame_count);
            if let Err(e) = t.record(env, stack_id, *frame_count, 1.0 / 60.0, time, input) {
                eprintln!("[timeline] {}", e);
            }
        }
    }
    let output = env.take_output();
    protocol::send_response(&Response {
        frame: Some(last_frame),
        output: if output.is_empty() {
            None
        } else {
            Some(output)
        },
        ..Response::ok()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestHost;
    impl Host for TestHost {
        fn register(&mut self, env: &mut Env) {
            crate::native_fns::register_all(env);
        }
        fn present(
            &mut self,
            _canvas: &mut sdl2::render::Canvas<sdl2::video::Window>,
            _env: &mut Env,
        ) -> Result<(), String> {
            Err("no window".to_string())
        }
        fn render_image(
            &mut self,
            _env: &mut Env,
            _stack: StackKey,
            _w: u32,
            _h: u32,
        ) -> Result<image::RgbImage, String> {
            Err("no window".to_string())
        }
    }

    const SRC: &str = "import ui\nstate var t = 0.0\nstate var n = 0\nset t = time()\nset n = n + 1\n";

    fn session() -> (TestHost, Env, Loaded, Timeline, InputState) {
        let mut host = TestHost;
        let mut env = Env::new();
        host.register(&mut env);
        env.enable_emit_trace(true);
        let program_id = env.load_program(SRC).unwrap();
        let stack_id = env.create_stack(program_id).unwrap();
        petal_ui::input::bind_dimensions(&mut env, 100, 100);
        let current = Loaded {
            program_id,
            stack_id,
            path: None,
            reloader: Reloader::disabled(),
        };
        (host, env, current, Timeline::new(600), InputState::default())
    }

    fn send(
        cmd: &str,
        env: &mut Env,
        current: &Loaded,
        tl: &mut Timeline,
        input: &mut InputState,
        frame: &mut i64,
        clock: &mut ClockSource,
        host: &mut TestHost,
    ) {
        let mut paused = true;
        let cmd: Command = serde_json::from_str(cmd).unwrap();
        handle_command(cmd, env, current, &mut paused, input, frame, clock, host, Some(tl));
    }

    fn state(env: &Env, current: &Loaded) -> serde_json::Map<String, serde_json::Value> {
        env.get_state_json(current.program_id, current.stack_id)
    }

    #[test]
    fn the_windowed_agent_clock_rewinds_with_the_timeline() {
        let (mut host, mut env, current, mut tl, mut input) = session();
        let (mut frame, mut clock) = (0i64, ClockSource::Sim(0.0));
        let mut go = |cmd: &str, env: &mut Env, tl: &mut Timeline, frame: &mut i64, clock: &mut ClockSource| {
            send(cmd, env, &current, tl, &mut input, frame, clock, &mut host)
        };
        go(r#"{"cmd":"step","n":5}"#, &mut env, &mut tl, &mut frame, &mut clock);
        assert!((clock.now(frame) - 5.0 / 60.0).abs() < 1e-9);
        go(r#"{"cmd":"rewind","frames":2}"#, &mut env, &mut tl, &mut frame, &mut clock);
        assert_eq!(frame, 3);
        assert!((clock.now(frame) - 3.0 / 60.0).abs() < 1e-9, "time() went back with the frame");
        go(r#"{"cmd":"step"}"#, &mut env, &mut tl, &mut frame, &mut clock);
        let t = state(&env, &current)["t"].as_f64().unwrap();
        assert!((t - 4.0 / 60.0).abs() < 1e-9, "the next frame's time() continues from the rewound one: {t}");
    }

    #[test]
    fn frozen_state_and_set_state_go_through_the_timeline() {
        let (mut host, mut env, current, mut tl, mut input) = session();
        let (mut frame, mut clock) = (0i64, ClockSource::Fixed);
        let mut go = |cmd: &str, env: &mut Env, tl: &mut Timeline, frame: &mut i64, clock: &mut ClockSource| {
            send(cmd, env, &current, tl, &mut input, frame, clock, &mut host)
        };
        go(r#"{"cmd":"step","n":5}"#, &mut env, &mut tl, &mut frame, &mut clock);
        go(r#"{"cmd":"scrub","to":1}"#, &mut env, &mut tl, &mut frame, &mut clock);
        assert_eq!(tl.frozen_state_json(&env, current.program_id).unwrap()["n"].as_i64(), Some(2));
        go(r#"{"cmd":"set_state","name":"n","value":100}"#, &mut env, &mut tl, &mut frame, &mut clock);
        go(r#"{"cmd":"replay"}"#, &mut env, &mut tl, &mut frame, &mut clock);
        assert_eq!(tl.frozen_state_json(&env, current.program_id).unwrap()["n"].as_i64(), Some(100));
        go(r#"{"cmd":"unfreeze"}"#, &mut env, &mut tl, &mut frame, &mut clock);
        go(r#"{"cmd":"step"}"#, &mut env, &mut tl, &mut frame, &mut clock);
        assert_eq!(state(&env, &current)["n"].as_i64(), Some(101));
    }

    /// One pass of the windowed loop (`run_game`) without a window: input
    /// edges, the timeline and edit-mode keys, hot reload, then either the
    /// frozen frame's edit-mode input or a live frame recorded.
    #[allow(clippy::too_many_arguments)]
    fn windowed_tick(
        env: &mut Env,
        current: &Loaded,
        tl: &mut Timeline,
        input: &mut InputState,
        frame_count: &mut i64,
        sim_time: &mut f64,
        host: &mut TestHost,
    ) -> Option<String> {
        let dt = 1.0 / 60.0;
        input.begin_frame(dt);
        handle_timeline_keys(tl, env, current, input, frame_count, sim_time);
        poll_reload(env, current, Some(&mut *tl), host);
        if tl.is_frozen() {
            return crate::edit_mode::handle_input(
                tl,
                env,
                current.program_id,
                current.stack_id,
                current.path.as_deref(),
                host,
                input,
            );
        }
        *frame_count += 1;
        *sim_time += dt;
        bind_frame_info(env, dt, *frame_count);
        bind_time(env, *sim_time);
        bind_input(env, input);
        run_live_frame(env, current.stack_id, host).unwrap();
        tl.record(env, current.stack_id, *frame_count, dt, *sim_time, input).unwrap();
        None
    }

    fn edit_sketch(name: &str, src: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("petal-sdl-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sketch.ptl");
        std::fs::write(&path, src).unwrap();
        (dir, path)
    }

    /// Edit mode driven by scripted input, the way the SDL event pump feeds
    /// the windowed loop: F9 enters it and freezes the timeline, a press on
    /// a shape names the call that drew it, a drag writes a best-effort edit
    /// (the `tunable` knob moves, not the plain literal beside it) and the
    /// hot reload replays the frozen frame through it, `z` undoes, and F9
    /// leaves and resumes the game.
    #[test]
    fn edit_mode_by_scripted_input() {
        use petal_ui::input::InputEvent;
        let src = "import ui\nlet x0 = tunable(100)\nlet gap = 40\n\nfn dot(i)\n  draw_circle(x0 + i * gap, 120, 12, 240, 180, 60)\nend\n\nfor i in range(0, 3) do\n  dot(i)\nend\n";
        let (dir, path) = edit_sketch("edit-mode", src);

        let mut host = TestHost;
        let mut env = Env::new();
        host.register(&mut env);
        let config = GameConfig::new(320, 240, "edit mode");
        let current = load_initial(&mut env, path.to_str(), &config, &mut host).unwrap();
        let mut tl = start_timeline(&mut env, &config, true, false);
        let mut input = InputState::default();
        let (mut frame, mut time) = (0i64, 0.0f64);
        macro_rules! tick {
            () => {
                windowed_tick(&mut env, &current, &mut tl, &mut input, &mut frame, &mut time, &mut host)
            };
        }
        let key = |input: &mut InputState, k: &str| {
            input.event(InputEvent::KeyDown { key: k.to_string() });
            input.event(InputEvent::KeyUp { key: k.to_string() });
        };

        for _ in 0..3 {
            tick!();
        }
        key(&mut input, "f9");
        tick!();
        assert!(tl.edit.is_on() && tl.is_frozen(), "F9 enters edit mode and freezes the timeline");
        let frozen_at = frame;

        // Press on the middle dot (x0 + 1 * gap = 140): its call is named.
        input.event(InputEvent::MouseMove { x: 140, y: 120 });
        input.event(InputEvent::MouseDown { button: 0 });
        let picked = tick!().expect("a press names the call");
        assert!(picked.contains("`draw_circle` at line 6"), "{picked}");
        assert_eq!(frame, frozen_at, "the program does not run in edit mode");

        // Drag it 20 to the right and release.
        input.event(InputEvent::MouseMove { x: 160, y: 120 });
        tick!();
        input.event(InputEvent::MouseUp { button: 0 });
        let applied = tick!().expect("a release past the slop drags");
        assert!(applied.starts_with("applied"), "{applied}");
        let edited = std::fs::read_to_string(&path).unwrap();
        assert!(edited.contains("let x0 = tunable(120)"), "the knob moved:\n{edited}");
        assert!(edited.contains("let gap = 40"), "the plain literal did not:\n{edited}");
        let texts: Vec<String> = tl
            .overlay(&env, current.program_id, 320, 240)
            .iter()
            .filter_map(|c| match c {
                DrawCommand::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|t| t.contains("applied: ") && t.contains("z undo")),
            "the overlay shows the applied edit and the undo key: {texts:?}"
        );

        // The hot reload follows, and replays the frozen frame through the edit.
        for _ in 0..200 {
            if tl.generation > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            tick!();
        }
        assert_eq!(tl.generation, 1, "the edit was hot reloaded");
        let rec = tl.current().unwrap();
        assert!(
            crate::timeline::hit_test(&rec.commands, 160, 120).is_some(),
            "the replayed frame draws the dot where it was dropped"
        );

        // `z` undoes.
        key(&mut input, "z");
        let undone = tick!().unwrap();
        assert!(undone.starts_with("undid"), "{undone}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), src);

        // F9 leaves and resumes the game.
        key(&mut input, "f9");
        tick!();
        assert!(!tl.edit.is_on() && !tl.is_frozen());
        assert_eq!(frame, frozen_at + 1, "the game runs again from the frozen frame");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A drag no edit can satisfy (every literal behind the shape is
    /// `rigid` or `const`) writes nothing, and the overlay says why.
    #[test]
    fn an_unreachable_drag_writes_nothing() {
        let src = "import ui\nlet x0 = const(100)\ndraw_circle(x0, rigid(120), 12, 240, 180, 60)\n";
        let (dir, path) = edit_sketch("edit-none", src);
        let mut host = TestHost;
        let mut env = Env::new();
        host.register(&mut env);
        let config = GameConfig::new(320, 240, "edit mode");
        let current = load_initial(&mut env, path.to_str(), &config, &mut host).unwrap();
        let mut tl = start_timeline(&mut env, &config, true, false);
        let (mut input, mut frame, mut time) = (InputState::default(), 0i64, 0.0f64);
        for _ in 0..2 {
            windowed_tick(&mut env, &current, &mut tl, &mut input, &mut frame, &mut time, &mut host);
        }
        let r = crate::edit_mode::drag(
            &mut tl,
            &mut env,
            current.program_id,
            current.stack_id,
            current.path.as_deref(),
            &mut host,
            (100, 120),
            (15.0, 10.0),
        );
        assert!(r.is_err(), "{r:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), src, "nothing was written");
        assert!(tl.edit.status_json()["error"].is_string());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
