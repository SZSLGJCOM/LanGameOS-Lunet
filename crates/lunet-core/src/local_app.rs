//! Locally imported games (`wineApp` / `linuxApp` sessions).
//!
//! A game is copied by the app into `filesDir/library/local/<id>/` (Kotlin `LocalGameImporter`);
//! the session binds exactly that directory, and nothing else, at
//! [`GUEST_LOCAL_ROOT`]`/<id>`. `/storage`, SAF trees and other host paths are never bound:
//! the host directory must be the app-private copy (checked against `runtimeDir`, which is
//! `filesDir/guest/run`) and must be a real directory, not a symlink.
//!
//! The guest program is `sh -c 'cd "$1" && shift && exec "$@"'` so the game starts in its own
//! directory (many Windows and Linux games load data relative to the working directory):
//! - `wineApp`: `/opt/lunet/bin/lunet-wine <exe> <args>` on the vkcube (m1) rootfs, with the
//!   same pinned Wine / DXVK / Zink injection as the D3D11 session;
//! - `linuxApp`: an arm64 ELF runs directly; an x86-64 / i386 ELF uses the same FEX/Box64 plan
//!   as Wine. The selected runtime must have the runner and libraries for that architecture.
//!
//! A `wineApp` with `root: steamLibrary` is an installed Steam game started directly (no Steam
//! client): `hostDir` is its `steamapps/common/<installdir>` inside the session's Steam
//! directory (the same host directory a Steam session binds), `gameId` is the Steam AppID, and
//! only that install directory is bound, at [`GUEST_STEAM_ROOT`]`/<appid>`. Before spawning,
//! [`LocalApp::check_wine_pe`] refuses an executable whose PE machine the pinned Wine tree has
//! no `lib/wine/<arch>-windows` for (a win64-only Wine cannot run a 32-bit game), with a stable
//! [`crate::launch_status::LaunchError`] code.
//!
//! `localDirect` / `epicDirect` (a folder of a local games directory, or an Epic install copied
//! with its launcher manifest, see `lunet_components::title_library`) take the same path: the
//! session resolves the title, binds only its install directory at [`GUEST_GAMES_ROOT`] /
//! [`GUEST_EPIC_ROOT`]`/<id>` and applies the same Wine PE check. These roots are never
//! accepted from a `wineApp` spec.

use crate::launch_status::{LaunchError, LaunchFailure};
use crate::guest_components::{X86Translator, x86_translator};
use lunet_components::direct_launch::{read_pe_machine, DirectLaunch, PeMachine};
use lunet_components::title_library::{TitleLaunch, TitleSource};
use lunet_x86_runtime::ElfMachine;
use serde::Deserialize;
use std::path::Path;

/// Guest directory holding the imported games, one sub-directory per game id.
pub(crate) const GUEST_LOCAL_ROOT: &str = "/mnt/lunet/local";
/// Host directory (relative to `filesDir`) holding the imported games.
pub(crate) const HOST_LOCAL_ROOT: &str = "library/local";
/// Guest directory holding a directly launched Steam game, one sub-directory per AppID.
pub(crate) const GUEST_STEAM_ROOT: &str = "/mnt/lunet/steam-direct";
/// Guest directory holding a directly launched local game folder, one sub-directory per id.
pub(crate) const GUEST_GAMES_ROOT: &str = "/mnt/lunet/games";
/// Guest directory holding a directly launched Epic game, one sub-directory per `AppName`.
pub(crate) const GUEST_EPIC_ROOT: &str = "/mnt/lunet/epic";
/// Guest directory holding a directly launched GOG game, one sub-directory per game id.
pub(crate) const GUEST_GOG_ROOT: &str = "/mnt/lunet/gog";
/// `runtimeDir` is always `filesDir/guest/run` (PlaySessionNative.linuxGuestSpec).
pub(crate) const RUNTIME_SUFFIX: &str = "/guest/run";
const MAX_ARGS: usize = 32;
const MAX_ARG_LEN: usize = 1024;
/// Shell snippet: change into `$1`, then exec the rest of the argv.
const CD_EXEC: &str = "cd \"$1\" && shift && exec \"$@\"";

