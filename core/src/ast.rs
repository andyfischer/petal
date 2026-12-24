use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use crate::source_map::SourceSpan;

// The serialized AST (`show ast --json`) omits fields holding their default
// value — `false` flags, `None` annotations, empty variant field lists — via
// `skip_serializing_if`. Absence means the default. The two AST types that are
// also *de*serialized (`Pattern`/`Literal`, embedded in the IR JSON via
// `Program.match_arms`) pair each skip with `#[serde(default)]` so both the
// compact and the explicit spellings load.
fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Literal {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    /// `??` — short-circuit coalescing: yields the RHS when the LHS is absent
    /// (`Nil` or `Pending`), otherwise the LHS.
    Coalesce,
    Concat,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum UnaryOp {
    Neg,
    Not,
}

/// An expression with source location.
#[derive(Debug, Clone, Serialize)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, Serialize)]
pub enum ExprKind {
    Literal(Literal),
    Ident(String),
    /// `get name` — an explicit read of a `var` cell's current contents.
    ///
    /// Required wherever the read crosses a function boundary from the
    /// declaration, because that is exactly where a bare name would be
    /// ambiguous: a captured `let`/`state` reads the value as of the
    /// function's definition point, while a cell reads the value now. Inside
    /// the declaring scope both spellings mean the same thing and the bare one
    /// is still allowed.
    CellGet(String),
    BinaryOp {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    UnaryOp {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Call {
        function: Box<Expr>,
        args: Vec<Expr>,
        /// The written name of each argument (`f(x, limit: 10)`), parallel to
        /// `args`. Empty means every argument is positional — the common case;
        /// when non-empty it has exactly the length of `args`.
        ///
        /// A spread argument (`f(...args)`, always the last one) is recorded
        /// here too, under the name [`SPREAD_ARG`], which no parameter can
        /// have: see [`is_spread_call`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        arg_names: Vec<Option<String>>,
    },
    If {
        condition: Box<Expr>,
        then_body: Vec<Stmt>,
        #[serde(skip_serializing_if = "Option::is_none")]
        else_body: Option<ElseBranch>,
    },
    Match {
        subject: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    /// A `for` loop used in value position (`x = for … do … end`): evaluates to
    /// a list built from the last expression of each iteration (a mapping). The
    /// statement form ([`StmtKind::For`]) runs purely for side effects and
    /// collects nothing. `while` has no expression form — it is statement-only.
    For {
        var: String,
        iter: Box<Expr>,
        /// `for x in xs key k do`: the per-iteration state key
        /// (docs/standard-docs/language-guide/inline-state.md, Keyed loops).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<Box<Expr>>,
        body: Vec<Stmt>,
        /// The outer loop of a multi-generator `for` (`for a in xs, b in ys do
        /// … end`), which the parser desugars into nested loops: the body is
        /// the next generator's loop, and in value position the collected list
        /// of lists is flattened one level, so the loop yields one flat list
        /// (cartesian order, the first generator outermost). See
        /// [`desugar_multi_for`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flatten: bool,
    },
    List(Vec<Expr>),
    Record(Vec<RecordField>),
    FieldAccess {
        object: Box<Expr>,
        field: String,
    },
    IndexAccess {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    /// An access chain written with `?.` somewhere in it (`cfg?.window.width`,
    /// `rows?.[0]`). The inner expression is an ordinary `FieldAccess`/
    /// `IndexAccess` spine; the wrapper marks that the *whole* spine reads
    /// absence-tolerantly, so a record that simply does not carry a link yields
    /// `Nil` rather than aborting — the same tolerance a `??` left-hand side
    /// already gets, made available without writing a fallback.
    ///
    /// One `?.` covers the chain it appears in, matching JavaScript's
    /// short-circuit: in `a?.b.c` a missing `b` yields nil instead of erroring
    /// on the `.c`.
    OptionalAccess(Box<Expr>),
    Lambda {
        params: Vec<Param>,
        body: Vec<Stmt>,
    },
    /// String interpolation: alternating string parts and expressions.
    /// parts has one more element than exprs (parts[0], exprs[0], parts[1], exprs[1], ..., parts[N]).
    StringInterp {
        parts: Vec<String>,
        exprs: Vec<Expr>,
    },
    /// JSX-like element: `<tag props...>children</tag>`
    Element {
        tag: String,
        props: Vec<(String, Expr)>,
        children: Vec<JsxChild>,
    },
}

/// The "name" a spread argument carries in a call's `arg_names`
/// (`f(a, ...rest)` is `[None, Some("...")]`). Not an identifier, so it can
/// never be a written argument name; a pass that does not know spread calls
/// sees a named call it cannot resolve, and leaves it alone.
///
/// The value spread decides how the call binds when it runs: a list supplies
/// further positional arguments, a record supplies arguments by parameter
/// name. See docs/standard-docs/language-guide/functions.md (Calling with a list or record).
pub const SPREAD_ARG: &str = "...";

/// The names a *value* annotation may take
/// (docs/standard-docs/syntax/annotations.md): the three reserved annotation
/// builtins, which Petal code cannot bind (`compiler::hint_names`). `@f(a)
/// let X = v` lowers to `let X = f(v, a)`.
pub const ANNOTATION_NAMES: [&str; 3] = ["const", "tunable", "rigid"];

/// The `@doc(…)` compile-time annotation (docs/standard-docs/language-guide/annotations.md).
pub const DOC_ANNOTATION: &str = "doc";

/// The `@module_doc(…)` compile-time annotation, written once at the top of
/// a file.
pub const MODULE_DOC_ANNOTATION: &str = "module_doc";

/// The names a *compile-time* annotation may take: read by the parser and
/// the tools, never lowered to a call, never reaching the IR. Unlike
/// [`ANNOTATION_NAMES`] they are not reserved: `let doc = 1` and `doc(x)`
/// stay ordinary code.
pub const COMPILE_TIME_ANNOTATIONS: [&str; 2] = [DOC_ANNOTATION, MODULE_DOC_ANNOTATION];

/// A declaration's (or a file's) documentation: the literal arguments of a
/// `@doc(…)` or `@module_doc(…)` (docs/standard-docs/language-guide/annotations.md). Every
/// string is kept exactly as written; [`Doc::cleaned_body`] and
/// [`crate::doc_annotation::cleandoc`] strip a raw string's indentation for
/// display. Maps keep their source order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Doc {
    /// The positional argument: Markdown, whose first sentence is the
    /// summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// `params: {name: "…"}`: one line per parameter.
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "ser_pairs")]
    pub params: Vec<(String, String)>,
    /// `returns: "…"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<String>,
    /// `options: {key: "…"}`: the keys a trailing `style`/`opts` record takes.
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "ser_pairs")]
    pub options: Vec<(String, String)>,
    /// `example:`, a string or a list of strings (one entry per string).
    /// Petal source, shown as code and not run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub example: Vec<String>,
    /// `see: [...]`: related names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub see: Vec<String>,
    /// `deprecated: "…"`: what to use instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<String>,
    /// `hidden: true`: left out of generated reference pages.
    #[serde(skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// `extra: {…}`: open fields for hosts and tools, carried through
    /// untouched.
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "ser_pairs")]
    pub extra: Vec<(String, DocValue)>,
    /// Where the annotation is written, from its `@` to its `)`.
    #[serde(skip)]
    pub span: SourceSpan,
}

impl Doc {
    /// A doc with no body and no fields, written at `span`.
    pub fn empty(span: SourceSpan) -> Doc {
        Doc {
            body: None,
            params: Vec::new(),
            returns: None,
            options: Vec::new(),
            example: Vec::new(),
            see: Vec::new(),
            deprecated: None,
            hidden: false,
            extra: Vec::new(),
            span,
        }
    }

