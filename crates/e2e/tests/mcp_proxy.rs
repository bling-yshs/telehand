//! mcp_list / mcp_call: the MCP servers of Claude Code's user scope on the
//! runner machine, reached through the agent's MCP endpoint.

use std::{path::Path, time::Duration};

use rmcp::model::ContentBlock;
use serde_json::Value;
use telehand_e2e::{Client, Env, json};

const FAKE: &str = env!("CARGO_BIN_EXE_telehand-fake-mcp");

fn write_claude_config(path: &Path, config: Value) {
    std::fs::write(path, serde_json::to_string_pretty(&config).unwrap()).unwrap();
}

/// A user-scope config with the fake server, whose FAKE_VAR is `var`.
fn fake_servers(var: &str) -> Value {
    json!({
        "fake": {"command": FAKE, "env": {"FAKE_VAR": var}},
    })
}

async fn info(client: &Client) -> (String, String) {
    let text = client
        .ok("mcp_call", json!({"server": "fake", "tool": "info"}))
        .await;
    let mut pid = String::new();
    let mut var = String::new();
    for part in text.split_whitespace() {
        if let Some(value) = part.strip_prefix("pid=") {
            pid = value.to_string();
        } else if let Some(value) = part.strip_prefix("var=") {
            var = value.to_string();
        }
    }
    (pid, var)
}

#[tokio::test]
async fn lists_and_calls_the_servers_of_claude_code() {
    let env = Env::start().await;
    let claude_config = env.tmp.path().join("claude.json");
    write_claude_config(
        &claude_config,
        json!({
            "projects": {"/somewhere": {"mcpServers": {"local": {"command": FAKE}}}},
            "mcpServers": {
                "fake": {
                    "command": FAKE,
                    "env": {"FAKE_VAR": "${TELEHAND_E2E_SURELY_UNSET:-from-default}"}
                },
                "old": {"type": "sse", "url": "http://127.0.0.1:9/sse"},
                "itself": {"type": "http", "url": env.mcp_url()}
            }
        }),
    );
    let runner = env.start_runner_with_claude_config(env.runner_config(&[]), &claude_config);
    let client = env.client().await;
    client.wait_online().await;

    let tools = client.tools().await;
    for name in ["mcp_list", "mcp_call"] {
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("missing tool {name}"));
        let properties = tool.input_schema.get("properties").unwrap();
        assert!(properties.get("project").is_none(), "{name} takes no project");
    }

    // Listing the servers starts none of them; project-scoped servers and
    // the runner's own MCP URL are left out.
    let servers = client.ok("mcp_list", json!({})).await;
    assert!(servers.contains("- fake (stdio): not started"), "{servers}");
    assert!(servers.contains("- old (sse): unavailable"), "{servers}");
    assert!(!servers.contains("itself"), "{servers}");
    assert!(!servers.contains("local"), "{servers}");

    let fake_tools = client.ok("mcp_list", json!({"server": "fake"})).await;
    assert!(fake_tools.contains("## echo"), "{fake_tools}");
    assert!(fake_tools.contains("Return the given text."), "{fake_tools}");
    assert!(fake_tools.contains("Input schema: {"), "{fake_tools}");
    let servers = client.ok("mcp_list", json!({})).await;
    assert!(servers.contains("- fake (stdio): running"), "{servers}");

    let echoed = client
        .ok(
            "mcp_call",
            json!({"server": "fake", "tool": "echo", "arguments": {"text": "hello"}}),
        )
        .await;
    assert_eq!(echoed, "hello");
    let echoed = client
        .ok(
            "mcp_call",
            json!({"server": "fake", "tool": "echo", "arguments": "{\"text\": \"as string\"}"}),
        )
        .await;
    assert_eq!(echoed, "as string");

    // Text only: the image becomes a placeholder.
    let result = client
        .call("mcp_call", json!({"server": "fake", "tool": "image"}))
        .await;
    assert!(
        result
            .content
            .iter()
            .all(|block| matches!(block, ContentBlock::Text(_))),
        "{result:?}"
    );
    let text = telehand_e2e::text(&result);
    assert_eq!(text, "a picture\n[image omitted: image/png]");

    let structured = client
        .ok("mcp_call", json!({"server": "fake", "tool": "structured"}))
        .await;
    assert_eq!(structured, r#"{"answer":42}"#);

    let failed = client
        .err("mcp_call", json!({"server": "fake", "tool": "fail"}))
        .await;
    assert_eq!(failed, "it broke");

    let (_, var) = info(&client).await;
    assert_eq!(var, "from-default");

    let unknown = client
        .err("mcp_call", json!({"server": "nope", "tool": "echo"}))
        .await;
    assert!(unknown.contains("MCP server 'nope' not found"), "{unknown}");
    assert!(unknown.contains("Available servers: fake, old"), "{unknown}");

    let unknown = client
        .err("mcp_call", json!({"server": "fake", "tool": "nope"}))
        .await;
    assert!(
        unknown.contains("Tool 'nope' not found on MCP server 'fake'"),
        "{unknown}"
    );
    assert!(unknown.contains("echo, image"), "{unknown}");

    let unavailable = client
        .err("mcp_call", json!({"server": "old", "tool": "x"}))
        .await;
    assert!(
        unavailable.contains("MCP server 'old' is unavailable"),
        "{unavailable}"
    );

    runner.stop().await;
}

#[tokio::test]
async fn restarts_a_server_whose_config_changed() {
    let env = Env::start().await;
    let claude_config = env.tmp.path().join("claude.json");
    write_claude_config(&claude_config, json!({"mcpServers": fake_servers("one")}));
    let runner = env.start_runner_with_claude_config(env.runner_config(&[]), &claude_config);
    let client = env.client().await;
    client.wait_online().await;

    let (pid, var) = info(&client).await;
    assert_eq!(var, "one");

    // Claude Code rewrites the file all the time; unrelated changes keep the
    // server running.
    tokio::time::sleep(Duration::from_millis(50)).await;
    write_claude_config(
        &claude_config,
        json!({"numStartups": 7, "mcpServers": fake_servers("one")}),
    );
    let (same_pid, _) = info(&client).await;
    assert_eq!(same_pid, pid);

    tokio::time::sleep(Duration::from_millis(50)).await;
    write_claude_config(&claude_config, json!({"mcpServers": fake_servers("two")}));
    let (new_pid, var) = info(&client).await;
    assert_eq!(var, "two");
    assert_ne!(new_pid, pid);

    // A removed server is gone.
    tokio::time::sleep(Duration::from_millis(50)).await;
    write_claude_config(&claude_config, json!({"mcpServers": {}}));
    let servers = client.ok("mcp_list", json!({})).await;
    assert!(servers.contains("No MCP servers are configured"), "{servers}");

    runner.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_server_that_fails_to_start_shows_its_stderr() {
    let env = Env::start().await;
    let claude_config = env.tmp.path().join("claude.json");
    write_claude_config(
        &claude_config,
        json!({"mcpServers": {
            "broken": {"command": "sh", "args": ["-c", "echo boom >&2; exit 1"]}
        }}),
    );
    let runner = env.start_runner_with_claude_config(env.runner_config(&[]), &claude_config);
    let client = env.client().await;
    client.wait_online().await;

    let error = client
        .err("mcp_list", json!({"server": "broken"}))
        .await;
    assert!(
        error.contains("Failed to start MCP server 'broken'"),
        "{error}"
    );
    assert!(error.contains("boom"), "{error}");
    let servers = client.ok("mcp_list", json!({})).await;
    assert!(servers.contains("- broken (stdio): failed to start"), "{servers}");

    runner.stop().await;
}
