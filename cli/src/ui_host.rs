//! The headless petal-ui host: `petal run --host ui-headless <app.ptl>` and
//! `petal test --host ui-headless`.
//!
//! The runner is `petal-ui-headless`'s `petal-ui-run` (its `run_cli`), so
//! every flag of that tool works here and the frames are the same. What this
//! adds is the default output: the text drawn, who has the keyboard, the
//! pointer's shape when it is not the default one, the prints, the error and
//! the `state` of the program's own files, the first frame whole and then what
//! each frame changed, instead of the JSONL trace (`--json` gives that);
//! `--show`, which picks frames; and the state options of a plain `petal run`:
//! under a session, or with `--state-storage`, the app's `state` is loaded
//! before frame 0 and saved after the last.

use std::fmt::Write as _;
use std::path::PathBuf;

use petal::cli::StoredState;
use petal::cli::hosts::RunHost;
use petal::env::Env;
use petal::program::ProgramId;
use petal::stack::StackKey;
use petal_ui_headless::run_cli::{StateStore, run_with_sink};
use serde_json::Value as Json;

/// The host as the CLI registers it.
pub fn host() -> RunHost {
    RunHost {
        name: "ui-headless",
        interface: "ui",
        summary: "the headless petal-ui host",
        run,
        test_setup,
    }
}

/// What this host reads besides `petal-ui-run`'s own flags.
struct Opts {
    /// `--json`: the JSONL trace, one record per frame.
    json: bool,
    /// `--all-frames`: print every frame whole, also one like the last.
    all_frames: bool,
    /// `--draw`: every draw command, not only the text.
    draw: bool,
    /// `--layout`: text that leaves the window or its target, or overlaps.
    layout: bool,
    /// `--targets`: a line for each target.
    targets: bool,
    /// `--show`: print these frames only, whole.
    show: Option<Show>,
}

/// The run's stored state, as the runner takes it.
struct Store {
    state: StoredState,
    json: bool,
}

impl StateStore for Store {
    fn load(&self, env: &mut Env, pid: ProgramId, sid: StackKey) {
        self.state.load(env, self.json, pid, sid);
    }
    fn save(&self, env: &Env, pid: ProgramId, sid: StackKey) {
        self.state.save(env, self.json, pid, sid);
    }
}

const NAME: &str = "petal run --host ui-headless";

fn run(args: &[String], include_dirs: &[PathBuf]) -> i32 {
    let mut opts = Opts {
        json: false,
        all_frames: false,
        draw: false,
        layout: false,
        targets: false,
        show: None,
    };
    let mut argv: Vec<String> = vec!["--inputs".to_string()];
    let (mut storage, mut state_name, mut no_state) = (None, None, false);
    let (mut from, mut save) = (None, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--no-state" => no_state = true,
            "--state" | "--state-storage" | "--from" | "--save" | "--show" => {
                let Some(value) = rest.next() else {
                    eprintln!("Error: {arg} needs a value");
                    return 2;
                };
                if arg == "--show" {
                    match Show::parse(value) {
                        Ok(show) => opts.show = Some(show),
                        Err(e) => {
                            eprintln!("Error: {e}");
                            return 2;
                        }
                    }
                    continue;
                }
                let slot = match arg.as_str() {
                    "--state" => &mut state_name,
                    "--from" => &mut from,
                    "--save" => &mut save,
                    _ => &mut storage,
                };
                *slot = Some(value.clone());
            }
            "--json" => opts.json = true,
            "--all-frames" => opts.all_frames = true,
            "--draw" => opts.draw = true,
            "--layout" => opts.layout = true,
            "--targets" => opts.targets = true,
            _ => argv.push(arg.clone()),
        }
    }
    // The report reads the targets, whether or not they are printed.
    if opts.targets || opts.layout {
        argv.push("--targets".to_string());
    }
    for dir in include_dirs {
        argv.push("-I".to_string());
        argv.push(dir.display().to_string());
    }
    let store = StoredState::from_flags(
        storage.as_deref(),
        from.as_deref(),
        save.as_deref(),
        state_name.as_deref(),
        no_state,
        opts.json,
    )
    .map(|state| Store {
        state,
        json: opts.json,
    });
    let store = store.as_ref().map(|s| s as &dyn StateStore);
    let mut host = petal_ui_headless::NoHost;
    let result = if opts.json && opts.show.is_none() {
        run_with_sink(NAME, &mut host, argv, None, store)
    } else {
        let entry = args.iter().map(String::as_str).find(|a| a.ends_with(".ptl"));
        let mut printer = Printer::new(&opts, OwnState::of(entry));
        let mut sink = |record: &Json| printer.frame(record);
        let result = run_with_sink(NAME, &mut host, argv, Some(&mut sink), store);
        printer.finish();
        result
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Error: {e}");
            2
        }
    }
}

