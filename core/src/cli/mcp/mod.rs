//! `petal mcp`: a Model Context Protocol server over stdio, offering the
//! language tools (run, lint, explain, dump a stage, trace emits, propose an
//! edit) to coding agents. See docs/dev/mcp-server.md.
//!
//! The transport is MCP's stdio one: one JSON-RPC 2.0 message per line in
//! each direction, nothing but protocol messages on stdout. The loop is
//! [`serve`], generic over its reader and writer so tests drive it without a
//! process. Requests other than `tools/call` are answered in order; each
//! `tools/call` runs on its own thread (a call may take its full timeout), so
//! several calls proceed at once, as they did in the TypeScript server these
//! tools came from. At end of input the loop waits for calls in flight, then
//! returns.
//!
//! Each tool call runs as a child process of this binary (see [`child`]):
//! a snippet that loops, panics or prints without end is killed, and the
//! server carries on.

mod child;
mod tools;

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use child::{ChildRunner, Runner};

/// The arguments of `petal mcp`.
#[derive(Default, Debug)]
pub struct McpOpts {
    /// Per-call limit in milliseconds (hidden `--timeout-ms`, for tests);
    /// [`DEFAULT_TIMEOUT`] when absent.
    pub timeout_ms: Option<u64>,
    /// `--rebuild <Cargo.toml>`: `cargo build` this manifest before every
    /// call (for a server started from a checkout with `cargo run`).
    pub rebuild: Option<PathBuf>,
}

/// What one call may take: the same 10 s the TypeScript server allowed.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// What a call's stdout (and, separately, stderr) may hold before the child
/// is killed: Node's default `maxBuffer`, which bounded the old server.
const MAX_OUTPUT: usize = 1024 * 1024;

/// The protocol versions this server speaks, newest first. A client asking
/// for one of them gets it; any other request gets the first, as the spec
/// says (the client then decides whether it can go on). Nothing this server
/// does differs between them: tools/list and tools/call are the same in each.
const PROTOCOL_VERSIONS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

pub(super) fn handle_mcp(opts: &McpOpts) {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => super::die_plain(&format!("mcp: cannot find this executable: {e}")),
    };
    let runner = ChildRunner {
        exe,
        timeout: opts
            .timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_TIMEOUT),
        max_output: MAX_OUTPUT,
        rebuild: opts.rebuild.clone(),
    };
    if let Err(e) = serve(io::stdin().lock(), io::stdout(), &runner)
        && e.kind() != io::ErrorKind::BrokenPipe
    {
        super::die_plain(&format!("mcp: {e}"));
    }
}

/// Serve MCP: read messages from `reader` until end of input, write the
/// answers to `writer`. Returns once every call in flight has answered.
pub(crate) fn serve<R: BufRead, W: Write + Send>(
    mut reader: R,
    writer: W,
    runner: &dyn Runner,
) -> io::Result<()> {
    let out = Mutex::new(writer);
    thread::scope(|scope| {
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                return Ok(());
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let message: Value = match serde_json::from_str(text) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("petal mcp: malformed message: {e}");
                    send(
                        &out,
                        &error_response(Value::Null, PARSE_ERROR, "Parse error"),
                    )?;
                    continue;
                }
            };
            if let Value::Array(batch) = message {
                // JSON-RPC batches (dropped from MCP in 2025-06-18, but cheap
                // to honour): answered together, in order, once all are done.
                if batch.is_empty() {
                    send(
                        &out,
                        &error_response(Value::Null, INVALID_REQUEST, "Invalid Request"),
                    )?;
                    continue;
                }
                let answers: Vec<Value> = batch
                    .into_iter()
                    .filter_map(|m| answer(m, runner))
                    .collect();
                if !answers.is_empty() {
                    send(&out, &Value::Array(answers))?;
                }
                continue;
            }
            if message.get("method").and_then(Value::as_str) == Some("tools/call")
                && message.get("id").is_some()
            {
                let out = &out;
                scope.spawn(move || {
                    if let Some(response) = answer(message, runner) {
                        let _ = send(out, &response);
                    }
                });
                continue;
            }
            if let Some(response) = answer(message, runner) {
                send(&out, &response)?;
            }
        }
    })
}

