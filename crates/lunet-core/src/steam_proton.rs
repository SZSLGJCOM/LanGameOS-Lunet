//! Steam Play defaults and explicit game choices, separate from the direct Wine slot.
mod mobile;
mod payload;

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use lunet_components::{extract, manifest::Catalog, session, store::Store, tier::GpuTier};
use lunet_pc_runtime::steam_library::compat_mapping::{
    self as mapping, ApplyOutcome, CompatIntent, CompatPaths, DEFAULT_PRIORITY, FsWriter,
    GameMapping, GameReplacement,
};
use serde_json::{Value, json};

const BUSY: &str = "请先结束正在运行的 Steam 会话，再更改兼容工具。";
const UNAVAILABLE: &str = "未找到所选兼容工具，请在组件管理中更新安装配置。";
const VALVE_TOOL: &str = "proton_11-arm64";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Overlay,
    Mobile,
}

impl Tool {
    fn request(scope: &str) -> Result<(Self, &str), String> {
        let (tool, op) = match scope.strip_prefix("mobile-") {
            Some(op) => (Self::Mobile, op),
            None => (Self::Overlay, scope),
        };
        match (tool, op) {
            (_, "status" | "route" | "install" | "enable" | "auto" | "setup")
            | (Self::Overlay, "resume" | "restore" | "pending") => Ok((tool, op)),
            _ => Err("未知的兼容工具操作".into()),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Overlay => payload::TOOL,
            Self::Mobile => mobile::TOOL,
        }
    }

    fn installed(self, steam: &Path, verify_files: bool) -> Result<bool, String> {
        match self {
            Self::Overlay => payload::tool_status(steam),
            Self::Mobile => mobile::status(steam, verify_files),
        }
    }

    fn dependencies(self, steam: &Path) -> Result<Vec<u32>, String> {
        match self {
            Self::Overlay => payload::dependencies(steam),
            Self::Mobile => payload::mobile_dependencies(steam),
        }
    }
}

/// Android UI and guest services run in different processes. Neither waits for the other.
pub(crate) fn lock(files: &Path) -> Result<File, String> {
    let guard = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(files.join("lunet-steam-compat.lock"))
        .map_err(|_| "无法锁定 Steam 兼容性设置")?;
    guard.try_lock().map_err(|_| BUSY)?;
    Ok(guard)
}

fn accessible_config(steam: &Path) -> Result<bool, String> {
    let dir = steam.join("config");
    for (path, directory) in [(&dir, true), (&dir.join("config.vdf"), false)] {
        match fs::symlink_metadata(path) {
            Ok(m)
                if if directory {
                    m.is_dir()
                } else {
                    m.is_file() && m.len() <= 16 << 20
                } => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            _ => return Err("Steam 配置文件不可用，已保留原文件。".into()),
        }
    }
    Ok(true)
}

/// Before the first sign-in Steam has no config yet. Give it a place to read
/// the default on that very first run, without replacing any player file.
pub(crate) fn prepare_config(steam: &Path) -> Result<(), String> {
    if accessible_config(steam)? {
        return Ok(());
    }
    let dir = steam.join("config");
    fs::create_dir_all(&dir).map_err(|_| "无法创建 Steam 配置目录")?;
    let mut config = File::create_new(dir.join("config.vdf")).map_err(|_| "无法创建 Steam 配置")?;
    config.write_all(br#""InstallConfigStore" { "Software" { "Valve" { "Steam" { } } } }"#)
        .map_err(|_| "无法写入 Steam 配置".into())
}

fn mapping_error(e: mapping::CompatError) -> String {
    match e {
        mapping::CompatError::SteamRunning => BUSY,
        _ => "无法检查或保存 Steam 兼容性设置，请退出 Steam 后重试。",
    }
    .to_owned()
}

/// Only opt into the tool's launch sequencing on a positive match. This is
/// separate from ownership: Steam may have edited or selected the tool itself.
pub(crate) fn launch_tool(files: &Path, steam: &Path, game: u32) -> Option<&'static str> {
    if steam != files.join("steam")
        || !fs::symlink_metadata(steam).is_ok_and(|m| m.is_dir())
        || !matches!(accessible_config(steam), Ok(true))
    {
        return None;
    }
    let paths = CompatPaths::new(steam, &files.join("guest/steam-compat"));
    let selected = mapping::effective_tool(&paths, game).ok()??;
    [payload::TOOL, mobile::TOOL].into_iter().find(|id| *id == selected)
}

