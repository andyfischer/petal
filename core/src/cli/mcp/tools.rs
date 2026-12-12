//! The tools `petal mcp` offers: what each one is called, what it accepts
//! and which `petal` subcommand it runs.
//!
//! The names, descriptions and input schemas are `tools.json`, served by
//! `tools/list` as written. They are the ones the TypeScript server
//! (`tools/petal-mcp.ts`) offered before these tools moved here, so a client
//! sees no difference; keep them in step with the handlers below.
//!
//! Every tool writes its snippet to a file in a fresh per-call directory and
//! runs `petal <subcommand> ... <file>` through a [`Runner`] (a child
//! process; see [`super::child`]). A failure of the program (a compile error,
//! a non-zero exit) is a tool result with `isError`, never a protocol error.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};

use super::child::{RunOutput, Runner};

/// The `tools/list` entries, as they go on the wire.
pub(super) fn tool_list() -> &'static Value {
    static TOOLS: OnceLock<Value> = OnceLock::new();
    TOOLS.get_or_init(|| {
        serde_json::from_str(include_str!("tools.json")).expect("tools.json parses")
    })
}

/// A `tools/call` answer: one text block, and whether it is an error.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ToolResult {
    pub text: String,
    pub is_error: bool,
}

impl ToolResult {
    fn error(text: impl Into<String>) -> ToolResult {
        ToolResult {
            text: text.into(),
            is_error: true,
        }
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "content": [{"type": "text", "text": self.text}],
            "isError": self.is_error,
        })
    }
}

/// A call refused before it ran: a protocol error (-32602) rather than a
/// tool result, as the MCP SDK the old server used reports these.
#[derive(Debug, PartialEq)]
pub(super) enum CallError {
    UnknownTool(String),
    InvalidArguments(String, String),
}

impl CallError {
    pub(super) fn message(&self) -> String {
        match self {
            CallError::UnknownTool(name) => format!("MCP error -32602: Tool {name} not found"),
            CallError::InvalidArguments(name, why) => {
                format!("MCP error -32602: Invalid arguments for tool {name}: {why}")
            }
        }
    }
}

/// Answer `tools/call` for tool `name` with `args`.
pub(super) fn call(name: &str, args: &Value, runner: &dyn Runner) -> Result<ToolResult, CallError> {
    let tools = tool_list().as_array().expect("tools.json is an array");
    let Some(tool) = tools.iter().find(|t| t["name"] == name) else {
        return Err(CallError::UnknownTool(name.to_string()));
    };
    let schema = &tool["inputSchema"];
    validate(args, schema, schema, "")
        .map_err(|why| CallError::InvalidArguments(name.to_string(), why))?;
    let empty = Map::new();
    let args = args.as_object().unwrap_or(&empty);
    if let Err(text) = runner.prepare() {
        return Ok(ToolResult::error(text));
    }
    let code = args.get("code").and_then(Value::as_str).unwrap_or("");
    let dir = match CallDir::new() {
        Ok(dir) => dir,
        Err(e) => {
            return Ok(ToolResult::error(format!(
                "petal mcp: could not make a temp dir: {e}"
            )));
        }
    };
    let file = dir.path.join("snippet.ptl");
    if let Err(e) = std::fs::write(&file, code) {
        return Ok(ToolResult::error(format!(
            "petal mcp: could not write the snippet: {e}"
        )));
    }
    let file = file.to_string_lossy().into_owned();
    Ok(match name {
        "TestSnippet" => test_snippet(args, code, &file, &dir.path, runner),
        "ExplainTerm" => {
            let term = str_arg(args, "term");
            petal_tool(
                runner,
                strings(&["explain", "--json", "--term", term]),
                &file,
                "",
            )
        }
        "LintSnippet" => petal_tool(
            runner,
            strings(&["lint", "--json", "--single-file"]),
            &file,
            r#"{"ok": true, "warnings": [], "findings": []}"#,
        ),
        "ShowStage" => petal_tool(runner, show_stage_args(args), &file, ""),
        "TraceEmits" => {
            let mut argv = strings(&["run", "--report", "emits", "--json"]);
            if let Some(seed) = args.get("seed") {
                argv.extend(["--seed".to_string(), js_string(seed)]);
            }
            petal_tool(runner, argv, &file, "")
        }
        "ProposeEdit" => match propose_edit_args(args) {
            Ok(argv) => petal_tool(runner, argv, &file, ""),
            Err(why) => ToolResult::error(why),
        },
        other => unreachable!("tools.json lists {other} with no handler"),
    })
}

