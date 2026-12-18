//! The guides built into the binary, and looking things up in them.
//!
//! The build embeds every `.md` file under the repository's
//! `docs/standard-docs/` (`core/build.rs`), keyed by its path relative to
//! that directory (`language-guide/maps.md`). A page's *topic* is that path
//! without `.md`, and `X/index.md` is topic `X`: the directory's contents
//! page. Everything here takes the table as an argument, so that the tests
//! can run it on synthetic pages.
//!
//! A word is looked up in this order (`petal help <word>`), after the
//! command pages, which `mod.rs` tries first:
//! 1. an exact topic (`language-guide/maps`), or an old name of one
//!    ([`ALIASES`]);
//! 2. a topic whose last path segment, or trailing segments, are the word
//!    (`maps` finds `language-guide/maps`);
//! 3. a heading anywhere whose name is the word ([`heading_matches`]) — the
//!    section under it is printed;
//! 4. topics, titles and headings that contain the word, listed
//!    ([`search`]);
//! 5. pages whose text uses the word, listed ([`pages_using`]);
//! 6. nothing: close spellings ([`close_matches`]).

use std::collections::BTreeSet;

/// The docs table: `(path relative to docs/standard-docs, text)`.
pub(super) type Docs = [(&'static str, &'static str)];

/// Topics that had another name, as (old, new). Either name finds the other
/// when only one of them is a page, so `petal help packages.md` keeps
/// working after the guide became `modules`.
const ALIASES: &[(&str, &str)] = &[
    ("packages", "modules"),
    ("writing-petal-guide", "start-here"),
];

/// The order the top-level topics are listed in; any others follow by name.
const PREFERRED_ORDER: &[&str] = &[
    "start-here",
    "language-guide",
    "syntax",
    "builtins",
    "modules",
    "packages",
    "testing",
    "debugging",
    "sessions",
];

/// The topic for a page's path: `a/b.md` is `a/b`, `a/index.md` is `a`.
pub(super) fn topic_of(path: &str) -> String {
    let stem = path.strip_suffix(".md").unwrap_or(path);
    match stem.strip_suffix("/index") {
        Some(dir) => dir.to_string(),
        None => stem.to_string(),
    }
}

/// A page's title: its first `# ` heading outside code, else its first
/// non-empty line that is not a Markdown comment.
pub(super) fn title_of(text: &str) -> String {
    if let Some(h) = headings(text).into_iter().find(|h| h.level == 1) {
        return plain(h.text);
    }
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && *l != "---" && !l.starts_with("[//]: #"))
        .unwrap_or("")
        .to_string()
}

/// One topic: a page, or a directory with no `index.md` (`doc` is `None`).
#[derive(Clone, Debug)]
pub(super) struct Topic {
    pub name: String,
    pub doc: Option<(&'static str, &'static str)>,
}

impl Topic {
    pub fn title(&self) -> String {
        match self.doc {
            Some((_, text)) => title_of(text),
            None => self.name.rsplit('/').next().unwrap_or(&self.name).to_string(),
        }
    }

    pub fn is_dir(&self, docs: &Docs) -> bool {
        let prefix = format!("{}/", self.name);
        docs.iter().any(|(p, _)| p.starts_with(&prefix))
    }
}