    /// The body with a raw string's common indentation and its leading and
    /// trailing blank lines stripped ([`crate::doc_annotation::cleandoc`]).
    pub fn cleaned_body(&self) -> Option<String> {
        self.body.as_deref().map(crate::doc_annotation::cleandoc)
    }

    /// The body's first sentence ([`crate::doc_annotation::summary`]).
    pub fn summary(&self) -> Option<String> {
        self.body.as_deref().map(crate::doc_annotation::summary)
    }

    /// Each `example:` entry, cleaned like the body.
    pub fn cleaned_examples(&self) -> Vec<String> {
        self.example.iter().map(|e| crate::doc_annotation::cleandoc(e)).collect()
    }
}

/// A literal inside a doc's `extra:` record.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum DocValue {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    List(Vec<DocValue>),
    #[serde(serialize_with = "ser_pairs")]
    Record(Vec<(String, DocValue)>),
}

/// Ordered `(key, value)` pairs serialized as a map in their source order.
fn ser_pairs<S: serde::Serializer, V: Serialize>(
    pairs: &[(String, V)],
    s: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut map = s.serialize_map(Some(pairs.len()))?;
    for (k, v) in pairs {
        map.serialize_entry(k, v)?;
    }
    map.end()
}

/// One `@name` / `@name(args)` annotation, as both parse pipelines read it
/// before lowering it with [`apply_annotations`].
#[derive(Debug, Clone)]
pub(crate) struct Annotation {
    pub name: String,
    /// The span of the name token (not the `@`).
    pub name_span: SourceSpan,
    pub args: Vec<Expr>,
    /// The call convention's `arg_names`: empty when every argument is
    /// positional.
    pub arg_names: Vec<Option<String>>,
}

/// Lower the annotations written before a declaration onto its value:
/// `@f(a, b) let X = v` is `let X = f(v, a, b)`, and stacked annotations apply
/// bottom-up, so `@a @b(1) let X = v` is `let X = a(b(v, 1))`. `annotations`
/// is in source order.
///
/// Each synthetic call's span is the value's span, and its callee is an
/// [`ExprKind::Ident`] spanning the annotation's name. That is what
/// [`is_annotation_call`] recognizes, so a tool that splices text around an
/// initializer can tell the two spellings apart; everything else sees the
/// call it would have seen for `let X = f(v, a, b)`.
pub(crate) fn apply_annotations(mut value: Expr, annotations: Vec<Annotation>) -> Expr {
    for ann in annotations.into_iter().rev() {
        let span = value.span;
        let mut args = Vec::with_capacity(ann.args.len() + 1);
        args.push(value);
        args.extend(ann.args);
        let arg_names = if ann.arg_names.is_empty() {
            Vec::new()
        } else {
            let mut names = Vec::with_capacity(args.len());
            names.push(None);
            names.extend(ann.arg_names);
            names
        };
        value = Expr {
            kind: ExprKind::Call {
                function: Box::new(Expr {
                    kind: ExprKind::Ident(ann.name),
                    span: ann.name_span,
                }),
                args,
                arg_names,
            },
            span,
        };
    }
    value
}

/// Whether `e` is a call the parser built from an `@` annotation
/// ([`apply_annotations`]) rather than one written as a call: its callee is
/// written *before* the call's own span, which no written call (and no
/// `x |> f(a)` pipe) can do. Source-preserving tools that rewrite an
/// initializer's text use it: in `@tunable let X = 4` the text of the call is
/// just `4`.
pub fn is_annotation_call(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Call { function, .. } => {
            function.span.start.offset < e.span.start.offset
                && function.span.file == e.span.file
                && e.span.start.line > 0
        }
        _ => false,
    }
}

/// Where a diagnostic about call `e` as a whole (its argument count, a
/// misnamed argument, a misplaced `const(…)`) points: the call, or for a call
/// built from an `@` annotation ([`is_annotation_call`]), the `@name` written
/// for it. That call's own span is the declared value's, so a caret there
/// would blame the value for what the annotation says.
pub fn call_diagnostic_span(e: &Expr) -> SourceSpan {
    match &e.kind {
        ExprKind::Call { function, .. } if is_annotation_call(e) => {
            let mut span = function.span;
            // The `@` is written directly before the name.
            if span.start.offset > 0 && span.start.column > 1 {
                span.start.offset -= 1;
                span.start.column -= 1;
            }
            span
        }
        _ => e.span,
    }
}

