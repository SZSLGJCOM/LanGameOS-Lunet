//! JSON request/response bridge between `ComponentNative.call` and `lunet-components`.
//!
//! Kotlin performs only the HTTP transfer (Range requests to a configured base URL, appending to
//! the part file this module names); every decision — catalog validation, which offset to resume
//! from, whether a reply may be appended, digest check, transactional commit, tier-based
//! selection, version holds, prefix reset, storage usage and garbage collection — is made here,
//! as are the Steam game library, the local / Epic title libraries, virtual-pad/remap profiles
//! and performance-overlay sampling.
//! GPU tier detection is injected so the dispatcher is host-testable.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use lunet_components::download::{self, RangeDecision};
use lunet_components::game_config::GameConfig;
use lunet_components::game_trial::GameTrial;
use lunet_components::manifest::{Catalog, Slot, SourceConfig};
use lunet_components::session::{GuestProfile, SetupProfile};
use lunet_components::signature::{self, Verdict};
use lunet_components::setup_bundle;
use lunet_components::store::{
    GuestReadiness, Recovery, SlotStatus, Store, resolve, setup_readiness,
};
use lunet_components::tier::GpuTier;
use lunet_components::desktop::{self, Stage, Tree};
use lunet_components::{input_profile, library, perf, title_library};
use lunet_pc_runtime::backend::{BackendDecision, GpuBackend, NoBackendReason};
use lunet_pc_runtime::gpu::{DriverCandidate, GpuFamily, GpuProbeInput, LocalSupport, local_support};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::guest_components::desktop as desktop_rootfs;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    op: String,
    root: String,
    #[serde(default)]
    catalog: Option<String>,
    #[serde(default)]
    sources: Option<String>,
    #[serde(default)]
    abi: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    slot: Option<String>,
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    content_range: Option<String>,
    #[serde(default)]
    requested: Option<u64>,
    /// Session type of a per-game configuration (`vkcube` / `steam`).
    #[serde(default)]
    profile: Option<String>,
    /// Game id of a per-game configuration.
    #[serde(default)]
    game: Option<String>,
    /// Per-game configuration object for `setGameConfig`.
    #[serde(default)]
    config: Option<Value>,
    /// Detached catalog signature (hex), next to `catalog.json` when configured.
    #[serde(default)]
    signature: Option<String>,
    /// Trusted catalog keys (JSON array of hex public keys), from configuration only.
    #[serde(default)]
    trusted_keys: Option<String>,
    /// Portable first-run configuration, for `previewSetup` / `importSetup` only.
    #[serde(default)]
    setup_bundle: Option<String>,
    /// Host Steam directory for `library` (the one bound at `/mnt/steam`).
    #[serde(default)]
    steam_dir: Option<String>,
    /// Steam roots in home-library precedence order for a settings request by AppID.
    #[serde(default)]
    steam_dirs: Vec<String>,
    /// Host games directory for `localLibrary` (one game per sub-directory).
    #[serde(default)]
    games_dir: Option<String>,
    /// Executable relative to the selected local game directory.
    exe: Option<String>,
    /// Host Epic library directory for `epicLibrary` (`Manifests/*.item` + game folders).
    #[serde(default)]
    epic_dir: Option<String>,
    /// Host GOG library directory for `gogLibrary` (`<folder>/goggame-*.info`).
    #[serde(default)]
    gog_dir: Option<String>,
    /// Host install directory for `suggestGameConfig` engine fingerprinting.
    #[serde(default)]
    install_dir: Option<String>,
    #[serde(default)]
    windows_launch: bool,
    /// Unix milliseconds for `recordLaunch` and `perfSample`.
    #[serde(default)]
    at_ms: Option<u64>,
    /// Online CPU count for `perfSample`.
    #[serde(default)]
    cpus: Option<u32>,
    /// Previous `perfSample` sample, echoed back by the caller.
    #[serde(default)]
    prev: Option<Value>,
    /// Session status line (`… frames=N`) for `perfSample`.
    #[serde(default)]
    status_line: Option<String>,
    /// Android `BatteryManager.EXTRA_TEMPERATURE` in °C for `perfSample` (SELinux-safe fallback).
    #[serde(default)]
    battery_temp_c: Option<f32>,
    /// Android ADPF `PowerManager.getThermalHeadroom(10)` for `perfSample`.
    #[serde(default)]
    thermal_headroom: Option<f32>,
    /// Android `PowerManager.getCurrentThermalStatus()` for `perfSample`.
    #[serde(default)]
    thermal_status: Option<i32>,
    /// Debug builds only: accept a cleartext development source (`lunet_components::manifest::dev_http_base`).
    #[serde(default)]
    dev_http: bool,
    /// Debug builds only: GPU tier used instead of the detected one (emulator testing).
    #[serde(default)]
    dev_tier: Option<String>,
    /// App-measured free bytes of the store's filesystem, for the desktop rootfs space checks of
    /// `offset` / `install` / `prepare` ([`desktop::space_needed`]). Unchecked when absent.
    #[serde(default)]
    free_bytes: Option<u64>,
    /// `steamRefetchPlan` / `steamRefetch`: `package` (default) or `client`.
    #[serde(default)]
    scope: Option<String>,
    /// `setInputLayout`: `{placements: {<control id>: {x, y, size}}, opacity?}`
    /// ([`input_profile::Layout`]).
    #[serde(default)]
    layout: Option<Value>,
}

impl Request {
    fn catalog(&self) -> Result<Catalog, String> {
        self.checked_catalog().map(|(catalog, _)| catalog)
    }

    fn checked_catalog(&self) -> Result<(Catalog, Verdict), String> {
        let json = self.catalog.as_deref().ok_or("未配置组件清单")?;
        let abi = self.abi.as_deref().ok_or("缺少 abi")?;
        let verdict = catalog_signature(
            json,
            self.signature.as_deref(),
            self.trusted_keys.as_deref(),
        )?;
        Ok((Catalog::parse(json, abi).map_err(|e| e.to_string())?, verdict))
    }

