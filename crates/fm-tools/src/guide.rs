//! The modeling guide (`docs/MODELING.md`), embedded in the binary and served by topic:
//! the `guide` tool for agents, `forgeron-mcp guide [topic]` in a terminal.
//!
//! Each `## Key: title` heading of the file is a topic; its key is the word before the colon,
//! lowercased.

use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::{ToolError, ToolResult};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

/// The whole guide, as written in `docs/MODELING.md`.
pub const MODELING_GUIDE: &str = include_str!("../../../docs/MODELING.md");

/// One `##` section of the guide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    /// Lowercase key, e.g. "blockout".
    pub key: String,
    /// Heading after the colon, e.g. "building primary forms from silhouettes".
    pub title: String,
    /// The section, heading included.
    pub text: String,
}

/// The text before the first topic (title and how to read the guide).
pub fn intro() -> &'static str {
    match MODELING_GUIDE.find("\n## ") {
        Some(i) => MODELING_GUIDE[..i].trim_end(),
        None => MODELING_GUIDE.trim_end(),
    }
}

/// The topics, in the guide's order.
pub fn topics() -> Vec<Topic> {
    let mut out: Vec<Topic> = Vec::new();
    let mut in_code = false;
    for line in MODELING_GUIDE.lines() {
        if line.starts_with("```") {
            in_code = !in_code;
        }
        if !in_code && let Some(heading) = line.strip_prefix("## ") {
            let (key, title) = heading.split_once(':').unwrap_or((heading, ""));
            out.push(Topic {
                key: key.trim().to_lowercase(),
                title: title.trim().to_string(),
                text: String::new(),
            });
        }
        if let Some(t) = out.last_mut() {
            t.text.push_str(line);
            t.text.push('\n');
        }
    }
    for t in &mut out {
        t.text.truncate(t.text.trim_end().len());
    }
    out
}

/// One topic by key (case-insensitive).
pub fn topic(key: &str) -> Option<Topic> {
    let key = key.trim().to_lowercase();
    topics().into_iter().find(|t| t.key == key)
}

/// One line per topic: `  key         title`.
pub fn index() -> String {
    topics()
        .iter()
        .map(|t| format!("  {:<11} {}", t.key, t.title))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What `guide` returns without a topic: the intro, the topic list, then the principles
/// and the workflow (the parts every modeling session needs).
pub fn overview() -> String {
    let mut s = format!("{}\n\nTopics:\n{}\n", intro(), index());
    for key in ["principles", "workflow"] {
        if let Some(t) = topic(key) {
            s.push('\n');
            s.push_str(&t.text);
            s.push('\n');
        }
    }
    s
}

/// The text for `topic` (None: the overview; "all": the whole guide).
pub fn text(topic_key: Option<&str>) -> ToolResult<String> {
    match topic_key.map(str::trim) {
        None | Some("") => Ok(overview()),
        Some(k) if k.eq_ignore_ascii_case("all") => Ok(MODELING_GUIDE.to_string()),
        Some(k) => topic(k).map(|t| t.text).ok_or_else(|| {
            let keys: Vec<String> = topics().into_iter().map(|t| t.key).collect();
            ToolError::invalid(format!("unknown guide topic '{k}'"))
                .hint(format!("topics: {}, or all", keys.join(", ")))
        }),
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuideParams {
    /// Topic key (see the list returned without a topic), or "all" for the whole guide.
    #[serde(default)]
    pub topic: Option<String>,
}

pub fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec::new(
        "guide",
        "server",
        ToolKind::Read,
        Scope::Server,
        "Return the modeling guide: how to build an asset that matches its reference (polygon budget and kind of paint, silhouette-first block-out, \
shaping at vertex level, secondary details, checking against the reference, paint, PBR textures, export) and the mistakes to avoid. \
Without a topic: the principles, the workflow and the list of topics. Read it before modeling, and the topic of each \
stage when you reach it. Example: guide {}; guide {\"topic\":\"blockout\"}",
        guide,
    )]
}

fn guide(_ctx: &ToolContext, p: GuideParams) -> ToolResult<ToolOutput> {
    let topics: Vec<_> = topics()
        .into_iter()
        .map(|t| json!({ "topic": t.key, "title": t.title }))
        .collect();
    Ok(ToolOutput::json(json!({
        "topic": p.topic.as_deref().unwrap_or("overview"),
        "text": text(p.topic.as_deref())?,
        "topics": topics,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_are_parsed_in_order() {
        let t = topics();
        let keys: Vec<&str> = t.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys.first(), Some(&"principles"));
        for k in [
            "workflow",
            "reference",
            "blockout",
            "shaping",
            "detail",
            "checking",
            "brief",
            "paint",
            "texture",
            "cli",
            "mistakes",
        ] {
            assert!(keys.contains(&k), "missing topic {k}: {keys:?}");
        }
        for topic in &t {
            assert!(topic.text.starts_with("## "), "{}", topic.key);
            assert!(!topic.title.is_empty(), "{} has no title", topic.key);
            assert!(
                !topic.text.contains("\n## "),
                "{} swallowed the next topic",
                topic.key
            );
        }
        let mut keys_sorted = keys.clone();
        keys_sorted.sort_unstable();
        keys_sorted.dedup();
        assert_eq!(keys_sorted.len(), keys.len(), "duplicate topic keys");
    }

    #[test]
    fn overview_lists_topics_and_unknown_topics_are_explained() {
        let o = text(None).unwrap();
        assert!(o.contains("## Principles") && o.contains("## Workflow") && o.contains("blockout"));
        assert!(text(Some("BLOCKOUT")).unwrap().starts_with("## Blockout"));
        assert_eq!(text(Some("all")).unwrap(), MODELING_GUIDE);
        let e = text(Some("nope")).unwrap_err();
        assert!(e.hint.unwrap().contains("blockout"));
    }
}
