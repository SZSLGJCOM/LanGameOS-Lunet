//! Component-store side of a `linuxGuest` launch: pins the active components for the session
//! and turns them into the rootfs import source plus PRoot binds/env. Host-testable; the
//! Android worker (`android_guest_session`) unpacks what [`prepare_for_title`] lists and starts PRoot.
//!
//! The pinned rootfs is imported into a content-addressed tree, so a rootfs
//! upgrade lands in a new directory and never touches a running session's tree. Each session
//! type boots its own rootfs variant ([`GuestProfile`]).
//!
//! The Wine prefix of the session type is bound at `/opt/lunet/prefix` (`WINEPREFIX`) and gets
//! the pinned DXVK / VKD3D-Proton DLLs ([`sync_prefix`]). x86 Wine and Linux programs use the
//! pinned FEX, or the rootfs's Box64 when no FEX is pinned ([`x86_translator`]). The snapshot
//! respects the game's explicit choice. Native ARM64 Steam and Wine are never wrapped.
//!
//! With FEX pinned, a FEX `Config.json` (RootFS from the `fexRootfs` component, preset options)
//! is written per session type or game and bound at `/opt/lunet/fex-config`
//! (`FEX_APP_CONFIG_LOCATION`).
//!
//! A launch for one game (`components.game`) applies that game's [`GameConfig`] from the store:
//! its component pins, translator choice and preset, DXVK/VKD3D switches, own prefix and env.

use std::path::{Path, PathBuf};

use std::cell::Cell;

use lunet_components::ComponentError;
use lunet_components::extract::Progress;
use lunet_components::fex_config::{fex_config_dir, write_config};
use lunet_components::game_config::{GameConfig, Translator, TranslatorChoice, session_prefix_dir};
use lunet_components::guest_scripts::write_wine_shim;
use lunet_components::manifest::{Catalog, ComponentManifest, Slot};
use lunet_components::session::{
    GuestProfile, Pinned, SessionSnapshot, guest_injection, prepare_guest_caches,
};
use lunet_components::store::Store;
use lunet_components::tier::GpuTier;
use lunet_components::wine_fonts::{self, FontSync, TargetFonts};
use lunet_components::wine_prefix::{self, DllSync, GUEST_PREFIX_DIR};
use lunet_pc_runtime::perf_governor::{
    parse_meminfo_total_mib, recommended_mali_panvk_d3d12_vram_budget_mib,
    recommended_vk_bridge_vram_budget_mib,
};
use serde::Deserialize;

use crate::components_api::STORE_LOCK;

mod tuning;

/// Store-relative host directory of the generated guest scripts.
const WINE_SCRIPT_DIR: &str = "guest-bin";

/// Session status after a cancelled component unpack (nothing of it is left on disk).
pub(crate) const UNPACK_CANCELLED: &str = "component unpack cancelled";

/// `unpacking <id> <version> <done>/<total> <percent>%` when the whole percent changed since
/// `last` (so a large archive does not flood the status channel), else `None`. An empty
/// archive counts as 100 %.
pub(crate) fn unpack_status(
    id: &str,
    version: &str,
    p: Progress,
    last: &Cell<Option<usize>>,
) -> Option<String> {
    let percent = p
        .done
        .min(p.total)
        .saturating_mul(100)
        .checked_div(p.total)
        .unwrap_or(100);
    if last.replace(Some(percent)) == Some(percent) {
        return None;
    }
    Some(format!(
        "unpacking {id} {version} {}/{} {percent}%",
        p.done, p.total
    ))
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EpicSession {
    Launcher,
    Game,
}

/// `components` object of a `linuxGuest` launch spec.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GuestComponents {
    /// Component store root (`files/components`).
    pub(crate) root: String,
    /// Catalog JSON text as configured in `files/components/catalog.json`.
    pub(crate) catalog: String,
    /// Device ABI the catalog is validated against.
    pub(crate) abi: String,
    /// Game whose per-game configuration applies (none: store defaults only).
    #[serde(default)]
    pub(crate) game: Option<String>,
    /// Epic's Wine client needs the full guest userspace but owns its local Windows prefix.
    #[serde(default)]
    pub(crate) epic_client: Option<EpicSession>,
    /// Debug builds only: GPU tier used instead of the detected one (emulator testing).
    #[serde(default)]
    pub(crate) dev_tier: Option<String>,
    /// App-measured free bytes of the store's filesystem; the desktop launch gate refuses an
    /// import that does not fit ([`desktop::launch_gate`]). Unchecked when absent.
    #[serde(default)]
    pub(crate) free_bytes: Option<u64>,
    /// OS and installed APK revision from Android, used only for Steam direct-launch history.
    #[serde(default)]
    pub(crate) direct_runtime: Option<String>,
}