    fn profile(&self) -> Result<GuestProfile, String> {
        let name = self.profile.as_deref().ok_or("缺少会话类型")?;
        GuestProfile::ALL
            .into_iter()
            .find(|p| p.name() == name)
            .ok_or_else(|| "会话类型无效".to_owned())
    }

    fn game(&self) -> Result<(GuestProfile, &str), String> {
        Ok((self.profile()?, self.game.as_deref().ok_or("缺少游戏 id")?))
    }

    fn id(&self) -> Result<&str, String> {
        self.id.as_deref().ok_or_else(|| "缺少组件 id".to_owned())
    }

    fn installed_title(&self) -> Option<PathBuf> {
        if let Some(install) = &self.install_dir {
            return Some(PathBuf::from(install));
        }
        let id = crate::play_session::steam_app_id(self.game.as_deref()?).ok()?;
        self.steam_dirs.iter().find_map(|dir| {
            library::installed_game(Path::new(dir), id).map(|(path, _)| path)
        })
    }
}

/// Catalog signature policy with real Ed25519 verification: no trusted key configured → the
/// catalog is used as before (payload sha256 still applies); trusted keys configured → only a
/// catalog whose detached signature verifies against one of them is used.
pub(crate) fn catalog_signature(
    json: &str,
    signature: Option<&str>,
    trusted_keys: Option<&str>,
) -> Result<Verdict, String> {
    let trusted = match trusted_keys {
        Some(keys) => signature::parse_trusted_keys(keys).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    signature::check_ed25519(json, signature, &trusted).map_err(|e| e.to_string())
}

/// Parse a debug-only tier override; an unknown name is an error, not a silent fallback.
pub(crate) fn dev_tier(name: Option<&str>) -> Result<Option<GpuTier>, String> {
    name.map(|n| GpuTier::parse(n).ok_or_else(|| format!("开发 GPU 档位无效：{n}")))
        .transpose()
}

/// Use the same GPU classification for catalog filtering and driver selection.
pub(crate) fn component_tier(family: &GpuFamily) -> GpuTier {
    match family.drivers().first() {
        Some(DriverCandidate::TurnipA6xx) => GpuTier::AdrenoA6xx,
        Some(DriverCandidate::TurnipA7xx) => GpuTier::AdrenoA7xx,
        Some(DriverCandidate::TurnipA8xx) => GpuTier::AdrenoA8xx,
        Some(DriverCandidate::PanVk) => GpuTier::Mali,
        Some(DriverCandidate::VendorBridge) | None => GpuTier::Other,
    }
}

/// Host GPU support is diagnostic. A session may only use a backend selected by a guest probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalRouteDecision {
    pub support: LocalSupport,
    pub backend: Option<GpuBackend>,
    pub no_local: Option<NoBackendReason>,
}

impl LocalRouteDecision {
    pub(crate) fn from_backend(input: &GpuProbeInput, decision: BackendDecision) -> Self {
        match decision {
            BackendDecision::Local { support, backend } => Self {
                support,
                backend: Some(backend),
                no_local: None,
            },
            BackendDecision::NoLocal(reason) => Self {
                support: local_support(input),
                backend: None,
                no_local: Some(reason),
            },
        }
    }

    /// `backend=` / `no_local=` tokens for probe dumps. Missing sides are `none`.
    pub(crate) fn explain_suffix(&self) -> String {
        let backend = self.backend.map(GpuBackend::tag).unwrap_or("none");
        let no_local = self
            .no_local
            .as_ref()
            .map(NoBackendReason::tag)
            .unwrap_or_else(|| "none".to_owned());
        format!("backend={backend} no_local={no_local}")
    }
}

/// Sarek's ARM64EC bundle is built as a set. Mixing a lone d3d11.dll with modern DXGI
/// silently breaks the Vulkan 1.1 path, even if the unpack marker is present.
pub(crate) fn complete_sarek_tree(root: &Path) -> bool {
    let dir = root.join("arm64ec");
    ["d3d9.dll", "d3d10core.dll", "d3d11.dll", "dxgi.dll"].iter().all(|dll| {
        dir.join(dll).metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    })
}

/// Only replace the default DXVK. A per-title pin, disabled DXVK and VKD3D's DXGI
/// take precedence over the bridge overlay.
pub(crate) fn allow_sarek_overlay(game: Option<&GameConfig>, dxvk_dir: Option<&str>, d3d12: bool) -> bool {
    !d3d12 && dxvk_dir.is_some_and(|path| !path.trim().is_empty())
        && game.is_none_or(|g| g.dxvk && !g.components.contains_key(&Slot::Dxvk))
}

/// Local-route support after the debug GPU tier override (`NativeBridge.gpuRouteSnapshot`). Only debug
/// builds send a tier (`DevComponentConfig`); `None` keeps the detected support unchanged.
pub(crate) fn route_local_support(detected: LocalSupport, dev: Option<GpuTier>) -> LocalSupport {
    match dev {
        Some(tier) if tier.supports_local_guest() => LocalSupport::Tested,
        Some(_) => LocalSupport::Unsupported,
        None => detected,
    }
}

/// Pass component env through for the PRoot guest. Keep pinned ICD on
/// `VK_ICD_FILENAMES` + `VK_DRIVER_FILES` (Mali guest panvk inject guide); do **not** remap to
/// `VK_ADD_DRIVER_FILES`. Dedup identical pairs.
pub(crate) fn launcher_env(env: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::with_capacity(env.len());
    for (key, value) in env {
        if !out.iter().any(|(k, v)| *k == key && *v == value) {
            out.push((key, value));
        }
    }
    out
}

