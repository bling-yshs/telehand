//! Running the runner in the background, and its state as shown.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use telehand_runner::{RunExit, RunStatus, RunnerConfig};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub enum Status {
    Unregistered,
    Stopped,
    Connecting,
    Connected,
    Reconnecting(Duration),
    Replaced,
    KeyRejected,
    Failed(String),
}

impl Status {
    pub fn text(&self) -> String {
        match self {
            Self::Unregistered => "未注册：请在“设置”里填写服务器地址和 Key".into(),
            Self::Stopped => "已停止".into(),
            Self::Connecting => "连接中…".into(),
            Self::Connected => "已连接".into(),
            Self::Reconnecting(delay) => format!("连接断开，{} 秒后重连", delay.as_secs()),
            Self::Replaced => "已停止：另一个 runner 用同一个 Key 连上了服务器".into(),
            Self::KeyRejected => "已停止：服务器拒绝了这个 Key（不存在或已删除）".into(),
            Self::Failed(error) => format!("出错：{error}"),
        }
    }

    /// The colour: 0 idle, 1 connected, 2 error, 3 connecting.
    pub fn kind(&self) -> i32 {
        match self {
            Self::Connected => 1,
            Self::Replaced | Self::KeyRejected | Self::Failed(_) => 2,
            Self::Connecting | Self::Reconnecting(_) => 3,
            Self::Unregistered | Self::Stopped => 0,
        }
    }

    pub fn running(&self) -> bool {
        matches!(
            self,
            Self::Connecting | Self::Connected | Self::Reconnecting(_)
        )
    }
}

impl From<RunStatus> for Status {
    fn from(status: RunStatus) -> Self {
        match status {
            RunStatus::Connecting => Self::Connecting,
            RunStatus::Connected { .. } => Self::Connected,
            RunStatus::Reconnecting { delay } => Self::Reconnecting(delay),
        }
    }
}

struct Task {
    shutdown: CancellationToken,
    handle: JoinHandle<()>,
}

pub struct Runner {
    rt: Handle,
    config_path: PathBuf,
    /// Called with each new status, from any thread.
    report: fn(Status),
    task: Mutex<Option<Task>>,
}

impl Runner {
    pub fn new(rt: Handle, config_path: PathBuf, report: fn(Status)) -> Self {
        Self {
            rt,
            config_path,
            report,
            task: Mutex::new(None),
        }
    }

    /// Connects to the server and serves tool calls, unless already doing so.
    pub fn start(&self) {
        let mut task = self.task.lock().unwrap();
        if task.as_ref().is_some_and(|t| !t.handle.is_finished()) {
            return;
        }
        let config = match RunnerConfig::load(&self.config_path) {
            Ok(config) => config,
            Err(e) => return (self.report)(Status::Failed(format!("{e:#}"))),
        };
        if !config.is_registered() {
            return (self.report)(Status::Unregistered);
        }
        // Full outputs of long commands left from earlier runs.
        telehand_tools::clean_task_output();
        let shutdown = CancellationToken::new();
        let token = shutdown.clone();
        let path = self.config_path.clone();
        let report = self.report;
        let handle = self.rt.spawn(async move {
            // Project changes take effect without a restart; if the config
            // can't be watched, they take one.
            let (config, watcher) = match telehand_runner::watch_config(&path, config.clone()) {
                Ok((config, watcher)) => (config, Some(watcher)),
                Err(e) => {
                    tracing::warn!(
                        "cannot watch the config ({e:#}); restart the runner after changing projects"
                    );
                    (tokio::sync::watch::channel(config).1, None)
                }
            };
            let exit = telehand_runner::run(config, token, move |status| report(status.into())).await;
            drop(watcher);
            report(match exit {
                Ok(RunExit::Shutdown) => Status::Stopped,
                Ok(RunExit::Replaced) => {
                    tracing::warn!("another runner connected with the same key; this runner has been replaced");
                    Status::Replaced
                }
                Ok(RunExit::KeyRejected) => {
                    tracing::warn!("the server rejected the key (unknown or removed)");
                    Status::KeyRejected
                }
                Err(e) => {
                    tracing::error!("{e:#}");
                    Status::Failed(format!("{e:#}"))
                }
            });
        });
        *task = Some(Task { shutdown, handle });
    }

    /// Stops serving and waits until stopped. Returns whether it was running.
    pub async fn stop(&self) -> bool {
        let task = self.task.lock().unwrap().take();
        let Some(task) = task else { return false };
        let running = !task.handle.is_finished();
        task.shutdown.cancel();
        let _ = task.handle.await;
        running
    }

    pub fn is_running(&self) -> bool {
        self.task
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|t| !t.handle.is_finished())
    }
}
