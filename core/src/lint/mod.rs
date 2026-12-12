//! `petal lint` — rules about *which* code to write, as opposed to how to lay
//! it out (that is `petal fmt`, [`crate::fmt`]; see docs/dev/linter-plan.md).
//!
//! Every rule has a kebab-case name and reports a [`Finding`] per site. Most
//! carry a fix that `--fix` applies; a rule applies it only where it can
//! show the rewrite to be the same program, and reports the site without one
//! otherwise ([`Fixes`], [`Finding::fixable`]). The rules, in the order they
//! run (the list below predates the large-game debrief's rules, which are
//! described where they are written: [`field_set`], [`typed`],
//! [`any_filter`], [`color_arg`], [`dead_alias`], [`builtin_names`], [`import_overload`]):
//!
//! 1. **`prefer-let`** ([`var_to_let`]) — a `var` that no nested function
//!    mentions is a `let` in disguise: `var` → `let`, `set x` → `x`, `get x`
//!    → `x`. Keyword splices only, so the program keeps its shape. This runs
//!    first because it gives the cast rule types to prove.
//! 2. **`no-redundant-cast`** ([`casts`]) — delete `int(n)` where `n` is
//!    already an `int` (likewise `float`/`str`), and `float(n)` on an int
//!    beside a float operand of arithmetic. Candidates come from the type
//!    checker, which is deliberately conservative — anything it cannot prove
//!    infers `any` and is left alone — and are applied as two minimal string
//!    splices per cast, so comments and layout inside the argument survive.
//! 3. **`prefer-match`** ([`to_match`]) — an `if`/`else if` chain that tests one
//!    subject against string/bool/nil literals becomes a `match`. The splices
//!    only ever cover the glue between the arms, so every pattern and body
//!    survives verbatim.
//! 4. **`prefer-repeat`** ([`repeat`]) — a `for` over `range(n)` whose whole
//!    body appends one fixed string to an accumulator becomes
//!    `x ++= repeat(s, n)`: the loop copies the string on every pass. It runs
//!    before the compound rule so that such a loop is reported once.
//! 5. **`prefer-compound-assign`** ([`compound`]) — `x = x + e` → `x += e`.
//!    The parser desugars the compound form back to the long one, so this
//!    rule is IR-invisible.
//! 6. **`state-as-constant`** ([`state_const`]) — a plain top-level `state`
//!    that nothing assigns and whose initializer is static becomes a
//!    `let NAME = const(init)`. The one rule that asks the compiler: it classifies the
//!    program ([`crate::static_classify`]) and compiles its own rewrite. It
//!    is also the one rule whose fix is a judgement call, because a host
//!    can write a `state` by name where no compiler sees it, so it is
//!    **opt-in**: it runs only when `--rules-include` names it.
//! 7. **`const-of-literal`** ([`const_of_literal`]) — a `const` on literal
//!    data. Opt-in and report only.
//!
//! **Old syntax is not lint's.** Rewriting a deprecated or removed form into
//! the current one is `petal migrate` ([`crate::migrate`]); the
//! compiler warns about most of those forms and its warning names that
//! command. For the ones it accepts without a word (the `export` spelling of
//! `pub`, `//` comments, the `elsif` spelling of `else if`), the report-only rule **`old-syntax`** says the same, and `--fix`
//! leaves them alone.
//!
//! Each rule detects over a fresh parse of the previous rule's output, so a
//! later rule sees what an earlier fix enabled and `lint --fix` is a fixed
//! point. Findings are reported at their position in the *original* text:
//! every applied splice is recorded, and a later stage's offsets are mapped
//! back through them ([`map_back`]).
//!
//! **Opting out.** `// petal-lint-ignore <rule> [<rule>…]` on the line before a
//! finding, or trailing on its line, silences those rules there (no names
//! silences every rule); `// petal-lint-ignore-file [<rule>…]` does the same
//! for the whole file. Text after `--` is a reason and is ignored. A
//! suppressed finding's fix is not applied either.
//!
//! **Gates.** The fixes change tokens, so [`lint_source`] gates them: if the
//! original source compiles, the fixed source must compile too, or lint
//! refuses to produce output. That is weaker than full IR equality — removing
//! a call *does* change the IR, which is the point — so the real guarantee
//! comes from each detection rule being an identity (`int()` on an `int` is
//! the identity, `core/src/builtins/math.rs`). [`verify_rewrite`]
//! (`petal lint --fix --verify`) compiles both sides and compares their IR
//! with [`crate::ir_equiv::ir_equivalent`]; see
//! docs/dev/refactor-verification.md §7.
//!
//! A fixed file is run through `petal fmt` before it is written: a rewritten
//! chain has to be re-indented, and fmt is proven IR-invisible.
//!
//! A note on what is *not* here: an earlier slice rewrote `x = f(x)` to the
//! rebind form `f(@x)`. That rule is gone, and so is the operator (removed
//! 2026-11-09; `petal migrate` rewrites it as `at-rebind`).

use std::path::PathBuf;

use crate::line_index::LineIndex;

mod any_filter;
mod builtin_names;
mod casts;
mod color_arg;
mod compound;
mod config_data;
mod dead_alias;
mod vary_sensitivity;
mod const_of_literal;
mod dm_hints;
mod dt_timer;
mod docs;
mod field_set;
mod import_overload;
mod missing_import;
mod never_replays;
mod quantifier_hole;
mod repeat;
mod state_const;
mod to_match;
mod typed;
mod util;
mod var_to_let;

use any_filter::plan_any_fixes;
use builtin_names::{plan_reimplement_reports, plan_shadow_reports};
use casts::plan_cast_fixes;
use color_arg::plan_color_arg_fixes;
pub use color_arg::{COLOR_ARG_CALLS, ColorArgCall};
use compound::plan_compound_fixes;
use config_data::plan_config_data_reports;
use dead_alias::plan_alias_fixes;
use vary_sensitivity::plan_sensitivity_fixes;
use dm_hints::plan_hint_reports;
use dt_timer::plan_dt_timer_reports;
use const_of_literal::plan_const_of_literal_reports;
use field_set::plan_field_set_fixes;
use import_overload::plan_import_overload_reports;
use missing_import::plan_missing_import_fixes;
use never_replays::plan_never_replays_reports;
use quantifier_hole::plan_quantifier_hole_reports;
use typed::{plan_int_division, plan_neg_zero_fixes};
use repeat::plan_repeat_fixes;
use state_const::plan_state_fixes;
use to_match::{Splice, apply_match_edits, plan_match_fixes};
use var_to_let::plan_var_fixes;

pub use crate::fmt::reindent;

/// Directive comments.
pub const IGNORE_NEXT: &str = "petal-lint-ignore";
pub const IGNORE_FILE: &str = "petal-lint-ignore-file";

/// One lint rule, as `petal lint --rules` lists it.
pub struct RuleInfo {
    pub name: &'static str,
    pub summary: &'static str,
    /// The rule runs only when `--rules-include` names it. For a rule whose
    /// fix is a judgement call rather than an equivalent spelling.
    pub opt_in: bool,
    /// Which of the rule's findings `--fix` rewrites.
    pub fixes: Fixes,
}

/// How much of a rule `--fix` applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixes {
    /// Every finding.
    All,
    /// The findings whose rewrite is provably the same program; the rest are
    /// reported for the author to decide.
    Provable,
    /// None: the rule only reports.
    None,
}