/// `petal test --host ui-headless`: the petal-ui natives on every test's
/// `Env`, with a drawable size and a frame clock bound, as on frame 0 of a
/// run. Drawing goes to a buffer nothing reads; input reads as no input.
fn test_setup(env: &mut Env) -> Result<(), String> {
    petal_ui::register_all(env);
    petal_ui::input::bind_dimensions(env, 800, 600);
    petal_ui::input::bind_frame_info(env, 0.0, 0);
    Ok(())
}

/// The state variables of the program's own files: what a run prints of
/// `state`. A package's (bloom's animators, `ui`'s caches) and those inside
/// functions, keyed by call path, are in `--json`.
struct OwnState {
    /// The package the entry file is in, whose modules are named after it.
    package: Option<String>,
}

impl OwnState {
    fn of(entry: Option<&str>) -> OwnState {
        let start = entry.map_or_else(|| PathBuf::from("."), PathBuf::from);
        let package = petal::package::find_manifest(&start)
            .and_then(|m| petal::package::Manifest::load(m.parent()?).ok())
            .map(|m| m.name);
        OwnState { package }
    }

    /// The name to print a slot under (`store.form` for `./store::form`), or
    /// `None` for one that is not shown.
    fn name(&self, key: &str) -> Option<String> {
        let Some((module, name)) = key.split_once("::") else {
            return (!key.contains(['/', '#'])).then(|| key.to_string());
        };
        if name.contains(['/', '#', ':']) {
            return None;
        }
        let in_package = || {
            let rest = module.strip_prefix(self.package.as_deref()?)?;
            rest.strip_prefix('/')
        };
        let module = match module.strip_prefix("./") {
            Some(rest) => rest,
            None if module.starts_with("../") => module,
            None => in_package()?,
        };
        Some(format!("{module}.{name}"))
    }
}

/// One frame as it is printed, in the parts that are compared.
#[derive(Default, Clone, PartialEq)]
struct Shown {
    /// The draws, targets, keyboard owner and pointer shape, a line each.
    lines: Vec<String>,
    /// The own state, by printed name, each value whole.
    state: Vec<(String, String)>,
}

/// The most characters of a state value one line prints.
const MAX_VALUE: usize = 200;

/// `value` from character `from` on, cut to [`MAX_VALUE`].
fn cut(value: &str, from: usize) -> String {
    let len = value.chars().count();
    if len <= MAX_VALUE {
        return value.to_string();
    }
    let part: String = value.chars().skip(from).take(MAX_VALUE).collect();
    let head = if from > 0 { "…" } else { "" };
    let tail = if from + MAX_VALUE < len { "…" } else { "" };
    format!("{head}{part}{tail} ({len} chars)")
}

/// Where to start two values that differ so that the difference shows.
fn cut_start(a: &str, b: &str) -> usize {
    const BEFORE: usize = 30;
    let same = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    if same < MAX_VALUE - BEFORE { 0 } else { same - BEFORE }
}

impl Shown {
    fn whole(&self) -> Vec<String> {
        let mut out: Vec<String> = self.lines.iter().map(|l| format!("  {l}")).collect();
        out.extend(self.state.iter().map(|(k, v)| format!("  state {k}={}", cut(v, 0))));
        out
    }

    /// `+` and `-` lines from `old` to this frame.
    fn delta(&self, old: &Shown) -> Vec<String> {
        let mut out = line_diff(&old.lines, &self.lines);
        for (k, was) in &old.state {
            match self.state.iter().find(|(name, _)| name == k) {
                Some((_, now)) if now == was => {}
                Some((_, now)) => {
                    let from = cut_start(was, now);
                    out.push(format!("  - state {k}={}", cut(was, from)));
                    out.push(format!("  + state {k}={}", cut(now, from)));
                }
                None => out.push(format!("  - state {k}={}", cut(was, 0))),
            }
        }
        for (k, now) in &self.state {
            if !old.state.iter().any(|(name, _)| name == k) {
                out.push(format!("  + state {k}={}", cut(now, 0)));
            }
        }
        out
    }
}

