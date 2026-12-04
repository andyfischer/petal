//! The agent-protocol commands the game loop drives itself: `step` and the
//! timeline commands, which need the same `Host::end_frame` call and recording
//! a live frame gets. Every other command is delegated to [`crate::protocol`].

use petal::env::Env;
use petal::stack::StackKey;
use petal_ui::input::{InputState, dimensions};

use crate::game_loop::{Host, Loaded};
use crate::protocol::{self, ClockSource, Command, Response};
use crate::timeline::Timeline;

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
pub(crate) fn handle_command<H: Host>(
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
