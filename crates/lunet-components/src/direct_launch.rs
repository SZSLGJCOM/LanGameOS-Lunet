//! Direct title launch of an installed Steam game: run its Windows executable under the pinned
//! Wine without starting the Steam client first.
//!
//! [`resolve`] finds the game's `appmanifest_<appid>.acf` in the Steam library (the same folders
//! [`crate::library::scan`] lists), picks the game executable inside
//! `steamapps/common/<installdir>` with [`find_target`] and reads its PE machine, so the session
//! can refuse a 32-bit game on a Wine build without `i386-windows` before anything is spawned.
//!
//! The executable choice is a bounded, deterministic heuristic over the install directory
//! (redistributables, crash handlers and uninstallers are skipped; an `.exe` named like the
//! install directory and a UE `*-Shipping.exe` rank first). Prefer ARM64 among comparable
//! builds, using the PE header rather than trusting a folder name. Steam's own launch
//! options (`appinfo.vdf`) are not read. Games that require a running Steam client
//! (`steam_api*.dll` calling `SteamAPI_RestartAppIfNecessary`) are reported by
//! [`DirectTarget::steam_api`]; they may exit immediately when started this way. The session
//! still starts if the Steamworks bridge is missing ([`steamworks_bridge`]); a 0-frame exit is
//! then classified as `steamworks_bridge_missing`. A game that
//! ships an anti-cheat runtime ([`detect_anti_cheat`]) is refused: its launcher or service is
//! started by the Steam client's launch options, which a direct launch does not read.
//!
//! A refusal carries a [`DirectLaunchErrorKind`] whose [`DirectLaunchErrorKind::code`] is part
//! of the app contract (`launch_error=<code>`, see `lunet-core` `launch_status`).

use crate::library::{library_folders, parse_app_manifest};
use serde::Serialize;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Directory levels below the install directory that are searched.
const MAX_DEPTH: usize = 4;
/// Directory entries inspected per game (bounds the scan of very large installs).
const MAX_ENTRIES: usize = 4096;
/// Bytes read from an executable to find its PE header.
const MAX_HEADER: u64 = 64 * 1024;

/// Directories that hold installers and runtimes, never the game itself.
const SKIP_DIRS: &[&str] = &[
    "_commonredist",
    "commonredist",
    "redist",
    "redistributables",
    "directx",
    "vcredist",
    "dotnet",
    "__installer",
    "installers",
    "support",
];
/// Executable name fragments of helpers that are not the game.
const SKIP_EXE: &[&str] = &[
    "unitycrashhandler",
    "crashreport",
    "crashhandler",
    "crashpad",
    "unins",
    "vcredist",
    "vc_redist",
    "dxsetup",
    "dxwebsetup",
    "dotnetfx",
    "ndp4",
    "physx",
    "oalinst",
    "uecommonredist",
    "easyanticheat_setup",
    "setup",
    "install",
    "updater",
    "bugreport",
    // Anti-cheat launchers / services: never the game binary itself.
    "start_protected_game",
    "beservice",
];

/// Machine field of a PE file header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PeMachine {
    /// `IMAGE_FILE_MACHINE_AMD64`.
    X86_64,
    /// `IMAGE_FILE_MACHINE_I386`.
    I386,
    /// `IMAGE_FILE_MACHINE_ARM64`.
    Arm64,
    /// Anything else (the raw machine value).
    Other(u16),
}

impl PeMachine {
    fn from_raw(raw: u16) -> Self {
        match raw {
            0x8664 => Self::X86_64,
            0x014c => Self::I386,
            0xaa64 => Self::Arm64,
            other => Self::Other(other),
        }
    }

    /// Wine's PE directory for this machine (`lib/wine/<dir>` of a Wine install).
    pub fn wine_pe_dir(self) -> Option<&'static str> {
        match self {
            Self::X86_64 => Some("x86_64-windows"),
            Self::I386 => Some("i386-windows"),
            Self::Arm64 => Some("aarch64-windows"),
            Self::Other(_) => None,
        }
    }

    /// All Wine PE module directories capable of hosting this executable architecture.
    ///
    /// ARM64EC / ARM64X Wine builds (`--enable-archs=arm64ec,aarch64,i386`) ship
    /// `aarch64-windows` PE modules that directly host 64-bit `x86_64` executables via
    /// `libarm64ecfex.dll` without an `x86_64-windows` directory.
    pub fn wine_pe_dirs(self) -> &'static [&'static str] {
        match self {
            Self::X86_64 => &["x86_64-windows", "aarch64-windows"],
            Self::I386 => &["i386-windows"],
            Self::Arm64 => &["aarch64-windows"],
            Self::Other(_) => &[],
        }
    }
}

