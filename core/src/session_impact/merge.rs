//! A three-way merge of Petal source at the granularity of top-level
//! declarations.
//!
//! A line merge fails when both sides touched neighbouring lines, which is
//! what two people adding a function each at the end of a file do. Here a
//! file is cut into its top-level statements — each with the comments and
//! blank lines before it — and the statements are paired across base, ours
//! and theirs by what they declare (kind and name; an unnamed statement by
//! its text). Each pair merges on its own: a side that left a declaration
//! as the base had it takes the other side's version, both sides making the
//! same change is that change, and both changing it differently is a
//! conflict. Declarations one side added go where that side put them,
//! after the declaration they followed.
//!
//! A conflict, or a text that does not parse, is an `Err`: the caller (a
//! session's commit, rebase or merge, `core-sdk/petal-session`) then tries
//! a line merge, which may still resolve two edits inside one function.
//! Nothing here writes conflict markers.

use std::collections::HashMap;

use crate::source_diff::{ConstructKind, top_level_constructs};
use crate::source_map::FileId;

use super::text::kind_label;

/// Why [`merge3`] did not produce a merged text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflicts {
    /// Declarations both sides changed differently.
    pub conflicts: Vec<MergeConflict>,
    /// When the merge could not be attempted at all (a side does not parse,
    /// the sides reordered declarations differently), why.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeConflict {
    /// What the declaration is: `fn draw_hud`, `let SPEED`, `statement
    /// print(…)`.
    pub decl: String,
    pub reason: String,
}

impl std::fmt::Display for Conflicts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(r) = &self.reason {
            return write!(f, "{r}");
        }
        let parts: Vec<String> = self
            .conflicts
            .iter()
            .map(|c| format!("{}: {}", c.decl, c.reason))
            .collect();
        write!(f, "{}", parts.join("; "))
    }
}

impl Conflicts {
    fn because(reason: impl Into<String>) -> Conflicts {
        Conflicts {
            conflicts: Vec::new(),
            reason: Some(reason.into()),
        }
    }
}

/// One top-level statement with the text before it.
struct Chunk {
    key: String,
    /// For messages: `fn draw_hud`.
    what: String,
    text: String,
}

/// Cut `src` into chunks. The text after the last statement is a chunk of
/// its own, keyed `<eof>`.
fn chunks(src: &str, side: &str) -> Result<Vec<Chunk>, Conflicts> {
    let cons = top_level_constructs(src, FileId(0))
        .map_err(|e| Conflicts::because(format!("the {side} text does not parse: {e}")))?;
    // Spans count chars; slicing needs bytes.
    let mut byte_at: Vec<usize> = src.char_indices().map(|(b, _)| b).collect();
    byte_at.push(src.len());
    let at = |c: u32| byte_at[(c as usize).min(byte_at.len() - 1)];

    let mut out = Vec::new();
    let mut seen: HashMap<String, u32> = HashMap::new();
    let mut prev = 0usize;
    for c in &cons {
        let (start, end) = (at(c.span.start.offset), at(c.span.end.offset).max(prev));
        let body = src[start.max(prev)..end].trim().to_string();
        let mut key = match (&c.kind, &c.name) {
            (ConstructKind::Statement, _) | (_, None) => format!("stmt {body}"),
            (k, Some(n)) => format!("{} {n}", kind_label(*k)),
        };
        let what = match &c.name {
            Some(n) => format!("{} {n}", kind_label(c.kind)),
            None => {
                let first: String = body.lines().next().unwrap_or("").chars().take(40).collect();
                format!("statement {first}")
            }
        };
        let n = seen.entry(key.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            key = format!("{key}#{n}");
        }
        out.push(Chunk {
            key,
            what,
            text: src[prev..end].to_string(),
        });
        prev = end;
    }
    out.push(Chunk {
        key: "<eof>".into(),
        what: "end of file".into(),
        text: src[prev..].to_string(),
    });
    Ok(out)
}