fn selection(paths: &CompatPaths, game: u32, tool: Tool) -> Result<&'static str, String> {
    let [state, valve] = mapping::game_mappings(paths, game, [tool.id(), VALVE_TOOL]).map_err(mapping_error)?;
    Ok(match state {
        GameMapping::Missing => "missing",
        GameMapping::Selected => "selected",
        GameMapping::Managed => "managed",
        GameMapping::Other if valve == GameMapping::Managed => "setup",
        GameMapping::Other => "other",
        GameMapping::Changed => "changed",
    })
}

// Steam resolves the official Proton depot and its runtime when the game
// uses Valve's tool. A standalone install URI can be ignored at sign-in.
fn needs_valve_setup(state: &str, missing: &[u32]) -> bool {
    !missing.is_empty() && matches!(state, "missing" | "managed" | "selected" | "setup")
}

fn change(
    paths: &CompatPaths,
    game: u32,
    requested: Tool,
    mode: &str,
    running: &dyn Fn() -> bool,
) -> Result<Value, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if mode == "restore" {
        let states = mapping::game_mappings(paths, game, [payload::TOOL, mobile::TOOL, VALVE_TOOL])
            .map_err(mapping_error)?;
        // A pre-existing selection has no history here. Never clear an independent Steam choice.
        let restored = if states.contains(&GameMapping::Managed) || states.contains(&GameMapping::Changed) {
            let outcomes = mapping::restore(paths, Some(&[game]), now, running, &FsWriter).map_err(mapping_error)?;
            matches!(outcomes.as_slice(), [(_, mapping::RestoreOutcome::Restored | mapping::RestoreOutcome::Removed)])
        } else {
            false
        };
        return Ok(json!({"restored": restored}));
    }
    let (tool, policy) = match mode {
        "setup" => (VALVE_TOOL, GameReplacement::TemporaryFrom(requested.id())),
        "auto" => (requested.id(), GameReplacement::ManagedFrom(VALVE_TOOL)),
        "enable" => (requested.id(), GameReplacement::UserConfirmed),
        _ => return Err("未知的兼容工具操作".into()),
    };
    let choice = CompatIntent {
        app_id: game,
        tool: tool.into(),
        priority: DEFAULT_PRIORITY,
    };
    let outcome = mapping::apply_game_with_policy(paths, &choice, policy, now, running, &FsWriter)
        .map_err(mapping_error)?;
    Ok(json!({"selected": outcome != ApplyOutcome::UserChanged, "setup": tool == VALVE_TOOL}))
}

// Private test builds may supply this exact locally reviewed artifact without changing a
// user's existing catalog. Product distribution goes through the normal component store.
const LOCAL_SHA: &str = "5d672fb5b178c3026eb714cb9e0735ab0add20e1b98129629757a5db1955f5a5";

fn local_tree(files: &Path) -> Result<std::path::PathBuf, String> {
    let local = files.join("guest/proton-lunet-arm64.tar.zst");
    if !local.is_file() {
        return Err(UNAVAILABLE.into());
    }
    let tree = files.join("components/proton-local").join(LOCAL_SHA);
    fs::create_dir_all(tree.parent().unwrap()).map_err(|_| "无法创建兼容工具缓存")?;
    extract::unpack(&local, LOCAL_SHA, &tree, &|| false).map_err(|e| e.to_string())?;
    Ok(tree)
}

/// Steam may start a game from its own library after the initial login.
pub(crate) struct SteamPlay {
    pub default_tool: &'static str,
    pub bridge: Option<[(String, String); 3]>,
    version: String,
}

impl SteamPlay {
    /// Keep readiness probes cheap. Verify the APK's DLL pair once when
    /// building the actual session, after Steam has supplied its bridge.
    pub(crate) fn mobile_binds(self, files: &Path) -> std::io::Result<Option<Vec<(String, String)>>> {
        let Some(bridge) = self.bridge else { return Ok(None) };
        let mut binds = Vec::from(bridge);
        binds.extend(mobile::d3d9_binds(files, &self.version)?);
        Ok(Some(binds))
    }
}

