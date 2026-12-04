//! Clock values (`petal::ramp`): the clock read as a float that knows it is
//! moving, so a question about it tells the frame gate when its answer
//! expires and the run sleeps until then.
//!
//! The host here binds `time` once per frame at 60 Hz and exposes it as
//! `now()` through `PetalCxt::clock_value`, the way a `time()` native does.
//! `baseline` (every frame runs, the clock a plain float) is the oracle:
//! under every other policy each frame must show exactly what it shows, and
//! the gated one must get there in far fewer runs.

use petal::env::Env;
use petal::native_fn::{InputClasses, NativeEffects};
use petal::policy::RunPolicy;
use petal::run_deps::RunReason;
use petal::stack::StackKey;
use petal::value::Value;

struct World {
    env: Env,
    sid: StackKey,
    gate: bool,
    runs: u32,
    last: Vec<String>,
    reasons: Vec<RunReason>,
}

fn world(src: &str, policy: RunPolicy) -> World {
    let mut env = Env::new();
    env.set_policy(policy);
    env.register_native(
        "now",
        |c| {
            let v = c.clock_value("time");
            c.push_value(v);
            Ok(1)
        },
        NativeEffects::probe(InputClasses::CLOCK),
    );
    env.register_native(
        "put",
        |c| {
            let v = c.get_value(1)?;
            let sym = c.intern_symbol("out");
            c.push_output(sym, v);
            c.push_nil();
            Ok(1)
        },
        NativeEffects::EMITS,
    );
    let src = format!("native fn now() -> float\nnative fn put(v)\n{src}");
    let pid = env.load_program(&src).unwrap_or_else(|e| panic!("load: {e}"));
    let sid = env.create_stack(pid).unwrap();
    World { env, sid, gate: policy.gate, runs: 0, last: Vec::new(), reasons: Vec::new() }
}

impl World {
    /// One frame at clock `t`: run if the policy has no gate or the gate
    /// asks for it, and report what is on screen.
    fn frame(&mut self, t: f64) -> Vec<String> {
        let sym = self.env.intern_symbol("time");
        self.env.set_binding(sym, Value::Float(t));
        let reason = self.env.run_needed_reason(self.sid);
        if self.gate && reason.is_none() {
            return self.last.clone();
        }
        if let Some(r) = reason {
            self.reasons.push(r);
        }
        self.runs += 1;
        self.env.reset_stack(self.sid).unwrap();
        self.env.run(self.sid).unwrap_or_else(|e| panic!("run at {t}: {e}"));
        let _ = self.env.take_output();
        let out = self.env.intern_symbol("out");
        let values = self.env.take_output_buffer(out);
        self.last = values.iter().map(|v| petal::value::value_to_debug_string(v, self.env.heap())).collect();
        self.last.clone()
    }
}

const FRAMES: u32 = 360;

/// Run `src` for six seconds under `baseline` and under each other policy,
/// hold every frame to the baseline's, and return the gated run count.
fn differential(src: &str) -> u32 {
    let mut oracle = world(src, RunPolicy::BASELINE);
    let mut others: Vec<(String, World)> = ["fast", "fast-memo", "replay", "fast-clock", "baseline+clock"]
        .iter()
        .map(|name| (name.to_string(), world(src, RunPolicy::parse(name).unwrap())))
        .collect();
    for f in 0..FRAMES {
        let t = f as f64 / 60.0;
        let want = oracle.frame(t);
        for (name, w) in others.iter_mut() {
            let got = w.frame(t);
            assert_eq!(got, want, "frame {f} (t = {t}) under {name}:\n{src}");
        }
    }
    assert_eq!(oracle.runs, FRAMES);
    others[0].1.runs
}

#[test]
fn a_toast_runs_when_it_appears_and_when_it_goes() {
    let runs = differential(
        r#"
state shown = 1.0
if now() - shown < 2.2 then put("toast") else put("none") end
"#,
    );
    assert!(runs <= 3, "{runs} runs");
}

#[test]
fn a_threshold_written_either_way_round_sleeps() {
    for cond in [
        "now() > 2.5",
        "now() >= 2.5",
        "2.5 < now()",
        "now() - 0.5 > 2",
        "5.0 - now() > 0.0",
        "-now() < -2.0",
        "now() * 2 > 5",
        "now() / 2.0 > 1",
        "0.5 + now() > 3.0",
        "abs(now() - 3.0) < 0.5",
        "float(now()) > 2.5",
    ] {
        let runs = differential(&format!("put({cond})\n"));
        assert!(runs <= 8, "`{cond}`: {runs} runs");
    }
}

#[test]
fn a_blink_runs_once_per_step() {
    for expr in [
        "int(now() * 2) % 2 == 0",
        "floor(now() / 0.5) % 2",
        "round(now())",
        "ceil(now())",
        "now() % 1.0 < 0.5",
        "fract(now() * 1.1) < 0.6",
    ] {
        let runs = differential(&format!("put({expr})\n"));
        // Six seconds: at most two changes a second, each seen once (and
        // once more when a deadline lands a hair before its step).
        assert!(runs <= 30, "`{expr}`: {runs} runs");
        assert!(runs >= 6, "`{expr}`: {runs} runs");
    }
}

