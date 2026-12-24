//! Goals by name: `--want "moon.x = 616"`, `--keep "earth"`.
//!
//! A name is looked up in what one run of the program shows: the records it
//! emits (by their `id`, `name`, `key` or `label`), `channel[3]`, the lines it
//! prints (by `id="..."`, or `print[12].3`), and last its bindings. What is
//! left of the name is a path into the value.

use std::collections::HashMap;

use serde_json::{Value as Json, json};

use super::{CliDmError, GoalAddr, GoalSpec, GoalValue, fail, num};
use crate::cold_sort::ColdSort;
use crate::dm::prints;
use crate::dm::spec::{EmitRecord, SpecConfig, SpecHost, SpecSession};
use crate::dm::{EmitKey, Names, ObsValue, Observable, PathStep, collect_names};
use crate::env::Env;
use crate::program::{Program, ProgramId, TermId, TermOp};
use crate::stack::StackKey;

/// The fields that name a record, first wins.
const NAME_FIELDS: [&str; 4] = ["id", "name", "key", "label"];

/// How many names an error lists.
const SHOWN: usize = 12;

/// The most numbers one `--keep` holds.
const MAX_KEPT: usize = 512;

/// One `--want`: what it names, and what that should be.
#[derive(Debug, Clone, PartialEq)]
pub struct Want {
    /// The left side as written (`moon.x`).
    pub name: String,
    pub value: GoalValue,
}

/// Parse `moon.x = 616`, `<=`, `>=`, `+=`, `-=`, or `moon.x in 600..620`.
pub fn parse_want(s: &str) -> Result<Want, String> {
    let bad = |why: &str| {
        format!("--want \"{s}\": {why}; it takes \"NAME.FIELD = VALUE\" (or <=, >=, +=, -=, or in LO..HI), e.g. `--want \"moon.x = 616\"`")
    };
    let (name, op, value) = match ["<=", ">=", "+=", "-=", "==", "="].iter().find_map(|op| {
        let at = s.find(op)?;
        Some((&s[..at], *op, &s[at + op.len()..]))
    }) {
        Some(found) => found,
        None => {
            let at = s.rfind(" in ").ok_or_else(|| bad("there is no operator"))?;
            (&s[..at], "in", &s[at + 4..])
        }
    };
    let (name, value) = (name.trim(), value.trim());
    if name.is_empty() {
        return Err(bad("nothing is named on the left"));
    }
    let number = || -> Result<f64, String> {
        value.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| bad(&format!("`{value}` is not a number")))
    };
    let value = match op {
        "<=" => GoalValue::AtMost(number()?),
        ">=" => GoalValue::AtLeast(number()?),
        "+=" => GoalValue::By(number()?),
        "-=" => GoalValue::By(-number()?),
        "in" => {
            let (lo, hi) = super::parse_band(value).map_err(|_| bad(&format!("`{value}` is not LO..HI")))?;
            GoalValue::Within(lo, hi)
        }
        _ => {
            number()?;
            GoalValue::To(value.to_string())
        }
    };
    Ok(Want { name: name.to_string(), value })
}

/// Something a goal can name, in the baseline.
struct Entry {
    name: String,
    channel: String,
    /// Which emit on its channel.
    emit: usize,
    addr: GoalAddr,
    /// Where in the addressed value the named record is.
    path: Vec<PathStep>,
    value: ObsValue,
    printed: bool,
}

impl Entry {
    /// `drawing[3]`, or `print[4]` for the fourth printed line.
    fn place(&self) -> String {
        let n = if self.printed { self.emit + 1 } else { self.emit };
        let path = crate::dm::path_text(&self.path);
        format!("{}[{n}]{}{path}", self.channel, if path.is_empty() { "" } else { "." })
    }
}

/// Everything the output names.
pub(super) struct Catalog {
    entries: Vec<Entry>,
    /// Every emit by channel, in emit order: (value, first raw argument).
    channels: Vec<(String, Vec<(ObsValue, ObsValue)>)>,
    names: Names,
}

/// A name resolved to one value of the baseline.
struct Found {
    channel: String,
    emit: usize,
    addr: GoalAddr,
    path: Vec<PathStep>,
    value: ObsValue,
}

