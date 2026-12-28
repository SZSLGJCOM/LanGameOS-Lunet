//! Windows product entry for a host that keeps running without its console:
//! `install`/`uninstall` (per-user sign-in autostart), `start`/`stop`, `status`,
//! `approve`/`reject`.
//! The host still runs as the signed-in user; see `win/autostart.rs` for why this is not a
//! Windows service.

use std::{
    fs::{self, File, OpenOptions},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{Args, control, state_store, win::autostart};

const PATH_OPTIONS: [&str; 4] = ["state-dir", "ready-file", "report", "input-log"];
const START_TIMEOUT: Duration = Duration::from_secs(60);
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
/// The background host gets no console window and ignores the caller's Ctrl+C.
const BACKGROUND_CREATION_FLAGS: u32 = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
/// Windows-subsystem launcher built from `src/bin/lunet-hostw.rs`, next to `lunet-host.exe`.
pub const LAUNCHER_FILE: &str = "lunet-hostw.exe";

pub fn state_dir(args: &Args) -> PathBuf {
    args.path("state-dir")
        .unwrap_or_else(state_store::default_directory)
}

/// Only the entry point consumes --no-start and --no-wait. The
/// background process already has --tray in its fixed argument list.
fn serve_arguments(raw: &[String], background: bool) -> impl Iterator<Item = &str> {
    crate::command_line::options(raw)
        .filter(move |(word, _)| match *word {
            "--no-start" | "--no-wait" => false,
            "--tray" => !background,
            _ => true,
        })
        .flat_map(|(word, value)| std::iter::once(word).chain(value))
}

/// The launcher next to `executable`, if it was installed with it.
pub fn launcher(executable: &Path) -> Option<PathBuf> {
    let launcher = executable.parent()?.join(LAUNCHER_FILE);
    launcher.is_file().then_some(launcher)
}

pub fn running(state_dir: &Path) -> Result<bool, String> {
    state_store::in_use(state_dir)
}

/// Registers sign-in autostart and returns the registered command line: `lunet-hostw.exe start
/// <serve options>` when the launcher is installed next to `executable`, otherwise
/// `executable start --no-wait <serve options>` (a console window flashes at sign-in). Options
/// are validated first so a typo cannot be persisted.
pub fn install(
    args: &Args,
    raw: &[String],
    executable: &Path,
    value: &autostart::UserValue,
) -> Result<String, String> {
    crate::serve_options(args)?;
    for name in PATH_OPTIONS {
        if args.path(name).is_some_and(|path| !path.is_absolute()) {
            return Err(format!(
                "--{name} 必须是绝对路径：自启动时的工作目录与当前终端不同"
            ));
        }
    }
    let (program, mut arguments) = sign_in_command(executable);
    arguments.extend(serve_arguments(raw, false).map(str::to_owned));
    let line = autostart::command_line(&program, &arguments)?;
    value.write(&line)?;
    Ok(line)
}

/// What `autostart enable|disable` did, with `autostartDetails` read back afterwards.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartChange {
    /// `enable` or `disable`.
    pub action: &'static str,
    /// Whether the `HKCU` Run value was written with a different line, or removed.
    pub changed: bool,
    /// The command line now registered by `enable`; `null` for `disable`.
    pub registered: Option<String>,
    pub autostart_details: autostart::AutostartStatus,
}

/// The read-only autostart view `status` reports (`autostartDetails`).
pub fn autostart_details(
    value: &autostart::UserValue,
    current: Option<&Path>,
) -> autostart::AutostartStatus {
    autostart::detect(&autostart::AutostartSources::system(value), current)
}

/// `autostart enable`: the same registration as `install --no-start` (same validation, the
/// launcher next to `executable` when present), then reads autostart back. Only the `HKCU` Run
/// value is written; nothing under `HKLM` and no scheduled task.
pub fn autostart_enable(
    args: &Args,
    raw: &[String],
    executable: &Path,
    value: &autostart::UserValue,
) -> Result<AutostartChange, String> {
    let before = value.read()?;
    let line = install(args, raw, executable, value)?;
    let details = autostart_details(value, Some(executable));
    let registered = details.entries.iter().any(|entry| {
        entry.kind == autostart::AutostartKind::HkcuRun
            && entry.command.as_deref() == Some(line.as_str())
    });
    if !registered {
        return Err(format!("自启动项写入后回读不一致：{line}"));
    }
    Ok(AutostartChange {
        action: "enable",
        changed: before.as_deref() != Some(line.as_str()),
        registered: Some(line),
        autostart_details: details,
    })
}

/// `autostart disable`: removes the `HKCU` Run value as `uninstall` does, without stopping the
/// host, then reads autostart back. Other entries (`HKLM`, a task) are reported, never removed.
pub fn autostart_disable(
    value: &autostart::UserValue,
    current: Option<&Path>,
) -> Result<AutostartChange, String> {
    let changed = value.remove()?;
    let details = autostart_details(value, current);
    if details
        .entries
        .iter()
        .any(|entry| entry.kind == autostart::AutostartKind::HkcuRun)
    {
        return Err("自启动项删除后回读仍存在".to_owned());
    }
    Ok(AutostartChange {
        action: "disable",
        changed,
        registered: None,
        autostart_details: details,
    })
}

