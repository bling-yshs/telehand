//! Starting stdio servers and connecting to HTTP servers.

use std::{
    collections::{HashMap, VecDeque},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use rmcp::{
    RoleClient,
    model::{ClientCapabilities, ClientConfig, Implementation, ProtocolVersion},
    service::{ClientLifecycleMode, ClientServiceExt, RunningService},
    transport::{
        StreamableHttpClientTransport, TokioChildProcess,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::config::Transport;

/// Lines of a stdio server's stderr kept to explain failures.
const STDERR_LINES: usize = 20;

/// The last lines a stdio server wrote to stderr.
#[derive(Clone, Default)]
pub struct StderrTail(Arc<Mutex<VecDeque<String>>>);

impl StderrTail {
    fn push(&self, line: String) {
        let mut lines = self.0.lock().unwrap();
        if lines.len() == STDERR_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    /// `message`, followed by the stderr tail if there is one.
    pub fn explain(&self, message: String) -> String {
        let lines = self.0.lock().unwrap();
        if lines.is_empty() {
            return message;
        }
        let tail = lines.iter().map(String::as_str).collect::<Vec<_>>().join("\n");
        format!("{message}\nStderr (last {STDERR_LINES} lines):\n{tail}")
    }
}

/// A connected server.
pub struct Conn {
    pub service: RunningService<RoleClient, ClientConfig>,
    /// Empty for HTTP servers.
    pub stderr: StderrTail,
    /// Names of the server's tools, once listed.
    pub tool_names: Mutex<Option<Vec<String>>>,
}

impl Conn {
    pub fn is_closed(&self) -> bool {
        self.service.is_closed() || self.service.peer().is_transport_closed()
    }
}

fn client_config() -> ClientConfig {
    ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("telehand", env!("CARGO_PKG_VERSION")),
    )
}

/// Prefer the stateless protocol, falling back to `initialize` for servers
/// that do not know it.
fn lifecycle() -> ClientLifecycleMode {
    ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
        legacy_version: None,
    }
}

pub async fn connect(transport: &Transport) -> Result<Conn, String> {
    match transport {
        Transport::Stdio { command, args, env } => stdio(command, args, env).await,
        Transport::Http { url, headers } => http(url, headers).await,
    }
}

async fn stdio(
    command: &str,
    args: &[String],
    env: &std::collections::BTreeMap<String, String>,
) -> Result<Conn, String> {
    // Resolve through PATH (and PATHEXT on Windows), so `npx` finds `npx.cmd`.
    let mut cmd = rmcp::transport::which_command(command)
        .unwrap_or_else(|_| tokio::process::Command::new(command));
    cmd.args(args).envs(env);
    if let Some(home) = dirs::home_dir() {
        cmd.current_dir(home);
    }
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: no console window pops up for the server.
        cmd.creation_flags(0x0800_0000);
    }
    let (process, stderr) = TokioChildProcess::builder(cmd)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to start `{command}`: {e}"))?;
    let tail = StderrTail::default();
    if let Some(stderr) = stderr {
        let tail = tail.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tail.push(line);
            }
        });
    }
    match client_config()
        .serve_with_lifecycle(process, lifecycle())
        .await
    {
        Ok(service) => Ok(Conn {
            service,
            stderr: tail,
            tool_names: Mutex::new(None),
        }),
        Err(e) => {
            // Let the reader catch up with what the server wrote before failing.
            tokio::time::sleep(Duration::from_millis(200)).await;
            Err(tail.explain(format!("MCP handshake failed: {e}")))
        }
    }
}

async fn http(
    url: &str,
    headers: &std::collections::BTreeMap<String, String>,
) -> Result<Conn, String> {
    // TLS for https:// servers (the runner binary installs it too).
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut custom = HashMap::new();
    for (name, value) in headers {
        let header = http::HeaderName::try_from(name.as_str())
            .map_err(|e| format!("invalid header name '{name}': {e}"))?;
        let value = http::HeaderValue::try_from(value.as_str())
            .map_err(|e| format!("invalid value of header '{name}': {e}"))?;
        custom.insert(header, value);
    }
    let config = StreamableHttpClientTransportConfig::with_uri(url.to_string()).custom_headers(custom);
    let transport = StreamableHttpClientTransport::from_config(config);
    match client_config()
        .serve_with_lifecycle(transport, lifecycle())
        .await
    {
        Ok(service) => Ok(Conn {
            service,
            stderr: StderrTail::default(),
            tool_names: Mutex::new(None),
        }),
        Err(e) if e.is_authorization_required() => Err(
            "the server requires OAuth authorization, which telehand does not support (static headers only)"
                .to_string(),
        ),
        Err(e) => Err(format!("MCP handshake failed: {e}")),
    }
}