/// A `--want` or `--keep`, resolved: the goals it makes.
pub(super) struct NamedGoal {
    pub spec: GoalSpec,
    /// How it reads in the report: `moon.x`.
    pub label: String,
    /// The `--keep` it came from.
    pub keep: Option<String>,
    /// The `--want` with a `*` that it is one of many from.
    pub group: Option<String>,
    /// Its value in the baseline.
    pub base: f64,
}

impl Catalog {
    /// Run the program at `checkpoint` (speculatively: nothing is printed or
    /// written) and index what it shows.
    pub fn read(
        env: &mut Env,
        host: &mut dyn SpecHost,
        checkpoint: StackKey,
        cfg: &SpecConfig,
    ) -> Result<Catalog, CliDmError> {
        let mut cfg = cfg.clone();
        cfg.capture.prints = true;
        let (session, names) =
            collect_names(|| SpecSession::begin(env, host, checkpoint, &[], cfg, None));
        let session = session.map_err(|e| fail("runtime", e.to_string()))?;
        let emits: Vec<EmitRecord> = session.baseline().emits.clone();
        session.end(env);
        let mut cat = Catalog { entries: Vec::new(), channels: Vec::new(), names };
        for e in emits {
            let channel = env.symbol_name(e.channel).unwrap_or("?").to_string();
            let printed = e.chain.chain.is_empty() && channel == prints::CHANNEL;
            let at = match cat.channels.iter().position(|(c, _)| *c == channel) {
                Some(at) => at,
                None => {
                    cat.channels.push((channel.clone(), Vec::new()));
                    cat.channels.len() - 1
                }
            };
            let emit = cat.channels[at].1.len();
            let raw = e.native_args.first().cloned().unwrap_or(ObsValue::Nil);
            let (addr, value) = if printed { (GoalAddr::NativeArg(0), &raw) } else { (GoalAddr::Value, &e.value) };
            cat.index(env, &channel, emit, &addr, value, printed, &mut Vec::new());
            cat.channels[at].1.push((e.value, raw));
        }
        Ok(cat)
    }

    #[allow(clippy::too_many_arguments)]
    fn index(
        &mut self,
        env: &Env,
        channel: &str,
        emit: usize,
        addr: &GoalAddr,
        v: &ObsValue,
        printed: bool,
        path: &mut Vec<PathStep>,
    ) {
        let mut inside: Vec<(PathStep, &ObsValue)> = Vec::new();
        match v {
            ObsValue::Record(fields) | ObsValue::Element { props: fields, .. } => {
                let name = NAME_FIELDS
                    .iter()
                    .find_map(|f| fields.iter().find(|(k, _)| k == f))
                    .and_then(|(_, v)| self.text_of(env, v));
                if let Some(name) = name {
                    self.entries.push(Entry {
                        name,
                        channel: channel.to_string(),
                        emit,
                        addr: addr.clone(),
                        path: path.clone(),
                        value: v.clone(),
                        printed,
                    });
                }
                inside.extend(fields.iter().map(|(k, v)| (PathStep::Field(k.clone()), v)));
                if let ObsValue::Element { children, .. } = v {
                    inside.extend(children.iter().enumerate().map(|(i, v)| (PathStep::Index(i), v)));
                }
            }
            ObsValue::List(items) | ObsValue::Variant { data: items, .. } => {
                inside.extend(items.iter().enumerate().map(|(i, v)| (PathStep::Index(i), v)));
            }
            _ => {}
        }
        for (step, v) in inside {
            path.push(step);
            self.index(env, channel, emit, addr, v, printed, path);
            path.pop();
        }
    }

    /// A string, symbol or whole number as it would be written as a name.
    fn text_of(&self, env: &Env, v: &ObsValue) -> Option<String> {
        match v {
            ObsValue::Str(h) => self.names.strings.get(h).cloned(),
            ObsValue::Int(n) => {
                let symbol = u32::try_from(*n).ok().filter(|n| self.names.symbols.contains(n));
                let name = symbol.and_then(|n| env.symbol_name(crate::symbol::SymbolId(n)));
                Some(name.map_or_else(|| n.to_string(), str::to_string))
            }
            _ => None,
        }
        .filter(|s| !s.is_empty())
    }

