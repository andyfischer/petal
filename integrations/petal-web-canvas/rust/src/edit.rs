//! Edit mode: drag a drawn item, get a source edit. Compiled in by the `edit`
//! feature (on by default); a page that only runs sketches builds without it
//! and leaves out the direct-manipulation solver behind it.
//!
//! The page's half of `petal_ui::edit_mode` (docs/features/direct-manipulation.md,
//! "Hosts"; docs/proposals/differentiation-rewrite.md, Design §3). The page freezes
//! its frame loop while edit mode is on, so the frame on screen, its emit trace
//! and its checkpoint stay put; the page owns the source text and the line
//! selection, and gets back whole new source texts to put in its editor.
//!
//! Every answer is a JSON string, `{ "ok": false, "error": … }` on failure.

use wasm_bindgen::prelude::*;

use petal::dm::NoHost;
use petal::execution_context::EmitSite;
use petal::stack::StackKey;

use petal_ui::draw::{DrawCommand, take_draw_commands_for};
use petal_ui::edit_mode::{
    CallLabel, DragAlternative, DragCandidate, DragFilter, DragOutcomeV2, DragProperty, DragSelector,
    EditSession, GoalTarget, SessionOptions, SourceRewrite, describe_call, hit_test,
};

use crate::{PetalRuntime, err_json};

/// What edit mode keeps on a runtime.
#[derive(Default)]
pub(crate) struct EditState {
    /// Edit mode (docs/features/direct-manipulation.md, "Hosts"): the frame
    /// last drained while emit tracing was on, whole-pixel, for hit-testing a
    /// pointer against what is on screen, and each command's call chain
    /// (index-aligned). Empty while tracing is off.
    pub(crate) frame_cmds: Vec<DrawCommand>,
    pub(crate) frame_origins: Vec<EmitSite>,
    /// Keep a pre-run fork of the stack (`set_edit_checkpoint`).
    pub(crate) checkpoint_on: bool,
    /// The stack as it stood before the frame on screen ran, with that
    /// frame's inputs bound: a speculative re-run of it draws that frame.
    pub(crate) checkpoint: Option<StackKey>,
    /// The drag in progress, between `edit_begin` and `edit_finish`.
    pub(crate) edit: Option<EditSession>,
    /// The last release's alternatives and the press-time source their
    /// rewrites are spans in: what `edit_choose` re-applies.
    pub(crate) last_alternatives: Vec<DragAlternative>,
    pub(crate) last_source: Option<String>,
    /// The sticky choice: the literals of the alternative the author last
    /// picked (`edit_choose`), preferred by every later `edit_begin` until
    /// another pick or `edit_clear_preference`. Lives as long as the
    /// runtime; never written into the source.
    pub(crate) prefer: Vec<DragSelector>,
}

#[wasm_bindgen]
impl PetalRuntime {
    /// Record which call drew each command (`Env::enable_emit_trace`). While
    /// on, `take_draw_buffer` / `take_draw_buffer_subpixel` also keep the
    /// frame for `edit_pick`. Off by default: it costs a little per emit.
    pub fn set_emit_trace(&mut self, on: bool) {
        self.env.enable_emit_trace(on);
        if !on {
            self.ed.frame_cmds.clear();
            self.ed.frame_origins.clear();
        }
    }

    /// Whether emit tracing is on.
    pub fn emit_trace(&self) -> bool {
        self.env.emit_trace_enabled()
    }

    /// Keep a pre-run fork of the stack on every `reset_and_run`: the
    /// checkpoint an edit-mode drag re-runs the frame on screen from. One heap
    /// fork per frame that runs while on, nothing while off.
    pub fn set_edit_checkpoint(&mut self, on: bool) {
        self.ed.checkpoint_on = on;
        if !on {
            if let Some(ck) = self.ed.checkpoint.take() {
                self.env.drop_fork(ck);
            }
        }
    }

    /// The item under (`x`, `y`) in the last traced frame, and the call in the
    /// sketch that drew it: `{ok, index, callee, line, text, label, bounds}`
    /// (`line` 1-based; `bounds` `[x, y, w, h]` or null).
    pub fn edit_pick(&self, x: i32, y: i32) -> String {
        if self.ed.frame_cmds.is_empty() {
            return err_json("no traced frame yet (turn on set_emit_trace and run a frame)");
        }
        let Some(index) = hit_test(&self.ed.frame_cmds, x, y) else {
            return err_json("nothing is drawn there");
        };
        let origin = self.ed.frame_origins.get(index).cloned().unwrap_or_default();
        let call = self
            .active_program
            .and_then(|pid| describe_call(&self.env, pid, &origin));
        let bounds = self.ed.frame_cmds.get(index).and_then(petal_ui::edit_mode::bounds);
        serde_json::json!({
            "ok": true,
            "index": index,
            "callee": call.as_ref().map(|c| c.callee.clone()),
            "line": call.as_ref().map(|c| c.line),
            "text": call.as_ref().map(|c| c.text.clone()),
            "label": CallLabel::label_or_unknown(call.as_ref()),
            "bounds": bounds.map(|(x, y, w, h)| vec![x as i64, y as i64, w as i64, h as i64]),
        })
        .to_string()
    }

