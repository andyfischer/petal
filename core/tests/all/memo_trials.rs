//! A memoized parent whose child's record went stale runs the child on trial,
//! to see whether the parent can still be replayed. A trial must leave no
//! trace: whatever it finds, a run with memoization prints, stores and draws
//! what a run without it does (docs/internals/memo-scopes.md, "Trials").

use petal::env::Env;
use petal::policy::RunPolicy;

/// Run `src` `runs` times on one stack and return everything it printed.
fn output(src: &str, runs: usize, policy: RunPolicy) -> Vec<String> {
    let mut env = Env::new();
    env.set_policy(policy);
    env.set_seed(7);
    let pid = env.load_program(src).unwrap_or_else(|e| panic!("compile failed: {e}\n{src}"));
    let sid = env.create_stack(pid).unwrap();
    let mut out = Vec::new();
    for run in 0..runs {
        if run > 0 {
            env.reset_stack(sid).unwrap();
        }
        env.run(sid).unwrap_or_else(|e| panic!("run {run} failed: {e}\n{src}"));
        out.push(env.take_output().join("\n"));
    }
    out
}

fn same(name: &str, src: &str) {
    let fast = output(src, 8, RunPolicy::REPLAY);
    let reference = output(src, 8, RunPolicy::REPLAY.with_memo(false));
    assert_eq!(fast, reference, "{name}: memoization changed the output of\n{src}");
}

/// `tick` does nothing until `on` is set in run 3, then runs `body`.
/// `outer` is the scope whose replay check puts `tick` on trial.
fn first_effect(decls: &str, body: &str, shown: &str) -> String {
    format!(
        "state var hour = 0\nstate var on = false\n{decls}\n\
         fn tick() -> int\n  if !get on then return 0 end\n{body}\nend\n\
         fn outer(u: int) -> int\n  tick() + u\nend\n\
         set hour += 1\nlet o = outer(5)\nif get hour == 3 then set on = true end\n\
         print(\"{{get hour}} {{o}} {shown}\")\n"
    )
}

#[test]
fn a_trial_does_not_write_a_cell() {
    same("cell", &first_effect("state var n = 0", "  set n += 1\n  1", "{get n}"));
}

#[test]
fn a_trial_does_not_edit_a_container_in_place() {
    same("var list", &first_effect("state var xs = [0, 0]", "  set xs[0] = get xs[0] + 1\n  1", "{get xs}"));
    same("state list", &first_effect("", "  state xs = []\n  xs = append(xs, 1)\n  len(xs)", ""));
    same("state field", &first_effect("", "  state r = {n: 0}\n  r.n = r.n + 1\n  r.n", ""));
}

#[test]
fn a_trial_does_not_write_or_create_state() {
    same("state", &first_effect("", "  state n = 0\n  n += 1\n  n", ""));
    same("state var", &first_effect("", "  state var n = 0\n  set n += 1\n  get n", ""));
}

#[test]
fn a_trial_does_not_print_or_draw_a_random_number() {
    same("print", &first_effect("", "  print(\"tick\")\n  1", ""));
    same("random", &first_effect("", "  int(random() * 1000.0)", "{int(random() * 1000.0)}"));
}

#[test]
fn a_trial_stops_inside_a_callback_and_a_nested_call() {
    same("callback", &first_effect("state var n = 0", "  forEach([1, 2], fn(x) set n += x end)\n  1", "{get n}"));
    same(
        "nested",
        &first_effect("state var n = 0\nfn deep(k: int) -> int\n  if k > 0 then return deep(k - 1) end\n  set n += 1\n  1\nend",
            "  deep(3)", "{get n}"),
    );
}

#[test]
fn a_trial_does_not_leave_a_speculative_call_behind() {
    same(
        "speculate",
        &first_effect("state var n = 0\nfn go() -> int\n  set n += 1\n  get n\nend", "  speculate_value(go)", "{get n}"),
    );
}

