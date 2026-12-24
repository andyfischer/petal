#!/usr/bin/env bash
#
# extensive-tests.sh — run the Rust test suites that no CI job runs
# (`make extensive-tests`). Too slow for every change; run before a release,
# after a change to core's embedding API, or when one of these crates is
# touched. Every suite runs even when an earlier one fails; a pass/fail
# summary comes at the end and the exit status is non-zero if any failed.
# Within a suite, --no-fail-fast runs every test binary past a failing one.
#
# Prerequisites: SDL2 with SDL2_image and SDL2_ttf (petal-desktop-sdl,
# petal-fantasy-nes and Garden), and a C compiler (tree-sitter-petal).
#   macOS:  brew install sdl2 sdl2_image sdl2_ttf
#   Ubuntu: apt-get install libsdl2-dev libsdl2-image-dev libsdl2-ttf-dev
# On macOS with Homebrew, /opt/homebrew/lib is added to LIBRARY_PATH so the
# linker finds SDL2.
#
# NICE (set by the Makefile; `make NICE= extensive-tests` drops it) prefixes
# each cargo command. Extra arguments are passed to every `cargo test`, e.g.
# `tools/extensive-tests.sh --no-run` only builds the tests.

set -u

cd "$(dirname "$0")/.."

NICE=${NICE-nice -n 10}

if [ "$(uname -s)" = Darwin ] && [ -d /opt/homebrew/lib ]; then
    export LIBRARY_PATH="/opt/homebrew/lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
fi

# Each is a directory with its own Cargo.toml (its own target/).
SUITES=(
    core-sdk/programs-as-documents
    core-sdk/petal-query
    core-sdk/gpp
    core-sdk/petal-batch
    core-sdk/petal-session
    core-stdlib/query/native
    integrations/petal-desktop-sdl
    integrations/petal-web-canvas/rust
    editor-support/tree-sitter-petal
    examples/custom-apps/petal-fantasy-nes
    garden
)

results=()
failed=0
for dir in "${SUITES[@]}"; do
    echo
    echo "==> $dir: cargo test --no-fail-fast ${*-}"
    # shellcheck disable=SC2086 # NICE is a command prefix, split on purpose
    if (cd "$dir" && $NICE cargo test --no-fail-fast ${@+"$@"}); then
        results+=("  pass  $dir")
    else
        results+=("  FAIL  $dir")
        failed=$((failed + 1))
    fi
done

echo
echo "==> extensive-tests summary"
printf '%s\n' "${results[@]}"
echo "  $((${#SUITES[@]} - failed)) of ${#SUITES[@]} suites passed"
[ "$failed" -eq 0 ]
