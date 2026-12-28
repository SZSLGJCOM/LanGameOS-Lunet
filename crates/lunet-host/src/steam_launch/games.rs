//! Local Windows management only. The window sends an AppID, never an executable,
//! library path or launch argument. Resolve the installation again on every grant.
use super::{POLICY, Policy, installed_game, read_policy, validate_client};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Game {
    app_id: NonZeroU32,
    name: Option<String>,
    allowed: bool,
}

#[derive(serde::Serialize)]
struct Library {
    games: Vec<Game>,
    warning: Option<String>,
}

#[cfg(windows)]
fn registered_client() -> Result<PathBuf, String> {
    use crate::win::autostart::UserValue;
    let user = UserValue {
        key: r"Software\Valve\Steam",
        name: "SteamPath",
    };
    let machine = UserValue {
        key: r"Software\WOW6432Node\Valve\Steam",
        name: "InstallPath",
    };
    let root = match user.read()? {
        Some(path) => path,
        None => machine
            .read_machine()?
            .ok_or("未找到 Steam。请在这台电脑上安装并打开 Steam，再刷新列表。")?,
    };
    Ok(PathBuf::from(root).join("steam.exe"))
}

fn policy(
    dir: &Path,
    discover: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<Policy, String> {
    if let Some(current) = read_policy(dir)? {
        // Keep old grants visible and revocable even with Steam uninstalled.
        if !current.games.is_empty() || validate_client(&current.steam).is_ok() {
            return Ok(current);
        }
    }
    Ok(Policy {
        steam: discover()?,
        games: BTreeMap::new(),
    })
}

fn roots(policy: &Policy) -> Result<BTreeSet<PathBuf>, String> {
    validate_client(&policy.steam)?;
    let primary = policy.steam.parent().ok_or("Steam 安装目录无效")?;
    let mut roots = BTreeSet::from([primary.to_owned()]);
    let vdf = primary.join("steamapps/libraryfolders.vdf");
    let folders = match super::valve_text(&vdf) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(roots),
        Err(_) => return Err("无法读取 Steam 的 libraryfolders.vdf，请检查游戏库。".into()),
    };
    for line in folders.lines() {
        let Some(value) = line.trim().strip_prefix("\"path\"") else {
            continue;
        };
        let Some(path) = value
            .trim()
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
        else {
            continue;
        };
        let path = PathBuf::from(path.replace(r"\\", r"\"));
        if !path.is_absolute() {
            continue;
        }
        // Automatic discovery should never follow UNC or device paths from a VDF.
        #[cfg(windows)]
        if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
            if matches!(p.kind(), std::path::Prefix::Disk(_)))
        {
            continue;
        }
        roots.insert(path);
    }
    Ok(roots)
}

fn library(policy: &Policy) -> Library {
    let mut games = BTreeMap::new();
    for (&app_id, root) in &policy.games {
        // A moved or uninstalled game remains listed until the owner revokes it.
        games.insert(
            app_id,
            Game {
                app_id,
                name: installed_game(root, app_id).ok(),
                allowed: true,
            },
        );
    }
    let mut warning = None;
    match roots(policy) {
        Err(error) => warning = Some(error),
        Ok(roots) => {
            for root in roots {
                let Ok(entries) = fs::read_dir(root.join("steamapps")) else {
                    warning = Some("部分 Steam 游戏库不可用。请检查磁盘连接后刷新。".into());
                    continue;
                };
                for entry in entries {
                    let Ok(entry) = entry else {
                        warning = Some("部分游戏目录读取失败，请刷新重试。".into());
                        continue;
                    };
                    let file = entry.file_name();
                    let Some(app_id) = file
                        .to_str()
                        .and_then(|s| s.strip_prefix("appmanifest_"))
                        .and_then(|s| s.strip_suffix(".acf"))
                        .and_then(|s| s.parse::<NonZeroU32>().ok())
                    else {
                        continue;
                    };
                    if games.contains_key(&app_id) {
                        continue;
                    }
                    if let Ok(name) = installed_game(&root, app_id) {
                        games.insert(
                            app_id,
                            Game {
                                app_id,
                                name: Some(name),
                                allowed: false,
                            },
                        );
                    }
                }
            }
        }
    }
    let mut games: Vec<_> = games.into_values().collect();
    games.sort_by(|a, b| b.allowed.cmp(&a.allowed).then_with(|| a.name.cmp(&b.name)));
    Library { games, warning }
}

#[cfg(windows)]
pub fn list(dir: &Path) -> Result<String, String> {
    let current = policy(dir, registered_client)?;
    serde_json::to_string(&library(&current)).map_err(|e| e.to_string())
}

fn edit(
    dir: &Path,
    command: &str,
    discover: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<(), String> {
    let (action, id) = command.split_once(' ').ok_or("请选择要允许或撤销的游戏")?;
    let id = id.parse::<NonZeroU32>().map_err(|_| "Steam AppID 无效")?;
    // The host owns host.lock. Serialize its console and file-control threads too.
    static EDIT: Mutex<()> = Mutex::new(());
    let _guard = EDIT.lock().map_err(|_| "无法更新 Steam 游戏授权")?;
    let mut current = policy(dir, discover)?;
    match action {
        "allow" => {
            if current.games.contains_key(&id) {
                return Err("此游戏已经授权，请刷新列表".into());
            }
            let root = roots(&current)?
                .into_iter()
                .find(|root| installed_game(root, id).is_ok())
                .ok_or("未找到完整安装的游戏，请在 Steam 中检查后刷新")?;
            current.games.insert(id, root);
        }
        "revoke" => {
            if current.games.remove(&id).is_none() {
                return Err("此游戏已不在授权列表，请刷新列表".into());
            }
        }
        _ => return Err("不支持此 Steam 授权操作".into()),
    }
    let bytes = serde_json::to_vec_pretty(&current).map_err(|e| e.to_string())?;
    crate::state_store::write_atomic(&dir.join(POLICY), &bytes)
}

#[cfg(windows)]
pub fn change(dir: &Path, command: &str) -> (bool, String) {
    match edit(dir, command, registered_client) {
        Ok(()) => (true, "Steam 游戏授权已更新".into()),
        Err(error) => (false, error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam_launch::resolve;

    fn installed(root: &Path, id: u32, flags: u32) -> PathBuf {
        let apps = root.join("steamapps");
        fs::create_dir_all(apps.join("common/Test Game")).unwrap();
        let file = apps.join(format!("appmanifest_{id}.acf"));
        fs::write(&file, format!("\"appid\" \"{id}\"\n\"name\" \"游戏 {id}\"\n\"installdir\" \"Test Game\"\n\"StateFlags\" \"{flags}\"")).unwrap();
        file
    }

    #[test]
    fn scan_checks_installation_and_grants_one_app_at_a_time() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let steam = dir.join("Steam");
        let other = dir.join("游戏库 Steam");
        let exe = steam.join("Steam.exe");
        let a = NonZeroU32::new(570).unwrap();
        let b = NonZeroU32::new(440).unwrap();
        installed(&steam, 570, 4);
        installed(&steam, 42, 2);
        fs::write(&exe, "").unwrap();
        let manifest = installed(&other, 440, 4);
        fs::write(
            steam.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"path\"\t{}\n\"path\" \"relative\"\n",
                serde_json::to_string(&other).unwrap()
            ),
        )
        .unwrap();
        let discover = || Ok(exe.clone());
        let initial = library(&policy(&dir, discover).unwrap());
        assert!(initial.warning.is_none());
        assert_eq!(initial.games.len(), 2);
        assert!(initial.games.iter().all(|g| !g.allowed));
        assert!(
            initial
                .games
                .iter()
                .any(|g| g.name.as_deref() == Some("游戏 440"))
        );
        assert!(!dir.join(POLICY).exists());
        for request in [
            "allow 0",
            "allow 42",
            "allow 440 x",
            "allow 423",
            "allow -1",
            "grant 570",
        ] {
            assert!(edit(&dir, request, discover).is_err(), "{request}");
        }
        edit(&dir, "allow 570", discover).unwrap();
        let no_discovery = || panic!("must keep the configured Steam path");
        assert_eq!(resolve(&dir, a).unwrap(), exe);
        assert!(resolve(&dir, b).is_err());
        fs::remove_file(manifest).unwrap();
        assert!(edit(&dir, "allow 440", no_discovery).is_err());
        installed(&other, 440, 4);
        edit(&dir, "allow 440", no_discovery).unwrap();
        assert_eq!(resolve(&dir, b).unwrap(), exe);
        edit(&dir, "revoke 570", no_discovery).unwrap();
        assert!(resolve(&dir, a).is_err());
        assert_eq!(resolve(&dir, b).unwrap(), exe);
        installed(&other, 440, 2);
        fs::remove_file(&exe).unwrap();
        let stale = library(&policy(&dir, no_discovery).unwrap());
        assert!(stale.warning.is_some());
        assert!(stale.games[0].allowed && stale.games[0].name.is_none());
        edit(&dir, "revoke 440", no_discovery).unwrap();
        assert!(read_policy(&dir).unwrap().unwrap().games.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_policy_cannot_be_replaced_by_a_scan_or_edit() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(POLICY);
        let bytes = br#"{"steam":"unchanged","games":{},"extra":true}"#;
        fs::write(&file, bytes).unwrap();
        assert!(policy(&dir, || panic!()).is_err());
        assert!(edit(&dir, "revoke 570", || panic!()).is_err());
        assert_eq!(fs::read(&file).unwrap(), bytes);
        fs::remove_dir_all(dir).unwrap();
    }
}
