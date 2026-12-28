//! Installed non-Steam Windows games for a direct launch under the pinned Wine: plain game
//! folders (「本机游戏」, [`TitleSource::Local`]) and Epic Games Launcher installs copied together
//! with their launcher manifests ([`TitleSource::Epic`]). Neither launcher is ever started.
//!
//! - Local: every real (non-symlink) sub-directory `<gamesDir>/<folder>` is one game. The id is
//!   the folder name. An explicit executable recorded in `<gamesDir>/.lunet-launch/<id>.exe.json`
//!   ([`local_exe`], [`set_local_exe`]) is used when present; otherwise the executable is picked
//!   by [`find_target`], the same bounded heuristic as a Steam direct launch. Files directly
//!   inside `gamesDir` are not games. The title is the executable's `ProductName`, else its
//!   `FileDescription` ([`pe_version::exe_title`], generic engine names such as "Unity" refused),
//!   else the folder name. Launch arguments come from the importer's
//!   `<gamesDir>/.lunet-launch/<id>.json` ([`local_args`]) and are never rewritten by the
//!   executable choice.
//! - Epic: `<epicDir>/Manifests/*.item` are the launcher's JSON manifests (on Windows
//!   `C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests`). Each game's folder must sit
//!   directly inside `epicDir`, named like the last component of the manifest's
//!   `InstallLocation` (else `MandatoryAppFolderName`); the Windows path itself is never
//!   followed. The id is `AppName`; the executable is `LaunchExecutable` when that is a PE file,
//!   else [`find_target`]. No auth, exchange code or ownership token is passed (`LaunchCommand`
//!   contributes only its own arguments, [`epic_args`]), so a manifest with `bCanRunOffline: false` or an
//!   `OwnershipToken` of `"true"` is refused with [`DirectLaunchErrorKind::LauncherRequired`]
//!   instead of starting a game that would only fail its online check. Games that call the Epic
//!   Online Services login on start may still exit before their first present.
//!
//! Anti-cheat runtimes refuse the launch exactly as for Steam ([`detect_anti_cheat`]). Nothing is
//! written into a game directory. Format knowledge is from the launcher's observable files; no
//! third-party code.

use crate::direct_launch::{
    find_target, safe_part, target_at, DirectLaunchError, DirectLaunchErrorKind, DirectTarget, PeMachine,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Most games listed per library directory.
const MAX_TITLES: usize = 256;
/// Largest manifest read (real ones are a few KiB).
const MAX_MANIFEST: u64 = 1024 * 1024;
/// Epic manifest directory inside `epicDir`.
pub const EPIC_MANIFESTS: &str = "Manifests";
/// Directory of per-title launch-argument files inside `gamesDir` (Kotlin
/// `LocalGameImports.LAUNCH_DIR`); a leading dot is never a title id, so it is never listed.
pub const LOCAL_LAUNCH_DIR: &str = ".lunet-launch";
/// Sidecar next to the launch-argument file: `<gamesDir>/.lunet-launch/<id>.exe.json`.
pub const LOCAL_EXE_SUFFIX: &str = ".exe.json";
/// Most launch arguments, and bytes per argument (the `wineApp` limits of `lunet-core` `local_app`).
pub const MAX_ARGS: usize = 32;
pub const MAX_ARG_LEN: usize = 1024;
/// Largest launch-argument file read.
const MAX_ARGS_FILE: u64 = 64 * 1024;

/// Where a non-Steam title comes from; also its id namespace.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TitleSource {
    Local,
    Epic,
    Gog,
}

/// A title resolved for a direct launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleLaunch {
    pub source: TitleSource,
    /// Folder name (local) or `AppName` (Epic); a single safe path part.
    pub id: String,
    pub title: String,
    /// Host path of the install directory (the only directory the session binds).
    pub install_dir: String,
    pub target: DirectTarget,
}