    /// Open a drag on command `index` of the last traced frame. `lines_json`
    /// is the author's selection, a JSON array of 1-based sketch lines: the
    /// request's allow set (`line:N`), so only literals on those lines move,
    /// and up to three alternatives come back. An empty selection runs the
    /// request best effort (`tunable` first, never `const`/`rigid`, an equal
    /// split across ties, one answer or an error).
    ///
    /// Returns `{ok, policy, allow, base: [x…, y…], candidates}`; this is the
    /// expensive step (screening and the Jacobian). Any open drag is
    /// cancelled first.
    pub fn edit_begin(&mut self, index: u32, lines_json: &str) -> String {
        self.edit_cancel();
        let lines: Vec<usize> = match serde_json::from_str::<Vec<usize>>(lines_json) {
            Ok(l) => l.into_iter().filter(|l| *l >= 1).collect(),
            Err(e) => return err_json(&format!("lines must be a JSON array of line numbers: {e}")),
        };
        let filter = DragFilter::allow_lines(lines.iter().map(|l| l - 1));
        let mut opts = if filter.is_default() {
            SessionOptions::best_effort()
        } else {
            SessionOptions::default()
        };
        opts.prefer = self.ed.prefer.clone();
        let index = index as usize;
        if index >= self.ed.frame_cmds.len() {
            return err_json("that item is not in the traced frame");
        }
        let target = GoalTarget::at(&self.ed.frame_origins, index, DragProperty::Position);
        // No checkpoint (edit mode armed after the last run): the live stack
        // after the frame, right for a still sketch.
        let Some(checkpoint) = self.ed.checkpoint.or(self.active_stack) else {
            return err_json("no program is running");
        };
        match EditSession::open(&mut self.env, &mut NoHost, checkpoint, &target, &filter, &opts) {
            Ok(session) => {
                let start = session.start();
                self.ed.edit = Some(session);
                let base: Vec<f64> = start.base_x.iter().chain(start.base_y.iter()).copied().collect();
                serde_json::json!({
                    "ok": true,
                    "policy": policy_name(&filter),
                    "allow": filter.allow.iter().map(|s| s.label()).collect::<Vec<_>>(),
                    "base": base,
                    "candidates": start.candidates.iter().map(candidate_json).collect::<Vec<_>>(),
                    "runs": start.runs,
                    "prefer": self.ed.prefer.iter().map(|s| s.label()).collect::<Vec<_>>(),
                })
                .to_string()
            }
            Err(outcome) => outcome_json(outcome, None, Some(&filter)),
        }
    }

    /// What the open drag would write if released `dx`, `dy` pixels from the
    /// press: the best candidate's linear answer, with no runs. A JSON array
    /// of `{line, new_text, description}`.
    pub fn edit_preview(&self, dx: f64, dy: f64) -> String {
        let Some(session) = &self.ed.edit else {
            return "[]".to_string();
        };
        let rewrites = session.preview(&self.env, &[dx, dy]);
        serde_json::Value::Array(rewrites.iter().map(rewrite_json).collect()).to_string()
    }

    /// Live apply: the sketch text the open drag would write if released
    /// `dx`, `dy` pixels from the press (always computed from the press-time
    /// source), hot-reloaded into the running program in place, keeping its
    /// state and the drag. Returns `{ok, source, rewrites}`; draw the result
    /// with `run_checkpoint` (the frame on screen re-run under the edited
    /// program), and call this at most once per animation frame. A compile
    /// error leaves the program and the drag as they were: `{ok: false,
    /// error, source}`.
    pub fn edit_live(&mut self, dx: f64, dy: f64) -> String {
        let Some(session) = self.ed.edit.as_mut() else {
            return err_json("no drag is open");
        };
        let prev = session.live_text().map(str::to_string);
        let live = match session.preview_live(&self.env, &[dx, dy]) {
            Ok(l) => l,
            Err(e) => return err_json(&e),
        };
        let rewrites: Vec<serde_json::Value> = live.rewrites.iter().map(rewrite_json).collect();
        match self.reload_in_place(&live.text) {
            Ok(()) => serde_json::json!({ "ok": true, "source": live.text, "rewrites": rewrites }),
            Err(e) => {
                // The program still runs the text before this move, which
                // stays the drag's own (the release is not stale).
                if let Some(session) = self.ed.edit.as_mut() {
                    session.revert_live_text(prev);
                }
                serde_json::json!({ "ok": false, "error": e, "source": live.text })
            }
        }
        .to_string()
    }