/// The char offset past the `@` annotations a statement starting at `at`
/// opens with (and the blanks, line breaks and comments after them): where
/// its keyword, or its `pub`, is written. `at` itself when it has none.
/// For source tools that find a declaration's keyword at its statement's
/// start; the statement's span starts at its first annotation.
pub fn skip_annotations(chars: &[char], at: usize) -> usize {
    let mut i = at;
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    while chars.get(i) == Some(&'@') {
        i += 1;
        while chars.get(i).is_some_and(|c| is_name(*c)) {
            i += 1;
        }
        if chars.get(i) == Some(&'(') {
            let mut depth = 0usize;
            while let Some(&c) = chars.get(i) {
                if let Some(past) = skip_comment(chars, i) {
                    i = past;
                    continue;
                }
                i += 1;
                match c {
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            break;
                        }
                    }
                    // A `"""…"""` raw string: verbatim to its closing
                    // triple quote (a `@doc` body holds quotes and
                    // backslashes).
                    '"' if chars.get(i) == Some(&'"') && chars.get(i + 1) == Some(&'"') => {
                        i += 2;
                        while i < chars.len() && chars.get(i..i + 3) != Some(&['"', '"', '"'][..]) {
                            i += 1;
                        }
                        i = (i + 3).min(chars.len());
                    }
                    '"' => {
                        while let Some(&d) = chars.get(i) {
                            i += 1;
                            match d {
                                '\\' => i += 1,
                                '"' => break,
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Blanks, line breaks and comments up to the next token.
        loop {
            match chars.get(i) {
                Some(c) if c.is_whitespace() => i += 1,
                _ => match skip_comment(chars, i) {
                    Some(past) => i = past,
                    None => break,
                },
            }
        }
    }
    i.min(chars.len())
}

/// Past the `#` (or `//`) or `/* … */` comment at `i`, when one starts there (a `//`
/// comment stops before its line break).
fn skip_comment(chars: &[char], mut i: usize) -> Option<usize> {
    match (chars.get(i), chars.get(i + 1)) {
        (Some('/'), Some('/')) | (Some('#'), _) => {
            while chars.get(i).is_some_and(|c| *c != '\n') {
                i += 1;
            }
            Some(i)
        }
        (Some('/'), Some('*')) => {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            Some((i + 2).min(chars.len()))
        }
        _ => None,
    }
}

/// Whether a call's `arg_names` say its last argument is a spread
/// (`f(...args)`). The parser admits a spread only in last place, and never
/// beside a named argument.
pub fn is_spread_call(arg_names: &[Option<String>]) -> bool {
    arg_names.last().is_some_and(|n| n.as_deref() == Some(SPREAD_ARG))
}

/// The internal builtin a computed record key is a call of: `{[k]: v}` is
/// the record `{...__record_of(k, v)}`, a one-field record spread in place.
pub const RECORD_OF_BUILTIN: &str = "__record_of";

/// The field a computed key is parsed as: `[key]: value` is a spread of the
/// one-field record `__record_of(key, value)`, so later fields override it
/// and it overrides earlier ones exactly as a written `name: value` would.
/// Every later layer therefore sees a form it already has, and there is no
/// third kind of field. Shared by the parser and the CST projection, so the
/// two cannot disagree about the spans: the call spans the key through the
/// value, and its callee carries the key's span.
pub fn computed_record_field(key: Expr, value: Expr) -> RecordField {
    let span = SourceSpan {
        start: key.span.start,
        end: value.span.end,
        file: key.span.file,
    };
    let function = Expr {
        kind: ExprKind::Ident(RECORD_OF_BUILTIN.to_string()),
        span: key.span,
    };
    RecordField::Spread(Expr {
        kind: ExprKind::Call {
            function: Box::new(function),
            args: vec![key, value],
            arg_names: Vec::new(),
        },
        span,
    })
}

/// A field in a record literal: either a named field or a spread expression.
#[derive(Debug, Clone, Serialize)]
pub enum RecordField {
    /// Named field: `key: value`
    Named(String, Expr),
    /// Spread: `...expr` — copies all fields from another record
    Spread(Expr),
}

#[derive(Debug, Clone, Serialize)]
pub enum JsxChild {
    Text(String),
    Expr(Expr),
}

#[derive(Debug, Clone, Serialize)]
pub enum ElseBranch {
    Block(Vec<Stmt>),
    ElseIf(Box<Expr>),
}

#[derive(Debug, Clone, Serialize)]
pub struct MatchArm {
    pub pattern: Pattern,
    /// Where the pattern is written — what a diagnostic about the pattern
    /// (an unknown variant, an unreachable arm) points at.
    #[serde(skip)]
    pub pattern_span: SourceSpan,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard: Option<Expr>,
    /// A statement list, like an `if` branch: its last expression is the
    /// arm's value.
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Pattern {
    Wildcard,
    Literal(Literal),
    Variable(String),
    Variant {
        name: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fields: Vec<Pattern>,
    },
    List {
        elements: Vec<Pattern>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rest: Option<String>,
    },
    Record(Vec<(String, Pattern)>),
    /// `a | b | c`: matches what any alternative matches, trying them left to
    /// right. Every alternative binds the same names (the compiler checks),
    /// so the names an or-pattern binds are those of its first alternative.
    Or(Vec<Pattern>),
}

impl Pattern {
    /// The names this pattern binds, in the order they are written. An
    /// or-pattern contributes its first alternative's names: the others bind
    /// the same set.
    pub fn bound_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.collect_bound_names(&mut out);
        out
    }

    fn collect_bound_names(&self, out: &mut Vec<String>) {
        match self {
            Pattern::Wildcard | Pattern::Literal(_) => {}
            Pattern::Variable(name) => out.push(name.clone()),
            Pattern::Variant { fields, .. } => {
                fields.iter().for_each(|f| f.collect_bound_names(out));
            }
            Pattern::List { elements, rest } => {
                elements.iter().for_each(|e| e.collect_bound_names(out));
                out.extend(rest.iter().cloned());
            }
            Pattern::Record(fields) => {
                fields.iter().for_each(|(_, p)| p.collect_bound_names(out));
            }
            Pattern::Or(alts) => {
                if let Some(first) = alts.first() {
                    first.collect_bound_names(out);
                }
            }
        }
    }

    /// The pattern as source-like text — `_`, `0`, `n`, `Kind.park(r)`,
    /// `[a, b, ...rest]`, `{x: 0, y: n}`, `a | b` — with `literal` spelling
    /// its literals.
    pub fn render(&self, literal: &dyn Fn(&Literal) -> String) -> String {
        let list = |patterns: &[Pattern]| -> Vec<String> {
            patterns.iter().map(|p| p.render(literal)).collect()
        };
        match self {
            Pattern::Wildcard => "_".to_string(),
            Pattern::Literal(lit) => literal(lit),
            Pattern::Variable(name) => name.clone(),
            Pattern::Variant { name, fields } if fields.is_empty() => name.clone(),
            Pattern::Variant { name, fields } => format!("{name}({})", list(fields).join(", ")),
            Pattern::List { elements, rest } => {
                let mut parts = list(elements);
                parts.extend(rest.iter().map(|rest| format!("...{rest}")));
                format!("[{}]", parts.join(", "))
            }
            Pattern::Record(fields) => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(key, p)| format!("{key}: {}", p.render(literal)))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            Pattern::Or(alternatives) => list(alternatives).join(" | "),
        }
    }

    /// Where the alternatives of this or-pattern do not bind the same names:
    /// `(binder, other, name)` for the first alternative to differ from the
    /// first one, `binder` being the one of the two that binds `name`.
    pub fn or_binding_mismatch(&self) -> Option<(&Pattern, &Pattern, String)> {
        let Pattern::Or(alts) = self else { return None };
        let names = |p: &Pattern| p.bound_names().into_iter().collect::<BTreeSet<_>>();
        let first = names(alts.first()?);
        alts.iter().skip(1).find_map(|alt| {
            let these = names(alt);
            let odd = first.symmetric_difference(&these).next()?.clone();
            Some(if first.contains(&odd) { (&alts[0], alt, odd) } else { (alt, &alts[0], odd) })
        })
    }

    /// The alternatives of the pattern's top level: the pattern itself, or
    /// the members of an or-pattern, flattened.
    pub fn alternatives(&self) -> Vec<&Pattern> {
        match self {
            Pattern::Or(alts) => alts.iter().flat_map(Pattern::alternatives).collect(),
            other => vec![other],
        }
    }

    /// Whether the pattern matches every value: `_`, a binding, or an
    /// or-pattern with such an alternative.
    pub fn is_irrefutable(&self) -> bool {
        match self {
            Pattern::Wildcard | Pattern::Variable(_) => true,
            Pattern::Or(alts) => alts.iter().any(Pattern::is_irrefutable),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub enum AssignTarget {
    Name(String),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
}

impl AssignTarget {
    /// The name a write target is rooted at: `x`, `x.f`, `x[i].g`, `get x.f`,
    /// … `None` when the target is rooted at something other than a name.
    pub fn root_name(&self) -> Option<&str> {
        let mut e = match self {
            AssignTarget::Name(n) => return Some(n),
            AssignTarget::Field(object, _) | AssignTarget::Index(object, _) => object.as_ref(),
        };
        loop {
            match &e.kind {
                ExprKind::Ident(n) | ExprKind::CellGet(n) => return Some(n),
                ExprKind::FieldAccess { object, .. } | ExprKind::IndexAccess { object, .. } => {
                    e = object
                }
                _ => return None,
            }
        }
    }
}

/// One variant of an `enum` declaration: `red`, `custom(r, g, b)`,
/// `park(shape: "area")`, `fight(place, won, tone: "bad")`.
#[derive(Debug, Clone, Serialize)]
pub struct EnumVariant {
    pub name: String,
    /// Payload fields: the bare identifiers inside the parens, in order. They
    /// are the variant constructor's positional parameters.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// Constant data: the `key: expr` entries inside the parens, in order.
    /// Evaluated once per declaration and read back as `variant.key`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<EnumData>,
    /// The whole variant as written, for a diagnostic about this variant.
    #[serde(skip)]
    pub span: SourceSpan,
}

/// One `key: expr` constant-data entry of an [`EnumVariant`].
#[derive(Debug, Clone, Serialize)]
pub struct EnumData {
    pub key: String,
    pub value: Expr,
}

/// A written type annotation: the source name plus its resolution.
/// `resolved` is `None` when `name` is not a recognized type — the checker
/// warns on that but treats it as `any`.
///
/// `span` covers the *name as written* (`nosuch` in `fn f(a: nosuch)`), which is
/// what a diagnostic about the annotation should underline. It is deliberately
/// outside `PartialEq`: two annotations are the same annotation when they spell
/// the same type, wherever they were written.
#[derive(Debug, Clone, Serialize)]
pub struct TypeAnn {
    /// The type name exactly as written (`int`, `str`, `banana`).
    pub name: String,
    /// The resolved static type, or `None` for an unrecognized name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<crate::types::Type>,
    /// Where the type name was written. [`ZERO_SPAN`] when synthesized.
    #[serde(skip)]
    pub span: SourceSpan,
}

impl PartialEq for TypeAnn {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.resolved == other.resolved
    }
}

impl TypeAnn {
    /// An annotation with no recorded position — for synthesized annotations
    /// and for tests. Real parses go through [`TypeAnn::at`].
    pub fn new(name: String) -> Self {
        Self::at(name, crate::source_map::ZERO_SPAN)
    }

    /// The annotation `name` as written at `span`.
    pub fn at(name: String, span: SourceSpan) -> Self {
        let resolved = crate::types::Type::from_name(&name);
        TypeAnn {
            name,
            resolved,
            span,
        }
    }
}

/// Is this declared return type `-> nil`? Such a function has no implicit
/// return: its body is compiled with the tail in statement position, and the
/// type checker does not hold the tail to the declared type. Any other
/// annotation, or none, leaves the tail as the function's value. See
/// docs/standard-docs/syntax/implicit-return-values.md.
///
/// Only `-> nil` exactly: `-> nil?` resolves to the type `nil` too (the
/// checker warns that it is just `nil`), but it is *not* this statement form,
/// and a nullable `-> T?` never is — both keep the tail as the value. See
/// docs/standard-docs/language-guide/types.md.
pub fn declares_nil(ret: Option<&TypeAnn>) -> bool {
    ret.is_some_and(|ann| {
        ann.resolved == Some(crate::types::Type::Nil) && !ann.name.ends_with('?')
    })
}

/// One field of a `class` declaration: `x: int`. The annotation is optional
/// (an un-annotated field is `any`) and is kept verbatim even when the name is
/// unrecognized, exactly like a parameter's.
#[derive(Debug, Clone, Serialize)]
pub struct ClassFieldDecl {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ty: Option<TypeAnn>,
    /// The whole field declaration, `x: int` — what a diagnostic about *this
    /// field* (a duplicate name, say) underlines. Without it every field-level
    /// message fell back to the class's own span, i.e. line 1, column 1.
    #[serde(skip)]
    pub span: SourceSpan,
}

/// A function/lambda parameter with an optional declared type.
/// `ty` is `None` when the parameter is un-annotated. A written annotation is
/// preserved even when its name is unrecognized (`resolved: None`).
///
/// `default` is the expression written after `=` (`fn f(a, b = a * 2)`). It is
/// not a value: it is evaluated in the callee, on every call that leaves the
/// argument out. See docs/standard-docs/language-guide/functions.md (Default Parameter Values).
#[derive(Debug, Clone, Serialize)]
pub struct Param {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ty: Option<TypeAnn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Expr>,
    /// Set by [`crate::desugar`] once it has moved `default` to the head of
    /// the function body (where every later pass sees it as ordinary code).
    /// `default` is then `None`; ask [`Param::has_default`] rather than either
    /// field.
    #[serde(skip)]
    pub default_in_body: bool,
    /// Written `name?` in a `native fn` declaration: a trailing parameter a
    /// call may leave off. A native has no default *expression* (the host
    /// fills the gap itself), so this is a flag rather than a `default`.
    /// Always `false` on a Petal `fn` or lambda parameter.
    #[serde(skip_serializing_if = "is_false")]
    pub optional: bool,
}

impl Param {
    /// A parameter with no annotation and no default.
    pub fn plain(name: String) -> Self {
        Param {
            name,
            ty: None,
            default: None,
            default_in_body: false,
            optional: false,
        }
    }

    /// Whether a call may leave this parameter out — true before and after
    /// the desugar pass relocates the default expression.
    pub fn has_default(&self) -> bool {
        self.default.is_some() || self.default_in_body
    }
}

/// The hidden binding that tells a function body whether the caller passed
/// the defaulted parameter `param`. `#` cannot appear in a source identifier,
/// so no program can name, shadow or capture it by accident.
pub fn arg_given_name(param: &str) -> String {
    format!("{param}#given")
}

/// How many of `params` a call must supply: the ones before the first default
/// (the parser guarantees every defaulted parameter is trailing).
pub fn required_param_count(params: &[Param]) -> usize {
    params.iter().take_while(|p| !p.has_default()).count()
}

/// A statement with source location.
#[derive(Debug, Clone, Serialize)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: SourceSpan,
    /// Whether this top-level declaration was written with the `pub`
    /// modifier (`pub fn`, `pub let`, `pub state`, `pub enum`).
    /// Only meaningful for a module's top-level `fn`/`let`/`state`/`enum`: it
    /// gates what importers can see (see `docs/standard-docs/modules/index.md`). `false`
    /// everywhere else — nested statements and the entry file never export.
    #[serde(skip_serializing_if = "is_false")]
    pub exported: bool,
    /// `Some(title)` when this statement is a `test "title" do … end` block.
    /// The block is carried as a [`StmtKind::FnDecl`] of no parameters whose
    /// name is [`test_fn_name`] of its position among the file's tests, so
    /// every pass that understands a function understands a test's body; the
    /// title here is what tells the two apart. Nothing calls the function in
    /// an ordinary run: a test runner finds it through
    /// [`Program::tests`](crate::program::Program::tests). Top level only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    /// The declaration's `@doc(…)`, when it has one
    /// (docs/standard-docs/language-guide/annotations.md). Compile-time only: nothing after
    /// the parser reads it to decide what runs, and a program with docs
    /// compiles to the IR it compiles to without them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<Box<Doc>>,
}

/// The contextual keyword that opens a test block (`test "title" do`): a
/// keyword only at the start of a top-level statement, directly before a
/// string literal. Anywhere else `test` is an ordinary name.
pub const TEST_KEYWORD: &str = "test";

/// The prefix of the function a test block is compiled as.
pub const TEST_FN_PREFIX: &str = "__test_";

/// The name of the function the `index`th test block of a file (counting
/// from 0, in source order) is compiled as.
pub fn test_fn_name(index: usize) -> String {
    format!("{TEST_FN_PREFIX}{index}")
}

/// Whether `name` (bare, or module-qualified as `module::name`) is the
/// function of a test block.
pub fn is_test_fn_name(name: &str) -> bool {
    let bare = name.rsplit("::").next().unwrap_or(name);
    bare.strip_prefix(TEST_FN_PREFIX)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Debug, Clone, Serialize)]
pub enum StmtKind {
    Let {
        name: String,
        /// Optional declared type (`let x: int = …`). `None` only when
        /// un-annotated; a written but unrecognized name is preserved as a
        /// [`TypeAnn`] with `resolved: None`.
        #[serde(skip_serializing_if = "Option::is_none")]
        ty: Option<TypeAnn>,
        value: Expr,
        /// Written `var x = …` rather than `let x = …`: a mutable cell, which
        /// is written with `set` and rejects `=`.
        /// See docs/standard-docs/syntax/var.md (Two write keywords).
        #[serde(skip_serializing_if = "is_false")]
        is_var: bool,
        /// Written `const X = …` rather than `let X = …`: the value must be
        /// static (a function of the source text alone), which the compile
        /// checks with [`crate::static_classify`] and reports as an error
        /// when it is not. Evaluated exactly as the `let` would be.
        #[serde(skip_serializing_if = "is_false")]
        is_const: bool,
    },
    Assign {
        target: AssignTarget,
        value: Expr,
    },
    /// `set x = …` — a write through a `var` cell. Distinct from [`Self::Assign`]
    /// on purpose: `=` is a dataflow rebind and `set` is a mutation, and each
    /// binding kind accepts exactly one of them.
    Set {
        target: AssignTarget,
        value: Expr,
    },
    Expr(Expr),
    FnDecl {
        /// The bound name. For a method declaration this is the *qualified*
        /// name `Class.method` — the same string the class's method table and
        /// the runtime dispatcher key on — so every existing path that binds,
        /// overloads or captures a function keeps working unchanged.
        name: String,
        /// `Some("Rect")` for `fn Rect.center_x(...)`: this declaration is a
        /// method on that class, and the first parameter is its receiver.
        /// `None` for an ordinary function.
        #[serde(skip_serializing_if = "Option::is_none")]
        class: Option<String>,
        params: Vec<Param>,
        /// Optional declared return type (`fn f(…) -> int`). `None` when
        /// un-annotated; a written but unrecognized name is preserved as a
        /// [`TypeAnn`] with `resolved: None`. Named functions only; lambdas have
        /// no return-type slot.
        #[serde(skip_serializing_if = "Option::is_none")]
        ret: Option<TypeAnn>,
        body: Vec<Stmt>,
    },
    EnumDecl {
        name: String,
        variants: Vec<EnumVariant>,
    },
    /// `class Rect ... end` — a named record type. The fields are in
    /// declaration order, which is also the order the generated constructor
    /// takes them in. See docs/standard-docs/language-guide/classes.md (Classes & Methods).
    ClassDecl {
        name: String,
        fields: Vec<ClassFieldDecl>,
    },
    For {
        var: String,
        iter: Expr,
        /// `for x in xs key k do`: the per-iteration state key, evaluated in
        /// the body's scope before the body runs. It replaces the loop's
        /// positional `Index` path part (docs/standard-docs/language-guide/inline-state.md, Keyed
        /// loops).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<Box<Expr>>,
        body: Vec<Stmt>,
        /// See [`ExprKind::For`]'s `flatten`: the outer loop of a desugared
        /// multi-generator `for`. A statement `for` collects only in tail
        /// position, and flattens only then.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flatten: bool,
    },
    While {
        condition: Expr,
        body: Vec<Stmt>,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    State {
        name: String,
        /// Optional `state x: int = …` annotation. A reactive binding has no
        /// trustworthy inferred type (a later frame or `set` can replace it), so
        /// this is the only thing that lets the checker constrain a state name.
        #[serde(skip_serializing_if = "Option::is_none")]
        ty: Option<TypeAnn>,
        init: Expr,
        /// Written `state var x = …`: a cell that persists across frames.
        #[serde(skip_serializing_if = "is_false")]
        is_var: bool,
    },
    /// `memo(key) name = init` — a content-keyed cache entry. The slot is the
    /// declaration plus a hash of the key's *value*, whatever call path
    /// reached it, and `init` runs only on a miss. Unlike `state`, the binding
    /// is immutable and the entry is a cache: never persisted, never carried
    /// across a reload. See docs/standard-docs/language-guide/memo.md.
    Memo {
        name: String,
        /// Optional `memo(k) x: int = …` annotation.
        #[serde(skip_serializing_if = "Option::is_none")]
        ty: Option<TypeAnn>,
        /// The key. Required: without one a memo would be a `const` (one
        /// value) or a `state` (one value per path).
        key: Expr,
        init: Expr,
    },
    /// `native fn name(a: int, b?) -> type` — the declaration of a function
    /// the *host* implements. No body and no `end`. See [`NativeFnDecl`] and
    /// docs/usage/ffi.md (Native interfaces).
    NativeFn(NativeFnDecl),
    /// `import m` / `import m as u` / `import m: a, b`. Only allowed before
    /// any other statement in a file (the parser enforces this); consumed by
    /// the module loader (`crate::module`) before compilation — the compiler
    /// itself receives imports pre-resolved.
    Import(ImportDecl),
}

/// One parsed `native fn` declaration: a module-scoped name bound to an entry
/// in the host's native table.
///
/// ```petal ignore
/// native fn sqrt(x: num) -> float
/// native fn slice(collection, start: num, end?: num)
/// native fn print(...values)
/// pub native fn mouse_x() -> int
/// native fn _native_rect(x, y, w, h, r, g, b, a?) = "draw_rect"
/// ```
///
/// Several declarations of one name that bind the same host native are that
/// native's *call forms* (`random()`, `random(max)`, `random(min, max)`).
#[derive(Debug, Clone, Serialize)]
pub struct NativeFnDecl {
    /// The name the declaration binds in the module. For a method this is the
    /// qualified `Class.method`, as on [`StmtKind::FnDecl`].
    pub name: String,
    /// `Some("Rect")` for `native fn Rect.inset(r, n)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// The fixed parameters. A trailing run may be [`Param::optional`]; none
    /// carries a default expression.
    pub params: Vec<Param>,
    /// `...name` — the native takes any number of further arguments. Such a
    /// native refuses named arguments, as a variadic one always has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rest: Option<String>,
    /// The declared result type (`-> int`); `None` leaves it `any`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ret: Option<TypeAnn>,
    /// `= "host_name"` — the host native this binds, when it is registered
    /// under a different name. `None` binds the native of the same name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

impl NativeFnDecl {
    /// The name the host registered the native under.
    pub fn host_name(&self) -> &str {
        self.host.as_deref().unwrap_or(&self.name)
    }

    /// How many leading parameters every call must fill.
    pub fn required(&self) -> usize {
        self.params.iter().take_while(|p| !p.optional).count()
    }
}

/// One parsed `import` statement.
#[derive(Debug, Clone, Serialize)]
pub struct ImportDecl {
    /// The import path as written: a package path (`ui`, `bloom/menu`) or a
    /// relative one (`./level`, `../shared/rng`). The loader replaces it with
    /// the module's canonical name once it has resolved the path (see
    /// [`crate::module`]), so two spellings of one module compare equal from
    /// there on.
    pub module: String,
    /// `import ui as u` → Some("u"): the qualifier the module is reachable
    /// through. A path of several segments defaults it to the last one
    /// (`import bloom/menu` → Some("menu")), which the parser fills in; a
    /// single-segment path leaves this `None` and the qualifier is the module
    /// name itself. A selective import binds no qualifier, whatever this is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// `import ui: button, clicked` → Some(["button", "clicked"]): the only
    /// names bound. `None` is a plain import, which binds every export of
    /// the module bare, and the qualifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub names: Option<Vec<String>>,
    /// `import ui: *` — a form that no longer exists (a plain `import ui` is
    /// what it meant). Still parsed, so that the loader can reject it with
    /// an error that says so and `petal migrate` can rewrite it.
    #[serde(skip_serializing_if = "is_false")]
    pub star: bool,
    /// `pub import …` — what this import binds becomes part of what the
    /// importing module exports: every export of the target for a plain
    /// import, the listed names for a selective one. This is the declarative
    /// facade: one module re-presents another's surface.
    #[serde(skip_serializing_if = "is_false")]
    pub exported: bool,
}

/// The qualifier a module path binds by default: its last segment
/// (`"bloom/menu"` → `"menu"`, `"./ui/hud"` → `"hud"`, `"ui"` → `"ui"`).
/// Qualified access always goes through this name (`menu.open`), never the
/// path.
pub fn module_local_name(module: &str) -> &str {
    module.rsplit('/').next().unwrap_or(module)
}

/// Can `name` be written as a bare identifier? A letter or `_`, then letters,
/// digits and `_`, and not a keyword. This is stricter than the lexer (which
/// also allows a `?` inside a name), so it never calls something a name that
/// does not read back as one.
pub fn is_plain_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_alphabetic() || first == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
        && crate::lexer::keyword_token(name).is_none()
}

/// A name to bind a module under when its last path segment is not one
/// (`my-lib` → `my_lib`, `3d-kit` → `_3d_kit`): what an `as` should say.
pub fn suggested_qualifier(segment: &str) -> String {
    let mut out: String = segment
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if !out.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        out.insert(0, '_');
    }
    if crate::lexer::keyword_token(&out).is_some() {
        out.push('_');
    }
    out
}

/// The source of a plain `import` of `module`: the path as
/// [`import_path_source`] spells it, plus an `as` when its last segment is
/// not a name (`import "./my-lib" as my_lib`), since a plain import has to
/// bind a qualifier.
pub fn plain_import_source(module: &str) -> String {
    let path = import_path_source(module);
    let local = module_local_name(module);
    if is_plain_identifier(local) {
        format!("import {path}")
    } else {
        format!("import {path} as {}", suggested_qualifier(local))
    }
}

/// The path of `module` with its relative prefix (`./`, any number of `../`)
/// removed: the run of segments that must each name a directory or file.
pub fn import_path_segments(module: &str) -> &str {
    if let Some(rest) = module.strip_prefix("./") {
        return rest;
    }
    let mut rest = module;
    while let Some(r) = rest.strip_prefix("../") {
        rest = r;
    }
    rest
}

/// A relative import path with a `.` or `..` past its start, collapsed into
/// the spelling the parser accepts: `./../lib/x` → `../lib/x`,
/// `./a/../b` → `./b`, `../a/./b` → `../a/b`. `None` when the path is not
/// relative (`a/../b` would turn a package path into something else), has an
/// empty segment, names no module once collapsed, or is already in the
/// accepted form. The fix `petal migrate` writes, and the parser's
/// "did you mean".
pub fn normalized_relative_import(path: &str) -> Option<String> {
    if !(path.starts_with("./") || path.starts_with("../")) {
        return None;
    }
    let mut ups = 0;
    let mut names: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" => return None,
            "." => {}
            ".." => {
                if names.pop().is_none() {
                    ups += 1;
                }
            }
            name => names.push(name),
        }
    }
    if names.is_empty() {
        return None;
    }
    let prefix = if ups == 0 { "./".to_string() } else { "../".repeat(ups) };
    let normalized = format!("{prefix}{}", names.join("/"));
    (normalized != path).then_some(normalized)
}

/// How an import path is spelled in source: bare (`import ./ui/hud`) when
/// every segment is a plain identifier, otherwise as a quoted string
/// (`import "./my-lib" as my_lib`). The inverse of what the parser accepts.
pub fn import_path_source(module: &str) -> std::borrow::Cow<'_, str> {
    if import_path_segments(module).split('/').all(is_plain_identifier) {
        return std::borrow::Cow::Borrowed(module);
    }
    let mut out = String::with_capacity(module.len() + 2);
    out.push('"');
    for c in module.chars() {
        if matches!(c, '"' | '\\' | '{') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    std::borrow::Cow::Owned(out)
}

/// Why a quoted import path (`import "…"`) is not a usable module path, if it
/// is not. A quoted path may hold any character a file name can — that is
/// what it is for (`"./my-lib"`) — but it keeps the shape of a bare one: an
/// optional `./` or `../…` prefix, then non-empty segments joined by `/`,
/// none of them `.` or `..`, and no `\` or `:` (no absolute or Windows-style
/// locations).
pub fn quoted_import_path_error(module: &str) -> Option<String> {
    if module.is_empty() {
        return Some("an import path may not be empty".to_string());
    }
    if module.starts_with('/') {
        return Some(format!(
            "import path \"{module}\" is absolute — write a package path or a relative one \
             (`./name`, `../name`)"
        ));
    }
    let rest = import_path_segments(module);
    if rest.is_empty() {
        return Some(format!("import path \"{module}\" names no module"));
    }
    for segment in rest.split('/') {
        if segment.is_empty() {
            return Some(format!("import path \"{module}\" has an empty segment"));
        }
        if segment == "." || segment == ".." {
            let suggestion = normalized_relative_import(module)
                .map(|n| format!(" — did you mean \"{n}\"?"))
                .unwrap_or_default();
            return Some(format!(
                "import path \"{module}\" may only use '.' and '..' at its start \
                 (`./name`, `../name`){suggestion}"
            ));
        }
        if segment.contains(['\\', ':']) {
            return Some(format!("import path \"{module}\" may not contain '\\' or ':'"));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// AST traversal
//
// A single exhaustive traversal over `ExprKind`/`StmtKind` lives here so the
// handful of hand-rolled walkers across the compiler (desugar's `@`-lifter,
// the phi pre-scan, lint's rebind and total walks, …) no longer each
// re-enumerate every variant. Adding an AST variant means updating `walk_expr`
// / `walk_stmt` (and their `_mut` twins) once, here, and the compiler then
// points every visitor at the missing arm.
//
// The default `visit_*` methods descend into *every* child. A walker that
// needs a narrower policy — stop at a call boundary, skip match arms, treat a
// nested body as its own scope — overrides only the methods whose children it
// treats differently and calls `walk_*` for the rest.
// ---------------------------------------------------------------------------

/// Read-only AST visitor. Default methods perform a total traversal; override
/// `visit_expr`/`visit_stmt` for the nodes whose children need a different
/// policy and delegate to [`walk_expr`]/[`walk_stmt`] for everything else.
pub trait ExprVisitor {
    fn visit_expr(&mut self, e: &Expr) {
        walk_expr(self, e);
    }
    fn visit_stmt(&mut self, s: &Stmt) {
        walk_stmt(self, s);
    }
}

/// Visit every direct child expression/statement of `e` with `v`.
pub fn walk_expr<V: ExprVisitor + ?Sized>(v: &mut V, e: &Expr) {
    match &e.kind {
        ExprKind::Literal(_) | ExprKind::Ident(_) | ExprKind::CellGet(_) => {}
        ExprKind::BinaryOp { left, right, .. } => {
            v.visit_expr(left);
            v.visit_expr(right);
        }
        ExprKind::UnaryOp { operand, .. } => v.visit_expr(operand),
        ExprKind::Call { function, args, .. } => {
            v.visit_expr(function);
            for a in args {
                v.visit_expr(a);
            }
        }
        ExprKind::If {
            condition,
            then_body,
            else_body,
        } => {
            v.visit_expr(condition);
            for s in then_body {
                v.visit_stmt(s);
            }
            match else_body {
                Some(ElseBranch::Block(stmts)) => {
                    for s in stmts {
                        v.visit_stmt(s);
                    }
                }
                Some(ElseBranch::ElseIf(e)) => v.visit_expr(e),
                None => {}
            }
        }
        ExprKind::Match { subject, arms } => {
            v.visit_expr(subject);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    v.visit_expr(g);
                }
                for s in &arm.body {
                    v.visit_stmt(s);
                }
            }
        }
        ExprKind::For { iter, key, body, .. } => {
            v.visit_expr(iter);
            if let Some(k) = key {
                v.visit_expr(k);
            }
            for s in body {
                v.visit_stmt(s);
            }
        }
        ExprKind::List(items) => {
            for e in items {
                v.visit_expr(e);
            }
        }
        ExprKind::Record(fields) => {
            for f in fields {
                match f {
                    RecordField::Named(_, e) | RecordField::Spread(e) => v.visit_expr(e),
                }
            }
        }
        ExprKind::FieldAccess { object, .. } => v.visit_expr(object),
        ExprKind::OptionalAccess(inner) => v.visit_expr(inner),
        ExprKind::IndexAccess { object, index } => {
            v.visit_expr(object);
            v.visit_expr(index);
        }
        ExprKind::Lambda { params, body } => {
            for d in params.iter().filter_map(|p| p.default.as_ref()) {
                v.visit_expr(d);
            }
            for s in body {
                v.visit_stmt(s);
            }
        }
        ExprKind::StringInterp { exprs, .. } => {
            for e in exprs {
                v.visit_expr(e);
            }
        }
        ExprKind::Element {
            props, children, ..
        } => {
            for (_, e) in props {
                v.visit_expr(e);
            }
            for c in children {
                if let JsxChild::Expr(e) = c {
                    v.visit_expr(e);
                }
            }
        }
    }
}

/// Visit every direct child expression/statement of `s` with `v`.
pub fn walk_stmt<V: ExprVisitor + ?Sized>(v: &mut V, s: &Stmt) {
    match &s.kind {
        StmtKind::Let { value, .. } => v.visit_expr(value),
        StmtKind::Assign { target, value } | StmtKind::Set { target, value } => {
            match target {
                AssignTarget::Name(_) => {}
                AssignTarget::Field(object, _) => v.visit_expr(object),
                AssignTarget::Index(object, index) => {
                    v.visit_expr(object);
                    v.visit_expr(index);
                }
            }
            v.visit_expr(value);
        }
        StmtKind::Expr(e) => v.visit_expr(e),
        StmtKind::FnDecl { params, body, .. } => {
            for d in params.iter().filter_map(|p| p.default.as_ref()) {
                v.visit_expr(d);
            }
            for s in body {
                v.visit_stmt(s);
            }
        }
        StmtKind::EnumDecl { variants, .. } => {
            for d in variants.iter().flat_map(|variant| &variant.data) {
                v.visit_expr(&d.value);
            }
        }
        StmtKind::ClassDecl { .. } => {}
        StmtKind::For { iter, key, body, .. } => {
            v.visit_expr(iter);
            if let Some(k) = key {
                v.visit_expr(k);
            }
            for s in body {
                v.visit_stmt(s);
            }
        }
        StmtKind::While { condition, body } => {
            v.visit_expr(condition);
            for s in body {
                v.visit_stmt(s);
            }
        }
        StmtKind::Return(value) => {
            if let Some(e) = value {
                v.visit_expr(e);
            }
        }
        StmtKind::Break | StmtKind::Continue => {}
        StmtKind::State { init, .. } => {
            v.visit_expr(init);
        }
        StmtKind::Memo { key, init, .. } => {
            v.visit_expr(key);
            v.visit_expr(init);
        }
        StmtKind::Import(_) | StmtKind::NativeFn(_) => {}
    }
}

/// Mutable mirror of [`ExprVisitor`] for passes that rewrite the AST in place.
pub trait ExprVisitorMut {
    fn visit_expr(&mut self, e: &mut Expr) {
        walk_expr_mut(self, e);
    }
    fn visit_stmt(&mut self, s: &mut Stmt) {
        walk_stmt_mut(self, s);
    }
}

/// Visit every direct child expression/statement of `e` with `v` (mutable).
pub fn walk_expr_mut<V: ExprVisitorMut + ?Sized>(v: &mut V, e: &mut Expr) {
    match &mut e.kind {
        ExprKind::Literal(_) | ExprKind::Ident(_) | ExprKind::CellGet(_) => {}
        ExprKind::BinaryOp { left, right, .. } => {
            v.visit_expr(left);
            v.visit_expr(right);
        }
        ExprKind::UnaryOp { operand, .. } => v.visit_expr(operand),
        ExprKind::Call { function, args, .. } => {
            v.visit_expr(function);
            for a in args.iter_mut() {
                v.visit_expr(a);
            }
        }
        ExprKind::If {
            condition,
            then_body,
            else_body,
        } => {
            v.visit_expr(condition);
            for s in then_body.iter_mut() {
                v.visit_stmt(s);
            }
            match else_body {
                Some(ElseBranch::Block(stmts)) => {
                    for s in stmts.iter_mut() {
                        v.visit_stmt(s);
                    }
                }
                Some(ElseBranch::ElseIf(e)) => v.visit_expr(e),
                None => {}
            }
        }
        ExprKind::Match { subject, arms } => {
            v.visit_expr(subject);
            for arm in arms.iter_mut() {
                if let Some(g) = &mut arm.guard {
                    v.visit_expr(g);
                }
                for s in arm.body.iter_mut() {
                    v.visit_stmt(s);
                }
            }
        }
        ExprKind::For { iter, key, body, .. } => {
            v.visit_expr(iter);
            if let Some(k) = key {
                v.visit_expr(k);
            }
            for s in body.iter_mut() {
                v.visit_stmt(s);
            }
        }
        ExprKind::List(items) => {
            for e in items.iter_mut() {
                v.visit_expr(e);
            }
        }
        ExprKind::Record(fields) => {
            for f in fields.iter_mut() {
                match f {
                    RecordField::Named(_, e) | RecordField::Spread(e) => v.visit_expr(e),
                }
            }
        }
        ExprKind::FieldAccess { object, .. } => v.visit_expr(object),
        ExprKind::OptionalAccess(inner) => v.visit_expr(inner),
        ExprKind::IndexAccess { object, index } => {
            v.visit_expr(object);
            v.visit_expr(index);
        }
        ExprKind::Lambda { params, body } => {
            for d in params.iter_mut().filter_map(|p| p.default.as_mut()) {
                v.visit_expr(d);
            }
            for s in body.iter_mut() {
                v.visit_stmt(s);
            }
        }
        ExprKind::StringInterp { exprs, .. } => {
            for e in exprs.iter_mut() {
                v.visit_expr(e);
            }
        }
        ExprKind::Element {
            props, children, ..
        } => {
            for (_, e) in props.iter_mut() {
                v.visit_expr(e);
            }
            for c in children.iter_mut() {
                if let JsxChild::Expr(e) = c {
                    v.visit_expr(e);
                }
            }
        }
    }
}

/// Visit every direct child expression/statement of `s` with `v` (mutable).
pub fn walk_stmt_mut<V: ExprVisitorMut + ?Sized>(v: &mut V, s: &mut Stmt) {
    match &mut s.kind {
        StmtKind::Let { value, .. } => v.visit_expr(value),
        StmtKind::Assign { target, value } | StmtKind::Set { target, value } => {
            match target {
                AssignTarget::Name(_) => {}
                AssignTarget::Field(object, _) => v.visit_expr(object),
                AssignTarget::Index(object, index) => {
                    v.visit_expr(object);
                    v.visit_expr(index);
                }
            }
            v.visit_expr(value);
        }
        StmtKind::Expr(e) => v.visit_expr(e),
        StmtKind::FnDecl { params, body, .. } => {
            for d in params.iter_mut().filter_map(|p| p.default.as_mut()) {
                v.visit_expr(d);
            }
            for s in body.iter_mut() {
                v.visit_stmt(s);
            }
        }
        StmtKind::EnumDecl { variants, .. } => {
            for d in variants.iter_mut().flat_map(|variant| &mut variant.data) {
                v.visit_expr(&mut d.value);
            }
        }
        StmtKind::ClassDecl { .. } => {}
        StmtKind::For { iter, key, body, .. } => {
            v.visit_expr(iter);
            if let Some(k) = key {
                v.visit_expr(k);
            }
            for s in body.iter_mut() {
                v.visit_stmt(s);
            }
        }
        StmtKind::While { condition, body } => {
            v.visit_expr(condition);
            for s in body.iter_mut() {
                v.visit_stmt(s);
            }
        }
        StmtKind::Return(value) => {
            if let Some(e) = value {
                v.visit_expr(e);
            }
        }
        StmtKind::Break | StmtKind::Continue => {}
        StmtKind::State { init, .. } => {
            v.visit_expr(init);
        }
        StmtKind::Memo { key, init, .. } => {
            v.visit_expr(key);
            v.visit_expr(init);
        }
        StmtKind::Import(_) | StmtKind::NativeFn(_) => {}
    }
}

/// Visit every expression in `e`'s subtree (pre-order), descending into nested
/// statements. The closure-shaped counterpart to a total [`ExprVisitor`]; used
/// where a caller just wants to inspect every expression.
pub fn for_each_expr(e: &Expr, f: &mut impl FnMut(&Expr)) {
    ForEachExpr(f).visit_expr(e);
}

/// Like [`for_each_expr`] but rooted at a statement.
pub fn for_each_expr_in_stmt(s: &Stmt, f: &mut impl FnMut(&Expr)) {
    ForEachExpr(f).visit_stmt(s);
}

struct ForEachExpr<'a, F>(&'a mut F);

impl<F: FnMut(&Expr)> ExprVisitor for ForEachExpr<'_, F> {
    fn visit_expr(&mut self, e: &Expr) {
        (self.0)(e);
        walk_expr(self, e);
    }
}

