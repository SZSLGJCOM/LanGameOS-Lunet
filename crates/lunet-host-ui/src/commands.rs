//! Routes window actions to the host control channel or the local host CLI.

use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};

use crate::{
    args::Page,
    bridge::{self, CommandResult, HostView, SettingsRequest, Siblings},
    control, platform,
};

/// Same wait as `lunet-host` gives its own forwarded commands.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
const RESTART_WAIT: Duration = Duration::from_secs(20);

pub struct App {
    pub state_dir: PathBuf,
    pub siblings: Siblings,
    pub default_state_dir: bool,
}

impl App {
    pub fn view(&self) -> HostView {
        bridge::read_view(
            &self.state_dir,
            control::host_running(&self.state_dir),
            SystemTime::now(),
        )
    }

    fn running(&self) -> bool {
        control::host_running(&self.state_dir)
    }

    fn send(&self, line: &str) -> Result<CommandResult, String> {
        if !self.running() {
            return Err("主机没有在运行".to_owned());
        }
        let reply = control::send(&self.state_dir, line, CONTROL_TIMEOUT)?;
        Ok(CommandResult::of(reply.ok, &reply.text))
    }

    pub(crate) fn state_dir_arguments(&self) -> Vec<std::ffi::OsString> {
        if self.default_state_dir {
            Vec::new()
        } else {
            vec![
                "--state-dir".into(),
                self.state_dir.clone().into_os_string(),
            ]
        }
    }

    /// `lunet-host <arguments> [--state-dir DIR]` without a console window; exit code 0 = ok.
    fn cli(&self, arguments: &[&str]) -> Result<CommandResult, String> {
        let program = self.siblings.host();
        if !program.is_file() {
            return Err(format!("找不到 {}", program.display()));
        }
        let output = platform::hidden(&program)
            .args(arguments)
            .args(self.state_dir_arguments())
            .output()
            .map_err(|error| format!("无法运行 {}：{error}", program.display()))?;
        let text = String::from_utf8_lossy(if output.stdout.is_empty() {
            &output.stderr
        } else {
            &output.stdout
        })
        .into_owned();
        Ok(CommandResult::of(output.status.success(), &text))
    }

    /// `settings …`: on the control channel while the host runs (it serializes settings on its
    /// control thread), otherwise through the CLI, which takes `host.lock` itself.
    fn settings(&self, request: SettingsRequest) -> Result<CommandResult, String> {
        let words = request.words()?;
        if self.running() {
            self.send(&format!("settings {words}"))
        } else {
            self.cli(&["settings", &words])
        }
    }

    fn start(&self) -> Result<CommandResult, String> {
        // Wait for readiness here. The sign-in launcher would report errors in
        // a separate native message box instead of the host window.
        // Never forward the CLI's pairing output or its unfiltered log tail.
        let reply = self.cli(&["start"])?;
        Ok(if reply.ok {
            CommandResult::of(true, "主机已启动")
        } else {
            CommandResult::of(false, "启动失败，请在「诊断」中查看日志。")
        })
    }
}

#[tauri::command(async)]
pub fn snapshot_get(app: State<'_, App>) -> HostView {
    app.view().for_window(None)
}

#[tauri::command(async)]
pub fn update_info(app: State<'_, App>) -> Result<crate::updates::windows::Info, String> {
    crate::updates::windows::info(&app)
}

#[tauri::command(async)]
pub fn update_check(
    app: State<'_, App>,
    updates: State<'_, crate::updates::windows::Updates>,
    selection: crate::updates::Selection,
) -> Result<crate::updates::Check, String> {
    updates.check(&app, selection)
}

#[tauri::command(async)]
pub fn update_install(
    app: State<'_, App>,
    updates: State<'_, crate::updates::windows::Updates>,
    handle: AppHandle,
    id: String,
) -> Result<(), String> {
    updates.install(&app, handle, id)
}

#[tauri::command]
pub fn update_cancel(updates: State<'_, crate::updates::windows::Updates>) {
    updates.cancel();
}

/// The offline CLI returns an array. A running host pages its replies at 64 KiB.
#[tauri::command(async)]
pub fn clients_list(app: State<'_, App>) -> Result<Value, String> {
    if !app.running() {
        let reply = app.cli(&["clients"])?;
        if !reply.ok || !reply.value.is_array() {
            return Err(reply
                .value
                .as_str()
                .unwrap_or("读取设备列表失败")
                .to_owned());
        }
        return Ok(json!({ "clients": reply.value }));
    }
    let clients = bridge::read_clients(|line| app.send(line))?;
    Ok(json!({ "clients": clients }))
}

#[tauri::command(async)]
pub fn steam_games_list(app: State<'_, App>) -> Result<Value, String> {
    let reply = app.cli(&["steam-games", "list"])?;
    if !reply.ok || !reply.value["games"].is_array() {
        return Err(reply
            .value
            .as_str()
            .unwrap_or("无法读取 Steam 游戏")
            .to_owned());
    }
    Ok(reply.value)
}