/// The common shape: stdout (or stderr, or `fallback`) as the text, an error
/// on a non-zero exit.
fn petal_tool(
    runner: &dyn Runner,
    mut argv: Vec<String>,
    file: &str,
    fallback: &str,
) -> ToolResult {
    argv.push(file.to_string());
    let out = runner.run(&argv);
    let mut text = if !out.stdout.is_empty() {
        out.stdout
    } else if !out.stderr.is_empty() {
        out.stderr
    } else {
        fallback.to_string()
    };
    if let Some(note) = &out.note {
        text.push_str(&format!("\n\n{note}"));
    }
    ToolResult {
        text,
        is_error: out.exit_code != 0 || out.note.is_some(),
    }
}

fn test_snippet(
    args: &Map<String, Value>,
    code: &str,
    file: &str,
    dir: &Path,
    runner: &dyn Runner,
) -> ToolResult {
    let trace_file =
        (args.get("trace") == Some(&Value::Bool(true))).then(|| dir.join("trace.json"));
    let mut argv = strings(&["run"]);
    if let Some(trace) = &trace_file {
        argv.extend([
            "--record-trace".to_string(),
            trace.to_string_lossy().into_owned(),
        ]);
    }
    argv.push(file.to_string());
    let RunOutput {
        stdout,
        mut stderr,
        exit_code,
        note,
    } = runner.run(&argv);
    if let Some(note) = &note {
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        stderr.push_str(note);
    }
    // The trace file is missing when the program failed before any term ran.
    let trace = trace_file
        .and_then(|f| std::fs::read_to_string(f).ok())
        .filter(|t| !t.is_empty());

    let mut sections = vec![if stdout.is_empty() {
        "stdout: (empty)".to_string()
    } else {
        format!("stdout:\n{stdout}")
    }];
    if !stderr.is_empty() {
        sections.push(format!("stderr:\n{stderr}"));
    }
    sections.push(format!("Exit code: {exit_code}"));
    if let Some(trace) = trace {
        sections.push(format!("trace:\n{trace}"));
    }
    let mut is_error = exit_code != 0 || note.is_some();
    // `petal run` skips `test` blocks. A snippet that has some is asking for
    // their answer, so once it runs they do too.
    if !is_error && has_test_blocks(code) {
        let out = runner.run(&strings(&["test", file]));
        let mut text = out.stdout;
        for more in [Some(out.stderr), out.note.clone()].into_iter().flatten() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&more);
        }
        sections.push(format!("tests (exit code {}):\n{text}", out.exit_code));
        is_error = out.exit_code != 0 || out.note.is_some();
    }
    ToolResult {
        text: sections.join("\n\n"),
        is_error,
    }
}

/// Whether a line of `code` opens a `test "name"` block. Read off the text,
/// since the parser that counts is the child's; one in a string or a comment
/// costs a `petal test` that finds nothing.
fn has_test_blocks(code: &str) -> bool {
    code.lines().any(|line| {
        line.trim_start()
            .strip_prefix("test")
            .is_some_and(|rest| rest.starts_with([' ', '\t']) && rest.trim_start().starts_with('"'))
    })
}

fn show_stage_args(args: &Map<String, Value>) -> Vec<String> {
    let stage = str_arg(args, "stage");
    let mut argv = strings(&["show", stage]);
    let as_json = args.get("json") != Some(&Value::Bool(false));
    if as_json {
        argv.push("--json".into());
    }
    // The ir stage's text form is already user-only; its JSON form needs the flag.
    if stage == "ir" && args.get("all") == Some(&Value::Bool(true)) {
        argv.push("--all".into());
    } else if stage == "ir" && as_json {
        argv.push("--user-only".into());
    }
    argv
}

