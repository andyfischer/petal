# Feedback: math builtins differ between native and WASM hosts

From: Legends, M4-T10 (cross-platform determinism check), 2026-12-07.

## What we saw

Legends runs one simulation in two hosts: a native server (macOS arm64) and a client that may be
WASM (`wasm32-unknown-emscripten`). Every tick's state hash must agree bit for bit, so a replay or
a prediction on one machine matches the server on another.

In the C++ side we measured the platform libms against each other over 4,000,001 floats in
[-pi, pi]: macOS's `sinf` and Emscripten's (musl's) disagree in the last bit for 488 inputs,
`cosf` for 534, `tanf` for 681,430 (17%). `sqrtf` agreed everywhere (IEEE requires it to be
correctly rounded). Legends now uses its own deterministic sin/cos/tan in simulation code
(`foundation/core/det_math`: double arithmetic with + - * / only, contraction off).

Petal's `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `log`, `pow`, `hypot`
(`core/src/builtins/math.rs`) call `f64::sin` and friends, which go to the platform libm. These are
not specified to be correctly rounded, and Apple's libm, musl and glibc differ in the last bit for
some inputs. A world script that uses them in simulation state (a spawn ring, an angle in a rule)
would hash differently on the native server and in a WASM client.

Not hit yet: Legends' movement world uses no script trig. It will matter once game scripts do
(M5 combat, abilities with angles).

## What would help

One of, in order of preference:

1. Deterministic implementations of the transcendental builtins (sin, cos, tan, asin, acos, atan,
   atan2, exp, log, pow), the same bits on every target: e.g. a pure-Rust port of a correctly
   rounded or fixed-algorithm library (CORE-MATH, or `libm` the crate, which is a musl port with no
   platform calls), used on every target instead of `f64::sin`.
2. A host switch to replace these natives (the host registers its own `sin`), with the effect row
   unchanged, so Legends can route them to its deterministic layer.

Also worth a line in the docs: `+ - * / sqrt` on floats are the same everywhere; the
transcendental builtins are not, today.

## How to reproduce

Compile a loop over `sinf(x)` for x in [-pi, pi] natively and with `emcc`, print the bits, diff.
Legends' record of it: `docs/plan/evidence/M4/determinism.md`.
