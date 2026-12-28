use std::{
    fs::{self, File},
    io::{self, Read, Seek},
    os::windows::fs::OpenOptionsExt,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use uuid::Uuid;

use super::{
    Check, Pending, Selection, cache_lock, check_sources, control, download, embedded, install,
    manifest::{self, CURRENT},
    winhttp,
};
use crate::{bridge::HostState, commands::App, platform};

#[path = "apply.rs"]
mod apply;
pub use apply::{announce_startup, installer_entry};

#[derive(Default)]
pub struct Updates {
    pending: Mutex<Option<Pending>>,
    cancelled: AtomicBool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    version: &'static str,
    stable: Vec<String>,
    beta: Vec<String>,
    notice: Option<String>,
    offline_dir: String,
}

fn cache() -> PathBuf {
    platform::data_directory().join("updates")
}

fn offline(app: &App) -> PathBuf {
    app.siblings.directory.join("offline")
}

pub fn info(app: &App) -> Result<Info, String> {
    let mut info = Info {
        version: CURRENT,
        stable: vec![],
        beta: vec![],
        notice: apply::notice(),
        offline_dir: offline(app).display().to_string(),
    };
    if let Some(config) = embedded()? {
        let hosts = |urls: &[String]| -> Result<Vec<String>, String> {
            urls.iter()
                .map(|url| Ok(config.url(url)?.domain().unwrap_or_default().to_owned()))
                .collect()
        };
        info.stable = hosts(&config.feeds.stable)?;
        info.beta = hosts(config.feeds.beta.as_deref().unwrap_or_default())?;
    }
    Ok(info)
}

impl Updates {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn check(&self, app: &App, selection: Selection) -> Result<Check, String> {
        let mut slot = self.pending.try_lock().map_err(|_| "正在处理更新")?;
        *slot = None;
        let config = embedded()?.ok_or("此构建未配置更新")?;
        let cache = cache();
        let _lock = cache_lock(&cache)?;
        let pending = check_sources(&config, &selection, &offline(app), |url| {
            winhttp::fetch(&config, url, 0, Duration::from_secs(20))?.document()
        })?;
        pending.release.remember(&config, &cache)?;
        let check = pending.check();
        if check.newer {
            *slot = Some(pending);
        }
        Ok(check)
    }

    pub fn install(&self, app: &App, handle: AppHandle, id: String) -> Result<(), String> {
        let mut slot = self.pending.try_lock().map_err(|_| "正在处理更新")?;
        self.cancelled.store(false, Ordering::Release);
        let update = slot
            .as_ref()
            .filter(|u| u.release.id == id && u.release.newer())
            .ok_or("可用更新已改变，请重新检查")?;
        let config = embedded()?.ok_or("此构建未配置更新")?;
        let cache = cache();
        let _lock = cache_lock(&cache)?;
        update.release.remember(&config, &cache)?;
        let package = &update.release.doc.app;
        let mut file = if let Some(path) = &update.offline {
            control::reject_link(&offline(app))?;
            control::reject_link(path)?;
            let mut file = File::options()
                .read(true)
                .share_mode(1)
                .open(path)
                .map_err(|e| format!("无法打开 {}（{e}）", path.display()))?;
            if !download::verified(&mut file, package).map_err(|e| e.to_string())? {
                return Err("离线包长度或 SHA-256 不符".into());
            }
            file
        } else {
            let mut last = Instant::now();
            download::download(
                &cache.join(format!("{}.part", package.sha256)),
                package,
                &update.urls,
                &self.cancelled,
                |url, offset| winhttp::fetch(&config, url, offset, Duration::from_secs(30 * 60)),
                |bytes| {
                    if bytes == package.size || last.elapsed() >= Duration::from_millis(150) {
                        let _ = handle.emit_to("main", "update-progress", bytes);
                        last = Instant::now();
                    }
                },
            )?
        };
        if self.cancelled.load(Ordering::Acquire) {
            return Err("已取消下载，下次可续传".into());
        }
        let view = app.view();
        let resume = match view.host {
            HostState::Stopped => false,
            HostState::Unresponsive => return Err("主机状态不可用，请确认主机已停止后重试".into()),
            HostState::Running => {
                let snapshot = view.snapshot.ok_or("无法确认主机状态")?;
                for pointer in ["/status/sessions", "/pendingPairings", "/activeReceivers"] {
                    if !snapshot
                        .pointer(pointer)
                        .and_then(|v| v.as_array())
                        .is_some_and(Vec::is_empty)
                    {
                        return Err("串流或配对尚未结束，请稍后重试".into());
                    }
                }
                true
            }
        };
        let root = &app.siblings.directory;
        let current = std::env::current_exe().map_err(|e| e.to_string())?;
        if current != root.join(install::UI) {
            return Err("请从原始安装目录启动 lunet-host-ui.exe".into());
        }
        let tx = root.join(format!(".lunet-update-{}", Uuid::new_v4()));
        fs::create_dir(&tx).map_err(|e| format!("安装目录不可写（{e}）"))?;
        let mut stage = || -> Result<(), String> {
            manifest::atomic_write(&tx.join("manifest.json"), &update.release.envelope)?;
            let mut dest = File::create_new(tx.join("package.zip")).map_err(|e| e.to_string())?;
            file.rewind().map_err(|e| e.to_string())?;
            let count = io::copy(&mut (&mut file).take(package.size + 1), &mut dest)
                .map_err(|e| e.to_string())?;
            if count != package.size {
                return Err("安装包大小发生变化，请重新检查".into());
            }
            dest.sync_all().map_err(|e| e.to_string())?;
            drop(dest);
            let helper = tx.join("apply.exe");
            fs::copy(&current, &helper).map_err(|e| e.to_string())?;
            platform::hidden(&helper)
                .arg("--apply-host-update")
                .arg(update.release.doc.channel.id())
                .arg(if resume { "running" } else { "stopped" })
                .args(app.state_dir_arguments())
                .spawn()
                .map_err(|e| format!("无法启动安装程序（{e}）"))?;
            Ok(())
        };
        if let Err(error) = stage() {
            for name in ["manifest.json", "package.zip", "apply.exe"] {
                let _ = fs::remove_file(tx.join(name));
            }
            let _ = fs::remove_dir(&tx);
            return Err(error);
        }
        *slot = None;
        handle.exit(0);
        Ok(())
    }
}

fn current_root() -> Result<PathBuf, String> {
    let path = std::env::current_exe().map_err(|e| e.to_string())?;
    path.parent()
        .map(|p| p.to_owned())
        .ok_or_else(|| "主机安装目录无效".into())
}