    /// The entries `text` starts with the name of, longest name first, with
    /// the rest of the text. Emitted records hide printed lines.
    fn named<'t>(&self, text: &'t str) -> Option<(Vec<&Entry>, &'t str)> {
        let rest = |e: &Entry| -> Option<&'t str> {
            let r = text.strip_prefix(e.name.as_str())?;
            (r.is_empty() || r.starts_with(['.', '['])).then_some(r)
        };
        for printed in [false, true] {
            let best = self
                .entries
                .iter()
                .filter(|e| e.printed == printed)
                .filter_map(|e| rest(e).map(|r| (e.name.len(), r)))
                .max_by_key(|(n, _)| *n);
            if let Some((len, r)) = best {
                let same = self
                    .entries
                    .iter()
                    .filter(|e| e.printed == printed && e.name.len() == len && rest(e).is_some())
                    .collect();
                return Some((same, r));
            }
        }
        None
    }

    /// `channel[3].x`, `print[12].3`, or `channel.x` when it has one emit.
    fn by_position(&self, text: &str) -> Result<Option<Found>, String> {
        let found = self.channels.iter().filter_map(|(c, emits)| {
            let r = text.strip_prefix(c.as_str())?;
            (r.is_empty() || r.starts_with(['.', '['])).then_some((c, emits, r))
        });
        let Some((channel, emits, rest)) = found.max_by_key(|(c, _, _)| c.len()) else { return Ok(None) };
        let printed = channel == prints::CHANNEL;
        let (emit, rest) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((n, rest)) => {
                let n: i64 = n.trim().parse().map_err(|_| format!("`{channel}[{n}]`: the index is not a number"))?;
                let last = emits.len() as i64;
                let at = if n < 0 { last + n } else if printed { n - 1 } else { n };
                if at < 0 || at >= last {
                    return Err(match printed {
                        true => format!("the program prints {last} line(s), no line {n}"),
                        false => format!("`{channel}` has {last} record(s), {channel}[0] to {channel}[{}]", last - 1),
                    });
                }
                (at as usize, rest)
            }
            None if emits.len() == 1 => (0, rest),
            None => return Err(format!("`{channel}` has {} records: say which, as `{channel}[0]`", emits.len())),
        };
        let (value, raw) = &emits[emit];
        // On a printed line, a number is the n-th number from 1, and a word
        // an attribute.
        let nth = rest.strip_prefix('.').and_then(|r| r.parse::<usize>().ok()).filter(|_| printed);
        if let Some(n) = nth {
            let count = if let ObsValue::List(xs) = value { xs.len() } else { 0 };
            if n == 0 || n > count {
                return Err(format!("printed line {} has {count} number(s), no number {n}", emit + 1));
            }
            let path = vec![PathStep::Index(n - 1)];
            let value = value.at(&path).cloned().unwrap_or(ObsValue::Nil);
            return Ok(Some(Found { channel: channel.clone(), emit, addr: GoalAddr::Value, path, value }));
        }
        let (addr, from) = if printed && !rest.is_empty() { (GoalAddr::NativeArg(0), raw) } else { (GoalAddr::Value, value) };
        let (path, value) = self.walk(text, from, rest)?;
        Ok(Some(Found { channel: channel.clone(), emit, addr, path, value }))
    }

    /// Follow the rest of a name (`.points[-1].x`) into `v`.
    fn walk(&self, text: &str, v: &ObsValue, rest: &str) -> Result<(Vec<PathStep>, ObsValue), String> {
        let mut cur = v;
        let mut path = Vec::new();
        for part in rest.split(['.', '[', ']']).filter(|p| !p.is_empty()) {
            let len = match cur {
                ObsValue::List(xs) | ObsValue::Variant { data: xs, .. } => xs.len() as i64,
                ObsValue::Element { children, .. } => children.len() as i64,
                _ => 0,
            };
            let step = match part.parse::<i64>() {
                Ok(i) if len > 0 => PathStep::Index(usize::try_from(if i < 0 { len + i } else { i }).unwrap_or(usize::MAX)),
                _ => PathStep::Field(part.to_string()),
            };
            let Some(next) = cur.at(std::slice::from_ref(&step)) else {
                let has = match len {
                    0 => self.fields_text(cur),
                    n => format!("{n} item(s), [0] to [{}]", n - 1),
                };
                return Err(format!("`{text}`: there is no `{part}` there; it has {has}"));
            };
            cur = next;
            path.push(step);
        }
        Ok((path, cur.clone()))
    }

    /// `x 420, y 233.5, points[3]`.
    fn fields_text(&self, v: &ObsValue) -> String {
        let fields: Vec<String> = match v {
            ObsValue::Record(fs) | ObsValue::Element { props: fs, .. } => fs
                .iter()
                .filter(|(k, _)| !NAME_FIELDS.contains(&k.as_str()))
                .filter_map(|(k, v)| match v {
                    ObsValue::Int(n) if u32::try_from(*n).is_ok_and(|n| self.names.symbols.contains(&n)) && k != "x" && k != "y" => None,
                    ObsValue::Num(_) | ObsValue::Int(_) => Some(format!("{k} {}", crate::dm::api::short(v.as_f64()?))),
                    ObsValue::List(xs) => Some(format!("{k}[{}]", xs.len())),
                    ObsValue::Record(_) => Some(format!("{k}.*")),
                    _ => None,
                })
                .collect(),
            ObsValue::List(xs) => vec![format!("{} item(s)", xs.len())],
            v => v.as_f64().map(|n| vec![format!("the value {}", crate::dm::api::short(n))]).unwrap_or_default(),
        };
        if fields.is_empty() { "no numbers".into() } else { fields.join(", ") }
    }

    /// The first number in `v`, as the end of a name (`.x`, `[0].y`).
    fn first_number(v: &ObsValue) -> Option<String> {
        match v {
            ObsValue::Num(_) | ObsValue::Int(_) => Some(String::new()),
            // A float before a list before a whole number, usually a count.
            ObsValue::Record(fs) | ObsValue::Element { props: fs, .. } => {
                let rank = |v: &ObsValue| match v {
                    ObsValue::Num(_) => 0,
                    ObsValue::Int(_) => 2,
                    _ => 1,
                };
                fs.iter()
                    .filter_map(|(k, v)| Some((rank(v), format!(".{k}{}", Self::first_number(v)?))))
                    .min_by_key(|(r, _)| *r)
                    .map(|(_, at)| at)
            }
            ObsValue::List(xs) => Some(format!("[0]{}", Self::first_number(xs.first()?)?)),
            _ => None,
        }
    }

    /// What can be named, a line each, and a command to start from.
    fn help(&self, near: &str, file: &str) -> String {
        let printed = !self.entries.iter().any(|e| !e.printed);
        let mut shown: Vec<&Entry> = Vec::new();
        for e in self.entries.iter().filter(|e| e.printed == printed) {
            if !shown.iter().any(|s| s.name == e.name) && Self::first_number(&e.value).is_some() {
                shown.push(e);
            }
        }
        // The names most like the one asked for first.
        let asked = near.split(['.', '[']).next().unwrap_or(near).to_lowercase();
        if !asked.is_empty() {
            let rank = |e: &Entry| {
                let n = e.name.to_lowercase();
                let within = n.contains(&asked) || asked.contains(&n);
                (!within, crate::diagnostic::edit_distance(&n, &asked))
            };
            shown.cold_sort_by_key(|e| rank(e));
        }
        let mut out = String::new();
        let example = match shown.first() {
            Some(e) => {
                out.push_str("The output names:");
                for e in shown.iter().take(SHOWN) {
                    out.push_str(&format!("\n  {}: {}", e.name, self.fields_text(&e.value)));
                }
                if shown.len() > SHOWN {
                    out.push_str(&format!("\n  and {} more: `petal solve {file}` lists them all", shown.len() - SHOWN));
                }
                format!("{}{}", e.name, Self::first_number(&e.value).unwrap_or_default())
            }
            None => match self.channels.iter().find(|(_, es)| es.iter().any(|(v, _)| Self::first_number(v).is_some())) {
                Some((c, es)) => {
                    let (at, v) = es
                        .iter()
                        .enumerate()
                        .find_map(|(i, (v, _))| Some((i, Self::first_number(v)?)))
                        .unwrap_or_default();
                    if c == prints::CHANNEL {
                        out.push_str("Nothing in the output has an id; a printed number goes by its line and place (from 1).");
                        format!("print[{}].1", at + 1)
                    } else {
                        out.push_str(&format!("No record in the output has an id; `{c}` has {} of them, by position.", es.len()));
                        format!("{c}[{at}]{v}")
                    }
                }
                None => {
                    out.push_str("The program emits and prints no numbers; name a binding instead.");
                    return out;
                }
            },
        };
        out.push_str(&format!("\nFor example: `petal solve {file} --want \"{example} = 100\"`"));
        out
    }

    /// `drawing[3]` → `moon`, for the report.
    pub fn emit_names(&self) -> HashMap<(String, usize), String> {
        self.entries
            .iter()
            .filter(|e| e.path.is_empty())
            .map(|e| ((e.channel.clone(), e.emit), e.name.clone()))
            .collect()
    }

    /// The listing of `petal solve main.ptl`.
    pub fn json(&self) -> Json {
        let printed = !self.entries.iter().any(|e| !e.printed);
        let names: Vec<Json> = self
            .entries
            .iter()
            .filter(|e| e.printed == printed)
            .map(|e| json!({ "name": e.name, "place": e.place(), "fields": self.fields_text(&e.value) }))
            .collect();
        let channels: Vec<Json> =
            self.channels.iter().map(|(c, es)| json!({ "channel": c, "records": es.len() })).collect();
        json!({ "names": names, "channels": channels })
    }

    pub fn listing_hint(&self, file: &str) -> String {
        self.help("", file).lines().last().unwrap_or("").to_string()
    }
}