/// One library row: what the UI lists and whether a direct launch would be accepted now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleEntry {
    pub source: TitleSource,
    pub id: String,
    /// The selected Epic manifest's catalog identity, independent of launch eligibility.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_item_id: Option<String>,
    pub title: String,
    pub install_dir: String,
    /// Executable a launch runs (relative to `installDir`), when one was found.
    pub exe: Option<String>,
    pub machine: Option<PeMachine>,
    /// A launch is accepted now. The pinned Wine's architectures are checked only at launch
    /// (`wine_arch_missing`), so a 32-bit (`machine: i386`) game can still be refused then.
    pub launchable: bool,
    /// Stable `launch_error` code a launch is refused with ([`DirectLaunchErrorKind::code`]).
    pub error: Option<&'static str>,
    pub detail: Option<String>,
}

/// A library listing; `invalid` names manifests that could not be read (Epic only).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleScan {
    pub games: Vec<TitleEntry>,
    pub invalid: Vec<String>,
}

fn refuse(kind: DirectLaunchErrorKind, detail: impl Into<String>) -> DirectLaunchError {
    DirectLaunchError::new(kind, detail)
}

/// A folder name usable as an id and a guest path part.
fn title_id(name: &str) -> bool {
    safe_part(name) && !name.starts_with('.') && name.len() <= 255
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|m| m.file_type().is_dir()).unwrap_or(false)
}

fn entry(source: TitleSource, id: String, title: String, install_dir: String, resolved: Result<TitleLaunch, DirectLaunchError>) -> TitleEntry {
    match resolved {
        Ok(launch) => TitleEntry {
            source,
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
        },
        Err(e) => TitleEntry {
            source,
            id,
            namespace: None,
            catalog_item_id: None,
            title,
            install_dir,
            exe: None,
            machine: None,
            launchable: false,
            error: Some(e.kind.code()),
            detail: Some(e.detail),
        },
    }
}

fn with_target(
    source: TitleSource,
    id: &str,
    title: String,
    install: &Path,
    target: Option<DirectTarget>,
) -> Result<TitleLaunch, DirectLaunchError> {
    let target = target.ok_or_else(|| {
        refuse(DirectLaunchErrorKind::ExeNotFound, format!("{title} 的安装目录里没有可直接启动的 Windows 程序"))
    })?;
    if let Some(anti_cheat) = target.anti_cheat {
        return Err(refuse(
            DirectLaunchErrorKind::AntiCheat,
            format!("{title} 带有反作弊（{anti_cheat:?}），不能直接启动"),
        ));
    }
    Ok(TitleLaunch {
        source,
        id: id.to_owned(),
        title,
        install_dir: install.to_string_lossy().into_owned(),
        target,
    })
}

fn local_install(games_dir: &Path, id: &str) -> Result<PathBuf, DirectLaunchError> {
    use DirectLaunchErrorKind as K;
    if !title_id(id) {
        return Err(refuse(K::ManifestInvalid, "本机游戏名称无效"));
    }
    let install = games_dir.join(id);
    match fs::symlink_metadata(&install) {
        Ok(meta) if meta.is_dir() => Ok(install),
        Ok(_) => Err(refuse(K::InstallDirMissing, format!("{id} 不是游戏文件夹"))),
        Err(_) => Err(refuse(K::AppNotInstalled, format!("游戏库里没有 {id}"))),
    }
}

/// Resolve the local game `<games_dir>/<id>` for a direct launch.
pub fn resolve_local(games_dir: &Path, id: &str) -> Result<TitleLaunch, DirectLaunchError> {
    use DirectLaunchErrorKind as K;
    let install = local_install(games_dir, id)?;
    let target = match local_exe(games_dir, id)? {
        Some(rel) => Some(target_at(&install, &rel).ok_or_else(|| {
            refuse(K::ExeNotFound, format!("{id} 缺少启动程序 {rel}"))
        })?),
        None => find_target(&install),
    };
    let title = target
        .as_ref()
        .and_then(|t| pe_version::exe_title(&install.join(&t.exe)))
        .unwrap_or_else(|| id.to_owned());
    // A broken launch-argument file refuses here too, so the library row shows it.
    local_args(games_dir, id)?;
    with_target(TitleSource::Local, id, title, &install, target)
}

/// Every game folder of `games_dir` (sorted by name); a missing directory is an empty library.
pub fn scan_local(games_dir: &Path) -> TitleScan {
    let mut names: Vec<String> = match fs::read_dir(games_dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| title_id(n))
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names.truncate(MAX_TITLES);
    let games = names
        .into_iter()
        .map(|id| {
            let install = games_dir.join(&id).to_string_lossy().into_owned();
            let resolved = resolve_local(games_dir, &id);
            entry(TitleSource::Local, id.clone(), id, install, resolved)
        })
        .collect();
    TitleScan { games, invalid: Vec::new() }
}

