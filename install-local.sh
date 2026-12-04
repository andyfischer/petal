#!/bin/sh
# Install the `petal` binary from this checkout into cargo's bin dir.
set -e
cd "$(dirname "$0")"

# --force: replace whatever `petal` is installed, including one installed from
# the old `core/` package path before the binary moved to `cli/`.
cargo install --force --path cli
