# Native packages: `[native]` and one registration call

Status: proposed, agreed in outline on 2026-11-16, not built. The first step, giving
`ui` its place in `core-stdlib/ui` with its crate in `native/`, is done.

A native package is a Petal package whose functions are declared with `native fn` and
implemented in a Rust crate that the host links.

## The problem

- **Every host repeats the same steps by hand**: register the natives, register the
  package's files, then declare its interface version. The order matters, and a
  forgotten `provides_package` goes unnoticed.
- **Only `ui` gets a useful error.** When a program uses `ui` on a host without it, the
  message names the runner to use, because the text is hard-coded
  (`UI_RUNNER_HINT` in `core/src/native_decl.rs`). Another package, such as `sdl`, has
  nowhere to put such a hint.
- **Nothing says where a package's natives come from.**

## `[native]` in `petal.toml`

```toml
[package]
name = "ui"
version = "0.2.0"
modules = "src"

[native]
crate = "petal-ui"              # the Rust crate that registers these natives
register = "petal_ui::register" # what a host calls; quoted in errors and docs
hint = "use a petal-ui runner such as petal-sdl"   # optional
```

- A program whose natives are unbound still fails at load. The error now ends with the
  package's own hint, and `UI_RUNNER_HINT` goes away.
- `petal package list` and `petal package doc` mark the package as native and print its
  crate.
- The section is optional. An interface that a single host defines, or that has two
  implementations, has no canonical crate to name.
- `[requires]` doesn't change: it is still how a dependent states the version it needs.

## `Env::register_native_package`

```rust
pub struct NativePackage {
    pub name: &'static str,
    /// Package-relative paths and sources, `petal.toml` included.
    pub files: &'static [(&'static str, &'static str)],
    pub register_natives: fn(&mut Env),
}

impl Env {
    /// Register the natives, then the package, then provide its interface at the
    /// manifest's version. Debug builds also check that every `native fn` the
    /// package declares is bound.
    pub fn register_native_package(&mut self, pkg: &NativePackage) -> Result<(), RegisterError>;
}
```

A host then writes `petal_ui::register(env)`. Registering twice replaces the first
registration, so hosts that re-register on reload keep working. A host can still
register part of a package, and the current functions stay for one release as
deprecated wrappers.

A crate outside this repo needs its `.ptl` files embedded to fill `files`. That can
be done by hand with `include_str!`, or later by a `petal-build` crate holding the
embedding loop from `core/build.rs`.

## Steps

1. `[native]` in the manifest, and the hint in the unbound-native error.
2. `NativePackage` and `register_native_package`; move the hosts in this repo to them.
3. Optionally, `petal-build`.

## Alternatives considered

- **Requiring `[native]` on every package that has a `native fn`** would break
  interfaces that a host defines for itself, and gain nothing at run time.
- **Loading native packages dynamically** needs a stable Rust ABI, and can't work on
  the web.
- **`Env::install` as the name** would clash with `petal package install`, which means
  fetching dependencies.
