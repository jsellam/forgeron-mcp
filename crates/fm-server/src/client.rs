//! Talking to a project's daemon: discovery, auto-start, MCP client sessions, stop.

use crate::daemon::{DaemonError, DaemonInfo, Paths, VERSION, lock_project};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a daemon may take to start: a busy or slow machine needs more than a few seconds.
const START_LIMIT: Duration = Duration::from_secs(60);
/// How long the daemon of someone else may take to answer once ours has given up its place.
const OTHER_LIMIT: Duration = Duration::from_secs(10);
/// How long a daemon may take to save the scene and stop.
const STOP_LIMIT: Duration = Duration::from_secs(30);

/// An MCP client session with a daemon.
pub type Session = RunningService<RoleClient, ()>;

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .expect("http client")
}

/// `/health` of the daemon described by `info`.
pub async fn health(info: &DaemonInfo) -> Result<Value, String> {
    let r = http()
        .get(info.url("/health"))
        .bearer_auth(&info.token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("daemon answered {}", r.status()));
    }
    r.json().await.map_err(|e| e.to_string())
}

/// The running daemon of a project, if `daemon.json` exists and the daemon answers.
pub async fn find_running(paths: &Paths) -> Option<(DaemonInfo, Value)> {
    let info = DaemonInfo::read(paths)?;
    let h = health(&info).await.ok()?;
    Some((info, h))
}

/// Keep this process's standard streams out of the programs it starts. On Windows a child gets
/// every inheritable handle, whatever its own streams are: the daemon would hold the pipe of the
/// program that ran this command, which would then wait for the daemon to stop.
#[cfg(windows)]
fn keep_standard_streams() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        // SAFETY: only changes a flag of a handle of this process; a missing one is an error
        // that does not matter here.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Start `forgeron-mcp daemon` for a project as a detached background process.
pub fn spawn_daemon(
    project: &Path,
    idle_timeout: Option<&str>,
) -> std::io::Result<std::process::Child> {
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("daemon").arg("--project").arg(project);
    if let Some(t) = idle_timeout {
        cmd.arg("--idle-timeout").arg(t);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .current_dir(project);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group: terminal signals (Ctrl-C) do not reach the daemon.
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        keep_standard_streams();
    }
    cmd.spawn()
}

/// Find the project's daemon, starting it if needed (and `autostart`), and wait until it
/// answers. A version mismatch is reported on stderr, not fixed silently.
pub async fn ensure_daemon(
    paths: &Paths,
    autostart: bool,
    idle_timeout: Option<&str>,
) -> Result<DaemonInfo, String> {
    if let Some((info, h)) = find_running(paths).await {
        let v = h["version"].as_str().unwrap_or("?");
        if v != VERSION {
            eprintln!(
                "forgeron-mcp: the running daemon is version {v}, this binary is {VERSION}; \
run `forgeron-mcp daemon stop --project {}` to restart it with this version",
                paths.project.display()
            );
        }
        return Ok(info);
    }
    if !autostart {
        return Err(format!(
            "no daemon is running for {} (start one with `forgeron-mcp daemon start`)",
            paths.project.display()
        ));
    }
    let mut daemon = spawn_daemon(&paths.project, idle_timeout)
        .map_err(|e| format!("cannot start the daemon: {e}"))?;
    let mut deadline = Instant::now() + START_LIMIT;
    let mut ended = false;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(40)).await;
        if let Some((info, _)) = find_running(paths).await {
            return Ok(info);
        }
        // Ours stops at once when another process owns the project: a daemon that is about to
        // answer, or one that never will.
        if !ended && matches!(daemon.try_wait(), Ok(Some(_))) {
            ended = true;
            deadline = Instant::now() + OTHER_LIMIT;
        }
    }
    if !ended {
        return Err(format!(
            "the daemon did not start within {} s; see {}",
            START_LIMIT.as_secs(),
            paths.log().display()
        ));
    }
    if let Err(DaemonError::AlreadyRunning) = lock_project(paths) {
        return Err(format!(
            "another Forgeron MCP process that does not answer owns {} (probably `forgeron-mcp mcp --standalone`); \
stop it, or run it without --standalone to share the project",
            paths.project.display()
        ));
    }
    Err(format!(
        "the daemon stopped while it was starting; see {}",
        paths.log().display()
    ))
}

/// Open an MCP session with a daemon.
pub async fn connect(info: &DaemonInfo) -> Result<Session, String> {
    let cfg = StreamableHttpClientTransportConfig::with_uri(info.url("/mcp"))
        .auth_header(info.token.clone());
    let transport = StreamableHttpClientTransport::from_config(cfg);
    ().serve(transport)
        .await
        .map_err(|e| format!("cannot open an MCP session with the daemon: {e}"))
}

/// Call a tool over a session.
pub async fn call_tool(s: &Session, name: &str, args: Value) -> Result<CallToolResult, String> {
    let mut p = CallToolRequestParams::new(name.to_string());
    if let Value::Object(m) = args {
        p = p.with_arguments(m);
    }
    s.call_tool(p)
        .await
        .map_err(|e| format!("daemon call failed: {e}"))
}

/// Ask the daemon to shut down and wait until it is gone.
pub async fn stop(paths: &Paths) -> Result<Option<DaemonInfo>, String> {
    let Some((info, _)) = find_running(paths).await else {
        return Ok(None);
    };
    http()
        .post(info.url("/shutdown"))
        .bearer_auth(&info.token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + STOP_LIMIT;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if health(&info).await.is_err() && !paths.info().exists() {
            return Ok(Some(info));
        }
    }
    Err(format!(
        "the daemon did not stop within {} s",
        STOP_LIMIT.as_secs()
    ))
}
