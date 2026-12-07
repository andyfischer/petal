//! The bit builtins (`bit_and` ... `bit_shr`) and the deterministic
//! transcendentals: docs/feedback/upstream-triage-2026-12.md.

use petal::env::Env;
use petal::value::value_to_display_string;

fn eval(src: &str) -> String {
    let mut env = Env::new();
    let v = env
        .run_source(src)
        .unwrap_or_else(|e| panic!("{src:?} failed: {e}"));
    value_to_display_string(&v, env.heap())
}

fn eval_err(src: &str) -> String {
    let mut env = Env::new();
    match env.run_source(src) {
        Ok(v) => panic!("{src:?} succeeded with {}", value_to_display_string(&v, env.heap())),
        Err(e) => e,
    }
}

#[test]
fn bit_operations_on_ints() {
    assert_eq!(eval("bit_and(12, 10)"), "8");
    assert_eq!(eval("bit_or(12, 10)"), "14");
    assert_eq!(eval("bit_xor(12, 10)"), "6");
    assert_eq!(eval("bit_not(0)"), "-1");
    assert_eq!(eval("bit_and(15, bit_not(4))"), "11");
    assert_eq!(eval("bit_shl(1, 4)"), "16");
    assert_eq!(eval("bit_shr(16, 4)"), "1");
    // Arithmetic right shift: the sign is kept.
    assert_eq!(eval("bit_shr(-8, 1)"), "-4");
    // A left shift drops what passes the top; it does not raise overflow.
    assert_eq!(eval("bit_shl(1, 63)"), "-9223372036854775808");
    assert_eq!(eval("bit_shl(3, 63)"), "-9223372036854775808");
}

#[test]
fn bit_operations_refuse_floats_and_bad_shifts() {
    let e = eval_err("bit_and(1.5, 1)");
    assert!(e.contains("bit_and() expects an int as argument 1, got float"), "{e}");
    let e = eval_err("bit_shl(1, 64)");
    assert!(e.contains("shift count must be from 0 to 63, got 64"), "{e}");
    let e = eval_err("bit_shr(1, -1)");
    assert!(e.contains("shift count must be from 0 to 63, got -1"), "{e}");
}

/// Collision layers the way Cheesecake's games want them, without
/// subtracting a bit that may not be set.
#[test]
fn flags() {
    let src = "let CAR = bit_shl(1, 1)\nlet CREW = bit_shl(1, 2)\n\
               let mask = bit_or(CAR, CREW)\n\
               let no_car = bit_and(mask, bit_not(CAR))\n\
               [bit_and(mask, CAR) != 0, bit_and(no_car, CAR) != 0, bit_and(bit_and(no_car, bit_not(CAR)), CREW) != 0]";
    assert_eq!(eval(src), "[true, false, true]");
}

/// A 32-bit integer hash (lowbias32) is exact on the CPU: the same bits a
/// GPU's `uint` arithmetic gives. Values from a reference implementation.
#[test]
fn a_32_bit_hash_is_exact() {
    let src = "let M = 4294967295\n\
               fn mul32(a: int, b: int) -> int\n  \
                 let lo = bit_and(a * bit_and(b, 65535), M)\n  \
                 let hi = bit_and(bit_shl(bit_and(a * bit_shr(b, 16), 65535), 16), M)\n  \
                 bit_and(lo + hi, M)\n\
               fn lowbias32(x0: int) -> int\n  \
                 let x = bit_xor(x0, bit_shr(x0, 16))\n  \
                 x = mul32(x, 2146121005)\n  \
                 x = bit_xor(x, bit_shr(x, 15))\n  \
                 x = mul32(x, 2221713035)\n  \
                 bit_xor(x, bit_shr(x, 16))\n\
               [lowbias32(1), lowbias32(12345), lowbias32(4294967295)]";
    assert_eq!(eval(src), "[1753845952, 2435775735, 1734902346]");
}

/// The transcendental builtins come from the `libm` crate, not the
/// platform's libm, so these bits are the same on every target. A change
/// here is a change to every replay and state hash.
#[test]
fn transcendentals_have_pinned_bits() {
    let src = "[sin(1.0), cos(1.0), tan(1.0), atan2(1.0, 2.0), exp(1.5), log(7.0), pow(1.1, 7.3), hypot(3.0, 4.5)]";
    let mut env = Env::new();
    env.run_source(&format!("let xs = {src}\nfor x in xs do\n  print(x)\nend")).unwrap();
    let got: Vec<String> = env.take_output();
    let want: Vec<String> = [
        libm::sin(1.0),
        libm::cos(1.0),
        libm::tan(1.0),
        libm::atan2(1.0, 2.0),
        libm::exp(1.5),
        libm::log(7.0),
        libm::pow(1.1, 7.3),
        libm::hypot(3.0, 4.5),
    ]
    .iter()
    .map(|x| format!("{x:?}"))
    .collect();
    assert_eq!(got, want);
}