    /// Hot-reload `source` into the running program in place, keeping its
    /// state and any open drag (whose live text it becomes): what the page
    /// calls to show the alternative a release chose, or to put the
    /// press-time source back after a cancelled live drag. Draw the result
    /// with `run_checkpoint`, or by resuming the frame loop. `{ok}` or
    /// `{ok: false, error}`.
    pub fn edit_show(&mut self, source: &str) -> String {
        match self.reload_in_place(source) {
            Ok(()) => {
                if let Some(session) = self.ed.edit.as_mut() {
                    session.set_live_text(source);
                }
                serde_json::json!({ "ok": true }).to_string()
            }
            Err(e) => err_json(&e),
        }
    }

    /// Re-run the frame on screen (the edit checkpoint) under the program as
    /// it is now, on a fork, and return its draw buffer as
    /// `take_draw_buffer` does: the live view of a drag. The live state and
    /// the checkpoint are untouched.
    pub fn run_checkpoint(&mut self) -> Result<Vec<f64>, JsValue> {
        let cmds = self.run_checkpoint_inner().map_err(|e| JsValue::from_str(&e))?;
        Ok(self.encode(&cmds))
    }

    /// Release the open drag at `dx`, `dy`: verify, round and rank, against
    /// the press-time source even when `edit_live` rewrote it under the
    /// drag. Returns `{ok, policy, alternatives, candidates}`, each
    /// alternative with the whole new sketch text (`source`) to put in the
    /// editor and `preferred` (it is the sticky choice made again), or
    /// `{ok: false, error}` (nothing reaches the goal, or the program changed
    /// under the drag by an edit not the drag's own).
    ///
    /// After a live drag the running program is back at the press-time
    /// source: show the first alternative with `edit_show`, or another with
    /// `edit_choose`.
    pub fn edit_finish(&mut self, dx: f64, dy: f64) -> String {
        let Some(session) = self.ed.edit.take() else {
            return err_json("no drag is open");
        };
        let Some(current) = self.active_program else {
            session.cancel(&mut self.env);
            return err_json("no program is running");
        };
        let source = session.source().to_string();
        let outcome = session.finish(&mut self.env, &mut NoHost, current, &[dx, dy]);
        match &outcome {
            DragOutcomeV2::Alternatives { alternatives, .. } => {
                self.ed.last_alternatives = alternatives.clone();
                self.ed.last_source = Some(source.clone());
            }
            _ => {
                self.ed.last_alternatives.clear();
                self.ed.last_source = None;
            }
        }
        outcome_json(outcome, Some(&source), None)
    }

    /// The author picks alternative `k` of the last release: the same
    /// gesture applied that way, from the press-time source. It is
    /// hot-reloaded in place (as `edit_show`) and remembered as the sticky
    /// choice, so later drags prefer the same literals when that reaches
    /// their goals. `{ok, source, prefer}` or `{ok: false, error}`.
    pub fn edit_choose(&mut self, k: u32) -> String {
        let (Some(alt), Some(source0)) = (self.ed.last_alternatives.get(k as usize), self.ed.last_source.as_ref()) else {
            return err_json("no such alternative");
        };
        let text = match alt.apply_to(source0) {
            Ok(t) => t,
            Err(e) => return err_json(&e),
        };
        let prefer = alt.preference();
        if let Err(e) = self.reload_in_place(&text) {
            return err_json(&e);
        }
        if !prefer.is_empty() {
            self.ed.prefer = prefer;
        }
        serde_json::json!({
            "ok": true,
            "source": text,
            "prefer": self.ed.prefer.iter().map(|s| s.label()).collect::<Vec<_>>(),
        })
        .to_string()
    }

    /// The sticky choice, as selector labels (`gap`, `at:4:13`, `fn:place`).
    pub fn edit_preference(&self) -> String {
        serde_json::Value::Array(self.ed.prefer.iter().map(|s| s.label().into()).collect()).to_string()
    }

    /// Set the sticky choice from a JSON array of selector labels (as
    /// `edit_preference` gives them); `[]` clears it. Unparseable labels
    /// are skipped.
    pub fn edit_set_preference(&mut self, labels_json: &str) -> String {
        match DragSelector::parse_labels(labels_json) {
            Ok(prefer) => {
                self.ed.prefer = prefer;
                self.edit_preference()
            }
            Err(e) => err_json(&e),
        }
    }