#[cfg(test)]
mod import_path_tests {
    use super::*;

    #[test]
    fn an_import_path_is_quoted_only_when_a_segment_is_not_a_name() {
        for bare in ["ui", "bloom/menu", "./level", "../../shared/rng", "_x/y2"] {
            assert_eq!(import_path_source(bare), bare);
        }
        assert_eq!(import_path_source("./my-lib"), "\"./my-lib\"");
        assert_eq!(import_path_source("ui-kit/menu"), "\"ui-kit/menu\"");
        assert_eq!(import_path_source("3d/mesh"), "\"3d/mesh\"");
        // A keyword cannot be written as a bare segment.
        assert_eq!(import_path_source("./match"), "\"./match\"");
        // What the lexer would read as escapes or an interpolation is escaped.
        assert_eq!(import_path_source("a{b}"), "\"a\\{b}\"");
    }

    #[test]
    fn a_plain_import_of_a_hyphenated_module_gets_an_alias() {
        assert_eq!(plain_import_source("kit/menu"), "import kit/menu");
        assert_eq!(plain_import_source("./my-lib"), "import \"./my-lib\" as my_lib");
        assert_eq!(plain_import_source("my-kit/menu"), "import \"my-kit/menu\"");
        assert_eq!(suggested_qualifier("3d-kit"), "_3d_kit");
        assert_eq!(suggested_qualifier("match"), "match_");
    }