pub const MISSING_IMPORT: &str = "missing-import";
pub const PREFER_LET: &str = "prefer-let";
pub const NO_REDUNDANT_CAST: &str = "no-redundant-cast";
pub const PREFER_MATCH: &str = "prefer-match";
pub const PREFER_COMPOUND_ASSIGN: &str = "prefer-compound-assign";
pub const PREFER_REPEAT: &str = "prefer-repeat";
pub const STATE_AS_CONSTANT: &str = "state-as-constant";
pub const OLD_SYNTAX: &str = "old-syntax";
pub const PREFER_FIELD_SET: &str = "prefer-field-set";
pub const NEG_ZERO_SUB: &str = "neg-zero-sub";
pub const PREFER_ANY: &str = "prefer-any";
pub const PREFER_COLOR_ARG: &str = "prefer-color-arg";
pub const DEAD_ALIAS: &str = "dead-alias";
pub const SHADOWS_BUILTIN: &str = "shadows-builtin";
pub const REIMPLEMENTS_BUILTIN: &str = "reimplements-builtin";
pub const IMPORT_OVERLOAD_MERGE: &str = "import-overload-merge";
pub const QUANTIFIER_HOLE: &str = "quantifier-hole";
pub const INT_DIVISION: &str = "int-division";
pub const DM_HINT_NOT_LITERAL: &str = crate::dm::hints::NOT_LITERAL;
pub const DM_HINT_BOUNDS: &str = crate::dm::hints::BOUNDS;
pub const DM_HINT_STATE_INIT: &str = "dm-hint-state-init";
pub const CONFIG_NOT_DATA: &str = "config-not-data";
pub const TUNABLE_NOT_IN_OPTIONS: &str = "tunable-value-not-in-options";
pub const TUNABLE_ON_VAR: &str = "tunable-on-var";
pub const TUNABLE_NOT_WHOLE: &str = "tunable-not-whole-initializer";
pub const NEVER_REPLAYS: &str = "never-replays";
pub const DT_TIMER: &str = "dt-timer";
pub const CONST_OF_LITERAL: &str = "const-of-literal";
pub const VARY_SENSITIVITY: &str = "vary-sensitivity";
pub const DOC_PARAMS: &str = "doc-params";
pub const UNDOCUMENTED_PUB: &str = "undocumented-pub";
pub const DEPRECATED: &str = "deprecated";
pub const PACKAGE_DESCRIPTION: &str = "package-description";


/// Every rule, in the order it runs.
pub const RULES: &[RuleInfo] = &[
    RuleInfo {
        name: OLD_SYNTAX,
        summary: "a deprecated form the compiler accepts without a warning (the `export` \
                  spelling of `pub`, `//` comments, the `elsif` spelling of `else if`): \
                  `petal migrate` rewrites it",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: MISSING_IMPORT,
        summary: "a name nothing in the file provides, which exactly one available package \
                  exports, needs its `import`",
        opt_in: false,
        fixes: Fixes::All,
    },
    RuleInfo {
        name: PREFER_LET,
        summary: "a `var` no nested function shares should be a `let`",
        opt_in: false,
        fixes: Fixes::All,
    },
    RuleInfo {
        name: NO_REDUNDANT_CAST,
        summary: "`int(n)` / `float(x)` / `str(s)` on a value already of that type, or \
                  `float(n)` beside a float operand that converts `n` anyway",
        opt_in: false,
        fixes: Fixes::All,
    },
    RuleInfo {
        name: PREFER_MATCH,
        summary: "an if/else if chain testing one value against literals should be a `match`",
        opt_in: false,
        fixes: Fixes::All,
    },
    RuleInfo {
        name: PREFER_REPEAT,
        summary: "a loop appending one string `n` times should be `repeat(s, n)`",
        opt_in: false,
        fixes: Fixes::All,
    },
    RuleInfo {
        name: PREFER_FIELD_SET,
        summary: "`set X = {...get X, f: v}` should be `set X.f = v`",
        opt_in: false,
        fixes: Fixes::Provable,
    },
    RuleInfo {
        name: PREFER_COMPOUND_ASSIGN,
        summary: "`x = x + e` should be `x += e` (also `xs[i]` and `r.f`)",
        opt_in: false,
        fixes: Fixes::All,
    },
    RuleInfo {
        name: NEG_ZERO_SUB,
        summary: "`0 - x` should be `-x`",
        opt_in: false,
        fixes: Fixes::Provable,
    },
    RuleInfo {
        name: PREFER_ANY,
        summary: "`len(filter(xs, p)) > 0` should be `any(xs, p)`",
        opt_in: false,
        fixes: Fixes::Provable,
    },
    RuleInfo {
        name: PREFER_COLOR_ARG,
        summary: "`clear(c.r, c.g, c.b)` should be `clear(c)`: a `ui` draw call takes the \
                  colour whole",
        opt_in: false,
        fixes: Fixes::All,
    },
    RuleInfo {
        name: VARY_SENSITIVITY,
        summary: "`vary(…, {sensitivity: …})`: `ui/drag` removed the option and ignores the key",
        opt_in: false,
        fixes: Fixes::All,
    },
    RuleInfo {
        name: DEAD_ALIAS,
        summary: "`let a = v` where `a` is only read and `v` does not change",
        opt_in: false,
        fixes: Fixes::Provable,
    },
    RuleInfo {
        name: SHADOWS_BUILTIN,
        summary: "a `fn` that takes the place of a builtin of the same name",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: REIMPLEMENTS_BUILTIN,
        summary: "a `fn` that only forwards its arguments to a builtin",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: IMPORT_OVERLOAD_MERGE,
        summary: "a top-level `fn` merged by argument count with an imported module's \
                  function of the same name, so which one a call runs depends on its \
                  argument count",
        opt_in: true,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: QUANTIFIER_HOLE,
        summary: "`\"\\\\d{4}\"`: a hole holding only a number is a regex quantifier that lost its \
                  braces; write the pattern as a raw string, `\"\"\"\\d{4}\"\"\"`",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: DM_HINT_NOT_LITERAL,
        summary: "`tunable(e)` on a computed `e` marks nothing for direct manipulation",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: DM_HINT_BOUNDS,
        summary: "a `tunable` bound that is not a literal, a `min` above the `max`, or bounds \
                  on a value that is not a number",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: DM_HINT_STATE_INIT,
        summary: "`state x = tunable(…)`: a drag cannot move a running state's initial value",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: TUNABLE_NOT_IN_OPTIONS,
        summary: "a `tunable` whose value is not one of its own `options:`",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: TUNABLE_ON_VAR,
        summary: "a top-level `var X = tunable(…)`: a `var` is not a setting, so hosts do not \
                  list it",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: TUNABLE_NOT_WHOLE,
        summary: "a top-level `let` with a `tunable` inside an operator: only a whole \
                  `let X = tunable(…)` is a setting",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: CONFIG_NOT_DATA,
        summary: "a setting (`let X = tunable(…)`) whose value needs evaluating, so hosts see no value",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: DOC_PARAMS,
        summary: "a `@doc` `params:` key no form of the function takes, or a `see:` entry \
                  that names nothing reachable from the file",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: DEPRECATED,
        summary: "a use of an item whose `@doc` says `deprecated:`, with what to use instead",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: PACKAGE_DESCRIPTION,
        summary: "a package's petal.toml `description` that disagrees with the first sentence \
                  of its root module's `@module_doc`",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: UNDOCUMENTED_PUB,
        summary: "a `pub` item with no `@doc` on any of its forms, or a package's root module \
                  with no `@module_doc`",
        opt_in: true,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: DT_TIMER,
        summary: "a `state` that measures time by summing `dt()` (`age += dt()`): it changes \
                  on every run, so the script never settles; store a `time()` and subtract",
        opt_in: false,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: NEVER_REPLAYS,
        summary: "a function whose calls are never replayed from the memo table, and why \
                  (an effect, a ticking input or a top-level `var` on every call)",
        opt_in: true,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: INT_DIVISION,
        summary: "`a / b` on two ints, truncated, then used as a float",
        opt_in: true,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: CONST_OF_LITERAL,
        summary: "`const` on literal data checks nothing a reader cannot see",
        opt_in: true,
        fixes: Fixes::None,
    },
    RuleInfo {
        name: STATE_AS_CONSTANT,
        summary: "a never-assigned `state` with a constant initializer should be a `let … = const(…)`",
        opt_in: true,
        fixes: Fixes::All,
    },
];