/// What a session launches with, all taken from one pinned snapshot.
#[derive(Debug)]
pub(crate) struct PreparedGuest {
    /// Pinned rootfs payload (verified tar.zst) and its digest.
    pub(crate) rootfs_payload: PathBuf,
    pub(crate) rootfs_sha256: String,
    /// Import destination, used as the PRoot guest root.
    pub(crate) rootfs_dir: String,
    /// Non-rootfs components to unpack before launch.
    pub(crate) unpack: Vec<Pinned>,
    pub(crate) binds: Vec<(String, String)>,
    pub(crate) env: Vec<(String, String)>,
    /// The pinned snapshot everything above was derived from.
    pub(crate) snapshot: SessionSnapshot,
    /// Host directory of this session's Wine prefix (shared or the game's own).
    pub(crate) prefix: PathBuf,
    /// The game's configuration (defaults when it has no stored overrides).
    pub(crate) game: Option<GameConfig>,
}

/// Use the same installed digest and GPU policy as a session would pin.
fn installed_system<'a>(
    store: &Store,
    catalog: &'a Catalog,
    tier: GpuTier,
    slot: Slot,
) -> Result<Option<&'a ComponentManifest>, String> {
    let state = store.state().map_err(|e| e.to_string())?;
    lunet_components::store::resolve(catalog, &state, tier)
        .into_iter()
        .find(|s| s.slot == slot)
        .and_then(|s| s.active)
        .map(|id| catalog.get(&id).map_err(|e| e.to_string()))
        .transpose()
}

/// Older Steam images may lack the input helpers. Ignore unpacking or stale trees.
pub(crate) fn input_base_tree(
    spec: &GuestComponents,
    tier: GpuTier,
) -> Result<Option<PathBuf>, String> {
    let catalog = Catalog::parse(&spec.catalog, &spec.abi).map_err(|e| e.to_string())?;
    let _serial = STORE_LOCK.lock().map_err(|_| "组件库锁异常".to_owned())?;
    let store = Store::open(&spec.root).map_err(|e| e.to_string())?;
    let Some(base) = installed_system(&store, &catalog, tier, Slot::Rootfs)? else {
        return Ok(None);
    };
    let tree = store.tree_path(&base.id, &base.sha256);
    Ok(
        (desktop::tree_state(&tree, &base.sha256) == lunet_components::desktop::Tree::Present)
            .then_some(tree),
    )
}

