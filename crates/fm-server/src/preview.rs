//! Live web preview: a read-only HTTP server on 127.0.0.1, started on the first
//! `preview` call, serving a three.js viewer and the scene as GLB built in memory. Open
//! pages hold an event stream (`api/events`), so they learn of each edit as it happens.
//!
//! Every URL lives under a random token (`http://127.0.0.1:<port>/<token>/`), and the
//! Host header must name the loopback address, so other web pages (DNS rebinding,
//! cross-site requests) cannot read the scene.

use bytes::Bytes;
use fm_tools::{Engine, PreviewHost};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::{Frame, Incoming};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
pub use tokio_util::sync::CancellationToken;

const INDEX_HTML: &str = include_str!("../web/index.html");
const VIEWER_JS: &str = include_str!("../web/viewer.js");
/// "Studio Kontrast 04" by Grzegorz Wronkowski, Poly Haven, CC0.
const PHOTO_STUDIO: &[u8] = include_bytes!("../web/photo-studio.hdr");

type Body = BoxBody<Bytes, Infallible>;
type OnActivity = Arc<dyn Fn() + Send + Sync>;

/// Silence on an event stream before a keepalive, which also detects closed pages.
const KEEPALIVE: Duration = Duration::from_secs(10);
/// Edits sent to a page that connects.
const RECENT: usize = 50;
/// A page closes its stream while its tab is hidden: it still counts as open for this long.
const HIDDEN: Duration = Duration::from_secs(30 * 60);

/// The preview server of one engine. Install it with [`PreviewServer::install`]; it
/// binds a port only when the `preview` tool first asks for its URL, or at once when a
/// previous process of the project had one (see [`PreviewServer::remember`]).
pub struct PreviewServer {
    engine: Weak<Engine>,
    handle: tokio::runtime::Handle,
    shutdown: CancellationToken,
    on_activity: Option<OnActivity>,
    address_file: Option<PathBuf>,
    url: Mutex<Option<String>>,
    pages: Arc<Pages>,
}

/// The open pages.
struct Pages {
    /// Wakes the event streams.
    changed: watch::Sender<()>,
    open: AtomicUsize,
    last_closed: Mutex<Option<Instant>>,
}

/// Counts an event stream as an open page while it lives.
struct OpenPage(Arc<Pages>);

impl OpenPage {
    fn new(pages: &Arc<Pages>) -> OpenPage {
        pages.open.fetch_add(1, Ordering::Relaxed);
        OpenPage(pages.clone())
    }
}