pub fn is_rule(name: &str) -> bool {
    RULES.iter().any(|r| r.name == name)
}

/// Which rules run (`--rules-include` / `--rules-exclude`).
#[derive(Default, Clone)]
pub struct RuleFilter {
    /// When set, only these rules run.
    pub include: Option<Vec<String>>,
    pub exclude: Vec<String>,
}

impl RuleFilter {
    /// Does `rule` run? With no include list, every rule that is not opt-in;
    /// with one, exactly the rules it names. An excluded rule never runs.
    pub fn enabled(&self, rule: &str) -> bool {
        let included = match &self.include {
            Some(inc) => inc.iter().any(|r| r == rule),
            None => !RULES.iter().any(|r| r.name == rule && r.opt_in),
        };
        included && !self.exclude.iter().any(|r| r == rule)
    }

    /// This filter with `rules` turned on as well (`--rules-enable`, a
    /// project's `[lint] enable`): with no include list, the default rules
    /// plus these; with one, that list plus these. Names that are not rules
    /// are dropped.
    pub fn with_enabled(&self, rules: &[String]) -> RuleFilter {
        let rules: Vec<&String> = rules.iter().filter(|r| is_rule(r)).collect();
        if rules.is_empty() {
            return self.clone();
        }
        let mut include: Vec<String> = match &self.include {
            Some(inc) => inc.clone(),
            None => RULES.iter().filter(|r| !r.opt_in).map(|r| r.name.to_string()).collect(),
        };
        for r in rules {
            if !include.contains(r) {
                include.push(r.clone());
            }
        }
        RuleFilter {
            include: Some(include),
            exclude: self.exclude.clone(),
        }
    }

    /// Does any rule run? `--rules-include=` with an empty list runs none,
    /// which leaves `petal lint` with its compile check alone.
    pub fn any_enabled(&self) -> bool {
        RULES.iter().any(|r| self.enabled(r.name))
    }
}

/// Context the compile gate needs to compile the source the same way
/// `petal run` would: module search dirs and the file's own path (imports
/// resolve relative to it).
#[derive(Default)]
pub struct LintOptions {
    pub include_dirs: Vec<PathBuf>,
    pub origin: Option<PathBuf>,
    pub rules: RuleFilter,
}

/// One rule firing at one place.
#[derive(Debug, Clone)]
pub struct Finding {
    pub rule: &'static str,
    /// 1-based position in the original source.
    pub line: usize,
    pub column: usize,
    pub message: String,
    /// `--fix` rewrites this one. False for a finding the rule reports and
    /// leaves to the author (see [`Fixes`]).
    pub fixable: bool,
}

/// A rule's planned fix for one site, in the coordinates of the text the rule
/// ran on: where to report it, and the splices that fix it. No splices means
/// the site is reported only.
pub(crate) struct Fix {
    pub(crate) anchor: usize,
    pub(crate) message: String,
    pub(crate) splices: Vec<Splice>,
}

#[cfg(test)]
fn flatten(fixes: Vec<Fix>) -> Vec<Splice> {
    let mut all: Vec<Splice> = fixes.into_iter().flat_map(|f| f.splices).collect();
    all.sort_by_key(|s| s.start);
    all
}

/// The result of linting one source text.
pub struct LintOutcome {
    /// Every finding, in source order.
    pub findings: Vec<Finding>,
    /// The source with every finding fixed, then formatted. Equal to the input
    /// when there are no findings.
    pub output: String,
    /// The fixed text *before* formatting. `--verify` compares this against
    /// [`LintOutcome::output`] to prove the formatting on its own, which is
    /// the only part of the rewrite that is supposed to leave the IR alone.
    pub pre_format: String,
    /// Why an import a name might need was not added (`missing-import`).
    pub import_notes: Vec<String>,
}

impl LintOutcome {
    pub fn changed(&self, original: &str) -> bool {
        self.output != original
    }

    pub fn count(&self, rule: &str) -> usize {
        self.findings.iter().filter(|f| f.rule == rule).count()
    }

    /// Did a rule that is *expected* to change the IR rewrite this file?
    pub fn has_semantic_rewrite(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.fixable && f.rule != PREFER_COMPOUND_ASSIGN)
    }

    /// How many findings `--fix` rewrites.
    pub fn fixable(&self) -> usize {
        self.findings.iter().filter(|f| f.fixable).count()
    }
}

/// The source as it moves through the rules: the current text, and the
/// splices each earlier stage applied (to map a position back to the
/// original). `petal migrate` runs its migrations through it too.
pub(crate) struct Pipeline<'a> {
    lines: LineIndex,
    ignores: Ignores,
    rules: &'a RuleFilter,
    pub(crate) text: String,
    stages: Vec<Vec<Splice>>,
    findings: Vec<Finding>,
}

impl<'a> Pipeline<'a> {
    /// The text after every stage, and the findings.
    pub(crate) fn finish(self) -> (String, Vec<Finding>) {
        (self.text, self.findings)
    }

    /// How many of `rule`'s sites were recorded with no fix (left for a
    /// hand edit).
    pub(crate) fn unfixed(&self, rule: &str) -> usize {
        self.findings.iter().filter(|f| f.rule == rule && !f.fixable).count()
    }

    /// Whether a `petal-lint-ignore-file` comment silences `rule` for the
    /// whole file.
    pub(crate) fn ignores_file(&self, rule: &str) -> bool {
        self.ignores.ignores_file(rule)
    }

    pub(crate) fn new(source: &'a str, rules: &'a RuleFilter) -> Result<Self, String> {
        Self::with_ignores(source, rules, Ignores::scan(source)?)
    }

    /// For `petal migrate`: the source may still hold `#f80` colors,
    /// which only the lexer's legacy mode reads.
    pub(crate) fn new_legacy(source: &'a str, rules: &'a RuleFilter) -> Result<Self, String> {
        Self::with_ignores(source, rules, Ignores::scan_legacy(source)?)
    }

    fn with_ignores(source: &'a str, rules: &'a RuleFilter, ignores: Ignores) -> Result<Self, String> {
        Ok(Pipeline {
            lines: LineIndex::new(source),
            ignores,
            rules,
            text: source.to_string(),
            stages: Vec::new(),
            findings: Vec::new(),
        })
    }