/// The lines taken out of and put into `old` to make `new`, in order: a
/// longest common subsequence between the common start and end, since an app
/// may draw the same line twice.
fn line_diff(old: &[String], new: &[String]) -> Vec<String> {
    /// Past this many cells the middle is reported as replaced whole.
    const MAX_CELLS: usize = 4_000_000;
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[..old.len() - end], &new[..new.len() - end]);
    let width = new.len() + 1;
    // common[i * width + j]: the longest common subsequence of old[i..], new[j..].
    let mut common = Vec::new();
    if (old.len() + 1).saturating_mul(width) <= MAX_CELLS {
        common = vec![0u32; (old.len() + 1) * width];
        for i in (0..old.len()).rev() {
            for j in (0..new.len()).rev() {
                common[i * width + j] = if old[i] == new[j] {
                    common[(i + 1) * width + j + 1] + 1
                } else {
                    common[(i + 1) * width + j].max(common[i * width + j + 1])
                };
            }
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        if !common.is_empty() && i < old.len() && j < new.len() && old[i] == new[j] {
            (i, j) = (i + 1, j + 1);
        } else if i < old.len()
            && (j == new.len()
                || common.is_empty()
                || common[(i + 1) * width + j] >= common[i * width + j + 1])
        {
            out.push(format!("  - {}", old[i]));
            i += 1;
        } else {
            out.push(format!("  + {}", new[j]));
            j += 1;
        }
    }
    out
}

/// `--show 22,28,40-44,last`: the frames to print, whole.
#[derive(Debug, Default, PartialEq)]
struct Show {
    ranges: Vec<(u64, u64)>,
    last: bool,
}

impl Show {
    fn parse(text: &str) -> Result<Show, String> {
        let mut show = Show::default();
        for part in text.split(',').map(str::trim) {
            if part == "last" {
                show.last = true;
                continue;
            }
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            match (a.trim().parse(), b.trim().parse()) {
                (Ok(a), Ok(b)) if a <= b => show.ranges.push((a, b)),
                _ => {
                    return Err(format!(
                        "--show takes frame numbers, ranges and `last`, as in 22,40-44,last; got `{part}`"
                    ));
                }
            }
        }
        Ok(show)
    }

    fn has(&self, frame: u64) -> bool {
        self.ranges.iter().any(|(a, b)| (*a..=*b).contains(&frame))
    }
}

/// Prints the frames as text: the first whole, then what changed, with a run
/// of frames in which nothing did folded into one line. Under `--show` only
/// the frames asked for, and under `--all-frames` every one, are printed whole.
struct Printer<'a> {
    opts: &'a Opts,
    own: OwnState,
    /// The last frame, changed or not.
    last: Option<Shown>,
    /// What the last run of the script printed. A frame the gate skipped did
    /// not run, so it says nothing about prints.
    last_prints: Vec<String>,
    /// Frames since the last one printed in which nothing changed.
    same: Option<(u64, u64)>,
    last_printed: u64,
    /// The last record, for `--show last`, unless it was printed.
    held: Option<Json>,
    /// How many frames there were, and whether the last one failed.
    frames: u64,
    failed: bool,
}