/// Merge `ours` and `theirs`, two edits of `base`, declaration by
/// declaration. See the module docs.
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Result<String, Conflicts> {
    if ours == theirs || theirs == base {
        return Ok(ours.to_string());
    }
    if ours == base {
        return Ok(theirs.to_string());
    }
    let (b, o, t) = (chunks(base, "base")?, chunks(ours, "our")?, chunks(theirs, "their")?);
    let get = |v: &[Chunk]| -> HashMap<String, usize> { v.iter().enumerate().map(|(i, c)| (c.key.clone(), i)).collect() };
    let (bi, oi, ti) = (get(&b), get(&o), get(&t));

    // An unnamed statement is keyed by its text, so editing one reads as
    // removing it and adding another. When both sides do that, the base
    // statement is "removed by both" and each side's new version is "added",
    // and pairing by key would keep both: two different edits of one
    // `print(…)` would come out as two statements. Nothing here can tell
    // which additions replace which removal, so leave the file to the line
    // merge, which sees the edits where they are.
    let is_stmt = |k: &String| k.starts_with("stmt ");
    let rewrote_stmt = |side: &HashMap<String, usize>| {
        side.keys()
            .any(|k| is_stmt(k) && !bi.contains_key(k))
    };
    let both_dropped_a_stmt = bi
        .keys()
        .any(|k| is_stmt(k) && !oi.contains_key(k) && !ti.contains_key(k));
    if both_dropped_a_stmt && rewrote_stmt(&oi) && rewrote_stmt(&ti) {
        return Err(Conflicts::because(
            "both sides rewrote top-level statements; which edit replaces which is unclear",
        ));
    }

    // Which side's order the result follows: ours, unless only theirs
    // reordered the declarations all three have.
    let common = |v: &[Chunk]| -> Vec<String> {
        v.iter()
            .map(|c| c.key.clone())
            .filter(|k| bi.contains_key(k) && oi.contains_key(k) && ti.contains_key(k))
            .collect()
    };
    let (cb, co, ct) = (common(&b), common(&o), common(&t));
    let theirs_first = if co == cb {
        ct != cb
    } else if ct != cb && ct != co {
        return Err(Conflicts::because("both sides reordered declarations, differently"));
    } else {
        false
    };
    let (primary, secondary) = if theirs_first { (&t, &o) } else { (&o, &t) };
    let pi = if theirs_first { &ti } else { &oi };

    let mut conflicts = Vec::new();
    // The merged text of one key, or None when it is gone.
    let mut merged = |key: &str| -> Option<String> {
        let bv = bi.get(key).map(|&i| b[i].text.as_str());
        let ov = oi.get(key).map(|&i| o[i].text.as_str());
        let tv = ti.get(key).map(|&i| t[i].text.as_str());
        if ov == tv {
            return ov.map(str::to_string);
        }
        if ov == bv {
            return tv.map(str::to_string);
        }
        if tv == bv {
            return ov.map(str::to_string);
        }
        // Text before a statement that differs only in blank lines is not
        // worth a conflict when the statements themselves agree.
        if let (Some(x), Some(y)) = (ov, tv)
            && x.trim() == y.trim()
        {
            return Some(x.to_string());
        }
        let what = [&o, &t, &b]
            .iter()
            .find_map(|v| v.iter().find(|c| c.key == key).map(|c| c.what.clone()))
            .unwrap_or_else(|| key.to_string());
        conflicts.push(MergeConflict {
            decl: what,
            reason: match (bv, ov, tv) {
                (None, _, _) => "both sides added it, differently".into(),
                (_, None, _) => "our side removed it, their side changed it".into(),
                (_, _, None) => "their side removed it, our side changed it".into(),
                _ => "both sides changed it, differently".into(),
            },
        });
        None
    };

    // The primary side's keys in its order; each key the secondary side
    // added goes after the key it follows there.
    let mut after: HashMap<Option<&str>, Vec<&str>> = HashMap::new();
    let mut prev: Option<&str> = None;
    for c in secondary.iter() {
        if c.key == "<eof>" {
            continue;
        }
        if !pi.contains_key(&c.key) && !bi.contains_key(&c.key) {
            // Anchor to the nearest earlier key the primary side also has.
            after.entry(prev).or_default().push(c.key.as_str());
        } else if pi.contains_key(&c.key) {
            prev = Some(c.key.as_str());
        }
    }
    // A key the secondary side added goes after its anchor and after any
    // keys the primary side added there too: both sides' additions at one
    // place come out primary first.
    fn emit(key: &str, out: &mut String, merged: &mut dyn FnMut(&str) -> Option<String>) {
        if let Some(text) = merged(key) {
            out.push_str(&text);
        }
    }
    let mut out = String::new();
    let mut pending: Vec<&str> = after.get(&None).cloned().unwrap_or_default();
    for c in primary.iter() {
        if c.key == "<eof>" {
            continue;
        }
        if bi.contains_key(&c.key) {
            for k in pending.drain(..) {
                emit(k, &mut out, &mut merged);
            }
        }
        emit(&c.key, &mut out, &mut merged);
        pending.extend(after.get(&Some(c.key.as_str())).cloned().unwrap_or_default());
    }
    for k in pending.drain(..) {
        emit(k, &mut out, &mut merged);
    }
    // Keys in base and the secondary side that the primary side dropped:
    // gone, unless the secondary side changed them (a conflict).
    for c in secondary.iter() {
        if c.key != "<eof>" && !pi.contains_key(&c.key) && bi.contains_key(&c.key) {
            let _ = merged(&c.key);
        }
    }
    emit("<eof>", &mut out, &mut merged);

    if !conflicts.is_empty() {
        return Err(Conflicts {
            conflicts,
            reason: None,
        });
    }
    if let Err(e) = top_level_constructs(&out, FileId(0)) {
        return Err(Conflicts::because(format!("the merged text does not parse: {e}")));
    }
    Ok(out)
}
