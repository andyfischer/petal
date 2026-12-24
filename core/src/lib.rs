// Petal language runtime - Rust implementation
//
// See docs/internals/Architecture.md for the module layout and the term-graph IR design.
//
// The `tooling` feature (on by default) adds what the `petal` binary (`cli/`)
// needs beyond the runtime: `cli` and `lsp`. Embedders that
// only run Petal (the C bridge, the wasm runtimes, petal-ui, Garden) build
// with `default-features = false` and skip them. The formatter, linter and
// `suggest` stay in the library: `apply_change` and the compiler use them
// (and the linter uses `fix_imports`).

pub mod api_doc;
pub mod apply_change;
pub mod ast;
pub mod ast_display;
pub mod backend;
pub mod builtins;
pub mod bundled;
pub mod classes;
#[cfg(feature = "tooling")]
pub mod cli;
pub mod closure_table;
pub mod cold_sort;
pub mod compiler;
pub mod check;
pub mod constant_table;
pub mod cst;
pub mod cst_project;
pub mod desugar;
pub mod diagnostic;
pub mod dict;
pub mod effect_audit;
pub mod enum_table;
pub mod direct_manipulation;
pub mod doc_annotation;
pub mod dm;
pub mod dot_graph;
pub mod drop_edit;
pub mod env;
pub mod error;
pub mod error_json;
pub mod execution_context;
pub mod expect;
pub mod extract;
pub mod fix_imports;
pub mod fn_introspect;
pub mod fxhash;
pub mod goal_based_editing;
pub mod handle;
pub mod heap;
pub mod inspect;
pub mod keys;
pub mod ir_display;
pub mod ir_equiv;
pub mod ir_serialize;
pub mod ir_validate;
pub mod lexer;
pub mod line_index;
pub mod edit_path;
pub mod literal_edit;
pub mod fmt;
pub mod lint;
#[cfg(feature = "tooling")]
pub mod lsp;
pub mod memo;
pub mod migrate;
pub mod output_segments;
pub mod module;
pub mod native_decl;
pub mod native_fn;
pub mod numeric;
pub mod observe;
pub mod package;
pub mod package_manager;
pub mod policy;
pub mod parse;
pub mod profile;
pub mod program;
pub mod program_analysis;
pub mod project_host;
#[cfg(kani)]
mod proofs;
pub mod propose_edit;
pub mod provenance;
pub mod record;
pub mod record_template;
pub mod named_calls;
pub mod suggest;
pub mod rewrite;
pub mod ramp;
pub mod run_deps;
pub mod session_impact;
pub mod source_diff;
pub mod source_fs;
pub mod source_map;
pub mod source_watch;
pub mod stack;
#[cfg(test)]
mod strip_comments_check;
pub mod static_audit;
pub mod static_cache;
pub mod static_survey;
pub mod static_classify;
pub mod static_json;
pub mod static_expr;
pub mod static_value;
pub mod stats;
pub mod symbol;
pub mod test_runner;
#[cfg(test)]
mod test_corpus;
pub mod trace;
pub mod transfer_state;
pub mod trivia;
pub mod typecheck;
pub mod types;
pub mod value;
pub mod version;
pub mod why;

/// A Petal package directory compiled into the binary, as a
/// [`package::EmbeddedPackage`] to hand to
/// [`Env::register_embedded_package`](env::Env::register_embedded_package)
/// (or [`provide_embedded_package`](env::Env::provide_embedded_package) for
/// an interface package whose natives the host registers).
///
/// ```ignore
/// static CANVAS: petal::package::EmbeddedPackage = petal::embed_package!("../packages/canvas");
///
/// let mut env = petal::env::Env::new();
/// env.provide_embedded_package(&CANVAS)?;
/// ```
///
/// The path is a directory holding a `petal.toml`, relative to the file the
/// macro is written in (as `include_str!`'s is). Every file a package is made
/// of is embedded: the manifest and each `*.ptl` under the directory, except
/// in `tests/`, `examples/`, `docs/`, `target/` and `native/`, the same files
/// `core/build.rs` embeds for Petal's bundled packages. Modules come from
/// the manifest's `modules` directory (or `src/`) when it names one.
///
/// Each file is compiled in with `include_str!`, so editing one rebuilds the
/// crate. A file added to the directory is picked up when the crate next
/// compiles, which an edit to the module that imports it causes.
pub use petal_macros::embed_package;

pub use handle::{HandleClass, HandleClassId, HandleVal};