/// The term of a binding named `X` at the top level or `fn.local`, and the
/// rest of the text: the last one written with that name.
fn find_binding<'t>(program: &Program, text: &'t str) -> Option<(TermId, &'t str)> {
    let split = |s: &'t str| -> (&'t str, &'t str) {
        match s.find(['.', '[']) {
            Some(at) => s.split_at(at),
            None => (s, ""),
        }
    };
    let (first, rest) = split(text);
    let base = |n: &str| crate::program::base_fn_name(n.rsplit("::").next().unwrap_or(n)).to_string();
    let last = |name: &str, function: Option<&str>| -> Option<TermId> {
        program
            .terms
            .iter()
            .filter(|t| t.name.as_deref().is_some_and(|n| base(n) == name))
            .filter(|t| !matches!(t.op, TermOp::MakeClosure(_)))
            .filter(|t| program.source_map.get(t.id).is_some_and(|s| s.start.line > 0))
            .filter(|t| {
                let f = crate::provenance::enclosing_function(program, t.id)
                    .and_then(|f| program.functions.get(f.0 as usize))
                    .and_then(|f| f.name.as_deref())
                    .map(base);
                f.as_deref() == function
            })
            // The entry file's, when several files have one.
            .max_by_key(|t| (program.source_map.get(t.id).is_some_and(|s| s.file.0 == 0), t.id.0))
            .map(|t| t.id)
    };
    if let Some(t) = last(first, None) {
        return Some((t, rest));
    }
    let (second, rest) = split(rest.strip_prefix('.')?);
    last(second, Some(first)).map(|t| (t, rest))
}