/// The response to one message, or `None` for a notification or a response
/// (neither is answered).
fn answer(message: Value, runner: &dyn Runner) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "Invalid Request",
        ));
    };
    let id = object.get("id").cloned();
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        // A response to a request of ours (we send none), or junk.
        if object.contains_key("result") || object.contains_key("error") {
            return None;
        }
        return Some(error_response(
            id.unwrap_or(Value::Null),
            INVALID_REQUEST,
            "Invalid Request",
        ));
    };
    // Notifications (`notifications/initialized`, `notifications/cancelled`,
    // ...) need no answer and change nothing here.
    let id = id?;
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    Some(match handle_request(method, &params, runner) {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => error_response(id, code, &message),
    })
}

fn handle_request(
    method: &str,
    params: &Value,
    runner: &dyn Runner,
) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "petal", "version": env!("CARGO_PKG_VERSION")},
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools::tool_list()})),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Err((
                    INVALID_PARAMS,
                    "MCP error -32602: tools/call needs a tool name".into(),
                ));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match tools::call(name, &args, runner) {
                Ok(result) => Ok(result.to_json()),
                Err(e) => Err((INVALID_PARAMS, e.message())),
            }
        }
        _ => Err((METHOD_NOT_FOUND, "Method not found".into())),
    }
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Write one message as one line. The lock keeps concurrent calls' answers
/// from interleaving.
fn send<W: Write>(out: &Mutex<W>, message: &Value) -> io::Result<()> {
    let mut line = serde_json::to_string(message).expect("a Value serializes");
    line.push('\n');
    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
    out.write_all(line.as_bytes())?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::child::RunOutput;
    use super::*;

    /// A runner that records each argv (and the snippet file's text) and
    /// answers with canned output.
    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<(Vec<String>, String)>>,
        output: RunOutput,
    }

    impl Runner for Fake {
        fn run(&self, args: &[String]) -> RunOutput {
            let file = args.last().unwrap();
            let code = std::fs::read_to_string(file).unwrap_or_default();
            self.calls.lock().unwrap().push((args.to_vec(), code));
            self.output.clone()
        }
    }

    /// Feed `lines` to the server; return each line it wrote, parsed.
    fn session(lines: &[&str], runner: &Fake) -> Vec<Value> {
        let input = lines.iter().map(|l| format!("{l}\n")).collect::<String>();
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output, runner).unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn one(line: &str, runner: &Fake) -> Value {
        let mut answers = session(&[line], runner);
        assert_eq!(answers.len(), 1, "{answers:?}");
        answers.remove(0)
    }

    #[test]
    fn initialize_echoes_a_known_version_and_names_the_server() {
        let r = one(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
            &Fake::default(),
        );
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r["result"]["capabilities"], json!({"tools": {}}));
        assert_eq!(r["result"]["serverInfo"]["name"], "petal");
        assert_eq!(
            r["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
    }

    #[test]
    fn initialize_answers_an_unknown_version_with_the_newest() {
        let r = one(
            r#"{"jsonrpc":"2.0","id":"a","method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#,
            &Fake::default(),
        );
        assert_eq!(r["id"], "a");
        assert_eq!(r["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[test]
    fn notifications_get_no_answer_and_ping_gets_an_empty_result() {
        let answers = session(
            &[
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            ],
            &Fake::default(),
        );
        assert_eq!(
            answers,
            vec![json!({"jsonrpc": "2.0", "id": 2, "result": {}})]
        );
    }

    #[test]
    fn tools_list_offers_every_tool() {
        let r = one(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            &Fake::default(),
        );
        let names: Vec<&str> = r["result"]["tools"]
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
                "ProposeEdit",
                "SessionStart",
                "SessionRead",
                "SessionEdit",
                "SessionWrite",
                "SessionStatus",
                "SessionCommit",
                "SessionDiff",
                "SessionInterfere",
            ]
        );
        assert_eq!(
            r["result"]["tools"][0]["inputSchema"]["required"],
            json!(["code"])
        );
    }

    #[test]
    fn a_tool_call_runs_the_subcommand_on_a_temp_file() {
        let fake = Fake {
            output: RunOutput {
                stdout: "hi\n".into(),
                ..RunOutput::default()
            },
            ..Fake::default()
        };
        let r = one(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"TestSnippet","arguments":{"code":"print(\"hi\")"}}}"#,
            &fake,
        );
        assert_eq!(
            r["result"],
            json!({"content": [{"type": "text", "text": "stdout:\nhi\n\n\nExit code: 0"}], "isError": false})
        );
        let calls = fake.calls.lock().unwrap();
        let (argv, code) = &calls[0];
        assert_eq!(argv[0], "run");
        assert!(argv[1].ends_with("snippet.ptl"));
        assert_eq!(code, "print(\"hi\")");
        // The per-call directory is gone once the call has answered.
        assert!(!std::path::Path::new(&argv[1]).parent().unwrap().exists());
    }

    #[test]
    fn a_failing_program_is_an_error_result_not_a_protocol_error() {
        let fake = Fake {
            output: RunOutput {
                stdout: "{\"phase\": \"parse\"}\n".into(),
                exit_code: 1,
                ..RunOutput::default()
            },
            ..Fake::default()
        };
        let r = one(
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"LintSnippet","arguments":{"code":"let = ="}}}"#,
            &fake,
        );
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(
            r["result"]["content"][0]["text"],
            "{\"phase\": \"parse\"}\n"
        );
        assert_eq!(
            fake.calls.lock().unwrap()[0].0[..3],
            ["lint", "--json", "--single-file"]
        );
    }

    #[test]
    fn a_timed_out_call_says_so() {
        let fake = Fake {
            output: RunOutput {
                exit_code: 1,
                note: Some("petal mcp: timed out after 10 s; the process was killed".into()),
                ..RunOutput::default()
            },
            ..Fake::default()
        };
        let r = one(
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"ExplainTerm","arguments":{"code":"x","term":"x"}}}"#,
            &fake,
        );
        assert_eq!(r["result"]["isError"], true);
        assert!(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("timed out")
        );
    }

    #[test]
    fn a_malformed_goal_is_an_error_result_and_runs_nothing() {
        let fake = Fake::default();
        let r = one(
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"ProposeEdit","arguments":{"code":"x","channel":"c","emit":0,"arg":1}}}"#,
            &fake,
        );
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(
            r["result"]["content"][0]["text"],
            "goal 0: give exactly one of to or by"
        );
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn an_unknown_tool_or_bad_arguments_are_invalid_params() {
        let fake = Fake::default();
        let r = one(
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"Nope","arguments":{}}}"#,
            &fake,
        );
        assert_eq!(
            r["error"],
            json!({"code": -32602, "message": "MCP error -32602: Tool Nope not found"})
        );
        let r = one(
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"LintSnippet","arguments":{}}}"#,
            &fake,
        );
        assert_eq!(r["error"]["code"], -32602);
        assert_eq!(
            r["error"]["message"],
            "MCP error -32602: Invalid arguments for tool LintSnippet: code: required"
        );
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn an_unknown_method_is_method_not_found() {
        let r = one(
            r#"{"jsonrpc":"2.0","id":10,"method":"resources/list"}"#,
            &Fake::default(),
        );
        assert_eq!(
            r,
            json!({"jsonrpc": "2.0", "id": 10, "error": {"code": -32601, "message": "Method not found"}})
        );
    }

    #[test]
    fn malformed_json_is_a_parse_error_and_the_server_goes_on() {
        let answers = session(
            &["not json", r#"{"jsonrpc":"2.0","id":11,"method":"ping"}"#],
            &Fake::default(),
        );
        assert_eq!(
            answers,
            vec![
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}}),
                json!({"jsonrpc": "2.0", "id": 11, "result": {}}),
            ]
        );
    }

    #[test]
    fn a_message_that_is_no_request_is_invalid() {
        let r = one(r#"[1]"#, &Fake::default());
        assert_eq!(r[0]["error"]["code"], -32600);
        let r = one(r#"{"jsonrpc":"2.0","id":12}"#, &Fake::default());
        assert_eq!(r["error"]["code"], -32600);
    }

    #[test]
    fn end_of_input_ends_the_session_cleanly() {
        assert!(session(&[], &Fake::default()).is_empty());
        // A last line without its newline is still read.
        let mut output = Vec::new();
        serve(
            &br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#[..],
            &mut output,
            &Fake::default(),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n"
        );
    }
}