/// ProposeEdit's input as a `petal propose-edit` argv (without the file), or
/// the message for a malformed goal. The engine flag is `--v1` or nothing:
/// the CLI's default engine is the current one.
pub(super) fn propose_edit_args(input: &Map<String, Value>) -> Result<Vec<String>, String> {
    const GOAL_KEYS: [&str; 6] = ["arg", "nativeArg", "value", "field", "to", "by"];
    let single: Map<String, Value> = GOAL_KEYS
        .iter()
        .filter_map(|k| input.get(*k).map(|v| (k.to_string(), v.clone())))
        .collect();
    let has_single = single.contains_key("arg")
        || single.contains_key("nativeArg")
        || single.get("value") == Some(&Value::Bool(true));
    let listed: Vec<&Map<String, Value>> = input
        .get("goals")
        .and_then(Value::as_array)
        .map(|goals| goals.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();
    let goals: Vec<&Map<String, Value>> = if !listed.is_empty() {
        listed
    } else if has_single {
        vec![&single]
    } else {
        return Err(
            "Provide arg / nativeArg / value with to or by, or a non-empty goals array.".into(),
        );
    };

    let mut argv = strings(&["propose-edit", "--json"]);
    if input.get("engine").and_then(Value::as_str) == Some("v1") {
        argv.push("--v1".into());
    }
    let mut channel: Option<String> = None;
    let mut emit: Option<String> = None;
    for (i, g) in goals.iter().enumerate() {
        let c = g
            .get("channel")
            .or(input.get("channel"))
            .map(js_string)
            .unwrap_or_default();
        let e = g
            .get("emit")
            .or(input.get("emit"))
            .map(js_string)
            .unwrap_or_default();
        if channel.as_ref() != Some(&c) {
            argv.extend(["--channel".to_string(), c.clone()]);
        }
        if emit.as_ref() != Some(&e) {
            argv.extend(["--emit".to_string(), e.clone()]);
        }
        channel = Some(c);
        emit = Some(e);
        let is_value = g.get("value") == Some(&Value::Bool(true));
        let addresses = [g.contains_key("arg"), g.contains_key("nativeArg"), is_value]
            .iter()
            .filter(|b| **b)
            .count();
        if addresses != 1 {
            return Err(format!(
                "goal {i}: give exactly one of arg, nativeArg or value"
            ));
        }
        if let Some(k) = g.get("arg") {
            argv.extend(["--arg".to_string(), js_string(k)]);
        }
        if let Some(k) = g.get("nativeArg") {
            argv.extend(["--native-arg".to_string(), js_string(k)]);
        }
        if is_value {
            argv.push("--value".into());
        }
        if let Some(f) = g.get("field") {
            argv.extend(["--field".to_string(), js_string(f)]);
        }
        match (g.get("to"), g.get("by")) {
            (Some(to), None) => argv.extend(["--to".to_string(), js_string(to)]),
            (None, Some(by)) => argv.extend(["--by".to_string(), js_string(by)]),
            _ => return Err(format!("goal {i}: give exactly one of to or by")),
        }
    }
    let list = |key: &str| -> Vec<String> {
        input
            .get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().map(js_string).collect())
            .unwrap_or_default()
    };
    for (key, flag) in [
        ("configurable", "--configurable"),
        ("static", "--static"),
        ("allow", "--allow"),
        ("deny", "--deny"),
    ] {
        for item in list(key) {
            argv.extend([flag.to_string(), item]);
        }
    }
    let truthy = |key: &str| input.get(key) == Some(&Value::Bool(true));
    if truthy("knobStrict") || truthy("configStrict") {
        argv.push("--knob-strict".into());
    }
    if input.get("policy").and_then(Value::as_str) == Some("best_effort") {
        argv.push("--best-effort".into());
    }
    if let Some(n) = input.get("alternatives") {
        argv.extend(["--alternatives".to_string(), js_string(n)]);
    }
    if truthy("explain") {
        argv.push("--explain".into());
    }
    for (key, flag) in [
        ("tol", "--tol"),
        ("maxRuns", "--max-runs"),
        ("seed", "--seed"),
    ] {
        if let Some(v) = input.get(key) {
            argv.extend([flag.to_string(), js_string(v)]);
        }
    }
    Ok(argv)
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn str_arg<'a>(args: &'a Map<String, Value>, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A JSON scalar as JavaScript's `String(v)` spells it, so the argv matches
/// what the old server passed: `42.0` is `42`, a string is itself.
fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => i.to_string(),
            (_, Some(u), _) => u.to_string(),
            (_, _, Some(f)) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i128),
            (_, _, Some(f)) => f.to_string(),
            _ => n.to_string(),
        },
        other => other.to_string(),
    }
}