/// Every number in `v`, by path.
fn leaves(v: &ObsValue, path: &mut Vec<PathStep>, out: &mut Vec<(Vec<PathStep>, f64)>) {
    let mut go = |step: PathStep, v: &ObsValue| {
        path.push(step);
        leaves(v, path, out);
        path.pop();
    };
    match v {
        ObsValue::Num(_) | ObsValue::Int(_) => out.push((path.clone(), v.as_f64().unwrap_or(f64::NAN))),
        ObsValue::Record(fs) => fs.iter().for_each(|(k, v)| go(PathStep::Field(k.clone()), v)),
        ObsValue::List(xs) | ObsValue::Variant { data: xs, .. } => {
            xs.iter().enumerate().for_each(|(i, v)| go(PathStep::Index(i), v));
        }
        ObsValue::Element { props, children, .. } => {
            props.iter().for_each(|(k, v)| go(PathStep::Field(k.clone()), v));
            children.iter().enumerate().for_each(|(i, v)| go(PathStep::Index(i), v));
        }
        _ => {}
    }
}

/// What resolving needs besides the catalog.
pub(super) struct Resolver<'a> {
    pub env: &'a mut Env,
    pub host: &'a mut dyn SpecHost,
    pub pid: ProgramId,
    pub checkpoint: StackKey,
    pub cfg: &'a SpecConfig,
    pub cat: &'a Catalog,
    /// The program's file, for commands in messages.
    pub file: &'a str,
}

