//! GOG DRM-Free offline install metadata (`goggame-*.info`) parser and scanner.
//!
//! Reads per-game `goggame-<id>.info` JSON files written by GOG Galaxy / offline installers inside
//! `<gogDir>/<folder>/`. Never runs GOG Galaxy, never parses shell strings through a shell, and
//! rejects any relative path escaping the install root.

use serde::Deserialize;
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::direct_launch::{
    find_target, safe_part, target_at, DirectLaunchError, DirectLaunchErrorKind,
};
use crate::title_library::{split_command_line, args_ok, TitleEntry, TitleLaunch, TitleScan, TitleSource};

const MAX_TITLES: usize = 256;
const MAX_INFO_BYTES: u64 = 1024 * 1024;
const MAX_PLAY_TASKS: usize = 64;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GogPlayTask {
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    is_primary: Option<bool>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
    #[serde(default, rename = "type")]
    task_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GogGameInfo {
    game_id: Value,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    play_tasks: Vec<GogPlayTask>,
}

impl GogGameInfo {
    fn id(&self) -> Option<String> {
        let s = match &self.game_id {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            _ => return None,
        };
        (safe_part(&s) && !s.starts_with('.') && s.len() <= 64).then_some(s)
    }

    fn primary_task(&self) -> Option<&GogPlayTask> {
        let exe_task = |t: &&GogPlayTask| {
            t.task_type.as_deref() != Some("URLTask")
                && t.path
                    .as_deref()
                    .is_some_and(|p| p.trim().to_ascii_lowercase().ends_with(".exe"))
        };
        self.play_tasks
            .iter()
            .take(MAX_PLAY_TASKS)
            .find(|t| t.is_primary == Some(true) && t.category.as_deref() == Some("game") && exe_task(t))
            .or_else(|| {
                self.play_tasks
                    .iter()
                    .take(MAX_PLAY_TASKS)
                    .find(|t| t.category.as_deref() == Some("game") && exe_task(t))
            })
            .or_else(|| self.play_tasks.iter().take(MAX_PLAY_TASKS).find(exe_task))
    }
}

fn refuse(kind: DirectLaunchErrorKind, detail: impl Into<String>) -> DirectLaunchError {
    DirectLaunchError::new(kind, detail)
}

fn safe_rel_exe(raw: &str) -> Option<String> {
    let norm = raw.trim().replace('\\', "/");
    let norm = norm.trim_start_matches("./");
    if norm.is_empty() || norm.starts_with('/') || norm.contains(':') {
        return None;
    }
    let ok = norm.split('/').all(safe_part) && norm.to_ascii_lowercase().ends_with(".exe");
    ok.then(|| norm.to_owned())
}

fn read_info_file(path: &Path) -> Result<GogGameInfo, String> {
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_INFO_BYTES + 1).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    if text.len() as u64 > MAX_INFO_BYTES {
        return Err("goggame-*.info 文件过大".to_owned());
    }
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
}

fn find_info_files_in_folder(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = match fs::read_dir(folder) {
        Ok(rd) => rd
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| {
                        let lower = n.to_ascii_lowercase();
                        lower.starts_with("goggame-") && lower.ends_with(".info")
                    })
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    files
}

struct FoundGog {
    folder_id: String,
    install_dir: PathBuf,
    info_file: PathBuf,
}

