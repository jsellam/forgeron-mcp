//! Tool outputs: a JSON value plus optional images.

use serde_json::Value;

/// A PNG image produced by a tool.
#[derive(Debug, Clone)]
pub struct Image {
    /// Suggested file stem (e.g. `house-render`).
    pub name: String,
    pub png: Vec<u8>,
}

/// The result of a successful tool call.
#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub json: Value,
    pub images: Vec<Image>,
}

impl ToolOutput {
    pub fn json(json: Value) -> Self {
        ToolOutput {
            json,
            images: Vec::new(),
        }
    }
    pub fn with_image(mut self, name: impl Into<String>, png: Vec<u8>) -> Self {
        self.images.push(Image {
            name: name.into(),
            png,
        });
        self
    }
}