pub(crate) fn steam_play(files: &Path, steam: &Path) -> Option<SteamPlay> {
    if steam != files.join("steam") {
        return None;
    }
    let version = mobile::installed_version(steam, false).ok()??;
    let bridge = payload::mobile_bridge(steam).ok()?;
    Some(SteamPlay {
        default_tool: if bridge.is_some() { mobile::TOOL } else { VALVE_TOOL },
        bridge,
        version,
    })
}

/// Keep existing Mobile installations on the same per-launch policy as a new
/// install. The signed tool and each game's prefix stay untouched on disk.
pub(crate) fn mobile_scripts(runtime: &Path) -> std::io::Result<Vec<(String, String)>> {
    use mapping::ConfigWriter;

    const LAUNCHER: &str = include_str!("../../../apps/lunet/tools/x86-runtime-build/proton/launcher.sh");
    const BOOTSTRAP: &str = include_str!("../../../apps/lunet/tools/x86-runtime-build/proton/lunet_bootstrap.py");
    let mut binds = Vec::with_capacity(2);
    for (name, script) in [("lunet-proton", LAUNCHER), ("lunet_bootstrap.py", BOOTSTRAP)] {
        let path = runtime.join(name);
        if payload::read_text(&path, script.len() as u64).as_deref() != Some(script) {
            FsWriter.write_atomic(&path, script.as_bytes())?;
        }
        #[cfg(unix)]
        if name == "lunet-proton" {
            use std::os::unix::fs::PermissionsExt;
            let file = File::open(&path)?;
            if file.metadata()?.permissions().mode() & 0o100 == 0 {
                file.set_permissions(fs::Permissions::from_mode(0o700))?;
            }
        }
        binds.push((path.to_string_lossy().into_owned(), format!("compatibilitytools.d/{}/{name}", mobile::TOOL)));
    }
    Ok(binds)
}

/// Bind the updated driver and launcher only inside the guest. The Steam
/// directory contains user-managed links and must survive APK updates intact.
pub(crate) fn tool_overlay(files: &Path, steam: &Path) -> Option<[(String, String); 2]> {
    let tree = files.join("components/proton-local").join(LOCAL_SHA);
    if steam != files.join("steam") || !tree.is_dir() || !payload::previous_tool(steam) {
        return None;
    }
    payload::tool_overlay(&tree)
}

fn install(
    store: &Store,
    steam: &Path,
    tool: Tool,
    catalog: Option<Catalog>,
    tier: GpuTier,
) -> Result<(), String> {
    let fail = |e: lunet_components::ComponentError| e.to_string();
    let pin = catalog
        .as_ref()
        .map(|c| store.steam_proton_named(c, tier, tool.id()))
        .transpose()
        .map_err(fail)?
        .flatten();
    let files = store.root().parent().ok_or(UNAVAILABLE)?;
    if tool == Tool::Mobile {
        let archive = pin.map(|p| p.payload)
            .unwrap_or_else(|| files.join("guest").join(format!("{}.tar.zst", tool.id())));
        if !archive.is_file() {
            return Err(UNAVAILABLE.into());
        }
        return mobile::install(steam, &archive);
    }
    if let Some(pin) = pin {
        extract::unpack(&pin.payload, &pin.sha256, &pin.tree, &|| false).map_err(fail)?;
        session::verify_entry(&pin).map_err(fail)?;
        return payload::install(steam, &pin.tree);
    }
    let tree = local_tree(files)?;
    payload::install(steam, &tree)
}

/// A Steam Play session started without the official bridge. Steam installs the
/// depots on Play, but the guest mounts are fixed until the next session.
fn can_resume(files: &Path, steam: &Path, paths: &CompatPaths, game: u32) -> Result<bool, String> {
    Ok(accessible_config(steam)?
        && mapping::inherits_managed_default(paths, game, VALVE_TOOL).map_err(mapping_error)?
        && lunet_components::library::installed_game(steam, u64::from(game)).is_some()
        && steam_play(files, steam).is_some_and(|plan| plan.default_tool == mobile::TOOL && plan.bridge.is_some()))
}