    /// Keep the fixes `rule` is allowed to make, record their findings, and
    /// apply them. Returns how many were applied (a finding with no splices
    /// is recorded and not counted).
    pub(crate) fn apply(&mut self, rule: &'static str, fixes: Vec<Fix>) -> usize {
        let mut kept: Vec<Splice> = Vec::new();
        let mut count = 0;
        if self.rules.enabled(rule) {
            for fix in fixes {
                let mut at = fix.anchor;
                for stage in self.stages.iter().rev() {
                    at = map_back(at, stage);
                }
                let line = self.lines.line_of(at);
                if self.ignores.suppresses(rule, line) {
                    continue;
                }
                let finding = Finding {
                    rule,
                    line: line + 1,
                    column: at - self.lines.line_start(line) + 1,
                    message: fix.message,
                    fixable: !fix.splices.is_empty(),
                };
                // A rule that runs in rounds meets its unfixed sites again.
                if self
                    .findings
                    .iter()
                    .any(|f| f.rule == rule && f.line == finding.line && f.column == finding.column)
                {
                    continue;
                }
                if finding.fixable {
                    count += 1;
                }
                self.findings.push(finding);
                kept.extend(fix.splices);
            }
        }
        kept.sort_by_key(|s| s.start);
        if !kept.is_empty() {
            let chars: Vec<char> = self.text.chars().collect();
            self.text = apply_match_edits(&chars, &kept);
        }
        self.stages.push(kept);
        count
    }
}

/// Map char offset `pos` in the text *after* `splices` were applied back to
/// the text before. A position inside inserted text, or at a deletion, maps to
/// the splice start.
fn map_back(pos: usize, splices: &[Splice]) -> usize {
    let mut delta: isize = 0;
    for s in splices {
        let new_start = (s.start as isize + delta) as usize;
        if pos < new_start {
            break;
        }
        let inserted = s.text.chars().count();
        // Inside the replacement — or exactly at a deletion, where the text
        // that follows used to start after the deleted run: either way the
        // position belongs to where the splice began.
        if pos < new_start + inserted.max(1) {
            return s.start;
        }
        delta += inserted as isize - (s.end - s.start) as isize;
    }
    (pos as isize - delta) as usize
}

/// `# petal-lint-ignore` comments (`//` works too): per 0-based line, the rules silenced there
/// (an empty list silences every rule). The compiler reads them too, for the
/// compile warnings that carry a rule id ([`crate::compiler::moved_widgets`],
/// and `crate::migrate::deprecated_lifecycle_decls`), and so does
/// `petal migrate`, under each migration's name.
#[derive(Default)]
pub(crate) struct Ignores {
    file: Option<Vec<String>>,
    lines: std::collections::HashMap<usize, Vec<String>>,
}

impl Ignores {
    /// Whether a `petal-lint-ignore-file` comment silences `rule` for the
    /// whole file.
    pub(crate) fn ignores_file(&self, rule: &str) -> bool {
        self.file
            .as_ref()
            .is_some_and(|rules| rules.is_empty() || rules.iter().any(|r| r == rule))
    }

    pub(crate) fn scan(source: &str) -> Result<Self, String> {
        Self::scan_with(source, false)
    }

    /// [`Ignores::scan`] over source that may still hold `#f80` colors
    /// (`crate::lexer::Lexer::legacy`), for `petal migrate`.
    pub(crate) fn scan_legacy(source: &str) -> Result<Self, String> {
        Self::scan_with(source, true)
    }

    fn scan_with(source: &str, legacy: bool) -> Result<Self, String> {
        let mut file = None;
        let mut lines = std::collections::HashMap::new();
        for (line, text, whole_line) in crate::fmt::line_comments_with(source, legacy)? {
            let Some(word) = crate::fmt::directive_word(&text) else {
                continue;
            };
            let rest = crate::trivia::comment_body(&text).unwrap_or(&text).trim_start()[word.len()..]
                .split("--")
                .next()
                .unwrap_or("");
            let rules: Vec<String> = rest
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect();
            if word == IGNORE_FILE {
                file = Some(rules);
            } else if word == IGNORE_NEXT {
                // Alone on a line it covers the next line; trailing, its own.
                let target = if whole_line { line + 1 } else { line };
                lines.insert(target, rules);
            }
        }
        Ok(Ignores { file, lines })
    }

    /// Is `rule` silenced on 0-based `line`?
    pub(crate) fn suppresses(&self, rule: &str, line: usize) -> bool {
        let hit = |rules: &Vec<String>| rules.is_empty() || rules.iter().any(|r| r == rule);
        self.file.as_ref().is_some_and(hit) || self.lines.get(&line).is_some_and(hit)
    }
}