/// First-run install plan per readiness profile (`status.setup.<profile>`): for every slot the
/// type needs (the rule of [`setup_readiness`]) that has no usable component yet, the highest-priority
/// candidate whose download source is configured. A slot that cannot be filled is listed with a
/// reason code instead (`noCandidate`: nothing in the catalog fits this tier; `noSource`: no
/// configured source), so the app explains the failure rather than guessing a location.
/// Every planned entry carries `downloaded`, the bytes of it already in a resumable part file;
/// `downloadBytes` is what `install` still has to fetch (catalog sizes minus those bytes).
/// `optional` lists, for each slot the type can use but does not need
/// ([`SetupProfile::optional_slots`]) and that has no usable component yet, the candidate it
/// would download, in the same shape; unfillable optional slots are left out. The app sizes the
/// free space it needs from these entries. `d3d11` uses the vkcube rootfs but requires Wine,
/// DXVK and an interpreter for x86 Wine. Native ARM64 Wine has its own in-process translator.
fn setup_plans(
    root: &Path,
    catalog: &Catalog,
    sources: &SourceConfig,
    slots: &[SlotStatus],
    tier: GpuTier,
    dev_http: bool,
) -> Value {
    let local = tier.supports_local_guest();
    let wine_abi = slots.iter().find(|s| s.slot == Slot::Wine)
        .and_then(|s| s.active_abi.as_deref())
        .or_else(|| setup_pick(catalog, sources, slots, Slot::Wine, dev_http)?.ok().map(|c| c.abi.as_str()));
    let plans: serde_json::Map<String, Value> = SetupProfile::ALL
        .into_iter()
        .map(|profile| {
            let mut install = Vec::new();
            let mut blocked = Vec::new();
            let mut optional = Vec::new();
            let mut bytes = 0u64;
            let required = if local { profile.required_slots(wine_abi) } else { Vec::new() };
            let interpreter = required.contains(&Slot::X86Emulator);
            for slot in required {
                match setup_pick(catalog, sources, slots, slot, dev_http) {
                    None => {}
                    Some(Ok(c)) => {
                        let (remaining, entry) = setup_entry(root, slot, c);
                        bytes += remaining;
                        install.push(entry);
                    }
                    Some(Err(reason)) => blocked.push(json!({ "slot": slot.name(), "reason": reason })),
                }
            }
            if local {
                for slot in profile.optional_slots() {
                    if let Some(Ok(c)) = setup_pick(catalog, sources, slots, slot, dev_http) {
                        optional.push(setup_entry(root, slot, c).1);
                    }
                }
            }
            let mut plan = json!({ "install": install, "blocked": blocked, "optional": optional, "downloadBytes": bytes });
            if profile == SetupProfile::D3d11 {
                plan["emulatorRequired"] = json!(interpreter);
            }
            (profile.name().to_owned(), plan)
        })
        .collect();
    Value::Object(plans)
}

/// For a slot with no usable component yet: the highest-priority candidate with a configured
/// source, or the reason code why none can be downloaded. `None` when the slot is filled.
fn setup_pick<'a>(
    catalog: &'a Catalog,
    sources: &SourceConfig,
    slots: &[SlotStatus],
    slot: Slot,
    dev_http: bool,
) -> Option<Result<&'a lunet_components::manifest::ComponentManifest, &'static str>> {
    let status = slots.iter().find(|s| s.slot == slot);
    if status.is_some_and(|s| s.active.is_some()) {
        return None;
    }
    let candidates = status.map(|s| s.candidates.as_slice()).unwrap_or_default();
    let pick = candidates
        .iter()
        .filter_map(|id| catalog.get(id).ok())
        .find(|c| sources.url_for_with(c, dev_http).is_ok());
    Some(pick.ok_or(if candidates.is_empty() { "noCandidate" } else { "noSource" }))
}

/// Plan entry of `c` and the bytes of it still to download.
fn setup_entry(root: &Path, slot: Slot, c: &lunet_components::manifest::ComponentManifest) -> (u64, Value) {
    let downloaded = download::downloaded_bytes(root, c);
    let mut entry = json!({ "slot": slot.name(), "id": c.id, "version": c.version, "size": c.size, "downloaded": downloaded });
    // First-run setup pairs this Wine build with its translation files, independent of the phone ABI.
    if slot == Slot::Wine {
        entry["abi"] = json!(c.abi);
    }
    if let Some(unpacked) = c.unpacked_size {
        entry["unpackedSize"] = json!(unpacked);
    }
    if desktop::space_checked(slot) {
        // Size of the imported tree the app shows next to the download (estimate without unpackedSize).
        entry["installBytes"] = json!(desktop::unpacked_bytes(c));
    }
    (c.size.saturating_sub(downloaded), entry)
}

/// Persistent mark of 「放弃已下载部分」 (`desktopDiscard`), so `status` can tell a discarded
/// desktop install (`desktopDiscarded: true`) from one that never started. It survives app
/// restarts (a file in the store root, outside every directory `gc` walks) and is cleared when
/// the desktop install starts again: `offset` of a `rootfsDesktop` component (the download) or
/// `prepare` (the pre-unpack of an installed payload).
const DESKTOP_DISCARDED_MARK: &str = "desktop-discarded.marker";

fn desktop_discarded(root: &Path) -> bool {
    root.join(DESKTOP_DISCARDED_MARK).is_file()
}

fn mark_desktop_discarded(root: &Path) -> Result<(), String> {
    std::fs::write(root.join(DESKTOP_DISCARDED_MARK), b"discarded\n")
        .map_err(|e| format!("desktop discard mark: {e}"))
}

fn clear_desktop_discarded(root: &Path) -> Result<(), String> {
    match std::fs::remove_file(root.join(DESKTOP_DISCARDED_MARK)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("desktop discard mark: {e}"))
        }
        _ => Ok(()),
    }
}

/// Starts the desktop pre-unpack thread; only Android builds link the importer (lunet-rootfs).
#[cfg(feature = "android-jni")]
fn start_prepare(rootfs: desktop_rootfs::DesktopRootfs) -> Result<(), String> {
    desktop_rootfs::import::start(rootfs)
}

#[cfg(not(feature = "android-jni"))]
fn start_prepare(_rootfs: desktop_rootfs::DesktopRootfs) -> Result<(), String> {
    Err("桌面环境解压只在 Android 构建中可用".to_owned())
}

