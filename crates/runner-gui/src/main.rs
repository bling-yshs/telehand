//! The runner's Windows GUI: a window and a tray icon around the runner, with
//! project management, autostart and updates.
//!
//! Arguments: `--minimized` starts in the tray (autostart uses it);
//! `--updated` is given by the update to the new exe, which then waits for the
//! old one to exit; `--no-run` keeps the runner stopped at start.

#![windows_subsystem = "windows"]

mod autostart;
mod instance;
mod logs;
mod runner;
mod update;

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use anyhow::bail;
use slint::{
    ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer,
    TimerMode, VecModel,
};
use telehand_runner::{RunnerConfig, config};

use runner::{Runner, Status};

slint::include_modules!();

/// Lines kept in the window's log.
const LOG_LINES: usize = 500;

/// What every thread can reach.
struct App {
    rt: tokio::runtime::Runtime,
    config_path: PathBuf,
    runner: Runner,
    /// The build found by the last update check.
    latest: Mutex<Option<update::BuildInfo>>,
}

static APP: OnceLock<App> = OnceLock::new();

fn app() -> &'static App {
    APP.get().expect("the app is set up first")
}

/// The UI, on the UI thread.
struct Ui {
    window: AppWindow,
    tray: AppTray,
    logs: Rc<VecModel<SharedString>>,
    tray_icons: [Image; 3],
}

thread_local! {
    static UI: OnceCell<Ui> = const { OnceCell::new() };
}

/// Runs `f` with the UI, on the UI thread, from any thread.
fn on_ui(f: impl FnOnce(&Ui) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_ui(f));
}

/// Runs `f` with the UI; call it on the UI thread.
fn with_ui(f: impl FnOnce(&Ui)) {
    UI.with(|ui| {
        if let Some(ui) = ui.get() {
            f(ui)
        }
    });
}

fn main() {
    if let Err(e) = run() {
        let _ = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Telehand Runner")
            .set_description(format!("{e:#}"))
            .show();
    }
}

fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let Some(show_requests) = instance::claim(has("--updated")) else {
        return Ok(());
    };
    update::clean_old();
    let log_lines = logs::init();
    // TLS for wss:// server URLs and for updates.
    let _ = rustls::crypto::ring::default_provider().install_default();
    autostart::refresh();

    let config_path = config::default_path();
    let rt = tokio::runtime::Runtime::new()?;
    let runner = Runner::new(rt.handle().clone(), config_path.clone(), report);
    let _ = APP.set(App {
        rt,
        config_path,
        runner,
        latest: Mutex::new(None),
    });

    let ui = build_ui()?;
    let config = RunnerConfig::load(&app().config_path).unwrap_or_else(|e| {
        tracing::error!("{e:#}");
        RunnerConfig::default()
    });
    ui.refresh_config(&config, true);
    UI.with(|cell| {
        let _ = cell.set(ui);
    });
    let _timers = start_timers(log_lines);
    show_requests.listen(|| on_ui(|ui| ui.show_window()));

    if !has("--minimized") {
        with_ui(|ui| ui.show_window());
    }
    tracing::info!("Telehand Runner {} started", update::version());
    if !config.is_registered() {
        report(Status::Unregistered);
    } else if has("--no-run") {
        report(Status::Stopped);
    } else {
        app().runner.start();
    }

    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// Shows a new status; called from any thread.
fn report(status: Status) {
    on_ui(move |ui| ui.show_status(&status));
}

fn rgba(data: &[u8], size: u32) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        data, size, size,
    ))
}