/// Probe the preferred architecture first, trying both Wine and Proton layouts for each.
pub(crate) fn wine_pe_paths(wine_dir: &Path, machine: PeMachine) -> impl Iterator<Item = PathBuf> {
    machine.wine_pe_dirs().iter().flat_map(move |&dir| {
        ["lib/wine", "files/lib/wine"].into_iter().map(move |root| wine_dir.join(root).join(dir))
    })
}

/// Whether the selected Wine or Proton build has a module directory for this executable.
pub fn wine_has_pe_dir(wine_dir: &Path, machine: PeMachine) -> bool {
    wine_pe_paths(wine_dir, machine).any(|path| path.is_dir())
}

/// PE machine of an image header (`MZ`, `e_lfanew`, `PE\0\0`, machine); `None` if not a PE.
pub fn pe_machine(header: &[u8]) -> Option<PeMachine> {
    if header.get(..2)? != b"MZ" {
        return None;
    }
    let lfanew = u32::from_le_bytes(header.get(0x3c..0x40)?.try_into().ok()?) as usize;
    let pe = header.get(lfanew..lfanew.checked_add(6)?)?;
    if &pe[..4] != b"PE\0\0" {
        return None;
    }
    Some(PeMachine::from_raw(u16::from_le_bytes([pe[4], pe[5]])))
}

/// PE machine of the file at `path`; `Ok(None)` when it is not a PE image.
pub fn read_pe_machine(path: &Path) -> std::io::Result<Option<PeMachine>> {
    let mut header = Vec::new();
    fs::File::open(path)?.take(MAX_HEADER).read_to_end(&mut header)?;
    Ok(pe_machine(&header))
}

/// The executable a direct launch runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectTarget {
    /// `/`-separated path relative to the install directory.
    pub exe: String,
    pub machine: PeMachine,
    /// A `steam_api.dll` / `steam_api64.dll` ships with the executable (next to it, or in a Unity
    /// player's `<stem>_Data/Plugins`, see [`ships_steam_api`]): the game may need
    /// the Steam client and can exit when started directly.
    pub steam_api: bool,
    /// Anti-cheat runtime shipped with the game ([`detect_anti_cheat`]); [`resolve`] refuses it.
    pub anti_cheat: Option<AntiCheat>,
}

/// Anti-cheat runtimes [`detect_anti_cheat`] recognises.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AntiCheat {
    EasyAntiCheat,
    BattlEye,
}

/// Why [`resolve`] refused a direct launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectLaunchErrorKind {
    /// No `appmanifest_<appid>.acf` in any library folder.
    AppNotInstalled,
    /// The manifest is not fully installed (download or update pending).
    InstallIncomplete,
    /// The manifest does not parse, names another AppID or has an unsafe `installdir`.
    ManifestInvalid,
    /// `steamapps/common/<installdir>` is missing or not a plain directory.
    InstallDirMissing,
    /// No PE `.exe` outside the skipped helper directories.
    ExeNotFound,
    /// The game ships an anti-cheat runtime.
    AntiCheat,
    /// A non-Steam title whose own launcher must start it (an Epic manifest that cannot run
    /// offline or needs an ownership token, see [`crate::title_library`]).
    LauncherRequired,
}

impl DirectLaunchErrorKind {
    /// Stable `launch_error` code; never renamed (the app matches on it).
    pub fn code(self) -> &'static str {
        match self {
            Self::AppNotInstalled => "app_not_installed",
            Self::InstallIncomplete => "install_incomplete",
            Self::ManifestInvalid => "manifest_invalid",
            Self::InstallDirMissing => "install_dir_missing",
            Self::ExeNotFound => "exe_not_found",
            Self::AntiCheat => "anti_cheat",
            Self::LauncherRequired => "launcher_required",
        }
    }
}