/// The windowless launcher reports failed starts. The console fallback
/// must return immediately so it does not leave a console window open.
fn sign_in_command(executable: &Path) -> (PathBuf, Vec<String>) {
    match launcher(executable) {
        Some(launcher) => (launcher, vec!["start".to_owned()]),
        None => (
            executable.to_path_buf(),
            vec!["start".to_owned(), "--no-wait".to_owned()],
        ),
    }
}

/// The tray uses saved streaming settings and only forwards a custom state directory.
pub fn start_only_command(executable: &Path, state_dir: &Path) -> Result<String, String> {
    let (program, mut arguments) = sign_in_command(executable);
    if state_dir != state_store::default_directory() {
        if !state_dir.is_absolute() {
            return Err(format!(
                "--state-dir 必须是绝对路径：自启动时的工作目录与当前终端不同（{}）",
                state_dir.display()
            ));
        }
        arguments.push("--state-dir".to_owned());
        arguments.push(state_dir.to_string_lossy().into_owned());
    }
    autostart::command_line(&program, &arguments)
}

/// The control command `autostart enable`: registers [`start_only_command`] in the `HKCU` Run
/// value and reads it back. The CLI `lunet-host autostart enable [serve options]` is unchanged.
pub fn autostart_enable_start_only(
    executable: &Path,
    value: &autostart::UserValue,
    state_dir: &Path,
) -> Result<AutostartChange, String> {
    let before = value.read()?;
    let line = start_only_command(executable, state_dir)?;
    value.write(&line)?;
    let details = autostart_details(value, Some(executable));
    let registered = details.entries.iter().any(|entry| {
        entry.kind == autostart::AutostartKind::HkcuRun
            && entry.command.as_deref() == Some(line.as_str())
    });
    if !registered {
        return Err(format!("自启动项写入后回读不一致：{line}"));
    }
    Ok(AutostartChange {
        action: "enable",
        changed: before.as_deref() != Some(line.as_str()),
        registered: Some(line),
        autostart_details: details,
    })
}

/// The control command `autostart enable|disable` of a running (or failed) host. `enable`
/// registers only `start` for this executable and state directory; it is hot (the Run value
/// changes now and is used at the next sign-in), the running host is not affected.
pub fn autostart_control(
    action: &str,
    value: &autostart::UserValue,
    executable: &Path,
    state_dir: &Path,
) -> (bool, String) {
    let result = match action {
        "enable" => autostart_enable_start_only(executable, value, state_dir),
        "disable" => autostart_disable(value, Some(executable)),
        other => Err(format!(
            "autostart 只接受 enable 或 disable，收到 {other:?}"
        )),
    };
    match result
        .and_then(|change| serde_json::to_string_pretty(&change).map_err(|error| error.to_string()))
    {
        Ok(text) => (true, text),
        Err(error) => (
            false,
            format!("lunet-host: autostart {action} failed: {error}"),
        ),
    }
}

/// The `HKCU` Run value as `settings` sees it.
pub struct SystemAutostart<'a> {
    pub value: &'a autostart::UserValue,
    pub executable: PathBuf,
}

impl crate::settings::Autostart for SystemAutostart<'_> {
    fn read(&self) -> Result<Option<String>, String> {
        self.value.read()
    }

    fn write(&self, line: &str) -> Result<(), String> {
        self.value.write(line)
    }

    fn points_to_current(&self, line: &str) -> bool {
        autostart::command_entry(
            autostart::AutostartKind::HkcuRun,
            String::new(),
            line.to_owned(),
            Some(&self.executable),
        )
        .points_to_current_binary
            == Some(true)
    }

    fn details(&self) -> serde_json::Value {
        serde_json::to_value(autostart_details(self.value, Some(&self.executable)))
            .unwrap_or(serde_json::Value::Null)
    }
}

/// One `settings …` command for `settings` (`settings get`, …) from a host that is not running:
/// under `host.lock`, with the registered autostart line as the CLI that the next start uses.
pub fn settings_offline(
    state_dir: &Path,
    rest: &str,
    autostart: &dyn crate::settings::Autostart,
) -> Result<(bool, String), String> {
    let _owner = state_store::lock(state_dir)?;
    let cli = crate::settings::autostart_cli(autostart);
    let context = crate::settings::Context {
        state_dir,
        live: None,
        cli: &cli,
        autostart,
    };
    Ok(crate::settings::command(&context, rest))
}