/// Every topic: each page, and each directory that has no `index.md`.
pub(super) fn topics(docs: &Docs) -> Vec<Topic> {
    let mut out: Vec<Topic> = docs
        .iter()
        .map(|d| Topic {
            name: topic_of(d.0),
            doc: Some(*d),
        })
        .collect();
    let named: BTreeSet<String> = out.iter().map(|t| t.name.clone()).collect();
    let mut dirs = BTreeSet::new();
    for (path, _) in docs {
        let mut parts: Vec<&str> = path.split('/').collect();
        parts.pop();
        for i in 1..=parts.len() {
            dirs.insert(parts[..i].join("/"));
        }
    }
    for dir in dirs {
        if !named.contains(&dir) {
            out.push(Topic { name: dir, doc: None });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The topics with no `/`, in [`PREFERRED_ORDER`] then by name.
pub(super) fn top_level(docs: &Docs) -> Vec<Topic> {
    let mut out: Vec<Topic> = topics(docs).into_iter().filter(|t| !t.name.contains('/')).collect();
    let rank = |t: &Topic| {
        PREFERRED_ORDER.iter().position(|p| *p == t.name).unwrap_or(PREFERRED_ORDER.len())
    };
    out.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    out
}

/// The topics directly inside directory topic `dir`.
pub(super) fn children(docs: &Docs, dir: &str) -> Vec<Topic> {
    let prefix = format!("{dir}/");
    topics(docs)
        .into_iter()
        .filter(|t| t.name.strip_prefix(&prefix).is_some_and(|rest| !rest.contains('/')))
        .collect()
}

/// The topic named `name` exactly (case aside).
pub(super) fn find_topic(docs: &Docs, name: &str) -> Option<Topic> {
    let name = name.to_lowercase();
    topics(docs).into_iter().find(|t| t.name.to_lowercase() == name)
}

/// Normalise what a reader typed into a topic name: `language-guide.md`,
/// `./syntax/var.md`, `docs/standard-docs/testing.md` and
/// `syntax/index` all name pages.
pub(super) fn normalise(word: &str) -> String {
    let mut w = word.trim().trim_start_matches("./");
    for prefix in ["docs/standard-docs/", "standard-docs/"] {
        if let Some(rest) = w.strip_prefix(prefix) {
            w = rest;
        }
    }
    let w = w.trim_end_matches('/');
    topic_of(w)
}

/// What a word finds among the topics (steps 1 and 2).
#[derive(Debug, PartialEq)]
pub(super) enum TopicMatch {
    One(String),
    Several(Vec<String>),
    None,
}

/// Steps 1 and 2: an exact topic, an alias of one, or the topics whose
/// trailing path segments are `word`.
pub(super) fn resolve_topic(docs: &Docs, word: &str) -> TopicMatch {
    let word = normalise(word);
    if word.is_empty() {
        return TopicMatch::None;
    }
    if let Some(t) = find_topic(docs, &word) {
        return TopicMatch::One(t.name);
    }
    for (old, new) in ALIASES {
        for (from, to) in [(old, new), (new, old)] {
            if word.eq_ignore_ascii_case(from) {
                if let Some(t) = find_topic(docs, to) {
                    return TopicMatch::One(t.name);
                }
            }
        }
    }
    let suffix = format!("/{}", word.to_lowercase());
    let found: Vec<String> = topics(docs)
        .into_iter()
        .map(|t| t.name)
        .filter(|n| n.to_lowercase().ends_with(&suffix))
        .collect();
    match found.len() {
        0 => TopicMatch::None,
        1 => TopicMatch::One(found.into_iter().next().unwrap()),
        _ => TopicMatch::Several(found),
    }
}

// ── headings ──────────────────────────────────────────────────────────

/// A Markdown heading outside fenced code: its level, its text after the
/// `#`s, and its line index.
#[derive(Clone, Debug)]
pub(super) struct Heading<'a> {
    pub level: usize,
    pub text: &'a str,
    pub line: usize,
    /// Its anchor, unique in the page as GitHub makes it: the [`slug`] of
    /// its text, with `-1`, `-2`, … after a repeat.
    pub anchor: String,
}

/// Every heading of `text`, skipping fenced code blocks (where `#` starts a
/// Petal comment).
pub(super) fn headings(text: &str) -> Vec<Heading<'_>> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if let Some(open) = fence {
            if t.starts_with(open) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if t.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        let level = line.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&level) && line[level..].starts_with(' ') {
            let text = line[level..].trim().trim_end_matches('#').trim_end();
            let base = slug(&plain(text));
            let n = seen.entry(base.clone()).or_insert(0usize);
            let anchor = if *n == 0 { base } else { format!("{base}-{n}") };
            *n += 1;
            out.push(Heading { level, text, line: i, anchor });
        }
    }
    out
}

