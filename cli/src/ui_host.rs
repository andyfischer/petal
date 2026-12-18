//! The headless petal-ui host: `petal run --host ui-headless <app.ptl>` and
//! `petal test --host ui-headless`.
//!
//! The runner is `petal-ui-headless`'s `petal-ui-run` (its `run_cli`), so
//! every flag of that tool works here and the frames are the same. What this
//! adds is the default output: the text each frame draws, its prints, its
//! error and the entry file's `state`, with runs of identical frames folded,
//! instead of the JSONL trace (`--json` gives that).

use std::fmt::Write as _;
use std::path::PathBuf;

use petal::cli::hosts::RunHost;
use petal::env::Env;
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
    /// `--all-frames`: print every frame, also one identical to the last.
    all_frames: bool,
    /// `--draw`: every draw command, not only the text.
    draw: bool,
}

const NAME: &str = "petal run --host ui-headless";

fn run(args: &[String], include_dirs: &[PathBuf]) -> i32 {
    let mut opts = Opts {
        json: false,
        all_frames: false,
        draw: false,
    };
    let mut argv: Vec<String> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => opts.json = true,
            "--all-frames" => opts.all_frames = true,
            "--draw" => opts.draw = true,
            _ => argv.push(arg.clone()),
        }
    }
    for dir in include_dirs {
        argv.push("-I".to_string());
        argv.push(dir.display().to_string());
    }
    let mut host = petal_ui_headless::NoHost;
    let result = if opts.json {
        petal_ui_headless::run_cli::run_with_sink(NAME, &mut host, argv, None)
    } else {
        let mut printer = Printer::default();
        let mut sink = |record: &Json| printer.frame(record, &opts);
        let result =
            petal_ui_headless::run_cli::run_with_sink(NAME, &mut host, argv, Some(&mut sink));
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

/// Prints frames as text, folding a run of frames identical to the one
/// before into one line.
#[derive(Default)]
struct Printer {
    /// The last frame printed, as printed (without its header).
    last: Option<String>,
    /// Frames since then that printed the same: `(first, last)`.
    same: Option<(u64, u64)>,
    last_frame: u64,
}

impl Printer {
    fn frame(&mut self, record: &Json, opts: &Opts) -> Result<(), String> {
        let frame = record["frame"].as_u64().unwrap_or(0);
        let body = render(record, opts);
        if !opts.all_frames && self.last.as_deref() == Some(body.as_str()) {
            self.same = Some(match self.same {
                Some((first, _)) => (first, frame),
                None => (frame, frame),
            });
            return Ok(());
        }
        self.flush_same();
        emit(&format!("frame {frame}\n{body}"));
        self.last = Some(body);
        self.last_frame = frame;
        Ok(())
    }

    fn flush_same(&mut self) {
        if let Some((first, last)) = self.same.take() {
            let frames = if first == last {
                format!("frame {first}")
            } else {
                format!("frames {first}-{last}")
            };
            emit(&format!("{frames}: same as frame {}\n", self.last_frame));
        }
    }

    fn finish(&mut self) {
        self.flush_same();
    }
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

/// One frame's lines, each indented two spaces.
fn render(record: &Json, opts: &Opts) -> String {
    let mut out = String::new();
    let mut commands = Vec::new();
    if let Some(list) = record["commands"].as_array() {
        flatten(list, &mut commands);
    }
    for c in commands {
        let op = c["op"].as_str().unwrap_or("?");
        if op == "text" {
            let _ = writeln!(
                out,
                "  text {} at {},{} size {}",
                c["text"],
                num(&c["x"]),
                num(&c["y"]),
                num(&c["size"])
            );
        } else if opts.draw {
            let mut fields = c.as_object().cloned().unwrap_or_default();
            fields.remove("op");
            let _ = writeln!(out, "  {op} {}", Json::Object(fields));
        }
    }
    if let Some(targets) = record.get("targets").and_then(Json::as_array) {
        for t in targets {
            let _ = writeln!(
                out,
                "  target {} at {},{} {}x{}",
                t["id"],
                num(&t["x"]),
                num(&t["y"]),
                num(&t["w"]),
                num(&t["h"])
            );
        }
    }
    // The entry file's own `state` only: a library's (bloom's animators,
    // keyed by call path and module) is noise here, and in `--json`.
    if let Some(state) = record["state"].as_object() {
        let own: Vec<String> = state
            .iter()
            .filter(|(k, _)| !k.contains("::") && !k.contains('/') && !k.contains('#'))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        if !own.is_empty() {
            let _ = writeln!(out, "  state {}", own.join(" "));
        }
    }
    if let Some(prints) = record["prints"].as_array() {
        for p in prints {
            let line = p
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| p.to_string());
            let line = line.trim_end_matches('\n').replace('\n', "\n        ");
            let _ = writeln!(out, "  print {line}");
        }
    }
    if let Some(error) = record["error"].as_str() {
        let _ = writeln!(out, "  error {error}");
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

    fn opts() -> Opts {
        Opts {
            json: false,
            all_frames: false,
            draw: false,
        }
    }

    #[test]
    fn a_frame_renders_its_text_state_prints_and_error() {
        let record = serde_json::json!({
            "frame": 3,
            "commands": [
                {"op": "clear", "r": 0, "g": 0, "b": 0},
                {"op": "text", "text": "Count: 1", "x": 20, "y": 20.5, "size": 24},
            ],
            "state": {"count": 1, "bloom/button::button#1/x": 0},
            "prints": ["hello"],
            "error": "boom",
        });
        assert_eq!(
            render(&record, &opts()),
            "  text \"Count: 1\" at 20,20.5 size 24\n  state count=1\n  print hello\n  error boom\n"
        );
    }
}