impl Drop for OpenPage {
    fn drop(&mut self) {
        let mut t = self.0.last_closed.lock().unwrap_or_else(|e| e.into_inner());
        *t = Some(Instant::now());
        self.0.open.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Where the server listens, kept in `.forgeron-mcp/preview.json` so that open pages find the
/// next process of the project at the same address.
#[derive(Serialize, Deserialize)]
struct Address {
    port: u16,
    token: String,
}

impl Address {
    fn read(path: &Path) -> Option<Address> {
        let a: Address = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let hex = a.token.bytes().all(|b| b.is_ascii_hexdigit());
        (a.port != 0 && a.token.len() == 32 && hex).then_some(a)
    }
}

struct Shared {
    engine: Weak<Engine>,
    token: String,
    port: u16,
    /// Tells a page that the process changed, and with it the numbering of the edits.
    instance: String,
    on_activity: Option<OnActivity>,
    pages: Arc<Pages>,
    shutdown: CancellationToken,
}

impl PreviewServer {
    /// `handle` runs the server; `shutdown` stops it.
    pub fn new(
        engine: &Arc<Engine>,
        handle: tokio::runtime::Handle,
        shutdown: CancellationToken,
    ) -> PreviewServer {
        PreviewServer {
            engine: Arc::downgrade(engine),
            handle,
            shutdown,
            on_activity: None,
            address_file: None,
            url: Mutex::new(None),
            pages: Arc::new(Pages {
                changed: watch::Sender::new(()),
                open: AtomicUsize::new(0),
                last_closed: Mutex::new(None),
            }),
        }
    }

    /// Keep the address in `path` and take it again in the next process, so that a page
    /// left open reconnects. Another port and token are used if that port is taken.
    pub fn remember(mut self, path: PathBuf) -> Self {
        self.address_file = Some(path);
        self
    }

    /// Called while a page is open and visible (the daemon counts it as activity,
    /// so a watched preview keeps the daemon alive).
    pub fn on_activity(mut self, f: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_activity = Some(Arc::new(f));
        self
    }

    /// Make this server the engine's preview host.
    pub fn install(self) -> Arc<PreviewServer> {
        let s = Arc::new(self);
        if let Some(e) = s.engine.upgrade() {
            e.set_preview_host(s.clone());
        }
        if s.address_file.as_deref().is_some_and(Path::exists) {
            // On failure the next `preview` call tries again, and reports it.
            let _ = s.base_url();
        }
        s
    }
}

impl PreviewHost for PreviewServer {
    fn base_url(&self) -> Result<String, String> {
        let mut g = self.url.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(u) = g.as_ref() {
            return Ok(u.clone());
        }
        let bind = |port| std::net::TcpListener::bind(("127.0.0.1", port));
        let previous = self
            .address_file
            .as_deref()
            .and_then(Address::read)
            .and_then(|a| Some((bind(a.port).ok()?, a.token)));
        let resumed = previous.is_some();
        // A new port gets a new token: whoever holds the old port may have seen the old one.
        let (listener, token) = match previous {
            Some(p) => p,
            None => (
                bind(0).map_err(|e| format!("cannot start the preview server: {e}"))?,
                crate::daemon::new_token()[..32].to_string(),
            ),
        };
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let url = format!("http://127.0.0.1:{port}/{token}/");
        if let Some(path) = &self.address_file
            && !resumed
        {
            let address = Address {
                port,
                token: token.clone(),
            };
            // Without the file, pages just do not survive a restart.
            let _ = crate::daemon::write_private(
                path,
                serde_json::to_string(&address).unwrap().as_bytes(),
            );
        }
        let shared = Arc::new(Shared {
            engine: self.engine.clone(),
            token,
            port,
            instance: crate::daemon::new_token()[..16].to_string(),
            on_activity: self.on_activity.clone(),
            pages: self.pages.clone(),
            shutdown: self.shutdown.clone(),
        });
        self.handle.spawn(serve(listener, shared));
        *g = Some(url.clone());
        Ok(url)
    }

    fn changed(&self) {
        self.pages.changed.send_replace(());
    }

    fn watched(&self) -> bool {
        let closed = *self
            .pages
            .last_closed
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.pages.open.load(Ordering::Relaxed) > 0 || closed.is_some_and(|t| t.elapsed() < HIDDEN)
    }
}

async fn serve(listener: std::net::TcpListener, shared: Arc<Shared>) {
    let shutdown = shared.shutdown.clone();
    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
        return;
    };
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                let sh = shared.clone();
                let sd = shutdown.clone();
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req| handle(sh.clone(), req));
                    let conn = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc);
                    tokio::select! {
                        _ = conn => {}
                        _ = sd.cancelled() => {}
                    }
                });
            }
        }
    }
}

fn respond(status: StatusCode, ctype: &str, body: impl Into<Bytes>) -> Response<Body> {
    Response::builder()
        .status(status)
        .header("content-type", ctype)
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .body(Full::new(body.into()).boxed())
        .unwrap()
}

fn error(status: StatusCode, msg: impl Into<String>) -> Response<Body> {
    respond(
        status,
        "application/json",
        json!({ "error": msg.into() }).to_string(),
    )
}

/// The Host header must be the loopback address with our port.
fn host_ok(req: &Request<Incoming>, port: u16) -> bool {
    let Some(h) = req
        .headers()
        .get(http::header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
    .iter()
    .any(|ok| h.eq_ignore_ascii_case(ok))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Decode `%XX` and `+` in a query value.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(req: &Request<Incoming>, name: &str) -> Option<String> {
    req.uri().query()?.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == name).then(|| percent_decode(v))
    })
}

