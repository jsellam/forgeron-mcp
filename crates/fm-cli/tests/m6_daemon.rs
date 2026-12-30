//! M6: daemon, CLI, stdio relay, multiple agents.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_forgeron-mcp");

/// A temporary project whose daemon is stopped on drop.
struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Project {
        let dir =
            std::env::temp_dir().join(format!("forgeron-mcp-m6-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Project(dir.canonicalize().unwrap())
    }
    fn cli(&self, args: &[&str]) -> Output {
        let t = Instant::now();
        let out = Command::new(BIN)
            .args(args)
            .arg("--project")
            .arg(&self.0)
            .output()
            .expect("run forgeron-mcp");
        // A daemon that holds the pipes of the command that started it keeps `output` waiting.
        let took = t.elapsed();
        assert!(took < Duration::from_secs(60), "{args:?} took {took:?}");
        out
    }
    fn ok(&self, args: &[&str]) -> String {
        let o = self.cli(args);
        assert!(
            o.status.success(),
            "forgeron-mcp {args:?} failed: {}\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    }
    fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        serde_json::from_str(&self.ok(&a)).unwrap()
    }
    fn info(&self) -> Option<Value> {
        let s = std::fs::read_to_string(self.0.join(".forgeron-mcp/daemon.json")).ok()?;
        serde_json::from_str(&s).ok()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = self.cli(&["daemon", "stop"]);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cli_calls_share_one_daemon() {
    let p = Project::new("share");
    p.ok(&["create_object", "house"]);
    let pid = p.info().expect("daemon.json")["pid"].clone();
    let out = p.ok(&[
        "create_box",
        "house",
        "--size",
        "4,3,4",
        "--center",
        "0,1.5,0",
    ]);
    assert!(out.starts_with("ok: create_box house"), "{out}");
    let top = p.json(&["describe", "house"]);
    assert_eq!(top["faces"], 6);
    p.ok(&[
        "extrude",
        "house",
        "--faces",
        "5",
        "--distance",
        "1.5",
        "--group",
        "roof",
    ]);
    let d = p.json(&["describe", "house"]);
    assert_eq!(d["faces"], 10);
    assert_eq!(
        p.info().unwrap()["pid"],
        pid,
        "the same daemon served every call"
    );
    // daemon.json is private
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(p.0.join(".forgeron-mcp/daemon.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o777, 0o600);
    }
    // errors: exit code 1, code and hint on stderr
    let o = p.cli(&["extrude", "house", "--faces", "99", "--distance", "1"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("NOT_FOUND"));
    // usage errors: exit code 2
    let o = p.cli(&["extrude", "house", "--bogus", "1"]);
    assert_eq!(o.status.code(), Some(2));
    // images go to .forgeron-mcp/renders by default, or -o
    let r = p.json(&["render", "house", "--cell-size", "128"]);
    let saved = r["images_saved"][0].as_str().unwrap();
    assert!(
        Path::new(saved).ends_with(".forgeron-mcp/renders/house-render.png"),
        "{saved}"
    );
    let out = p.0.join("h.png");
    p.ok(&["render", "house", "-o", out.to_str().unwrap()]);
    assert!(std::fs::read(&out).unwrap().starts_with(b"\x89PNG"));
    // warm calls: timed end to end (process start included)
    let mut times = Vec::new();
    for _ in 0..7 {
        let t = Instant::now();
        p.ok(&["describe", "house"]);
        times.push(t.elapsed());
    }
    times.sort();
    eprintln!(
        "warm describe (debug build): median {:?}, min {:?}",
        times[3], times[0]
    );
    // The fastest one: the others also measure the tests that run at the same time.
    assert!(times[0] < Duration::from_secs(1), "{times:?}");
}

/// A stdio MCP client over `forgeron-mcp mcp` (the relay).
struct Relay {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    id: u64,
}

impl Relay {
    fn start(project: &Path) -> Relay {
        let mut child = Command::new(BIN)
            .args(["mcp", "--project"])
            .arg(project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut r = Relay {
            child,
            stdin,
            stdout,
            id: 0,
        };
        r.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}));
        writeln!(
            r.stdin,
            "{}",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        )
        .unwrap();
        r
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
        )
        .unwrap();
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "relay closed"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == self.id {
                return v;
            }
        }
    }
    /// Call a tool; returns (is_error, json).
    fn call(&mut self, tool: &str, args: Value) -> (bool, Value) {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}));
        let res = &r["result"];
        let text = res["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"));
        (res["isError"] == true, serde_json::from_str(text).unwrap())
    }
    fn ok(&mut self, tool: &str, args: Value) -> Value {
        let (err, v) = self.call(tool, args.clone());
        assert!(!err, "{tool} {args}: {v}");
        v
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn four_agents_build_concurrently_and_the_cli_sees_them() {
    let p = Project::new("agents");
    p.ok(&["daemon", "start"]);
    let dir = p.0.clone();
    let handles: Vec<_> = (0..4)
        .map(|i| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let mut r = Relay::start(&dir);
                let tools = r.request("tools/list", json!({}));
                assert!(tools["result"]["tools"].as_array().unwrap().len() > 60);
                let o = format!("agent{i}");
                r.ok("create_object", json!({"object": o}));
                r.ok("create_box", json!({"object": o, "size": [1, 1, 1]}));
                let mut version = 0;
                for k in 0..8 {
                    let v = r.ok("extrude", json!({"object": o, "selector": {"normal": {"direction": [0, 1, 0]}}, "distance": 0.25 + k as f64 * 0.01}));
                    version = v["version"].as_u64().unwrap();
                }
                r.ok("render", json!({"object": o, "cell_size": 128}));
                // optimistic concurrency: a stale expected_version is refused
                let (err, e) = r.call("move", json!({"object": o, "selector": {"all": true}, "offset": [0, 1, 0], "expected_version": version - 1}));
                assert!(err && e["error"]["code"] == "CONFLICT", "{e}");
                (o, version)
            })
        })
        .collect();
    let results: Vec<(String, u64)> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    // every object has exactly its own history: 1 create_box + 8 extrudes
    let list = p.json(&["list_objects"]);
    for (o, version) in &results {
        let d = p.json(&["describe", o]);
        assert_eq!(d["faces"], 6 + 8 * 4, "{o}: {d}");
        assert_eq!(d["version"].as_u64().unwrap(), *version);
        assert!(list.to_string().contains(o.as_str()));
    }
    // ownership: an agent claims its object; the others (and the CLI) cannot edit it
    let mut a = Relay::start(&dir);
    let mut b = Relay::start(&dir);
    a.ok("create_object", json!({"object": "shared"}));
    a.ok("claim_object", json!({"object": "shared"}));
    a.ok("create_box", json!({"object": "shared"}));
    let (err, e) = b.call(
        "create_box",
        json!({"object": "shared", "node": "x", "parent": "shared"}),
    );
    assert!(err && e["error"]["code"] == "NOT_OWNER", "{e}");
    let o = p.cli(&["create_box", "shared", "--node", "y", "--parent", "shared"]);
    assert_eq!(o.status.code(), Some(1));
    // ...but everyone can read it, live
    assert_eq!(p.json(&["describe", "shared"])["faces"], 6);
    a.ok("release_object", json!({"object": "shared"}));
    b.ok(
        "create_box",
        json!({"object": "shared", "node": "x", "parent": "shared", "center": [3, 0, 0]}),
    );
    assert_eq!(p.json(&["describe", "shared"])["faces"], 12);
}