/// The parent writes `x` before it calls the child. A replay will write it
/// again, so the child must be checked, and tried, against that value, not
/// against what the slot holds before the replay.
#[test]
fn a_trial_reads_what_its_parent_is_about_to_write() {
    let program = |read: &str| {
        format!(
            "state var hour = 0\nstate var x = 0\nstate var y = 1\n\
             fn child() -> int\n  {read}\nend\n\
             fn parent(u: int) -> int\n  set x = 5\n  child() + u\nend\n\
             set hour += 1\nset x = 0\nlet o = parent(0)\n\
             if get hour == 3 then set y = 2 end\nprint(\"{{get hour}} {{o}} {{get x}}\")\n"
        )
    };
    same("cell", &program("if get x == 5 && get y == 2 then 99 else 7 end"));
    // The write is a sibling's, one call away.
    same(
        "sibling",
        "state var hour = 0\nstate var x = 0\nstate var y = 1\n\
         fn put(v: int)\n  set x = v\nend\n\
         fn child() -> int\n  if get x == 5 && get y == 2 then 99 else 7 end\nend\n\
         fn parent(u: int) -> int\n  put(5)\n  child() + u\nend\n\
         set hour += 1\nset x = 0\nlet o = parent(0)\n\
         if get hour == 3 then set y = 2 end\nprint(\"{get hour} {o} {get x}\")\n",
    );
}

/// The parent's own `var` keeps no history: after the parent has moved on, it
/// holds what the parent left in it, not what the child found.
#[test]
fn a_trial_does_not_read_a_parents_own_var_as_it_ended() {
    same(
        "own var",
        "state var hour = 0\nstate var y = 1\n\
         fn child(read) -> int\n  if read() == 5 && get y == 2 then 99 else 7 end\nend\n\
         fn parent(u: int) -> int\n  var x = 5\n  let r = child(fn() get x)\n  set x = 0\n  r + u + get x\nend\n\
         set hour += 1\nlet o = parent(0)\n\
         if get hour == 3 then set y = 2 end\nprint(\"{get hour} {o}\")\n",
    );
}

/// A slot only a trial reached is not kept alive by it: the parent, run
/// again, no longer calls the child that has it.
#[test]
fn a_trial_does_not_keep_state_alive() {
    same(
        "sweep",
        "state var hour = 0\nstate var y = 0\n\
         fn keep() -> int\n  state n = int(random() * 1000.0)\n  n\nend\n\
         fn child() -> int\n  if get y == 1 then return 1 end\n  keep()\nend\n\
         fn other() -> int\n  if get y == 1 then 0 else keep() end\nend\n\
         fn parent(u: int) -> int\n  if child() == 1 then return other() end\n  keep() + u\nend\n\
         set hour += 1\nlet o = parent(0)\n\
         if get hour == 3 || get hour == 5 then set y = 1 - get y end\nprint(\"{get hour} {o}\")\n",
    );
}

/// The trial is the first thing ever to emit on the channel.
#[test]
fn a_trial_does_not_emit_on_a_new_channel() {
    let src = "import io\nstate var hour = 0\nstate var on = false\n\
         fn child() -> int\n  if get on then push_output(symbol(\"new\"), 1) end\n  if get on then 1 else 0 end\nend\n\
         fn parent(u: int) -> int\n  child() + u\nend\n\
         set hour += 1\nlet o = parent(0)\nif get hour == 3 then set on = true end\n";
    let mut env = Env::new();
    env.set_policy(RunPolicy::REPLAY);
    let pid = env.load_program(src).unwrap();
    let sid = env.create_stack(pid).unwrap();
    let sym = env.intern_symbol("new");
    let mut emitted = Vec::new();
    for run in 0..5 {
        if run > 0 {
            env.reset_stack(sid).unwrap();
        }
        env.run(sid).unwrap();
        emitted.push(env.take_output_buffer(sym).len());
    }
    assert_eq!(emitted, [0, 0, 0, 1, 1]);
}

