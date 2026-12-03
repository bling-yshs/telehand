//! Harness for end-to-end tests: a real server and runner in one process,
//! driven through a real MCP client.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use rmcp::{
    RoleClient,
    model::{CallToolRequestParams, CallToolResult, ClientConfig, ContentBlock, ProtocolVersion},
    service::{ClientLifecycleMode, ClientServiceExt, RunningService},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::Value;
use telehand_proto::ProjectInfo;
use telehand_runner::{ConfigWatcher, RunExit, RunnerConfig};
use telehand_server::{RunningServer, ServeOptions};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use serde_json::json;

/// reqwest is built without a default TLS crypto provider (the runner uses
/// ring), so one must be installed before any HTTP client is built.
fn install_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub struct Env {
    pub tmp: TempDir,
    pub data_dir: PathBuf,
    pub key: String,
    pub server_url: String,
    server: Option<RunningServer>,
}

impl Env {
    /// Start a server with one key.
    pub async fn start() -> Env {
        install_tls();
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let key = telehand_server::keys::create_in_file(&data_dir, None).unwrap();
        let server = telehand_server::start(ServeOptions {
            listen: "127.0.0.1:0".parse().unwrap(),
            data_dir: data_dir.clone(),
        })
        .await
        .unwrap();
        let server_url = format!("http://{}", server.addr);
        Env {
            tmp,
            data_dir,
            key,
            server_url,
            server: Some(server),
        }
    }

    pub fn mcp_url(&self) -> String {
        telehand_proto::mcp_url(&self.server_url, &self.key)
    }

    /// Create a directory inside the test's temp dir and return its canonical
    /// path, spelled as the runner stores project folders.
    pub fn dir(&self, rel: &str) -> PathBuf {
        let path = self.tmp.path().join(rel);
        std::fs::create_dir_all(&path).unwrap();
        PathBuf::from(telehand_runner::config::canonical_dir(&path).unwrap())
    }

    /// A registered runner config with the given projects (name, main folder).
    pub fn runner_config(&self, projects: &[(&str, &Path)]) -> RunnerConfig {
        RunnerConfig {
            server_url: self.server_url.clone(),
            key: self.key.clone(),
            projects: projects
                .iter()
                .map(|(name, dir)| ProjectInfo {
                    name: name.to_string(),
                    main_folder: dir.to_string_lossy().into_owned(),
                    extra_folders: Vec::new(),
                })
                .collect(),
        }
    }

    /// Start a runner with a fixed config.
    pub fn start_runner(&self, config: RunnerConfig) -> Runner {
        let (_, config) = tokio::sync::watch::channel(config);
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(telehand_runner::run(config, shutdown.clone(), |_| {}));
        Runner {
            shutdown,
            task,
            _watcher: None,
        }
    }

    /// Start a runner with a fixed config whose MCP proxy reads Claude Code's
    /// config from `claude_config`.
    pub fn start_runner_with_claude_config(
        &self,
        config: RunnerConfig,
        claude_config: &Path,
    ) -> Runner {
        let (_, config) = tokio::sync::watch::channel(config);
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(telehand_runner::run_with_claude_config(
            config,
            shutdown.clone(),
            |_| {},
            Some(claude_config.to_path_buf()),
        ));
        Runner {
            shutdown,
            task,
            _watcher: None,
        }
    }

    /// Save `config` to `path` and start a runner that watches the file, as
    /// `telehand-runner run` does.
    pub fn start_runner_watching(&self, path: &Path, config: RunnerConfig) -> Runner {
        config.save(path).unwrap();
        let (config, watcher) = telehand_runner::watch_config(path, config).unwrap();
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(telehand_runner::run(config, shutdown.clone(), |_| {}));
        Runner {
            shutdown,
            task,
            _watcher: Some(watcher),
        }
    }

    pub async fn client(&self) -> Client {
        Client::connect(&self.mcp_url()).await
    }