/// Debug-only lab attestation for this GPU and immutable payload. It cannot
/// establish a live game result or change a per-title binding.
fn promote_offline_driver(request: &Request, store: &Store, tier: GpuTier) -> Result<Value, String> {
    use lunet_components::driver_update::{DriverUpdateGate, ImageSmokeResult};
    use lunet_components::manifest::DriverKind;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Readback {
        previous: String,
        sha256: String,
        tier: String,
        frames: u32,
        pixels: u64,
        mismatches: u64,
    }

    let (catalog, verdict) = request.checked_catalog()?;
    let sources = SourceConfig::parse(request.sources.as_deref().ok_or("缺少离线来源")?)
        .map_err(|e| e.to_string())?;
    if !request.dev_http || request.dev_tier.is_some() || !sources.offline_apk()
        || !matches!(verdict, Verdict::Verified(_))
    {
        return Err("切换驱动需要已签名的调试版离线组件和实测 GPU".into());
    }
    let proof: Readback = serde_json::from_value(request.config.clone().ok_or("缺少驱动回读记录")?)
        .map_err(|_| "驱动回读记录无效")?;
    let new = catalog.get(request.id()?).map_err(|e| e.to_string())?;
    let old = catalog.get(&proof.previous).map_err(|e| e.to_string())?;
    let state = store.state().map_err(bridge_error)?;
    let abi = request.abi.as_deref().ok_or("缺少 abi")?;
    if old.slot != Slot::VulkanDriver || old.driver_kind(abi) != Some(DriverKind::GuestGlibc)
        || old.gpu_tiers.is_empty() || old.gpu_tiers != new.gpu_tiers || !old.supports(tier)
        || new.id != format!("{}-wsi-{}", old.id, &new.sha256[..8])
        || new.priority <= old.priority || old.sha256 == new.sha256
        || state.selected.get(&Slot::VulkanDriver) != Some(&old.id)
        || !state.installed.get(&old.id).is_some_and(|i| i.slot == old.slot && i.sha256 == old.sha256)
        || state.held.contains_key(&old.id) || state.held.contains_key(&new.id)
    {
        return Err("驱动型号、当前选择或版本锁已变化，保留原选择".into());
    }
    if proof.tier != tier.name() || proof.sha256 != new.sha256 || proof.frames < 50
        || proof.pixels < u64::from(proof.frames) * 128 * 96 || proof.mismatches != 0
    {
        return Err("新版驱动缺少本机通过的图像回读记录".into());
    }
    let gate = DriverUpdateGate::new(abi, DriverKind::GuestGlibc, tier);
    let outcome = gate.promote_candidate(store, &catalog, &new.id, ImageSmokeResult::Passed)
        .map_err(|e| e.to_string())?;
    Ok(json!({"selected": new.id, "previous": outcome.previous_selection, "sha256": outcome.candidate.sha256}))
}

/// Serializes store transactions between the `ComponentManager` worker and the guest session
/// worker that pins components at launch.
pub(crate) static STORE_LOCK: Mutex<()> = Mutex::new(());

/// Wire code of a refusal while a Linux session holds a component lease
/// ([`lunet_components::ComponentError::SessionActive`]): the bridge error is
/// `session_active <原文>`, the same `<code> <message>` shape as `space_insufficient` and
/// `desktop_not_installed`. Everything after the first space is the unchanged message.
pub(crate) const SESSION_ACTIVE_CODE: &str = "session_active";

/// Bridge text of a store error: [`SESSION_ACTIVE_CODE`] first for a session refusal, the
/// plain message for everything else.
fn bridge_error(e: lunet_components::ComponentError) -> String {
    match e {
        lunet_components::ComponentError::SessionActive => format!("{SESSION_ACTIVE_CODE} {e}"),
        other => other.to_string(),
    }
}

