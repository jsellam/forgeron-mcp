//! MCP server handler: exposes the tool registry (§15.3).

use base64::Engine as _;
use fm_tools::{Engine, Registry, ToolContext, ToolOutput};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

pub const INSTRUCTIONS: &str = concat!(
    "Forgeron MCP builds low-poly 3D game assets. Units are meters, +Y is up, assets face +Z. \
Before creating anything, check that you know two things: the polygon budget (or where the asset will be used), and the \
kind of paint: flat face colors, a hand-painted texture, or PBR materials. If the request, the reference or the project \
does not settle them, ask the person both in one short message, each with your recommendation. If no one can answer, \
choose, say what you chose, and go on. Before modeling, read the guide tool (guide {}), then the topic of each stage. The method: study the reference, \
block out every part from its silhouette (outline extrusion, extrude_steps, lathe, sweep; primitives only for \
parts that are primitive), compare_reference from the picture's camera, shape at vertex level, add secondary details, \
paint, validate_mesh, export_glb. Look at a render after every few edits. \
Flat palette colors are only the default paint. Flat colors with metal or lamps: set_paint_mode with mode palette and \
maps pbr. For glass, wear, engraved details or a realistic look: mode texture and maps pbr, and read the guide topic \
`texture` before painting. \
When create_object answers with live_preview, no one can see the model yet: if a person is working with you, open preview right then. \
Every response returns the IDs it created and the object version. Call server_info for conventions. ",
    fm_tools::one_skin_rule!(),
    " ",
    fm_tools::overlap_rule!()
);

/// Which tools a session lists, to keep the catalog small for clients that load all of it.
#[derive(Debug, Clone, Default)]
pub struct ToolFilter {
    /// Names listed; `None` lists everything.
    names: Option<Arc<HashSet<String>>>,
}

/// Categories a session always lists: without them an agent can neither start nor look.
const CORE: [&str; 3] = ["server", "scene", "render"];

impl ToolFilter {
    /// Parse a comma-separated list of categories and tool names.
    pub fn parse(list: &str, registry: &Registry) -> Result<ToolFilter, String> {
        let mut names: HashSet<String> = HashSet::new();
        let mut add = |word: &str| {
            let before = names.len();
            names.extend(
                registry
                    .tools()
                    .iter()
                    .filter(|t| t.category == word || t.name == word)
                    .map(|t| t.name.to_string()),
            );
            names.len() > before
                || registry
                    .tools()
                    .iter()
                    .any(|t| t.category == word || t.name == word)
        };
        for c in CORE {
            add(c);
        }
        for word in list.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            if !add(word) {
                let mut known: Vec<&str> = registry.tools().iter().map(|t| t.category).collect();
                known.dedup();
                return Err(format!(
                    "unknown tool or category '{word}'; categories: {}",
                    known.join(", ")
                ));
            }
        }
        Ok(ToolFilter {
            names: Some(Arc::new(names)),
        })
    }

    pub fn allows(&self, name: &str) -> bool {
        self.names.as_ref().is_none_or(|n| n.contains(name))
    }

    /// The server instructions, saying what is not listed.
    pub fn instructions(&self) -> String {
        match &self.names {
            None => INSTRUCTIONS.to_string(),
            Some(_) => format!(
                "{INSTRUCTIONS} This session lists only part of the tools (option --tools); server_info names all of them, \
and `batch` can run those that are not listed."
            ),
        }
    }
}

/// MCP handler over an engine and a registry.
#[derive(Clone)]
pub struct McpHandler {
    pub engine: Arc<Engine>,
    pub registry: Arc<Registry>,
    tools: Arc<Vec<Tool>>,
    filter: ToolFilter,
}

impl McpHandler {
    pub fn new(engine: Arc<Engine>, registry: Arc<Registry>) -> Self {
        let tools = registry
            .tools()
            .iter()
            .map(|t| {
                let schema = t.input_schema.as_object().cloned().unwrap_or_default();
                // Tells clients which calls need no confirmation.
                let hints = ToolAnnotations::new()
                    .read_only(t.is_read_only())
                    .destructive(t.is_destructive())
                    .open_world(false);
                Tool::new(t.name, t.description, Arc::new(schema)).with_annotations(hints)
            })
            .collect();
        McpHandler {
            engine,
            registry,
            tools: Arc::new(tools),
            filter: ToolFilter::default(),
        }
    }

    /// List only some tools.
    pub fn with_filter(mut self, filter: ToolFilter) -> Self {
        self.filter = filter;
        self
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
                fm_tools::ToolError::internal(format!("tool panicked: {e}"))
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
            .with_server_info(Implementation::new(
                "forgeron-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(self.filter.instructions())
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let mut tools = (*self.tools).clone();
        tools.retain(|t| self.filter.allows(&t.name));
        Ok(ListToolsResult::with_all_items(tools))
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
