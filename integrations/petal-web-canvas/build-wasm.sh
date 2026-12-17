#!/bin/bash
set -e
# Usage: build-wasm.sh [--light] [--size]
#
# (neither)  the whole runtime, opt-level 2, into ../pkg
# --light    a runtime that only plays sketches: without edit mode (`edit_*`)
#            and `migrate_old_code` (the crate's `edit` and `migrate`
#            features), opt-level "s", into ../pkg-light
# --size     opt-level "z": smaller again, frames about 1.4x slower
#
# Sizes and frame times: docs/tasks/wasm-size-improvements.md.
PROFILE=speed
PKG=pkg
FEATURES=()
for arg in "$@"; do
  case "$arg" in
    --light)
      PKG=pkg-light
      FEATURES=(--no-default-features)
      [ "$PROFILE" = size ] || { PROFILE=light; export CARGO_PROFILE_RELEASE_OPT_LEVEL=s; }
      ;;
    --size)
      PROFILE=size
      export CARGO_PROFILE_RELEASE_OPT_LEVEL=z
      ;;
    *) echo "build-wasm.sh: unknown option $arg (--light, --size)" >&2; exit 2 ;;
  esac
done
cd "$(dirname "$0")/rust"
REPO_ROOT="$(git rev-parse --show-toplevel)"
wasm-pack build --target web ${FEATURES[@]+-- "${FEATURES[@]}"}
rm -rf "../$PKG"
cp -r pkg "../$PKG"
# Stamp the pkg with the Petal it was built from, so a project that vendors
# it can tell which one it has.
{
  echo "commit=$(git rev-parse HEAD)"
  if [ -n "$(git status --porcelain -- "$REPO_ROOT/core" "$REPO_ROOT/core-sdk" "$REPO_ROOT/integrations")" ]; then
    echo "dirty=true"
  else
    echo "dirty=false"
  fi
  echo "profile=$PROFILE"
  echo "built=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} > "../$PKG/BUILD_INFO"
echo "WASM build complete → petal-web-canvas/$PKG/"