/// `lunet-host settings …`: forwarded to the running host (which serializes it on its control
/// thread), otherwise executed here holding `host.lock`. A locked state directory whose owner
/// does not answer is `state-in-use`.
pub fn settings(state_dir: &Path, rest: &str) -> Result<(bool, String), String> {
    let in_use = |error: String| {
        let error = crate::settings::SettingsError::new(
            crate::settings::ErrorCode::StateInUse,
            None,
            format!("状态目录被占用，主机没有应答：{error}"),
        );
        Ok((
            false,
            serde_json::to_string_pretty(&serde_json::json!({ "errors": [error] }))
                .map_err(|error| error.to_string())?,
        ))
    };
    if running(state_dir)? {
        return match send(state_dir, &format!("settings {rest}")) {
            Ok(reply) => Ok(reply),
            Err(error) => in_use(error),
        };
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let system = SystemAutostart {
        value: &autostart::RUN_VALUE,
        executable,
    };
    match settings_offline(state_dir, rest, &system) {
        Ok(reply) => Ok(reply),
        Err(error) => in_use(error),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Uninstalled {
    pub autostart_removed: bool,
    pub host_stopped: bool,
}

/// Removes autostart, then stops the running host. Identity, trusted receivers and logs in
/// the state directory are kept; deleting them is a separate, manual decision.
pub fn uninstall(state_dir: &Path, value: &autostart::UserValue) -> Result<Uninstalled, String> {
    let autostart_removed = value.remove()?;
    let host_stopped =
        stop(state_dir).map_err(|error| format!("自启动项已删除，但主机未能停止：{error}"))?;
    Ok(Uninstalled {
        autostart_removed,
        host_stopped,
    })
}

/// Asks the running host to quit and waits until it releases its state. Returns whether a
/// host was running.
pub fn stop(state_dir: &Path) -> Result<bool, String> {
    if !running(state_dir)? {
        return Ok(false);
    }
    // Wait for the state lock rather than a reply: the host may exit before answering.
    let request = control::post(state_dir, "quit")?;
    let deadline = Instant::now() + STOP_TIMEOUT;
    while running(state_dir)? {
        if Instant::now() >= deadline {
            control::withdraw(&request)?;
            return Err(format!(
                "主机已收到停止请求，但 {} 秒内仍未退出",
                STOP_TIMEOUT.as_secs()
            ));
        }
        thread::sleep(POLL_INTERVAL);
    }
    Ok(true)
}

/// Sends one console command (`approve CODE`, `reject CODE`, `clients`, `revoke FP`) to the
/// running host.
pub fn send(state_dir: &Path, command: &str) -> Result<(bool, String), String> {
    if !running(state_dir)? {
        return Err(format!(
            "{} 下没有正在运行的主机；先运行 lunet-host start",
            state_dir.display()
        ));
    }
    let reply = control::send(state_dir, command, CONTROL_TIMEOUT)?;
    let (status, message) = reply.split_once('\n').unwrap_or((reply.as_str(), ""));
    Ok((status == "ok", message.to_owned()))
}

/// `clients` from a running host, read page by page because one control reply is capped at
/// [`control::MAX_RESPONSE_BYTES`]; prints the same JSON array as the offline command.
pub fn clients(state_dir: &Path) -> Result<(bool, String), String> {
    let mut clients = Vec::new();
    let mut total = None;
    loop {
        let offset = clients.len();
        let (ok, reply) = send(state_dir, &format!("clients page {offset}"))?;
        if !ok {
            return Ok((false, reply));
        }
        let page: crate::host_state::ClientPageReply = serde_json::from_str(&reply)
            .map_err(|error| format!("clients page {offset}: {error}"))?;
        if page.offset != offset || page.total != *total.get_or_insert(page.total) {
            return Err("设备列表已变化，请重新读取。".to_owned());
        }
        clients.extend(page.clients);
        match page.next {
            None if clients.len() == page.total => break,
            Some(next) if next == clients.len() && offset < next && next < page.total => {}
            _ => return Err(format!("clients page {offset}: incomplete device list")),
        }
    }
    let text = serde_json::to_string_pretty(&clients).map_err(|error| error.to_string())?;
    Ok((true, text))
}

fn open_log(state_dir: &Path) -> Result<File, String> {
    let path = state_dir.join(control::LOG_FILE);
    state_store::reject_link(&path)?;
    if fs::metadata(&path).is_ok_and(|metadata| metadata.len() > MAX_LOG_BYTES) {
        let previous = state_dir.join(format!("{}.old", control::LOG_FILE));
        let _ = fs::remove_file(&previous);
        fs::rename(&path, &previous).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// The last lines of `host.log`, bounded and redacted (see `log_tail.rs`).
pub fn log(state_dir: &Path, lines: usize, bytes: u64) -> Result<crate::log_tail::LogTail, String> {
    crate::log_tail::read(&state_dir.join(control::LOG_FILE), lines, bytes)
}

fn log_tail(state_dir: &Path) -> String {
    log(state_dir, 20, 64 * 1024)
        .map(|tail| tail.lines.join("\n"))
        .unwrap_or_default()
}

/// A running tray host that could not start: what it reports, with the log tail.
fn failed_start(state_dir: &Path, failure: &crate::host_status::HostIssue) -> String {
    format!(
        "后台主机启动失败：{failure}\n托盘图标保留失败状态；排除问题后运行 lunet-host stop，\
         再运行 lunet-host start。日志 {} 末尾：\n{}",
        state_dir.join(control::LOG_FILE).display(),
        log_tail(state_dir)
    )
}

pub fn print_pairing(state_dir: &Path) {
    match fs::read_to_string(state_dir.join(control::PAIRING_FILE)) {
        Ok(text) => println!("{text}"),
        Err(_) => println!(
            "主机正在运行，但还没有配对信息；查看日志 {}",
            state_dir.join(control::LOG_FILE).display()
        ),
    }
}

/// `CreateProcess` passes every inheritable handle to the child. A background host must not
/// keep this command's stdout/stderr (often a pipe) open, or the caller waits for the host.
fn keep_own_handles_from_child() {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation,
    };
    let handles = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for handle in handles {
        if !handle.is_null() {
            // Not every standard handle can change flags (e.g. none attached); that is harmless.
            let _ = unsafe {
                SetHandleInformation(HANDLE(handle), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
            };
        }
    }
}

/// `serve --tray <options>` for a background host.
fn background_serve(executable: &Path, raw: &[String]) -> Command {
    let mut command = Command::new(executable);
    command
        .arg("serve")
        .arg("--tray")
        .args(serve_arguments(raw, true))
        .creation_flags(BACKGROUND_CREATION_FLAGS);
    command
}

/// Starts `serve` without a console window and with a notification-area icon, logging to the
/// state directory. With `wait`, returns once the host published its pairing information.
pub fn start(args: &Args, raw: &[String], wait: bool) -> Result<(), String> {
    let state_dir = state_dir(args);
    if running(&state_dir)? {
        if let Some(failure) = control::read_failure(&state_dir) {
            return Err(failed_start(&state_dir, &failure));
        }
        println!("主机已在运行（状态目录 {}）", state_dir.display());
        print_pairing(&state_dir);
        return Ok(());
    }
    crate::serve_options(args)?;
    state_store::private_directory(&state_dir)?;
    // Files left by a host that did not exit cleanly; this host publishes fresh ones.
    control::unpublish(&state_dir);
    let log = open_log(&state_dir)?;
    let log_err = log.try_clone().map_err(|error| error.to_string())?;
    keep_own_handles_from_child();
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut child = background_serve(&executable, raw)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        .spawn()
        .map_err(|error| format!("无法启动后台主机：{error}"))?;
    let log_path = state_dir.join(control::LOG_FILE);
    if !wait {
        println!(
            "主机已在后台启动（进程 {}），日志 {}",
            child.id(),
            log_path.display()
        );
        return Ok(());
    }
    let ready = state_dir.join(control::READY_FILE);
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if ready.exists() {
            println!("主机已在后台运行（进程 {}）", child.id());
            print_pairing(&state_dir);
            return Ok(());
        }
        if let Some(failure) = control::read_failure(&state_dir) {
            return Err(failed_start(&state_dir, &failure));
        }
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            return Err(format!(
                "后台主机已退出（{status}），日志 {} 末尾：\n{}",
                log_path.display(),
                log_tail(&state_dir)
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "主机 {} 秒内没有就绪，仍在后台运行；稍后运行 lunet-host status，或查看 {}",
                START_TIMEOUT.as_secs(),
                log_path.display()
            ));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

pub fn status(state_dir: &Path, value: &autostart::UserValue) -> Result<serde_json::Value, String> {
    let running = running(state_dir)?;
    let ready = running
        .then(|| fs::read(state_dir.join(control::READY_FILE)).ok())
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let failure = running.then(|| control::read_failure(state_dir)).flatten();
    let phase = match (running, &failure, &ready) {
        (false, _, _) => "stopped",
        (true, Some(_), _) => "failed",
        (true, None, Some(_)) => "serving",
        (true, None, None) => "starting",
    };
    // `warnings` is the single authoritative list: the host's live warnings (`runtime.json`),
    // falling back to the startup ones in the ready file of an older host.
    let runtime = running.then(|| control::read_runtime(state_dir)).flatten();
    let warnings = match &runtime {
        Some(runtime) => {
            serde_json::to_value(&runtime.warnings).map_err(|error| error.to_string())?
        }
        None => ready
            .as_ref()
            .and_then(|ready| ready.get("warnings").cloned())
            .unwrap_or_else(|| serde_json::json!([])),
    };
    let (encoder, sessions) = match runtime {
        Some(runtime) => (runtime.encoder, runtime.sessions),
        None => (None, None),
    };
    // Live from the trust file, so approve/revoke show up at once; null when it is unreadable.
    let trusted_clients = crate::host_state::trusted_count_in(state_dir).ok();
    let mut ready = ready;
    if let Some(ready) = ready.as_mut().and_then(serde_json::Value::as_object_mut) {
        // Deprecated copy kept for compatibility; always identical to `warnings`.
        ready.insert("warnings".to_owned(), warnings.clone());
        if let Some(count) = trusted_clients {
            ready.insert("trustedClients".to_owned(), count.into());
        }
    }
    Ok(serde_json::json!({
        "statusVersion": crate::host_status::HOST_STATUS_VERSION,
        "running": running,
        "phase": phase,
        "failure": failure,
        "warnings": warnings,
        "autostart": value.read()?,
        "stateDirectory": state_dir,
        "pairingFile": state_dir.join(control::PAIRING_FILE),
        "logFile": state_dir.join(control::LOG_FILE),
        "pairingUri": ready.as_ref().and_then(|ready| ready.get("pairingUri").cloned()),
        "ready": ready,
        // Status version 2 (appended).
        "trustedClients": trusted_clients,
        "encoder": encoder,
        // Appended without a version bump (see `HOST_STATUS_VERSION`): live sessions' video
        // parameters, `null` when no host runs or its runtime file is missing or older.
        "sessions": sessions,
        // Read-only; `autostart` above stays the raw HKCU Run string.
        "autostartDetails": autostart_details(value, std::env::current_exe().ok().as_deref()),
    }))
}

/// `lunet-host stats`: the running host's snapshot, or a `stopped` snapshot when no host runs
/// for the state directory (exit code 0 either way; see README).
pub fn stats(state_dir: &Path) -> Result<(bool, serde_json::Value), String> {
    if !running(state_dir)? {
        let stopped = crate::host_status::HostStatusSnapshot::stopped();
        return Ok((
            true,
            serde_json::to_value(stopped).map_err(|error| error.to_string())?,
        ));
    }
    let (ok, reply) = send(state_dir, "stats")?;
    let value =
        serde_json::from_str(&reply).map_err(|_| format!("主机没有返回状态快照：{reply}"))?;
    Ok((ok, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_line::quote_argument;

    fn test_value() -> autostart::UserValue {
        // A private HKCU key, never the Run key: tests cannot enable sign-in autostart.
        let key: &'static str =
            Box::leak(format!(r"Software\LunetHostTest-{}", uuid::Uuid::new_v4()).into_boxed_str());
        autostart::UserValue {
            key,
            name: "LunetHost",
        }
    }

    fn delete_test_key(value: &autostart::UserValue) {
        let key: Vec<u16> = value.key.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let _ = windows::Win32::System::Registry::RegDeleteKeyW(
                windows::Win32::System::Registry::HKEY_CURRENT_USER,
                windows::core::PCWSTR(key.as_ptr()),
            );
        }
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn entry_flags_are_not_forwarded_to_serve() {
        let raw = strings(&[
            "--no-start",
            "--fps",
            "30",
            "--no-wait",
            "--no-audio",
            "--display",
            "--no-start",
            "--tray",
            "--report",
            "--tray",
        ]);
        let args = Args::parse(&raw).unwrap();
        assert_eq!(args.values["display"], "--no-start");
        assert_eq!(args.values["report"], "--tray");
        assert_eq!(
            serve_arguments(&raw, false).collect::<Vec<_>>(),
            [
                "--fps",
                "30",
                "--no-audio",
                "--display",
                "--no-start",
                "--tray",
                "--report",
                "--tray"
            ],
        );
        assert_eq!(
            serve_arguments(&raw, true).collect::<Vec<_>>(),
            [
                "--fps",
                "30",
                "--no-audio",
                "--display",
                "--no-start",
                "--report",
                "--tray"
            ],
        );
    }

    #[test]
    fn install_validates_before_writing_and_records_start_command() {
        let value = test_value();
        let executable = Path::new(r"C:\Lunet Host\lunet-host.exe");
        let bad = strings(&["--fps", "fast"]);
        assert!(install(&Args::parse(&bad).unwrap(), &bad, executable, &value).is_err());
        let relative = strings(&["--state-dir", "state"]);
        assert!(
            install(
                &Args::parse(&relative).unwrap(),
                &relative,
                executable,
                &value
            )
            .is_err()
        );
        assert_eq!(value.read().unwrap(), None);

        let raw = strings(&[
            "--no-start",
            "--fps",
            "30",
            "--state-dir",
            r"D:\Lunet State",
        ]);
        let args = Args::parse(&raw).unwrap();
        let line = install(&args, &raw, executable, &value).unwrap();
        assert_eq!(
            line,
            r#""C:\Lunet Host\lunet-host.exe" start --no-wait --fps 30 --state-dir "D:\Lunet State""#
        );
        assert_eq!(value.read().unwrap().as_deref(), Some(line.as_str()));
        assert!(value.remove().unwrap());
        delete_test_key(&value);
    }

    #[test]
    fn install_prefers_the_windowless_launcher_next_to_the_host() {
        let value = test_value();
        let directory = std::env::temp_dir().join(format!("lunet-entry {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let executable = directory.join("lunet-host.exe");
        fs::write(&executable, b"").unwrap();
        assert_eq!(launcher(&executable), None);
        fs::write(directory.join(LAUNCHER_FILE), b"").unwrap();
        assert_eq!(launcher(&executable), Some(directory.join(LAUNCHER_FILE)));

        let raw = strings(&["--no-start", "--fec-parity", "10"]);
        let args = Args::parse(&raw).unwrap();
        let line = install(&args, &raw, &executable, &value).unwrap();
        assert_eq!(
            line,
            format!(
                "{} start --fec-parity 10",
                quote_argument(&directory.join(LAUNCHER_FILE).to_string_lossy())
            )
        );
        assert_eq!(value.read().unwrap().as_deref(), Some(line.as_str()));
        assert!(value.remove().unwrap());
        delete_test_key(&value);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn autostart_enable_and_disable_reuse_install_and_read_back() {
        // Private HKCU key only: the real Run key is never touched.
        let value = test_value();
        let directory = std::env::temp_dir().join(format!("lunet-auto {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let executable = directory.join("lunet-host.exe");
        fs::write(&executable, b"").unwrap();

        let bad = strings(&["--fps", "fast"]);
        assert!(autostart_enable(&Args::parse(&bad).unwrap(), &bad, &executable, &value).is_err());
        assert_eq!(
            value.read().unwrap(),
            None,
            "nothing written on invalid options"
        );

        let raw = strings(&["--fps", "30"]);
        let args = Args::parse(&raw).unwrap();
        let change = autostart_enable(&args, &raw, &executable, &value).unwrap();
        let line = format!(
            "{} start --no-wait --fps 30",
            quote_argument(&executable.to_string_lossy())
        );
        assert_eq!(
            change.registered.as_deref(),
            Some(line.as_str()),
            "same line as install"
        );
        assert!(change.changed);
        let details = &change.autostart_details;
        assert!(details.enabled);
        assert_eq!(details.kind, Some(autostart::AutostartKind::HkcuRun));
        assert_eq!(details.via_launcher, Some(false));
        assert_eq!(details.points_to_current_binary, Some(true));
        assert!(
            !autostart_enable(&args, &raw, &executable, &value)
                .unwrap()
                .changed,
            "unchanged"
        );

        // With the launcher next to the host it goes through lunet-hostw, like install.
        fs::write(directory.join(LAUNCHER_FILE), b"").unwrap();
        let change = autostart_enable(&args, &raw, &executable, &value).unwrap();
        assert_eq!(change.autostart_details.via_launcher, Some(true));
        assert_eq!(
            change.autostart_details.points_to_current_binary,
            Some(true)
        );

        let json = serde_json::to_value(&change).unwrap();
        assert_eq!(json["action"], "enable");
        assert_eq!(json["autostartDetails"]["kind"], "hkcu-run");

        let off = autostart_disable(&value, Some(&executable)).unwrap();
        assert!(off.changed);
        assert_eq!(off.registered, None);
        assert!(
            off.autostart_details
                .entries
                .iter()
                .all(|entry| entry.kind != autostart::AutostartKind::HkcuRun)
        );
        assert_eq!(value.read().unwrap(), None);
        assert!(
            !autostart_disable(&value, Some(&executable))
                .unwrap()
                .changed
        );

        // The control command form registers only `start`: no serve options, even when
        // this host was started with some; `--state-dir` only for a non-default directory.
        let default_state = state_store::default_directory();
        let (ok, reply) = autostart_control("enable", &value, &executable, &default_state);
        assert!(ok, "{reply}");
        let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(
            reply["registered"],
            format!(
                "{} start",
                quote_argument(&directory.join(LAUNCHER_FILE).to_string_lossy())
            )
        );
        assert_eq!(reply["autostartDetails"]["viaLauncher"], true);
        assert_eq!(reply["autostartDetails"]["pointsToCurrentBinary"], true);
        let custom = directory.join("state dir");
        let (ok, reply) = autostart_control("enable", &value, &executable, &custom);
        assert!(ok, "{reply}");
        let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(
            reply["registered"],
            format!(
                "{} start --state-dir {}",
                quote_argument(&directory.join(LAUNCHER_FILE).to_string_lossy()),
                quote_argument(&custom.to_string_lossy())
            )
        );
        let (ok, reply) = autostart_control("enable", &value, &executable, Path::new("relative"));
        assert!(!ok && reply.contains("绝对路径"), "{reply}");
        let (ok, _) = autostart_control("toggle", &value, &executable, &default_state);
        assert!(!ok);
        let (ok, reply) = autostart_control("disable", &value, &executable, &default_state);
        assert!(ok, "{reply}");
        assert_eq!(value.read().unwrap(), None);
        delete_test_key(&value);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn start_only_command_has_no_launcher_fallback_options() {
        let directory = std::env::temp_dir().join(format!("lunet-start {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let executable = directory.join("lunet-host.exe");
        fs::write(&executable, b"").unwrap();
        // Without lunet-hostw the console exe must not wait (same rule as install).
        assert_eq!(
            start_only_command(&executable, &state_store::default_directory()).unwrap(),
            format!(
                "{} start --no-wait",
                quote_argument(&executable.to_string_lossy())
            )
        );
        fs::remove_dir_all(directory).unwrap();
    }

    /// The settings commands against the real registry code, on a private test key: offline
    /// `get`/`set`, then the confirmed migration of a registered `start --fps 30` line.
    #[test]
    fn settings_offline_reads_writes_and_migrates_through_the_registry() {
        let value = test_value();
        let directory = std::env::temp_dir().join(format!("lunet-set {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let executable = directory.join("lunet-host.exe");
        fs::write(&executable, b"").unwrap();
        fs::write(directory.join(LAUNCHER_FILE), b"").unwrap();
        let state = directory.join("state");
        let system = SystemAutostart {
            value: &value,
            executable: executable.clone(),
        };
        let run = |line: &str| {
            let (ok, text) = settings_offline(&state, line, &system).unwrap();
            (
                ok,
                serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            )
        };
        let (ok, view) = run("get");
        assert!(ok);
        assert_eq!(view["revision"], 0);
        assert_eq!(view["autostartMigration"], serde_json::Value::Null);
        let (ok, reply) = run(r#"set 0 {"values":{"fps":50}}"#);
        assert!(ok, "{reply}");

        let old = format!(
            "{} start --fps 30 --state-dir {}",
            quote_argument(&directory.join(LAUNCHER_FILE).to_string_lossy()),
            quote_argument(&state.to_string_lossy())
        );
        value.write(&old).unwrap();
        let (_, view) = run("get");
        let fps = view["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["key"] == "fps")
            .unwrap()
            .clone();
        assert_eq!(
            fps["source"], "cli",
            "the autostart line overrides the file"
        );
        assert_eq!(fps["overriddenByCli"], true);
        let plan = &view["autostartMigration"];
        assert_eq!(plan["needed"], true);
        assert_eq!(plan["conflicts"][0]["key"], "fps");
        let (ok, reply) = run(&format!(
            "migrate-autostart apply 1 {}",
            plan["runValueSha256"].as_str().unwrap()
        ));
        assert!(ok, "{reply}");
        let expected = format!(
            "{} start --state-dir {}",
            quote_argument(&directory.join(LAUNCHER_FILE).to_string_lossy()),
            quote_argument(&state.to_string_lossy())
        );
        assert_eq!(value.read().unwrap().as_deref(), Some(expected.as_str()));
        assert_eq!(reply["autostartDetails"]["pointsToCurrentBinary"], true);
        assert!(!state.join(crate::settings::MIGRATION_FILE).exists());

        // A running host's lock: the offline path refuses instead of writing.
        let owner = state_store::lock(&state).unwrap();
        assert!(settings_offline(&state, "get", &system).is_err());
        drop(owner);
        assert!(value.remove().unwrap());
        delete_test_key(&value);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn status_reports_the_registered_windowless_command() {
        let value = test_value();
        let state = std::env::temp_dir().join(format!("lunet-entry-{}", uuid::Uuid::new_v4()));
        state_store::private_directory(&state).unwrap();
        assert_eq!(
            status(&state, &value).unwrap()["autostart"],
            serde_json::Value::Null
        );
        let line = r#""C:\Lunet Host\lunet-hostw.exe" start --fps 30"#;
        value.write(line).unwrap();
        let reported = status(&state, &value).unwrap();
        assert_eq!(reported["autostart"], line, "raw string kept");
        assert_eq!(reported["running"], false);
        assert!(reported["sessions"].is_null(), "no host runs");
        let details = &reported["autostartDetails"];
        assert_eq!(details["enabled"], true);
        assert_eq!(details["kind"], "hkcu-run");
        assert_eq!(details["command"], line);
        assert_eq!(details["executable"], r"C:\Lunet Host\lunet-hostw.exe");
        assert_eq!(details["viaLauncher"], true);
        assert_eq!(
            details["pointsToCurrentBinary"], false,
            "not this test binary"
        );
        assert_eq!(details["entries"][0]["kind"], "hkcu-run");
        assert!(value.remove().unwrap());
        delete_test_key(&value);
        fs::remove_dir_all(state).unwrap();
    }
    /// `status` reports live warnings, encoder and trusted-receiver count; the deprecated
    /// `ready.warnings` always equals `warnings`, and `ready.trustedClients` follows the trust file.
    #[test]
    fn status_overlays_live_warnings_trust_count_and_encoder() {
        let value = test_value();
        let state = std::env::temp_dir().join(format!("lunet-entry-{}", uuid::Uuid::new_v4()));
        let owner = state_store::lock(&state).unwrap();
        control::publish(
            &state,
            &serde_json::json!({"pairingUri": "lunet://pair?x", "trustedClients": 0, "warnings": []}),
            None,
        );
        let trust = |count: u32| {
            let clients: Vec<_> = (0..count)
                .map(|index| {
                    serde_json::json!({
                        "fingerprint": format!("sha256:{index:064x}"),
                        "name": format!("Phone {index}"),
                        "deviceId": format!("device-{index}"),
                    })
                })
                .collect();
            fs::write(
                state.join("trusted-clients.json"),
                serde_json::to_vec(&serde_json::json!({"version": 1, "clients": clients})).unwrap(),
            )
            .unwrap();
        };
        trust(2);
        // An older host publishes no runtime file: startup warnings, encoder null.
        let reported = status(&state, &value).unwrap();
        assert_eq!(reported["phase"], "serving");
        assert_eq!(reported["warnings"], serde_json::json!([]));
        assert!(reported["encoder"].is_null(), "no session yet");
        assert_eq!(reported["trustedClients"], 2);
        assert_eq!(
            reported["ready"]["trustedClients"], 2,
            "live, not the startup 0"
        );

        let warning = crate::host_status::HostIssue::new(
            crate::host_status::HostErrorCode::EncoderFallback,
            "--encoder auto 使用了软件编码器 H264 Encoder MFT",
        );
        control::publish_runtime(
            &state,
            &crate::host_status::RuntimeFacts {
                warnings: vec![warning.clone()],
                encoder: Some(crate::host_status::EncoderStatus {
                    name: "H264 Encoder MFT".to_owned(),
                    hardware: false,
                }),
                sessions: Some(vec![crate::host_status::SessionMedia {
                    peer_fingerprint: "sha256:aa".to_owned(),
                    device_name: Some("Pixel 8".to_owned()),
                    video_width: Some(1920),
                    video_height: Some(1080),
                    video_fps: Some(60),
                    video_codec: Some("h264".to_owned()),
                }]),
            },
        );
        trust(1);
        let reported = status(&state, &value).unwrap();
        assert_eq!(reported["warnings"][0]["code"], "encoder-fallback");
        assert_eq!(
            reported["ready"]["warnings"], reported["warnings"],
            "one source"
        );
        assert_eq!(reported["encoder"]["name"], "H264 Encoder MFT");
        assert_eq!(reported["sessions"][0]["videoWidth"], 1920);
        assert_eq!(reported["sessions"][0]["videoHeight"], 1080);
        assert_eq!(reported["sessions"][0]["videoFps"], 60);
        assert_eq!(reported["sessions"][0]["videoCodec"], "h264");
        assert_eq!(reported["sessions"][0]["deviceName"], "Pixel 8");
        assert_eq!(reported["encoder"]["hardware"], false);
        assert_eq!(reported["trustedClients"], 1, "revoke shows at once");
        assert_eq!(reported["ready"]["trustedClients"], 1);

        drop(owner);
        control::unpublish(&state);
        let stopped = status(&state, &value).unwrap();
        assert!(stopped["encoder"].is_null() && stopped["ready"].is_null());
        assert_eq!(stopped["trustedClients"], 1, "offline count still readable");
        delete_test_key(&value);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn stats_without_a_running_host_is_a_stopped_snapshot() {
        let state = std::env::temp_dir().join(format!("lunet-entry-{}", uuid::Uuid::new_v4()));
        let (ok, snapshot) = stats(&state).unwrap();
        assert!(ok, "exit code 0");
        assert_eq!(snapshot["phase"], "stopped");
        assert_eq!(snapshot["version"], crate::host_status::HOST_STATUS_VERSION);
        assert_eq!(snapshot["sessions"], serde_json::json!([]));
        assert!(snapshot["encoder"].is_null());
        let decoded: crate::host_status::HostStatusSnapshot =
            serde_json::from_value(snapshot).unwrap();
        assert_eq!(decoded, crate::host_status::HostStatusSnapshot::stopped());
        let _ = fs::remove_dir_all(state);
    }

    #[test]
    fn status_and_start_report_a_failed_tray_host() {
        let value = test_value();
        let state = std::env::temp_dir().join(format!("lunet-entry-{}", uuid::Uuid::new_v4()));
        let stopped = status(&state, &value).unwrap();
        assert_eq!(stopped["phase"], "stopped");
        assert_eq!(stopped["failure"], serde_json::Value::Null);
        let owner = state_store::lock(&state).unwrap();
        assert_eq!(status(&state, &value).unwrap()["phase"], "starting");
        let issue = crate::host_status::HostIssue::new(
            crate::host_status::HostErrorCode::CaptureUnavailable,
            "DXGI_ERROR_UNSUPPORTED",
        );
        control::publish_failure(&state, &issue);
        let reported = status(&state, &value).unwrap();
        assert_eq!(reported["phase"], "failed");
        assert_eq!(reported["failure"]["code"], "capture-unavailable");
        assert_eq!(reported["warnings"], serde_json::json!([]));
        assert_eq!(
            reported["statusVersion"],
            crate::host_status::HOST_STATUS_VERSION
        );
        let raw = strings(&["--state-dir", &state.to_string_lossy()]);
        let args = Args::parse(&raw).unwrap();
        let error = start(&args, &raw, true).unwrap_err();
        assert!(error.contains("capture-unavailable"), "{error}");
        drop(owner);
        control::unpublish(&state);
        assert_eq!(status(&state, &value).unwrap()["phase"], "stopped");
        delete_test_key(&value);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn log_tail_is_bounded_and_redacted() {
        let state = std::env::temp_dir().join(format!("lunet-entry-{}", uuid::Uuid::new_v4()));
        state_store::private_directory(&state).unwrap();
        assert!(log(&state, 10, 1024).unwrap().lines.is_empty());
        fs::write(
            state.join(control::LOG_FILE),
            "lunet-host: pairing request from \"P\" (x); confirmation code 0123456789abcdef0123456789abcdef\nlunet-host: session ended\n",
        )
        .unwrap();
        let tail = log(&state, 10, 1024).unwrap();
        assert_eq!(tail.lines.len(), 2);
        assert!(!tail.lines[0].contains("0123456789abcdef"));
        assert_eq!(tail.redacted_lines, 1);
        assert!(!log_tail(&state).contains("0123456789abcdef"));
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn background_serve_has_no_console_and_shows_the_tray() {
        assert_ne!(BACKGROUND_CREATION_FLAGS & CREATE_NO_WINDOW, 0);
        let raw = strings(&["--no-wait", "--tray", "--bind", "127.0.0.1:47995"]);
        let command = background_serve(Path::new(r"C:\x\lunet-host.exe"), &raw);
        let arguments: Vec<_> = command
            .get_args()
            .map(|argument| argument.to_owned())
            .collect();
        assert_eq!(
            arguments,
            ["serve", "--tray", "--bind", "127.0.0.1:47995"].map(std::ffi::OsString::from)
        );
    }

    #[test]
    fn uninstall_removes_autostart_but_keeps_identity_and_trust() {
        let value = test_value();
        let state = std::env::temp_dir().join(format!("lunet-entry-{}", uuid::Uuid::new_v4()));
        state_store::private_directory(&state).unwrap();
        let kept = [
            "host-identity.dpapi",
            "trusted-clients.json",
            control::LOG_FILE,
        ];
        for name in kept {
            fs::write(state.join(name), b"kept").unwrap();
        }
        value
            .write(r#""C:\x\lunet-host.exe" start --no-wait"#)
            .unwrap();
        assert_eq!(
            uninstall(&state, &value).unwrap(),
            Uninstalled {
                autostart_removed: true,
                host_stopped: false
            }
        );
        assert_eq!(value.read().unwrap(), None);
        // A second uninstall is a harmless no-op.
        assert_eq!(
            uninstall(&state, &value).unwrap(),
            Uninstalled {
                autostart_removed: false,
                host_stopped: false
            }
        );
        for name in kept {
            assert_eq!(fs::read(state.join(name)).unwrap(), b"kept");
        }
        delete_test_key(&value);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn stop_asks_the_lock_owner_to_quit_and_waits_for_release() {
        let state = std::env::temp_dir().join(format!("lunet-entry-{}", uuid::Uuid::new_v4()));
        let owner = state_store::lock(&state).unwrap();
        // Stand-in for a serving host: answer `quit` by releasing the state lock.
        let host = {
            let state = state.clone();
            thread::spawn(move || {
                let owner = std::cell::RefCell::new(Some(owner));
                control::serve_requests(
                    state,
                    || owner.borrow().is_some(),
                    |command| {
                        if command == "quit" {
                            owner.borrow_mut().take();
                        }
                        "ok\nlunet-host: stopping".to_owned()
                    },
                );
            })
        };
        assert!(stop(&state).unwrap());
        host.join().unwrap();
        assert!(!running(&state).unwrap());
        assert!(!stop(&state).unwrap());
        assert!(send(&state, "approve 00").is_err());
        fs::remove_dir_all(state).unwrap();
    }
}
