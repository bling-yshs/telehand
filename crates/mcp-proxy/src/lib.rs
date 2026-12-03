//! The `mcp_list` and `mcp_call` tools: calling the MCP servers configured in
//! Claude Code's user scope on the runner machine, text only.
//!
//! Servers start (or connect) on first use, are shared by every agent, and
//! close after being idle for [`IDLE_TIMEOUT`]. The config file is read again
//! whenever it changed; a server whose config changed is restarted.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant, SystemTime},
};

use rmcp::model::{
    CallToolRequest, CallToolRequestParams, CancelledNotificationParam, ClientRequest, JsonObject,
    ServerResult,
};
use rmcp::service::PeerRequestOptions;
use serde_json::Value;
use telehand_proto::{ToolOutput, tool_defs};
use tokio_util::sync::CancellationToken;

mod config;
mod connect;
mod content;

use config::{ServerDef, Transport};
use connect::Conn;

pub use config::default_path;

/// A server unused for this long is closed (stdio servers are stopped).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const REAP_INTERVAL: Duration = Duration::from_secs(30);

/// The MCP servers of one runner. Cheap to clone; clones share the servers.
#[derive(Clone)]
pub struct McpProxy {
    inner: Arc<Inner>,
}

struct Inner {
    /// Claude Code's `.claude.json`; `None` when it cannot be located.
    config_path: Option<PathBuf>,
    /// The runner's own MCP URL, never proxied (that would call itself).
    self_url: Option<String>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Whether `servers` reflects the file as of `mtime`.
    loaded: bool,
    mtime: Option<SystemTime>,
    /// Why the file could not be read last time; `servers` is then the last
    /// successfully read list.
    load_error: Option<String>,
    servers: BTreeMap<String, Arc<Slot>>,
}

struct Slot {
    def: ServerDef,
    /// Locked while connecting, so concurrent calls start the server once.
    conn: tokio::sync::Mutex<Option<Arc<Conn>>>,
    last_used: Mutex<Instant>,
    /// Why the last start failed, until one succeeds.
    last_error: Mutex<Option<String>>,
}

impl Slot {
    fn new(def: ServerDef) -> Self {
        Self {
            def,
            conn: tokio::sync::Mutex::new(None),
            last_used: Mutex::new(Instant::now()),
            last_error: Mutex::new(None),
        }
    }

    fn touch(&self) {
        *self.last_used.lock().unwrap() = Instant::now();
    }

    /// Forget `conn` if it is still the current connection, e.g. because it
    /// died, so the next call starts the server again.
    async fn discard(&self, conn: &Arc<Conn>) {
        let mut current = self.conn.lock().await;
        if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, conn)) {
            *current = None;
        }
    }
}

impl McpProxy {
    /// Proxy the servers in Claude Code's config at `config_path`, except one
    /// at `self_url`. Must be called within a Tokio runtime: idle servers are
    /// closed by a background task, which ends when the last clone is dropped.
    pub fn new(config_path: Option<PathBuf>, self_url: Option<String>) -> Self {
        let inner = Arc::new(Inner {
            config_path,
            self_url,
            state: Mutex::new(State::default()),
        });
        tokio::spawn(reap_idle(Arc::downgrade(&inner)));
        Self { inner }
    }

    /// Run `mcp_list` or `mcp_call`.
    pub async fn execute(&self, tool: &str, args: Value, cancel: &CancellationToken) -> ToolOutput {
        self.refresh();
        match tool {
            tool_defs::MCP_LIST => match args.get("server").and_then(Value::as_str) {
                Some(server) if !server.is_empty() => self.list_tools(server, cancel).await,
                _ => self.list_servers(),
            },
            tool_defs::MCP_CALL => self.call(args, cancel).await,
            _ => ToolOutput::error(format!("Unknown tool: {tool}")),
        }
    }