/// Pins the effective components for `session` and builds the launch parameters. Errors are
/// user-facing: missing required components, unsuited GPU, unconfigured catalog.
pub(crate) fn prepare_for_title(
    spec: &GuestComponents,
    tier: GpuTier,
    profile: GuestProfile,
    session: &str,
    windows_install: Option<(&Path, Option<&str>)>,
) -> Result<PreparedGuest, String> {
    let catalog = Catalog::parse(&spec.catalog, &spec.abi).map_err(|e| e.to_string())?;
    let _serial = STORE_LOCK.lock().map_err(|_| "组件库锁异常".to_owned())?;
    let store = Store::open(PathBuf::from(&spec.root)).map_err(|e| e.to_string())?;
    store.recover().map_err(|e| e.to_string())?;
    let game = match &spec.game {
        Some(id) => Some((
            id.as_str(),
            store
                .game_config(profile, id)
                .map_err(|e| e.to_string())?
                .or_else(|| {
                    let (path, steam_app_id) = windows_install?;
                    lunet_components::game_presets::installed_config(steam_app_id, path, tier)
                })
                .unwrap_or_default(),
        )),
        None => None,
    };
    let game_ref = game.as_ref().map(|(id, config)| (*id, config));
    // m1 lacks winewayland's libxkbcommon and libxkbregistry, fonts and TLS libraries.
    // Pin the complete rootfs with its real slot and lease. The settings, Wine prefix and
    // caches still belong to the local title, never to a Steam account or Steam prefix.
    let component_profile = if spec.epic_client.is_some() {
        if profile != GuestProfile::Vkcube {
            return Err("Epic 启动器需要本机 Windows 会话".into());
        }
        if game_ref.is_some_and(|(_, c)| c.components.contains_key(&profile.rootfs_slot())) {
            profile // Preserve an explicitly pinned custom Windows system.
        } else {
            GuestProfile::Steam
        }
    } else {
        profile
    };
    let snapshot = store
        .pin_session_for(&catalog, tier, component_profile, session, game_ref)
        .map_err(|e| e.to_string())?;
    let injection = guest_injection(&snapshot).map_err(|e| e.to_string())?;
    let rootfs = snapshot.rootfs().map_err(|e| e.to_string())?.clone();
    let unpack = snapshot
        .components
        .iter()
        .filter(|c| !c.slot.is_rootfs())
        .cloned()
        .collect();
    let prefix = session_prefix_dir(Path::new(&spec.root), profile, game_ref);
    let mut binds = injection.binds;
    let mut env = injection.env;
    binds.push((
        prefix.to_string_lossy().into_owned(),
        GUEST_PREFIX_DIR.to_owned(),
    ));
    env.push(("WINEPREFIX".to_owned(), GUEST_PREFIX_DIR.to_owned()));
    // Persistent Mesa / DXVK / VKD3D / FEX caches bound under /opt/lunet/cache.
    let caches = prepare_guest_caches(Path::new(&spec.root), profile, spec.game.as_deref())
        .map_err(|e| format!("缓存目录：{e}"))?;
    binds.extend(caches.binds);
    merge_env(&mut env, caches.env);
    // One plan for x86 children, including Wine launched later from native Steam. The client
    // itself stays native. Preserve an explicit FEX even when its component is missing: the
    // actual x86 launch must explain that dependency rather than silently selecting Box64.
    let preference = game.as_ref().map(|(_, config)| config.translator);
    if let Some(name) = match preference {
        Some(TranslatorChoice::Box64) => Some("box64"),
        Some(TranslatorChoice::Fex) => Some("fex"),
        _ => None,
    } {
        env.push((X86_TRANSLATOR_ENV.to_owned(), name.to_owned()));
    }
    let arm64ec_wine = snapshot
        .get(lunet_components::manifest::Slot::Wine)
        .is_some_and(wine_prefix::wine_tree_is_arm64ec);
    let translator = if arm64ec_wine && preference != Some(TranslatorChoice::Box64) {
        // ARM64EC / WoW64 Wine runs natively on AArch64 and loads FEX in-process via
        // libarm64ecfex.dll / libwow64fex.dll: keep FEX_* tuning and never inject BOX64_*.
        match x86_translator(&env) {
            X86Translator::Box64 => X86Translator::Fex {
                interpreter: String::new(),
            },
            other => other,
        }
    } else {
        x86_translator(&env)
    };
    apply_x86_environment(&mut env, &translator);
    merge_env(
        &mut env,
        game_env_for_tier(game.as_ref().map(|(_, c)| c), Some(&translator), tier),
    );
    let host_freqs = read_host_cpu_max_freqs();
    let host_ram_mib = read_host_total_ram_mib();
    tuning::apply(
        &mut env,
        tier,
        &translator,
        game.as_ref().map(|(_, c)| c),
        &host_freqs,
        host_ram_mib,
        |path| std::fs::File::open(path).is_ok(),
    );
    if spec.epic_client == Some(EpicSession::Launcher) {
        env.push(("LUNET_EPIC_LAUNCHER".into(), "1".into()));
    }
    // FEX reads the same effective options from Config.json. Box64 gets neither FEX config nor
    // FEX variables, and its preset is carried into the guest instead of being silently lost.
    let fex_dir = fex_config_dir(Path::new(&spec.root), profile, spec.game.as_deref());
    if let Some((bind, var)) =
        write_config(&fex_dir, &snapshot, &env).map_err(|e| format!("FEX 配置：{e}"))?
    {
        binds.push(bind);
        env.push(var);
    }
    // A pinned Wine / Proton gets the `lunet-wine` script that reads LUNET_WINE(_DIR).
    if env.iter().any(|(key, _)| key == "LUNET_WINE") {
        let (bind, var) = write_wine_shim(&Path::new(&spec.root).join(WINE_SCRIPT_DIR))
            .map_err(|e| format!("Wine 启动脚本：{e}"))?;
        binds.push(bind);
        env.push(var);
    }
    Ok(PreparedGuest {
        rootfs_payload: rootfs.payload,
        rootfs_sha256: rootfs.sha256,
        rootfs_dir: rootfs.tree.to_string_lossy().into_owned(),
        unpack,
        binds,
        env,
        snapshot,
        prefix,
        game: game.map(|(_, config)| config),
    })
}

