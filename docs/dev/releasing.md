# Releasing Petal

How prebuilt `petal` binaries are built and published, how the one-line
installer works, and the ordered steps for cutting a release. Garden is
released separately, see [releasing-garden.md](releasing-garden.md).

## The pieces

| Piece | Where | Role |
|-------|-------|------|
| `.github/workflows/release-petal.yml` | this repo | Builds the CLI for every target on a tag push and publishes a GitHub Release. |
| `dist/install.sh` | this repo | The installer. Served at `https://petal-lang.org/install.sh`. |
| `dist/uninstall.sh` | this repo | The uninstaller. Served at `https://petal-lang.org/uninstall.sh`. |

End-to-end flow:

```
user runs curl … petal-lang.org/install.sh | sh
      │
      ▼
install.sh detects OS/arch → downloads
  github.com/andyfischer/petal/releases/latest/download/petal-<target>.tar.gz
      │  (verifies the .sha256 alongside it)
      ▼
extracts, installs to ~/.petal/bin/petal, adds it to PATH
```

The website is deployed from its own repo; the scripts it serves are copies of
the two in `dist/`, which are the source of truth.

`install.sh` also writes `~/.petal/uninstall.sh`, a trimmed copy of
`dist/uninstall.sh`; keep the two aligned when changing uninstall behavior.

## The workflow

Pushing a `v*` tag runs the `Release Petal` workflow. The tag must be the Cargo
version with a `v` prefix; the build fails if they disagree, so
`petal --version` always matches the tag. Its `build` matrix compiles the
`petal` binary for four targets and uploads each as an artifact:

| Target | Runner | How |
|--------|--------|-----|
| `aarch64-apple-darwin` | `macos-15` | native `cargo build --release` |
| `x86_64-apple-darwin` | `macos-15` | cross via `cargo build --target` |
| `x86_64-unknown-linux-musl` | `ubuntu-latest` | `cargo-zigbuild` (static) |
| `aarch64-unknown-linux-musl` | `ubuntu-latest` | `cargo-zigbuild` (static) |

The two targets the runners can execute (`aarch64-apple-darwin`,
`x86_64-unknown-linux-musl`) run the built binary once as a smoke test.
Each build is packaged as `petal-<target>.tar.gz` (containing
`petal-<target>/petal`) plus a `.tar.gz.sha256` checksum.

The `release` job downloads all artifacts and publishes them to a GitHub
Release for the tag (with auto-generated notes). Because the asset names are
version-independent, `releases/latest/download/petal-<target>.tar.gz`
always resolves to the newest release — which is exactly what the installer
requests when no `PETAL_VERSION` is set. The job publishes with
`make_latest: true` to claim that slot (Garden releases publish with
`make_latest: false`). A tag with a hyphen, such as `v1.0.0-rc.1`, is
published as a pre-release and leaves "latest" alone.

You can trigger the workflow from the Actions tab (`workflow_dispatch`) to
**dry-run the builds** without publishing — the `release` job only runs on a
`v*` tag push.

## Installer environment variables

`dist/install.sh` honors:

- `PETAL_INSTALL` — install prefix (default `$HOME/.petal`; binary at `$PETAL_INSTALL/bin/petal`).
- `PETAL_VERSION` — pin a specific tag, e.g. `v0.1.0` (default: latest release).
- `PETAL_RELEASE_BASE` — override the releases base URL (used for local testing).
- `PETAL_NO_MODIFY_PATH=1` — install the binary but don't edit any shell rc file.

## Cutting a release

Steps 4 and 5 are the outward-facing ones (a push and a tag). `$PETAL` is your
checkout of this repository, and `X.Y.Z` the version you decide on.

### Decide for each release

1. **The version number.** `0.x` until the language is stable. A `1.0.0` is a
   stability promise that the README's status line ("early, experimental
   phase") contradicts. A pre-release tag such as `v1.0.0-rc.1` publishes as
   a pre-release and leaves "latest" alone, so the one-liner keeps
   installing the last full release.