fn list_gog_entries(gog_dir: &Path) -> Vec<FoundGog> {
    let mut dirs: Vec<(String, PathBuf)> = match fs::read_dir(gog_dir) {
        Ok(rd) => rd
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .filter_map(|e| {
                let id = e.file_name().to_str()?.to_owned();
                (safe_part(&id) && !id.starts_with('.')).then(|| (id, e.path()))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    dirs.truncate(MAX_TITLES);
    let mut out = Vec::new();
    for (folder_id, install_dir) in dirs {
        if let Some(info_file) = find_info_files_in_folder(&install_dir).into_iter().next() {
            out.push(FoundGog {
                folder_id,
                install_dir,
                info_file,
            });
        }
    }
    out
}

fn resolve_entry(entry: &FoundGog, info: &GogGameInfo) -> Result<(TitleLaunch, Vec<String>), DirectLaunchError> {
    use DirectLaunchErrorKind as K;
    let id = info
        .id()
        .unwrap_or_else(|| entry.folder_id.clone());
    let title = info
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&entry.folder_id)
        .to_owned();
    let (target, args) = if let Some(task) = info.primary_task() {
        let raw_path = task.path.as_deref().unwrap_or("");
        let rel = safe_rel_exe(raw_path).ok_or_else(|| {
            refuse(K::ManifestInvalid, format!("{title} 的 GOG playTasks 启动路径非法：{raw_path:?}"))
        })?;
        let t = target_at(&entry.install_dir, &rel).ok_or_else(|| {
            refuse(K::ExeNotFound, format!("{title} 缺少启动程序 {rel}"))
        })?;
        let argv = task
            .arguments
            .as_deref()
            .map(split_command_line)
            .unwrap_or_default();
        if !args_ok(&argv) {
            return Err(refuse(
                K::ManifestInvalid,
                format!("{title} 的 GOG 启动参数过多或过长"),
            ));
        }
        (Some(t), argv)
    } else {
        (find_target(&entry.install_dir), Vec::new())
    };
    let target = target.ok_or_else(|| {
        refuse(
            K::ExeNotFound,
            format!("{title} 的安装目录里没有可直接启动的 Windows 程序"),
        )
    })?;
    if let Some(ac) = target.anti_cheat {
        return Err(refuse(
            K::AntiCheat,
            format!("{title} 带有反作弊（{ac:?}），不能直接启动"),
        ));
    }
    Ok((
        TitleLaunch {
            source: TitleSource::Gog,
            id,
            title,
            install_dir: entry.install_dir.to_string_lossy().into_owned(),
            target,
        },
        args,
    ))
}

/// Scan `<gog_dir>/*/goggame-*.info` for DRM-Free GOG titles.
pub fn scan_gog(gog_dir: &Path) -> TitleScan {
    let mut scan = TitleScan::default();
    let mut seen_ids = std::collections::HashSet::new();
    for found in list_gog_entries(gog_dir) {
        let file_name = found
            .info_file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let info = match read_info_file(&found.info_file) {
            Ok(i) => i,
            Err(e) => {
                scan.invalid.push(format!("{}/{}: {e}", found.folder_id, file_name));
                continue;
            }
        };
        let fallback_id = info.id().unwrap_or_else(|| found.folder_id.clone());
        if !seen_ids.insert(fallback_id.clone()) {
            continue;
        }
        let fallback_title = info
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&found.folder_id)
            .to_owned();
        let dir_s = found.install_dir.to_string_lossy().into_owned();
        match resolve_entry(&found, &info) {
            Ok((launch, _)) => scan.games.push(TitleEntry {
                source: TitleSource::Gog,
                id: launch.id,
                namespace: None,
                catalog_item_id: None,
                title: launch.title,
                install_dir: launch.install_dir,
                exe: Some(launch.target.exe),
                machine: Some(launch.target.machine),
                launchable: true,
                error: None,
                detail: None,
            }),
            Err(e) => scan.games.push(TitleEntry {
                source: TitleSource::Gog,
                id: fallback_id,
                namespace: None,
                catalog_item_id: None,
                title: fallback_title,
                install_dir: dir_s,
                exe: None,
                machine: None,
                launchable: false,
                error: Some(e.kind.code()),
                detail: Some(e.detail),
            }),
        }
    }
    scan
}

/// Resolve a GOG title by `gameId` (or folder name) inside `gog_dir`.
pub fn resolve_gog(gog_dir: &Path, id: &str) -> Result<TitleLaunch, DirectLaunchError> {
    if !safe_part(id) || id.starts_with('.') {
        return Err(refuse(DirectLaunchErrorKind::ManifestInvalid, "GOG 游戏 id 非法"));
    }
    for found in list_gog_entries(gog_dir) {
        let Ok(info) = read_info_file(&found.info_file) else { continue };
        let entry_id = info.id().unwrap_or_else(|| found.folder_id.clone());
        if entry_id == id || found.folder_id == id {
            return resolve_entry(&found, &info).map(|(l, _)| l);
        }
    }
    Err(refuse(
        DirectLaunchErrorKind::AppNotInstalled,
        format!("GOG 游戏库里没有 {id}"),
    ))
}

/// Launch arguments from the selected GOG `playTasks` entry.
pub fn gog_args(gog_dir: &Path, id: &str) -> Result<Vec<String>, DirectLaunchError> {
    if !safe_part(id) || id.starts_with('.') {
        return Err(refuse(DirectLaunchErrorKind::ManifestInvalid, "GOG 游戏 id 非法"));
    }
    for found in list_gog_entries(gog_dir) {
        let Ok(info) = read_info_file(&found.info_file) else { continue };
        let entry_id = info.id().unwrap_or_else(|| found.folder_id.clone());
        if entry_id == id || found.folder_id == id {
            return resolve_entry(&found, &info).map(|(_, a)| a);
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct_launch::PeMachine;
    use serde_json::json;

    fn pe64() -> Vec<u8> {
        let mut image = vec![0u8; 0x80];
        image[..2].copy_from_slice(b"MZ");
        image[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        image[0x40..0x44].copy_from_slice(b"PE\0\0");
        image[0x44..0x46].copy_from_slice(&0x8664u16.to_le_bytes());
        image
    }

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("lunet-gog-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn write(&self, rel: &str, bytes: &[u8]) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, bytes).unwrap();
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn scans_primary_task_rejects_traversal_and_tracks_invalid_json() {
        let t = Tmp::new("scan");
        t.write("Witcher3/bin/x64/witcher3.exe", &pe64());
        t.write("Witcher3/launcher.exe", &pe64());
        t.write(
            "Witcher3/goggame-1207664643.info",
            json!({
                "gameId": "1207664643",
                "name": "The Witcher 3",
                "playTasks": [
                    { "category": "document", "path": "manual.pdf", "type": "FileTask" },
                    { "category": "game", "isPrimary": false, "path": "launcher.exe", "type": "FileTask" },
                    { "category": "game", "isPrimary": true, "path": "bin\\x64\\witcher3.exe", "arguments": "--launcher-skip -fullscreen", "type": "FileTask" }
                ]
            })
            .to_string()
            .as_bytes(),
        );
        t.write(
            "BadTraversal/goggame-999.info",
            json!({
                "gameId": "999",
                "name": "Escape Game",
                "playTasks": [{ "category": "game", "isPrimary": true, "path": "..\\..\\evil.exe", "type": "FileTask" }]
            })
            .to_string()
            .as_bytes(),
        );
        t.write("Broken/goggame-111.info", b"{not json");

        let scan = scan_gog(&t.0);
        assert_eq!(scan.invalid.len(), 1);
        assert!(scan.invalid[0].contains("Broken/goggame-111.info"));
        assert_eq!(scan.games.len(), 2);

        let bad = scan.games.iter().find(|g| g.id == "999").unwrap();
        assert!(!bad.launchable);
        assert_eq!(bad.error, Some("manifest_invalid"));

        let w3 = scan.games.iter().find(|g| g.id == "1207664643").unwrap();
        assert_eq!(w3.source, TitleSource::Gog);
        assert!(w3.launchable);
        assert_eq!(w3.exe.as_deref(), Some("bin/x64/witcher3.exe"));
        assert_eq!(w3.machine, Some(PeMachine::X86_64));

        let launch = resolve_gog(&t.0, "1207664643").unwrap();
        assert_eq!(launch.target.exe, "bin/x64/witcher3.exe");
        let args = gog_args(&t.0, "1207664643").unwrap();
        assert_eq!(args, vec!["--launcher-skip", "-fullscreen"]);
    }
}