    #[test]
    fn every_spelled_import_path_parses_back_to_itself() {
        for module in ["ui", "./my-lib", "../a-b/c d", "x{y}", "q\"uote", "./match"] {
            // `import <path>: a` binds no qualifier, so any path round-trips.
            let src = format!("import {}: a\n", import_path_source(module));
            let (_, stmts) = crate::cst::parse_source(&src, crate::source_map::ENTRY_FILE)
                .unwrap_or_else(|e| panic!("{src}: {e}"));
            let StmtKind::Import(decl) = &stmts[0].kind else {
                panic!("{src}: not an import");
            };
            assert_eq!(decl.module, module, "{src}");
        }
    }
}

// ---------------------------------------------------------------------------
// Multi-generator `for`
// ---------------------------------------------------------------------------

/// One `name in iterable [key k]` clause of a `for` header. `for a in xs, b in
/// ys do … end` has two.
#[derive(Debug, Clone)]
pub struct ForGenerator {
    pub var: String,
    pub iter: Expr,
    pub key: Option<Box<Expr>>,
    /// Where the clause starts (its variable name): the start of the nested
    /// loop it becomes.
    pub start: crate::source_map::SourcePosition,
}

/// The parts of the outermost loop a `for` header desugars to:
/// `(var, iter, key, body, flatten)`.
pub type DesugaredFor = (String, Expr, Option<Box<Expr>>, Vec<Stmt>, bool);