fn build_ui() -> anyhow::Result<Ui> {
    let window = AppWindow::new()?;
    let tray = AppTray::new()?;
    let logs = Rc::new(VecModel::default());
    window.set_logs(ModelRc::from(logs.clone()));
    window.set_window_icon(rgba(
        include_bytes!(concat!(env!("OUT_DIR"), "/window.rgba")),
        64,
    ));
    window.set_version_text(update::version().into());
    window.set_autostart(autostart::is_enabled());
    let tray_icons = [
        include_bytes!(concat!(env!("OUT_DIR"), "/tray-idle.rgba")).as_slice(),
        include_bytes!(concat!(env!("OUT_DIR"), "/tray-connected.rgba")),
        include_bytes!(concat!(env!("OUT_DIR"), "/tray-error.rgba")),
    ]
    .map(|data| rgba(data, 32));
    tray.set_tray_icon(tray_icons[0].clone());
    tray.set_tray_tooltip("Telehand Runner".into());

    // Closing the window keeps running in the tray.
    window
        .window()
        .on_close_requested(|| slint::CloseRequestResponse::HideWindow);

    tray.on_show_window(|| with_ui(|ui| ui.show_window()));
    tray.on_toggle_runner(|| {
        if app().runner.is_running() {
            stop_runner();
        } else {
            app().runner.start();
        }
    });
    tray.on_quit(|| {
        app().rt.spawn(async {
            app().runner.stop().await;
            on_ui(|_| {
                let _ = slint::quit_event_loop();
            });
        });
    });

    window.on_start_runner(|| app().runner.start());
    window.on_stop_runner(stop_runner);

    window.on_browse_project_folder(|| {
        pick_folder(|ui, folder| ui.window.set_new_project_folder(folder.into()))
    });
    window.on_browse_extra_folder(|| {
        pick_folder(|ui, folder| ui.window.set_extra_folder_input(folder.into()))
    });
    window.on_add_project(|name, folder| {
        edit_config(|config| {
            let dir = config::canonical_dir(&folder_path(&folder))?;
            let name = match name.trim() {
                "" => match Path::new(&dir).file_name() {
                    Some(name) => name.to_string_lossy().into_owned(),
                    None => bail!("这个文件夹没有名字可用，请填写名称"),
                },
                name => name.to_string(),
            };
            config.check_new_name(&name)?;
            let project = config.add_project(Path::new(&dir), Some(&name))?;
            Ok(format!("已添加项目 {}", project.name))
        })
    });
    window.on_rename_project(|name, new_name| {
        let new_name = new_name.trim().to_string();
        if new_name == name.as_str() {
            return true;
        }
        edit_config(|config| {
            config.rename_project(&name, &new_name)?;
            Ok(format!("已将项目 {name} 改名为 {new_name}"))
        })
    });
    window.on_remove_project(|name| {
        let name = name.to_string();
        // A native dialog runs its own message loop: show it off the UI thread.
        std::thread::spawn(move || {
            let answer = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("删除项目")
                .set_description(format!("删除项目 {name}？它的文件夹会保留在磁盘上。"))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if answer == rfd::MessageDialogResult::Yes {
                on_ui(move |_| {
                    edit_config(|config| {
                        config.remove_project(&name)?;
                        Ok(format!("已删除项目 {name}"))
                    });
                });
            }
        });
    });
    window.on_add_folder(|name, folder| {
        edit_config(|config| {
            let project = config.add_folder(&name, &folder_path(&folder))?;
            let added = project.extra_folders.last().expect("just added");
            Ok(format!("已给项目 {name} 添加文件夹 {added}"))
        })
    });
    window.on_remove_folder(|name, folder| {
        edit_config(|config| {
            let removed = config.remove_folder(&name, &folder)?;
            Ok(format!("已从项目 {name} 移除文件夹 {removed}"))
        });
    });

    window.on_register(register);
    window.on_autostart_toggled(|enabled| {
        with_ui(|ui| match autostart::set(enabled) {
            Ok(()) if enabled => ui.notice("已开启开机自启", false),
            Ok(()) => ui.notice("已关闭开机自启", false),
            Err(e) => {
                ui.window.set_autostart(!enabled);
                ui.notice(&format!("{e:#}"), true);
            }
        })
    });
    window.on_check_update(check_update);
    window.on_apply_update(apply_update);

    Ok(Ui {
        window,
        tray,
        logs,
        tray_icons,
    })
}