/// A refused direct launch: the stable kind plus a user-facing detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectLaunchError {
    pub kind: DirectLaunchErrorKind,
    pub detail: String,
}

impl DirectLaunchError {
    pub(crate) fn new(kind: DirectLaunchErrorKind, detail: impl Into<String>) -> Self {
        Self { kind, detail: detail.into() }
    }
}

impl std::fmt::Display for DirectLaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for DirectLaunchError {}

/// An installed Steam game resolved for a direct launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectLaunch {
    pub app_id: u64,
    pub title: String,
    /// Host path of `steamapps/common/<installdir>`.
    pub install_dir: String,
    pub target: DirectTarget,
}

struct Candidate {
    rel: String,
    machine: PeMachine,
    score: i32,
    size: u64,
}

fn lower_alnum(text: &str) -> String {
    text.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// Name parts a launch path may carry (mirrors the guest-side relative path rule).
pub(crate) fn safe_part(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

fn score(rel: &str, stem: &str, install_key: &str, machine: PeMachine, depth: usize) -> i32 {
    let lower = rel.to_ascii_lowercase();
    let mut score = 0;
    let key = lower_alnum(stem);
    if !install_key.is_empty() && key == install_key {
        score += 30;
    } else if !install_key.is_empty() && (key.contains(install_key) || install_key.contains(&key)) && key.len() >= 3 {
        score += 10;
    }
    if lower.ends_with("-shipping.exe") {
        score += 25;
    }
    if machine == PeMachine::X86_64 && (lower.contains("/win64/") || lower.contains("x64")) {
        score += 5;
    }
    if key.contains("launcher") || key.contains("config") || key.contains("settings") {
        score -= 20;
    }
    match machine {
        PeMachine::X86_64 => score += 4,
        PeMachine::I386 => score += 2,
        // Beat even a Win64 directory bonus (4 + 5), but not a stronger game-name match.
        PeMachine::Arm64 => score += 10,
        PeMachine::Other(_) => score -= 100,
    }
    score - depth as i32 * 2
}

/// Pick the game executable inside `install_dir` (see the module docs); `None` when there is
/// no PE `.exe` outside the skipped helper directories.
pub fn find_target(install_dir: &Path) -> Option<DirectTarget> {
    let install_key = install_dir.file_name().and_then(|n| n.to_str()).map(lower_alnum).unwrap_or_default();
    let mut best: Option<Candidate> = None;
    let mut seen = 0usize;
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(install_dir.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = entries.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            seen += 1;
            if seen > MAX_ENTRIES {
                return best.map(|c| finish(install_dir, c));
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            if !safe_part(&name) || name.starts_with('.') {
                continue;
            }
            // symlink_metadata via file_type: links are neither followed nor launched.
            let Ok(kind) = entry.file_type() else { continue };
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if kind.is_dir() {
                if depth < MAX_DEPTH && !SKIP_DIRS.contains(&name.to_ascii_lowercase().as_str()) {
                    stack.push((entry.path(), rel, depth + 1));
                }
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if !kind.is_file() || !lower.ends_with(".exe") || SKIP_EXE.iter().any(|s| lower.contains(s)) {
                continue;
            }
            let Ok(Some(machine)) = read_pe_machine(&entry.path()) else { continue };
            let stem = &name[..name.len() - 4];
            let candidate = Candidate {
                score: score(&rel, stem, &install_key, machine, depth),
                size: entry.metadata().map(|m| m.len()).unwrap_or(0),
                rel,
                machine,
            };
            let better = match &best {
                None => true,
                Some(b) => (candidate.score, candidate.size, std::cmp::Reverse(&candidate.rel))
                    > (b.score, b.size, std::cmp::Reverse(&b.rel)),
            };
            if better {
                best = Some(candidate);
            }
        }
    }
    best.map(|c| finish(install_dir, c))
}

/// The executable at `rel` (`/`-separated, inside `install_dir`) when every part of the path is
/// a plain directory or file (no symlink) and the file is a PE image; carries the same
/// `steam_api` / anti-cheat facts as [`find_target`]. For launcher manifests that name their
/// executable (`crate::title_library`).
pub fn target_at(install_dir: &Path, rel: &str) -> Option<DirectTarget> {
    let parts: Vec<&str> = rel.split('/').collect();
    if !parts.iter().all(|p| safe_part(p)) || !rel.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    let mut path = install_dir.to_path_buf();
    for (i, part) in parts.iter().enumerate() {
        path.push(part);
        let kind = fs::symlink_metadata(&path).ok()?.file_type();
        let ok = if i + 1 == parts.len() { kind.is_file() } else { kind.is_dir() };
        if !ok {
            return None;
        }
    }
    let machine = read_pe_machine(&path).ok()??;
    Some(finish(install_dir, Candidate { rel: rel.to_owned(), machine, score: 0, size: 0 }))
}

fn finish(install_dir: &Path, c: Candidate) -> DirectTarget {
    let dir = match c.rel.rsplit_once('/') {
        Some((dir, _)) => install_dir.join(dir),
        None => install_dir.to_path_buf(),
    };
    let stem = Path::new(&c.rel).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let steam_api = ships_steam_api(&dir, stem);
    let anti_cheat = detect_anti_cheat(install_dir, &dir);
    DirectTarget { exe: c.rel, machine: c.machine, steam_api, anti_cheat }
}

/// `steam_api64.dll` / `steam_api.dll` next to the executable, or where a Unity player keeps its
/// native plugins: `<exe stem>_Data/Plugins/` and its `x86_64` / `x86` subdirectories (Steamworks.NET
/// games ship the DLL there, never next to the `.exe`).
fn ships_steam_api(exe_dir: &Path, exe_stem: &str) -> bool {
    const NAMES: [&str; 2] = ["steam_api64.dll", "steam_api.dll"];
    let plugins = exe_dir.join(format!("{exe_stem}_Data")).join("Plugins");
    [exe_dir.to_path_buf(), plugins.join("x86_64"), plugins.join("x86"), plugins]
        .iter()
        .any(|dir| NAMES.iter().any(|name| dir.join(name).is_file()))
}

/// Proton's Wine module for forwarding a game's Steamworks calls to the Steam client.
pub const STEAMWORKS_BRIDGE_DLL: &str = "lsteamclient.dll";

/// Prefer a bridge shipped with the pinned Wine build, then check the matching prefix directory.
pub fn steamworks_bridge(wine_dir: &Path, prefix: Option<&Path>, machine: PeMachine) -> Option<PathBuf> {
    if machine.wine_pe_dirs().is_empty() {
        return None;
    }
    let system = if machine == PeMachine::I386 { "syswow64" } else { "system32" };
    wine_pe_paths(wine_dir, machine)
        .chain(prefix.map(|dir| dir.join("drive_c/windows").join(system)))
        .map(|dir| dir.join(STEAMWORKS_BRIDGE_DLL))
        .find(|path| path.is_file())
}

/// Anti-cheat runtime by name in the install root and the executable's directory (only those
/// two listings, case-insensitive): an `EasyAntiCheat*` directory or `start_protected_game.exe`
/// is Easy Anti-Cheat, a `BattlEye` directory or `BEService*.exe` is BattlEye.
pub fn detect_anti_cheat(install_dir: &Path, exe_dir: &Path) -> Option<AntiCheat> {
    let mut names: Vec<(String, bool)> = Vec::new();
    for dir in [install_dir, exe_dir] {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.filter_map(|e| e.ok()).take(MAX_ENTRIES) {
            let (Some(name), Ok(kind)) = (entry.file_name().to_str().map(str::to_ascii_lowercase), entry.file_type()) else {
                continue;
            };
            names.push((name, kind.is_dir()));
        }
        if exe_dir == install_dir {
            break;
        }
    }
    // Fixed precedence so the answer does not depend on directory order.
    if names.iter().any(|(n, dir)| (*dir && n.starts_with("easyanticheat")) || (!*dir && n == "start_protected_game.exe")) {
        return Some(AntiCheat::EasyAntiCheat);
    }
    if names.iter().any(|(n, dir)| (*dir && n == "battleye") || (!*dir && n.starts_with("beservice") && n.ends_with(".exe"))) {
        return Some(AntiCheat::BattlEye);
    }
    None
}

/// Check whether `exe_dir` ships a separate `start_protected_game.exe` EAC launcher alongside
/// the real game executable (e.g. FromSoftware / UE / Unity titles whose game `.exe` supports
/// offline single-player launch without the EAC wrapper).
fn has_eac_launcher_sibling(exe_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(exe_dir) else { return false };
    entries.filter_map(|e| e.ok()).take(MAX_ENTRIES).any(|entry| {
        entry.file_type().map(|t| t.is_file()).unwrap_or(false)
            && entry
                .file_name()
                .to_str()
                .map(|n| n.eq_ignore_ascii_case("start_protected_game.exe"))
                .unwrap_or(false)
    })
}

/// Resolve `app_id` in the Steam library at `steam_dir` for a direct launch.
pub fn resolve(steam_dir: &Path, app_id: u64) -> Result<DirectLaunch, DirectLaunchError> {
    resolve_with_eac_offline(steam_dir, app_id, false)
}

/// Resolve `app_id` in the Steam library at `steam_dir` for a direct launch, optionally allowing
/// offline single-player launch of Easy Anti-Cheat titles that ship a separate
/// `start_protected_game.exe` launcher next to the real game executable (such as *ELDEN RING* /
/// *ELDEN RING NIGHTREIGN*). BattlEye and non-wrapper anti-cheat titles are still refused.
pub fn resolve_with_eac_offline(
    steam_dir: &Path,
    app_id: u64,
    allow_eac_offline: bool,
) -> Result<DirectLaunch, DirectLaunchError> {
    use DirectLaunchErrorKind as K;
    let file = format!("appmanifest_{app_id}.acf");
    for apps in library_folders(steam_dir) {
        let Ok(text) = fs::read_to_string(apps.join(&file)) else { continue };
        let manifest = parse_app_manifest(&text)
            .map_err(|e| DirectLaunchError::new(K::ManifestInvalid, format!("{file}: {e}")))?;
        if manifest.app_id != app_id {
            return Err(DirectLaunchError::new(K::ManifestInvalid, format!("{file} 的 appid 与文件名不一致")));
        }
        if !manifest.fully_installed {
            return Err(DirectLaunchError::new(K::InstallIncomplete, format!("Steam 游戏 {app_id} 还没有安装完成")));
        }
        if !safe_part(&manifest.install_dir) {
            return Err(DirectLaunchError::new(K::ManifestInvalid, format!("Steam 游戏 {app_id} 的 installdir 非法")));
        }
        let install = apps.join("common").join(&manifest.install_dir);
        match fs::symlink_metadata(&install) {
            Ok(meta) if meta.file_type().is_dir() => {}
            _ => {
                return Err(DirectLaunchError::new(
                    K::InstallDirMissing,
                    format!("Steam 游戏 {app_id} 的安装目录不存在或不是普通目录"),
                ));
            }
        }
        let target = find_target(&install).ok_or_else(|| {
            DirectLaunchError::new(K::ExeNotFound, format!("Steam 游戏 {app_id} 的安装目录里没有可直接启动的 Windows 程序"))
        })?;
        if let Some(anti_cheat) = target.anti_cheat {
            let exe_dir = match target.exe.rsplit_once('/') {
                Some((dir, _)) => install.join(dir),
                None => install.clone(),
            };
            let offline_bypass_ok = allow_eac_offline
                && anti_cheat == AntiCheat::EasyAntiCheat
                && has_eac_launcher_sibling(&exe_dir);
            if !offline_bypass_ok {
                return Err(DirectLaunchError::new(
                    K::AntiCheat,
                    format!("Steam 游戏 {app_id} 带有反作弊（{anti_cheat:?}），不能绕过 Steam 客户端直接启动"),
                ));
            }
        }
        let title = if manifest.name.is_empty() { format!("App {app_id}") } else { manifest.name };
        return Ok(DirectLaunch { app_id, title, install_dir: install.to_string_lossy().into_owned(), target });
    }
    Err(DirectLaunchError::new(K::AppNotInstalled, format!("Steam 库里没有找到游戏 {app_id}")))
}

#[cfg(test)]
#[path = "direct_launch_tests.rs"]
mod tests;
