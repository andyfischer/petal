# Formal verification

Petal's core semantics are checked in three layers, from strongest guarantee
over the narrowest code to weakest guarantee over the widest:

| Layer | What it covers | Guarantee | Where |
|---|---|---|---|
| **Kani proofs** | The pure numeric kernels every operator and builtin delegates to | Holds for **every** input (bit-precise, 64-bit ints and IEEE floats) | `core/src/numeric.rs`, `core/src/proofs/` |
| **Exhaustive value laws** | `==`, hashing and ordering over containers (lists, records, class instances, enums, maps) | Holds for every pair and triple in a bounded universe of values | `value::tests` in `core/src/value.rs` |
| **Small-scope exhaustive programs** | Lexer, parser, compiler, type checker, optimizer and VM end to end | Holds for every program in a bounded space (every token sequence up to length N; every expression up to depth D) | `core/tests/all/small_scope.rs` |

This sits on top of the existing randomized nets: the differential fuzzer
(`backend/bytecode/fuzz.rs`), which checks that the optimizer never changes a
program's result, and the golden example corpus.

## Why this shape

A proof is only as useful as the code it covers. The verified kernels are
therefore not models *of* the runtime but code *in* it: `backend::ops`,
`value::values_equal`, `value::hash_value`, `sort`, `slice`, `range`,
`random_int` and the index operators all call into `numeric.rs`, so a proof
about `numeric::num_cmp` is a proof about what `a < b` does in a running
program. Kernels are kept free of heap access, allocation and string
formatting — errors are small enums that the caller turns into messages —
which is what keeps them cheap for the model checker.

Where a property depends on the heap (records, lists), a model checker is the
wrong tool. Those laws are checked by exhaustive enumeration instead, relying
on the *small-scope hypothesis*: most bugs have a small counterexample.

## What is proven

`cargo kani` proves each of these for every input. Most take seconds to a
couple of minutes each with the CaDiCaL solver on an M-series Mac; the ones
that bit-blast a 64-bit division are far slower (`int_div_is_exact` about 13
minutes).

Division is the model checker's weak spot. `int_div_is_exact` is
restated without dividing in the spec and still takes about 13 minutes on
an idle machine (an hour or more under load);
`range_len` (a ceiling division) did not finish in an hour even with bounded
inputs, so it is checked by an exhaustive unit test in `numeric.rs` instead
(every small range against a naive count, and every combination of i64
extremes against the exact characterization).

| Harness | Property |
|---|---|
| `int_add_is_exact`, `int_sub_is_exact`, `int_mul_is_exact` | Checked `+ - *` return exactly the mathematical (i128) result when it fits in i64, and `Overflow` otherwise. Never panic. |
| `int_div_is_exact` | `/` returns the truncated quotient, characterized division-free: `a = q·b + r`, `\|r\| < \|b\|`, `r` zero or of `a`'s sign. Zero divisor → `DivisionByZero`; only `i64::MIN / -1` overflows. |
| `int_mod_errors_are_exact` | `%` fails exactly on a zero divisor and never overflows (`i64::MIN % -1` is 0). Its value is `wrapping_rem` by construction; asserting it would put a 64-bit division in the formula. |
| `int_neg_is_exact`, `int_abs_is_exact` | `-x` and `abs(x)` are exact; only `i64::MIN` is refused. |
| `cmp_int_float_is_exact` | Comparing an int with a float is exact: `i < f` iff `i < ⌈f⌉`, `i > f` iff `i > ⌊f⌋`, no rounding of `i` to 53 bits. |
| `num_cmp_is_antisymmetric` | `cmp(a, b)` is `cmp(b, a)` reversed; unordered iff NaN is involved. |
| `num_eq_is_transitive`, `num_lt_is_transitive`, `num_eq_lt_compose` | `==` and `<` on numbers are transitive and compose, across int and float. |
| `num_total_cmp_is_antisymmetric`, `num_total_cmp_is_transitive` | The `sort` order is a total order (the precondition of `slice::sort_by`, which panics otherwise). |
| `num_total_cmp_agrees_with_lt` | The `sort` order agrees with `<` wherever `<` is defined. |
| `num_key_matches_eq` | The hash key of a number agrees with `==` in both directions, so `memo(key)`, a keyed loop and a `Map` treat `==` keys as one key. |
| `resolve_index_is_exact`, `checked_index_is_exact` | `xs[i]` and `xs[i] = v` address slot `i` (or `len + i` for negative `i`) exactly when it exists, with no truncating `i64 → usize` cast on 32-bit (wasm) targets. A string index `s[i]` goes through the same kernel with `len` as the code-point count. |
| `clamp_slice_bound_is_exact` | `slice` bounds are the resolved index clamped into `0..=len`, for a list and (in code points) for a string. |
| `range_nth_is_exact` | Every element of `range(start, end, step)` is computed without wraparound. (The length, `range_len`, is checked exhaustively; see above.) |
| `scale_unit_to_range_stays_in_range` | `random_int(lo, hi)` is always in `[lo, hi)`, for every generator output, including spans wider than `i64::MAX`. |

`proofs/spec_sanity.rs` holds `#[kani::should_panic]` harnesses that run the
same properties against the implementations these kernels replaced; Kani must
find a counterexample in each. They guard against a vacuous spec, one that
would pass any implementation.

## Semantics the specs settle

`2 == 2.0`, so the two share a `memo` or loop key. NaN is unordered under `<`
and sorts last. Functions compare by identity. The regression tests for the
bugs the specs turned up are in `core/tests/all/core_semantics.rs`.

## Running

Install Kani once (it brings its own toolchain and the CBMC model checker):

```bash
cargo install --locked kani-verifier
cargo kani setup
```

Then, from `core/`:

```bash
cargo kani --solver cadical                                  # every harness (the division proofs dominate)
cargo kani --harness proofs::numeric::int_mod_errors_are_exact  # one harness
cargo kani --harness proofs::spec_sanity                     # the should_panic checks
```

`make prove` runs the whole set. The proofs are compiled only under
`cfg(kani)`, so ordinary builds and `cargo test` never see them.

The exhaustive checks are ordinary tests and run with `cargo test`. Their
bounds are kept small by default so the suite stays fast; raise them for a
soak run:

```bash
PETAL_SMALL_SCOPE_TOKENS=4 cargo test --release --test all small_scope::   # 6.3M programs, ~1 min
PETAL_SMALL_SCOPE_DEPTH=3  cargo test --release --test all small_scope::   # much larger
```

## Adding a proof

1. Pull the rule into `numeric.rs` (or another heap-free module) as a pure
   function over scalars, returning a small error enum rather than a
   formatted `String`.
2. Call it from the runtime so the proof covers what programs run. Do not keep
   a second copy of the logic.
3. State the *full* contract in `proofs/`, against an independent reference
   (usually i128 arithmetic), not only "does not panic".
4. If the property is expensive (three symbolic floats, 128-bit division),
   split it by case or restate it without division, and add
   `#[kani::solver(cadical)]`.
5. Add a `should_panic` harness in `spec_sanity.rs` if there is an older or
   plausible wrong implementation, to show the spec can tell them apart.

## What is not covered

The optimizer passes, hot reload's `transfer_state`, the heap and the
collector, and programs longer than the small scope are checked by
differential fuzzing and tests, not by a proof or an exhaustive check.
