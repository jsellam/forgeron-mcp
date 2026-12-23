//! Interface test: the stdio MCP server, driven by a scripted JSON-RPC client.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

struct Client {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
    id: u64,
}

impl Client {
    fn start(project: &std::path::Path) -> Client {
        Client::start_with(project, &[])
    }

    fn start_with(project: &std::path::Path, extra: &[&str]) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_forgeron-mcp"))
            .args(["mcp", "--standalone", "--project"])
            .arg(project)
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn forgeron-mcp");
        let out = BufReader::new(child.stdout.take().unwrap());
        Client { child, out, id: 0 }
    }

    fn send(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let msg = json!({ "jsonrpc": "2.0", "id": self.id, "method": method, "params": params });
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            assert!(self.out.read_line(&mut line).unwrap() > 0, "server closed");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == json!(self.id) {
                return v;
            }
        }
    }

    fn notify(&mut self, method: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "method": method })).unwrap();
    }

    fn call(&mut self, tool: &str, args: Value) -> (bool, Value, usize) {
        let r = self.send("tools/call", json!({ "name": tool, "arguments": args }));
        let res = &r["result"];
        let content = res["content"].as_array().unwrap();
        let body: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        let images = content.iter().filter(|c| c["type"] == "image").count();
        (res["isError"].as_bool().unwrap_or(false), body, images)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[test]
fn stdio_server_lists_and_calls_tools() {
    let dir = std::env::temp_dir().join(format!("forgeron-mcp-mcp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Client::start(&dir);
    let init = c.send("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
    assert_eq!(init["result"]["serverInfo"]["name"], "forgeron-mcp");
    c.notify("notifications/initialized");
    let list = c.send("tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for t in [
        "create_object",
        "create_box",
        "extrude",
        "render",
        "export_glb",
    ] {
        assert!(names.contains(&t), "missing {t}");
    }
    let (err, body, _) = c.call("create_object", json!({ "object": "house" }));
    assert!(!err, "{body}");
    let (err, body, _) = c.call(
        "create_box",
        json!({ "object": "house", "size": [4, 3, 4] }),
    );
    assert!(!err);
    assert_eq!(body["faces"]["top"], "0");
    let (err, body, _) = c.call(
        "extrude",
        json!({ "object": "house", "selector": "42", "distance": 1 }),
    );
    assert!(err);
    assert_eq!(body["error"]["code"], "NOT_FOUND");
    let (err, _, images) = c.call("render", json!({ "object": "house" }));
    assert!(!err);
    assert_eq!(images, 1);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tools_can_be_filtered_and_carry_hints() {
    let dir = std::env::temp_dir().join(format!("forgeron-mcp-filter-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let list = |extra: &[&str]| {
        let mut c = Client::start_with(&dir, extra);
        let init = c.send(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
        );
        c.notify("notifications/initialized");
        let tools = c.send("tools/list", json!({}))["result"]["tools"].clone();
        (
            init["result"]["instructions"].to_string(),
            tools.as_array().unwrap().clone(),
        )
    };
    let (_, all) = list(&[]);
    let (text, some) = list(&["--tools", "primitives,extrude"]);
    assert!(text.contains("lists only part"), "{text}");
    let has = |v: &[Value], n: &str| v.iter().any(|t| t["name"] == n);
    for n in [
        "create_box",
        "extrude",
        "guide",
        "batch",
        "render",
        "create_object",
    ] {
        assert!(has(&some, n), "{n}");
    }
    assert!(!has(&some, "unwrap") && !has(&some, "bevel") && has(&all, "unwrap"));
    let hint = |n: &str| all.iter().find(|t| t["name"] == n).unwrap()["annotations"].clone();
    assert_eq!(hint("render")["readOnlyHint"], true);
    assert_eq!(hint("export_glb")["readOnlyHint"], false);
    assert_eq!(hint("delete_object")["destructiveHint"], true);
    assert_eq!(hint("extrude")["destructiveHint"], false);
    let o = Command::new(env!("CARGO_BIN_EXE_forgeron-mcp"))
        .args(["mcp", "--tools", "nope", "--project"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("categories:"));
    let _ = std::fs::remove_dir_all(&dir);
}
