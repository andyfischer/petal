//! A three-way merge of lists of records matched by their `id`.
//!
//! Content files hold the things placed in a world as lists of records, one per line:
//!
//! ```text
//! let PROPS = [                                  "brains": [
//!   {id: "prop.fire", look: "fire", ...},          {"id": "brain.crawler", ...},
//!   {id: "prop.tent_1", look: "tent", ...}         {"id": "brain.darter", ...}
//! ]                                              ]
//! ```
//!
//! Two people each adding a record at the end, or each moving one of two neighbouring
//! records, change neighbouring lines, so a line merge refuses. Here each such list
//! is merged record by record, matched by `id`: a record one side added is kept
//! (after the record it followed on that side), one side's change to a record is
//! taken, and only the same record changed differently on both sides conflicts.
//!
//! The text knows no grammar beyond brackets, strings and comments, so it serves
//! Petal source and JSON alike. A list is "keyed" when every element is a `{...}`
//! record with an `id` (or `"id"`) string field at its top level and the ids are
//! unique. Each keyed list is found by its label, the name or key just before its
//! `[` (`PROPS`, `"brains"`); the lists' labels must be unique within the file. The
//! text outside the keyed lists (the skeleton) is merged by lines, with each list
//! replaced by a placeholder line. Anything this cannot read with confidence (a
//! label used twice, a list keyed on one side only, unbalanced brackets) declines,
//! and the caller's line merge's answer stands.

use std::collections::{HashMap, HashSet};

/// The outcome of [`merge`].
#[derive(Debug, PartialEq, Eq)]
pub enum Keyed {
    Merged(String),
    /// Records both sides changed differently: why, naming them.
    Conflict(String),
    /// Not a file this merge can read (no keyed lists, or not with confidence).
    Declined,
}

/// Comments: `#` and `//` to the end of the line in Petal source; none in JSON.
fn comments(path: &str) -> bool {
    !path.ends_with(".json")
}

/// One keyed list in a text.
struct List {
    label: String,
    /// Byte offsets of `[` and of the matching `]`.
    open: usize,
    close: usize,
}

/// One element of a list: its text (with the whitespace and comments before it,
/// never the comma after it) and its id.
#[derive(Clone)]
struct Element {
    id: String,
    text: String,
}

/// A list's insides: its elements, whether a comma follows the last one, and the
/// text between the last element (or its comma) and the `]`.
struct Body {
    elements: Vec<Element>,
    trailing_comma: bool,
    tail: String,
}

/// Skips a string literal starting at `i` (a quote); returns the offset after it.
fn skip_string(b: &[u8], i: usize) -> usize {
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == q => return j + 1,
            _ => j += 1,
        }
    }
    b.len()
}

/// Skips a comment starting at `i`, if one starts there.
fn comment_end(b: &[u8], i: usize, comments: bool) -> Option<usize> {
    if !comments {
        return None;
    }
    let starts = b[i] == b'#' || (b[i] == b'/' && b.get(i + 1) == Some(&b'/'));
    if !starts {
        return None;
    }
    let mut j = i;
    while j < b.len() && b[j] != b'\n' {
        j += 1;
    }
    Some(j)
}