/// What a trial computes is not what the program's names held.
#[test]
fn a_trial_leaves_observations_and_emits_alone() {
    let src = "import io\nstate var hour = 0\nstate var y = 0\n\
         fn child(k: int) -> int\n  let seen = get y * 10 + k\n  push_output(symbol(\"c\"), seen)\n  seen\nend\n\
         fn parent(u: int) -> int\n  if get y == 1 then return u end\n  child(1) + u\nend\n\
         fn first(u: int) -> int\n  child(2) + u\nend\n\
         set hour += 1\nlet o = first(parent(0))\nif get hour == 3 then set y = 1 end\n";
    let run = |policy| {
        let mut env = Env::new();
        env.set_policy(policy);
        env.observations_mut().enable();
        let pid = env.load_program(src).unwrap();
        let sid = env.create_stack(pid).unwrap();
        let sym = env.intern_symbol("c");
        let mut log = Vec::new();
        for run in 0..6 {
            if run > 0 {
                env.reset_stack(sid).unwrap();
            }
            env.run(sid).unwrap();
            let emits = env.take_output_buffer(sym);
            log.push(format!("{:?} {:?}", emits, env.get_observations_json(pid, sid)));
        }
        log
    };
    assert_eq!(run(RunPolicy::REPLAY), run(RunPolicy::REPLAY.with_memo(false)));
}

/// A run that raised an error leaves its memo scopes open; the program can
/// still be forked, and the fork run.
#[test]
fn a_program_whose_run_failed_can_be_forked() {
    let mut env = Env::new();
    env.set_policy(RunPolicy::REPLAY);
    let src = "state var n = 0\nset n += 1\nfn f(k: int) -> int\n  let xs = [1, 2]\n  xs[k]\nend\nf(get n * 5)\n";
    let pid = env.load_program(src).unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap_err();
    env.run_speculative(sid).unwrap_err();
    let fork = env.fork_execution(sid).unwrap();
    env.restore_execution(sid, fork).unwrap();
}

/// Random programs: a few functions that read and write shared cells, keep
/// `state`, edit containers in place, print, draw random numbers, emit and
/// call one another, with inputs that change only now and then (so records
/// go stale one at a time, which is what puts a child on trial).
mod generated {
    use super::*;

    struct Gen(u64);

    impl Gen {
        fn below(&mut self, n: u64) -> u64 {
            // xorshift64*
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % n
        }

        fn int(&mut self, f: u64) -> String {
            match self.below(if f > 0 { 9 } else { 7 }) {
                0 => "get a".into(),
                1 => "get b".into(),
                2 => "get c".into(),
                3 => "u".into(),
                4 => format!("{}", self.below(4)),
                5 => format!("get xs[{}]", self.below(3)),
                6 => "get v".into(),
                _ => format!("f{}({})", self.below(f), self.below(3)),
            }
        }

        fn cond(&mut self, f: u64) -> String {
            let op = ["==", "<", ">", "!="][self.below(4) as usize];
            format!("({}) % 5 {op} {}", self.int(f), self.below(4))
        }

        fn stmt(&mut self, f: u64, i: u64, depth: u64, out: &mut String) {
            let pad = "  ".repeat(depth as usize + 1);
            match self.below(if depth < 2 { 15 } else { 9 }) {
                0 => *out += &format!("{pad}set {} = {}\n", ["a", "b", "c"][self.below(3) as usize], self.int(f)),
                1 => *out += &format!("{pad}set v = get v + {}\n", self.int(f)),
                2 => *out += &format!("{pad}set xs[{}] = {}\n", self.below(3), self.int(f)),
                3 => *out += &format!("{pad}print(\"f{f}.{i} {{get v}}\")\n"),
                4 => *out += &format!("{pad}set v = get v + int(random() * 9.0)\n"),
                5 => *out += &format!("{pad}push_output(symbol(\"ch\"), get v)\n"),
                6 | 7 if f > 0 => *out += &format!("{pad}set v = get v + f{}({})\n", self.below(f), self.below(3)),
                8 => *out += &format!("{pad}forEach([1, 2], fn(k) set v = get v + k * ({}) end)\n", self.int(0)),
                9..=14 => {
                    *out += &format!("{pad}if {} then\n", self.cond(f));
                    for j in 0..1 + self.below(2) {
                        self.stmt(f, i * 4 + j, depth + 1, out);
                    }
                    *out += &format!("{pad}end\n");
                }
                _ => *out += &format!("{pad}set v = get v * 3 + 1\n"),
            }
        }