impl<'a> Printer<'a> {
    fn new(opts: &'a Opts, own: OwnState) -> Printer<'a> {
        Printer {
            opts,
            own,
            last: None,
            last_prints: Vec::new(),
            same: None,
            last_printed: 0,
            held: None,
            frames: 0,
            failed: false,
        }
    }

    fn frame(&mut self, record: &Json) -> Result<(), String> {
        let frame = record["frame"].as_u64().unwrap_or(0);
        self.frames = frame + 1;
        self.failed = record["error"].is_string();
        if let Some(show) = &self.opts.show {
            if show.has(frame) || self.failed {
                self.held = None;
                self.one(record);
            } else if show.last {
                self.held = Some(record.clone());
            }
            return Ok(());
        }
        if self.opts.all_frames || self.failed {
            self.flush_same();
            self.one(record);
            return Ok(());
        }
        self.changes(frame, record);
        Ok(())
    }

    /// One frame, whole.
    fn one(&self, record: &Json) {
        if self.opts.json {
            emit(&format!("{record}\n"));
            return;
        }
        let mut body = Vec::new();
        // The record of a failed frame holds none of what it drew.
        if !record["error"].is_string() {
            body = shown(record, self.opts, &self.own).whole();
        }
        body.extend(print_lines(&prints(record)));
        if let Some(error) = record["error"].as_str() {
            body.push(format!("  error {error}"));
        }
        emit_frame(&header(record), &body);
    }

    fn changes(&mut self, frame: u64, record: &Json) {
        let now = shown(record, self.opts, &self.own);
        let mut printed = Vec::new();
        if record["ran"] != false {
            let prints = prints(record);
            if prints != self.last_prints {
                printed = print_lines(&prints);
                self.last_prints = prints;
            }
        }
        let mut head = header(record);
        let mut body = match &self.last {
            None => now.whole(),
            Some(last) => {
                let (delta, whole) = (now.delta(last), now.whole());
                if !delta.is_empty() && delta.len() >= whole.len() {
                    head.push_str(" (whole)");
                    whole
                } else {
                    delta
                }
            }
        };
        body.extend(printed);
        let first = self.last.is_none();
        self.last = Some(now);
        let input = record["input"].as_array().is_some_and(|i| !i.is_empty());
        if body.is_empty() && !first && !input {
            self.same = Some((self.same.map_or(frame, |(from, _)| from), frame));
            return;
        }
        self.flush_same();
        if body.is_empty() {
            body.push(if first { "  (nothing drawn)" } else { "  (nothing changed)" }.to_string());
        }
        emit_frame(&head, &body);
        self.last_printed = frame;
    }

    fn flush_same(&mut self) {
        if let Some((first, last)) = self.same.take() {
            let frames = if first == last {
                format!("frame {first}")
            } else {
                format!("frames {first}-{last}")
            };
            emit(&format!("{frames}: same as frame {}\n", self.last_printed));
        }
    }

    fn finish(&mut self) {
        self.flush_same();
        if let Some(record) = self.held.take() {
            self.one(&record);
        }
        let Some(show) = &self.opts.show else { return };
        for (from, to) in &show.ranges {
            if *to >= self.frames && self.frames > 0 {
                let from = (*from).max(self.frames);
                let which = if from == *to { format!("frame {from}") } else { format!("frames {from}-{to}") };
                let why = if self.failed { "stopped at" } else { "ended with" };
                // Beside the records under --json, whose stdout is JSONL.
                eprintln!("{which}: not run; the run {why} frame {}", self.frames - 1);
            }
        }
    }
}

/// `frame 5: input key "down"`.
fn header(record: &Json) -> String {
    let mut out = format!("frame {}", record["frame"]);
    let input: Vec<&str> = record["input"].as_array().into_iter().flatten().filter_map(Json::as_str).collect();
    if !input.is_empty() {
        let _ = write!(out, ": input {}", input.join(", "));
    }
    out
}

fn emit_frame(header: &str, body: &[String]) {
    let mut text = format!("{header}\n");
    for line in body {
        text.push_str(line);
        text.push('\n');
    }
    emit(&text);
}

fn prints(record: &Json) -> Vec<String> {
    let prints = record["prints"].as_array().into_iter().flatten();
    prints.map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_string)).collect()
}

fn print_lines(prints: &[String]) -> Vec<String> {
    prints
        .iter()
        .map(|p| format!("  print {}", p.trim_end_matches('\n').replace('\n', "\n        ")))
        .collect()
}

/// Write `text` to stdout. A reader that went away (`| head`) ends the run
/// quietly, as it would for any command line tool.
fn emit(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    if let Err(e) = out.write_all(text.as_bytes()).and_then(|_| out.flush()) {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        eprintln!("Error: writing to stdout: {e}");
        std::process::exit(2);
    }
}

/// What a frame shows, from its record.
fn shown(record: &Json, opts: &Opts, own: &OwnState) -> Shown {
    let mut out = Shown::default();
    let mut commands = Vec::new();
    if let Some(list) = record["commands"].as_array() {
        flatten(list, &mut commands);
    }
    let problems = if opts.layout { crate::ui_layout::problems(record, &commands) } else { Vec::new() };
    for c in commands {
        let op = c["op"].as_str().unwrap_or("?");
        if op == "text" {
            out.lines.push(format!(
                "text {} at {},{} size {} width {}",
                c["text"],
                num(&c["x"]),
                num(&c["y"]),
                num(&c["size"]),
                crate::ui_layout::width(c)
            ));
        } else if opts.draw {
            let mut fields = c.as_object().cloned().unwrap_or_default();
            fields.remove("op");
            out.lines.push(format!("{op} {}", Json::Object(fields)));
        }
    }
    for t in record["targets"].as_array().into_iter().flatten().filter(|_| opts.targets) {
        out.lines.push(format!(
            "target {} at {},{} {}x{}",
            t["id"],
            num(&t["x"]),
            num(&t["y"]),
            num(&t["w"]),
            num(&t["h"])
        ));
    }
    out.lines.extend(problems);
    if let Some(focus) = record["focus"].as_str().filter(|f| !f.is_empty()) {
        out.lines.push(format!("focus {focus:?}"));
    }
    // In the record only when it is not the default one.
    if let Some(cursor) = record["cursor"].as_str() {
        out.lines.push(format!("cursor {cursor:?}"));
    }
    for (key, value) in record["state"].as_object().into_iter().flatten() {
        if let Some(name) = own.name(key) {
            out.state.push((name, value.to_string()));
        }
    }
    out
}