#[test]
fn a_fade_runs_every_frame_only_while_it_moves() {
    let runs = differential("put(clamp((now() - 1.0) / 0.5, 0.0, 1.0))\n");
    // 30 frames of fade, plus its start and its end.
    assert!((30..=34).contains(&runs), "{runs} runs");
    let runs = differential("put(min(1.0, now() / 2.0))\nput(max(0.0, 1.0 - now()))\n");
    assert!((120..=124).contains(&runs), "{runs} runs");
}

#[test]
fn a_clock_value_passes_through_functions_and_captures() {
    let runs = differential(
        r#"
let t = now()
fn age(since)
  t - since
end
fn late()
  age(1.0) > 1.5
end
fn show()
  if late() then put("late") else put("early") end
end
show()
"#,
    );
    assert!(runs <= 3, "{runs} runs");
}

#[test]
fn a_consumed_clock_value_is_a_plain_read() {
    for src in [
        "put(now())\n",
        "put(\"{now()}\")\n",
        "let r = {t: now()}\nput(r.t)\n",
        "let xs = [now(), 1.0]\nput(xs)\n",
        "var v = now()\nput(v > 100.0)\n",
        "put(sin(now()))\n",
        "put(now() == 2.0)\n",
        "put(now() - now())\n",
        "put(now() * now() > 4.0)\n",
        "put(1.0 / (now() + 1.0) < 0.5)\n",
        "put(map([1.0, 2.0], fn(x) now() > x end))\n",
        "put(map([1.0, 2.0], fn(x) now() - x end))\n",
        "put([1.0, 2.0] * now())\n",
        "if now() then put(1) end\n",
        "put(!now())\n",
        "put(type(now()))\n",
        "let m = match now()\n  when 0.0 -> \"zero\"\n  when _ -> \"later\"\nput(m)\n",
        "let m = match int(now())\n  when 0 -> \"zero\"\n  when n -> n\nput(m)\n",
        "for i in range(int(now())) do put(i) end\n",
        "let xs = for x in [1.0, 2.0] do now() - x end\nput(xs)\n",
        "let m = Map()\nput(m[now()] ?? 0)\n",
        "fn f(a, b) a + b end\nput(f(now(), 1.0) > 2.0)\nput(f(now(), now()) > 2.0)\n",
        "let f = fn() now() end\nput(f() + 1.0)\n",
        "put(now().floor())\n",
        "put(round(now(), 1))\n",
        "put(lerp(0.0, 10.0, now()))\n",
        "put(str(now()))\n",
        "put(min(now(), now() * 2.0))\n",
        "put(clamp(1.0, 0.0, now()))\n",
        "put(now() ++ \"s\")\n",
        "put({...{a: 1}, t: now()})\n",
    ] {
        differential(src);
    }
    // Consumed means every frame: the value is on screen.
    assert_eq!(differential("put(now())\n"), FRAMES);
}

#[test]
fn state_keeps_the_float_not_the_clock() {
    let runs = differential(
        r#"
state stamp = 0.0
state hits = []
if now() > 1.0 && stamp == 0.0 then
  stamp = now()
  hits = append(hits, {at: now()})
end
put(stamp)
put(hits)
put(now() - stamp < 2.0)
"#,
    );
    assert!(runs <= 8, "{runs} runs");
}

#[test]
fn a_memoized_function_replays_until_its_answer_expires() {
    let src = r#"
state n = 0
fn banner(since)
  if now() - since < 2.0 then put("up") else put("down") end
  nil
end
fn clock_face()
  put(int(now()))
  nil
end
banner(1.0)
clock_face()
"#;
    let runs = differential(src);
    assert!(runs <= 16, "{runs} runs");
    // With the gate off and the memo on, every frame runs and the two
    // functions replay on the frames between their deadlines.
    let mut w = world(src, RunPolicy::REPLAY);
    for f in 0..FRAMES {
        w.frame(f as f64 / 60.0);
    }
    let stats = w.env.memo_stats(w.sid).unwrap();
    assert!(stats.hits > 600, "{stats:?}");
}

#[test]
fn the_clock_going_backwards_is_a_reason_to_run() {
    let mut w = world("put(now() < 2.0)\n", RunPolicy::FAST);
    assert_eq!(w.frame(3.0), ["false"]);
    assert_eq!(w.frame(3.5), ["false"]);
    assert_eq!(w.runs, 1);
    assert_eq!(w.frame(1.0), ["true"]);
    assert_eq!(w.frame(1.5), ["true"]);
    assert_eq!(w.frame(2.5), ["false"]);
    assert_eq!(w.runs, 3);
}

#[test]
fn the_deadline_is_what_a_sleeping_host_waits_for() {
    let mut w = world("state shown = 1.0\nput(now() - shown < 2.2)\n", RunPolicy::FAST);
    w.frame(1.5);
    let at = w.env.next_deadline(w.sid).expect("a deadline");
    assert!(at <= 3.2 && at > 3.199, "{at}");
    w.frame(3.25);
    assert_eq!(w.env.next_deadline(w.sid), None);
    assert_eq!(w.reasons, [RunReason::NoRecord, RunReason::Deadline]);
}