        fn program(&mut self) -> String {
            let mut out = String::from(
                "import io\nstate var hour = 0\nstate var a = 0\nstate var b = 1\nstate var c = 2\nstate var xs = [0, 1, 2]\n",
            );
            let fns = 3 + self.below(3);
            for f in 0..fns {
                out += &format!("fn f{f}(u: int) -> int\n  var v = u\n");
                if self.below(3) == 0 {
                    out += "  state n = 0\n";
                    if self.below(2) == 0 {
                        out += "  n = n + 1\n";
                    }
                    out += "  set v = get v + n\n";
                }
                for i in 0..1 + self.below(4) {
                    self.stmt(f, i, 0, &mut out);
                }
                out += &format!("  (get v * 7 + {}) % 1000\nend\n", self.int(f));
            }
            out += "set hour += 1\n";
            for cell in ["a", "b", "c"] {
                let every = 2 + self.below(5);
                let to = self.below(4);
                out += &format!("if get hour % {every} == 0 then set {cell} = (get {cell} + {to}) % 5 end\n");
            }
            for k in 0..1 + self.below(3) {
                out += &format!("print(\"= {k} {{f{}({})}}\")\n", fns - 1 - k.min(fns - 1), self.below(3));
            }
            out += "print(\"{get a} {get b} {get c} {get xs}\")\n";
            out
        }
    }

    /// Everything a host can see of 14 runs of `src`, and the memo's
    /// `(hits, re-executions)`. `speculate`: with a speculative run after
    /// each real one, which must not show either.
    fn trace(src: &str, policy: RunPolicy, speculate: bool) -> (Vec<String>, (u64, u64)) {
        let mut env = Env::new();
        env.set_policy(policy);
        env.set_seed(11);
        env.observations_mut().enable();
        let pid = env.load_program(src).unwrap_or_else(|e| panic!("compile failed: {e}\n{src}"));
        let sid = env.create_stack(pid).unwrap();
        let sym = env.intern_symbol("ch");
        let mut log = Vec::new();
        let mut stats = (0, 0);
        for run in 0..14 {
            if run > 0 {
                env.reset_stack(sid).unwrap();
            }
            let end = env.run(sid).map(|_| ());
            if speculate {
                let _ = env.run_speculative(sid);
            }
            let mut state: Vec<_> = env.get_state_json(pid, sid).into_iter().map(|(k, v)| format!("{k}={v}")).collect();
            state.sort();
            log.push(format!(
                "run {run} {end:?}\n{}\nemits {:?}\nstate {state:?}\nseen {:?}",
                env.take_output().join("\n"),
                env.take_output_buffer(sym),
                env.get_observations_json(pid, sid),
            ));
            let s = env.memo_stats(sid).unwrap();
            stats.0 += s.hits;
            stats.1 += s.reexecs;
            if end.is_err() {
                break;
            }
        }
        (log, stats)
    }

    #[test]
    fn memoized_runs_of_generated_programs_match_plain_ones() {
        let programs: u64 = std::env::var("PETAL_MEMO_FUZZ").ok().and_then(|n| n.parse().ok()).unwrap_or(60);
        let (mut hits, mut trials) = (0, 0);
        // Another range of programs, to run several at once.
        let from: u64 = std::env::var("PETAL_MEMO_FUZZ_FROM").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
        for seed in from + 1..=from + programs {
            let src = Gen(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)).program();
            let (fast, stats) = trace(&src, RunPolicy::REPLAY, true);
            let (plain, _) = trace(&src, RunPolicy::REPLAY.with_memo(false), false);
            if let Some((f, p)) = fast.iter().zip(&plain).find(|(f, p)| f != p) {
                panic!("seed {seed}: memoization changed a run\n--- program\n{src}\n--- memoized\n{f}\n--- plain\n{p}");
            }
            assert_eq!(fast.len(), plain.len());
            hits += stats.0;
            trials += stats.1;
        }
        assert!(hits > programs && trials > programs / 2, "the generator no longer reaches the memo: {hits} hits, {trials} trials");
    }
}