/// The fields of an Epic `.item` manifest a direct launch reads.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct EpicItem {
    pub app_name: String,
    // Malformed optional artwork metadata must not block a direct launch.
    pub catalog_namespace: Option<Value>,
    pub catalog_item_id: Option<Value>,
    pub display_name: String,
    pub install_location: String,
    pub launch_executable: String,
    pub mandatory_app_folder_name: String,
    /// Arguments the launcher appends, as a Windows command line ([`epic_args`]).
    pub launch_command: String,
    #[serde(rename = "bIsIncompleteInstall")]
    pub incomplete: bool,
    #[serde(rename = "bIsApplication")]
    pub application: Option<bool>,
    #[serde(rename = "bIsExecutable")]
    pub executable: Option<bool>,
    #[serde(rename = "bCanRunOffline")]
    pub can_run_offline: Option<bool>,
    /// `"true"` / `"false"` in the launcher's files.
    pub ownership_token: Option<Value>,
}

impl EpicItem {
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    /// A game or application the launcher starts (DLC and engine installs are not).
    fn is_title(&self) -> bool {
        self.application != Some(false) && self.executable != Some(false)
    }

    fn needs_ownership_token(&self) -> bool {
        match &self.ownership_token {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
            _ => false,
        }
    }

    fn title(&self) -> String {
        if self.display_name.trim().is_empty() { self.app_name.clone() } else { self.display_name.clone() }
    }

    /// Install folder names to look for inside `epicDir`, best first.
    fn folders(&self) -> Vec<String> {
        let last = self.install_location.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
        let mut out: Vec<String> = Vec::new();
        for name in [last, self.mandatory_app_folder_name.as_str()] {
            if title_id(name) && !out.iter().any(|n| n == name) {
                out.push(name.to_owned());
            }
        }
        out
    }
}

/// Resolve one parsed Epic manifest against the copies in `epic_dir`.
pub fn resolve_epic_item(epic_dir: &Path, item: &EpicItem) -> Result<TitleLaunch, DirectLaunchError> {
    let install = epic_install(epic_dir, item)?;
    if item.can_run_offline == Some(false) || item.needs_ownership_token() {
        return Err(refuse(
            DirectLaunchErrorKind::LauncherRequired,
            format!("{} 需要 Epic 启动器在线验证，不能直接启动", item.title()),
        ));
    }
    checked_epic_title(install, item)
}

fn epic_install(epic_dir: &Path, item: &EpicItem) -> Result<PathBuf, DirectLaunchError> {
    use DirectLaunchErrorKind as K;
    let id = item.app_name.as_str();
    if !title_id(id) {
        return Err(refuse(K::ManifestInvalid, "Epic 清单的 AppName 非法"));
    }
    let title = item.title();
    if item.incomplete {
        return Err(refuse(K::InstallIncomplete, format!("{title} 还没有安装完成")));
    }
    let folders = item.folders();
    if folders.is_empty() {
        return Err(refuse(K::ManifestInvalid, format!("{title} 的 InstallLocation 非法")));
    }
    folders
        .iter()
        .map(|f| epic_dir.join(f))
        .find(|p| real_dir(p))
        .ok_or_else(|| {
            refuse(K::InstallDirMissing, format!("{title} 的游戏目录 {} 不在 Epic 游戏库里", folders[0]))
        })
}

fn checked_epic_title(install: PathBuf, item: &EpicItem) -> Result<TitleLaunch, DirectLaunchError> {
    use DirectLaunchErrorKind as K;
    let title = item.title();
    let named = item.launch_executable.trim().replace('\\', "/");
    let named = named.trim_start_matches("./");
    let target = if named.is_empty() {
        find_target(&install)
    } else {
        if !named.split('/').all(safe_part) {
            return Err(refuse(K::ManifestInvalid, format!("{title} 的 LaunchExecutable 非法")));
        }
        if fs::symlink_metadata(install.join(named)).is_err() {
            return Err(refuse(K::ExeNotFound, format!("{title} 缺少启动程序 {named}")));
        }
        // A manifest that names a non-PE file (some do) falls back to the folder heuristic.
        target_at(&install, named).or_else(|| find_target(&install))
    };
    epic_item_args(item)?;
    with_target(TitleSource::Epic, &item.app_name, title, &install, target)
}