    /// Read the config again if it changed since it was last read.
    fn refresh(&self) {
        let inner = &self.inner;
        let Some(path) = &inner.config_path else {
            return;
        };
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let mut state = inner.state.lock().unwrap();
        if state.loaded && state.mtime == mtime {
            return;
        }
        let parsed = match mtime {
            // No config: no servers.
            None if !path.exists() => Ok(BTreeMap::new()),
            _ => std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| config::parse(&text, &|name: &str| std::env::var(name).ok())),
        };
        match parsed {
            Ok(defs) => {
                let old = std::mem::take(&mut state.servers);
                for (name, def) in defs {
                    if self.is_self(&def) {
                        continue;
                    }
                    // Keep a server (and its connection) whose config is unchanged.
                    let slot = match old.get(&name) {
                        Some(slot) if slot.def == def => slot.clone(),
                        _ => Arc::new(Slot::new(def)),
                    };
                    state.servers.insert(name, slot);
                }
                state.loaded = true;
                state.mtime = mtime;
                state.load_error = None;
            }
            Err(e) => {
                // Possibly caught mid-write: keep the servers, try again next call.
                tracing::warn!(error = %e, "cannot read {}", path.display());
                state.loaded = false;
                state.load_error = Some(e);
            }
        }
    }

    fn is_self(&self, def: &ServerDef) -> bool {
        let (Some(own), Ok(Transport::Http { url, .. })) = (&self.inner.self_url, &def.transport)
        else {
            return false;
        };
        own.trim_end_matches('/') == url.trim_end_matches('/')
    }

    fn config_display(&self) -> String {
        match &self.inner.config_path {
            Some(path) => path.display().to_string(),
            None => "~/.claude.json".to_string(),
        }
    }

    fn slot(&self, name: &str) -> Result<Arc<Slot>, ToolOutput> {
        let state = self.inner.state.lock().unwrap();
        state.servers.get(name).cloned().ok_or_else(|| {
            let names: Vec<&str> = state.servers.keys().map(String::as_str).collect();
            ToolOutput::error(format!(
                "MCP server '{name}' not found. Available servers: {}",
                if names.is_empty() {
                    "(none)".to_string()
                } else {
                    names.join(", ")
                }
            ))
        })
    }

    fn list_servers(&self) -> ToolOutput {
        let state = self.inner.state.lock().unwrap();
        let mut lines = Vec::new();
        if self.inner.config_path.is_none() {
            return ToolOutput::error(
                "Cannot locate Claude Code's config: the runner has no home directory.",
            );
        }
        if let Some(error) = &state.load_error {
            lines.push(format!(
                "Warning: cannot read {}: {error}",
                self.config_display()
            ));
        }
        if state.servers.is_empty() {
            lines.push(format!(
                "No MCP servers are configured in Claude Code's user scope ({}).",
                self.config_display()
            ));
            return ToolOutput::text(lines.join("\n"));
        }
        lines.push(format!(
            "MCP servers configured in Claude Code's user scope ({}):",
            self.config_display()
        ));
        for (name, slot) in &state.servers {
            lines.push(format!("- {name} ({}): {}", slot.def.kind, status(slot)));
        }
        lines.push(
            "Call mcp_list with `server` to see a server's tools and their input schemas, and mcp_call to call them."
                .to_string(),
        );
        ToolOutput::text(lines.join("\n"))
    }

    /// The connection to server `name`, starting it if needed.
    async fn conn(
        &self,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<(Arc<Slot>, Arc<Conn>), ToolOutput> {
        let slot = self.slot(name)?;
        let transport = match &slot.def.transport {
            Ok(transport) => transport,
            Err(reason) => {
                return Err(ToolOutput::error(format!(
                    "MCP server '{name}' is unavailable: {reason}"
                )));
            }
        };
        slot.touch();
        let mut current = tokio::select! {
            current = slot.conn.lock() => current,
            _ = cancel.cancelled() => return Err(ToolOutput::error("Cancelled")),
        };
        if let Some(conn) = current.as_ref()
            && !conn.is_closed()
        {
            let conn = conn.clone();
            drop(current);
            return Ok((slot, conn));
        }
        *current = None;
        tracing::info!("starting MCP server {name}");
        let result = tokio::select! {
            result = connect::connect(transport) => result,
            _ = cancel.cancelled() => return Err(ToolOutput::error("Cancelled")),
        };
        match result {
            Ok(conn) => {
                let conn = Arc::new(conn);
                *current = Some(conn.clone());
                drop(current);
                *slot.last_error.lock().unwrap() = None;
                slot.touch();
                Ok((slot, conn))
            }
            Err(e) => {
                drop(current);
                tracing::warn!("MCP server {name} failed to start: {e}");
                *slot.last_error.lock().unwrap() = Some(e.clone());
                Err(ToolOutput::error(format!(
                    "Failed to start MCP server '{name}': {e}"
                )))
            }
        }
    }

    /// The server's tools as JSON (name, description, inputSchema, ...).
    async fn fetch_tools(
        &self,
        name: &str,
        slot: &Slot,
        conn: &Arc<Conn>,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, ToolOutput> {
        let result = tokio::select! {
            result = conn.service.peer().list_all_tools() => result,
            _ = cancel.cancelled() => return Err(ToolOutput::error("Cancelled")),
        };
        slot.touch();
        match result {
            Ok(tools) => {
                let tools: Vec<Value> = tools
                    .iter()
                    .filter_map(|tool| serde_json::to_value(tool).ok())
                    .collect();
                let names = tools
                    .iter()
                    .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect();
                *conn.tool_names.lock().unwrap() = Some(names);
                Ok(tools)
            }
            Err(e) => Err(self.service_error(name, slot, conn, e.to_string()).await),
        }
    }

    /// An error talking to a server; a dead connection is dropped so the
    /// next call starts the server again.
    async fn service_error(&self, name: &str, slot: &Slot, conn: &Arc<Conn>, error: String) -> ToolOutput {
        let message = format!("MCP server '{name}' error: {error}");
        if conn.is_closed() {
            slot.discard(conn).await;
            return ToolOutput::error(conn.stderr.explain(format!(
                "{message}\nThe server stopped; it will be started again on the next call."
            )));
        }
        ToolOutput::error(message)
    }

    async fn list_tools(&self, name: &str, cancel: &CancellationToken) -> ToolOutput {
        let (slot, conn) = match self.conn(name, cancel).await {
            Ok(found) => found,
            Err(output) => return output,
        };
        let tools = match self.fetch_tools(name, &slot, &conn, cancel).await {
            Ok(tools) => tools,
            Err(output) => return output,
        };
        if tools.is_empty() {
            return ToolOutput::text(format!("MCP server '{name}' has no tools."));
        }
        let mut text = format!("Tools of MCP server '{name}' (call them with mcp_call):");
        for tool in &tools {
            let tool_name = tool.get("name").and_then(Value::as_str).unwrap_or("");
            text.push_str(&format!("\n\n## {tool_name}"));
            if let Some(description) = tool.get("description").and_then(Value::as_str)
                && !description.trim().is_empty()
            {
                text.push('\n');
                text.push_str(description.trim());
            }
            if let Some(schema) = tool.get("inputSchema") {
                text.push_str(&format!("\nInput schema: {schema}"));
            }
        }
        ToolOutput::text(text)
    }

    async fn call(&self, args: Value, cancel: &CancellationToken) -> ToolOutput {
        let Some(name) = args.get("server").and_then(Value::as_str) else {
            return ToolOutput::error(
                "Missing required argument: server. Call mcp_list to see the servers.",
            );
        };
        let Some(tool) = args.get("tool").and_then(Value::as_str) else {
            return ToolOutput::error(format!(
                "Missing required argument: tool. Call mcp_list with server \"{name}\" to see its tools."
            ));
        };
        let arguments = match parse_arguments(args.get("arguments")) {
            Ok(arguments) => arguments,
            Err(output) => return output,
        };
        let (slot, conn) = match self.conn(name, cancel).await {
            Ok(found) => found,
            Err(output) => return output,
        };

        // Check the tool exists, listing the tools again if it is not among
        // those listed before (the server may have gained it since).
        let known = conn
            .tool_names
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|names| names.iter().any(|n| n == tool));
        if !known {
            if let Err(output) = self.fetch_tools(name, &slot, &conn, cancel).await {
                return output;
            }
            let names = conn.tool_names.lock().unwrap().clone().unwrap_or_default();
            if !names.iter().any(|n| n == tool) {
                return ToolOutput::error(format!(
                    "Tool '{tool}' not found on MCP server '{name}'. Available tools: {}",
                    if names.is_empty() {
                        "(none)".to_string()
                    } else {
                        names.join(", ")
                    }
                ));
            }
        }

        let params = CallToolRequestParams::new(tool.to_string()).with_arguments(arguments);
        let request = ClientRequest::CallToolRequest(CallToolRequest::new(params));
        let peer = conn.service.peer().clone();
        let handle = match peer
            .send_cancellable_request(request, PeerRequestOptions::no_options())
            .await
        {
            Ok(handle) => handle,
            Err(e) => return self.service_error(name, &slot, &conn, e.to_string()).await,
        };
        let id = handle.id.clone();
        let result = tokio::select! {
            result = handle.await_response() => result,
            _ = cancel.cancelled() => {
                let _ = peer
                    .notify_cancelled(CancelledNotificationParam::new(
                        Some(id),
                        Some("cancelled by the agent".to_string()),
                    ))
                    .await;
                slot.touch();
                return ToolOutput::error("Cancelled");
            }
        };
        slot.touch();
        match result {
            Ok(ServerResult::CallToolResult(result)) => content::to_output(&result),
            Ok(other) => {
                let kind = serde_json::to_value(&other)
                    .ok()
                    .and_then(|v| v.get("resultType").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_else(|| "unexpected".to_string());
                ToolOutput::error(format!(
                    "MCP server '{name}' answered with a '{kind}' result, which telehand does not support (it needs interactive input or task polling)."
                ))
            }
            Err(e) => self.service_error(name, &slot, &conn, e.to_string()).await,
        }
    }
}

/// `arguments` as an object; a JSON string holding an object is accepted too.
fn parse_arguments(value: Option<&Value>) -> Result<JsonObject, ToolOutput> {
    let invalid = || {
        ToolOutput::error("Invalid argument: arguments must be a JSON object of the tool's arguments.")
    };
    match value {
        None | Some(Value::Null) => Ok(JsonObject::new()),
        Some(Value::Object(map)) => Ok(map.clone()),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(JsonObject::new()),
        Some(Value::String(text)) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err(invalid()),
        },
        Some(_) => Err(invalid()),
    }
}