/// Draw commands in order, with any nested command lists (a layer, a
/// canvas) spliced in where they occur.
fn flatten<'a>(list: &'a [Json], out: &mut Vec<&'a Json>) {
    for c in list {
        out.push(c);
        if let Some(obj) = c.as_object() {
            for v in obj.values() {
                if let Some(inner) = v.as_array()
                    && inner.iter().all(|x| x.get("op").is_some())
                    && !inner.is_empty()
                {
                    flatten(inner, out);
                }
            }
        }
    }
}

/// A coordinate as written: an integer without a fraction.
fn num(v: &Json) -> String {
    match v.as_f64() {
        Some(f) if f.fract() == 0.0 => format!("{}", f as i64),
        Some(f) => format!("{f:.1}"),
        None => v.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_frame_shows_its_text_focus_and_own_state() {
        let record = serde_json::json!({
            "frame": 3,
            "commands": [
                {"op": "clear", "r": 0, "g": 0, "b": 0},
                {"op": "text", "text": "Count: 1", "x": 20, "y": 20.5, "size": 24},
            ],
            "focus": "search",
            "state": {"count": 1, "./store::form": {"a": 1}, "bloom/button::button#1/x": 0, "ui/_frame::_top": 0},
        });
        let opts = Opts { json: false, all_frames: false, draw: false, layout: false, targets: false, show: None };
        let own = OwnState { package: None };
        assert_eq!(
            shown(&record, &opts, &own).whole(),
            [
                "  text \"Count: 1\" at 20,20.5 size 24 width 115",
                "  focus \"search\"",
                "  state count=1",
                "  state store.form={\"a\":1}",
            ]
        );
    }

    #[test]
    fn own_state_is_the_projects_modules_and_no_package_or_call_path() {
        let own = OwnState { package: Some("shop".to_string()) };
        let name = |k: &str| own.name(k);
        assert_eq!(name("hits").as_deref(), Some("hits"));
        assert_eq!(name("./sub/deep::x").as_deref(), Some("sub/deep.x"));
        assert_eq!(name("../lib/a::x").as_deref(), Some("../lib/a.x"));
        assert_eq!(name("shop/store::form").as_deref(), Some("store.form"));
        for other in ["shopping/store::form", "bloom/menu::_open", "./side::panel/./side::scroll", "f/x#1"] {
            assert_eq!(name(other), None, "{other}");
        }
    }

    #[test]
    fn line_diff_keeps_order_and_repeated_lines() {
        assert_eq!(line_diff(&lines("a b c"), &lines("a b c")), Vec::<String>::new());
        assert_eq!(line_diff(&lines("a x b"), &lines("a y b")), ["  - x", "  + y"]);
        assert_eq!(line_diff(&lines("a a b"), &lines("a b")), ["  - a"]);
        assert_eq!(line_diff(&lines("a b c d"), &lines("b q c d e")), ["  - a", "  + q", "  + e"]);
        assert_eq!(line_diff(&[], &lines("a")), ["  + a"]);
    }

    #[test]
    fn a_change_deep_in_a_long_value_is_seen_and_shown() {
        let value = |end: &str| format!("[{}{end}]", "1,".repeat(400));
        let at = |end: &str| Shown { lines: Vec::new(), state: vec![("xs".to_string(), value(end))] };
        let delta = at("8").delta(&at("7"));
        assert_eq!(delta.len(), 2);
        assert!(delta[0].contains("1,7] (803 chars)"), "{delta:?}");
        assert!(delta[1].contains("1,8] (803 chars)"), "{delta:?}");
        assert!(at("7").whole()[0].ends_with("… (803 chars)"));
    }

    #[test]
    fn show_takes_frames_ranges_and_last() {
        let show = Show::parse("22, 40-44,last").unwrap();
        assert!(show.last && show.has(22) && show.has(40) && show.has(44) && !show.has(45));
        for bad in ["", "x", "5-2", "1,,2"] {
            assert!(Show::parse(bad).is_err(), "{bad}");
        }
    }
}