/// Run every enabled rule over `source`, collecting findings and building the
/// fixed text. Errors if the source doesn't parse, or if a fix fails a gate
/// (which indicates a lint bug and refuses all output).
pub fn lint_source(source: &str, opts: &LintOptions) -> Result<LintOutcome, String> {
    // Lint operates on valid programs only.
    let (chars, stmts) = reparse(source)?;
    let mut p = Pipeline::new(source, &opts.rules)?;

    // First, while offsets are the original's: old forms the compiler says
    // nothing about. Reported here, rewritten only by `petal migrate`.
    if opts.rules.enabled(OLD_SYNTAX) {
        let fixes = crate::migrate::silent_old_forms(source)?
            .into_iter()
            .map(|(anchor, f)| Fix {
                anchor,
                message: format!("{}; {} [{}]", f.message, crate::migrate::RUN_HINT, f.rule),
                splices: Vec::new(),
            })
            .collect();
        p.apply(OLD_SYNTAX, fixes);
    }

    // Before the rules that rewrite code, so they see the file with its names
    // in place. Compiles the file, so it is skipped outright when filtered out.
    let mut imports_added = 0;
    let mut import_notes = Vec::new();
    if opts.rules.enabled(MISSING_IMPORT) {
        let (fixes, notes) = plan_missing_import_fixes(source, &stmts, opts);
        imports_added = p.apply(MISSING_IMPORT, fixes);
        import_notes = notes;
    }
    let (chars, stmts) = if imports_added > 0 { reparse(&p.text)? } else { (chars, stmts) };

    // `prefer-let` runs before the rest: a `var` reads as `any` to the type checker,
    // so a cast on one only becomes provably redundant once it is a `let`.
    // Running it after the cast rule would leave those casts for a second
    // `lint` to find, and lint has to be a fixed point.
    let vars_to_let = p.apply(PREFER_LET, plan_var_fixes(&stmts, &chars));

    // Lint sees no `class` declarations of its own: identity-cast detection
    // never consults one, and the built-in table is what resolves `Rect`.
    // The file's enums it does see, so a read off a variant is typed.
    let (chars, stmts) = reparse(&p.text)?;
    let mut classes = crate::classes::ClassTable::new();
    crate::compiler::collect_enums(&mut classes, &stmts, None);
    let signatures = crate::compiler::collect_fn_signatures(&stmts, &classes);
    let (found, _) = crate::typecheck::find_typed_sites(&stmts, &signatures, &classes);
    let casts_removed = p.apply(NO_REDUNDANT_CAST, plan_cast_fixes(&found, &chars));

    // The cast splices moved every offset, so each later rule re-parses.
    let (chars, match_stmts) = reparse(&p.text)?;
    let chains_to_match = p.apply(PREFER_MATCH, plan_match_fixes(&match_stmts, &chars));

    let (chars, stmts) = reparse(&p.text)?;
    let loops_to_repeat = p.apply(PREFER_REPEAT, plan_repeat_fixes(&stmts, &chars));

    // Before the compound rule: `set T = {...get T, n: get T.n + 1}` becomes
    // `set T.n = get T.n + 1`, which that rule then folds.
    let (chars, stmts) = reparse(&p.text)?;
    let mut rewrites = p.apply(PREFER_FIELD_SET, plan_field_set_fixes(&stmts, &chars));

    let (chars, stmts) = reparse(&p.text)?;
    let mut classes = crate::classes::ClassTable::new();
    crate::compiler::collect_enums(&mut classes, &stmts, None);
    let signatures = crate::compiler::collect_fn_signatures(&stmts, &classes);
    let (_, notes) = crate::typecheck::find_typed_sites(&stmts, &signatures, &classes);
    let compound_assigns =
        p.apply(PREFER_COMPOUND_ASSIGN, plan_compound_fixes(&stmts, &chars, &notes));

    // The rules that read the type pass again, over the text as it now is.
    if opts.rules.enabled(NEG_ZERO_SUB) || opts.rules.enabled(INT_DIVISION) {
        let (chars, stmts) = reparse(&p.text)?;
        let mut classes = crate::classes::ClassTable::new();
        crate::compiler::collect_enums(&mut classes, &stmts, None);
        let signatures = crate::compiler::collect_fn_signatures(&stmts, &classes);
        let (_, notes) = crate::typecheck::find_typed_sites(&stmts, &signatures, &classes);
        p.apply(INT_DIVISION, plan_int_division(&notes, &stmts));
        rewrites += p.apply(NEG_ZERO_SUB, plan_neg_zero_fixes(&notes, &chars));
    }

    let (chars, stmts) = reparse(&p.text)?;
    rewrites += p.apply(PREFER_ANY, plan_any_fixes(&stmts, &chars));

    let (chars, stmts) = reparse(&p.text)?;
    rewrites += p.apply(PREFER_COLOR_ARG, plan_color_arg_fixes(&stmts, &chars));

    // `vary` lost its `sensitivity` option (docs/proposals/differentiation-rewrite.md).
    let (chars, stmts) = reparse(&p.text)?;
    rewrites += p.apply(VARY_SENSITIVITY, plan_sensitivity_fixes(&stmts, &chars));

    // In rounds: removing one alias can be what makes the next one removable
    // (`let a = v` then `let b = a`), and lint has to be a fixed point.
    for _ in 0..MAX_ALIAS_ROUNDS {
        if !opts.rules.enabled(DEAD_ALIAS) {
            break;
        }
        let (chars, stmts) = reparse(&p.text)?;
        let applied = p.apply(DEAD_ALIAS, plan_alias_fixes(&stmts, &chars));
        if applied == 0 {
            break;
        }
        rewrites += applied;
    }

    let (chars, stmts) = reparse(&p.text)?;
    // Skipped outright when filtered out: telling a bundled package's own
    // file from a user's parses every bundled source once per process.
    if opts.rules.enabled(SHADOWS_BUILTIN) {
        p.apply(SHADOWS_BUILTIN, plan_shadow_reports(&stmts));
    }
    p.apply(REIMPLEMENTS_BUILTIN, plan_reimplement_reports(&stmts));
    // Compiles the file, so it is skipped outright when filtered out, and
    // when the file imports nothing for a declaration to merge with.
    if opts.rules.enabled(IMPORT_OVERLOAD_MERGE) && has_plain_import(&stmts) {
        p.apply(IMPORT_OVERLOAD_MERGE, plan_import_overload_reports(&p.text, opts));
    }
    p.apply(QUANTIFIER_HOLE, plan_quantifier_hole_reports(&stmts, &chars));
    let hints = plan_hint_reports(&stmts, &chars);
    p.apply(DM_HINT_NOT_LITERAL, hints.not_literal);
    p.apply(DM_HINT_BOUNDS, hints.bounds);
    p.apply(DM_HINT_STATE_INIT, hints.state_init);
    p.apply(TUNABLE_NOT_IN_OPTIONS, hints.not_in_options);
    p.apply(TUNABLE_ON_VAR, hints.on_var);
    p.apply(TUNABLE_NOT_WHOLE, hints.not_whole);
    p.apply(CONFIG_NOT_DATA, plan_config_data_reports(&stmts, &chars));
    p.apply(DT_TIMER, plan_dt_timer_reports(&stmts));
    // Compiles the file, so it is skipped outright when filtered out.
    if opts.rules.enabled(NEVER_REPLAYS) {
        p.apply(NEVER_REPLAYS, plan_never_replays_reports(&p.text, &chars, opts));
    }

    // The documentation rules read `@doc`/`@module_doc`
    // (docs/proposals/doc-annotation.md); they report only.
    if [DOC_PARAMS, UNDOCUMENTED_PUB, DEPRECATED, PACKAGE_DESCRIPTION]
        .iter()
        .any(|r| opts.rules.enabled(r))
    {
        let parsed =
            crate::cst::parse_source_with_module_doc(&p.text, crate::source_map::ENTRY_FILE);
        let (stmts, module_doc) = match parsed {
            Ok((_, stmts, doc)) => (stmts, doc),
            Err(_) => (reparse(&p.text)?.1, None),
        };
        let reports =
docs::plan_doc_reports(
            &p.text.chars().collect::<Vec<_>>(),
            &stmts,
            module_doc.as_ref(),
            opts,
            |r| opts.rules.enabled(r),
        );
        p.apply(UNDOCUMENTED_PUB, reports.undocumented);
        p.apply(PACKAGE_DESCRIPTION, reports.description);
        p.apply(DOC_PARAMS, reports.params);
        p.apply(DEPRECATED, reports.deprecated);
    }

    if opts.rules.enabled(CONST_OF_LITERAL) {
        let (_, stmts) = reparse(&p.text)?;
        p.apply(CONST_OF_LITERAL, plan_const_of_literal_reports(&stmts));
    }

    // Last, and repeated: making one `state` a `const` can make the next
    // one's initializer static (`state B = sort(A)`), and lint has to be a
    // fixed point. Each round compiles the program, so the rule is skipped
    // outright when it is filtered out.
    let mut states_to_const = 0;
    for _ in 0..MAX_STATE_ROUNDS {
        if !opts.rules.enabled(STATE_AS_CONSTANT) {
            break;
        }
        let (chars, stmts) = reparse(&p.text)?;
        let fixes = plan_state_fixes(&p.text, &stmts, &chars, opts);
        let applied = p.apply(STATE_AS_CONSTANT, fixes);
        if applied == 0 {
            break;
        }
        states_to_const += applied;
    }

    let Pipeline {
        text: rewritten,
        mut findings,
        ..
    } = p;
    findings.sort_by_key(|f| (f.line, f.column));
    if findings.is_empty() {
        return Ok(LintOutcome {
            findings,
            output: source.to_string(),
            pre_format: source.to_string(),
            import_notes,
        });
    }

    if casts_removed > 0
        || chains_to_match > 0
        || vars_to_let > 0
        || compound_assigns > 0
        || loops_to_repeat > 0
        || states_to_const > 0
        || rewrites > 0
        || imports_added > 0
    {
        // Only meaningful when the original compiles here at all; a file whose
        // imports don't resolve outside its app gets the detection rules alone.
        // A rewrite is laid out by the formatter afterwards (a chain turned
        // into a `match` keeps its branches at the chain's columns until
        // then), and indentation delimits blocks: the gate compiles the
        // rewritten text indented by its `end`s, as the formatter will.
        if compiles(source, opts).is_ok()
            && let Err(e) = compiles(&crate::migrate::indented_by_end(&rewritten), opts)
        {
            return Err(format!(
                "lint bug: a rewrite broke compilation — refusing to produce output ({e})"
            ));
        }
    }
    if chains_to_match > 0 {
        // A structural check the compile gate can't make: the rewrite must
        // have turned exactly the chains we counted into matches, and left
        // every other `if` alone.
        verify_chain_counts(&match_stmts, &rewritten, chains_to_match)?;
    }
    if vars_to_let > 0 {
        // Same idea for the `var` rule: exactly the counted `var`s are gone.
        let before = count_vars(&crate::rewrite::parse_ast(source)?.1);
        let after = count_vars(&reparse(&rewritten)?.1);
        if before != after + vars_to_let {
            return Err(format!(
                "lint bug: converting {vars_to_let} var(s) to let left {after} of {before} — \
                 refusing to produce output"
            ));
        }
    }

    let output = crate::fmt::format_source(&rewritten)?;
    Ok(LintOutcome {
        findings,
        output,
        pre_format: rewritten,
        import_notes,
    })
}