/// One raw HTTP request to the daemon; returns the status code.
fn http(port: u64, path: &str, headers: &[(&str, &str)]) -> u16 {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port as u16)).unwrap();
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    let _ = s.read_to_string(&mut resp);
    resp.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn daemon_requires_the_token_and_rejects_browsers() {
    let p = Project::new("auth");
    p.ok(&["daemon", "start"]);
    let info = p.info().unwrap();
    let port = info["port"].as_u64().unwrap();
    let token = info["token"].as_str().unwrap();
    let bearer = format!("Bearer {token}");
    assert_eq!(http(port, "/health", &[("Authorization", &bearer)]), 200);
    assert_eq!(http(port, "/health", &[]), 401);
    assert_eq!(
        http(port, "/health", &[("Authorization", "Bearer nope")]),
        401
    );
    assert_eq!(http(port, "/mcp", &[]), 401);
    assert_eq!(
        http(
            port,
            "/health",
            &[
                ("Authorization", &bearer),
                ("Origin", "http://evil.example")
            ]
        ),
        403
    );
    let status = p.ok(&["daemon", "status"]);
    assert!(status.starts_with("running: pid"), "{status}");
}

#[test]
fn idle_shutdown_single_instance_and_persistence() {
    let p = Project::new("idle");
    p.ok(&["daemon", "start", "--idle-timeout", "5s"]);
    p.ok(&["create_object", "crate"]);
    p.ok(&["create_box", "crate", "--size", "1,1,1"]);
    // a second daemon for the same project refuses to start
    let o = p.cli(&["daemon"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("already running"));
    // idle: the daemon saves and exits by itself
    let t = Instant::now();
    while p.info().is_some() {
        assert!(
            t.elapsed() < Duration::from_secs(60),
            "daemon did not exit when idle"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(p.cli(&["daemon", "status"]).status.code(), Some(3));
    // the next call starts a new daemon, which loads the saved scene
    assert_eq!(p.json(&["describe", "crate"])["faces"], 6);
    let log = p.ok(&["daemon", "logs"]);
    assert!(log.contains("idle for 5s"), "{log}");
}

#[test]
fn scripts_run_line_by_line() {
    let p = Project::new("script");
    let script = p.0.join("build.fm");
    std::fs::write(
        &script,
        "# a small crate\ncreate_object crate\ncreate_box crate --size 1,1,1\n\n\
paint_faces crate --selector '{\"all\":true}' --color #A0522D   # brown\n\
call describe --json '{\"object\":\"crate\"}'\n\
extrude crate --faces 99 --distance 1\ncreate_box crate --node lid --parent crate --size 1,0.1,1 --center 0,0.55,0\n",
    )
    .unwrap();
    let o = p.cli(&["run", script.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("5 command(s), 1 failed"), "{out}");
    assert_eq!(
        p.json(&["describe", "crate"])["faces"],
        6,
        "stopped at the failing line"
    );
    let o = p.cli(&["run", script.to_str().unwrap(), "--continue-on-error"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("6 command(s), 2 failed"));
    // (create_object fails the second time: the object exists)
    assert_eq!(p.json(&["describe", "crate"])["faces"], 18);
}

#[test]
#[cfg(unix)]
fn a_killed_daemon_is_replaced_and_the_agent_is_told() {
    let p = Project::new("killed");
    let mut r = Relay::start(&p.0);
    r.ok("create_object", json!({"object": "o"}));
    r.ok("create_box", json!({"object": "o"}));
    let t = Instant::now();
    while !p.0.join(".forgeron-mcp/scene/o.mfo").exists() {
        assert!(t.elapsed() < Duration::from_secs(60), "never saved");
        std::thread::sleep(Duration::from_millis(50));
    }
    let pid = p.info().unwrap()["pid"].to_string();
    assert!(
        Command::new("kill")
            .args(["-9", &pid])
            .status()
            .unwrap()
            .success()
    );
    // the next edit reaches a new daemon, is applied, and carries the notice
    let args = json!({"object": "o", "selector": {"faces": "0"}, "distance": 0.5});
    let res = r.request("tools/call", json!({"name": "extrude", "arguments": args}));
    let content = res["result"]["content"].as_array().unwrap();
    assert!(res["result"]["isError"] != true, "{res}");
    let last = content.last().unwrap()["text"].as_str().unwrap();
    assert!(last.contains("stopped unexpectedly"), "{res}");
    assert_eq!(r.ok("describe", json!({"object": "o"}))["faces"], 10);
    assert!(p.ok(&["daemon", "logs"]).contains("did not stop cleanly"));
    // a clean stop is not a crash
    p.ok(&["daemon", "stop"]);
    let res = r.request("tools/call", json!({"name": "extrude", "arguments": args}));
    assert_eq!(
        res["result"]["content"].as_array().unwrap().len(),
        1,
        "{res}"
    );
    assert_eq!(r.ok("describe", json!({"object": "o"}))["faces"], 14);
}

/// Forward connections to `port`. The answer to a request containing `cut` is lost: the
/// connection is cut once the daemon has given it, so the request has been carried out.
fn lossy_proxy(port: u16, cut: &'static str) -> u16 {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let proxy = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in l.incoming() {
            let mut client = client.unwrap();
            let Ok(mut server) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
                continue; // the daemon stopped
            };
            let (mut c2, mut s2) = (client.try_clone().unwrap(), server.try_clone().unwrap());
            let losing = Arc::new(AtomicBool::new(false));
            let lost = losing.clone();
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 65536];
                let mut answer = String::new();
                while let Ok(n) = s2.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if lost.load(Ordering::SeqCst) {
                        // The headers come first, before the tool has run.
                        answer.push_str(&String::from_utf8_lossy(&buf[..n]));
                        if answer.contains("\"result\"") {
                            break;
                        }
                    } else if c2.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = c2.shutdown(std::net::Shutdown::Both);
            });
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = client.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if String::from_utf8_lossy(&buf[..n]).contains(cut) {
                        losing.store(true, Ordering::SeqCst);
                    }
                    if server.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = server.shutdown(std::net::Shutdown::Both);
            });
        }
    });
    proxy
}