/// The offset of the bracket closing the one at `open`, or None when unbalanced.
fn matching(b: &[u8], open: usize, comments: bool) -> Option<usize> {
    let mut depth = 0i32;
    let mut i = open;
    while i < b.len() {
        if let Some(e) = comment_end(b, i, comments) {
            i = e;
            continue;
        }
        match b[i] {
            b'"' | b'\'' => {
                i = skip_string(b, i);
                continue;
            }
            b'[' | b'{' | b'(' => depth += 1,
            b']' | b'}' | b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                if depth < 0 {
                    return None;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The label of the list whose `[` is at `open`: the name or quoted key before
/// it, past whitespace and one `=` or `:`.
fn label(text: &str, open: usize) -> Option<String> {
    let before = text[..open].trim_end();
    let before = before
        .strip_suffix('=')
        .or_else(|| before.strip_suffix(':'))?
        .trim_end();
    if let Some(q) = before.strip_suffix('"') {
        let start = q.rfind('"')?;
        return Some(format!("\"{}\"", &q[start + 1..]));
    }
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()?
        .0;
    Some(before[start..].to_string())
}

/// Splits the text between `[` and `]` at its top-level commas.
fn split(inner: &str, comments: bool) -> Option<Vec<String>> {
    let b = inner.as_bytes();
    let mut parts = Vec::new();
    let (mut depth, mut start, mut i) = (0i32, 0usize, 0usize);
    while i < b.len() {
        if let Some(e) = comment_end(b, i, comments) {
            i = e;
            continue;
        }
        match b[i] {
            b'"' | b'\'' => {
                i = skip_string(b, i);
                continue;
            }
            b'[' | b'{' | b'(' => depth += 1,
            b']' | b'}' | b')' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(inner[start..i].to_string());
                start = i + 1;
            }
            _ => {}
        }
        if depth < 0 {
            return None;
        }
        i += 1;
    }
    parts.push(inner[start..].to_string());
    Some(parts)
}

/// Whether `s` holds nothing but whitespace and comments.
fn blank(s: &str, comments: bool) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if let Some(e) = comment_end(b, i, comments) {
            i = e;
        } else if b[i].is_ascii_whitespace() {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

/// The id of a record: the string after `id:` or `"id":` at the record's top level.
fn record_id(element: &str, comments: bool) -> Option<String> {
    let b = element.as_bytes();
    // The record's `{`, past whitespace and comments.
    let mut i = 0;
    while i < b.len() {
        if let Some(e) = comment_end(b, i, comments) {
            i = e;
        } else if b[i].is_ascii_whitespace() {
            i += 1;
        } else {
            break;
        }
    }
    if b.get(i) != Some(&b'{') {
        return None;
    }
    let close = matching(b, i, comments)?;
    if !element[close + 1..].trim().is_empty() {
        return None;
    }
    let mut depth = 0i32;
    let mut j = i;
    while j < close {
        if let Some(e) = comment_end(b, j, comments) {
            j = e;
            continue;
        }
        match b[j] {
            b'"' | b'\'' => {
                let end = skip_string(b, j);
                if depth == 1 && &element[j..end] == "\"id\"" {
                    return value_after(element, end);
                }
                j = end;
                continue;
            }
            b'[' | b'{' | b'(' => depth += 1,
            b']' | b'}' | b')' => depth -= 1,
            _ if depth == 1
                && element[j..].starts_with("id")
                && !element[..j].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                && element[j + 2..].trim_start().starts_with(':') =>
            {
                return value_after(element, j + 2);
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The string literal after the `:` that follows offset `at`.
fn value_after(s: &str, at: usize) -> Option<String> {
    let rest = s[at..].trim_start().strip_prefix(':')?.trim_start();
    let q = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let end = rest[1..].find(q)?;
    Some(rest[1..1 + end].to_string())
}

/// A list's insides as elements, or None when it is not a keyed list.
fn body(inner: &str, comments: bool) -> Option<Body> {
    let mut parts = split(inner, comments)?;
    let mut trailing_comma = false;
    let mut tail = String::new();
    if parts.len() > 1 && blank(parts.last().unwrap(), comments) {
        trailing_comma = true;
        tail = parts.pop().unwrap();
    }
    let mut elements = Vec::new();
    let mut seen = HashSet::new();
    for (n, p) in parts.iter().enumerate() {
        let mut text = p.clone();
        if n + 1 == parts.len() && !trailing_comma {
            // The whitespace and comments after the last element are the tail.
            let keep = text.trim_end().len();
            let end = text[..keep].rfind('}').map_or(keep, |c| c + 1);
            tail = text[end..].to_string();
            text.truncate(end);
        }
        let id = record_id(&text, comments)?;
        if !seen.insert(id.clone()) {
            return None;
        }
        elements.push(Element { id, text });
    }
    if elements.is_empty() {
        return None;
    }
    Some(Body {
        elements,
        trailing_comma,
        tail,
    })
}

/// The keyed lists of a text, outermost only, or None when a label repeats.
fn lists(text: &str, comments: bool) -> Option<Vec<List>> {
    let b = text.as_bytes();
    let mut out: Vec<List> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if let Some(e) = comment_end(b, i, comments) {
            i = e;
            continue;
        }
        match b[i] {
            b'"' | b'\'' => {
                i = skip_string(b, i);
                continue;
            }
            b'[' => {
                let close = matching(b, i, comments)?;
                if let Some(l) = label(text, i)
                    && body(&text[i + 1..close], comments).is_some()
                {
                    if out.iter().any(|o| o.label == l) {
                        return None;
                    }
                    out.push(List {
                        label: l,
                        open: i,
                        close,
                    });
                    i = close + 1;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    Some(out)
}

/// The text with each keyed list's insides replaced by a placeholder line, and
/// the insides by label.
fn skeleton(text: &str, lists: &[List]) -> (String, HashMap<String, String>) {
    let mut out = String::new();
    let mut insides = HashMap::new();
    let mut at = 0;
    for l in lists {
        out.push_str(&text[at..=l.open]);
        out.push_str(&format!("\n\u{1}keyed {}\u{1}\n", l.label));
        insides.insert(l.label.clone(), text[l.open + 1..l.close].to_string());
        at = l.close;
    }
    out.push_str(&text[at..]);
    (out, insides)
}

/// Merges one list's records. `ours` is the primary order.
fn merge_list(label: &str, base: &Body, ours: &Body, theirs: &Body) -> Result<Body, Vec<String>> {
    let index = |b: &Body| -> HashMap<String, usize> {
        b.elements.iter().enumerate().map(|(i, e)| (e.id.clone(), i)).collect()
    };
    let (bi, oi, ti) = (index(base), index(ours), index(theirs));
    let text = |b: &Body, m: &HashMap<String, usize>, id: &str| m.get(id).map(|&i| b.elements[i].text.clone());
    // Two texts of one record are the same when they differ only in the whitespace before them.
    let same = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(x), Some(y)) => x.trim() == y.trim(),
        (None, None) => true,
        _ => false,
    };
    let mut conflicts = Vec::new();
    let mut merged = |id: &str| -> Option<String> {
        let (bv, ov, tv) = (text(base, &bi, id), text(ours, &oi, id), text(theirs, &ti, id));
        if same(&ov, &tv) || same(&tv, &bv) {
            return ov;
        }
        if same(&ov, &bv) {
            return tv;
        }
        conflicts.push(format!(
            "{label}: {id}: {}",
            match (&bv, &ov, &tv) {
                (None, _, _) => "both sides added it, differently",
                (_, None, _) => "one side removed it, the other changed it",
                (_, _, None) => "one side removed it, the other changed it",
                _ => "both sides changed it, differently",
            }
        ));
        None
    };
    // Their additions go after the record they followed there.
    let mut after: HashMap<Option<String>, Vec<String>> = HashMap::new();
    let mut prev: Option<String> = None;
    for e in &theirs.elements {
        if !oi.contains_key(&e.id) && !bi.contains_key(&e.id) {
            after.entry(prev.clone()).or_default().push(e.id.clone());
        } else if oi.contains_key(&e.id) {
            prev = Some(e.id.clone());
        }
    }
    // Both sides' additions at one place come out ours first: theirs wait until
    // the next record the base had.
    let mut ids: Vec<String> = Vec::new();
    let mut pending: Vec<String> = after.remove(&None).unwrap_or_default();
    for e in &ours.elements {
        if bi.contains_key(&e.id) {
            ids.append(&mut pending);
        }
        ids.push(e.id.clone());
        pending.extend(after.remove(&Some(e.id.clone())).unwrap_or_default());
    }
    ids.append(&mut pending);
    // Records ours removed that theirs kept: gone, unless theirs changed them.
    for e in &theirs.elements {
        if !oi.contains_key(&e.id) && bi.contains_key(&e.id) {
            let _ = merged(&e.id);
        }
    }
    let mut elements = Vec::new();
    for id in ids {
        if let Some(t) = merged(&id) {
            elements.push(Element { id, text: t });
        }
    }
    if !conflicts.is_empty() {
        return Err(conflicts);
    }
    // A record moved to the front loses the line break a later record had.
    if let (Some(first), Some(model)) = (elements.first().cloned(), ours.elements.first()) {
        let lead = |s: &str| s.len() - s.trim_start().len();
        if lead(&first.text) == 0 && lead(&model.text) > 0 {
            elements[0].text = format!("{}{}", &model.text[..lead(&model.text)], first.text);
        }
    }
    Ok(Body {
        elements,
        trailing_comma: ours.trailing_comma,
        tail: ours.tail.clone(),
    })
}

fn render(b: &Body) -> String {
    let mut s = b
        .elements
        .iter()
        .map(|e| e.text.as_str())
        .collect::<Vec<_>>()
        .join(",");
    if b.trailing_comma {
        s.push(',');
    }
    s.push_str(&b.tail);
    s
}

/// Merges `ours` and `theirs`, two edits of `base`, record by record in each keyed
/// list and by lines elsewhere. See the module docs.
pub fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Keyed {
    let c = comments(path);
    let (Some(bl), Some(ol), Some(tl)) = (lists(base, c), lists(ours, c), lists(theirs, c)) else {
        return Keyed::Declined;
    };
    if bl.is_empty() {
        return Keyed::Declined;
    }
    let labels = |v: &[List]| v.iter().map(|l| l.label.clone()).collect::<Vec<_>>();
    if labels(&bl) != labels(&ol) || labels(&bl) != labels(&tl) {
        return Keyed::Declined;
    }
    let (bs, bin) = skeleton(base, &bl);
    let (os, oin) = skeleton(ours, &ol);
    let (ts, tin) = skeleton(theirs, &tl);
    let Ok(mut out) = diffy::merge(&bs, &os, &ts) else {
        return Keyed::Declined;
    };
    let mut conflicts = Vec::new();
    for l in &bl {
        let parse = |m: &HashMap<String, String>| body(&m[&l.label], c);
        let (Some(b), Some(o), Some(t)) = (parse(&bin), parse(&oin), parse(&tin)) else {
            return Keyed::Declined;
        };
        match merge_list(&l.label, &b, &o, &t) {
            Ok(m) => {
                let mark = format!("\n\u{1}keyed {}\u{1}\n", l.label);
                if out.matches(&mark).count() != 1 {
                    return Keyed::Declined;
                }
                out = out.replacen(&mark, &render(&m), 1);
            }
            Err(mut c) => conflicts.append(&mut c),
        }
    }
    if !conflicts.is_empty() {
        return Keyed::Conflict(conflicts.join("; "));
    }
    if out.contains('\u{1}') {
        return Keyed::Declined;
    }
    Keyed::Merged(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PTL: &str = "import world

# The camp's things.
let PROPS = [
  {id: \"prop.fire\", look: \"fire\", at: vec3(1.0, 0.0, 2.0)},
  {id: \"prop.tent_1\", look: \"tent\", at: vec3(3.0, 0.0, 4.0)},
  {id: \"prop.tent_2\", look: \"tent\", at: vec3(5.0, 0.0, 6.0)}
]

let NPCS = [
  {id: \"ama\", name: \"Captain Ama\", at: vec3(0.0, 0.0, 0.0)}
]
";

    fn add(text: &str, after: &str, line: &str) -> String {
        text.replacen(after, &format!("{after},\n  {line}"), 1)
    }

    #[test]
    fn records_added_at_the_end_on_both_sides_are_both_kept() {
        let last = "{id: \"prop.tent_2\", look: \"tent\", at: vec3(5.0, 0.0, 6.0)}";
        let ours = add(PTL, last, "{id: \"prop.a\", look: \"crate\"}");
        let theirs = add(PTL, last, "{id: \"prop.b\", look: \"crate\"}");
        let Keyed::Merged(m) = merge("main.ptl", PTL, &ours, &theirs) else { panic!() };
        let expected = add(&add(PTL, last, "{id: \"prop.a\", look: \"crate\"}"), "{id: \"prop.a\", look: \"crate\"}", "{id: \"prop.b\", look: \"crate\"}");
        assert_eq!(m, expected);
    }

    #[test]
    fn neighbouring_records_changed_on_each_side_merge() {
        let ours = PTL.replace("vec3(3.0, 0.0, 4.0)", "vec3(3.5, 0.0, 4.0)");
        let theirs = PTL.replace("vec3(5.0, 0.0, 6.0)", "vec3(5.0, 0.0, 6.5)");
        let Keyed::Merged(m) = merge("main.ptl", PTL, &ours, &theirs) else { panic!() };
        assert_eq!(m, PTL.replace("vec3(3.0, 0.0, 4.0)", "vec3(3.5, 0.0, 4.0)").replace("vec3(5.0, 0.0, 6.0)", "vec3(5.0, 0.0, 6.5)"));
    }

    #[test]
    fn one_record_changed_differently_on_both_sides_conflicts_naming_it() {
        let ours = PTL.replace("vec3(3.0, 0.0, 4.0)", "vec3(3.5, 0.0, 4.0)");
        let theirs = PTL.replace("vec3(3.0, 0.0, 4.0)", "vec3(9.0, 0.0, 4.0)");
        assert_eq!(
            merge("main.ptl", PTL, &ours, &theirs),
            Keyed::Conflict("PROPS: prop.tent_1: both sides changed it, differently".into())
        );
    }

    #[test]
    fn a_removal_and_an_addition_merge_and_removed_changed_conflicts() {
        let tent1 = "\n  {id: \"prop.tent_1\", look: \"tent\", at: vec3(3.0, 0.0, 4.0)},";
        let ours = PTL.replace(tent1, "");
        let theirs = add(PTL, "{id: \"ama\", name: \"Captain Ama\", at: vec3(0.0, 0.0, 0.0)}", "{id: \"bel\", name: \"Bel\"}");
        let Keyed::Merged(m) = merge("main.ptl", PTL, &ours, &theirs) else { panic!() };
        assert!(!m.contains("prop.tent_1") && m.contains("\"bel\""), "{m}");
        let theirs = PTL.replace("vec3(3.0, 0.0, 4.0)", "vec3(3.5, 0.0, 4.0)");
        assert!(matches!(merge("main.ptl", PTL, &ours, &theirs), Keyed::Conflict(_)));
    }

    #[test]
    fn json_lists_merge_by_their_id_key() {
        let base = "{\n  \"brains\": [\n    {\"id\": \"brain.a\", \"leash\": 28},\n    {\"id\": \"brain.b\", \"leash\": 32}\n  ]\n}\n";
        let ours = base.replace("{\"id\": \"brain.b\", \"leash\": 32}", "{\"id\": \"brain.b\", \"leash\": 32},\n    {\"id\": \"brain.c\", \"leash\": 1}");
        let theirs = base.replace("{\"id\": \"brain.b\", \"leash\": 32}", "{\"id\": \"brain.b\", \"leash\": 32},\n    {\"id\": \"brain.d\", \"leash\": 2}");
        let Keyed::Merged(m) = merge("beasts.json", base, &ours, &theirs) else { panic!() };
        assert_eq!(m, "{\n  \"brains\": [\n    {\"id\": \"brain.a\", \"leash\": 28},\n    {\"id\": \"brain.b\", \"leash\": 32},\n    {\"id\": \"brain.c\", \"leash\": 1},\n    {\"id\": \"brain.d\", \"leash\": 2}\n  ]\n}\n");
    }

    #[test]
    fn what_it_cannot_read_with_confidence_it_declines() {
        // No keyed list.
        assert_eq!(merge("a.ptl", "let X = [1, 2]\n", "let X = [1, 3]\n", "let X = [0, 2]\n"), Keyed::Declined);
        // A record without an id.
        let base = "let P = [\n  {id: \"a\"},\n  {name: \"b\"}\n]\n";
        assert_eq!(merge("a.ptl", base, &base.replace("\"a\"}", "\"a\", x: 1}"), &base.replace("\"b\"", "\"c\"")), Keyed::Declined);
        // An id inside a string or a comment is not an id.
        assert_eq!(record_id("{name: \"id: 'x'\"}", true), None);
        assert_eq!(record_id("{# id: \"x\"\n name: 1}", true), None);
        assert_eq!(record_id("{kid: \"x\"}", true), None);
    }

    #[test]
    fn a_trailing_comma_and_one_line_lists_keep_their_shape() {
        let base = "let P = [{id: \"a\"}, {id: \"b\"},]\n";
        let ours = "let P = [{id: \"a\", x: 1}, {id: \"b\"},]\n";
        let theirs = "let P = [{id: \"a\"}, {id: \"b\", y: 2},]\n";
        assert_eq!(merge("a.ptl", base, ours, theirs), Keyed::Merged("let P = [{id: \"a\", x: 1}, {id: \"b\", y: 2},]\n".into()));
    }
}
