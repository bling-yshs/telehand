//! Updating to the latest build: CI publishes every successful `dev/**`
//! build to the `auto-build` release, with a `build-info.json` naming the
//! commit. A build whose commit differs from this one's is an update.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const RELEASE: &str = "https://github.com/bling-yshs/telehand/releases/download/auto-build";
const ASSET: &str = "telehand-runner-gui.exe";

/// The commit and branch this exe was built from; none for local builds.
const BUILD_SHA: Option<&str> = option_env!("TELEHAND_BUILD_SHA");
const BUILD_BRANCH: Option<&str> = option_env!("TELEHAND_BUILD_BRANCH");

/// The latest build, as CI describes it in `build-info.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct BuildInfo {
    pub sha: String,
    pub branch: String,
    pub time: String,
    pub message: String,
    /// The SHA-256 of `telehand-runner-gui.exe`, in hex.
    pub gui_sha256: String,
}

impl BuildInfo {
    pub fn is_update(&self) -> bool {
        BUILD_SHA != Some(self.sha.as_str())
    }

    pub fn describe(&self) -> String {
        // CI writes UTC; show local time.
        let time = chrono::DateTime::parse_from_rfc3339(&self.time)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|_| self.time.clone());
        format!(
            "分支：{}\n提交：{}\n构建时间：{time}\n提交信息：{}",
            self.branch,
            short(&self.sha),
            self.message.trim()
        )
    }
}

/// This build, as shown in the window.
pub fn version() -> String {
    match (BUILD_SHA, BUILD_BRANCH) {
        (Some(sha), Some(branch)) => format!("{}（{branch}）", short(sha)),
        (Some(sha), None) => short(sha).to_string(),
        _ => "开发版（本地构建）".to_string(),
    }
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("telehand-runner-gui")
        .connect_timeout(Duration::from_secs(15))
        .build()?)
}

async fn fetch(url: &str) -> anyhow::Result<Vec<u8>> {
    let response = client()?
        .get(url)
        .send()
        .await
        .with_context(|| format!("连接 {url} 失败"))?;
    if !response.status().is_success() {
        bail!("{url} 返回 {}", response.status());
    }
    Ok(response.bytes().await?.to_vec())
}

pub async fn latest() -> anyhow::Result<BuildInfo> {
    let data = fetch(&format!("{RELEASE}/build-info.json")).await?;
    serde_json::from_slice(&data).context("构建信息格式不对")
}

/// Downloads the build next to this exe and checks it is the one `info`
/// describes. Returns where it was saved.
pub async fn download(info: &BuildInfo) -> anyhow::Result<PathBuf> {
    let data = fetch(&format!("{RELEASE}/{ASSET}")).await?;
    let digest: String = Sha256::digest(&data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !digest.eq_ignore_ascii_case(&info.gui_sha256) {
        bail!("下载的文件与构建信息不符（可能正在发布新的构建），请稍后再试");
    }
    let new = exe()?.with_extension("exe.new");
    tokio::fs::write(&new, &data)
        .await
        .with_context(|| format!("写入 {} 失败", new.display()))?;
    Ok(new)
}

fn exe() -> anyhow::Result<PathBuf> {
    std::env::current_exe().context("找不到当前程序的路径")
}

/// Where the replaced exe is kept until the next start.
fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Puts `new` in place of the running exe, which Windows lets be renamed but
/// not replaced: it becomes `.old`. Returns the exe's path.
pub fn install(new: &Path) -> anyhow::Result<PathBuf> {
    let exe = exe()?;
    let old = old_path(&exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).context("重命名当前程序失败")?;
    if let Err(e) = std::fs::rename(new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(e).context("放置新程序失败，已还原");
    }
    Ok(exe)
}

/// Undoes [`install`]: the `.old` exe goes back in place.
pub fn restore() -> anyhow::Result<()> {
    let exe = exe()?;
    std::fs::rename(old_path(&exe), &exe).context("还原旧程序失败")
}

/// Deletes the exe an update left behind. Its process may still be exiting,
/// so this keeps trying for a while, on a thread of its own.
pub fn clean_old() {
    let Ok(exe) = exe() else { return };
    let old = old_path(&exe);
    if !old.exists() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..30 {
            if std::fs::remove_file(&old).is_ok() || !old.exists() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}