fn status(slot: &Slot) -> String {
    if let Err(reason) = &slot.def.transport {
        return format!("unavailable: {reason}");
    }
    match slot.conn.try_lock() {
        Ok(conn) => match conn.as_ref() {
            Some(conn) if !conn.is_closed() => "running".to_string(),
            _ => match slot.last_error.lock().unwrap().as_ref() {
                Some(error) => format!(
                    "failed to start: {} (it will be tried again on next use)",
                    error.lines().next().unwrap_or("")
                ),
                None => "not started".to_string(),
            },
        },
        Err(_) => "starting".to_string(),
    }
}

/// Close servers that have been idle for [`IDLE_TIMEOUT`].
async fn reap_idle(inner: Weak<Inner>) {
    let mut interval = tokio::time::interval(REAP_INTERVAL);
    loop {
        interval.tick().await;
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let slots: Vec<(String, Arc<Slot>)> = {
            let state = inner.state.lock().unwrap();
            state
                .servers
                .iter()
                .map(|(name, slot)| (name.clone(), slot.clone()))
                .collect()
        };
        drop(inner);
        for (name, slot) in slots {
            if slot.last_used.lock().unwrap().elapsed() < IDLE_TIMEOUT {
                continue;
            }
            // Locked: starting. A clone held elsewhere: a call in flight.
            let Ok(mut conn) = slot.conn.try_lock() else {
                continue;
            };
            if conn.as_ref().is_some_and(|c| Arc::strong_count(c) == 1) {
                tracing::info!("closing idle MCP server {name}");
                *conn = None;
            }
        }
    }
}
