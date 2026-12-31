//! The daemon (§15.2): one process per project owning the scene, serving MCP Streamable
//! HTTP on 127.0.0.1 with a bearer token, plus a tiny lifecycle API (`/health`,
//! `/shutdown`) behind the same token.

use crate::mcp::McpHandler;
use bytes::Bytes;
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Files of a project's `.forgeron-mcp` directory (§16).
#[derive(Debug, Clone)]
pub struct Paths {
    pub project: PathBuf,
    pub dir: PathBuf,
}

impl Paths {
    pub fn new(project: &Path) -> Paths {
        Paths {
            project: project.to_path_buf(),
            dir: project.join(".forgeron-mcp"),
        }
    }
    pub fn info(&self) -> PathBuf {
        self.dir.join("daemon.json")
    }
    /// Address of the live preview, for pages that outlive the daemon.
    pub fn preview(&self) -> PathBuf {
        self.dir.join("preview.json")
    }
    pub fn lock(&self) -> PathBuf {
        self.dir.join("daemon.lock")
    }
    pub fn log(&self) -> PathBuf {
        self.dir.join("logs").join("daemon.log")
    }
    pub fn renders(&self) -> PathBuf {
        self.dir.join("renders")
    }
}

/// Contents of `.forgeron-mcp/daemon.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DaemonInfo {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub version: String,
    /// Unix time in seconds.
    pub started_at: u64,
    /// The previous daemon did not stop cleanly: its last few seconds of edits may be lost.
    #[serde(default)]
    pub after_crash: bool,
}

impl DaemonInfo {
    pub fn read(paths: &Paths) -> Option<DaemonInfo> {
        let s = std::fs::read_to_string(paths.info()).ok()?;
        serde_json::from_str(&s).ok()
    }
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

/// Daemon options (`forgeron-mcp daemon`).
#[derive(Debug, Clone)]
pub struct DaemonOptions {
    pub project: PathBuf,
    pub port: u16,
    /// Exit after this long without requests; `None` never.
    pub idle_timeout: Option<Duration>,
}

/// Parse "30m", "45s", "2h", "1d" or plain seconds; "0" / "off" / "never" disable.
pub fn parse_duration(s: &str) -> Result<Option<Duration>, String> {
    let s = s.trim();
    if matches!(s, "0" | "off" | "never" | "none") {
        return Ok(None);
    }
    let (num, unit) = s.split_at(
        s.find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(s.len()),
    );
    let n: f64 = num
        .parse()
        .map_err(|_| format!("invalid duration '{s}' (use e.g. 30m, 90s, 2h)"))?;
    let mult = match unit {
        "" | "s" => 1.0,
        "ms" => 0.001,
        "m" | "min" => 60.0,
        "h" => 3600.0,
        "d" => 86400.0,
        _ => return Err(format!("invalid duration unit in '{s}' (use s, m, h or d)")),
    };
    Ok(Some(Duration::from_secs_f64(n * mult)))
}

/// Append-only log file (`.forgeron-mcp/logs/daemon.log`, rotated at 5 MB). The daemon
/// never writes to stdout.
#[derive(Clone)]
pub struct Log(Arc<Mutex<Option<std::fs::File>>>);

impl Log {
    pub fn open(path: &Path) -> Log {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::metadata(path).is_ok_and(|m| m.len() > 5 * 1024 * 1024) {
            let _ = std::fs::rename(path, path.with_extension("log.1"));
        }
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok();
        Log(Arc::new(Mutex::new(f)))
    }
    pub fn line(&self, msg: impl AsRef<str>) {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        if let Some(f) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = writeln!(
                f,
                "{}.{:03} {}",
                t.as_secs(),
                t.subsec_millis(),
                msg.as_ref()
            );
        }
    }
}

/// 32 random bytes as hex.
pub fn new_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS random number generator");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Write a file readable by the user only (0600 on Unix), atomically.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fm_tools::exports::replace_file(&tmp, path)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

type Body = BoxBody<Bytes, Infallible>;

fn text(status: StatusCode, msg: impl Into<String>) -> Response<Body> {
    let body = serde_json::json!({ "error": msg.into() }).to_string();
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body)).boxed())
        .unwrap()
}

struct State {
    token: String,
    mcp: StreamableHttpService<McpHandler, LocalSessionManager>,
    engine: Arc<fm_tools::Engine>,
    started: Instant,
    started_at: u64,
    port: u16,
    project: PathBuf,
    idle_timeout: Option<Duration>,
    /// Milliseconds since `started` of the last request start or end.
    last_activity: AtomicU64,
    active: AtomicUsize,
    shutdown: CancellationToken,
    log: Log,
}

