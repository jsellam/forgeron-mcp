//! Live web preview: a read-only HTTP server on 127.0.0.1, started on the first
//! `preview` call, serving a three.js viewer and the scene as GLB built in memory.
//!
//! Every URL lives under a random token (`http://127.0.0.1:<port>/<token>/`), and the
//! Host header must name the loopback address, so other web pages (DNS rebinding,
//! cross-site requests) cannot read the scene.

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use mf_tools::{Engine, PreviewHost};
use serde_json::json;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, Weak};
pub use tokio_util::sync::CancellationToken;

const INDEX_HTML: &str = include_str!("../web/index.html");
const VIEWER_JS: &str = include_str!("../web/viewer.js");

type Body = BoxBody<Bytes, Infallible>;
type Activity = Arc<dyn Fn() + Send + Sync>;

/// The preview server of one engine. Install it with [`PreviewServer::install`]; it
/// binds a port only when the `preview` tool first asks for its URL.
pub struct PreviewServer {
    engine: Weak<Engine>,
    handle: tokio::runtime::Handle,
    shutdown: CancellationToken,
    token: String,
    on_activity: Option<Activity>,
    url: Mutex<Option<String>>,
}

struct Shared {
    engine: Weak<Engine>,
    token: String,
    port: u16,
    on_activity: Option<Activity>,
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
            token: crate::daemon::new_token()[..32].to_string(),
            on_activity: None,
            url: Mutex::new(None),
        }
    }

    /// Called on every API request of an open page (the daemon counts it as activity,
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
        s
    }
}

impl PreviewHost for PreviewServer {
    fn base_url(&self) -> Result<String, String> {
        let mut g = self.url.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(u) = g.as_ref() {
            return Ok(u.clone());
        }
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|l| l.set_nonblocking(true).map(|()| l))
            .map_err(|e| format!("cannot start the preview server: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let shared = Arc::new(Shared {
            engine: self.engine.clone(),
            token: self.token.clone(),
            port,
            on_activity: self.on_activity.clone(),
        });
        self.handle
            .spawn(serve(listener, shared, self.shutdown.clone()));
        let url = format!("http://127.0.0.1:{port}/{}/", self.token);
        *g = Some(url.clone());
        Ok(url)
    }
}

async fn serve(listener: std::net::TcpListener, shared: Arc<Shared>, shutdown: CancellationToken) {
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
        "api/scene" => {
            touch(&sh);
            scene_json(&engine)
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

/// Objects with their version and face count, polled by the page to follow changes.
fn scene_json(engine: &Engine) -> Response<Body> {
    let objects: Vec<_> = engine
        .object_names()
        .into_iter()
        .filter_map(|n| {
            engine
                .read(&n, |o| {
                    Ok(json!({ "name": o.name, "version": o.version, "faces": o.face_count() }))
                })
                .ok()
        })
        .collect();
    let project = engine
        .project_dir()
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    respond(
        StatusCode::OK,
        "application/json",
        json!({ "project": project, "version": env!("CARGO_PKG_VERSION"), "objects": objects })
            .to_string(),
    )
}

async fn model_glb(engine: Arc<Engine>, objects: Vec<String>) -> Response<Body> {
    // Baking a texture can take a moment: keep it off the async workers.
    let res = tokio::task::spawn_blocking(move || {
        mf_tools::tools::export::preview_glb(&engine, &objects)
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
                .header("x-meshforge-versions", versions)
                .header("x-meshforge-faces", g.faces.to_string())
                .body(Full::new(Bytes::from(g.bytes)).boxed())
                .unwrap()
        }
        Ok(Err(e)) => {
            let status = if e.code == mf_tools::ErrorCode::NotFound {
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
    use mf_tools::{EngineConfig, ToolContext};

    #[test]
    fn decoding() {
        assert_eq!(percent_decode("a%20b+c"), "a b c");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn serves_viewer_scene_and_glb() {
        let dir = std::env::temp_dir().join(format!("mf-preview-{}", std::process::id()));
        let engine = Arc::new(Engine::new(EngineConfig::new(&dir)));
        let reg = mf_tools::registry();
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
            mf_tools::registry().call(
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
        assert_eq!(glb.headers()["x-meshforge-faces"], "6");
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
}