fn manifest_files(epic_dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = match fs::read_dir(epic_dir.join(EPIC_MANIFESTS)) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("item")))
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    files.truncate(MAX_TITLES);
    files
}

fn read_manifest(path: &Path) -> Result<EpicItem, String> {
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_MANIFEST + 1).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    if text.len() as u64 > MAX_MANIFEST {
        return Err("清单过大".into());
    }
    // Some launcher builds write a UTF-8 BOM.
    EpicItem::parse(text.trim_start_matches('\u{feff}'))
}

/// Every Epic title in `epic_dir` (manifest file order; the first manifest of an `AppName`
/// wins). A missing directory is an empty library.
pub fn scan_epic(epic_dir: &Path) -> TitleScan {
    let mut scan = TitleScan::default();
    for path in manifest_files(epic_dir) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let item = match read_manifest(&path) {
            Ok(item) => item,
            Err(e) => {
                scan.invalid.push(format!("{name}: {e}"));
                continue;
            }
        };
        if !item.is_title() || scan.games.iter().any(|g| g.id == item.app_name) {
            continue;
        }
        let install = item.folders().first().map(|f| epic_dir.join(f).to_string_lossy().into_owned()).unwrap_or_default();
        let resolved = resolve_epic_item(epic_dir, &item);
        let mut row = entry(TitleSource::Epic, item.app_name.clone(), item.title(), install, resolved);
        if let (Some(Value::String(namespace)), Some(Value::String(id))) = (item.catalog_namespace, item.catalog_item_id) {
            row.namespace = Some(namespace);
            row.catalog_item_id = Some(id);
        }
        scan.games.push(row);
    }
    scan
}

/// Resolve the Epic title `app_name` in `epic_dir` for a direct launch.
pub fn resolve_epic(epic_dir: &Path, app_name: &str) -> Result<TitleLaunch, DirectLaunchError> {
    for path in manifest_files(epic_dir) {
        let Ok(item) = read_manifest(&path) else { continue };
        if item.app_name == app_name && item.is_title() {
            return resolve_epic_item(epic_dir, &item);
        }
    }
    Err(refuse(DirectLaunchErrorKind::AppNotInstalled, format!("Epic 游戏库里没有 {app_name}")))
}

/// Resolve the GOG title `id` in `gog_dir` for a direct launch.
pub fn resolve_gog(gog_dir: &Path, id: &str) -> Result<TitleLaunch, DirectLaunchError> {
    crate::gog_library::resolve_gog(gog_dir, id)
}

/// Every GOG title in `gog_dir` (`<gogDir>/*/goggame-*.info`).
pub fn scan_gog(gog_dir: &Path) -> TitleScan {
    crate::gog_library::scan_gog(gog_dir)
}

/// Resolve `id` of `source` in its library directory.
pub fn resolve(source: TitleSource, library_dir: &Path, id: &str) -> Result<TitleLaunch, DirectLaunchError> {
    match source {
        TitleSource::Local => resolve_local(library_dir, id),
        TitleSource::Epic => resolve_epic(library_dir, id),
        TitleSource::Gog => resolve_gog(library_dir, id),
    }
}

/// Arguments within [`MAX_ARGS`] / [`MAX_ARG_LEN`] and without NUL.
pub fn args_ok(args: &[String]) -> bool {
    args.len() <= MAX_ARGS && args.iter().all(|a| a.len() <= MAX_ARG_LEN && !a.contains('\0'))
}

fn local_exe_path(games_dir: &Path, id: &str) -> PathBuf {
    games_dir.join(LOCAL_LAUNCH_DIR).join(format!("{id}{LOCAL_EXE_SUFFIX}"))
}

/// A `/`-separated executable path usable with [`target_at`].
fn exe_rel(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_start_matches("./").to_string();
    (rel.split('/').all(safe_part) && rel.to_ascii_lowercase().ends_with(".exe")).then_some(rel)
}