/// Where a local game's files live on the host.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
pub(crate) enum LocalRoot {
    /// The app-private copy `filesDir/library/local/<gameId>`.
    #[default]
    #[serde(rename = "imported")]
    Imported,
    /// An installed Steam game's `steamapps/common/<installdir>` (direct launch).
    #[serde(rename = "steamLibrary")]
    SteamLibrary,
    /// A game folder of a local games directory (`localDirect`); only built by
    /// [`LocalApp::from_title`], never accepted from a launch spec.
    #[serde(skip)]
    LocalLibrary,
    /// An Epic install copied with its manifest (`epicDirect`); only built by
    /// [`LocalApp::from_title`], never accepted from a launch spec.
    #[serde(skip)]
    EpicLibrary,
    /// A GOG offline install (`gogDirect`); only built by [`LocalApp::from_title`].
    #[serde(skip)]
    GogLibrary,
}

/// ELF architecture of a `linuxApp` executable (detected by the app from the ELF header).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub(crate) enum LocalArch {
    #[serde(rename = "arm64")]
    Arm64,
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "i386")]
    I386,
    #[serde(rename = "unknown")]
    Unknown,
}

/// `guest.wineApp` / `guest.linuxApp` of the launch spec.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalApp {
    /// 16 lower-case hex chars (Kotlin `LocalGameIds`).
    pub(crate) game_id: String,
    /// Absolute host path; must be `filesDir/library/local/<gameId>`.
    pub(crate) host_dir: String,
    /// Executable, `/`-separated and relative to [`Self::host_dir`].
    pub(crate) exe: String,
    #[serde(default)]
    pub(crate) args: Vec<String>,
    /// Required for `linuxApp`; ignored for `wineApp`.
    #[serde(default)]
    pub(crate) arch: Option<LocalArch>,
    /// Defaults to [`LocalRoot::Imported`].
    #[serde(default)]
    pub(crate) root: LocalRoot,
}

impl LocalApp {
    /// Pure checks before any I/O. `runtime_dir` is the spec's `runtimeDir`.
    pub(crate) fn validate(&self, runtime_dir: &str) -> Result<(), String> {
        match self.root {
            LocalRoot::SteamLibrary => return self.validate_steam_library(),
            LocalRoot::LocalLibrary | LocalRoot::EpicLibrary | LocalRoot::GogLibrary => {
                return Err("本机 / Epic / GOG 游戏只能经 *Direct 启动".into());
            }
            LocalRoot::Imported => {}
        }
        let id_ok = self.game_id.len() == 16
            && self
                .game_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !id_ok {
            return Err("本地游戏 gameId 必须是 16 位小写十六进制".into());
        }
        let files = runtime_dir
            .trim_end_matches('/')
            .strip_suffix(RUNTIME_SUFFIX)
            .filter(|f| f.starts_with('/') && !f.is_empty())
            .ok_or_else(|| "runtimeDir 不是 filesDir/guest/run".to_owned())?;
        let expected = format!("{files}/{HOST_LOCAL_ROOT}/{}", self.game_id);
        if self.host_dir.trim_end_matches('/') != expected {
            return Err("本地游戏只能从 App 私有目录 library/local/<id> 启动".into());
        }
        if !safe_relative(&self.exe) {
            return Err("本地游戏 exe 必须是导入目录内的相对路径".into());
        }
        if self.args.len() > MAX_ARGS
            || self
                .args
                .iter()
                .any(|a| a.len() > MAX_ARG_LEN || a.contains('\0'))
        {
            return Err("本地游戏参数过多或含非法字符".into());
        }
        Ok(())
    }

    /// `root: steamLibrary`: AppID id, `<abs>/steamapps/common/<installdir>` host directory.
    fn validate_steam_library(&self) -> Result<(), String> {
        if self.game_id.is_empty()
            || self.game_id.len() > 20
            || !self.game_id.bytes().all(|b| b.is_ascii_digit())
            || self.game_id.starts_with('0')
        {
            return Err("Steam 直启的 gameId 必须是 Steam AppID".into());
        }
        let host = self.host_dir.trim_end_matches('/');
        let parts: Vec<&str> = host.strip_prefix('/').unwrap_or("").split('/').collect();
        let tail_ok = parts.len() >= 3
            && parts[parts.len() - 3] == "steamapps"
            && parts[parts.len() - 2] == "common";
        if !host.starts_with('/') || !tail_ok || !safe_relative(&parts.join("/")) {
            return Err("Steam 直启只能使用 Steam 库的 steamapps/common/<installdir>".into());
        }
        if !safe_relative(&self.exe) {
            return Err("Steam 直启的 exe 必须是安装目录内的相对路径".into());
        }
        if self.args.len() > MAX_ARGS
            || self.args.iter().any(|a| a.len() > MAX_ARG_LEN || a.contains('\0'))
        {
            return Err("本地游戏参数过多或含非法字符".into());
        }
        Ok(())
    }