/// Handle one request. `tier` is only evaluated by operations that need the GPU.
pub(crate) fn handle(request: &str, tier: impl FnOnce() -> GpuTier) -> Result<String, String> {
    let request: Request = serde_json::from_str(request).map_err(|e| format!("请求无效：{e}"))?;
    if request.op == "verifyUpdate" {
        // The APK supplies the key. No development / unsigned fallback and no access to the store.
        let keys = signature::parse_trusted_keys(request.trusted_keys.as_deref().ok_or("缺少更新公钥")?)
            .map_err(bridge_error)?;
        let [key] = keys.as_slice() else { return Err("更新公钥必须唯一".into()) };
        let manifest = request.catalog.as_deref().ok_or("缺少更新清单")?;
        let signature = request.signature.as_deref().ok_or("缺少更新签名")?;
        let message = [b"lunet-update-v1\0".as_slice(), manifest.as_bytes()].concat();
        if !signature::ed25519_verify(key, &message, signature) {
            return Err("更新清单签名无效".into());
        }
        return Ok(json!({ "verified": true }).to_string());
    }
    let _serial = STORE_LOCK.lock().map_err(|_| "组件库锁异常".to_owned())?;
    let store = Store::open(PathBuf::from(&request.root)).map_err(bridge_error)?;
    let err = bridge_error;
    let dev_tier = dev_tier(request.dev_tier.as_deref())?;
    let tier = move || dev_tier.unwrap_or_else(tier);
    let response: Value = match request.op.as_str() {
        "steamProton" => crate::steam_proton::handle(
            &store,
            request.steam_dir.as_deref().ok_or("缺少 Steam 目录")?,
            request.game.as_deref(),
            request.scope.as_deref().ok_or("缺少兼容工具操作")?,
            || request.catalog.as_ref().map(|_| request.catalog()).transpose(),
            tier,
        )?,
        "previewSetup" | "importSetup" | "importUpdate" => {
            let raw = request.setup_bundle.as_deref().ok_or("缺少安装配置")?;
            let abi = request.abi.as_deref().ok_or("缺少 abi")?;
            let trusted = request.trusted_keys.as_deref()
                .map(signature::parse_trusted_keys).transpose().map_err(err)?.unwrap_or_default();
            let preview = match request.op.as_str() {
                "importSetup" => setup_bundle::import(&store, raw, abi, request.dev_http, &trusted),
                "importUpdate" => setup_bundle::import_update(&store, raw, abi, &trusted),
                _ => setup_bundle::preview(raw, abi, request.dev_http, &trusted),
            }.map_err(err)?;
            let mut reply = serde_json::to_value(preview).map_err(|e| e.to_string())?;
            reply["imported"] = (request.op != "previewSetup").into();
            reply
        }
        "rollbackUpdate" => {
            let abi = request.abi.as_deref().ok_or("缺少 abi")?;
            let trusted = request.trusted_keys.as_deref()
                .map(signature::parse_trusted_keys).transpose().map_err(err)?.unwrap_or_default();
            setup_bundle::rollback(&store, abi, &trusted).map_err(err)?;
            json!({ "restored": true })
        }
        "recover" => {
            let recovery = match store.recover().map_err(err)? {
                Recovery::Clean => "clean",
                Recovery::RolledBack => "rolledBack",
                Recovery::RolledForward => "rolledForward",
            };
            json!({ "recovery": recovery })
        }
        "status" => {
            let tier = tier();
            let state = store.state().map_err(err)?;
            let (slots, resolved, setup) = match request.catalog() {
                Ok(catalog) => {
                    let sources = request
                        .sources
                        .as_deref()
                        .map(SourceConfig::parse)
                        .transpose()
                        .map_err(err)?
                        .unwrap_or_default();
                    let slots = resolve(&catalog, &state, tier);
                    let rendered: Vec<Value> = slots
                        .iter()
                        .map(|s| {
                            let candidates: Vec<Value> = s
                                .candidates
                                .iter()
                                .filter_map(|id| catalog.get(id).ok())
                                .map(|c| {
                                    let mut entry = json!({
                                        "id": c.id,
                                        "version": c.version,
                                        "abi": c.abi,
                                        "size": c.size,
                                        "installed": state.installed.get(&c.id).is_some_and(|i| i.sha256 == c.sha256),
                                        "installedVersion": state.installed.get(&c.id).map(|i| &i.version),
                                        "held": state.held.contains_key(&c.id),
                                        "sourceConfigured": sources.url_for_with(c, request.dev_http).is_ok(),
                                    });
                                    if s.slot == Slot::SteamProton {
                                        entry["unpackedSize"] = json!(c.unpacked_size);
                                        entry["downloaded"] = json!(download::downloaded_bytes(store.root(), c));
                                    }
                                    entry
                                })
                                .collect();
                            json!({ "slot": s.slot.name(), "active": s.active, "fallback": s.fallback, "candidates": candidates })
                        })
                        .collect();
                    let setup = setup_plans(store.root(), &catalog, &sources, &slots, tier, request.dev_http);
                    (rendered, slots, setup)
                }
                Err(_) if request.catalog.is_none() => (Vec::new(), Vec::new(), json!({})),
                Err(e) => return Err(e),
            };
            let mut profiles = serde_json::Map::new();
            let mut overall = "needsComponents";
            for profile in SetupProfile::ALL {
                let state = match setup_readiness(tier, &resolved, profile) {
                    GuestReadiness::Unsupported => {
                        overall = "unsupported";
                        "unsupported"
                    }
                    GuestReadiness::Ready => {
                        // A desktop alone cannot start a game.
                        if profile != SetupProfile::Desktop {
                            overall = "ready";
                        }
                        "ready"
                    }
                    GuestReadiness::NeedsComponents => "needsComponents",
                };
                profiles.insert(profile.name().to_owned(), json!(state));
            }
            // Shown so a catalog accepted without signature checking is visible as such.
            let signature = match &request.catalog {
                Some(json) => match catalog_signature(
                    json,
                    request.signature.as_deref(),
                    request.trusted_keys.as_deref(),
                )? {
                    Verdict::Unsigned => json!("unsigned"),
                    Verdict::Verified(_) => json!("verified"),
                },
                None => Value::Null,
            };
            json!({ "tier": tier.name(), "devTier": request.dev_tier.is_some(), "readiness": overall, "profiles": profiles,
                    "canRollback": setup_bundle::has_rollback(&store).map_err(err)?,
                    "catalogConfigured": request.catalog.is_some(), "signature": signature, "slots": slots,
                    "setup": setup, "desktopDiscarded": desktop_discarded(store.root()) })
        }
        "offset" => {
            let (catalog, verdict) = request.checked_catalog()?;
            let component = catalog.get(request.id()?).map_err(err)?;
            let sources = SourceConfig::parse(request.sources.as_deref().ok_or("未配置下载源")?)
                .map_err(err)?;
            if sources.offline_apk() && !matches!(verdict, Verdict::Verified(_)) {
                return Err("离线组件未通过签名校验".into());
            }
            // Primary URL first, then configured mirrors; the app moves on to the next one when
            // a transfer fails. `proxy` is null unless `sources.json` configures one.
            let urls = sources
                .urls_for_with(component, request.dev_http)
                .map_err(err)?;
            let proxy = sources.proxy_endpoint().map_err(err)?;
            let offset = download::resume_offset(store.root(), component).map_err(err)?;
            if desktop::space_checked(component.slot) {
                let tree = desktop_rootfs::component_tree(&store, component);
                let needed = desktop::space_needed(Stage::Download, component, offset, tree);
                desktop::check_space(needed, request.free_bytes).map_err(err)?;
            }
            if component.slot == Slot::RootfsDesktop {
                clear_desktop_discarded(store.root())?;
            }
            let part = download::part_path(store.root(), component);
            if sources.offline_apk() {
                json!({ "offset": offset, "size": component.size, "part": part.to_string_lossy(),
                        "offlineSha256": component.sha256 })
            } else {
                let volume = download::Volume::at(component, offset).map_err(err)?;
                json!({ "offset": offset, "size": component.size, "url": urls[0], "urls": urls, "proxy": proxy,
                        "verified": matches!(verdict, Verdict::Verified(_)), "partSize": component.part_size,
                        "volumeStart": volume.start, "volumeSize": volume.size, "suffix": volume.suffix,
                        "part": part.to_string_lossy() })
            }
        }
        "decide" => {
            let catalog = request.catalog()?;
            let component = catalog.get(request.id()?).map_err(err)?;
            let status = request.status.ok_or("缺少 HTTP 状态")?;
            let requested = request.requested.ok_or("缺少请求偏移")?;
            let volume = download::Volume::at(component, requested).map_err(err)?;
            match download::decide(
                status,
                request.content_range.as_deref(),
                requested - volume.start,
                volume.size,
            ) {
                Ok(decision) => json!({ "decision": match decision {
                    RangeDecision::Append => "append",
                    RangeDecision::Restart => "restart",
                    RangeDecision::Complete => "complete",
                }}),
                Err(e) => {
                    // A bad response has not written any bytes. Preserve earlier volumes.
                    if component.part_size.is_none() && matches!(e, lunet_components::ComponentError::RangeMismatch(_)) {
                        download::discard(store.root(), component).map_err(err)?;
                    }
                    return Err(bridge_error(e));
                }
            }
        }
        "install" => {
            store.ensure_no_session().map_err(err)?;
            let catalog = request.catalog()?;
            let component = catalog.get(request.id()?).map_err(err)?;
            if desktop::space_checked(component.slot) {
                let tree = desktop_rootfs::component_tree(&store, component);
                let needed = desktop::space_needed(Stage::Install, component, component.size, tree);
                desktop::check_space(needed, request.free_bytes).map_err(err)?;
            }
            store.install(component).map_err(err)?;
            json!({ "installed": component.id })
        }
        "promoteOfflineDriver" => {
            store.ensure_no_session().map_err(err)?;
            promote_offline_driver(&request, &store, tier())?
        }
        "select" => {
            store.ensure_no_session().map_err(err)?;
            let catalog = request.catalog()?;
            let slot = request
                .slot
                .as_deref()
                .and_then(Slot::parse)
                .ok_or("组件槽位无效")?;
            store
                .select(&catalog, tier(), slot, request.id()?)
                .map_err(err)?;
            json!({ "selected": request.id()? })
        }
        "payload" => {
            let path = store.payload_path(request.id()?).map_err(err)?;
            json!({ "path": path.to_string_lossy() })
        }
        "gameConfig" => {
            let (profile, game) = request.game()?;
            let stored = store.game_config(profile, game).map_err(err)?;
            let automatic = if request.windows_launch && stored.is_none() {
                request.installed_title().and_then(|path| {
                    let steam_app_id = crate::play_session::steam_app_id(game).ok().map(|_| game);
                    lunet_components::game_presets::installed_config(steam_app_id, &path, tier())
                })
            } else { None };
            let direct_history = crate::play_session::steam_app_id(game).is_ok_and(|id| {
                lunet_components::direct_history::has_record(store.root(), id)
            });
            let trial = GameTrial::read(store.root(), game).unwrap_or_else(|error| {
                eprintln!("lunet: ignoring unreadable game trial: {error}");
                None
            });
            json!({ "game": game, "profile": profile.name(), "custom": stored.is_some(), "trial": trial,
                    "automatic": automatic.is_some(), "directHistory": direct_history,
                    "config": stored.or(automatic).unwrap_or_default() })
        }
        "forgetDirectHistory" => {
            let (_, game) = request.game()?;
            let id = crate::play_session::steam_app_id(game)?;
            lunet_components::direct_history::forget(store.root(), id).map_err(err)?;
            json!({ "removed": game })
        }
        "setGameConfig" | "restoreGameTrial" => {
            let (profile, game) = request.game()?;
            let value = request.config.clone().ok_or("缺少游戏配置")?;
            let trial: Option<GameTrial> = if request.op == "restoreGameTrial" {
                let trial: GameTrial = serde_json::from_value(value.clone())
                    .map_err(|e| format!("实玩记录无效：{e}"))?;
                if trial.game != game { return Err("实玩记录与游戏不匹配".into()); }
                trial.verify(&store.state().map_err(err)?).map_err(err)?;
                Some(trial)
            } else { None };
            let config: GameConfig = match trial.as_ref() {
                Some(record) => record.config.clone(),
                None => serde_json::from_value(value).map_err(|e| format!("游戏配置无效：{e}"))?,
            };
            // With a catalog the pins are checked now; installation and tier are checked at launch.
            if request.catalog.is_some() || trial.is_some() {
                let catalog = request.catalog()?;
                for (slot, id) in &config.components {
                    let component = catalog.get(id).map_err(err)?;
                    if trial.as_ref().is_some_and(|t| t.digests.get(slot) != Some(&component.sha256)) {
                        return Err(format!("当前清单中的 {id} 与实玩版本不同"));
                    }
                    if component.slot != *slot {
                        return Err(format!(
                            "游戏配置无效：组件 {id} 不属于 {} 槽位",
                            slot.name()
                        ));
                    }
                }
            }
            store
                .save_game_config(profile, game, &config)
                .map_err(err)?;
            json!({ "saved": game })
        }
        "removeGameConfig" => {
            let (profile, game) = request.game()?;
            store.remove_game_config(profile, game).map_err(err)?;
            json!({ "removed": game })
        }
        "suggestGameConfig" => {
            let install = request.installed_title();
            let suggestion = lunet_components::game_presets::suggest_config(
                request.game.as_deref(),
                install.as_deref(),
                tier(),
            );
            json!(suggestion)
        }
        "hold" => {
            store.hold(request.id()?).map_err(err)?;
            json!({ "held": request.id()? })
        }
        "unhold" => {
            store.unhold(request.id()?).map_err(err)?;
            json!({ "unheld": request.id()? })
        }
        "resetPrefix" => {
            let profile = request.profile()?;
            let report = store
                .reset_prefix(profile, request.game.as_deref())
                .map_err(err)?;
            // `reset` stays a bool for ComponentManager.resetPrefix. `cleared` / `skipped` list
            // session types (steam, vkcube, …). A partial failure is an error, not reset=true.
            json!({
                "reset": report.reset,
                "profile": profile.name(),
                "game": request.game,
                "cleared": report.cleared,
                "skipped": report.skipped,
            })
        }
        // 「恢复全部设置」: per-game overrides and button layouts back to defaults, undoable once.
        "resetSettings" => json!(store.reset_settings_with_id(request.id.as_deref()).map_err(err)?),
        "restoreSettings" => json!({ "restored": store.restore_settings().map_err(err)? }),
        "settingsBackup" => json!(store.settings_backup().map_err(err)?),
        // 「重新获取 Steam 客户端」 (`SelfRepairPlan.steamRefetch`): the plan (what goes, with bytes, and
        // what stays, with a reason), then the same plan rebuilt and executed. Games and user data
        // stay; refused while a session runs.
        "steamRefetchPlan" | "steamRefetch" => {
            use lunet_components::maintenance::steam_refetch::SteamRefetchScope;
            let steam = Path::new(request.steam_dir.as_deref().ok_or("缺少 Steam 目录")?);
            let scope = SteamRefetchScope::parse(request.scope.as_deref()).map_err(err)?;
            if request.op == "steamRefetch" {
                json!(store.steam_refetch(steam, scope).map_err(err)?)
            } else {
                json!(store.steam_refetch_plan(steam, scope).map_err(err)?)
            }
        }
        // Desktop rootfs pre-unpack (`guest_components::desktop`): start, poll, cancel. Replies
        // use the `prepareStatus` shape (`state` = idle / running / done / cancelled / failed).
        "prepare" => {
            let catalog = request.catalog()?;
            let rootfs = desktop_rootfs::installed(&store, &catalog, tier())?.ok_or_else(|| {
                format!("desktop_not_installed {}", desktop_rootfs::LaunchGate::NotInstalled)
            })?;
            clear_desktop_discarded(store.root())?;
            if rootfs.tree_state() == Tree::Present || desktop::preparing(&rootfs.tree) {
                desktop_rootfs::status_value(&rootfs)
            } else {
                let needed = desktop::resume_space_needed(
                    Stage::Prepare,
                    &rootfs.component,
                    Tree::Missing,
                    &rootfs.staging(),
                );
                desktop::check_space(needed, request.free_bytes).map_err(err)?;
                start_prepare(rootfs)?;
                json!({ "state": "running" })
            }
        }
        "prepareStatus" => match desktop_rootfs::installed(&store, &request.catalog()?, tier())? {
            Some(rootfs) => desktop_rootfs::status_value(&rootfs),
            None => json!({ "state": "notInstalled" }),
        },
        "prepareCancel" => {
            let cancelled = desktop_rootfs::installed(&store, &request.catalog()?, tier())?
                .is_some_and(|rootfs| desktop::cancel_prepare(&rootfs.tree));
            json!({ "cancelled": cancelled })
        }
        // Drop every breakpoint of the desktop install: the download part files of desktop rootfs
        // entries and the paused unpack of the installed one. An installed payload stays.
        "desktopDiscard" => {
            let catalog = request.catalog()?;
            for component in catalog
                .components
                .iter()
                .filter(|c| c.slot == Slot::RootfsDesktop)
            {
                download::discard(store.root(), component).map_err(err)?;
            }
            let unpack = match desktop_rootfs::installed(&store, &catalog, tier())? {
                Some(rootfs) => desktop_rootfs::discard_staging(&rootfs)?,
                None => false,
            };
            mark_desktop_discarded(store.root())?;
            json!({ "discarded": true, "unpack": unpack })
        }
        "usage" => json!(store.usage()),
        "gc" => json!(store.collect().map_err(err)?),
        "clearCaches" => json!(store.clear_caches().map_err(err)?),
        "gameCacheStats" => {
            let game = request.game.as_deref().ok_or("缺少游戏 id")?;
            json!(store.game_cache_stats(game).map_err(err)?)
        }
        "clearGameCache" => {
            let game = request.game.as_deref().ok_or("缺少游戏 id")?;
            json!(store.clear_game_cache(game).map_err(err)?)
        }
        "library" | "steamTransfers" => {
            let steam = request.steam_dir.as_deref().ok_or("缺少 Steam 目录")?;
            let snapshot = library::client_snapshot(Path::new(steam), store.root(), request.op == "steamTransfers");
            return serde_json::to_string(&snapshot).map_err(|e| e.to_string());
        }
        "steamBuild" => {
            let steam = request.steam_dir.as_deref().ok_or("缺少 Steam 目录")?;
            let id = crate::play_session::steam_app_id(request.game.as_deref().ok_or("缺少 Steam AppID")?)?;
            let build = library::find_app_manifest(Path::new(steam), id)
                .filter(|app| app.fully_installed)
                .and_then(|app| app.build_id);
            json!({ "build": build })
        }
        // Inspect only the selected title. Walking every install during a library refresh would
        // put thousands of executable probes on the home screen's critical path.
        "steamDirectInfo" => {
            let steam = request.steam_dir.as_deref().ok_or("缺少 Steam 目录")?;
            let id = crate::play_session::steam_app_id(request.game.as_deref().ok_or("缺少 Steam AppID")?)?;
            match lunet_components::direct_launch::resolve(Path::new(steam), id) {
                Ok(game) => json!({ "machine": game.target.machine, "steamApi": game.target.steam_api }),
                Err(error) => json!({ "error": error.kind.code() }),
            }
        }
        // Non-Steam titles for a direct launch (`localDirect` / `epicDirect` launch specs).
        "localLibrary" => {
            let dir = request.games_dir.as_deref().ok_or("缺少本机游戏目录")?;
            json!(title_library::scan_local(Path::new(dir)))
        }
        "setLocalExe" => {
            use crate::local_app::library_bind::{LibraryKind, allow_library_dir};
            let dir = request.games_dir.as_deref().ok_or("缺少本机游戏目录")?;
            let id = request.id.as_deref().ok_or("缺少游戏名称")?;
            let exe = request.exe.as_deref().ok_or("未选择启动程序")?;
            let files = store.root().parent().ok_or("无法确定游戏库位置")?;
            let games = Path::new(dir);
            if games != files.join(LibraryKind::Games.dir_name()) {
                allow_library_dir(dir, files.to_str().ok_or("游戏库位置无效")?, LibraryKind::Games)
                    .map_err(|failure| failure.detail)?;
            }
            if !games.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
                return Err("无法访问本机游戏库".into());
            }
            title_library::set_local_exe(games, id, exe).map_err(|error| error.detail)?;
            json!({ "saved": id })
        }
        "epicLibrary" => {
            let dir = request.epic_dir.as_deref().ok_or("缺少 Epic 游戏库目录")?;
            json!(title_library::scan_epic(Path::new(dir)))
        }
        "epicClientInfo" => {
            let dir = request.epic_dir.as_deref().ok_or("缺少 Epic 游戏库目录")?;
            let app = request.id.as_deref().ok_or("缺少 Epic 游戏标识")?;
            json!({ "activation": title_library::epic::activation(Path::new(dir), app)? })
        }
        "gogLibrary" => {
            let dir = request.gog_dir.as_deref().ok_or("缺少 GOG 游戏库目录")?;
            json!(title_library::scan_gog(Path::new(dir)))
        }
        "recordLaunch" => {
            let game = request.game.as_deref().ok_or("缺少游戏")?;
            library::record_launch(store.root(), game, request.at_ms.ok_or("缺少时间")?)
                .map_err(err)?;
            json!({ "recorded": game })
        }
        "inputProfile" => {
            let (profile, source) =
                input_profile::load(store.root(), request.game.as_deref()).map_err(err)?;
            input_profile_reply(request.game.as_deref(), &profile, source)
        }
        "setInputProfile" => {
            let value = request.config.clone().ok_or("缺少按键配置")?;
            let profile: input_profile::InputProfile =
                serde_json::from_value(value).map_err(|e| format!("按键配置无效：{e}"))?;
            input_profile::save(store.root(), request.game.as_deref(), &profile).map_err(err)?;
            json!({ "saved": request.game })
        }
        "removeInputProfile" => {
            input_profile::remove(store.root(), request.game.as_deref()).map_err(err)?;
            json!({ "removed": request.game })
        }
        // The on-screen pad's edit mode writes its layout back (placements by control id, and
        // the opacity); the reply is the `inputProfile` shape of the profile now stored.
        "setInputLayout" => {
            let value = request.layout.clone().ok_or("缺少按键布局")?;
            let layout: input_profile::Layout =
                serde_json::from_value(value).map_err(|e| format!("按键布局无效：{e}"))?;
            let game = request.game.as_deref();
            let profile = input_profile::save_layout(store.root(), game, &layout).map_err(err)?;
            input_profile_reply(game, &profile, stored_source(game))
        }
        // 「恢复默认」 of the layout: positions, sizes and opacity back to the fallback profile's.
        "resetInputLayout" => {
            let game = request.game.as_deref();
            input_profile::reset_layout(store.root(), game).map_err(err)?;
            let (profile, source) = input_profile::load(store.root(), game).map_err(err)?;
            input_profile_reply(game, &profile, source)
        }
        "perfSample" => {
            let at_ms = request.at_ms.ok_or("缺少时间")?;
            let proc_root = Path::new("/proc");
            let sys_root = Path::new("/sys");
            let status_line = request.status_line.as_deref();
            let cur = perf::sample(proc_root, sys_root, at_ms, status_line);
            let mut reading = match request.prev.clone() {
                Some(prev) => {
                    let prev: perf::Sample =
                        serde_json::from_value(prev).map_err(|e| format!("采样无效：{e}"))?;
                    perf::Reading::between(&prev, &cur, request.cpus.unwrap_or(1).max(1))
                }
                None => perf::Reading::from_gpu_sample(&cur),
            };
            reading.enrich_telemetry(proc_root, sys_root, status_line);
            reading.apply_android_thermals(
                request.battery_temp_c,
                request.thermal_headroom,
                request.thermal_status,
            );
            json!({ "sample": cur, "reading": reading })
        }
        other => return Err(format!("未知操作 {other}")),
    };
    Ok(response.to_string())
}

