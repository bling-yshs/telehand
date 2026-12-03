//! A stdio MCP server for the MCP proxy tests.
//!
//! Tools: `echo` (returns `text`), `image` (text and an image), `structured`
//! (structured content only), `fail` (an error result), `info` (its process
//! ID and the `FAKE_VAR` environment variable).

use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
        Tool,
    },
    service::RequestContext,
};
use serde_json::{Value, json};

struct Fake;

fn object(value: Value) -> JsonObject {
    match value {
        Value::Object(map) => map,
        _ => JsonObject::new(),
    }
}

fn empty_schema() -> JsonObject {
    object(json!({"type": "object", "properties": {}}))
}

impl ServerHandler for Fake {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("fake", "1.0.0"))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(vec![
            Tool::new(
                "echo",
                "Return the given text.",
                object(json!({
                    "type": "object",
                    "properties": {"text": {"type": "string"}},
                    "required": ["text"]
                })),
            ),
            Tool::new("image", "Return a picture.", empty_schema()),
            Tool::new("structured", "Return structured content.", empty_schema()),
            Tool::new("fail", "Always fail.", empty_schema()),
            Tool::new("info", "Process ID and FAKE_VAR.", empty_schema()),
        ]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let result = match request.name.as_ref() {
            "echo" => CallToolResult::success(vec![ContentBlock::text(
                args.get("text").and_then(Value::as_str).unwrap_or(""),
            )]),
            "image" => CallToolResult::success(vec![
                ContentBlock::text("a picture"),
                ContentBlock::image("iVBORw0KGgo=", "image/png"),
            ]),
            "structured" => {
                let mut result = CallToolResult::success(Vec::new());
                result.structured_content = Some(json!({"answer": 42}));
                result
            }
            "fail" => CallToolResult::error(vec![ContentBlock::text("it broke")]),
            "info" => CallToolResult::success(vec![ContentBlock::text(format!(
                "pid={} var={}",
                std::process::id(),
                std::env::var("FAKE_VAR").unwrap_or_else(|_| "unset".to_string())
            ))]),
            name => {
                return Err(ErrorData::invalid_params(
                    format!("unknown tool {name}"),
                    None,
                ));
            }
        };
        Ok(result.into())
    }
}

#[tokio::main]
async fn main() {
    let service = Fake
        .serve(rmcp::transport::stdio())
        .await
        .expect("serve stdio");
    let _ = service.waiting().await;
}