/// Place the pinned DXVK / VKD3D-Proton DLLs into the session's Wine prefix (after the trees
/// are unpacked) and ensure `winebus.sys` is configured for Lunet's virtual evdev gamepads.
/// Idempotent; a failure leaves the prefix with its own files. The CJK font replacements are a
/// separate best-effort step ([`sync_prefix_fonts`]).
pub(crate) fn sync_prefix(prepared: &PreparedGuest) -> Result<DllSync, String> {
    let synced = wine_prefix::sync_dlls(&prepared.prefix, &prepared.snapshot)
        .map_err(|e| format!("Wine 前缀：{e}"))?;
    let _ = wine_prefix::prepare_winebus(&prepared.prefix);
    let _ = wine_prefix::prepare_wow64_fex(&prepared.prefix, &prepared.snapshot);
    Ok(synced)
}

/// What [`sync_prefix_fonts`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PrefixFonts {
    /// The session pins no Wine (no `LUNET_WINE` in its env): the prefix is not touched.
    NoWine,
    Synced(FontSync),
    /// Short reason without paths (`io:<ErrorKind>`, `record_invalid` or `other`); the caller
    /// records it as the `wine_fonts_sync_failed` diagnostics event.
    Failed(String),
}

/// CJK font-name replacements in the session's Wine prefix ([`wine_fonts`]): once per prefix,
/// host-side while no Wine runs, so later launches pay nothing. Only for a session whose
/// prepared env pins a Wine (`LUNET_WINE`; the prepared env, never the process env). Best
/// effort: a failure only costs CJK glyphs, never the launch, and the next session tries again.
pub(crate) fn sync_prefix_fonts(prepared: &PreparedGuest) -> PrefixFonts {
    if !prepared.env.iter().any(|(key, _)| key == WINE_ENV) {
        return PrefixFonts::NoWine;
    }
    let android: Vec<&Path> = wine_fonts::ANDROID_FONT_DIRS
        .iter()
        .map(Path::new)
        .collect();
    let fonts = TargetFonts::probe(Path::new(&prepared.rootfs_dir), &android);
    match wine_fonts::sync_replacements(&prepared.prefix, fonts) {
        Ok(done) => PrefixFonts::Synced(done),
        Err(e) => PrefixFonts::Failed(font_failure_reason(&e)),
    }
}

/// [`PrefixFonts::Failed`] reason: the error class only, so no path or message text leaks.
fn font_failure_reason(e: &ComponentError) -> String {
    match e {
        ComponentError::Io(io) => format!("io:{:?}", io.kind()),
        ComponentError::InvalidManifest(_) => "record_invalid".to_owned(),
        _ => "other".to_owned(),
    }
}