/// Heading or link text without Markdown markup: `[x](y)` is `x`, and
/// backticks and `*` go.
pub(super) fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, link, after)) = next_link(rest) {
        out.push_str(before);
        out.push_str(link.text);
        rest = after;
    }
    out.push_str(rest);
    out.replace(['`', '*'], "").trim().to_string()
}

/// The names a heading answers to, lowercased: its plain text up to the
/// first `(` (`split(s, sep)` is `split`), and each code span in it up to a
/// `(` or a space (`` `var` and `set` `` answers to `var` and `set`). The
/// first is the better match.
pub(super) fn heading_keys(text: &str) -> (String, Vec<String>) {
    let full = plain(text).to_lowercase();
    let full = full.split('(').next().unwrap_or("").trim().trim_end_matches(':').trim().to_string();
    let mut spans = Vec::new();
    let mut parts = text.split('`');
    parts.next();
    while let Some(code) = parts.next() {
        let key = code
            .split(|c: char| c == '(' || c.is_whitespace())
            .next()
            .unwrap_or("")
            .to_lowercase();
        if !key.is_empty() && !spans.contains(&key) {
            spans.push(key);
        }
        parts.next();
    }
    (full, spans)
}

/// A heading's anchor, as GitHub makes it: lowercase, punctuation other
/// than `-` and `_` dropped, spaces to `-`.
pub(super) fn slug(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}

/// The section under heading `h` of `text`: the heading line through the
/// line before the next heading of the same or a higher level.
pub(super) fn section(text: &str, h: &Heading) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let end = headings(text)
        .into_iter()
        .find(|o| o.line > h.line && o.level <= h.level)
        .map_or(lines.len(), |o| o.line);
    lines[h.line..end].join("\n").trim_end().to_string()
}

/// The heading of `text` that `frag` names: by its anchor, else by name.
pub(super) fn find_fragment<'a>(text: &'a str, frag: &str) -> Option<Heading<'a>> {
    let frag = frag.to_lowercase();
    let all = headings(text);
    all.iter()
        .find(|h| h.anchor == frag)
        .or_else(|| {
            all.iter().find(|h| {
                let (full, spans) = heading_keys(h.text);
                full == frag || spans.contains(&frag)
            })
        })
        .cloned()
}

/// A heading found by name.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct HeadingMatch {
    pub topic: String,
    pub path: &'static str,
    pub anchor: String,
    pub title: String,
    pub section: String,
}

/// Step 3: the headings whose name is `word` (case aside). A heading whose
/// whole name is the word beats one where only a code span in it is; what
/// is left is every match of the best kind.
pub(super) fn heading_matches(docs: &Docs, word: &str) -> Vec<HeadingMatch> {
    let word = word.trim().to_lowercase();
    if word.is_empty() {
        return Vec::new();
    }
    // 0: the whole name; 1: a code span the heading opens with; 2: any
    // other code span.
    let mut tiers: [Vec<HeadingMatch>; 3] = Default::default();
    for (path, text) in docs {
        for h in headings(text) {
            let (full, spans) = heading_keys(h.text);
            let tier = if full == word {
                0
            } else if spans.first() == Some(&word) && h.text.starts_with('`') {
                1
            } else if spans.contains(&word) {
                2
            } else {
                continue;
            };
            let bucket = &mut tiers[tier];
            bucket.push(HeadingMatch {
                topic: topic_of(path),
                path,
                anchor: h.anchor.clone(),
                title: plain(h.text),
                section: section(text, &h),
            });
        }
    }
    tiers.into_iter().find(|t| !t.is_empty()).unwrap_or_default()
}