/// The explicit executable recorded for local title `id`, if any:
/// `<gamesDir>/.lunet-launch/<id>.exe.json` = `{"exe":"relative/path.exe"}`.
/// No file: no choice ([`find_target`] is used). A file that is a symlink, too large, malformed
/// or names an unsafe path refuses the launch ([`DirectLaunchErrorKind::ManifestInvalid`]).
pub fn local_exe(games_dir: &Path, id: &str) -> Result<Option<String>, DirectLaunchError> {
    #[derive(Deserialize)]
    struct LaunchExe {
        exe: String,
    }
    let bad = || refuse(DirectLaunchErrorKind::ManifestInvalid, format!("{id} 的启动程序选择文件无效"));
    if !title_id(id) {
        return Err(refuse(DirectLaunchErrorKind::ManifestInvalid, "本机游戏 id 非法"));
    }
    let dir = games_dir.join(LOCAL_LAUNCH_DIR);
    let path = local_exe_path(games_dir, id);
    match (fs::symlink_metadata(&dir), fs::symlink_metadata(&path)) {
        (Err(e), _) | (Ok(_), Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        (Ok(d), Ok(f)) if d.file_type().is_dir() && f.file_type().is_file() && f.len() <= MAX_ARGS_FILE => {}
        _ => return Err(bad()),
    }
    let text = fs::read_to_string(&path).map_err(|_| bad())?;
    let parsed: LaunchExe = serde_json::from_str(&text).map_err(|_| bad())?;
    exe_rel(&parsed.exe).ok_or_else(bad).map(Some)
}

/// Record an explicit executable for local title `id` in [`LOCAL_LAUNCH_DIR`], next to (never
/// inside) the game folder and without rewriting [`local_args`]'s file. `rel` is relative to the
/// install directory (`/` or `\\`); it must currently resolve with [`target_at`].
pub fn set_local_exe(games_dir: &Path, id: &str, rel: &str) -> Result<(), DirectLaunchError> {
    use DirectLaunchErrorKind as K;
    let install = local_install(games_dir, id)?;
    let rel = exe_rel(rel).ok_or_else(|| refuse(K::ManifestInvalid, format!("{id} 的启动程序路径无效")))?;
    if target_at(&install, &rel).is_none() {
        return Err(refuse(K::ExeNotFound, format!("{id} 缺少启动程序 {rel}")));
    }
    let bad = || refuse(K::ManifestInvalid, format!("{id} 的启动程序选择文件无效"));
    let dir = games_dir.join(LOCAL_LAUNCH_DIR);
    match fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::create_dir(&dir).map_err(|_| bad())?,
        Ok(meta) if meta.file_type().is_dir() => {}
        _ => return Err(bad()),
    }
    let path = local_exe_path(games_dir, id);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(bad()),
    }
    let bytes = serde_json::to_vec(&serde_json::json!({ "exe": rel })).map_err(|_| bad())?;
    // The library may be on removable storage. Never truncate an existing staging file
    // or remove the previous choice if replacing it fails.
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| bad())?.as_nanos();
    let tmp = dir.join(format!(".exe-{nonce}.tmp"));
    let mut file = fs::File::create_new(&tmp).map_err(|_| bad())?;
    let written = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    written.and_then(|_| fs::rename(&tmp, &path)).map_err(|_| {
        let _ = fs::remove_file(&tmp);
        bad()
    })
}

