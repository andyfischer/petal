//! A block holds at most 65,535 values (registers are `u16`). Source past the
//! limit is a load error that says so, not a register index that wraps
//! (wrong values in release, a panic in debug).

use petal::env::Env;

/// `[0, 1, …, n-1]`, one literal per element.
fn list_literal(n: usize) -> String {
    let items: Vec<String> = (0..n).map(|i| i.to_string()).collect();
    format!("[{}]", items.join(", "))
}

/// The error loading and running `src` ends in. Lowering to bytecode
/// happens on the way to the first run, so its errors come from `run`.
fn load_err(src: &str) -> String {
    let mut env = Env::new();
    let pid = match env.load_program(src) {
        Ok(pid) => pid,
        Err(e) => return e.to_string(),
    };
    let sid = env.create_stack(pid).map_err(|e| e.to_string());
    match sid.and_then(|sid| env.run(sid).map_err(|e| e.to_string())) {
        Ok(_) => panic!("a program past the register limit ran"),
        Err(e) => e,
    }
}

#[test]
fn a_block_past_the_limit_is_a_compile_error() {
    let src = format!(
        "let xs = {}\nprint(xs[0], xs[1], xs[69999])\n",
        list_literal(70_000)
    );
    let err = load_err(&src);
    assert!(err.contains("too many values (limit 65,535)"), "{err}");
    // Reported once, at the statement that ran out.
    assert_eq!(err.matches("too many values").count(), 1, "{err}");
    assert!(err.contains("line 1"), "{err}");
}

#[test]
fn a_block_under_the_limit_runs() {
    let src = format!(
        "let xs = {}\nprint(xs[0], xs[1], xs[59999])\n",
        list_literal(60_000)
    );
    let mut env = Env::new();
    let pid = env.load_program(&src).unwrap();
    let sid = env.create_stack(pid).unwrap();
    env.run(sid).unwrap();
    assert_eq!(env.take_output(), ["0 1 59999"]);
}

/// Each block fits, but one function's blocks together do not: lowering lays
/// them out in one register file, and says so instead of panicking.
#[test]
fn a_function_whose_blocks_overflow_together_is_a_load_error() {
    let big = list_literal(40_000);
    let src = format!(
        "fn f(a)\n  if a then\n    let xs = {big}\n    print(xs[0])\n  else\n    let ys = {big}\n    print(ys[1])\n  end\nend\nf(true)\n"
    );
    let err = load_err(&src);
    assert!(
        err.contains("function 'f' has too many values (limit 65,535 across its blocks)"),
        "{err}"
    );
}