    /// A direct launch of an installed Steam game resolved by
    /// [`lunet_components::direct_launch::resolve`].
    pub(crate) fn from_steam_direct(launch: &DirectLaunch) -> Self {
        Self {
            game_id: launch.app_id.to_string(),
            host_dir: launch.install_dir.clone(),
            exe: launch.target.exe.clone(),
            args: Vec::new(),
            arch: None,
            root: LocalRoot::SteamLibrary,
        }
    }

    /// A direct launch of a local / Epic title resolved by
    /// [`lunet_components::title_library::resolve`].
    pub(crate) fn from_title(launch: &TitleLaunch) -> Self {
        Self {
            game_id: launch.id.clone(),
            host_dir: launch.install_dir.clone(),
            exe: launch.target.exe.clone(),
            args: Vec::new(),
            arch: None,
            root: match launch.source {
                TitleSource::Local => LocalRoot::LocalLibrary,
                TitleSource::Epic => LocalRoot::EpicLibrary,
                TitleSource::Gog => LocalRoot::GogLibrary,
            },
        }
    }

    /// Host path of the executable.
    pub(crate) fn host_exe(&self) -> String {
        format!("{}/{}", self.host_dir.trim_end_matches('/'), self.exe)
    }

    /// `wineApp`: the executable must be a PE image whose machine the pinned Wine tree
    /// (`wine_host_dir`, host path of `LUNET_WINE_DIR`) ships PE modules for.
    pub(crate) fn check_wine_pe(&self, wine_host_dir: Option<&Path>) -> Result<PeMachine, LaunchFailure> {
        let machine = read_pe_machine(Path::new(&self.host_exe()))
            .map_err(|e| LaunchFailure::new(LaunchError::ExeNotFound, format!("读取游戏程序失败：{e}")))?
            .ok_or_else(|| LaunchFailure::new(LaunchError::ExeNotWindows, "这个程序不是 Windows 可执行文件"))?;
        let wine = wine_host_dir
            .ok_or_else(|| LaunchFailure::new(LaunchError::WineMissing, "Windows 游戏需要 Lunet Wine 组件，还没有安装可用的版本（装好后会自动选用）"))?;
        let dir = machine.wine_pe_dir().ok_or_else(|| {
            LaunchFailure::new(LaunchError::ExeArchUnsupported, "不支持这个 Windows 程序的处理器架构")
        })?;
        if !lunet_components::direct_launch::wine_has_pe_dir(wine, machine) {
            let detail = match machine {
                PeMachine::I386 => "这是 32 位 Windows 游戏，当前 Wine 组件只有 64 位（缺 i386-windows）".to_owned(),
                _ => format!("当前 Wine 组件缺少 {dir}，无法运行这个游戏"),
            };
            return Err(LaunchFailure::new(LaunchError::WineArchMissing, detail));
        }
        Ok(machine)
    }

    /// The only bind of an imported game: `(host, guest)`.
    pub(crate) fn bind(&self) -> (String, String) {
        (self.host_dir.trim_end_matches('/').to_owned(), self.guest_dir())
    }

    pub(crate) fn guest_dir(&self) -> String {
        let root = match self.root {
            LocalRoot::Imported => GUEST_LOCAL_ROOT,
            LocalRoot::SteamLibrary => GUEST_STEAM_ROOT,
            LocalRoot::LocalLibrary => GUEST_GAMES_ROOT,
            LocalRoot::EpicLibrary => GUEST_EPIC_ROOT,
            LocalRoot::GogLibrary => GUEST_GOG_ROOT,
        };
        format!("{root}/{}", library_bind::encode_bind_id(&self.game_id))
    }

    pub(crate) fn guest_exe(&self) -> String {
        format!("{}/{}", self.guest_dir(), self.exe)
    }

    /// Working directory: the executable's directory inside the guest.
    pub(crate) fn guest_cwd(&self) -> String {
        let exe = self.guest_exe();
        match exe.rsplit_once('/') {
            Some((dir, _)) => dir.to_owned(),
            None => self.guest_dir(),
        }
    }

    /// `wineApp` argv: `lunet-wine <exe> <args>` started in the exe's directory.
    pub(crate) fn wine_program(&self, wine_shim: &str) -> Vec<String> {
        let mut argv = self.cd_prefix();
        argv.push(wine_shim.to_owned());
        argv.push(self.guest_exe());
        argv.extend(self.args.iter().cloned());
        argv
    }

