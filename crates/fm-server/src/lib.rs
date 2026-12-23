//! Forgeron MCP transports: MCP handler (stdio, Streamable HTTP), daemon, client, relay
//! and the web preview.

pub mod client;
pub mod daemon;
pub mod mcp;
pub mod preview;
pub mod relay;

pub use mcp::McpHandler;