2. **The README status line**: keep it in step with the version.
3. **Whether to release with CI red.** The release workflow does not run the
   test suite, so a red `main` does not block it mechanically.
4. **Release notes.** The workflow uses GitHub's generated notes
   (`generate_release_notes: true`). Paste the `CHANGELOG.md` section into
   the release after it is published (step 5).

### 1. Preflight

```bash
cd "$PETAL"
git status --short            # expect: clean
git fetch origin && git status -sb   # expect: main level with origin/main
df -h /                       # a release build needs a few GB free
```

Run the tests the release should stand on. The vitest suite is long, so bound
it (macOS has no `timeout`):

```bash
cargo test --manifest-path core/Cargo.toml
cargo test --manifest-path core-sdk/petal-pkgman/Cargo.toml
cargo test --manifest-path cli/Cargo.toml
perl -e 'alarm shift; exec @ARGV' 1800 npx vitest run
npm run scan-secrets          # the history becomes more visible after a release
```

### 2. Set the version and the changelog

Replace `X.Y.Z` throughout with the version decided above.

```bash
cd "$PETAL"
sed -i '' 's/^version = "0.1.0"$/version = "X.Y.Z"/' core/Cargo.toml
git diff core/Cargo.toml      # expect: exactly one line, under [package]
```

Every workspace that depends on `petal` records its version in a `Cargo.lock`,
and the release workflows build with `--locked`, so each lock file has to be
refreshed or the next `--locked` build of that workspace fails (this includes
Garden's):

```bash
git ls-files '*Cargo.lock' | xargs grep -l '^name = "petal"$' | while read -r f; do
  cargo metadata --format-version 1 --manifest-path "${f%.lock}.toml" >/dev/null
done
git status --short            # expect: core/Cargo.toml and those Cargo.lock files
cargo build --release --locked --manifest-path cli/Cargo.toml
cli/target/release/petal --version   # expect: petal X.Y.Z
```

In `CHANGELOG.md`, rename `## Unreleased` to `## X.Y.Z - YYYY-MM-DD`, add
anything merged since it was written, and put a new empty `## Unreleased`
above it. Apply the README decision. Then:

```bash
git add core/Cargo.toml CHANGELOG.md README.md
git ls-files -m '*Cargo.lock' | xargs git add
git commit -m "chore(release): petal X.Y.Z"
```

### 3. Rehearse the installer locally

This packages the binary the way the workflow does and runs the real installer
against it through a `file://` release base. It publishes nothing and installs
into a scratch directory.

```bash
cd "$PETAL"
target=$(rustc -vV | sed -n 's/host: //p')
rel=$(mktemp -d)
mkdir -p "$rel/latest/download/petal-$target"
cp cli/target/release/petal LICENSE README.md "$rel/latest/download/petal-$target/"
( cd "$rel/latest/download" && tar -czf "petal-$target.tar.gz" "petal-$target" \
  && shasum -a 256 "petal-$target.tar.gz" > "petal-$target.tar.gz.sha256" )

home=$(mktemp -d)
HOME="$home" SHELL=/bin/zsh PETAL_RELEASE_BASE="file://$rel" sh dist/install.sh
env -i HOME="$home" PATH="$home/.petal/bin:/usr/bin:/bin" petal --version      # petal X.Y.Z
env -i HOME="$home" PATH="$home/.petal/bin:/usr/bin:/bin" petal run -e 'print(1 + 2)'   # 3
cat "$home/.zshrc"            # expect: one "# petal" block
HOME="$home" sh "$home/.petal/uninstall.sh"
ls -a "$home"                 # expect: no .petal; .zshrc has no petal lines
```

### 4. Push and dry-run the release builds

Build all four targets before a tag exists.
`workflow_dispatch` builds and uploads artifacts but skips the publish job.

```bash
cd "$PETAL"
git push origin main
gh workflow run release-petal.yml --ref main
sleep 10 && gh run watch "$(gh run list --workflow release-petal.yml --limit 1 --json databaseId --jq '.[0].databaseId')"
```

Expect four green `Build <target>` jobs and a skipped `Publish GitHub Release`.
The `aarch64-apple-darwin` and `x86_64-unknown-linux-musl` jobs also run the
binary they built (`--version`, and a one-line program) before packaging it.
Fix any build failure on `main` and repeat this step. Do not tag until it is
green.

### 5. Tag and publish

The tag must equal the Cargo version with a `v` prefix. The workflow fails the
build if they disagree.

```bash
cd "$PETAL"
git tag vX.Y.Z
git push origin vX.Y.Z
gh run watch "$(gh run list --workflow release-petal.yml --limit 1 --json databaseId --jq '.[0].databaseId')"
```

Then confirm the release is the repo's "latest" and holds eight assets (a
tarball and a `.sha256` for each of the four targets):