/// `inputProfile` reply: `game`, `source` (`game` / `default` / `builtIn`), the stored `profile`,
/// the resolved `controls` and `remapCodes` (physical key code → sent key code, as strings).
fn input_profile_reply(
    game: Option<&str>,
    profile: &input_profile::InputProfile,
    source: input_profile::ProfileSource,
) -> Value {
    let remap: serde_json::Map<String, Value> = profile
        .remap_codes()
        .into_iter()
        .map(|(from, to)| (from.to_string(), json!(to)))
        .collect();
    json!({ "game": game, "source": source.name(), "profile": profile,
            "controls": profile.resolved_controls(), "remapCodes": remap })
}

/// Where [`input_profile::save_layout`] stored the profile.
fn stored_source(game: Option<&str>) -> input_profile::ProfileSource {
    match game {
        Some(_) => input_profile::ProfileSource::Game,
        None => input_profile::ProfileSource::Default,
    }
}

#[cfg(test)]
#[path = "components_api_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "components_setup_tests.rs"]
mod setup_tests;

#[cfg(test)]
#[path = "components_setup_bundle_tests.rs"]
mod setup_bundle_tests;

#[cfg(test)]
#[path = "components_refetch_tests.rs"]
mod refetch_tests;

#[cfg(test)]
#[path = "components_input_layout_tests.rs"]
mod input_layout_tests;

#[cfg(test)]
#[path = "components_session_active_tests.rs"]
mod session_active_tests;
