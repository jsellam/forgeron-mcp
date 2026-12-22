//! MCP server handler: exposes the tool registry (§15.3).

use base64::Engine as _;
use mf_tools::{Engine, Registry, ToolContext, ToolOutput};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::Value;
use std::sync::Arc;

pub const INSTRUCTIONS: &str = concat!(
    "MeshForge builds low-poly 3D game assets. Units are meters, +Y is up, assets face +Z. \
Before modeling, read the guide tool (guide {}), then the topic of each stage. The method: study the reference, \
block out every part from its silhouette (outline extrusion, extrude and scale, lathe, sweep; primitives only for \
parts that are primitive), compare_reference from the picture's camera, shape at vertex level, add secondary details, \
paint, validate_mesh, export_glb. Look at a render after every few edits. \
Every response returns the IDs it created and the object version. Call server_info for conventions. ",
    mf_tools::overlap_rule!()
);

/// MCP handler over an engine and a registry.
#[derive(Clone)]
pub struct McpHandler {
    pub engine: Arc<Engine>,
    pub registry: Arc<Registry>,
    tools: Arc<Vec<Tool>>,
}

impl McpHandler {
    pub fn new(engine: Arc<Engine>, registry: Arc<Registry>) -> Self {
        let tools = registry
            .tools()
            .iter()
            .map(|t| {
                let schema = t.input_schema.as_object().cloned().unwrap_or_default();
                Tool::new(t.name, t.description, Arc::new(schema))
            })
            .collect();
        McpHandler {
            engine,
            registry,
            tools: Arc::new(tools),
        }
    }

    /// Run a tool call and convert it to MCP content (blocking work off the async runtime).
    pub async fn call(
        &self,
        name: String,
        args: Value,
        session_agent: Option<String>,
    ) -> CallToolResult {
        let engine = self.engine.clone();
        let registry = self.registry.clone();
        let res = tokio::task::spawn_blocking(move || {
            let ctx = ToolContext::new(&engine).with_session_agent(session_agent);
            registry.call(&ctx, &name, args)
        })
        .await;
        match res {
            Ok(Ok(out)) => to_result(out),
            Ok(Err(e)) => CallToolResult::error(vec![ContentBlock::text(e.to_json().to_string())]),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(
                mf_tools::ToolError::internal(format!("tool panicked: {e}"))
                    .to_json()
                    .to_string(),
            )]),
        }
    }
}

/// JSON as text content, PNG images as image content.
pub fn to_result(out: ToolOutput) -> CallToolResult {
    let mut content = vec![ContentBlock::text(out.json.to_string())];
    for img in out.images {
        content.push(ContentBlock::image(
            base64::engine::general_purpose::STANDARD.encode(&img.png),
            "image/png",
        ));
    }
    CallToolResult::success(content)
}

impl ServerHandler for McpHandler {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("meshforge", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items((*self.tools).clone()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let args = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        // Over HTTP the default agent identity is the MCP session (§15.3).
        let session = context
            .extensions
            .get::<http::request::Parts>()
            .and_then(|p| p.headers.get("mcp-session-id"))
            .and_then(|v| v.to_str().ok())
            .map(|s| format!("session:{s}"));
        Ok(self
            .call(request.name.to_string(), args, session)
            .await
            .into())
    }
}

/// Serve MCP on stdin/stdout with an in-process engine.
pub async fn serve_stdio(
    handler: McpHandler,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rmcp::ServiceExt;
    let service = handler.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
