//! `meshforge mcp`: a stdio MCP server relaying `tools/list` and `tools/call` to the
//! project's daemon (auto-started), so stdio clients share the scene with the CLI and
//! other agents (§3.1, §15.3).

use crate::client::{self, Session};
use crate::daemon::Paths;
use crate::mcp::INSTRUCTIONS;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct Relay {
    paths: Paths,
    session: Arc<Mutex<Option<Arc<Session>>>>,
}

impl Relay {
    pub fn new(paths: Paths) -> Relay {
        Relay {
            paths,
            session: Arc::new(Mutex::new(None)),
        }
    }

    /// The current session, connecting (and starting the daemon) if needed.
    async fn session(&self, fresh: bool) -> Result<Arc<Session>, String> {
        let mut g = self.session.lock().await;
        if !fresh && let Some(s) = g.as_ref() {
            return Ok(s.clone());
        }
        if let Some(old) = g.take()
            && let Ok(s) = Arc::try_unwrap(old)
        {
            let _ = s.cancel().await;
        }
        let info = client::ensure_daemon(&self.paths, true, None).await?;
        let s = Arc::new(client::connect(&info).await?);
        *g = Some(s.clone());
        Ok(s)
    }

    /// Run `f` on the session; on failure reconnect once (restarting the daemon if it
    /// died) and retry.
    async fn with_retry<T, F, Fut>(&self, f: F) -> Result<T, String>
    where
        F: Fn(Arc<Session>) -> Fut,
        Fut: std::future::Future<Output = Result<T, String>>,
    {
        let s = self.session(false).await?;
        match f(s).await {
            Ok(v) => Ok(v),
            Err(_) => {
                let s = self.session(true).await?;
                f(s).await.map_err(|e| {
                    format!(
                        "lost the connection to the MeshForge daemon and could not restore it: {e}"
                    )
                })
            }
        }
    }
}

fn relay_error(msg: String) -> CallToolResult {
    let e = mf_tools::ToolError::internal(msg)
        .hint("check `meshforge daemon status` and .meshforge/logs/daemon.log");
    CallToolResult::error(vec![ContentBlock::text(e.to_json().to_string())])
}

impl ServerHandler for Relay {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("meshforge", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let tools: Vec<Tool> = self
            .with_retry(|s| async move { s.list_all_tools().await.map_err(|e| e.to_string()) })
            .await
            .map_err(|e| McpError::internal_error(e, None))?;
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let res = self
            .with_retry(|s| {
                let req = request.clone();
                async move { s.call_tool(req).await.map_err(|e| e.to_string()) }
            })
            .await;
        Ok(match res {
            Ok(r) => r.into(),
            Err(e) => relay_error(e).into(),
        })
    }
}

/// Serve the relay on stdin/stdout.
pub async fn serve_stdio(paths: Paths) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rmcp::ServiceExt;
    let relay = Relay::new(paths);
    // Connect eagerly so the daemon is warm by the first call; errors surface per call.
    let _ = relay.session(false).await;
    let service = relay.clone().serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    if let Some(s) = relay.session.lock().await.take()
        && let Ok(s) = Arc::try_unwrap(s)
    {
        let _ = s.cancel().await;
    }
    Ok(())
}