/// Env key the guest scripts read to know which translator runs the x86 client.
pub(crate) const X86_TRANSLATOR_ENV: &str = "LUNET_X86_TRANSLATOR";
/// Env key of the pinned x86 emulator executable (set by the component injection).
const X86_EMULATOR_ENV: &str = "LUNET_X86_EMULATOR";
/// Launcher of the pinned Wine / Proton build inside the guest.
const WINE_ENV: &str = "LUNET_WINE";

/// Which translator runs x86 children of a session, never the native Steam client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum X86Translator {
    /// box64 from the Steam rootfs variant (no x86Emulator component pinned).
    Box64,
    /// The pinned FEX executable (guest path).
    Fex { interpreter: String },
}

impl X86Translator {
    pub(crate) fn interpreter(&self) -> &str {
        match self {
            Self::Box64 => lunet_x86_runtime::BOX64_PATH,
            Self::Fex { interpreter } => interpreter,
        }
    }
}

/// The explicit plan wins over an emulator present in the environment. Without a plan, a
/// pinned FEX is selected; otherwise the rootfs's Box64. Actual x86 launches check the runner
/// and their architecture's libraries before starting. An explicit FEX never falls back.
pub(crate) fn x86_translator(env: &[(String, String)]) -> X86Translator {
    let value = |key: &str| env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    if value(X86_TRANSLATOR_ENV) == Some("box64") {
        return X86Translator::Box64;
    }
    let fex = value(X86_EMULATOR_ENV).filter(|v| v.starts_with('/')).map(str::to_owned);
    match fex {
        Some(interpreter) => X86Translator::Fex { interpreter },
        None if value(X86_TRANSLATOR_ENV) == Some("fex") => X86Translator::Fex { interpreter: String::new() },
        None => X86Translator::Box64,
    }
}

/// Child-runtime environment, independent of the native client's argv. Box64 uses the same
/// layout as `lunet-x86-runtime`; the per-game preset is merged after these defaults.
pub(crate) fn apply_x86_environment(env: &mut Vec<(String, String)>, translator: &X86Translator) {
    let name = match translator {
        X86Translator::Box64 => {
            env.retain(|(k, _)| !k.starts_with("FEX_") && k != X86_EMULATOR_ENV);
            let runtime = lunet_x86_runtime::Box64Launch {
                program: Vec::new(),
                log: lunet_x86_runtime::Box64Log::Minimal,
            };
            merge_env(env, runtime.env());
            "box64"
        }
        X86Translator::Fex { .. } => {
            env.retain(|(k, _)| !k.starts_with("BOX64_"));
            "fex"
        }
    };
    merge_env(env, vec![(X86_TRANSLATOR_ENV.to_owned(), name.to_owned())]);
}

/// Select only the active translator's preset and the device's driver overrides.
pub(crate) fn game_env_for_tier(
    game: Option<&GameConfig>,
    translator: Option<&X86Translator>,
    tier: GpuTier,
) -> Vec<(String, String)> {
    let Some(config) = game else {
        return Vec::new();
    };
    config.env_for_tier(
        translator.map(|t| match t {
            X86Translator::Box64 => Translator::Box64,
            X86Translator::Fex { .. } => Translator::Fex,
        }),
        tier,
    )
}

/// Append `extra`, replacing earlier entries with the same key (the guest sees one value).
pub(crate) fn merge_env(env: &mut Vec<(String, String)>, extra: Vec<(String, String)>) {
    env.retain(|(k, _)| !extra.iter().any(|(e, _)| e == k));
    env.extend(extra);
}

/// Insert `(key, value)` only when `key` is not already present in `env`.
fn insert_env_if_absent(env: &mut Vec<(String, String)>, key: &str, value: impl Into<String>) {
    if !env.iter().any(|(k, _)| k == key) {
        env.push((key.to_owned(), value.into()));
    }
}

/// Read `(cpu_index, cpuinfo_max_freq_khz)` from Linux cpufreq sysfs (empty on non-Linux hosts).
fn read_host_cpu_max_freqs() -> Vec<(u32, u64)> {
    let mut pairs = Vec::new();
    for cpu in 0..32u32 {
        let path = format!("/sys/devices/system/cpu/cpu{cpu}/cpufreq/cpuinfo_max_freq");
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(khz) = text.trim().parse::<u64>()
            && khz > 0
        {
            pairs.push((cpu, khz));
        }
    }
    pairs
}