async fn handle(sh: Arc<Shared>, req: Request<Incoming>) -> Result<Response<Body>, Infallible> {
    if !host_ok(&req, sh.port) {
        return Ok(error(StatusCode::FORBIDDEN, "wrong Host header"));
    }
    let path = req.uri().path().to_string();
    let rest = path
        .strip_prefix('/')
        .and_then(|p| {
            let (tok, rest) = p.split_once('/').unwrap_or((p, ""));
            constant_time_eq(tok.as_bytes(), sh.token.as_bytes()).then_some(rest)
        })
        .map(String::from);
    let Some(rest) = rest else {
        return Ok(error(StatusCode::NOT_FOUND, "not found"));
    };
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return Ok(error(StatusCode::METHOD_NOT_ALLOWED, "read-only"));
    }
    if path == format!("/{}", sh.token) {
        return Ok(Response::builder()
            .status(StatusCode::MOVED_PERMANENTLY)
            .header("location", format!("/{}/", sh.token))
            .body(Full::new(Bytes::new()).boxed())
            .unwrap());
    }
    let Some(engine) = sh.engine.upgrade() else {
        return Ok(error(StatusCode::SERVICE_UNAVAILABLE, "the engine stopped"));
    };
    let resp = match rest.as_str() {
        "" | "index.html" => respond(StatusCode::OK, "text/html; charset=utf-8", INDEX_HTML),
        "viewer.js" => respond(StatusCode::OK, "text/javascript; charset=utf-8", VIEWER_JS),
        "photo-studio.hdr" => respond(StatusCode::OK, "image/vnd.radiance", PHOTO_STUDIO),
        "api/scene" => {
            touch(&sh);
            // Reading waits for the edit in progress, if any: not on the async workers.
            let instance = sh.instance.clone();
            match tokio::task::spawn_blocking(move || scene_json(&engine, &instance, 0)).await {
                Ok(v) => respond(StatusCode::OK, "application/json", v.to_string()),
                Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            }
        }
        "api/events" => {
            touch(&sh);
            events(sh)
        }
        "api/model.glb" => {
            touch(&sh);
            let objects: Vec<String> = query_param(&req, "objects")
                .map(|s| {
                    s.split(',')
                        .filter(|n| !n.is_empty())
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            model_glb(engine, objects).await
        }
        _ => error(StatusCode::NOT_FOUND, format!("no such page {rest}")),
    };
    Ok(resp)
}

fn touch(sh: &Shared) {
    if let Some(f) = &sh.on_activity {
        f();
    }
}

/// What a page needs to follow the scene: the objects with their version, revision and face
/// count, and the edits after `seq`.
fn scene_json(engine: &Engine, instance: &str, seq: u64) -> Value {
    // First, so that the objects are never older than the edits listed.
    let activity = engine.activity_since(seq, RECENT);
    let objects: Vec<_> = engine
        .object_names()
        .into_iter()
        .filter_map(|n| {
            engine
                .read(&n, |o| {
                    Ok(json!({
                        "name": o.name, "version": o.version,
                        "revision": engine.revision(&o.name), "faces": o.face_count(),
                    }))
                })
                .ok()
        })
        .collect();
    let project = engine
        .project_dir()
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    json!({
        "project": project, "version": env!("CARGO_PKG_VERSION"), "instance": instance,
        "objects": objects, "activity": activity,
    })
}

/// Response body fed by a task: chunks until the sender is dropped.
struct EventBody {
    chunks: mpsc::Receiver<Bytes>,
    _page: OpenPage,
}

impl hyper::body::Body for EventBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.chunks
            .poll_recv(cx)
            .map(|c| c.map(|b| Ok(Frame::data(b))))
    }
}

/// Server-sent events: [`scene_json`] now, then after every edit. Edits made while one
/// message is being written are sent together in the next.
fn events(sh: Arc<Shared>) -> Response<Body> {
    let (tx, chunks) = mpsc::channel::<Bytes>(1);
    let body = EventBody {
        chunks,
        _page: OpenPage::new(&sh.pages),
    };
    let mut changed = sh.pages.changed.subscribe();
    tokio::spawn(async move {
        let mut seq = 0;
        loop {
            // From here on, an edit wakes the loop again.
            changed.mark_unchanged();
            let Some(engine) = sh.engine.upgrade() else {
                return;
            };
            let instance = sh.instance.clone();
            let scene =
                tokio::task::spawn_blocking(move || scene_json(&engine, &instance, seq)).await;
            let Ok(scene) = scene else { return };
            if let Some(last) = scene["activity"].as_array().and_then(|a| a.last()) {
                seq = last["seq"].as_u64().unwrap_or(seq);
            }
            let mut chunk = Bytes::from(format!("data: {scene}\n\n"));
            loop {
                // Fails when the page is gone.
                if tx.send(chunk).await.is_err() {
                    return;
                }
                touch(&sh);
                tokio::select! {
                    r = changed.changed() => match r {
                        Ok(()) => break,
                        Err(_) => return,
                    },
                    _ = tx.closed() => return,
                    _ = sh.shutdown.cancelled() => return,
                    _ = tokio::time::sleep(KEEPALIVE) => chunk = Bytes::from_static(b": keepalive\n\n"),
                }
            }
        }
    });
    Response::builder()
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .body(body.boxed())
        .unwrap()
}