/// Step 4: everything whose topic name, title or heading contains `word`,
/// as (`petal help …` argument, description), best first: topics, then
/// headings. At most `limit`.
pub(super) fn search(docs: &Docs, word: &str, limit: usize) -> Vec<(String, String)> {
    let word = word.trim().to_lowercase();
    if word.chars().count() < 2 {
        return Vec::new();
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen = BTreeSet::new();
    for t in topics(docs) {
        let title = t.title();
        if (t.name.to_lowercase().contains(&word) || title.to_lowercase().contains(&word))
            && seen.insert(t.name.clone())
        {
            out.push((t.name.clone(), title));
        }
    }
    for (path, text) in docs {
        let topic = topic_of(path);
        for h in headings(text).into_iter().filter(|h| h.level > 1) {
            let title = plain(h.text);
            if title.to_lowercase().contains(&word) {
                let ask = format!("{topic}#{}", h.anchor);
                if seen.insert(ask.clone()) {
                    out.push((ask, title));
                }
            }
        }
    }
    out.truncate(limit);
    out
}

/// Step 5: the pages whose text uses `word` anywhere (case aside), as
/// (topic, title), most uses first. For a word no title or heading has,
/// such as `headless` (only ever written as `--host ui-headless`). At most
/// `limit`.
pub(super) fn pages_using(docs: &Docs, word: &str, limit: usize) -> Vec<(String, String)> {
    let word = word.trim().to_lowercase();
    if word.chars().count() < 3 {
        return Vec::new();
    }
    let mut hits: Vec<(usize, String, String)> = docs
        .iter()
        .filter_map(|(path, text)| {
            let n = text.to_lowercase().matches(&word).count();
            (n > 0).then(|| (n, topic_of(path), title_of(text)))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    hits.into_iter().take(limit).map(|(_, t, title)| (t, title)).collect()
}

/// The one topic a substring match on topic names points at, if there is
/// one: a single topic, or a directory and only pages inside it
/// (`language` finds `language-guide` and its pages: `language-guide`).
pub(super) fn single_topic_containing(docs: &Docs, word: &str) -> Option<String> {
    let word = word.trim().to_lowercase();
    if word.chars().count() < 3 {
        return None;
    }
    let names: Vec<String> = topics(docs)
        .into_iter()
        .map(|t| t.name)
        .filter(|n| n.to_lowercase().contains(&word))
        .collect();
    let top = names.iter().min_by_key(|n| n.len())?;
    let prefix = format!("{top}/");
    names
        .iter()
        .all(|n| n == top || n.starts_with(&prefix))
        .then(|| top.clone())
}

/// Step 5: the names near `word` by edit distance (a third of its length, at
/// least one edit), nearest first: topics, their last segments, heading
/// names, and `extra` (the commands).
pub(super) fn close_matches(docs: &Docs, word: &str, extra: &[&str]) -> Vec<String> {
    let word = word.trim().to_lowercase();
    let budget = (word.chars().count() / 3).max(1);
    let mut candidates: BTreeSet<String> = extra.iter().map(|s| s.to_string()).collect();
    for t in topics(docs) {
        if let Some(last) = t.name.rsplit('/').next() {
            candidates.insert(last.to_string());
        }
        candidates.insert(t.name);
    }
    for (_, text) in docs {
        for h in headings(text) {
            let (full, spans) = heading_keys(h.text);
            if !full.contains(' ') {
                candidates.insert(full);
            }
            candidates.extend(spans);
        }
    }
    let mut near: Vec<(usize, String)> = candidates
        .into_iter()
        .filter(|c| !c.is_empty())
        .map(|c| (crate::diagnostic::edit_distance(&word, &c.to_lowercase()), c))
        .filter(|(d, _)| *d <= budget && *d > 0)
        .collect();
    near.sort();
    near.into_iter().map(|(_, c)| c).take(5).collect()
}

// ── rendering ─────────────────────────────────────────────────────────

/// A Markdown link found in a line.
pub(super) struct Link<'a> {
    pub text: &'a str,
    pub target: &'a str,
}

/// The first `[text](target)` in `s` that is not an image, as (text before
/// it, the link, text after it).
fn next_link(s: &str) -> Option<(&str, Link<'_>, &str)> {
    let mut from = 0;
    while let Some(open) = s[from..].find('[').map(|i| i + from) {
        let close = open + s[open..].find("](")?;
        let end = close + 2 + s[close + 2..].find(')')?;
        let target = &s[close + 2..end];
        let image = open > 0 && s.as_bytes()[open - 1] == b'!';
        if image || target.contains(' ') || s[open + 1..close].contains('[') {
            from = open + 1;
            continue;
        }
        return Some((
            &s[..open],
            Link {
                text: &s[open + 1..close],
                target,
            },
            &s[end + 1..],
        ));
    }
    None
}

/// Every link in `text` outside fenced code, as (line index, link).
#[cfg(test)]
pub(super) fn links(text: &str) -> Vec<(usize, Link<'_>)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut rest = line;
        while let Some((_, link, after)) = next_link(rest) {
            out.push((i, link));
            rest = after;
        }
    }
    out
}

/// Whether a link target points at another document by relative path (not
/// a URL, not `mailto:`).
pub(super) fn is_relative(target: &str) -> bool {
    !(target.contains("://") || target.starts_with("mailto:") || target.starts_with('/'))
}

/// Where a relative link from page `page_path` goes: the path it names,
/// relative to the docs root, and its fragment. `None` when the path climbs
/// out of the docs root. A bare `#frag` names the page itself.
pub(super) fn resolve_link(page_path: &str, target: &str) -> Option<(String, Option<String>)> {
    let (path, frag) = match target.split_once('#') {
        Some((p, f)) => (p, Some(f.to_string())),
        None => (target, None),
    };
    if path.is_empty() {
        return Some((page_path.to_string(), frag));
    }
    let mut parts: Vec<&str> = page_path.split('/').collect();
    parts.pop();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    let mut joined = parts.join("/");
    if path.ends_with('/') {
        joined.push_str("/index.md");
    }
    Some((joined, frag))
}

/// The `petal help` argument for a resolved link, when it lands on an
/// embedded page (or a directory topic).
fn link_topic(docs: &Docs, path: &str, frag: Option<&str>) -> Option<String> {
    let topic = topic_of(path);
    let exists =
        docs.iter().any(|(p, _)| *p == path) || find_topic(docs, &topic).is_some();
    if !exists {
        return None;
    }
    Some(match frag {
        Some(f) if !f.is_empty() => format!("{topic}#{f}"),
        _ => topic,
    })
}

/// A page as printed: no Markdown comment lines (`[//]: # "…"`), and each
/// relative link to an embedded page as its text and the command that
/// opens it: `Maps (petal help language-guide/maps)`. A relative link that
/// leads elsewhere keeps its path in parentheses.
pub(super) fn render(docs: &Docs, page_path: &str, text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            out.push(line.to_string());
            continue;
        }
        if in_fence {
            out.push(line.to_string());
            continue;
        }
        if line.starts_with("[//]: #") {
            continue;
        }
        out.push(render_line(docs, page_path, line));
    }
    out.join("\n").trim().to_string()
}

