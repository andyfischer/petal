//! `migrate_old_code`: compiled in by the `migrate` feature (on by default).

use wasm_bindgen::prelude::*;

use crate::err_json;

/// `petal migrate` for one source text: rewrite code written in an
/// old syntax into the current one (`petal::migrate`). For a page that keeps
/// source it did not write today (a saved sketch, a shared link): a form the
/// language has removed, such as a `#f80` color, is an error at
/// `load_program`, and this is how the page reads such a sketch.
///
/// `only` is a comma-separated list of migration names (`"colour-literals,
/// else-if-nesting,at-rebind"` is the forms that no longer load); empty runs
/// every text migration, `end-lines` included, which also formats the text.
/// A text that lexes but does not parse still gets the migrations that read
/// tokens alone. Import lines are not touched (`old-imports` needs files).
///
/// Returns JSON: `{ok: true, source, changed, sites: [{rule, line, column,
/// message, fixed}]}`, where a site with `fixed: false` was left for a hand
/// edit, or `{ok: false, error}` when the text cannot be read at all or a
/// rewrite failed its check (the text is then to be used as it is).
#[wasm_bindgen]
pub fn migrate_old_code(source: &str, only: &str) -> String {
    let only: Vec<String> = only
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if let Some(unknown) = only.iter().find(|name| !petal::migrate::is_migration(name)) {
        return err_json(&format!("migrate_old_code: no migration is named `{unknown}`"));
    }
    let opts = petal::migrate::MigrateOptions {
        only: (!only.is_empty()).then_some(only),
        fragment: true,
        ..Default::default()
    };
    match petal::migrate::migrate_source(source, &opts) {
        Ok(out) => serde_json::json!({
            "ok": true,
            "changed": out.changed(source),
            "sites": out.findings.iter().map(|f| serde_json::json!({
                "rule": f.rule,
                "line": f.line,
                "column": f.column,
                "message": f.message,
                "fixed": f.fixable,
            })).collect::<Vec<_>>(),
            "source": out.output,
        })
        .to_string(),
        Err(e) => err_json(&e),
    }
}