impl State {
    fn touch(&self) {
        self.last_activity
            .store(self.started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

/// Decrements the active-request count when a request finishes.
struct ActiveGuard(Arc<State>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.touch();
        self.0.active.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn handle(state: Arc<State>, req: Request<Incoming>) -> Result<Response<Body>, Infallible> {
    // Browsers attach Origin; Forgeron MCP clients never do. Rejecting it blocks web pages
    // (DNS rebinding, cross-site requests) from reaching the daemon.
    if req.headers().contains_key(http::header::ORIGIN) {
        state.log.line(format!(
            "rejected {} {}: Origin header",
            req.method(),
            req.uri().path()
        ));
        return Ok(text(
            StatusCode::FORBIDDEN,
            "requests from web browsers are not accepted",
        ));
    }
    let authorized = req
        .headers()
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| constant_time_eq(t.as_bytes(), state.token.as_bytes()));
    if !authorized {
        state.log.line(format!(
            "rejected {} {}: missing or wrong token",
            req.method(),
            req.uri().path()
        ));
        return Ok(text(
            StatusCode::UNAUTHORIZED,
            "missing or wrong bearer token (see .forgeron-mcp/daemon.json)",
        ));
    }
    state.active.fetch_add(1, Ordering::Relaxed);
    state.touch();
    let _guard = ActiveGuard(state.clone());
    let path = req.uri().path().to_string();
    let resp = match (req.method().as_str(), path.as_str()) {
        (_, "/mcp") => state.mcp.handle(req).await,
        ("GET", "/health") => {
            let body = serde_json::json!({
                "name": "forgeron-mcp",
                "version": VERSION,
                "pid": std::process::id(),
                "port": state.port,
                "project": state.project.display().to_string(),
                "started_at": state.started_at,
                "uptime_s": state.started.elapsed().as_secs(),
                "idle_timeout_s": state.idle_timeout.map(|d| d.as_secs()),
                "objects": state.engine.object_names().len(),
            });
            Response::builder()
                .header("content-type", "application/json")
                .body(Full::new(Bytes::from(body.to_string())).boxed())
                .unwrap()
        }
        ("POST", "/shutdown") => {
            state.log.line("shutdown requested");
            state.shutdown.cancel();
            text(StatusCode::OK, "shutting down")
        }
        _ => text(StatusCode::NOT_FOUND, format!("no such endpoint {path}")),
    };
    Ok(resp)
}

/// Why the daemon could not start.
#[derive(Debug)]
pub enum DaemonError {
    AlreadyRunning,
    Io(String),
}

impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DaemonError::AlreadyRunning => {
                write!(f, "a daemon is already running for this project")
            }
            DaemonError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// Take the project's exclusive lock, held until the file is dropped: only one process
/// (a daemon or `mcp --standalone`) may own a project's scene, or they would overwrite
/// each other's files.
pub fn lock_project(paths: &Paths) -> Result<std::fs::File, DaemonError> {
    std::fs::create_dir_all(&paths.dir)
        .map_err(|e| DaemonError::Io(format!("cannot create {}: {e}", paths.dir.display())))?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths.lock())
        .map_err(|e| DaemonError::Io(format!("cannot open {}: {e}", paths.lock().display())))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => Err(DaemonError::AlreadyRunning),
        Err(std::fs::TryLockError::Error(e)) => Err(DaemonError::Io(format!(
            "cannot lock {}: {e}",
            paths.lock().display()
        ))),
    }
}

/// Run the daemon in the foreground until shutdown (idle timeout, `/shutdown`, or a
/// termination signal). Must be called from a multi-threaded tokio runtime.
pub async fn run(opts: DaemonOptions) -> Result<(), DaemonError> {
    let paths = Paths::new(&opts.project);
    // Single instance per project, for the process lifetime.
    let lock = lock_project(&paths)?;
    // A daemon removes its daemon.json when it stops; one left behind (we hold the lock, so
    // its owner is gone) means a crash, a kill or a power cut.
    let after_crash = paths.info().exists();
    let log = Log::open(&paths.log());
    {
        // stderr goes nowhere in the background: keep panics in the log.
        let lg = log.clone();
        std::panic::set_hook(Box::new(move |p| {
            lg.line(format!("panic: {p}"));
            eprintln!("{p}");
        }));
    }
    if after_crash {
        log.line("the previous daemon did not stop cleanly; its last edits may be lost");
    }
    let engine = Arc::new(fm_tools::Engine::new(fm_tools::EngineConfig::new(
        &opts.project,
    )));
    let lg = log.clone();
    let (store, errors) = fm_tools::Store::attach_with_log(&engine, move |m| lg.line(m));
    for e in errors {
        log.line(format!("skipped a scene file: {}", e.message));
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", opts.port))
        .await
        .map_err(|e| DaemonError::Io(format!("cannot listen on 127.0.0.1:{}: {e}", opts.port)))?;
    let port = listener
        .local_addr()
        .map_err(|e| DaemonError::Io(e.to_string()))?
        .port();
    let token = new_token();
    let started_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let info = DaemonInfo {
        pid: std::process::id(),
        port,
        token: token.clone(),
        version: VERSION.to_string(),
        started_at,
        after_crash,
    };
    write_private(
        &paths.info(),
        serde_json::to_string_pretty(&info).unwrap().as_bytes(),
    )
    .map_err(|e| DaemonError::Io(format!("cannot write {}: {e}", paths.info().display())))?;
    log.line(format!(
        "daemon {VERSION} started: pid {} port {port} project {}",
        info.pid,
        opts.project.display()
    ));

    let shutdown = CancellationToken::new();
    let registry = Arc::new(fm_tools::registry());
    let handler = McpHandler::new(engine.clone(), registry);
    let config =
        StreamableHttpServerConfig::default().with_cancellation_token(shutdown.child_token());
    let mcp = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let state = Arc::new(State {
        token,
        mcp,
        engine: engine.clone(),
        started: Instant::now(),
        started_at,
        port,
        project: opts.project.clone(),
        idle_timeout: opts.idle_timeout,
        last_activity: AtomicU64::new(0),
        active: AtomicUsize::new(0),
        shutdown: shutdown.clone(),
        log: log.clone(),
    });

    // Web preview, started by the first `preview` call (or now, at the previous daemon's
    // address); a watched page counts as activity.
    {
        let st = Arc::downgrade(&state);
        crate::preview::PreviewServer::new(
            &engine,
            tokio::runtime::Handle::current(),
            shutdown.child_token(),
        )
        .remember(paths.preview())
        .on_activity(move || {
            if let Some(s) = st.upgrade() {
                s.touch();
            }
        })
        .install();
    }

    // Idle shutdown.
    if let Some(idle) = opts.idle_timeout {
        let st = state.clone();
        tokio::spawn(async move {
            let tick = (idle / 4).clamp(Duration::from_millis(100), Duration::from_secs(5));
            loop {
                tokio::time::sleep(tick).await;
                let last = Duration::from_millis(st.last_activity.load(Ordering::Relaxed));
                if st.active.load(Ordering::Relaxed) == 0
                    && st.started.elapsed().saturating_sub(last) >= idle
                {
                    st.log
                        .line(format!("idle for {}s: shutting down", idle.as_secs()));
                    st.shutdown.cancel();
                    break;
                }
            }
        });
    }
    // Termination signals; SIGHUP is ignored (the daemon outlives its terminal).
    {
        let sd = shutdown.clone();
        let lg = log.clone();
        tokio::spawn(async move {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let mut term = signal(SignalKind::terminate()).expect("signal handler");
                let mut int = signal(SignalKind::interrupt()).expect("signal handler");
                let mut hup = signal(SignalKind::hangup()).expect("signal handler");
                loop {
                    tokio::select! {
                        _ = term.recv() => break,
                        _ = int.recv() => break,
                        _ = hup.recv() => continue,
                    }
                }
            }
            #[cfg(not(unix))]
            {
                let _ = tokio::signal::ctrl_c().await;
            }
            lg.line("termination signal");
            sd.cancel();
        });
    }

    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                let st = state.clone();
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req| handle(st.clone(), req));
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        }
    }
    // Persist, then remove daemon.json only if it is still ours.
    let flush = tokio::task::spawn_blocking(move || store.flush(true));
    let _ = flush.await;
    if DaemonInfo::read(&paths).is_some_and(|i| i.pid == std::process::id() && i.port == port) {
        let _ = std::fs::remove_file(paths.info());
    }
    log.line("daemon stopped");
    drop(lock);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(
            parse_duration("30m").unwrap(),
            Some(Duration::from_secs(1800))
        );
        assert_eq!(parse_duration("90").unwrap(), Some(Duration::from_secs(90)));
        assert_eq!(
            parse_duration("1.5h").unwrap(),
            Some(Duration::from_secs(5400))
        );
        assert_eq!(parse_duration("off").unwrap(), None);
        assert!(parse_duration("3 weeks").is_err());
    }

    #[test]
    fn tokens_are_random_hex() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