#[tauri::command(async)]
pub fn steam_game_allow(
    app: State<'_, App>,
    app_id: std::num::NonZeroU32,
    allowed: bool,
) -> Result<(), String> {
    let action = if allowed { "allow" } else { "revoke" };
    let reply = if app.running() {
        app.send(&format!("steam-games {action} {app_id}"))?
    } else {
        app.cli(&["steam-games", action, &app_id.to_string()])?
    };
    if !reply.ok {
        return Err(reply
            .value
            .as_str()
            .unwrap_or("无法更改 Steam 游戏授权")
            .to_owned());
    }
    Ok(())
}

#[tauri::command(async)]
pub fn pairing_approve(app: State<'_, App>, request_id: String) -> Result<CommandResult, String> {
    app.send(&bridge::approve_line(&request_id)?)
}

#[tauri::command(async)]
pub fn pairing_reject(app: State<'_, App>, request_id: String) -> Result<CommandResult, String> {
    app.send(&bridge::reject_line(&request_id)?)
}

/// Copies the published pairing string; the WebView has no clipboard permission.
#[tauri::command(async)]
pub fn pairing_copy(app: State<'_, App>) -> Result<(), String> {
    let view = app.view();
    let uri = view.pairing_uri().ok_or("当前没有可复制的配对信息")?;
    platform::copy_text(uri)
}

#[tauri::command(async)]
pub fn folder_open(app: State<'_, App>) -> Result<(), String> {
    platform::open_folder(&app.state_dir)
}

#[tauri::command(async)]
pub fn session_disconnect(
    app: State<'_, App>,
    fingerprint: String,
) -> Result<CommandResult, String> {
    app.send(&bridge::disconnect_line(&fingerprint)?)
}

#[tauri::command(async)]
pub fn device_revoke(app: State<'_, App>, fingerprint: String) -> Result<CommandResult, String> {
    app.send(&bridge::revoke_line(&fingerprint)?)
}

#[tauri::command(async)]
pub fn settings_get(app: State<'_, App>) -> Result<CommandResult, String> {
    app.settings(SettingsRequest::Get)
}

#[tauri::command(async)]
pub fn settings_set(
    app: State<'_, App>,
    revision: u64,
    values: Value,
) -> Result<CommandResult, String> {
    app.settings(SettingsRequest::Set { revision, values })
}

#[tauri::command(async)]
pub fn settings_migrate(
    app: State<'_, App>,
    action: String,
    revision: Option<u64>,
    sha256: Option<String>,
) -> Result<CommandResult, String> {
    app.settings(SettingsRequest::migration(&action, revision, sha256)?)
}

/// Sign-in autostart registers only `start`. The host writes the Run value.
#[tauri::command(async)]
pub fn autostart_set(app: State<'_, App>, enabled: bool) -> Result<CommandResult, String> {
    let action = if enabled { "enable" } else { "disable" };
    if app.running() {
        app.send(&format!("autostart {action}"))
    } else {
        app.cli(&["autostart", action])
    }
}

#[tauri::command(async)]
pub fn host_start(app: State<'_, App>) -> Result<CommandResult, String> {
    app.start()
}

/// Stopping is confirmed in the page first; the window itself stays open.
#[tauri::command(async)]
pub fn host_stop(app: State<'_, App>) -> Result<CommandResult, String> {
    app.send("quit")
}

#[tauri::command(async)]
pub fn host_restart(app: State<'_, App>) -> Result<CommandResult, String> {
    if app.running() {
        let reply = app.send("quit")?;
        if !reply.ok {
            return Ok(reply);
        }
        let deadline = Instant::now() + RESTART_WAIT;
        while app.running() {
            if Instant::now() >= deadline {
                return Err("主机没有在 20 秒内停止，未重新启动".to_owned());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    app.start()
}

/// The bounded, redacted tail that `lunet-host log` prints.
#[tauri::command(async)]
pub fn diag_tail_log(app: State<'_, App>, lines: Option<u32>) -> Result<CommandResult, String> {
    let lines = lines.unwrap_or(200).clamp(1, 2000).to_string();
    app.cli(&["log", "--lines", &lines, "--bytes", "65536"])
}

#[tauri::command(async)]
pub fn window_open_approval(handle: AppHandle, request_id: String) -> Result<(), String> {
    let id = bridge::request_id(&request_id)?;
    crate::windows::open_approval(&handle, &id).map_err(|error| error.to_string())
}

/// Brings the main window forward on `page`, creating it if needed.
pub fn navigate(handle: &AppHandle, page: Page) {
    if let Err(error) = crate::windows::open_main(handle, Some(page)) {
        eprintln!("lunet-host-ui: {error}");
    }
    let _ = handle.emit_to("main", "navigate", page.id());
}
