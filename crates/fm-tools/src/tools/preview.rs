//! Live web preview (three.js viewer served by the hosting process).

use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::{ToolError, ToolResult};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewParams {
    /// Object to show first (default: the first object; the page can switch to any object or to all of them).
    #[serde(default)]
    pub object: Option<String>,
    /// Open the page in the default web browser (default true). With false, only the URL is returned.
    #[serde(default = "default_true")]
    pub open: bool,
}

pub fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec::new(
        "preview",
        "render",
        ToolKind::Read,
        Scope::Server,
        "Open a live 3D preview in the web browser (three.js): orbit with the mouse, a side panel for lighting, ground, \
cast shadows, SSAO and wireframe, and the draw call, face and triangle counts. The page follows every edit as it is made, \
lists the latest ones and highlights the parts they changed; it survives a restart of the daemon. Open it once, before \
modeling, when a person is working with you: create_object says so (`live_preview`) as long as nobody has it open. \
It is for the human watching; agents should keep using render to see the result. \
Example: preview {\"object\":\"house\"}",
        preview,
    )]
}

fn preview(ctx: &ToolContext, p: PreviewParams) -> ToolResult<ToolOutput> {
    if let Some(o) = &p.object {
        ctx.engine.object(o)?;
    }
    let host = ctx.engine.preview_host().ok_or_else(|| {
        ToolError::invalid("the web preview is not available in this process")
            .hint("run it through the daemon: `forgeron-mcp preview` or `forgeron-mcp mcp`")
    })?;
    let base = host.base_url().map_err(ToolError::io)?;
    let url = match &p.object {
        Some(o) => format!("{base}?object={}", encode_query(o)),
        None => base,
    };
    let opened = if p.open {
        open_browser(&url)
    } else {
        Err("open=false".to_string())
    };
    let mut out = json!({ "url": url, "opened": opened.is_ok() });
    if let Err(e) = opened
        && p.open
    {
        out["note"] = json!(format!(
            "could not open a browser ({e}): open the URL yourself"
        ));
    }
    Ok(ToolOutput::json(out))
}

/// Percent-encode a query value.
fn encode_query(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Open `url` with the platform's default browser. `FORGERON_MCP_NO_BROWSER` disables it.
fn open_browser(url: &str) -> Result<(), String> {
    if std::env::var_os("FORGERON_MCP_NO_BROWSER").is_some() {
        return Err("FORGERON_MCP_NO_BROWSER is set".into());
    }
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    cmd.arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    // Reap the launcher in the background (it exits as soon as the browser has the URL).
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn query_encoding() {
        assert_eq!(super::encode_query("house_2"), "house_2");
        assert_eq!(super::encode_query("a b&c"), "a%20b%26c");
    }
}