/// Whether `name` fits `pattern`, whose `*`s stand for any text.
fn fits(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((head, tail)) => name.strip_prefix(head).is_some_and(|rest| {
            rest.char_indices().map(|(i, _)| i).chain([rest.len()]).any(|i| fits(tail, &rest[i..]))
        }),
    }
}

impl Resolver<'_> {
    /// `text` with its `*`s spelled out: one in the name is every record it
    /// fits (`flower-*-heart.x`), `[*]` every item of a list.
    fn expand(&mut self, text: &str) -> Result<Vec<String>, CliDmError> {
        let (name, rest) = text.split_at(text.find(['.', '[']).unwrap_or(text.len()));
        if name.contains('*') {
            let mut names: Vec<&str> = Vec::new();
            for printed in [false, true] {
                for e in self.cat.entries.iter().filter(|e| e.printed == printed && fits(name, &e.name)) {
                    if !names.contains(&e.name.as_str()) {
                        names.push(&e.name);
                    }
                }
                if !names.is_empty() {
                    break;
                }
            }
            if names.is_empty() {
                return Err(fail("goal", format!("nothing in the output has a name like `{name}`. {}", self.cat.help("", self.file))));
            }
            let mut out = Vec::new();
            for n in names {
                out.extend(self.expand(&format!("{n}{rest}"))?);
            }
            return Ok(out);
        }
        let Some((head, tail)) = text.split_once("[*]") else { return Ok(vec![text.to_string()]) };
        let found = self.find(head, false)?;
        let len = match found.first().map(|f| &f.value) {
            Some(ObsValue::List(xs) | ObsValue::Variant { data: xs, .. }) => xs.len(),
            _ => return Err(fail("goal", format!("`{head}` is not a list, so `[*]` means nothing there"))),
        };
        let mut out = Vec::new();
        for i in 0..len {
            out.extend(self.expand(&format!("{head}[{i}]{tail}"))?);
            if out.len() > MAX_KEPT {
                return Err(fail("goal", format!("`{text}` is more than {MAX_KEPT} numbers")));
            }
        }
        Ok(out)
    }

    /// Every value `text` names: one for a goal, all that share the name for
    /// a `--keep`.
    fn find(&mut self, text: &str, all: bool) -> Result<Vec<Found>, CliDmError> {
        let bad = |m: String| fail("goal", m);
        if let Some((entries, rest)) = self.cat.named(text) {
            let mut found = Vec::new();
            let mut why = String::new();
            for e in &entries {
                match self.cat.walk(text, &e.value, rest) {
                    Ok((p, value)) => {
                        let path = e.path.iter().cloned().chain(p).collect();
                        found.push((e, Found { channel: e.channel.clone(), emit: e.emit, addr: e.addr.clone(), path, value }));
                    }
                    Err(w) if why.is_empty() => why = w,
                    Err(_) => {}
                }
            }
            if found.is_empty() {
                let e = entries[0];
                let eg = Catalog::first_number(&e.value).unwrap_or_default();
                return Err(bad(format!("{why}\nFor example: `petal solve {} --want \"{}{eg} = 100\"`", self.file, e.name)));
            }
            if found.len() > 1 && !all {
                let places: Vec<String> = found
                    .iter()
                    .map(|(e, _)| format!("  {}{rest}: {}", e.place(), self.cat.fields_text(&e.value)))
                    .collect();
                return Err(bad(format!(
                    "`{text}` is ambiguous: {} records are named `{}`. Say which by its place:\n{}\nFor example: `petal solve {} --want \"{}{rest} = 100\"`",
                    found.len(),
                    found[0].0.name,
                    places.join("\n"),
                    self.file,
                    found[0].0.place(),
                )));
            }
            return Ok(found.into_iter().map(|(_, f)| f).collect());
        }
        if let Some(f) = self.cat.by_position(text).map_err(bad)? {
            return Ok(vec![f]);
        }
        let binding = self.env.get_program(self.pid).and_then(|p| find_binding(p, text));
        if let Some((term, rest)) = binding {
            let o = Observable::Watch { term, at: EmitKey::END, path: Vec::new() };
            let mut cfg = self.cfg.clone();
            cfg.capture.watch = vec![term];
            let s = SpecSession::begin(self.env, self.host, self.checkpoint, &[], cfg, None)
                .map_err(|e| fail("runtime", e.to_string()))?;
            let value = s.baseline().watched.iter().rev().find(|w| w.term == term).map(|w| w.value.clone());
            s.end(self.env);
            let Some(value) = value else {
                return Err(bad(format!("`{text}` is a binding the run never gets to ({o:?})")));
            };
            let (path, value) = self.cat.walk(text, &value, rest).map_err(bad)?;
            return Ok(vec![Found { channel: String::new(), emit: 0, addr: GoalAddr::Binding(term), path, value }]);
        }
        Err(bad(format!("nothing in the output, and no binding, is named `{text}`. {}", self.cat.help(text, self.file))))
    }

    /// The goals of every `--want`, then of every `--keep` (less the numbers
    /// a `--want` already speaks for).
    pub fn resolve(&mut self, wants: &[Want], keeps: &[String]) -> Result<Vec<NamedGoal>, CliDmError> {
        let mut out: Vec<NamedGoal> = Vec::new();
        for w in wants {
            let each = self.expand(&w.name)?;
            let group = (each.len() > 1).then(|| w.name.clone());
            let mut found = Vec::new();
            for name in each {
                found.extend(self.find(&name, false)?.into_iter().map(|f| (name.clone(), f)));
            }
            for (label, f) in found {
                let Some(base) = f.value.as_f64() else {
                    let eg = Catalog::first_number(&f.value).unwrap_or_default();
                    return Err(fail(
                        "goal",
                        format!(
                            "`{}` is not a number; it has {}\nFor example: `petal solve {} --want \"{}{eg} = 100\"`",
                            w.name,
                            self.cat.fields_text(&f.value),
                            self.file,
                            w.name
                        ),
                    ));
                };
                let spec = GoalSpec { channel: f.channel, emit: f.emit, addr: f.addr, path: f.path, value: w.value.clone() };
                out.push(NamedGoal { spec, label, keep: None, group: group.clone(), base });
            }
        }
        for k in keeps {
            let mut kept = 0;
            let mut found = Vec::new();
            for name in self.expand(k.trim())? {
                found.extend(self.find(&name, true)?);
            }
            for f in found {
                let mut nums = Vec::new();
                leaves(&f.value, &mut Vec::new(), &mut nums);
                for (p, base) in nums.into_iter().filter(|(_, v)| v.is_finite()) {
                    kept += 1;
                    if kept > MAX_KEPT {
                        return Err(fail("goal", format!("--keep \"{k}\" is more than {MAX_KEPT} numbers; name a part of it")));
                    }
                    let label = match crate::dm::path_text(&p) {
                        t if t.is_empty() => k.trim().to_string(),
                        t => format!("{}.{t}", k.trim()),
                    };
                    let path: Vec<PathStep> = f.path.iter().cloned().chain(p).collect();
                    let same = |g: &GoalSpec| (&g.channel, g.emit, &g.addr, &g.path) == (&f.channel, f.emit, &f.addr, &path);
                    if out.iter().any(|g| same(&g.spec)) {
                        continue;
                    }
                    let spec = GoalSpec {
                        channel: f.channel.clone(),
                        emit: f.emit,
                        addr: f.addr.clone(),
                        path,
                        value: GoalValue::By(0.0),
                    };
                    out.push(NamedGoal { spec, label, keep: Some(k.trim().to_string()), group: None, base });
                }
            }
            if kept == 0 {
                return Err(fail("goal", format!("--keep \"{k}\": there is no number in it")));
            }
        }
        Ok(out)
    }
}

