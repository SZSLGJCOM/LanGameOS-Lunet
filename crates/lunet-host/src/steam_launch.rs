//! Host-owned Steam policy. Neither a path nor launch arguments come from the receiver.
use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

#[cfg(any(test, windows))]
pub mod games;

const POLICY: &str = "steam-launch.json";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    steam: PathBuf,
    /// AppID -> Steam library root (parent of steamapps).
    games: BTreeMap<NonZeroU32, PathBuf>,
}

fn read_policy(dir: &Path) -> Result<Option<Policy>, String> {
    let path = dir.join(POLICY);
    crate::state_store::reject_link(&path)?;
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("无法读取 {POLICY}，{err}")),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| format!("主机的 {POLICY} 格式无效，请检查原文件"))
}

pub fn resolve(dir: &Path, app: NonZeroU32) -> Result<PathBuf, String> {
    let policy = read_policy(dir)?.ok_or("请先在电脑端的「声音与控制」中允许此 Steam 游戏")?;
    let library = policy.games.get(&app).ok_or("主机未授权此游戏")?;
    validate_client(&policy.steam)?;
    installed_game(library, app)?;
    Ok(policy.steam)
}

fn validate_client(exe: &Path) -> Result<(), String> {
    if !exe.is_absolute()
        || !exe.is_file()
        || !exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("steam.exe"))
    {
        return Err("主机的 Steam 路径无效".into());
    }
    Ok(())
}

/// Library discovery reads every matching manifest, including malformed files.
/// Bound each read even if Steam is writing to the file at the same time.
fn valve_text(file: &Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut text = String::new();
    std::fs::File::open(file)?.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(Error::new(ErrorKind::InvalidData, "Steam metadata exceeds 8 MiB"));
    }
    Ok(text)
}

fn installed_game(library: &Path, app: NonZeroU32) -> Result<String, String> {
    if !library.is_absolute() {
        return Err("Steam 游戏库路径必须是绝对路径".into());
    }
    let apps = library.join("steamapps");
    let manifest = valve_text(&apps.join(format!("appmanifest_{app}.acf")))
        .map_err(|_| "未在主机找到此游戏的安装清单")?;
    let field = |key: &str| {
        manifest.lines().find_map(|line| {
            let rest = line.trim().strip_prefix(&format!("\"{key}\""))?.trim();
            rest.strip_prefix('"')?.strip_suffix('"')
        })
    };
    let installed = field("StateFlags").and_then(|v| v.parse::<u32>().ok());
    let folder = field("installdir").ok_or("Steam 安装清单缺少目录")?;
    if field("appid").and_then(|v| v.parse::<NonZeroU32>().ok()) != Some(app)
        || !installed.is_some_and(|flags| flags & 4 != 0)
        || matches!(folder, "" | "." | "..")
        || folder.contains(['/', '\\', ':'])
        || !apps.join("common").join(folder).is_dir()
    {
        return Err("主机游戏安装不完整或 AppID 不符".into());
    }
    Ok(field("name")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(folder)
        .to_owned())
}

pub fn start(exe: &Path, id: NonZeroU32) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Steam 启动仅适用于 Windows 主机".into());
    }
    // Steam.exe forwards -applaunch to the user's running Steam instance.
    let mut child = std::process::Command::new(exe)
        .arg("-applaunch")
        .arg(id.to_string())
        .spawn()
        .map_err(|err| format!("启动 Steam 失败：{err}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_allowlist_and_matching_local_install_are_both_required() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let apps = dir.join("steamapps");
        let exe = dir.join("Steam.exe");
        let app = NonZeroU32::new(570).unwrap();
        assert!(resolve(&dir, app).is_err());
        std::fs::create_dir_all(apps.join("common/game")).unwrap();
        std::fs::write(&exe, "").unwrap();
        std::fs::write(
            dir.join("steam-launch.json"),
            serde_json::json!({"steam": exe, "games": {"570": dir}}).to_string(),
        ).unwrap();
        assert!(resolve(&dir, app).is_err());
        let acf = apps.join("appmanifest_570.acf");
        for (id, folder, flags, expected) in [
            (570, "game", 4, true), (571, "game", 4, false),
            (570, "game", 2, false), (570, "..", 4, false),
        ] {
            std::fs::write(&acf, format!("\"appid\" \"{id}\"\n\"installdir\" \"{folder}\"\n\"StateFlags\" \"{flags}\"")).unwrap();
            assert_eq!(resolve(&dir, app).is_ok(), expected);
        }
        assert!(resolve(&dir, NonZeroU32::new(571).unwrap()).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