    /// Forget the sticky choice.
    pub fn edit_clear_preference(&mut self) {
        self.ed.prefer.clear();
    }

    /// Abandon the open drag, if any.
    pub fn edit_cancel(&mut self) {
        if let Some(session) = self.ed.edit.take() {
            session.cancel(&mut self.env);
        }
    }

    /// `edit_begin` then `edit_finish` in one call: a drag of command
    /// `index` by (`dx`, `dy`) with the selection `lines_json`.
    pub fn edit_drag(&mut self, index: u32, dx: f64, dy: f64, lines_json: &str) -> String {
        let begun = self.edit_begin(index, lines_json);
        if self.ed.edit.is_none() {
            return begun;
        }
        self.edit_finish(dx, dy)
    }
}

impl PetalRuntime {
    /// `reload_program` on the active stack: the program keeps its id, its
    /// state and any open drag (a literal-only edit is patched in place).
    pub(crate) fn reload_in_place(&mut self, source: &str) -> Result<(), String> {
        let stack = self.active_stack.ok_or("no program is running")?;
        self.env.reload_program(stack, source, None).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// `run_checkpoint`'s run: a reset fork of the checkpoint (else of the
    /// active stack), run and drained. Inputs stay as the checkpoint bound
    /// them: the frame on screen, not the pointer of the drag.
    pub(crate) fn run_checkpoint_inner(&mut self) -> Result<Vec<DrawCommand>, String> {
        let from = self.ed.checkpoint.or(self.active_stack).ok_or("no program is running")?;
        let fork = self.env.fork_execution(from)?;
        let result = self
            .env
            .reset_stack(fork)
            .and_then(|_| self.env.run(fork))
            .map(|_| take_draw_commands_for(&mut self.env, fork));
        self.env.drop_fork(fork);
        result
    }

    /// Forget the drag, the checkpoint and the traced frame: a new program
    /// replaced the one they describe. The sticky choice is kept.
    pub(crate) fn drop_edit_state(&mut self) {
        self.ed.last_alternatives.clear();
        self.ed.last_source = None;
        self.edit_cancel();
        if let Some(ck) = self.ed.checkpoint.take() {
            self.env.drop_fork(ck);
        }
        self.ed.frame_cmds.clear();
        self.ed.frame_origins.clear();
    }
}

fn policy_name(filter: &DragFilter) -> &'static str {
    if filter.is_default() { "best_effort" } else { "ranked" }
}

fn candidate_json(c: &DragCandidate) -> serde_json::Value {
    serde_json::json!({
        "label": c.label,
        "line": c.span.map(|s| s.start_line + 1),
        "value": c.value,
        "config": c.config,
        "rigid": c.rigid,
        "eligible": c.eligible,
        "why_not": c.why_not,
        "moves": c.moves,
        "selector": c.selector.label(),
    })
}

fn rewrite_json(r: &SourceRewrite) -> serde_json::Value {
    serde_json::json!({
        "line": r.file.is_none().then_some(r.span.start_line + 1),
        "file": r.file.as_ref().map(|f| f.display().to_string()),
        "new_text": r.new_text,
        "description": r.description,
    })
}

fn outcome_json(outcome: DragOutcomeV2, source: Option<&str>, filter: Option<&DragFilter>) -> String {
    match outcome {
        DragOutcomeV2::Alternatives { alternatives, candidates } => {
            let alts: Vec<serde_json::Value> = alternatives
                .iter()
                .map(|a| {
                    let applied = source.map(|s| a.apply_to(s));
                    serde_json::json!({
                        "description": a.description,
                        "verified": a.verified,
                        "moves_others": a.moves_others,
                        "config_only": a.config_only,
                        "preferred": a.preferred,
                        "prefer": a.preference().iter().map(|s| s.label()).collect::<Vec<_>>(),
                        "score": a.score,
                        "sketch_only": a.sketch_only(),
                        "rewrites": a.rewrites.iter().map(rewrite_json).collect::<Vec<_>>(),
                        "source": applied.as_ref().and_then(|r| r.as_ref().ok()),
                        "apply_error": applied.as_ref().and_then(|r| r.as_ref().err()),
                    })
                })
                .collect();
            serde_json::json!({
                "ok": true,
                "alternatives": alts,
                "candidates": candidates.iter().map(candidate_json).collect::<Vec<_>>(),
            })
            .to_string()
        }
        DragOutcomeV2::Refused { why, candidates } => serde_json::json!({
            "ok": false,
            "error": why,
            "policy": filter.map(policy_name),
            "candidates": candidates.iter().map(candidate_json).collect::<Vec<_>>(),
        })
        .to_string(),
        DragOutcomeV2::Stale => err_json(petal_ui::edit_mode::STALE_MESSAGE),
    }
}