impl Ui {
    fn show_window(&self) {
        let _ = self.window.show();
        let window = self.window.window();
        window.set_minimized(false);
        // Bring it in front of other programs' windows.
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = window.window_handle().window_handle()
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            // SAFETY: the window's own handle.
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                    handle.hwnd.get() as _,
                );
            }
        }
    }

    fn show_status(&self, status: &Status) {
        let text = status.text();
        self.window.set_status_text(text.as_str().into());
        self.window.set_status_kind(status.kind());
        self.window.set_running(status.running());
        self.tray.set_running(status.running());
        let icon = match status.kind() {
            1 => 1,
            2 => 2,
            _ => 0,
        };
        self.tray.set_tray_icon(self.tray_icons[icon].clone());
        self.tray
            .set_tray_tooltip(format!("Telehand Runner：{text}").into());
    }

    fn notice(&self, text: &str, error: bool) {
        self.window.set_notice_error(error);
        self.window.set_notice(text.into());
    }

    /// Shows the config; with `fields`, also fills the server fields, which
    /// otherwise keep what is being typed.
    fn refresh_config(&self, config: &RunnerConfig, fields: bool) {
        let projects: Vec<ProjectData> = config
            .projects
            .iter()
            .map(|p| ProjectData {
                name: p.name.as_str().into(),
                main_folder: p.main_folder.as_str().into(),
                extra_folders: ModelRc::new(VecModel::from(
                    p.extra_folders
                        .iter()
                        .map(|folder| SharedString::from(folder.as_str()))
                        .collect::<Vec<_>>(),
                )),
            })
            .collect();
        self.window
            .set_projects(ModelRc::new(VecModel::from(projects)));
        let registered = config.is_registered();
        self.window.set_registered(registered);
        self.tray.set_registered(registered);
        let mcp_url = if registered {
            telehand_proto::mcp_url(&config.server_url, &config.key)
        } else {
            String::new()
        };
        self.window.set_mcp_url(mcp_url.into());
        if fields {
            self.window
                .set_server_url(config.server_url.as_str().into());
            self.window.set_key(config.key.as_str().into());
        }
    }
}

/// Moves new log lines into the window, and shows changes others make to the
/// config file (the command line, another editor).
fn start_timers(log_lines: Receiver<String>) -> [Timer; 2] {
    let logs = Timer::default();
    logs.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        with_ui(|ui| {
            let mut added = false;
            while let Ok(line) = log_lines.try_recv() {
                ui.logs.push(line.into());
                added = true;
            }
            if added {
                let excess = ui.logs.row_count().saturating_sub(LOG_LINES);
                for _ in 0..excess {
                    ui.logs.remove(0);
                }
                ui.window.set_log_version(ui.window.get_log_version().wrapping_add(1));
            }
        })
    });

    let config = Timer::default();
    let mut seen = modified(&app().config_path);
    config.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let now = modified(&app().config_path);
        if now == seen {
            return;
        }
        seen = now;
        if let Ok(config) = RunnerConfig::load(&app().config_path) {
            with_ui(|ui| ui.refresh_config(&config, false));
        }
    });
    [logs, config]
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Changes the config file, then shows the result: `change` returns the
/// message to show. Returns whether it succeeded. Call it on the UI thread.
fn edit_config(change: impl FnOnce(&mut RunnerConfig) -> anyhow::Result<String>) -> bool {
    let path = &app().config_path;
    let result = RunnerConfig::load(path).and_then(|mut config| {
        let message = change(&mut config)?;
        config.save(path)?;
        Ok((config, message))
    });
    let mut ok = false;
    with_ui(|ui| match result {
        Ok((config, message)) => {
            ui.refresh_config(&config, false);
            ui.notice(&message, false);
            ok = true;
        }
        Err(e) => ui.notice(&format!("操作失败：{e:#}"), true),
    });
    ok
}

/// Typed or pasted paths; Explorer's "Copy as path" adds quotes.
fn folder_path(input: &str) -> PathBuf {
    PathBuf::from(input.trim().trim_matches('"'))
}

/// Lets the user pick a folder, then hands it to `chosen` on the UI thread.
fn pick_folder(chosen: fn(&Ui, String)) {
    // A native dialog runs its own message loop: show it off the UI thread.
    std::thread::spawn(move || {
        if let Some(folder) = rfd::FileDialog::new().set_title("选择文件夹").pick_folder() {
            let folder = folder.to_string_lossy().into_owned();
            on_ui(move |ui| chosen(ui, folder));
        }
    });
}