/// Count `if` and `match` nodes before and after. Converting `n` chains must
/// remove exactly `n` `if` nodes (a chain's `else if`s are `If` nodes too, so
/// the arms beyond the first come off as well) and add exactly `n` `match`
/// nodes. Anything else means a splice landed somewhere unintended, and the
/// linter refuses the file rather than writing it.
fn verify_chain_counts(
    before: &[crate::ast::Stmt],
    after: &str,
    chains: usize,
) -> Result<(), String> {
    // Not yet laid out by the formatter: read by its `end`s (see the
    // compile gate in `lint_source`).
    let (_tree, after_stmts, _by_end) = crate::rewrite::parse_ast_or_by_end(after)
        .map_err(|e| format!("lint bug: match rewrite no longer parses ({e})"))?;
    let (if_before, match_before) = count_nodes(before);
    let (if_after, match_after) = count_nodes(&after_stmts);
    if match_after != match_before + chains {
        return Err(format!(
            "lint bug: rewriting {chains} if-chain(s) produced {} new match(es) — \
             refusing to produce output",
            match_after.saturating_sub(match_before)
        ));
    }
    // Each converted chain contributes one `If` node per arm.
    if if_after >= if_before || if_before - if_after < chains {
        return Err(format!(
            "lint bug: rewriting {chains} if-chain(s) removed only {} if node(s) — \
             refusing to produce output",
            if_before.saturating_sub(if_after)
        ));
    }
    Ok(())
}

/// A bound on the `state-as-constant` rounds. A round converts every `state`
/// that is a constant given the ones before it, so the count is the longest
/// chain of constants built from one another, not the number of them.
const MAX_STATE_ROUNDS: usize = 64;

/// A bound on the `dead-alias` rounds: the longest chain of aliases of
/// aliases a file is expected to hold.
const MAX_ALIAS_ROUNDS: usize = 16;

/// Parse the text a rule plans against. Source from before indentation
/// delimited blocks may be indented against its `end`s; lint still reads it,
/// by its `end`s ([`crate::rewrite::parse_ast_or_by_end`]), since its last
/// stage is the formatter, which indents the file by them.
pub(crate) fn reparse(source: &str) -> Result<(Vec<char>, Vec<crate::ast::Stmt>), String> {
    let (_tree, stmts, _by_end) = crate::rewrite::parse_ast_or_by_end(source)?;
    Ok((source.chars().collect(), stmts))
}

/// Whether the file has a top-level `import m` / `import m as q` (the only
/// imports a declaration can merge with).
fn has_plain_import(stmts: &[crate::ast::Stmt]) -> bool {
    stmts
        .iter()
        .any(|s| matches!(&s.kind, crate::ast::StmtKind::Import(decl) if decl.names.is_none()))
}

/// The number of `var` declarations (not `state var`) anywhere in `stmts`.
fn count_vars(stmts: &[crate::ast::Stmt]) -> usize {
    use crate::ast::{ExprVisitor, Stmt, StmtKind, walk_stmt};
    struct Counter(usize);
    impl ExprVisitor for Counter {
        fn visit_stmt(&mut self, s: &Stmt) {
            if let StmtKind::Let { is_var: true, .. } = s.kind {
                self.0 += 1;
            }
            walk_stmt(self, s);
        }
    }
    let mut c = Counter(0);
    for s in stmts {
        c.visit_stmt(s);
    }
    c.0
}

fn count_nodes(stmts: &[crate::ast::Stmt]) -> (usize, usize) {
    use crate::ast::{Expr, ExprKind, ExprVisitor, walk_expr};
    #[derive(Default)]
    struct Counter {
        ifs: usize,
        matches: usize,
    }
    impl ExprVisitor for Counter {
        fn visit_expr(&mut self, e: &Expr) {
            match &e.kind {
                ExprKind::If { .. } => self.ifs += 1,
                ExprKind::Match { .. } => self.matches += 1,
                _ => {}
            }
            walk_expr(self, e);
        }
    }
    let mut c = Counter::default();
    for s in stmts {
        c.visit_stmt(s);
    }
    (c.ifs, c.matches)
}

// ---------------------------------------------------------------------------
// `--verify`
// ---------------------------------------------------------------------------

/// How hard `--verify` insists on IR equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMode {
    /// The default. The formatting pass must leave the IR untouched; the
    /// semantic passes (identity casts, `if`-chain to `match`, `var` to
    /// `let`) are *allowed*
    /// to change it, and the report says so, because "the IR differs" is the
    /// intended outcome of deleting a call or replacing a branch chain.
    Ir,
    /// The whole rewrite must be IR-equal to the original. A file with a
    /// semantic rewrite pending fails this, on purpose: it wants the run-diff
    /// verification of docs/dev/refactor-verification.md §5, not a write.
    Strict,
}

/// The verdict of a successful verification.
pub enum VerifyVerdict {
    /// Nothing to prove: the lint made no change to this file.
    Unchanged,
    /// The whole rewrite is IR-equal to the original. This is proof.
    Equal,
    /// The formatting pass was proven IR-equal, and the semantic passes
    /// changed the IR as designed. Not proof of behavior preservation — the
    /// caller should say so and, if it needs proof, run a run-diff.
    SemanticChange {
        /// The first difference between the original and the final text.
        diff: crate::ir_equiv::IrDiff,
    },
}

/// A verification that could not be completed, or that failed.
pub struct VerifyFailure {
    pub message: String,
    pub diff: Option<crate::ir_equiv::IrDiff>,
}

impl VerifyFailure {
    fn msg(message: impl Into<String>) -> Self {
        VerifyFailure {
            message: message.into(),
            diff: None,
        }
    }
}

