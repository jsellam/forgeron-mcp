//! `forgeron-mcp mcp`: a stdio MCP server relaying `tools/list` and `tools/call` to the
//! project's daemon (auto-started), so stdio clients share the scene with the CLI and
//! other agents (§3.1, §15.3).

use crate::client::{self, Session};
use crate::daemon::{DaemonInfo, Paths};
use crate::mcp::ToolFilter;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ClientRequest, ContentBlock,
    Implementation, ListToolsResult, PaginatedRequestParams, PingRequest, ServerCapabilities,
    ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

/// How long a live daemon may take to answer a ping.
const PING_TIMEOUT: Duration = Duration::from_secs(5);

struct Link {
    session: Arc<Session>,
    /// Which daemon the session belongs to.
    info: DaemonInfo,
}

#[derive(Clone)]
pub struct Relay {
    paths: Paths,
    link: Arc<Mutex<Option<Link>>>,
    /// Something the agent must know, added to the next result.
    notice: Arc<Mutex<Option<String>>>,
    /// Tools that only read: safe to call again when an answer is lost.
    read_only: Arc<HashSet<&'static str>>,
    filter: ToolFilter,
}

impl Relay {
    pub fn new(paths: Paths, filter: ToolFilter) -> Relay {
        let read_only = fm_tools::registry()
            .tools()
            .iter()
            .filter(|t| !t.is_mutating())
            .map(|t| t.name)
            .collect();
        Relay {
            paths,
            link: Arc::new(Mutex::new(None)),
            notice: Arc::new(Mutex::new(None)),
            read_only: Arc::new(read_only),
            filter,
        }
    }

    /// The current session, connecting (and starting the daemon) if needed. `broken` is a
    /// session that just failed: it is replaced, unless another call already did.
    async fn session(&self, broken: Option<&Arc<Session>>) -> Result<Arc<Session>, String> {
        let mut g = self.link.lock().await;
        if let Some(l) = g.as_ref()
            && !broken.is_some_and(|b| Arc::ptr_eq(b, &l.session))
        {
            return Ok(l.session.clone());
        }
        let info = client::ensure_daemon(&self.paths, true, None).await?;
        let session = Arc::new(client::connect(&info).await?);
        let old = g.replace(Link {
            session: session.clone(),
            info: info.clone(),
        });
        if let Some(old) = old {
            let same = (old.info.pid, old.info.started_at) == (info.pid, info.started_at);
            if !same && info.after_crash {
                *self.notice.lock().await = Some(
                    "the Forgeron MCP daemon stopped unexpectedly and was restarted from the saved scene: \
edits of the last few seconds may be lost, and undo history is gone. Call describe on your objects and compare \
versions and face counts before continuing."
                        .into(),
                );
            }
            if let Ok(s) = Arc::try_unwrap(old.session) {
                let _ = s.cancel().await;
            }
        }
        Ok(session)
    }

    /// Run `f` on the session; on failure reconnect once (restarting the daemon if it
    /// died) and retry. Only for requests that change nothing.
    async fn with_retry<T, F, Fut>(&self, f: F) -> Result<T, String>
    where
        F: Fn(Arc<Session>) -> Fut,
        Fut: std::future::Future<Output = Result<T, String>>,
    {
        let s = self.session(None).await?;
        match f(s.clone()).await {
            Ok(v) => Ok(v),
            Err(_) => {
                let s = self.session(Some(&s)).await?;
                f(s).await.map_err(|e| {
                    format!(
                        "lost the connection to the Forgeron MCP daemon and could not restore it: {e}"
                    )
                })
            }
        }
    }

    /// Call a tool that changes the scene. When the answer is lost nobody knows whether the
    /// edit was applied, so it is never sent twice; the session is checked first instead, so
    /// that a daemon that stopped since the last call is replaced without the agent noticing.
    async fn call_once(&self, req: CallToolRequestParams) -> CallToolResult {
        let checked = async {
            let s = self.session(None).await?;
            let ping = s.send_request(ClientRequest::PingRequest(PingRequest::default()));
            match tokio::time::timeout(PING_TIMEOUT, ping).await {
                Ok(Ok(_)) => Ok(s),
                _ => self.session(Some(&s)).await,
            }
        };
        let s = match checked.await {
            Ok(s) => s,
            Err(e) => return relay_error(e),
        };
        let name = req.name.clone();
        match s.call_tool(req).await {
            Ok(r) => r,
            Err(e) => {
                let e = fm_tools::ToolError::internal(format!(
                    "lost the connection to the Forgeron MCP daemon during {name}: {e}. The edit may or may not have been applied"
                ))
                .hint("call describe and check the version and face counts before trying again");
                CallToolResult::error(vec![ContentBlock::text(e.to_json().to_string())])
            }
        }
    }
}

fn relay_error(msg: String) -> CallToolResult {
    let e = fm_tools::ToolError::internal(msg)
        .hint("check `forgeron-mcp daemon status` and .forgeron-mcp/logs/daemon.log");
    CallToolResult::error(vec![ContentBlock::text(e.to_json().to_string())])
}

impl ServerHandler for Relay {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "forgeron-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(self.filter.instructions())
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let mut tools: Vec<Tool> = self
            .with_retry(|s| async move { s.list_all_tools().await.map_err(|e| e.to_string()) })
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        tools.retain(|t| self.filter.allows(&t.name));
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let mut res = if self.read_only.contains(request.name.as_ref()) {
            self.with_retry(|s| {
                let req = request.clone();
                async move { s.call_tool(req).await.map_err(|e| e.to_string()) }
            })
            .await
            .unwrap_or_else(relay_error)
        } else {
            self.call_once(request).await
        };
        if let Some(n) = self.notice.lock().await.take() {
            let n = serde_json::json!({ "notice": n }).to_string();
            res.content.push(ContentBlock::text(n));
        }
        Ok(res.into())
    }
}

/// Serve the relay on stdin/stdout.
pub async fn serve_stdio(
    paths: Paths,
    filter: ToolFilter,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rmcp::ServiceExt;
    let relay = Relay::new(paths, filter);
    // Connect eagerly so the daemon is warm by the first call; errors surface per call.
    let _ = relay.session(None).await;
    let service = relay.clone().serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    if let Some(l) = relay.link.lock().await.take()
        && let Ok(s) = Arc::try_unwrap(l.session)
    {
        let _ = s.cancel().await;
    }
    Ok(())
}