fn stop_runner() {
    app().rt.spawn(async {
        app().runner.stop().await;
    });
}

/// Checks the key with the server, saves it, and reconnects with it.
fn register(server_url: SharedString, key: SharedString) {
    let server_url = server_url.trim().trim_end_matches('/').to_string();
    let key = key.trim().to_string();
    if server_url.is_empty() || key.is_empty() {
        with_ui(|ui| ui.notice("请填写服务器地址和 Key", true));
        return;
    }
    with_ui(|ui| ui.window.set_registering(true));
    app().rt.spawn(async move {
        let result = async move {
            telehand_runner::check_key(&server_url, &key).await?;
            let mut config = RunnerConfig::load(&app().config_path)?;
            config.server_url = server_url;
            config.key = key;
            config.save(&app().config_path)?;
            anyhow::Ok(config)
        }
        .await;
        match result {
            Ok(config) => {
                // The server URL and key take a restart.
                app().runner.stop().await;
                app().runner.start();
                on_ui(move |ui| {
                    ui.window.set_registering(false);
                    ui.refresh_config(&config, true);
                    ui.notice("已保存，正在连接服务器", false);
                });
            }
            Err(e) => {
                let message = format!("校验失败：{e:#}");
                on_ui(move |ui| {
                    ui.window.set_registering(false);
                    ui.notice(&message, true);
                });
            }
        }
    });
}

fn check_update() {
    with_ui(|ui| {
        ui.window.set_update_busy(true);
        ui.window.set_update_available(false);
        ui.window.set_update_text("正在检查…".into());
    });
    app().rt.spawn(async {
        let result = update::latest().await;
        let (available, text) = match &result {
            Ok(info) if info.is_update() => (true, format!("发现新版本：\n{}", info.describe())),
            Ok(_) => (false, "已是最新版本。".to_string()),
            Err(e) => (false, format!("检查失败：{e:#}")),
        };
        *app().latest.lock().unwrap() = result.ok().filter(|info| info.is_update());
        on_ui(move |ui| {
            ui.window.set_update_busy(false);
            ui.window.set_update_available(available);
            ui.window.set_update_text(text.into());
        });
    });
}

fn update_progress(text: &'static str) {
    on_ui(move |ui| ui.window.set_update_text(text.into()));
}

fn apply_update() {
    let Some(info) = app().latest.lock().unwrap().clone() else {
        return;
    };
    with_ui(|ui| ui.window.set_update_busy(true));
    app().rt.spawn(async move {
        if let Err(e) = install_update(&info).await {
            let text = format!("更新失败：{e:#}");
            tracing::error!("{text}");
            on_ui(move |ui| {
                ui.window.set_update_busy(false);
                ui.window.set_update_text(text.into());
            });
        }
    });
}

/// Downloads and installs `info`'s build, then starts it and quits. The new
/// instance runs the runner if this one was running it.
async fn install_update(info: &update::BuildInfo) -> anyhow::Result<()> {
    update_progress("正在下载…");
    let new = update::download(info).await?;
    update_progress("正在安装…");
    let was_running = app().runner.stop().await;
    let exe = match update::install(&new) {
        Ok(exe) => exe,
        Err(e) => {
            let _ = std::fs::remove_file(&new);
            if was_running {
                app().runner.start();
            }
            return Err(e);
        }
    };
    let mut command = std::process::Command::new(&exe);
    command.arg("--updated");
    if !was_running {
        command.arg("--no-run");
    }
    if let Err(e) = command.spawn() {
        let restored = update::restore();
        if was_running {
            app().runner.start();
        }
        restored?;
        bail!("启动新版本失败，已还原：{e}");
    }
    tracing::info!("updated to {}; restarting", info.sha);
    on_ui(|_| {
        let _ = slint::quit_event_loop();
    });
    Ok(())
}

/// A null-terminated UTF-16 string for Windows APIs.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