async fn model_glb(engine: Arc<Engine>, objects: Vec<String>) -> Response<Body> {
    // Baking a texture can take a moment: keep it off the async workers.
    let res = tokio::task::spawn_blocking(move || {
        fm_tools::tools::export::preview_glb(&engine, &objects)
    })
    .await;
    match res {
        Ok(Ok(g)) => {
            let versions = g
                .versions
                .iter()
                .map(|(n, v)| format!("{n}:{v}"))
                .collect::<Vec<_>>()
                .join(",");
            Response::builder()
                .header("content-type", "model/gltf-binary")
                .header("cache-control", "no-store")
                .header("x-forgeron-mcp-versions", versions)
                .header("x-forgeron-mcp-faces", g.faces.to_string())
                .body(Full::new(Bytes::from(g.bytes)).boxed())
                .unwrap()
        }
        Ok(Err(e)) => {
            let status = if e.code == fm_tools::ErrorCode::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            };
            respond(status, "application/json", e.to_json().to_string())
        }
        Err(e) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("export panicked: {e}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_tools::{EngineConfig, ToolContext};

    #[test]
    fn decoding() {
        assert_eq!(percent_decode("a%20b+c"), "a b c");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn serves_viewer_scene_and_glb() {
        let dir = std::env::temp_dir().join(format!("fm-preview-{}", std::process::id()));
        let engine = Arc::new(Engine::new(EngineConfig::new(&dir)));
        let reg = fm_tools::registry();
        let ctx = ToolContext::new(&engine);
        reg.call(&ctx, "create_object", json!({"object": "crate"}))
            .unwrap();
        reg.call(
            &ctx,
            "create_box",
            json!({"object": "crate", "size": [1.0, 1.0, 1.0]}),
        )
        .unwrap();
        let sd = CancellationToken::new();
        PreviewServer::new(&engine, tokio::runtime::Handle::current(), sd.clone()).install();

        // The tool returns the URL (and opens nothing with open=false).
        let e2 = engine.clone();
        let out = tokio::task::spawn_blocking(move || {
            fm_tools::registry().call(
                &ToolContext::new(&e2),
                "preview",
                json!({"object": "crate", "open": false}),
            )
        })
        .await
        .unwrap()
        .unwrap();
        let url = out.json["url"].as_str().unwrap().to_string();
        assert!(url.ends_with("/?object=crate"), "{url}");
        assert_eq!(out.json["opened"], false);
        let base = url.split('?').next().unwrap().to_string();

        let http = reqwest::Client::new();
        let page = http.get(&base).send().await.unwrap();
        assert_eq!(page.status(), 200);
        assert!(page.text().await.unwrap().contains("viewer.js"));

        // The one other file that the page asks for by name.
        assert!(VIEWER_JS.contains("loadAsync('photo-studio.hdr')"));
        let hdr = http.get(format!("{base}photo-studio.hdr")).send().await;
        let hdr = hdr.unwrap();
        assert_eq!(hdr.status(), 200);
        assert_eq!(hdr.headers()["content-type"], "image/vnd.radiance");
        assert!(hdr.bytes().await.unwrap().starts_with(b"#?RADIANCE\n"));

        let scene: serde_json::Value = http
            .get(format!("{base}api/scene"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(scene["objects"][0]["name"], "crate");
        assert_eq!(scene["objects"][0]["faces"], 6);

        let glb = http
            .get(format!("{base}api/model.glb?objects=crate"))
            .send()
            .await
            .unwrap();
        assert_eq!(glb.status(), 200);
        assert_eq!(glb.headers()["x-forgeron-mcp-faces"], "6");
        assert!(glb.bytes().await.unwrap().starts_with(b"glTF"));

        let missing = http
            .get(format!("{base}api/model.glb?objects=nope"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), 404);

        // Wrong token, wrong Host, writes: refused.
        let port = base.split(':').nth(2).unwrap().split('/').next().unwrap();
        let wrong = http
            .get(format!("http://127.0.0.1:{port}/0000/"))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), 404);
        let rebinding = http
            .get(&base)
            .header("host", format!("evil.example:{port}"))
            .send()
            .await
            .unwrap();
        assert_eq!(rebinding.status(), 403);
        let post = http.post(&base).send().await.unwrap();
        assert_eq!(post.status(), 405);

        // Same server on the second call.
        let again = engine.preview_host().unwrap().base_url().unwrap();
        assert_eq!(again, base);
        sd.cancel();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The next message of an event stream (keepalives skipped).
    async fn next_event(r: &mut reqwest::Response, buf: &mut String) -> Value {
        loop {
            while let Some((msg, rest)) = buf.split_once("\n\n") {
                let data = msg.strip_prefix("data: ").map(String::from);
                *buf = rest.to_string();
                if let Some(d) = data {
                    return serde_json::from_str(&d).unwrap();
                }
            }
            let chunk = tokio::time::timeout(Duration::from_secs(10), r.chunk())
                .await
                .expect("an event in time")
                .unwrap()
                .expect("the stream is open");
            buf.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        for _ in 0..200 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{what}: not in time");
    }

    /// The page lights an object with an environment when its material says `maps: "pbr"`:
    /// both sides must agree on that mark, and an object of colors must not carry it.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_page_can_tell_pbr_materials() {
        let dir = std::env::temp_dir().join(format!("fm-preview-pbr-{}", std::process::id()));
        let engine = Arc::new(Engine::new(EngineConfig::new(&dir)));
        let reg = fm_tools::registry();
        let call = |tool: &str, args: Value| {
            reg.call(&ToolContext::new(&engine), tool, args).unwrap();
        };
        for (object, maps) in [("crate", "color"), ("tank", "pbr")] {
            call("create_object", json!({"object": object}));
            call(
                "create_box",
                json!({"object": object, "size": [1.0, 1.0, 1.0]}),
            );
            call("unwrap", json!({"object": object, "method": "box"}));
            call(
                "set_paint_mode",
                json!({"object": object, "mode": "texture", "resolution": 64, "maps": maps}),
            );
        }
        let sd = CancellationToken::new();
        let host = PreviewServer::new(&engine, tokio::runtime::Handle::current(), sd.clone());
        let base = host.install().base_url().unwrap();
        let glb = reqwest::get(format!("{base}api/model.glb")).await.unwrap();
        let glb = glb.bytes().await.unwrap();
        let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let gltf: Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
        let maps = |name: &str| {
            let materials = gltf["materials"].as_array().unwrap();
            let m = materials.iter().find(|m| m["name"] == name).unwrap();
            m["extras"]["maps"].clone()
        };
        assert_eq!(maps("tank"), "pbr");
        assert_eq!(maps("crate"), Value::Null);
        assert!(VIEWER_JS.contains("material.userData.maps === 'pbr'"));
        sd.cancel();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_page_offers_a_view_of_each_map() {
        for (label, view) in [
            ("Base color", "map-color"),
            ("Normal", "map-normal"),
            ("Roughness", "map-roughness"),
            ("Metallic", "map-metallic"),
            ("Occlusion", "map-occlusion"),
            ("Emissive", "map-emissive"),
        ] {
            assert!(
                VIEWER_JS.contains(&format!("'{label}': '{view}'")),
                "{label}"
            );
            assert!(VIEWER_JS.contains(&format!("'{view}': (m) =>")), "{view}");
        }
    }

    /// The environments are drawn in the page or served by the daemon: it downloads three.js and
    /// nothing else.
    #[test]
    fn the_page_downloads_only_three() {
        let three = "https://cdn.jsdelivr.net/npm/three@0.187.0/";
        for (file, text) in [("index.html", INDEX_HTML), ("viewer.js", VIEWER_JS)] {
            for (at, _) in text.match_indices("://") {
                let start = text[..at].rfind(['"', '\'', '`', ' ']).unwrap() + 1;
                let rest = &text[start..];
                assert!(rest.starts_with(three), "{file}: {:.60}", rest);
            }
        }
        for line in VIEWER_JS.lines().filter(|l| l.starts_with("import ")) {
            assert!(line.contains("from 'three"), "{line}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn edits_are_pushed_to_open_pages() {
        let dir = std::env::temp_dir().join(format!("fm-preview-push-{}", std::process::id()));
        let engine = Arc::new(Engine::new(EngineConfig::new(&dir)));
        let reg = fm_tools::registry();
        let call = |tool: &str, args: Value| {
            reg.call(&ToolContext::new(&engine), tool, args)
                .unwrap()
                .json
        };
        let sd = CancellationToken::new();
        let host = PreviewServer::new(&engine, tokio::runtime::Handle::current(), sd.clone());
        let host = host.install();
        let box_ = json!({"object": "crate", "size": [1.0, 1.0, 1.0]});
        call("create_object", json!({"object": "crate"}));
        call("create_box", box_.clone());

        assert!(!host.watched());
        let base = host.base_url().unwrap();
        let mut r = reqwest::get(format!("{base}api/events")).await.unwrap();
        assert_eq!(r.headers()["content-type"], "text/event-stream");
        let mut buf = String::new();
        let first = next_event(&mut r, &mut buf).await;
        assert!(host.watched());
        assert_eq!(first["activity"].as_array().unwrap().len(), 2);
        let o = &first["objects"][0];
        assert_eq!((&o["version"], &o["revision"]), (&json!(1), &json!(2)));

        // Only what is new, right after the edit.
        call(
            "set_transform",
            json!({"object": "crate", "node": "crate", "position": [1.0, 0.0, 0.0]}),
        );
        let e = next_event(&mut r, &mut buf).await;
        assert_eq!(e["activity"][0]["tool"], "set_transform");
        assert_eq!(e["activity"][0]["nodes"], json!(["crate"]));
        assert_eq!(e["activity"].as_array().unwrap().len(), 1);
        assert_eq!(e["instance"], first["instance"]);

        // Deleted and built again up to the same version: not the same revision.
        call("delete_object", json!({"object": "crate"}));
        call("create_object", json!({"object": "crate"}));
        call("create_box", box_);
        let again = loop {
            let e = next_event(&mut r, &mut buf).await;
            if e["objects"][0]["version"] == 1 {
                break e;
            }
        };
        assert_ne!(again["objects"][0]["revision"], o["revision"]);

        // A page that closed (or whose tab is hidden) still counts for a while.
        drop(r);
        until("the page is gone", || {
            host.pages.open.load(Ordering::Relaxed) == 0
        })
        .await;
        assert!(host.watched());
        sd.cancel();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_next_process_takes_the_same_address() {
        let dir = std::env::temp_dir().join(format!("fm-preview-addr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("preview.json");
        let engine = Arc::new(Engine::new(EngineConfig::new(&dir)));
        let start = || {
            let sd = CancellationToken::new();
            let s = PreviewServer::new(&engine, tokio::runtime::Handle::current(), sd.clone());
            (s.remember(file.clone()).install(), sd)
        };
        let running = |s: &PreviewServer| s.url.lock().unwrap().is_some();
        let free = |base: &str| {
            let port = base
                .split([':', '/'])
                .nth(4)
                .unwrap()
                .parse::<u16>()
                .unwrap();
            std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
        };

        // Nothing listens before the first preview.
        let (a, stop_a) = start();
        assert!(!running(&a) && !file.exists());
        let base = a.base_url().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let scene = async |base: &str| -> Value {
            let r = reqwest::get(format!("{base}api/scene")).await.unwrap();
            r.json().await.unwrap()
        };
        let first = scene(&base).await;
        stop_a.cancel();
        until("the port is free", || free(&base)).await;

        // The next process listens at once, at the same address, and says it is another one.
        let (b, stop_b) = start();
        assert!(running(&b));
        assert_eq!(b.base_url().unwrap(), base);
        assert_ne!(scene(&base).await["instance"], first["instance"]);

        // While that port is taken: another port, and another token.
        let (c, stop_c) = start();
        let other = c.base_url().unwrap();
        assert_ne!(other.split('/').nth(3), base.split('/').nth(3));
        assert!(scene(&other).await["instance"].is_string());

        // A damaged file is ignored.
        std::fs::write(&file, "{\"port\":1,\"token\":\"../..\"}").unwrap();
        assert!(Address::read(&file).is_none());
        stop_b.cancel();
        stop_c.cancel();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