```bash
gh release list --json tagName,isLatest,isPrerelease   # expect: vX.Y.Z has isLatest true
gh release view vX.Y.Z --json assets --jq '.assets[].name'
for t in aarch64-apple-darwin x86_64-apple-darwin \
         x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
  for ext in tar.gz tar.gz.sha256; do
    printf '%s ' "petal-$t.$ext"
    curl -sL -o /dev/null -w '%{http_code}\n' \
      "https://github.com/andyfischer/petal/releases/latest/download/petal-$t.$ext"
  done
done                          # expect: eight lines ending in 200
```

If `isLatest` is false, run `gh release edit vX.Y.Z --latest`. To replace the
generated notes with the changelog section, save that section to a file and run
`gh release edit vX.Y.Z --notes-file <file>`.

Test the installer against the release by running the repo's copy:

```bash
home=$(mktemp -d)
HOME="$home" PETAL_NO_MODIFY_PATH=1 sh "$PETAL"/dist/install.sh
"$home/.petal/bin/petal" --version    # petal X.Y.Z
```

### 6. Test the one-liner on clean machines

This needs the website to serve the current `install.sh`.

Linux, in throwaway containers (needs Docker on some machine). The first is a
glibc distro with curl, the second is musl with only busybox `wget`, which
takes the installer's other download path:

```bash
docker run --rm ubuntu:24.04 sh -c '
  apt-get update -qq && apt-get install -y -qq curl ca-certificates >/dev/null &&
  curl -fsSL https://petal-lang.org/install.sh | sh &&
  ~/.petal/bin/petal --version &&
  ~/.petal/bin/petal run -e "print(1 + 2)" &&
  sh ~/.petal/uninstall.sh && test ! -e ~/.petal'

docker run --rm alpine:3 sh -c '
  wget -qO- https://petal-lang.org/install.sh | sh &&
  ~/.petal/bin/petal --version &&
  ~/.petal/bin/petal run -e "print(1 + 2)"'
```

Add `--platform linux/arm64` or `--platform linux/amd64` to cover the
architecture the Docker host is not.

macOS, on a machine or user account that has never had Petal or a Rust
toolchain (a new user account in System Settings is enough). Open a new
terminal there and run exactly what the README says:

```bash
curl -fsSL https://petal-lang.org/install.sh | sh
```

Open a second new terminal, so the PATH edit is what finds the binary, and:

```bash
which petal                   # ~/.petal/bin/petal
petal --version               # petal X.Y.Z
printf 'fn sq(x)\n  x * x\nend\nprint([1, 2, 3] |> map(sq))\n' > hello.ptl
petal run hello.ptl           # [1, 4, 9]
curl -fsSL https://petal-lang.org/uninstall.sh | sh
```

Do this on Apple Silicon and, if one is available, on an Intel Mac: the
`x86_64-apple-darwin` binary is cross-compiled and is the one target that
nothing has executed by this point.

Pinning works the same way and is worth one run:

```bash
curl -fsSL https://petal-lang.org/install.sh | PETAL_VERSION=vX.Y.Z sh
```

The next Garden release needs nothing special: it publishes with
`make_latest: false`, so it cannot take the "latest" slot back.

## Known weakness

On macOS, `sha256sum -c` exits 0 when the `.sha256` file has no well-formed
line (it only warns), so the installer reports "checksum verified" for a
malformed checksum file. A checksum file with a wrong hash is rejected
correctly.