    /// `linuxApp` argv after runtime validation. The native shell/working-directory wrapper
    /// stays native; only the x86 executable is passed to its selected translator.
    pub(crate) fn linux_program(&self, translator: &X86Translator) -> Result<Vec<String>, String> {
        let mut argv = self.cd_prefix();
        match self.arch {
            Some(LocalArch::Arm64) => {}
            Some(LocalArch::X86_64 | LocalArch::I386) if translator.interpreter().starts_with('/') => {
                argv.extend(["/usr/bin/env".into(), "-u".into(), "LD_PRELOAD".into()]);
                argv.push(translator.interpreter().to_owned());
            }
            Some(LocalArch::X86_64 | LocalArch::I386) => return Err("选择了 FEX，但没有可用的 FEX 组件，请先安装或重新选择转译器".into()),
            Some(LocalArch::Unknown) | None => {
                return Err("无法识别这个 Linux 程序的架构".into());
            }
        }
        argv.push(self.guest_exe());
        argv.extend(self.args.iter().cloned());
        Ok(argv)
    }

    fn cd_prefix(&self) -> Vec<String> {
        vec![
            "/bin/sh".into(),
            "-c".into(),
            CD_EXEC.into(),
            "lunet-local".into(),
            self.guest_cwd(),
        ]
    }
}

/// Last injected value of `key`; an empty value counts as unset.
fn env_value<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

/// Map a guest path to the host tree bound there.
///
/// The longest bind prefix wins. A match is accepted only on a `/` boundary:
/// the guest path equals the bind target, or continues with `/`. An exact
/// match returns the bind's host directory itself.
pub(crate) fn host_path_of<'a>(
    guest: &str,
    binds: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<std::path::PathBuf> {
    let mut best: Option<(&'a str, &'a str)> = None;
    for (host, prefix) in binds {
        if prefix.is_empty() {
            continue;
        }
        let Some(rest) = guest.strip_prefix(prefix) else {
            continue;
        };
        if !(rest.is_empty() || rest.starts_with('/')) {
            continue;
        }
        if best.is_none_or(|(_, p)| prefix.len() > p.len()) {
            best = Some((host, prefix));
        }
    }
    best.map(|(host, prefix)| {
        let rest = &guest[prefix.len()..];
        if rest.is_empty() {
            std::path::PathBuf::from(host)
        } else {
            std::path::PathBuf::from(format!("{host}{rest}"))
        }
    })
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WineImage {
    X86(ElfMachine),
    Other,
    Undetermined,
}

fn note_wine_undetermined(reason: &'static str) {
    // Class only: no path or secret. The check stays fail-open.
    #[cfg(target_os = "android")]
    crate::android_diagnostics::record_application(serde_json::json!({
        "event": "wine_runtime_undetermined",
        "detail": "未能判定",
        "reason": reason,
    }));
    let _ = reason;
}

/// Classify a mapped Wine launcher without following symlinks or opening FIFOs.
fn inspect_wine_launcher(path: &Path) -> WineImage {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(_) => {
            note_wine_undetermined("unreadable");
            return WineImage::Undetermined;
        }
    };
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        note_wine_undetermined("symlink");
        return WineImage::Undetermined;
    }
    if !file_type.is_file() {
        note_wine_undetermined("not_a_file");
        return WineImage::Undetermined;
    }
    let mut header = [0u8; 20];
    let read = std::fs::File::open(path).ok().and_then(|mut file| {
        std::io::Read::read_exact(&mut file, &mut header).ok()
    });
    if read.is_none() {
        note_wine_undetermined("unreadable");
        return WineImage::Undetermined;
    }
    if !header.starts_with(b"\x7fELF") {
        note_wine_undetermined("not_elf");
        return WineImage::Undetermined;
    }
    match lunet_x86_runtime::elf_machine(&header) {
        Some(machine) if machine.is_x86() => WineImage::X86(machine),
        Some(_) => WineImage::Other,
        None => {
            note_wine_undetermined("elf_header");
            WineImage::Undetermined
        }
    }
}

