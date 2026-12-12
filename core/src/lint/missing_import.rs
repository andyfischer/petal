//! `missing-import`: a name the file uses with no import, which one available
//! package exports, and the import line that brings it in
//! ([`crate::fix_imports::ImportFixer::missing_imports`]).

use crate::ast::{Expr, ExprKind, ExprVisitor, Stmt, walk_expr, walk_stmt};
use crate::fix_imports::{ImportFixer, import_insertion, some_names};
use crate::module::canonical_path;

use super::{Fix, LintOptions, Splice};

/// The fixes, and notes on the imports that were not added and why (two
/// packages export the name, or the file is written for a host this run cannot
/// see). One finding per package, at the first use of a name that needs it.
///
/// All the import lines go in at one place, as one insertion per finding;
/// splices at the same offset keep their order.
pub(super) fn plan_missing_import_fixes(source: &str, stmts: &[Stmt], opts: &LintOptions) -> (Vec<Fix>, Vec<String>) {
    let include_dirs: Vec<_> = opts.include_dirs.iter().map(|d| canonical_path(d)).collect();
    // Text with no file is read as a file in the working directory would be,
    // so the project's `[dependencies]` are in reach of it.
    let file = match &opts.origin {
        Some(path) => Some(canonical_path(path)),
        None => std::env::current_dir()
            .ok()
            .map(|dir| canonical_path(&dir).join(crate::module::INLINE_ENTRY_NAME)),
    };
    let missing = ImportFixer::new(&include_dirs).missing_imports(source, file.as_deref());
    if missing.add.is_empty() {
        return (Vec::new(), missing.notes);
    }
    let lines: Vec<String> = missing
        .add
        .keys()
        .map(|path| crate::ast::plain_import_source(path))
        .collect();
    let (at, block) = import_insertion(source, &lines);
    // The block starts with a newline when it follows a last line that has
    // none, and ends with one otherwise. Each finding inserts its own line of
    // it; the first and the last also take the blank lines around it.
    let mut fixes = Vec::new();
    let mut rest = block.as_str();
    for (i, (line, names)) in lines.iter().zip(missing.add.values()).enumerate() {
        let end = if i + 1 == lines.len() {
            rest.len()
        } else {
            rest.find(line.as_str()).map_or(rest.len(), |p| {
                p + line.len() + usize::from(!block.starts_with('\n'))
            })
        };
        let (text, after) = rest.split_at(end);
        rest = after;
        fixes.push(Fix {
            anchor: first_use(stmts, names).unwrap_or(at),
            message: format!("{} needs `{line}`", some_names(names)),
            splices: vec![Splice { start: at, end: at, text: text.to_string() }],
        });
    }
    (fixes, missing.notes)
}

/// Where the first of `names` (`name`, or `.method()`) is used.
fn first_use(stmts: &[Stmt], names: &[String]) -> Option<usize> {
    struct Scan<'a> {
        names: &'a [String],
        first: Option<usize>,
    }
    impl ExprVisitor for Scan<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            let used = match &e.kind {
                ExprKind::Ident(name) => self.names.contains(name),
                ExprKind::FieldAccess { field, .. } => self.names.contains(&format!(".{field}()")),
                _ => false,
            };
            if used {
                let at = e.span.start.offset as usize;
                self.first = Some(self.first.map_or(at, |f| f.min(at)));
            }
            walk_expr(self, e);
        }
        fn visit_stmt(&mut self, s: &Stmt) {
            walk_stmt(self, s);
        }
    }
    let mut scan = Scan { names, first: None };
    for stmt in stmts {
        scan.visit_stmt(stmt);
    }
    scan.first
}

#[cfg(test)]
mod tests {
    use crate::lint::{LintOptions, MISSING_IMPORT, RuleFilter, lint_source};

    fn lint(src: &str) -> crate::lint::LintOutcome {
        let opts = LintOptions {
            rules: RuleFilter { include: Some(vec![MISSING_IMPORT.to_string()]), ..Default::default() },
            ..Default::default()
        };
        lint_source(src, &opts).expect("lints")
    }

    #[test]
    fn a_name_one_package_exports_is_reported_where_it_is_used_and_imported() {
        let out = lint("# header\n\nlet a = 1\nprint(normalize([3, 4]))\n");
        assert_eq!(out.findings.len(), 1);
        let f = &out.findings[0];
        assert_eq!((f.line, f.column, f.fixable), (4, 7, true));
        assert_eq!(f.message, "`normalize` needs `import vec2`");
        assert_eq!(out.output, "# header\n\nimport vec2\n\nlet a = 1\nprint(normalize([3, 4]))\n");
        assert!(lint(&out.output).findings.is_empty());
    }

    #[test]
    fn several_packages_are_imported_in_one_block_after_the_imports_there() {
        let src = "import json\nprint(noise(1, 2))\nprint(normalize([3, 4]))\nprint(json_stringify(1))\n";
        let out = lint(src);
        assert_eq!(out.fixable(), 2);
        assert_eq!(out.output, src.replacen("import json\n", "import json\nimport noise\nimport vec2\n", 1));
    }

    #[test]
    fn imports_sharing_a_line_with_a_statement_get_theirs_above() {
        let out = lint("import json; print(noise(1, 2)); print(normalize([3, 4]))");
        assert!(out.output.starts_with("import noise\nimport vec2\nimport json"), "{}", out.output);
    }

    #[test]
    fn a_silenced_site_gets_no_import() {
        let out = lint("# petal-lint-ignore missing-import\nprint(noise(1, 2))\n");
        assert!(out.findings.is_empty());
        assert_eq!(out.output, "# petal-lint-ignore missing-import\nprint(noise(1, 2))\n");
    }
}