    pub async fn stop_server(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop().await.unwrap();
        }
    }

    /// Stop the server and start a new one (on a new port) with the same data dir.
    pub async fn restart_server(&mut self) {
        self.restart_server_on("127.0.0.1:0".parse().unwrap()).await;
    }

    /// Stop the server and start a new one on the same port with the same data dir.
    pub async fn restart_server_same_port(&mut self) {
        let addr = self.server.as_ref().expect("server running").addr;
        self.restart_server_on(addr).await;
    }

    async fn restart_server_on(&mut self, listen: std::net::SocketAddr) {
        self.stop_server().await;
        let server = telehand_server::start(ServeOptions {
            listen,
            data_dir: self.data_dir.clone(),
        })
        .await
        .unwrap();
        self.server_url = format!("http://{}", server.addr);
        self.server = Some(server);
    }
}

pub struct Runner {
    shutdown: CancellationToken,
    task: JoinHandle<anyhow::Result<RunExit>>,
    _watcher: Option<ConfigWatcher>,
}

impl Runner {
    pub async fn stop(self) {
        self.shutdown.cancel();
        let _ = self.task.await;
    }

    /// Wait for the runner to exit on its own.
    pub async fn exit(self) -> RunExit {
        tokio::time::timeout(Duration::from_secs(10), self.task)
            .await
            .expect("runner did not exit")
            .unwrap()
            .unwrap()
    }
}

pub struct Client {
    service: RunningService<RoleClient, ClientConfig>,
    /// Passed as the `project` argument of the tools that take one, unless
    /// the call names a project itself.
    project: Mutex<Option<String>>,
}

/// Tools that take no `project` argument.
const TOOLS_WITHOUT_PROJECT: [&str; 5] = [
    "list_project",
    "bash_result",
    "bash_kill",
    "mcp_list",
    "mcp_call",
];

impl Client {
    /// Connect with the stateless MCP protocol (2026-07-28), like current
    /// Claude Code: no `initialize`, no session.
    pub async fn connect(url: &str) -> Client {
        install_tls();
        let transport = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(url.to_string()),
        );
        let service = ClientConfig::default()
            .serve_with_lifecycle(
                transport,
                ClientLifecycleMode::Discover {
                    preferred_versions: vec![ProtocolVersion::V_2026_07_28],
                },
            )
            .await
            .unwrap();
        Client {
            service,
            project: Mutex::new(None),
        }
    }

    /// Pass `name` as the `project` argument of later calls.
    pub fn use_project(&self, name: &str) {
        *self.project.lock().unwrap() = Some(name.to_string());
    }

    pub async fn tools(&self) -> Vec<rmcp::model::Tool> {
        self.service.list_all_tools().await.unwrap()
    }

    pub async fn tool_names(&self) -> Vec<String> {
        self.tools()
            .await
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect()
    }

    pub async fn call(&self, tool: &str, args: Value) -> CallToolResult {
        let mut args = match args {
            Value::Object(map) => map,
            _ => panic!("tool arguments must be an object"),
        };
        let project = self.project.lock().unwrap().clone();
        if let Some(project) = project
            && !TOOLS_WITHOUT_PROJECT.contains(&tool)
            && !args.contains_key("project")
        {
            args.insert("project".to_string(), Value::String(project));
        }
        self.service
            .call_tool(CallToolRequestParams::new(tool.to_string()).with_arguments(args))
            .await
            .unwrap()
    }

    /// Call a tool that must succeed; returns its text.
    pub async fn ok(&self, tool: &str, args: Value) -> String {
        let result = self.call(tool, args).await;
        let text = text(&result);
        assert_ne!(result.is_error, Some(true), "{tool} failed: {text}");
        text
    }

    /// Call a tool that must fail; returns its error text.
    pub async fn err(&self, tool: &str, args: Value) -> String {
        let result = self.call(tool, args).await;
        let text = text(&result);
        assert_eq!(result.is_error, Some(true), "{tool} should fail: {text}");
        text
    }

    /// Wait until the runner is connected.
    pub async fn wait_online(&self) {
        for _ in 0..100 {
            if self.call("list_project", json!({})).await.is_error != Some(true) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("runner did not come online");
    }

    /// Wait until the runner is disconnected.
    pub async fn wait_offline(&self) {
        for _ in 0..100 {
            if self.call("list_project", json!({})).await.is_error == Some(true) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("runner did not go offline");
    }
}

/// HTTP status of an MCP `initialize` POST to `url`.
pub async fn mcp_status(url: &str) -> u16 {
    install_tls();
    reqwest::Client::new()
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// All text blocks of a tool result, joined by newlines.
pub fn text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}