/// Prove (or refuse) a lint rewrite by comparing compiled IR.
///
/// (`VerifyFailure` carries a diff report, so it is large by nature; it is
/// produced once per file and never on a hot path.)
///
/// The caller must not write the file when this returns `Err`. See
/// [`VerifyMode`] for what each mode demands and
/// docs/dev/refactor-verification.md §7 for why this exists.
#[allow(clippy::result_large_err)]
pub fn verify_rewrite(
    source: &str,
    outcome: &LintOutcome,
    mode: VerifyMode,
    opts: &LintOptions,
) -> Result<VerifyVerdict, VerifyFailure> {
    use crate::ir_equiv::sources_equivalent;

    if !outcome.changed(source) {
        return Ok(VerifyVerdict::Unchanged);
    }
    let origin = opts.origin.as_deref();
    let whole = sources_equivalent(source, &outcome.output, &opts.include_dirs, origin)
        .map_err(VerifyFailure::msg)?;
    let diff = match whole {
        Ok(()) => return Ok(VerifyVerdict::Equal),
        Err(diff) => diff,
    };
    if mode == VerifyMode::Strict {
        return Err(VerifyFailure {
            message: "the rewrite is not IR-equal to the original".to_string(),
            diff: Some(diff),
        });
    }
    if !outcome.has_semantic_rewrite() {
        // Only the IR-invisible rules fired, so the IR must not move.
        return Err(VerifyFailure {
            message: "lint bug: an IR-invisible rewrite changed the IR".to_string(),
            diff: Some(diff),
        });
    }
    // Semantic passes ran. Prove the part that is supposed to be inert: the
    // re-indentation applied on top of them.
    let formatting = sources_equivalent(
        &outcome.pre_format,
        &outcome.output,
        &opts.include_dirs,
        origin,
    )
    .map_err(VerifyFailure::msg)?;
    if let Err(fmt_diff) = formatting {
        return Err(VerifyFailure {
            message: "lint bug: formatting the rewritten source changed the IR".to_string(),
            diff: Some(fmt_diff),
        });
    }
    Ok(VerifyVerdict::SemanticChange { diff })
}

/// Whether `source` compiles: the does-it-still-compile gate. Nothing is
/// kept of the program, so nothing is built from it either.
pub(crate) fn compiles(source: &str, opts: &LintOptions) -> Result<(), String> {
    crate::ir_equiv::compile_for_compare(source, &opts.include_dirs, opts.origin.as_deref())
        .map(|_| ())
}

