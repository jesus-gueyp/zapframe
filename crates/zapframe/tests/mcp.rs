//! `zapframe mcp` end to end: JSON-RPC over the server's stdin/stdout.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

fn repo(rel: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.join(rel).to_string_lossy().into_owned()
}

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Session {
    fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_zapframe"))
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start zapframe mcp");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn send(&mut self, msg: Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{msg}").expect("write request");
        stdin.flush().expect("flush");
    }

    /// Send a request and return the response with the same id; every stdout line must be JSON.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line).expect("read response");
            assert!(n > 0, "server closed stdout before answering {method}");
            let msg: Value = serde_json::from_str(&line)
                .unwrap_or_else(|e| panic!("non-JSON on stdout ({e}): {line}"));
            if msg["id"] == json!(id) {
                return msg;
            }
        }
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let resp = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        resp.get("result")
            .cloned()
            .unwrap_or_else(|| panic!("tools/call {tool} failed: {resp}"))
    }
}

#[test]
fn mcp_serves_cli_operations_as_tools() {
    let mut s = Session::start();
    let init = s.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }),
    );
    let result = &init["result"];
    assert_eq!(result["serverInfo"]["name"], "zapframe", "{init}");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        result["instructions"]
            .as_str()
            .is_some_and(|i| i.contains("zapframe_doctor")),
        "{init}"
    );
    s.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let list = s.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().expect("tools array");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    for want in [
        "zapframe_render",
        "zapframe_sprite_preview",
        "zapframe_validate",
    ] {
        assert!(names.contains(&want), "{want} missing from {names:?}");
    }
    assert!(!names.contains(&"zapframe_mcp"), "{names:?}");
    for hidden in [
        "zapframe_agents_install",
        "zapframe_agents_uninstall",
        "zapframe_delegate",
    ] {
        assert!(
            !names.contains(&hidden),
            "{hidden} must not be a tool: {names:?}"
        );
    }
    let validate = tools
        .iter()
        .find(|t| t["name"] == "zapframe_validate")
        .expect("validate tool");
    assert_eq!(validate["inputSchema"]["required"], json!(["scene"]));
    let render = tools
        .iter()
        .find(|t| t["name"] == "zapframe_render")
        .expect("render tool");
    assert_eq!(
        render["inputSchema"]["properties"]["profile"]["enum"],
        json!(["master", "social", "draft"])
    );
    assert_eq!(
        render["inputSchema"]["properties"]["keep_work"]["type"],
        "boolean"
    );

    // The schema tool returns the same envelope as `zapframe --json schema scene`.
    let schema = s.call("zapframe_schema", json!({"name": "scene"}));
    assert_ne!(schema["isError"], true, "{schema}");
    assert_eq!(schema["structuredContent"]["ok"], true);
    let cli = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .args(["--json", "schema", "scene"])
        .output()
        .expect("run cli");
    let cli: Value = serde_json::from_slice(&cli.stdout).expect("cli envelope");
    assert_eq!(schema["structuredContent"], cli);
    let text: Value =
        serde_json::from_str(schema["content"][0]["text"].as_str().expect("text block"))
            .expect("text is JSON");
    assert_eq!(text, cli);

    let ok = s.call(
        "zapframe_validate",
        json!({"scene": repo("examples/scenes/lake-drop.json")}),
    );
    assert_ne!(ok["isError"], true, "{ok}");
    assert_eq!(ok["structuredContent"]["ok"], true);
    assert_eq!(ok["structuredContent"]["data"]["frames"], 360);

    let missing = s.call(
        "zapframe_validate",
        json!({"scene": repo("examples/scenes/does-not-exist.json")}),
    );
    assert_eq!(missing["isError"], true, "{missing}");
    assert_eq!(missing["structuredContent"]["ok"], false);
    assert_eq!(
        missing["structuredContent"]["errors"][0]["code"], "scene.io",
        "{missing}"
    );

    let bad = s.call("zapframe_validate", json!({"scene": "x", "bogus": 1}));
    assert_eq!(bad["isError"], true, "{bad}");
    let err = &bad["structuredContent"]["errors"][0];
    assert_eq!(err["code"], "mcp.invalid_params");
    assert_eq!(err["path"], "/bogus");

    let res = s.request("resources/read", json!({"uri": "zapframe://schema/scene"}));
    let contents = &res["result"]["contents"][0];
    let served: Value =
        serde_json::from_str(contents["text"].as_str().expect("text")).expect("resource is JSON");
    assert_eq!(served, cli["data"]);

    drop(s.stdin.take());
    let status = s.child.wait().expect("server exits");
    assert!(status.success(), "server exit: {status}");
}