#[test]
fn an_edit_whose_answer_is_lost_is_not_applied_twice() {
    let p = Project::new("lossy");
    p.ok(&["create_object", "o"]);
    p.ok(&["create_box", "o"]);
    let file = p.0.join(".forgeron-mcp/daemon.json");
    let original = std::fs::read(&file).unwrap();
    let mut info = p.info().unwrap();
    let port = info["port"].as_u64().unwrap() as u16;
    info["port"] = json!(lossy_proxy(port, "\"extrude\""));
    std::fs::write(&file, info.to_string()).unwrap();
    let mut r = Relay::start(&p.0);
    let (err, e) = r.call(
        "extrude",
        json!({"object": "o", "selector": {"faces": "0"}, "distance": 0.5}),
    );
    // the relay recovers; the edit was applied once, not twice (14 faces)
    let faces = r.ok("describe", json!({"object": "o"}))["faces"].clone();
    std::fs::write(&file, original).unwrap();
    assert_eq!(faces, 10);
    assert!(err, "{e}");
    let msg = e["error"]["message"].as_str().unwrap();
    assert!(msg.contains("may or may not"), "{e}");
}

#[test]
fn standalone_refuses_a_project_already_in_use() {
    let p = Project::new("lock");
    p.ok(&["daemon", "start"]);
    let o = p.cli(&["mcp", "--standalone"]);
    assert_eq!(o.status.code(), Some(1));
    let e = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(e.contains("without --standalone"), "{e}");
}