fn render_line(docs: &Docs, page_path: &str, line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some((before, link, after)) = next_link(rest) {
        out.push_str(before);
        let resolved = is_relative(link.target)
            .then(|| resolve_link(page_path, link.target))
            .flatten();
        match resolved.and_then(|(p, f)| link_topic(docs, &p, f.as_deref())) {
            Some(ask) => out.push_str(&format!("{} (petal help {})", link.text, super::topic_to_ask(&ask))),
            None if is_relative(link.target) => {
                out.push_str(&format!("{} ({})", link.text, link.target))
            }
            None => out.push_str(&format!("[{}]({})", link.text, link.target)),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `petal help <topic> --toc`: a page's headings, or a directory's pages,
/// one `petal help …` per line.
pub(super) fn toc(docs: &Docs, topic: &Topic) -> String {
    let mut out = Vec::new();
    if topic.is_dir(docs) {
        out.push(format!("{} — pages:", topic.name));
        for c in children(docs, &topic.name) {
            out.push(format!("   petal help {:<34} {}", super::topic_to_ask(&c.name), c.title()));
        }
    }
    if let Some((_, text)) = topic.doc {
        let hs: Vec<Heading> = headings(text).into_iter().filter(|h| h.level > 1).collect();
        if !hs.is_empty() {
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push(format!("{} — sections:", topic.name));
            for h in hs {
                let indent = "  ".repeat(h.level - 2);
                let title = plain(h.text);
                let ask = super::topic_to_ask(&format!("{}#{}", topic.name, h.anchor));
                out.push(format!("   {indent}petal help {ask}   {title}"));
            }
        }
    }
    if out.is_empty() {
        out.push(format!("{} has no sections.", topic.name));
    }
    out.join("\n")
}

/// A directory topic with no `index.md`: its title and pages.
pub(super) fn synthesized_index(docs: &Docs, topic: &Topic) -> String {
    let mut out = format!("# {}\n\nPages:\n\n", topic.name);
    for c in children(docs, &topic.name) {
        out.push_str(&format!("- {} (petal help {})\n", c.title(), super::topic_to_ask(&c.name)));
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCS: &Docs = &[
        (
            "language-guide/index.md",
            "# Petal Language Guide\n\nThe language.\n\n- [Maps](maps.md): maps\n- [Strings](strings.md)\n",
        ),
        (
            "language-guide/maps.md",
            "# Maps\n\nA map.\n\n## Reading a map\n\nUse `get`.\n\n```petal\n# not a heading\nlet m = {}\n```\n\n### `get` and `has`\n\nget body\n\n## Writing\n\nSee [split](../builtins/strings.md#split) and [Top](#reading-a-map) and [web](https://x.org).\n",
        ),
        ("language-guide/strings.md", "# Strings\n\n## Escapes\n\nBackslashes.\n"),
        (
            "builtins/strings.md",
            "[//]: # \"GENERATED\"\n# Strings reference\n\n## `split`\n\nSplits.\n\n## `join(list, sep)`\n\nJoins.\n",
        ),
        ("start-here.md", "# Writing Petal\n\nBegin.\n\nSee [the guide](language-guide/index.md) and [dir](syntax/).\n"),
        ("syntax/var.md", "# var\n\nMutable.\n\nSee [out](../../CLI.md).\n"),
        ("modules.md", "# Modules and packages\n\nImports.\n"),
    ];

    fn one(w: &str) -> TopicMatch {
        resolve_topic(DOCS, w)
    }

    #[test]
    fn topics_are_paths_without_md_and_index() {
        assert_eq!(topic_of("a/b.md"), "a/b");
        assert_eq!(topic_of("a/index.md"), "a");
        assert_eq!(topic_of("a/b/index.md"), "a/b");
        let names: Vec<String> = topics(DOCS).into_iter().map(|t| t.name).collect();
        // `syntax` has no index.md: it is a topic all the same.
        assert!(names.contains(&"syntax".to_string()), "{names:?}");
        assert!(names.contains(&"builtins".to_string()), "{names:?}");
        let top: Vec<String> = top_level(DOCS).into_iter().map(|t| t.name).collect();
        assert_eq!(top, ["start-here", "language-guide", "syntax", "builtins", "modules"]);
        assert_eq!(find_topic(DOCS, "language-guide").unwrap().title(), "Petal Language Guide");
    }

    #[test]
    fn an_exact_topic_or_a_file_name_or_an_alias() {
        assert_eq!(one("language-guide/maps"), TopicMatch::One("language-guide/maps".into()));
        assert_eq!(one("language-guide/maps.md"), TopicMatch::One("language-guide/maps".into()));
        assert_eq!(one("LANGUAGE-GUIDE"), TopicMatch::One("language-guide".into()));
        assert_eq!(one("language-guide.md"), TopicMatch::One("language-guide".into()));
        assert_eq!(one("language-guide/index.md"), TopicMatch::One("language-guide".into()));
        assert_eq!(one("docs/standard-docs/start-here.md"), TopicMatch::One("start-here".into()));
        assert_eq!(one("packages.md"), TopicMatch::One("modules".into()));
        assert_eq!(one("packages"), TopicMatch::One("modules".into()));
    }

    #[test]
    fn a_last_segment_finds_its_page() {
        assert_eq!(one("maps"), TopicMatch::One("language-guide/maps".into()));
        assert_eq!(one("var"), TopicMatch::One("syntax/var".into()));
        assert_eq!(
            one("strings"),
            TopicMatch::Several(vec!["builtins/strings".into(), "language-guide/strings".into()])
        );
        assert_eq!(one("guide/maps"), TopicMatch::None);
        assert_eq!(one("nothing"), TopicMatch::None);
    }

    #[test]
    fn headings_skip_code_and_answer_to_their_names() {
        let maps = DOCS[1].1;
        let hs: Vec<&str> = headings(maps).iter().map(|h| h.text).collect();
        assert_eq!(hs, ["Maps", "Reading a map", "`get` and `has`", "Writing"]);
        assert_eq!(heading_keys("`join(list, sep)`"), ("join".to_string(), vec!["join".to_string()]));
        assert_eq!(
            heading_keys("`var` and `set`"),
            ("var and set".to_string(), vec!["var".to_string(), "set".to_string()])
        );
        assert_eq!(heading_keys("Settings: `tunable(…)` — a knob").1, ["tunable"]);
        assert_eq!(slug("`core/basics`"), "corebasics");
        assert_eq!(slug("Reading a map"), "reading-a-map");
        // A repeated heading's anchor gets a number, as GitHub's does.
        let twice = "# T\n\n## `map`\n\n## `map`\n";
        let anchors: Vec<String> = headings(twice).into_iter().map(|h| h.anchor).collect();
        assert_eq!(anchors, ["t", "map", "map-1"]);
        assert_eq!(find_fragment(twice, "map-1").unwrap().line, 4);
    }

    #[test]
    fn a_heading_prints_its_section() {
        let found = heading_matches(DOCS, "split");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].topic, "builtins/strings");
        assert_eq!(found[0].section, "## `split`\n\nSplits.");
        let join = heading_matches(DOCS, "JOIN");
        assert_eq!(join[0].section, "## `join(list, sep)`\n\nJoins.");
        // A section runs to the next heading of its level or higher, past
        // deeper ones and past `#` lines in code.
        let reading = heading_matches(DOCS, "reading a map");
        assert!(reading[0].section.contains("# not a heading"));
        assert!(reading[0].section.contains("get body"));
        assert!(!reading[0].section.contains("Writing"));
        // `get` is only a code span in its heading: still found.
        assert_eq!(heading_matches(DOCS, "has")[0].anchor, "get-and-has");
        assert!(heading_matches(DOCS, "nothing").is_empty());
        // A fragment by anchor or by name.
        let h = find_fragment(DOCS[1].1, "reading-a-map").unwrap();
        assert_eq!(h.text, "Reading a map");
        assert_eq!(find_fragment(DOCS[3].1, "join").unwrap().text, "`join(list, sep)`");
    }

    #[test]
    fn several_equal_headings_are_all_returned() {
        let docs: &Docs = &[
            ("a.md", "# A\n\n## `map`\n\nin a\n"),
            ("b.md", "# B\n\n## `map`\n\nin b\n\n## `map` and `filter`\n"),
        ];
        let found = heading_matches(docs, "map");
        assert_eq!(found.len(), 2, "the whole-name matches beat the span match");
        assert_eq!(heading_matches(docs, "filter").len(), 1);
        // A heading that opens with the name beats one that mentions it.
        let docs: &Docs = &[
            ("a.md", "# A\n\n## `var` and `set`\n"),
            ("b.md", "# B\n\n## An exported `var` is read-only\n"),
        ];
        let found = heading_matches(docs, "var");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].topic, "a");
    }

    #[test]
    fn search_lists_topics_titles_and_headings() {
        let hits = search(DOCS, "escape", 40);
        assert_eq!(hits, [("language-guide/strings#escapes".to_string(), "Escapes".to_string())]);
        let hits: Vec<String> = search(DOCS, "string", 40).into_iter().map(|h| h.0).collect();
        assert_eq!(hits, ["builtins/strings", "language-guide/strings"]);
        assert!(search(DOCS, "s", 40).is_empty(), "a single letter lists nothing");
        assert_eq!(single_topic_containing(DOCS, "language"), Some("language-guide".into()));
        assert_eq!(single_topic_containing(DOCS, "start"), Some("start-here".into()));
        assert_eq!(single_topic_containing(DOCS, "strings"), None);
    }

    #[test]
    fn pages_using_a_word_in_their_text() {
        assert!(search(DOCS, "backslash", 40).is_empty(), "no title or heading has it");
        let hits = pages_using(DOCS, "backslash", 40);
        assert_eq!(hits, [("language-guide/strings".to_string(), "Strings".to_string())]);
        let hits: Vec<String> = pages_using(DOCS, "map", 40).into_iter().map(|h| h.0).collect();
        assert_eq!(hits[0], "language-guide/maps", "most uses first");
        assert!(pages_using(DOCS, "zzzzzz", 40).is_empty());
        assert!(pages_using(DOCS, "m", 40).is_empty(), "too short to search text");
    }

    #[test]
    fn close_spellings_are_suggested() {
        assert_eq!(close_matches(DOCS, "splt", &["run"]), ["split"]);
        assert_eq!(close_matches(DOCS, "rn", &["run"]), ["run"]);
        assert!(close_matches(DOCS, "zzzzzz", &[]).is_empty());
    }

    #[test]
    fn links_render_as_help_commands() {
        let page = render(DOCS, "language-guide/maps.md", DOCS[1].1);
        assert!(page.contains("See split (petal help builtins/strings#split)"), "{page}");
        assert!(page.contains("Top (petal help language-guide/maps#reading-a-map)"), "{page}");
        assert!(page.contains("[web](https://x.org)"), "{page}");
        assert!(page.contains("# not a heading"), "code is left alone");
        let index = render(DOCS, "language-guide/index.md", DOCS[0].1);
        assert!(index.contains("- Maps (petal help language-guide/maps): maps"), "{index}");
        let start = render(DOCS, "start-here.md", DOCS[4].1);
        assert!(start.contains("the guide (petal help language-guide)"), "{start}");
        assert!(start.contains("dir (petal help syntax)"), "{start}");
        // A link out of the docs keeps its path.
        let var = render(DOCS, "syntax/var.md", DOCS[5].1);
        assert!(var.contains("out (../../CLI.md)"), "{var}");
        // Markdown comments go.
        let generated = render(DOCS, "builtins/strings.md", DOCS[3].1);
        assert!(generated.starts_with("# Strings reference"), "{generated}");
        assert_eq!(resolve_link("a/b.md", "../../x.md"), None);
        assert_eq!(resolve_link("a/b.md", "../c.md#f"), Some(("c.md".into(), Some("f".into()))));
    }

    #[test]
    fn toc_lists_headings_or_pages() {
        let t = toc(DOCS, &find_topic(DOCS, "language-guide/maps").unwrap());
        assert!(t.contains("petal help language-guide/maps#reading-a-map"), "{t}");
        assert!(t.contains("  petal help language-guide/maps#get-and-has"), "{t}");
        let d = toc(DOCS, &find_topic(DOCS, "language-guide").unwrap());
        assert!(d.contains("petal help language-guide/maps"), "{d}");
        assert!(d.contains("petal help language-guide/strings"), "{d}");
        let s = synthesized_index(DOCS, &find_topic(DOCS, "syntax").unwrap());
        assert!(s.contains("- var (petal help syntax/var)"), "{s}");
    }
}