/// Read total physical RAM (MiB) from `/proc/meminfo` (`None` on non-Linux hosts).
#[cfg_attr(not(any(test, feature = "android-jni")), allow(dead_code))]
pub(crate) fn read_host_total_ram_mib() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_meminfo_total_mib(&text)
}

/// A launch with a known game. Merely having VKD3D installed does not mean this session uses it.
pub(crate) enum DxgiTarget<'a> {
    Wine(&'a crate::local_app::LocalApp),
    Steam { root: &'a Path, app_id: &'a str },
}

impl DxgiTarget<'_> {
    fn uses_d3d12(&self) -> bool {
        use lunet_components::d3d12_detect::{dir_has_d3d12_exe, pe_imports_d3d12};
        match self {
            Self::Wine(app) => {
                // A multi-API executable can import D3D12 even when launched with -dx11.
                let mut force_d3d12 = false;
                for arg in &app.args {
                    match arg.to_ascii_lowercase().as_str() {
                        "-dx11" | "-d3d11" | "-force-d3d11" | "-vulkan" | "-opengl" => return false,
                        "-dx12" | "-d3d12" | "-force-d3d12" => force_d3d12 = true,
                        _ => {}
                    }
                }
                force_d3d12 || pe_imports_d3d12(Path::new(&app.host_exe()))
            }
            // Resolve only the requested title. A different game in the library must not
            // change this session's budget, and opening Steam itself has no game target.
            Self::Steam { root, app_id } => crate::play_session::steam_app_id(app_id)
                .ok()
                .and_then(|id| lunet_components::library::installed_game(root, id))
                .is_some_and(|(dir, _)| dir_has_d3d12_exe(&dir)),
        }
    }
}

/// Called after selecting native PanVK and applying overrides. A custom DXGI budget
/// does not change which sessions need D3D12 device-loss handling.
pub(crate) fn apply_native_panvk_dxgi_budget(
    env: &mut Vec<(String, String)>,
    tier: GpuTier,
    target: DxgiTarget<'_>,
    user_explicit_dxvk_config: bool,
    total_ram_mib: u64,
) -> bool {
    let value = |key: &str| env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    if tier != GpuTier::Mali
        || value("LUNET_VK_BRIDGE") == Some("1")
        || value("LUNET_UE_FORCE_DX11") == Some("1")
        || value("LUNET_DXVK_DIR").is_none_or(str::is_empty)
        || value("LUNET_VKD3D_DIR").is_none_or(str::is_empty)
        || !target.uses_d3d12()
    {
        return false;
    }
    tighten_dxvk_vram_for_mali_panvk(env, total_ram_mib, user_explicit_dxvk_config);
    // Nightreign's initial compute workload leaves ~200 MiB of WLS buffers in
    // recently reset pools on the K50 Pro. Avoid forcing allocation churn on
    // other titles, the Steam UI, or sessions with command pool trimming disabled.
    if let DxgiTarget::Wine(app) = target
        && app.root == crate::local_app::LocalRoot::SteamLibrary
        && app.game_id == "2622380"
        && (2048..=12288).contains(&total_ram_mib)
        && !env.iter().any(|(key, value)| {
            matches!(key.as_str(), "PANVK_CMD_POOL_TRIM" | "PANVK_CMD_POOL_AUTOTRIM") && value == "0"
        })
    {
        insert_env_if_absent(env, "LUNET_VK_RELEASE_COMMAND_POOLS", "1");
    }
    true
}

/// Tighten auto-generated `DXVK_CONFIG` VRAM caps when Mali VendorBridge (`LUNET_VK_BRIDGE=1`) is
/// active so BC1-BC7 -> RGBA8 decompression does not exhaust host RAM and trip Android `lmkd`.
#[cfg_attr(not(any(test, feature = "android-jni")), allow(dead_code))]
pub(crate) fn tighten_dxvk_vram_for_vk_bridge(
    env: &mut Vec<(String, String)>,
    total_ram_mib: u64,
    user_explicit_dxvk_config: bool,
) {
    if let Some((dev_mib, shared_mib)) = recommended_vk_bridge_vram_budget_mib(total_ram_mib) {
        tighten_dxvk_vram_caps(env, dev_mib, shared_mib, user_explicit_dxvk_config);
    }
}