/// Desugar a `for` header with one or more generators into nested loops, for
/// both front ends (`parse/` and `cst_project/`), so they cannot disagree.
///
/// `for a in xs, b in ys do body end` is `for a in xs do for b in ys do body
/// end end`, each later clause a statement loop that is the whole body of the
/// one before it. Every loop but the innermost is marked `flatten`: in value
/// position it collects one list per element and the compiler joins them, so
/// the whole loop yields one flat list in cartesian order, the first clause
/// outermost. Each clause keeps its own `key`, evaluated where the nested loop
/// would evaluate it (so a clause's key may name the variables of the clauses
/// before it, not after). `state` in the body gets one call-path `Index` part
/// per clause, as with hand-written nested loops.
///
/// A `break` directly in the body is rejected: in the nested loops it would
/// end only the innermost clause, which a reader of the one-line header would
/// not expect. `continue` skips the current combination, which is what it
/// means for nested loops too.
///
/// `end` is where the whole `for` ends (after `end`); the nested loops' spans
/// run from their clause to there.
pub fn desugar_multi_for(
    gens: Vec<ForGenerator>,
    body: Vec<Stmt>,
    end: crate::source_map::SourcePosition,
    file: crate::source_map::FileId,
) -> Result<DesugaredFor, String> {
    let mut gens = gens.into_iter();
    let first = gens.next().ok_or("a `for` loop needs a generator")?;
    let rest: Vec<ForGenerator> = gens.collect();
    if rest.is_empty() {
        return Ok((first.var, first.iter, first.key, body, false));
    }
    if let Some(span) = direct_break(&body) {
        let mut msg = "`break` is not allowed in a `for` with several generators \
                       (`for a in xs, b in ys do`): it would end only the innermost one. \
                       Write the loops out nested, or find the element first with `find`/`any`"
            .to_string();
        if span.start.line > 0 {
            msg.push_str(&format!(" [line {}, column {}]", span.start.line, span.start.column));
        }
        return Err(msg);
    }
    let last = rest.len() - 1;
    let mut inner = body;
    for (i, g) in rest.into_iter().enumerate().rev() {
        inner = vec![Stmt {
            kind: StmtKind::For {
                var: g.var,
                iter: g.iter,
                key: g.key,
                body: inner,
                flatten: i != last,
            },
            span: SourceSpan { start: g.start, end, file },
            exported: false,
            test: None,
            doc: None,
        }];
    }
    Ok((first.var, first.iter, first.key, inner, true))
}

/// The span of a `break` that would leave the loop whose body is `body`: one
/// not inside a nested loop, function or lambda.
fn direct_break(body: &[Stmt]) -> Option<SourceSpan> {
    struct Find(Option<SourceSpan>);
    impl ExprVisitor for Find {
        fn visit_stmt(&mut self, s: &Stmt) {
            if self.0.is_some() {
                return;
            }
            match &s.kind {
                StmtKind::Break => self.0 = Some(s.span),
                StmtKind::For { .. } | StmtKind::While { .. } | StmtKind::FnDecl { .. } => {}
                _ => walk_stmt(self, s),
            }
        }
        fn visit_expr(&mut self, e: &Expr) {
            match &e.kind {
                ExprKind::For { .. } | ExprKind::Lambda { .. } => {}
                _ => walk_expr(self, e),
            }
        }
    }
    let mut f = Find(None);
    for s in body {
        f.visit_stmt(s);
    }
    f.0
}
