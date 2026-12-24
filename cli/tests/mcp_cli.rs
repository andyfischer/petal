//! `petal mcp` end to end: the built binary as an MCP server over stdio,
//! driven the way an agent's client drives it.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    next_id: u64,
}

impl Server {
    /// `petal mcp`, with a short per-call limit so the timeout case is quick.
    fn start(timeout_ms: u64) -> Server {
        let mut child = common::petal()
            .args(["mcp", "--timeout-ms", &timeout_ms.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start petal mcp");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Server {
            child,
            stdin,
            lines,
            next_id: 0,
        }
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    /// Send a request and return its response, which must be the next line.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(60))
            .expect("a response line");
        let response: Value = serde_json::from_str(&line).expect("stdout carries only JSON-RPC");
        assert_eq!(response["id"], id, "{response}");
        response
    }

    /// `tools/call`: (text, isError).
    fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let r = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = &r["result"];
        assert_eq!(result["content"][0]["type"], "text", "{r}");
        (
            result["content"][0]["text"].as_str().unwrap().to_string(),
            result["isError"].as_bool().unwrap(),
        )
    }

    /// Close stdin; the server must exit 0 with nothing more to say.
    fn finish(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().unwrap();
        assert!(status.success(), "petal mcp exited with {status}");
        assert!(self.lines.recv_timeout(Duration::from_secs(5)).is_err());
    }
}

#[test]
fn a_session_initializes_lists_and_calls_tools() {
    let mut s = Server::start(10_000);
    let init = s.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "petal");
    assert_eq!(init["result"]["capabilities"], json!({"tools": {}}));
    s.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let list = s.request("tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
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

    let (text, is_error) = s.call("TestSnippet", json!({"code": "print(\"hello\")"}));
    assert!(!is_error, "{text}");
    assert!(text.starts_with("stdout:\nhello\n"), "{text}");
    assert!(text.ends_with("Exit code: 0"), "{text}");

    // The snippet's `test` blocks run too, and a failing one is an error.
    let code = |want: i32| format!("print(1)\ntest \"sum\" do\n  expect(1 + 1 == {want}, \"sum\")\n");
    let (text, is_error) = s.call("TestSnippet", json!({"code": code(2)}));
    assert!(!is_error && text.contains("tests (exit code 0):"), "{text}");
    let (text, is_error) = s.call("TestSnippet", json!({"code": code(3)}));
    assert!(is_error && text.contains("tests (exit code 1):"), "{text}");

    let (text, is_error) = s.call("LintSnippet", json!({"code": "print(no_such_name)"}));
    assert!(is_error, "{text}");
    let report: Value = serde_json::from_str(&text).expect("lint --json output");
    assert_eq!(report["ok"], false, "{text}");

    let (text, is_error) = s.call("LintSnippet", json!({"code": "let x = 1\nprint(x)"}));
    assert!(!is_error, "{text}");

    let (text, is_error) = s.call("ShowStage", json!({"code": "let x = 1", "stage": "tokens"}));
    assert!(!is_error, "{text}");
    assert!(serde_json::from_str::<Value>(&text).is_ok(), "{text}");

    let r = s.request("no/such", json!({}));
    assert_eq!(r["error"]["code"], -32601);
    s.finish();
}

#[test]
fn a_snippet_that_never_ends_is_killed_and_the_server_carries_on() {
    let mut s = Server::start(1_500);
    let (text, is_error) = s.call(
        "TestSnippet",
        json!({"code": "var i = 0\nwhile true do\n  set i = i + 1\nend"}),
    );
    assert!(is_error, "{text}");
    assert!(text.contains("timed out after 1.5 s"), "{text}");
    let (text, is_error) = s.call("TestSnippet", json!({"code": "print(1 + 1)"}));
    assert!(!is_error && text.starts_with("stdout:\n2\n"), "{text}");
    s.finish();
}

// ProposeEdit through the server: what test/vitest/petal-mcp.test.ts checked
// of the TypeScript tool before it moved here.

const HELPER: &str = "import io
let gap = tunable(30.0)
fn place(i)
  return 20 + i * gap
end
for i in range(0, 4) do
  push_output(symbol(\"shapes\"), place(i))
end
";

const SKETCH: &str = "import io
let offset = 10
let x = 20
push_output(symbol(\"shapes\"), x + offset)
";

#[test]
fn propose_edit_answers_through_the_server() {
    let mut s = Server::start(30_000);
    let mut propose = |args: Value| -> Value {
        let (text, is_error) = s.call("ProposeEdit", args);
        assert!(!is_error, "{text}");
        serde_json::from_str(&text).unwrap()
    };

    // v2 solves through a helper function.
    let out = propose(json!({
        "code": HELPER, "channel": "shapes", "emit": 2, "engine": "v2",
        "nativeArg": 1, "by": 25, "explain": true,
    }));
    assert_eq!(out["engine"], "v2");
    let top = &out["alternatives"][0];
    assert_eq!(top["verified"], true);
    assert_eq!(top["changes"][0]["binding"], "gap");
    assert_eq!(top["changes"][0]["new_text"], "42.5");
    assert_eq!(top["achieved"][0].as_f64(), Some(105.0));
    assert!(!out["candidates"].as_array().unwrap().is_empty());
    assert!(!out["explain"].as_array().unwrap().is_empty());

    // Re-asking with `allow` moves the named literal instead.
    let out = propose(json!({
        "code": HELPER, "channel": "shapes", "emit": 2, "arg": 1, "to": 105, "allow": ["fn:place"],
    }));
    assert_eq!(out["alternatives"].as_array().unwrap().len(), 1);
    assert_eq!(out["alternatives"][0]["changes"][0]["function"], "place");

    // arg + to with no engine gets v2.
    let out = propose(json!({"code": SKETCH, "channel": "shapes", "emit": 0, "arg": 1, "to": 42}));
    assert_eq!(out["engine"], "v2");
    let bindings: Vec<&Value> = out["alternatives"]
        .as_array()
        .unwrap()
        .iter()
        .take(2)
        .map(|a| &a["changes"][0]["binding"])
        .collect();
    assert_eq!(bindings, [&json!("x"), &json!("offset")]);

    // best_effort: one answer, split equally between the tied literals.
    let out = propose(json!({
        "code": SKETCH, "channel": "shapes", "emit": 0, "arg": 1, "to": 42, "policy": "best_effort",
    }));
    assert_eq!(out["policy"], "best_effort");
    let mut edits: Vec<String> = out["alternatives"][0]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            format!(
                "{}: {}→{}",
                c["binding"].as_str().unwrap(),
                c["old_text"].as_str().unwrap(),
                c["new_text"].as_str().unwrap()
            )
        })
        .collect();
    edits.sort();
    assert_eq!(edits, ["offset: 10→16", "x: 20→26"]);

    // engine v1 keeps the legacy answer and shape.
    let out = propose(json!({
        "code": SKETCH, "channel": "shapes", "emit": 0, "engine": "v1", "arg": 1, "to": "42.5",
    }));
    let vars: Vec<&Value> = out["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| &p["variable"])
        .collect();
    assert_eq!(vars, [&json!("x"), &json!("offset")]);

    // A malformed goal is an error result.
    let (text, is_error) = s.call(
        "ProposeEdit",
        json!({"code": SKETCH, "channel": "shapes", "emit": 0}),
    );
    assert!(is_error);
    assert!(text.contains("non-empty goals"), "{text}");
    s.finish();
}