/// Tighten auto-generated `DXVK_CONFIG` VRAM caps when native Mali PanVK D3D12 is active.
#[cfg_attr(not(any(test, feature = "android-jni")), allow(dead_code))]
pub(crate) fn tighten_dxvk_vram_for_mali_panvk(
    env: &mut Vec<(String, String)>,
    total_ram_mib: u64,
    user_explicit_dxvk_config: bool,
) {
    if let Some((dev_mib, shared_mib)) = recommended_mali_panvk_d3d12_vram_budget_mib(total_ram_mib)
    {
        tighten_dxvk_vram_caps(env, dev_mib, shared_mib, user_explicit_dxvk_config);
    }
}

fn tighten_dxvk_vram_caps(
    env: &mut Vec<(String, String)>,
    dev_mib: u64,
    shared_mib: u64,
    user_explicit_dxvk_config: bool,
) {
    if user_explicit_dxvk_config {
        return;
    }
    let existing = env
        .iter()
        .rev()
        .find(|(k, _)| k == "DXVK_CONFIG")
        .map(|(_, v)| v.as_str());

    let mut pairs: Vec<String> = Vec::new();
    let mut saw_dev = false;
    let mut saw_shared = false;
    let mut saw_d3d9 = false;
    if let Some(raw) = existing {
        for item in raw.split(';') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                pairs.push(trimmed.to_owned());
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            let cap = match key {
                "dxgi.maxDeviceMemory" => {
                    saw_dev = true;
                    Some(dev_mib)
                }
                "d3d9.maxAvailableMemory" => {
                    saw_d3d9 = true;
                    Some(dev_mib)
                }
                "dxgi.maxSharedMemory" => {
                    saw_shared = true;
                    Some(shared_mib)
                }
                _ => None,
            };
            if let Some(limit) = cap {
                let effective = val
                    .parse::<u64>()
                    .map(|cur| cur.min(limit))
                    .unwrap_or(limit);
                pairs.push(format!("{key} = {effective}"));
            } else {
                pairs.push(format!("{key} = {val}"));
            }
        }
    }
    if !saw_dev {
        pairs.push(format!("dxgi.maxDeviceMemory = {dev_mib}"));
    }
    if !saw_shared {
        pairs.push(format!("dxgi.maxSharedMemory = {shared_mib}"));
    }
    if !saw_d3d9 {
        pairs.push(format!("d3d9.maxAvailableMemory = {dev_mib}"));
    }
    let updated = pairs.join("; ");
    if let Some(pos) = env.iter().rposition(|(k, _)| k == "DXVK_CONFIG") {
        env[pos].1 = updated;
    } else {
        env.push(("DXVK_CONFIG".to_owned(), updated));
    }
}

/// Pinned Wine launcher (`LUNET_WINE`) of the injection, when one is pinned: the Steam
/// session then installs the `lunet-wine` compatibility tool so Steam can run Windows games
/// through it.
pub(crate) fn pinned_wine(env: &[(String, String)]) -> Option<&str> {
    env.iter()
        .rev()
        .find(|(k, v)| k == WINE_ENV && v.starts_with('/'))
        .map(|(_, v)| v.as_str())
}

/// Install the Steam compatibility tool into the host Steam directory when Wine is pinned;
/// returns whether it was installed.
pub(crate) fn install_steam_compat(
    env: &[(String, String)],
    host_steam_dir: &Path,
) -> Result<bool, String> {
    if pinned_wine(env).is_none() {
        return Ok(false);
    }
    lunet_components::steam_compat::install(host_steam_dir)
        .map_err(|e| format!("steam compat tool: {e}"))?;
    // Steam resolves Windows Auto-Cloud roots before it invokes the selected tool.
    // Offer a separate choice without replacing existing defaults or per-game overrides.
    if let Err(error) = lunet_components::steam_compat::install_cloud_tool(host_steam_dir) {
        eprintln!("optional Steam Cloud tool unavailable: {error}");
    }
    Ok(true)
}