/// Check `value` against the subset of JSON Schema `tools.json` uses: type
/// (one or a list), enum, minimum, required, properties,
/// additionalProperties, items and local `$ref`s. The error names the first offending path.
fn validate(value: &Value, schema: &Value, root: &Value, path: &str) -> Result<(), String> {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let target = reference
            .strip_prefix('#')
            .and_then(|pointer| root.pointer(pointer))
            .ok_or_else(|| format!("unresolved schema reference {reference}"))?;
        return validate(value, target, root, path);
    }
    let at = if path.is_empty() {
        "arguments".to_string()
    } else {
        path.to_string()
    };
    if let Some(types) = schema.get("type") {
        let allowed: Vec<&str> = match types {
            Value::String(t) => vec![t.as_str()],
            Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        if !allowed.iter().any(|t| has_type(value, t)) {
            return Err(format!(
                "{at}: expected {}, got {}",
                allowed.join(" or "),
                type_name(value)
            ));
        }
    }
    if let Some(choices) = schema.get("enum").and_then(Value::as_array)
        && !choices.contains(value)
    {
        let names: Vec<String> = choices.iter().map(Value::to_string).collect();
        return Err(format!(
            "{at}: expected one of {}, got {value}",
            names.join(", ")
        ));
    }
    if let (Some(min), Some(n)) = (
        schema.get("minimum").and_then(Value::as_f64),
        value.as_f64(),
    ) && n < min
    {
        return Err(format!("{at}: must be at least {min}, got {value}"));
    }
    if let Some(object) = value.as_object() {
        for key in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let key = key.as_str().unwrap_or("");
            if !object.contains_key(key) {
                return Err(format!("{}: required", join(path, key)));
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (key, sub) in props {
                if let Some(v) = object.get(key) {
                    validate(v, sub, root, &join(path, key))?;
                }
            }
            // A misspelled argument must not read as one left out.
            if schema.get("additionalProperties") == Some(&Value::Bool(false))
                && let Some(key) = object.keys().find(|key| !props.contains_key(*key))
            {
                let known: Vec<&str> = props.keys().map(String::as_str).collect();
                let hint = match crate::diagnostic::closest(key, known.iter().copied(), (key.len() / 3).max(1)) {
                    Some(near) => format!("did you mean `{near}`?"),
                    None => format!("expected one of {}", known.join(", ")),
                };
                return Err(format!("{}: unknown argument; {hint}", join(path, key)));
            }
        }
    }
    if let (Some(items), Some(array)) = (schema.get("items"), value.as_array()) {
        for (i, v) in array.iter().enumerate() {
            validate(v, items, root, &join(path, &i.to_string()))?;
        }
    }
    Ok(())
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn has_type(value: &Value, t: &str) -> bool {
    match t {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_f64().is_some_and(|f| f.fract() == 0.0),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// A fresh temp directory for one call's snippet (and trace), removed on
/// drop, so a killed or panicking child leaves nothing behind.
struct CallDir {
    path: PathBuf,
}

impl CallDir {
    fn new() -> std::io::Result<CallDir> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("petal-mcp-{}-{n}", std::process::id()));
            // `create_dir` (not `_all`) fails on an existing directory, so a
            // leftover from an earlier process with this pid is skipped.
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(CallDir { path }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for CallDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn every_listed_tool_has_a_handler_and_the_six_are_listed() {
        let names: Vec<&str> = tool_list()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "TestSnippet",
                "ExplainTerm",
                "LintSnippet",
                "ShowStage",
                "TraceEmits",
                "ProposeEdit"
            ]
        );
    }

    #[test]
    fn propose_edit_builds_a_multi_goal_argv_across_emits() {
        let argv = propose_edit_args(&obj(json!({
            "channel": "shapes", "emit": 0,
            "goals": [{"arg": 1, "to": 3}, {"emit": 1, "arg": 1, "to": 5}],
        })))
        .unwrap();
        assert_eq!(
            argv,
            strings(&[
                "propose-edit",
                "--json",
                "--channel",
                "shapes",
                "--emit",
                "0",
                "--arg",
                "1",
                "--to",
                "3",
                "--emit",
                "1",
                "--arg",
                "1",
                "--to",
                "5",
            ])
        );
    }

    #[test]
    fn propose_edit_passes_no_engine_flag_unless_v1() {
        let base = json!({"channel": "s", "emit": 0, "arg": 1, "to": 42});
        let argv = propose_edit_args(&obj(base.clone())).unwrap();
        assert!(!argv.iter().any(|a| a.starts_with("--v")));
        let mut v2 = obj(base.clone());
        v2.insert("engine".into(), json!("v2"));
        assert!(
            !propose_edit_args(&v2)
                .unwrap()
                .iter()
                .any(|a| a.starts_with("--v"))
        );
        let mut v1 = obj(base);
        v1.insert("engine".into(), json!("v1"));
        assert_eq!(propose_edit_args(&v1).unwrap()[2], "--v1");
    }

    #[test]
    fn propose_edit_maps_every_option() {
        let argv = propose_edit_args(&obj(json!({
            "channel": "c", "emit": 2, "nativeArg": 1, "field": "x", "by": 2.5,
            "configurable": ["a"], "static": ["b"], "allow": ["fn:f"], "deny": ["line:3"],
            "configStrict": true, "policy": "best_effort", "alternatives": 2, "explain": true,
            "tol": 0.5, "maxRuns": 50, "seed": 7,
        })))
        .unwrap();
        assert_eq!(
            argv.join(" "),
            "propose-edit --json --channel c --emit 2 --native-arg 1 --field x --by 2.5 \
             --configurable a --static b --allow fn:f --deny line:3 --knob-strict --best-effort \
             --alternatives 2 --explain --tol 0.5 --max-runs 50 --seed 7"
        );
    }

    #[test]
    fn propose_edit_rejects_malformed_goals() {
        assert!(propose_edit_args(&obj(json!({"channel": "s", "emit": 0}))).is_err());
        assert!(propose_edit_args(&obj(json!({"channel": "s", "emit": 0, "arg": 1}))).is_err());
        assert!(
            propose_edit_args(&obj(
                json!({"channel": "s", "emit": 0, "arg": 1, "nativeArg": 1, "to": 1})
            ))
            .is_err()
        );
    }

    #[test]
    fn numbers_are_spelled_as_javascript_would() {
        assert_eq!(js_string(&json!(42)), "42");
        assert_eq!(js_string(&json!(42.0)), "42");
        assert_eq!(js_string(&json!(2.5)), "2.5");
        assert_eq!(js_string(&json!(-3)), "-3");
    }

    #[test]
    fn show_stage_picks_the_ir_view() {
        assert_eq!(
            show_stage_args(&obj(json!({"stage": "ir"}))),
            strings(&["show", "ir", "--json", "--user-only"])
        );
        assert_eq!(
            show_stage_args(&obj(json!({"stage": "ir", "all": true}))),
            strings(&["show", "ir", "--json", "--all"])
        );
        assert_eq!(
            show_stage_args(&obj(json!({"stage": "ir", "json": false}))),
            strings(&["show", "ir"])
        );
        assert_eq!(
            show_stage_args(&obj(json!({"stage": "tokens"}))),
            strings(&["show", "tokens", "--json"])
        );
    }

    #[test]
    fn arguments_are_checked_against_the_schema() {
        let schema = &tool_list()[5]["inputSchema"];
        let check = |v: Value| validate(&v, schema, schema, "");
        assert!(check(json!({"code": "", "channel": "c", "emit": 0, "arg": 1, "to": "x"})).is_ok());
        assert!(
            check(json!({"code": "", "channel": "c", "emit": 0, "goals": [{"arg": 1, "to": 2}]}))
                .is_ok()
        );
        assert_eq!(
            check(json!({"code": "", "channel": "c"})).unwrap_err(),
            "emit: required"
        );
        assert!(
            check(json!({"code": "", "channel": "c", "emit": -1}))
                .unwrap_err()
                .contains("at least 0")
        );
        assert!(
            check(json!({"code": "", "channel": "c", "emit": 1.5}))
                .unwrap_err()
                .contains("integer")
        );
        assert!(check(json!({"code": "", "channel": "c", "emit": 0, "engine": "v3"})).is_err());
        assert_eq!(
            check(json!({"code": "", "channel": "c", "emit": 0, "arg": 1, "tow": 2})).unwrap_err(),
            "tow: unknown argument; did you mean `to`?"
        );
        assert!(
            check(json!({"code": "", "channel": "c", "emit": 0, "goals": [{"arg": 1, "frob": 2}]}))
                .unwrap_err()
                .starts_with("goals.0.frob: unknown argument; expected one of")
        );
        // A goal's `arg` is a $ref to the top-level one.
        assert!(
            check(json!({"code": "", "channel": "c", "emit": 0, "goals": [{"arg": "one"}]}))
                .unwrap_err()
                .starts_with("goals.0.arg:")
        );
        assert_eq!(
            validate(&json!({}), &tool_list()[2]["inputSchema"], schema, "").unwrap_err(),
            "code: required"
        );
    }
}
