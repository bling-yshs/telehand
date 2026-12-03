//! Turning a tool result into text: text passes through, anything else
//! becomes a one-line placeholder.

use rmcp::model::CallToolResult;
use serde_json::Value;
use telehand_proto::{Content, ToolOutput};

pub fn to_output(result: &CallToolResult) -> ToolOutput {
    // Work on the wire form, so every content type is handled the same way
    // whatever the SDK's types look like.
    let wire = serde_json::to_value(result).unwrap_or(Value::Null);
    let blocks = wire
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut has_text = false;
    let mut content: Vec<Content> = blocks
        .iter()
        .map(|block| {
            let (text, is_text) = block_text(block);
            has_text |= is_text;
            Content::Text { text }
        })
        .collect();
    if !has_text
        && let Some(structured) = wire.get("structuredContent")
    {
        content.push(Content::Text {
            text: structured.to_string(),
        });
    }
    if content.is_empty() {
        content.push(Content::Text {
            text: "(no output)".to_string(),
        });
    }
    ToolOutput {
        content,
        is_error: result.is_error == Some(true),
    }
}

/// The text of one content block, and whether it is real text (not a placeholder).
fn block_text(block: &Value) -> (String, bool) {
    let field = |value: &Value, name: &str| value.get(name).and_then(Value::as_str).map(str::to_string);
    let kind = field(block, "type").unwrap_or_default();
    match kind.as_str() {
        "text" => (field(block, "text").unwrap_or_default(), true),
        "image" | "audio" => {
            let mime = field(block, "mimeType").unwrap_or_else(|| "unknown type".to_string());
            (format!("[{kind} omitted: {mime}]"), false)
        }
        "resource" => {
            let resource = block.get("resource").cloned().unwrap_or(Value::Null);
            if let Some(text) = field(&resource, "text") {
                return (text, true);
            }
            let uri = field(&resource, "uri").unwrap_or_default();
            match field(&resource, "mimeType") {
                Some(mime) => (format!("[resource omitted: {uri} ({mime})]"), false),
                None => (format!("[resource omitted: {uri}]"), false),
            }
        }
        "resource_link" => {
            let uri = field(block, "uri").unwrap_or_default();
            match field(block, "name") {
                Some(name) if name != uri => (format!("[resource link: {name} <{uri}>]"), false),
                _ => (format!("[resource link: {uri}]"), false),
            }
        }
        other => (format!("[{other} content omitted]"), false),
    }
}