/// Launch arguments of the local game `id`: `<gamesDir>/.lunet-launch/<id>.json` =
/// `{"args": ["…", …]}`, written by the app's importer next to (never inside) the game folder.
/// No file: no arguments. A file that is a symlink, too large, malformed or over [`args_ok`] refuses
/// the launch ([`DirectLaunchErrorKind::ManifestInvalid`]) instead of starting without them.
pub fn local_args(games_dir: &Path, id: &str) -> Result<Vec<String>, DirectLaunchError> {
    #[derive(Deserialize)]
    struct LaunchArgs {
        args: Vec<String>,
    }
    let bad = || refuse(DirectLaunchErrorKind::ManifestInvalid, format!("{id} 的启动参数文件无效"));
    let dir = games_dir.join(LOCAL_LAUNCH_DIR);
    let path = dir.join(format!("{id}.json"));
    match (fs::symlink_metadata(&dir), fs::symlink_metadata(&path)) {
        (Err(e), _) | (Ok(_), Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        (Ok(d), Ok(f)) if d.file_type().is_dir() && f.file_type().is_file() && f.len() <= MAX_ARGS_FILE => {}
        _ => return Err(bad()),
    }
    let text = fs::read_to_string(&path).map_err(|_| bad())?;
    let parsed: LaunchArgs = serde_json::from_str(&text).map_err(|_| bad())?;
    if args_ok(&parsed.args) { Ok(parsed.args) } else { Err(bad()) }
}

/// Arguments of an Epic manifest's `LaunchCommand` ([`split_command_line`]); tokens the launcher
/// itself injects for its online login (`-AUTH_*`, `-epic*`) are dropped so none is ever passed.
/// `None` when over [`args_ok`].
pub fn epic_args(command: &str) -> Option<Vec<String>> {
    let args: Vec<String> = split_command_line(command)
        .into_iter()
        .filter(|a| {
            let lower = a.to_ascii_lowercase();
            !lower.starts_with("-auth_") && !lower.starts_with("-epic")
        })
        .collect();
    args_ok(&args).then_some(args)
}

/// Arguments of a resolved Epic manifest's `LaunchCommand`; refused when over [`args_ok`].
fn epic_item_args(item: &EpicItem) -> Result<Vec<String>, DirectLaunchError> {
    epic_args(&item.launch_command).ok_or_else(|| {
        refuse(DirectLaunchErrorKind::ManifestInvalid, format!("{} 的 LaunchCommand 参数过多或过长", item.title()))
    })
}

/// Launch arguments of title `id` of `source` in `library_dir`, as argv elements after the
/// executable: [`local_args`] for local games, the manifest's [`epic_args`] for Epic. Read at
/// session start next to [`resolve`] (`lunet-core` `direct_title`), which already refused a
/// broken argument file; an unknown Epic id has none.
pub fn launch_args(source: TitleSource, library_dir: &Path, id: &str) -> Result<Vec<String>, DirectLaunchError> {
    match source {
        TitleSource::Local => local_args(library_dir, id),
        TitleSource::Epic => {
            for path in manifest_files(library_dir) {
                let Ok(item) = read_manifest(&path) else { continue };
                if item.app_name == id && item.is_title() {
                    return epic_item_args(&item);
                }
            }
            Ok(Vec::new())
        }
        TitleSource::Gog => crate::gog_library::gog_args(library_dir, id),
    }
}

/// Splits a Windows command line (arguments only, no program name) with the
/// `CommandLineToArgvW` rules: space / tab separate outside quotes; `"` toggles quoting; `""`
/// inside quotes is a literal `"`; `2n` backslashes before `"` are `n` backslashes (and the quote
/// toggles), `2n+1` are `n` backslashes and a literal `"`; other backslashes are literal.
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let (mut in_arg, mut quoted) = (false, false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' if !quoted => {
                if in_arg {
                    out.push(std::mem::take(&mut current));
                    in_arg = false;
                }
            }
            '\\' => {
                let mut run = 1;
                while chars.next_if_eq(&'\\').is_some() {
                    run += 1;
                }
                in_arg = true;
                if chars.peek() == Some(&'"') {
                    current.extend(std::iter::repeat_n('\\', run / 2));
                    if run % 2 == 1 {
                        chars.next();
                        current.push('"');
                    }
                } else {
                    current.extend(std::iter::repeat_n('\\', run));
                }
            }
            '"' => {
                in_arg = true;
                if quoted && chars.next_if_eq(&'"').is_some() {
                    current.push('"');
                } else {
                    quoted = !quoted;
                }
            }
            _ => {
                in_arg = true;
                current.push(c);
            }
        }
    }
    if in_arg {
        out.push(current);
    }
    out
}

/// `ProductName` / `FileDescription` of an executable, for local titles.
#[path = "pe_version.rs"]
pub mod pe_version;

/// Epic launcher backend model: cards, launch mode, launcher state machine, `epic_*` codes.
#[path = "epic_library.rs"]
pub mod epic;

#[cfg(test)]
#[path = "title_library_tests.rs"]
mod tests;
