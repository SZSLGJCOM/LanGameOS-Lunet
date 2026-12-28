//! A temporary copy of the old, trusted UI performs replacement after its parent
//! exits. There is no shell command, downloader or elevated installation process.
use std::{
    fs::{self, File},
    io::Read,
    os::windows::fs::OpenOptionsExt,
    path::Path,
    process::{Command, ExitCode},
    thread,
    time::{Duration, Instant},
};

use uuid::Uuid;

use crate::updates::{
    cache_lock, embedded, install,
    manifest::{self, CURRENT, Channel, Release},
};
use crate::{args::Args, control, platform, update_config::MAX_DOCUMENT};

use super::{cache, current_root};

const TRIAL: &str = "LUNET_UPDATE_TRIAL";

fn tx_id(dir: &Path) -> Option<Uuid> {
    Uuid::parse_str(dir.file_name()?.to_str()?.strip_prefix(".lunet-update-")?).ok()
}

/// Read the outcome on a command worker. The relaunched window must not race its
/// own installer for the cache or miss a failure to resume a previously idle host.
pub(super) fn notice() -> Option<String> {
    if let Ok(message) = std::env::var("LUNET_UPDATE_NOTICE") {
        return Some(message);
    }
    let nonce = Uuid::parse_str(&std::env::var(TRIAL).ok()?).ok()?;
    let tx = current_root().ok()?.join(format!(".lunet-update-{nonce}"));
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        if let Ok(bytes) = control::read_bounded(&tx.join("outcome"), 4096) {
            return (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Some("安装程序没有返回完成状态，请检查当前版本和主机状态".into())
}

/// A new UI only acknowledges a trial after the main WebView was created.
pub fn announce_startup() -> Result<(), String> {
    if let Ok(id) = std::env::var(TRIAL) {
        let nonce = Uuid::parse_str(&id).map_err(|_| "更新标识无效")?;
        let tx = current_root()?.join(format!(".lunet-update-{nonce}"));
        control::reject_link(&tx)?;
        let expected = control::read_bounded(&tx.join("expected"), 128)?;
        if CURRENT.as_bytes() != expected || embedded()?.is_none() {
            return Err("主机程序版本与签名清单不符，或新版本缺少更新配置".into());
        }
        manifest::atomic_write(&tx.join("ready"), CURRENT.as_bytes())?;
    }
    Ok(())
}

fn launch(path: &Path, args: &Args) -> Command {
    let mut command = platform::hidden(path);
    if !args.uses_default_state_dir() {
        command.arg("--state-dir").arg(&args.state_dir);
    }
    command
}

/// A helper left in an older recovery folder must never apply a release on
/// behalf of a different installation or version.
fn matches_installed_ui(root: &Path) -> std::io::Result<bool> {
    let mut helper = File::open(std::env::current_exe()?)?;
    let mut installed = File::open(root.join(install::UI))?;
    if helper.metadata()?.len() != installed.metadata()?.len() {
        return Ok(false);
    }
    let mut left = [0u8; 64 * 1024];
    let mut right = [0u8; 64 * 1024];
    loop {
        let count = helper.read(&mut left)?;
        if count == 0 {
            return Ok(true);
        }
        installed.read_exact(&mut right[..count])?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
    }
}

fn trial(root: &Path, tx: &Path, args: &Args, version: &str) -> Result<(), String> {
    let mut child = launch(&root.join(install::UI), args)
        .env(TRIAL, tx_id(tx).ok_or("无效的更新目录")?.to_string())
        .spawn()
        .map_err(|e| format!("新窗口启动失败（{e}）"))?;
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("新窗口未完成启动（{status}）"));
        }
        if control::read_bounded(&tx.join("ready"), 128).is_ok_and(|v| v == version.as_bytes()) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            // Only our own newly spawned trial, before acknowledgement. Never terminate
            // a user's running host, another window or an external process.
            child
                .kill()
                .and_then(|_| child.wait())
                .map_err(|e| e.to_string())?;
            return Err("新窗口启动超时".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn stop(args: &Args, resume: bool) -> Result<bool, String> {
    if !control::host_running(&args.state_dir) {
        return Ok(false);
    }
    if !resume {
        return Err("主机刚刚启动，本次没有安装更新".into());
    }
    let reply = control::send(&args.state_dir, "quit-if-idle", Duration::from_secs(10))?;
    if !reply.ok {
        return Err("主机正忙或不支持安全停止，请结束串流并停止主机后重试".into());
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while control::host_running(&args.state_dir) {
        if Instant::now() >= deadline {
            return Err("等待主机退出超时，未替换程序".into());
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(true)
}

fn apply(
    root: &Path,
    tx: &Path,
    args: &Args,
    channel: Channel,
    resume: bool,
) -> Result<(), String> {
    let config = embedded()?.ok_or("未配置主机更新")?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let instance = loop {
        if let Some(instance) = platform::SingleInstance::acquire(&args.instance_key())? {
            break instance;
        }
        if Instant::now() >= deadline {
            return Err("等待原窗口退出超时".into());
        }
        thread::sleep(Duration::from_millis(100));
    };
    let cache = cache();
    let lock = cache_lock(&cache)?;
    if !matches_installed_ui(root).map_err(|e| e.to_string())? {
        return Err("已安装版本发生变化，请重新检查更新".into());
    }
    let bytes = control::read_bounded(&tx.join("manifest.json"), MAX_DOCUMENT)?;
    let release = Release::verify(&config, channel, bytes)?;
    if !release.newer() {
        return Err("拒绝安装旧版或相同版本".into());
    }
    release.remember(&config, &cache)?;
    let path = tx.join("package.zip");
    control::reject_link(&path)?;
    let package = File::options()
        .read(true)
        .share_mode(1)
        .open(&path)
        .map_err(|e| e.to_string())?;
    install::unpack(package, &release.doc.app, &tx.join("new"))?;
    install::backup(root, &tx.join("previous"))?;
    let version = &release.doc.app.version;
    manifest::atomic_write(&tx.join("expected"), version.as_bytes())?;
    let restart = stop(args, resume)?;
    let result = install::replace(root, tx, || {
        drop(instance);
        trial(root, tx, args, version)
    });
    let mut notice = String::new();
    if restart
        && !matches!(&result, Err(failure) if !failure.restored)
        && !control::host_running(&args.state_dir)
    {
        let mut start = platform::hidden(&root.join("lunet-host.exe"));
        start.arg("start");
        if !args.uses_default_state_dir() {
            start.arg("--state-dir").arg(&args.state_dir);
        }
        if !start.status().is_ok_and(|status| status.success()) {
            notice = "主机未恢复运行，请在串流页启动主机".into();
        }
    }
    result.map_err(|failure| {
        let error = failure.message;
        if notice.is_empty() {
            error
        } else {
            format!("{error}。{notice}")
        }
    })?;
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(cache.join(format!("{}.part", release.doc.app.sha256)));
    drop(lock);
    manifest::atomic_write(&tx.join("outcome"), notice.as_bytes())?;
    Ok(())
}

fn run() -> Result<(), String> {
    let tx = current_root()?;
    tx_id(&tx).ok_or("更新程序必须在安装程序创建的目录内运行")?;
    control::reject_link(&tx)?;
    let root = tx.parent().ok_or("无法确定安装目录")?;
    let mut arguments = std::env::args_os().skip(2);
    let channel = match arguments.next().as_deref().and_then(|a| a.to_str()) {
        Some("stable") => Channel::Stable,
        Some("beta") => Channel::Beta,
        _ => return Err("更新通道无效".into()),
    };
    let resume = match arguments.next().as_deref().and_then(|a| a.to_str()) {
        Some("running") => true,
        Some("stopped") => false,
        _ => return Err("主机状态无效".into()),
    };
    let args = Args::parse(arguments)?;
    if let Err(error) = apply(root, &tx, &args, channel, resume) {
        launch(&root.join(install::UI), &args)
            .env("LUNET_UPDATE_NOTICE", &error)
            .spawn()
            .map_err(|e| format!("{error}。无法恢复窗口（{e}）"))?;
        return Err(error);
    }
    Ok(())
}

pub fn installer_entry() -> Option<ExitCode> {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--apply-host-update")) {
        return None;
    }
    Some(match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lunet-host-ui: {error}");
            ExitCode::FAILURE
        }
    })
}