pub(crate) fn handle(
    store: &Store,
    dir: &str,
    game: Option<&str>,
    mode: &str,
    catalog: impl FnOnce() -> Result<Option<Catalog>, String>,
    tier: impl FnOnce() -> GpuTier,
) -> Result<Value, String> {
    let (tool, mode) = Tool::request(mode)?;
    let files = store.root().parent().ok_or("缺少应用数据目录")?;
    let steam = Path::new(dir);
    // Wine needs executable files and symlinks. Android shared storage supports neither.
    if !files.is_absolute()
        || steam != files.join("steam")
        || !fs::symlink_metadata(steam).is_ok_and(|m| m.is_dir())
    {
        return Err("Lunet Proton 需要应用内部的 Steam 库，请先打开 Steam。".into());
    }
    let game = game
        .map(|id| {
            id.parse::<u32>()
                .ok()
                .filter(|&n| n != 0 && n.to_string() == id)
                .ok_or("无效的 Steam 游戏 ID")
        })
        .transpose()?;
    let paths = CompatPaths::new(steam, &files.join("guest/steam-compat"));
    if mode == "pending" {
        let id = game.ok_or("缺少 Steam 游戏 ID")?;
        let pending = accessible_config(steam)?
            && mapping::has_managed_game(&paths, id, VALVE_TOOL).map_err(mapping_error)?;
        return Ok(json!({"pending": pending}));
    }
    if mode == "resume" {
        let id = game.ok_or("缺少 Steam 游戏 ID")?;
        return Ok(json!({"ready": can_resume(files, steam, &paths, id)?}));
    }
    if matches!(mode, "status" | "route") {
        let configured = accessible_config(steam)?;
        let state = game
            .filter(|_| configured)
            .map(|g| selection(&paths, g, tool))
            .transpose()?;
        if mode == "route" && matches!(state, Some("other" | "changed")) {
            // A later user choice must keep working even if our optional payload is now stale.
            return Ok(json!({"mapping": state, "configured": configured,
                "installed": false, "missing": [], "setup": false}));
        }
        let missing = tool.dependencies(steam)?;
        let setup = mode == "route" && state.is_some_and(|s| needs_valve_setup(s, &missing));
        return Ok(json!({"mapping": state, "configured": configured,
            "installed": tool.installed(steam, game.is_none())?, "missing": missing, "setup": setup}));
    }
    let _guard = lock(files)?;
    let running = || {
        mapping::steam_pid_running(
            &files.join("guest/rootfs-steamos/home/lunet/.steam/steam.pid"),
            Path::new("/proc"),
        )
    };
    if running() {
        return Err(BUSY.into());
    }
    if mode == "install" {
        if !tool.installed(steam, true)? {
            install(store, steam, tool, catalog()?, tier())?;
        }
        return Ok(json!({"installed": tool.installed(steam, false)?}));
    }
    let game = game.ok_or("缺少 Steam 游戏 ID")?;
    if !accessible_config(steam)? {
        return Err("请先启动 Steam 并登录一次。".into());
    }
    if mode == "restore" {
        return change(&paths, game, tool, mode, &running);
    }
    if !tool.installed(steam, true)? {
        return Err(UNAVAILABLE.into());
    }
    if tool == Tool::Overlay && fs::read_to_string(files.join("guest/.proton-lunet-arm64.sha256"))
        .is_ok_and(|s| s.trim() == LOCAL_SHA)
        && payload::previous_tool(steam)
    {
        let tree = local_tree(files)?;
        payload::tool_overlay(&tree).ok_or("Lunet Proton 更新校验失败，已保留原工具")?;
    }
    let missing = tool.dependencies(steam)?;
    let setup = mode != "enable"
        && !missing.is_empty()
        && needs_valve_setup(selection(&paths, game, tool)?, &missing);
    // An installation can change while the confirmation sheet is open.
    // Never introduce a temporary selection without the user's approval.
    if setup && mode != "setup" {
        return Err("Steam 运行组件状态已变化，请重新启动游戏。".into());
    }
    let operation = if mode == "setup" && !setup {
        "auto"
    } else {
        mode
    };
    let mut response = change(&paths, game, tool, operation, &running)?;
    response["missing"] = json!(missing);
    Ok(response)
}

#[cfg(test)]
mod tests;