/// Compile `source` and return its entry program's serialized IR, minus the
/// source text and source map (whitespace edits move spans). What the corpus
/// test compares two programs by.
#[cfg(test)]
fn compile_ir(source: &str, opts: &LintOptions) -> Result<serde_json::Value, String> {
    let (env, pid) =
        crate::ir_equiv::compile_for_compare(source, &opts.include_dirs, opts.origin.as_deref())?;
    let program = env
        .get_program(pid)
        .ok_or_else(|| "compiled program missing".to_string())?;
    let mut json = serde_json::to_value(program).map_err(|e| e.to_string())?;
    if let serde_json::Value::Object(map) = &mut json {
        map.remove("source");
        map.remove("source_map");
    }
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The linter-plan safeguard, as a property test over the whole repo
    /// corpus: every program that compiles must still compile after linting,
    /// and linting must be a fixed point. (A program with no casts to remove
    /// gets formatting only, which cannot change semantics at all.)
    #[test]
    #[ignore = "expensive corpus sweep: run with `make expensive_lint_tests`"]
    fn lint_preserves_compilation_over_repo_corpus() {
        let files = crate::test_corpus::repo_ptl_files();
        // One file per worker: each file lint touches compiles twice (and
        // twice more inside `lint_source`'s own gate), which is the whole cost.
        let checked = crate::test_corpus::par_map(&files, |path| {
            let Ok(src) = std::fs::read_to_string(path) else {
                return None;
            };
            let opts = LintOptions {
                include_dirs: vec![],
                origin: Some(path.to_path_buf()),
                ..Default::default()
            };
            let Ok(outcome) = lint_source(&src, &opts) else {
                return None;
            };
            if outcome.output == src && outcome.findings.is_empty() {
                // Nothing to fix and nothing rewritten: both properties
                // would be checked of a text against itself.
                return Some(false);
            }
            if compiles(&src, &opts).is_err() {
                return None; // doesn't compile standalone; nothing to compare
            }
            // A file only the IR-invisible rules touched must be
            // byte-identical in IR. The semantic rules change the IR on
            // purpose — deleting a call, replacing an `if` chain with a
            // `match`, a cell with a rebind — so a file one of them touched
            // is held to compiling, and its IR is not built to be ignored.
            if outcome.has_semantic_rewrite() {
                if let Err(e) = compiles(&outcome.output, &opts) {
                    panic!("lint broke compilation for {}: {}", path.display(), e);
                }
            } else {
                let src_ir = compile_ir(&src, &opts).expect("compiled a moment ago");
                let out_ir = match compile_ir(&outcome.output, &opts) {
                    Ok(ir) => ir,
                    Err(e) => panic!("lint broke compilation for {}: {}", path.display(), e),
                };
                assert_eq!(
                    src_ir,
                    out_ir,
                    "IR-invisible lint changed IR for {}",
                    path.display()
                );
            }
            // Linting the fixed text must find nothing it could fix:
            // `--fix` is a fixed point. What a rule only reports is still
            // there, and is the same report.
            let again = lint_source(&outcome.output, &opts).expect("relint");
            assert!(
                again.fixable() == 0,
                "lint --fix not a fixed point for {}: {:?}",
                path.display(),
                again.findings.iter().filter(|f| f.fixable).collect::<Vec<_>>()
            );
            assert_eq!(
                again.findings.len(),
                outcome.findings.len() - outcome.fixable(),
                "the unfixed findings of {} changed across --fix: {:?}",
                path.display(),
                again.findings
            );
            Some(true)
        });
        // `Some(true)`: lint had something to say and the result was
        // compiled and compared. `Some(false)`: lint ran and left it alone.
        let linted = checked.iter().flatten().count();
        let compared = checked.iter().filter(|c| **c == Some(true)).count();
        eprintln!("linted {linted}, compared {compared}");
        assert!(linted > 150, "expected a real corpus, linted {linted}");
        assert!(
            compared >= 10,
            "only {compared} files had anything for lint to fix; if the repo has \
             been lint-fixed wholesale, feed this test unfixed fixtures"
        );
    }

    /// The same safeguard with the `end`s gone: every repo file, formatted
    /// and stripped of the `end`s indentation makes redundant, must lint to
    /// the findings it had with them, and a fix must leave a program that
    /// compiles and has nothing left to fix.
    #[test]
    #[ignore = "expensive corpus sweep: run with `make expensive_lint_tests`"]
    fn lint_reads_blocks_without_ends_over_repo_corpus() {
        let files = crate::test_corpus::repo_ptl_files();
        let checked = crate::test_corpus::par_map(&files, |path| {
            let src = std::fs::read_to_string(path).ok()?;
            let opts = LintOptions {
                include_dirs: vec![],
                origin: Some(path.to_path_buf()),
                ..Default::default()
            };
            let formatted = crate::fmt::format_source(&src).ok()?;
            let with_ends = lint_source(&formatted, &opts).ok()?;
            let stripped = crate::fmt::remove_block_ends(&formatted).ok()?.text;
            let outcome = lint_source(&stripped, &opts)
                .unwrap_or_else(|e| panic!("lint failed without `end`s: {}: {e}", path.display()));
            let rules = |o: &LintOutcome| {
                let mut rules: Vec<_> = o.findings.iter().map(|f| (f.rule, f.fixable)).collect();
                rules.sort_unstable();
                rules
            };
            assert_eq!(
                rules(&outcome),
                rules(&with_ends),
                "the findings of {} changed with its `end`s removed",
                path.display()
            );
            if outcome.fixable() == 0 {
                return Some(false);
            }
            if compiles(&stripped, &opts).is_ok()
                && let Err(e) = compiles(&outcome.output, &opts)
            {
                panic!("lint broke compilation for {}: {}", path.display(), e);
            }
            let again = lint_source(&outcome.output, &opts).expect("relint");
            assert!(
                again.fixable() == 0,
                "lint --fix not a fixed point without `end`s for {}: {:?}",
                path.display(),
                again.findings.iter().filter(|f| f.fixable).collect::<Vec<_>>()
            );
            Some(true)
        });
        let linted = checked.iter().flatten().count();
        let fixed = checked.iter().filter(|c| **c == Some(true)).count();
        eprintln!("linted {linted}, fixed {fixed}");
        assert!(linted > 150, "expected a real corpus, linted {linted}");
    }

    #[test]
    fn map_back_through_splices() {
        // "var x" -> "let x"; "set x = 1" -> "x = 1" (5 chars dropped at 6).
        let splices = vec![
            Splice {
                start: 0,
                end: 3,
                text: "let".into(),
            },
            Splice {
                start: 6,
                end: 10,
                text: String::new(),
            },
        ];
        assert_eq!(map_back(0, &splices), 0);
        assert_eq!(map_back(4, &splices), 4);
        assert_eq!(map_back(6, &splices), 6);
        assert_eq!(map_back(7, &splices), 11);
        assert_eq!(map_back(8, &splices), 12);
    }

    #[test]
    fn tunable_takes_data_of_any_type_but_bounds_only_on_numbers() {
        let src = "let a = 1.0\nlet b = 2.0\n\
                   print(tunable(true), tunable(\"title\"), tunable({x: 140}), tunable(a + b))\n\
                   print(tunable(\"title\", 0, 1), tunable(rgb(1, 2, 3)))\n";
        let out = lint_source(src, &LintOptions::default()).unwrap();
        let of = |rule: &str| -> Vec<(usize, String)> {
            out.findings
                .iter()
                .filter(|f| f.rule == rule)
                .map(|f| (f.line, f.message.clone()))
                .collect()
        };
        // Only the computed argument marks nothing.
        let not_literal = of(DM_HINT_NOT_LITERAL);
        assert_eq!(not_literal.len(), 1, "{not_literal:?}");
        assert!(not_literal[0].1.contains("is computed"), "{not_literal:?}");
        // Bounds on a string mean nothing.
        let bounds = of(DM_HINT_BOUNDS);
        assert_eq!(bounds.len(), 1, "{bounds:?}");
        assert_eq!(
            bounds[0].1,
            "`min`, `max` and `step` describe a number; `\"title\"` is a string, so they are \
             ignored. Use `options:` to list the values it can take"
        );
    }

    #[test]
    fn settings_that_are_not_quite_settings_are_reported() {
        let src = "let START = tunable(\"menu\", options: [\"title\", \"play\"])\n\
                   let OK = tunable(\"play\", options: [\"title\", \"play\"])\n\
                   var CELL = tunable(4)\n\
                   let SCALED = tunable(4) * 2\n\
                   fn bump() set CELL = get CELL + 1 end\n\
                   bump()\n\
                   print(START, OK, CELL, SCALED)\n";
        let out = lint_source(src, &LintOptions::default()).unwrap();
        let lines = |rule: &str| -> Vec<usize> {
            out.findings.iter().filter(|f| f.rule == rule).map(|f| f.line).collect()
        };
        assert_eq!(lines(TUNABLE_NOT_IN_OPTIONS), vec![1]);
        assert_eq!(lines(TUNABLE_ON_VAR), vec![3]);
        assert_eq!(lines(TUNABLE_NOT_WHOLE), vec![4]);
    }

    #[test]
    fn a_setting_that_needs_evaluating_is_reported() {
        let src = "let level = {SPAWN: 3}\nlet SPAWN = tunable(level.SPAWN)\nlet W = tunable(2 * 8)\n\
                   let OK = tunable({x: -1, c: rgb(1, 2, 3)})\nlet T = tunable(4.0, min: 0)\n\
                   let REF = tunable(OK)\nlet BAD = tunable(level.SPAWN, 0, 9)\n\
                   let NEW = tunable(level.SPAWN)\nlet FINE = tunable(level.SPAWN + 1) * 1\n\
                   print(SPAWN, W, OK, T, REF, BAD, NEW, FINE)\n";
        let out = lint_source(src, &LintOptions::default()).unwrap();
        let found: Vec<(usize, &str)> = out
            .findings
            .iter()
            .filter(|f| f.rule == CONFIG_NOT_DATA)
            .map(|f| (f.line, f.message.as_str()))
            .collect();
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), vec![2, 3, 7, 8], "{found:?}");
        // A setting's computed value is this rule's, not `dm-hint-not-literal`'s.
        assert!(
            !out.findings.iter().any(|f| f.rule == DM_HINT_NOT_LITERAL && f.line == 8),
            "{:?}",
            out.findings
        );
        assert_eq!(
            found[0].1,
            "a setting's value is read by hosts without running the program; \
             `level.SPAWN` is a field access, which needs evaluating, so hosts see no value"
        );
    }

    #[test]
    fn findings_carry_rule_and_original_position() {
        let src = "fn f()\n  var n = 0\n  set n = get n + 1\n  n\nend\n";
        let out = lint_source(src, &LintOptions::default()).unwrap();
        let rules: Vec<_> = out
            .findings
            .iter()
            .map(|f| (f.rule, f.line, f.column))
            .collect();
        assert_eq!(
            rules,
            vec![(PREFER_LET, 2, 3), (PREFER_COMPOUND_ASSIGN, 3, 3)]
        );
        assert_eq!(out.output, "fn f()\n  let n = 0\n  n += 1\n  n\nend\n");
    }

    #[test]
    fn ignore_comments_suppress_findings_and_their_fixes() {
        let src = "fn f()\n  # petal-lint-ignore prefer-let -- shared later\n  var n = 0\n  set n = get n + 1\n  get n\nend\n";
        let out = lint_source(src, &LintOptions::default()).unwrap();
        assert!(out.findings.iter().all(|f| f.rule != PREFER_LET));
        assert!(out.output.contains("var n = 0"));

        let trailing = "let x = 1\nx = x + 1 # petal-lint-ignore\n";
        assert!(
            lint_source(trailing, &LintOptions::default())
                .unwrap()
                .findings
                .is_empty()
        );

        let file = "# petal-lint-ignore-file prefer-compound-assign\nlet x = 1\nx = x + 1\n";
        assert!(
            lint_source(file, &LintOptions::default())
                .unwrap()
                .findings
                .is_empty()
        );
    }

    /// The deprecated `//` spelling of an ignore comment still works, and is
    /// itself what `old-syntax` reports.
    #[test]
    fn slash_ignore_comments_still_work_and_are_reported_as_old_syntax() {
        let src = "// petal-lint-ignore-file prefer-compound-assign\nvar n = 0 // petal-lint-ignore prefer-let\nlet x = 1\nx = x + 1\n";
        let out = lint_source(src, &LintOptions::default()).unwrap();
        let rules: Vec<&str> = out.findings.iter().map(|f| f.rule).collect();
        assert_eq!(rules, vec![OLD_SYNTAX], "{:?}", out.findings.iter().map(|f| &f.message).collect::<Vec<_>>());
        assert!(out.findings[0].message.contains("[hash-comments]"), "{}", out.findings[0].message);
        assert_eq!(out.output, src);
    }

    #[test]
    fn rule_filter_selects_rules() {
        let src = "fn f()\n  var n = 0\n  set n = get n + 1\n  n\nend\n";
        let opts = LintOptions {
            rules: RuleFilter {
                include: None,
                exclude: vec![PREFER_COMPOUND_ASSIGN.to_string()],
            },
            ..Default::default()
        };
        let out = lint_source(src, &opts).unwrap();
        assert_eq!(out.findings.len(), 1);
        assert_eq!(out.findings[0].rule, PREFER_LET);
    }
}