const DEFAULT_COMPAT_SEEDED_FILE: &str = "default-compat-seeded";

/// Steam selects Windows compatibility tools for both library clicks and launch URIs.
/// Keep the last automatic default so a player edit or removal always wins.
pub(crate) fn ensure_steam_compat_mapping(
    host_steam_dir: &Path,
    rootfs: &Path,
    state_dir: &Path,
    tool: &str,
) -> Result<Vec<(u32, lunet_pc_runtime::steam_library::compat_mapping::ApplyOutcome)>, String> {
    use lunet_pc_runtime::steam_library::compat_mapping::{
        CompatPaths, DefaultTool, FsWriter, LUNET_TOOL, apply_intents_with_default, steam_pid_running,
    };
    let paths = CompatPaths::new(host_steam_dir, state_dir);
    if !paths.config.is_file() {
        return Ok(Vec::new());
    }
    let seed_marker = state_dir.join(DEFAULT_COMPAT_SEEDED_FILE);
    let marker = match std::fs::read_to_string(&seed_marker) {
        Ok(value) => Some(value),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("steam default: {e}")),
    };
    let previous = marker.as_deref().map(|v| match v.trim() {
        "1" => LUNET_TOOL,
        name => name,
    });
    let pid_file = rootfs.join("home").join("lunet").join(".steam").join("steam.pid");
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let outcomes = apply_intents_with_default(
        &paths,
        now_unix,
        &|| steam_pid_running(&pid_file, Path::new("/proc")),
        &FsWriter,
        Some(DefaultTool { name: tool, previous }),
    )
    .map_err(|e| format!("steam compat mapping: {e}"))?;
    if marker.is_none() || outcomes.iter().any(|(id, out)| {
        *id == 0 && *out == lunet_pc_runtime::steam_library::compat_mapping::ApplyOutcome::Written
    }) {
        std::fs::create_dir_all(state_dir).and_then(|_| std::fs::write(&seed_marker, tool))
            .map_err(|e| format!("steam default: {e}"))?;
    }
    Ok(outcomes)
}

/// Extra Steam client argv for the session's game (`steam://rungameid/<appid>`), if any.
/// `game` is `LinuxGuestProgram::steam_game` (program game first, then `components.game`).
pub(crate) fn steam_game_args(game: Option<&str>) -> Vec<String> {
    lunet_components::library::steam_launch_args(game)
}

/// Wayland vkcube argv for this rootfs. The Lunet M1 rootfs ships a `vkcube` that takes
/// `--wsi wayland`; Ubuntu's `vulkan-tools` builds `vkcube` for xcb only (it rejects `--wsi`
/// with its usage text) and ships the Wayland build as `vkcube-wayland`. Only the default
/// program is rewritten; a caller-supplied argv is kept as is.
pub(crate) fn vkcube_program(rootfs: &Path, program: Vec<String>) -> Vec<String> {
    const DEFAULT: [&str; 3] = ["/usr/bin/vkcube", "--wsi", "wayland"];
    let is_default = program.iter().map(String::as_str).eq(DEFAULT);
    if is_default && rootfs.join("usr/bin/vkcube-wayland").is_file() {
        return vec!["/usr/bin/vkcube-wayland".to_owned()];
    }
    program
}

/// Drops the session's lease when the guest worker ends.
pub(crate) struct Lease {
    root: String,
    session: String,
}

impl Lease {
    pub(crate) fn new(spec: &GuestComponents, session: &str) -> Self {
        Self {
            root: spec.root.clone(),
            session: session.to_owned(),
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let (Ok(_serial), Ok(store)) =
            (STORE_LOCK.lock(), Store::open(PathBuf::from(&self.root)))
        {
            let _ = store.release_session(&self.session);
        }
    }
}

#[path = "guest_desktop.rs"]
pub(crate) mod desktop;

#[cfg(test)]
#[path = "guest_components_tests.rs"]
mod tests;