/// Validate only the runtime the launch selected. A 64-bit program does not require i386
/// libraries. Box64 follows this repository's rootfs layout; no fallback changes the user's
/// choice. `host_of` resolves both component binds and the imported rootfs.
pub(crate) fn check_x86_runtime(
    translator: &X86Translator,
    machine: ElfMachine,
    env: &[(String, String)],
    host_of: impl Fn(&str) -> Option<std::path::PathBuf>,
) -> Result<(), LaunchFailure> {
    let invalid = |detail| LaunchFailure::new(LaunchError::ComponentsInvalid, detail);
    if !machine.is_x86() {
        return Ok(());
    }
    match translator {
        X86Translator::Fex { interpreter } => {
            if !interpreter.starts_with('/') {
                return Err(invalid("选择了 FEX，但没有可用的 FEX 组件，请先安装或重新选择转译器"));
            }
            if host_of(interpreter).is_some_and(|host| !host.is_file()) {
                return Err(invalid("x86 模拟器（FEX）组件的文件不完整，需要在组件管理里重新安装"));
            }
            let Some(rootfs) = env_value(env, "FEX_ROOTFS") else {
                return Err(invalid("FEX 缺少 x86 运行库，请在组件管理里安装 FEX RootFS"));
            };
            if host_of(rootfs).is_some_and(|host| !host.is_dir() && !host.is_file()) {
                return Err(invalid("FEX RootFS 组件的文件不完整，请在组件管理里重新安装"));
            }
        }
        X86Translator::Box64 => {
            let is = |guest: &str, want| host_of(guest).is_some_and(|host| {
                matches!(lunet_x86_runtime::elf_machine_of(&host), Ok(Some(found)) if found == want)
            });
            if !is(lunet_x86_runtime::BOX64_PATH, ElfMachine::Aarch64) {
                return Err(invalid("当前运行系统缺少可用的 Box64，请安装带 Box64 的运行系统，或在游戏设置中选择已安装的 FEX"));
            }
            let (lib, label) = match machine {
                ElfMachine::I386 => (lunet_x86_runtime::I386_LIB_DIR, "32 位"),
                _ => (lunet_x86_runtime::X86_64_LIB_DIR, "64 位"),
            };
            if !is(&format!("{lib}/libc.so.6"), machine) {
                return Err(LaunchFailure::new(LaunchError::ComponentsInvalid,
                    format!("Box64 运行系统缺少 {label} x86 运行库，请安装匹配的运行系统，或在游戏设置中选择 FEX")));
            }
            if !is(lunet_x86_runtime::X86_BASH, ElfMachine::X86_64) {
                return Err(invalid("Box64 运行系统缺少 x86 bash，无法启动游戏的子程序，请重新安装完整运行系统"));
            }
        }
    }
    Ok(())
}

/// Before spawning a Wine game, after [`LocalApp::check_wine_pe`]: the pinned injection must
/// carry DXVK (`LUNET_DXVK_DIR`) unless the game's configuration turned DXVK off, and an x86 Wine
/// launcher (`LUNET_WINE`) needs the selected FEX/Box64 runtime. `host_of` maps a
/// guest path into the bound tree or imported rootfs; a launcher it cannot map or read is left to the
/// guest. Without Wine nothing is checked here (`check_wine_pe` reports `wine_missing`). Both
/// refusals are `components_invalid`.
pub(crate) fn check_wine_runtime(
    env: &[(String, String)],
    dxvk_wanted: bool,
    host_of: impl Fn(&str) -> Option<std::path::PathBuf>,
) -> Result<(), LaunchFailure> {
    let Some(wine) = env_value(env, "LUNET_WINE") else {
        return Ok(());
    };
    if dxvk_wanted {
        let Some(dxvk) = env_value(env, "LUNET_DXVK_DIR") else {
            return Err(LaunchFailure::new(
                LaunchError::ComponentsInvalid,
                "Windows 游戏需要 DXVK 组件，还没有安装可用的版本（装好后会自动选用）",
            ));
        };
        if host_of(dxvk).is_some_and(|host| !host.is_dir()) {
            return Err(LaunchFailure::new(
                LaunchError::ComponentsInvalid,
                "DXVK 组件的文件不完整，需要在组件管理里重新安装",
            ));
        }
    }
    if let Some(host) = host_of(wine)
        && let WineImage::X86(machine) = inspect_wine_launcher(&host)
    {
        check_x86_runtime(&x86_translator(env), machine, env, host_of)?;
    }
    Ok(())
}
/// The host directory must exist as a real directory (a symlink could point outside the app).
pub(crate) fn check_host_dir(dir: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_dir() => Ok(()),
        Ok(_) => Err("导入目录不是普通目录".into()),
        Err(_) => Err("还没有导入这个游戏".into()),
    }
}

/// `/`-separated relative path without empty, `.` or `..` parts, NUL or backslash.
fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\0')
        && !path.contains('\\')
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
#[path = "library_bind.rs"]
pub(crate) mod library_bind;

#[cfg_attr(not(feature = "android-jni"), allow(dead_code))]
#[path = "title_shadow.rs"]
pub(crate) mod title_shadow;

#[cfg(test)]
#[path = "local_app_tests.rs"]
mod tests;