/// How close is close enough when `--tol` does not say: a thousandth of the
/// value or of the distance asked for, whichever is larger, but never looser
/// than half the last digit the goal was written with, nor finer than half
/// the last digit a printed number shows. `moves` is the largest distance any
/// goal asks for, what a kept zero is judged against.
pub(super) fn tolerance(g: &NamedGoal, moves: f64) -> f64 {
    let decimals = |t: &str| t.split_once('.').map_or(0, |(_, d)| d.chars().take_while(char::is_ascii_digit).count());
    let half_digit = |d: usize| 0.5 * 10f64.powi(-(d.min(12) as i32));
    let of = |size: f64| 1e-3 * size;
    let tol = match &g.spec.value {
        GoalValue::To(text) => {
            let t: f64 = text.parse().unwrap_or(g.base);
            let typed = if text.contains(['e', 'E']) { f64::INFINITY } else { half_digit(decimals(text)) };
            of(t.abs().max((t - g.base).abs())).min(typed)
        }
        GoalValue::By(d) => of(g.base.abs().max(d.abs())),
        GoalValue::AtMost(v) | GoalValue::AtLeast(v) => of(v.abs().max((v - g.base).abs())),
        GoalValue::Within(lo, hi) => of(lo.abs().max(hi.abs())),
    };
    let tol = if tol > 0.0 { tol } else { of(moves).max(1e-9) };
    if g.spec.channel == prints::CHANNEL { tol.max(half_digit(decimals(&format!("{}", g.base)))) } else { tol }
}

/// The distance a goal asks for.
pub(super) fn distance(g: &NamedGoal) -> f64 {
    match &g.spec.value {
        GoalValue::To(t) => t.parse::<f64>().map_or(0.0, |t| (t - g.base).abs()),
        GoalValue::By(d) => d.abs(),
        GoalValue::AtMost(v) => (g.base - v).max(0.0),
        GoalValue::AtLeast(v) => (v - g.base).max(0.0),
        GoalValue::Within(lo, hi) => (lo - g.base).max(g.base - hi).max(0.0),
    }
}

/// The added fields of a goal in the report.
pub(super) fn goal_fields(g: &NamedGoal) -> Vec<(&'static str, Json)> {
    vec![("name", json!(g.label)), ("keep", json!(g.keep)), ("group", json!(g.group)), ("was", num(g.base))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wants_parse() {
        let v = |s: &str| parse_want(s).unwrap();
        assert_eq!(v("moon.x = 616"), Want { name: "moon.x".into(), value: GoalValue::To("616".into()) });
        assert_eq!(v("moon.x=616").value, GoalValue::To("616".into()));
        assert_eq!(v("a-b.y <= -3.5"), Want { name: "a-b.y".into(), value: GoalValue::AtMost(-3.5) });
        assert_eq!(v("a >= 2").value, GoalValue::AtLeast(2.0));
        assert_eq!(v("a -= 2").value, GoalValue::By(-2.0));
        assert_eq!(v("a.b[-1].x in 1..2.5"), Want { name: "a.b[-1].x".into(), value: GoalValue::Within(1.0, 2.5) });
        for bad in ["moon.x", "= 3", "moon.x = red", "moon in 3", "x in 5..2"] {
            assert!(parse_want(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn stars_fit_names() {
        assert!(fits("flower-*-heart", "flower-12-heart") && fits("*", "x") && fits("a*", "a"));
        assert!(!fits("flower-*-heart", "flower-1-heart-2") && !fits("a*b", "a"));
    }

    #[test]
    fn tolerance_follows_the_goal() {
        let g = |value: GoalValue, base: f64| NamedGoal {
            spec: GoalSpec { channel: "c".into(), emit: 0, addr: GoalAddr::Value, path: vec![], value },
            label: "g".into(),
            keep: None,
            group: None,
            base,
        };
        assert_eq!(tolerance(&g(GoalValue::To("222".into()), 200.0), 22.0), 0.222);
        assert_eq!(tolerance(&g(GoalValue::To("2000".into()), 0.0), 2000.0), 0.5);
        assert_eq!(tolerance(&g(GoalValue::To("616.25".into()), 600.0), 16.25), 0.005);
        assert_eq!(tolerance(&g(GoalValue::By(0.0), 0.0), 100.0), 0.1);
    }
}
