//! A game's [`GameConfig`] overrides store defaults at session pin time.
//!
//! Profiles use `games/<profile>/<game>.json`. Steam client and direct launches
//! share `games/steam/<appid>.json`. Missing keys inherit the active components,
//! translator, translation layers and Wine prefix for that profile.
//!
//! [`crate::store::Store::pin_session_for`] fixes the component snapshot, guest
//! environment and prefix DLLs for the session.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ComponentError, Result};
use crate::manifest::{Catalog, Slot, safe_name};
use crate::session::GuestProfile;
use crate::store::{State, Store, remove_if_present, write_atomic};
use crate::tier::GpuTier;

/// Which x86-64 translator runs the game's x86 programs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TranslatorChoice {
    /// For x86 programs: FEX when an x86Emulator component is active, otherwise the rootfs's
    /// Box64 (checked at launch). Native ARM64 programs run without either translator.
    #[default]
    Auto,
    /// Box64 from the rootfs; no FEX is pinned or substituted if Box64 is unavailable.
    Box64,
    /// The pinned FEX; an actual x86 launch refuses to start without its runtime components.
    Fex,
}

/// Translator preset for performance and compatibility.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TranslatorPreset {
    /// The translator's own defaults: no variables are set.
    #[default]
    Default,
    Performance,
    Compatibility,
    Stable,
}

/// Translator that actually runs, after [`TranslatorChoice::Auto`] is resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Translator {
    Box64,
    Fex,
}

/// Thermal/performance scheduling bias for the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PerfProfile {
    /// Balanced frame stability and sustained thermals (default).
    #[default]
    Balanced,
    /// Maximum sustained clocks, aggressive FEX/Box64 fast-paths, wider thermal envelope.
    Performance,
    /// Conservative power/thermal target for longer handheld battery life.
    Battery,
}

/// Wine kernel/userspace synchronization backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WineSyncMode {
    /// Leave Wine/Proton's own default unchanged.
    #[default]
    Auto,
    Esync,
    Fsync,
    Ntsync,
    Disabled,
}

/// CPU cluster scheduling hint for big.LITTLE and all-big-core ARM64 SoCs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CpuAffinityMode {
    #[default]
    Auto,
    /// Prefer prime + big performance cores, keeping efficiency cores free for host/compositor.
    PerformanceCores,
    /// Allow game threads across all online cores.
    AllCores,
}

/// Single-pass GLES2 compositor spatial upscaling mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresentUpscaleMode {
    /// Enable CAS sharpening automatically when `render_scale < 100`.
    #[default]
    Auto,
    /// Explicitly disable spatial upscaling and sharpening.
    Off,
    /// Single-pass Contrast Adaptive Sharpening (CAS).
    Cas,
    /// Clean-room direction-adaptive spatial upscaler (EASU 12-tap + contrast-clamped RCAS).
    Fsr1,
}

/// Frame generation saved in a game profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameGenMode {
    /// Present guest frames without interpolation.
    #[default]
    #[serde(rename = "off")]
    Off,
    /// Request one midpoint between guest frames.
    #[serde(rename = "2x")]
    X2,
    /// Follow the display refresh rate. Older profiles spell this mode `3x`.
    #[serde(rename = "auto", alias = "adaptive", alias = "3x")]
    Adaptive,
}

/// DXVK DXGI GPU identity spoof profile for games rejecting mobile/PanVK/Turnip PCI IDs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpuSpoofProfile {
    #[default]
    Native,
    NvidiaRtx3060,
    NvidiaGtx1060,
    AmdRx6600,
}

impl GpuSpoofProfile {
    pub fn dxgi_pairs(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Native => &[],
            Self::NvidiaRtx3060 => &[
                ("dxgi.customVendorId", "10de"),
                ("dxgi.customDeviceId", "2504"),
                ("dxgi.customDeviceDesc", "NVIDIA GeForce RTX 3060"),
            ],
            Self::NvidiaGtx1060 => &[
                ("dxgi.customVendorId", "10de"),
                ("dxgi.customDeviceId", "1c03"),
                ("dxgi.customDeviceDesc", "NVIDIA GeForce GTX 1060 6GB"),
            ],
            Self::AmdRx6600 => &[
                ("dxgi.customVendorId", "1002"),
                ("dxgi.customDeviceId", "73ff"),
                ("dxgi.customDeviceDesc", "AMD Radeon RX 6600"),
            ],
        }
    }

    /// Optional Vulkan-layer physical device identity spoof variables consumed by
    /// `liblunet-vk-host.so` (`vk_bridge_host.c`), covering Vulkan/Zink/OpenGL apps too.
    pub fn vk_spoof_env(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Native => &[],
            Self::NvidiaRtx3060 => &[
                ("LUNET_VK_SPOOF_VENDOR_ID", "0x10de"),
                ("LUNET_VK_SPOOF_DEVICE_ID", "0x2504"),
                ("LUNET_VK_SPOOF_DEVICE_NAME", "NVIDIA GeForce RTX 3060"),
            ],
            Self::NvidiaGtx1060 => &[
                ("LUNET_VK_SPOOF_VENDOR_ID", "0x10de"),
                ("LUNET_VK_SPOOF_DEVICE_ID", "0x1c03"),
                ("LUNET_VK_SPOOF_DEVICE_NAME", "NVIDIA GeForce GTX 1060 6GB"),
            ],
            Self::AmdRx6600 => &[
                ("LUNET_VK_SPOOF_VENDOR_ID", "0x1002"),
                ("LUNET_VK_SPOOF_DEVICE_ID", "0x73ff"),
                ("LUNET_VK_SPOOF_DEVICE_NAME", "AMD Radeon RX 6600"),
            ],
        }
    }
}

/// DXVK HUD preset mapped to `DXVK_HUD`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DxvkHudMode {
    #[default]
    Auto,
    Off,
    Fps,
    Compact,
    Full,
}

/// Target Windows version reported by the Wine prefix (`LUNET_WINE_WINVER`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WineWindowsVersion {
    #[default]
    Auto,
    Win7,
    Win10,
    Win11,
}

/// Smart adapts the guest desktop to the launch window. The other modes keep the
/// configured desktop size and only change how its pixels reach the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DisplayMode {
    Smart,
    Fit,
    Crop,
    Stretch,
}

fn yes() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Overrides of one game. `GameConfig::default()` changes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GameConfig {
    #[serde(default, skip_serializing_if = "is_default")]
    pub translator: TranslatorChoice,
    #[serde(default, skip_serializing_if = "is_default")]
    pub preset: TranslatorPreset,
    /// Installed component to use per slot instead of the store selection (e.g. another
    /// Turnip build, a DXVK version, or a rootfs variant of the session type).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<Slot, String>,
    /// DXVK (D3D9–11) for this game; off removes its DLLs and overrides from the session.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub dxvk: bool,
    /// VKD3D-Proton (D3D12) for this game.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub vkd3d: bool,
    /// Use a separate Wine prefix for this game.
    #[serde(default, skip_serializing_if = "is_default")]
    pub separate_prefix: bool,
    /// Extra environment, applied after the preset (so it overrides preset values).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Saved desktop size `<width>x<height>`. Smart uses its height and computes
    /// the width at launch, leaving the fixed size intact for other modes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Absent on older records. Preserve existing explicit resolutions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_mode: Option<DisplayMode>,
    /// Compositor & DXVK frame-rate ceiling (`15..=240`; `None` = uncapped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps_limit: Option<u32>,
    /// Thermal / performance bias for the session (`balanced` / `performance` / `battery`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub perf_profile: PerfProfile,
    /// Wine synchronization mode (`auto` / `esync` / `fsync` / `ntsync` / `disabled`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub sync_mode: WineSyncMode,
    /// Guest render scale percentage (`50..=100`; `None` = 100% native).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_scale: Option<u32>,
    /// Adreno Turnip `TU_DEBUG=sysmem` toggle (`None` = driver default; ignored on non-Adreno tiers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turnip_sysmem: Option<bool>,
    /// Mali PanVK `PANVK_DEBUG=noafbc` toggle (`None` = driver default; ignored on non-Mali tiers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panvk_noafbc: Option<bool>,
    /// CPU cluster affinity hint (`auto` / `performanceCores` / `allCores`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub cpu_affinity: CpuAffinityMode,
    /// Single-pass GLES2 spatial upscaler (`auto` / `off` / `cas` / `fsr1`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub upscale_mode: PresentUpscaleMode,
    /// Host-side GPU optical-flow frame generation (`off` / `2x` / `3x`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub frame_gen: FrameGenMode,
    /// DXVK DXGI GPU identity spoof (`native` / `nvidiaRtx3060` / `nvidiaGtx1060` / `amdRx6600`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub gpu_spoof: GpuSpoofProfile,
    /// DXVK HUD preset (`auto` / `off` / `fps` / `compact` / `full`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub dxvk_hud: DxvkHudMode,
    /// Per-game Wine Windows version (`auto` / `win7` / `win10` / `win11`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub windows_version: WineWindowsVersion,
    /// Explicit DXVK async shader compilation toggle (`DXVK_ASYNC`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dxvk_async: Option<bool>,
    /// Replay this game's existing Steam pipeline capture before Wine startup.
    #[serde(default, skip_serializing_if = "is_default")]
    pub shader_warmup: bool,
    /// Launch Easy Anti-Cheat games offline via `EasyAntiCheat/settings.json` when supported
    /// (default `true`; online modes requiring EAC remain unavailable).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub eac_offline: bool,
}

/// Environment variable carrying the per-game Wine desktop size to `lunet-wine`.
pub const RESOLUTION_ENV: &str = "LUNET_RESOLUTION";
/// Environment variable carrying the per-game compositor FPS ceiling.
pub const FPS_LIMIT_ENV: &str = "LUNET_FPS_LIMIT";
/// Environment variable carrying the per-game guest render scale factor (`0.50..=1.00`).
pub const RENDER_SCALE_ENV: &str = "LUNET_GUEST_RENDER_SCALE";
/// Environment variable toggling clean-room offline launch for EAC-bundled games (`"1"` default).
pub const EAC_OFFLINE_ENV: &str = "LUNET_EAC_OFFLINE";
/// Environment variable carrying the single-pass spatial upscaler mode (`off` | `cas` | `fsr1`).
pub const UPSCALE_ENV: &str = "LUNET_PRESENT_UPSCALE";
/// Environment variable carrying the host-side optical-flow frame generation mode (`off` | `2x` | `3x`).
pub const FRAME_GEN_ENV: &str = "LUNET_FRAME_GEN";
/// Environment variable carrying the performance/thermal profile name.
pub const PERF_PROFILE_ENV: &str = "LUNET_PERF_PROFILE";
/// Environment variable carrying the CPU affinity scheduling hint.
pub const CPU_AFFINITY_ENV: &str = "LUNET_CPU_AFFINITY";
/// Environment variable carrying the per-game Wine Windows version (`win7` | `win10` | `win11`).
pub const WINE_WINVER_ENV: &str = "LUNET_WINE_WINVER";

pub const MIN_FPS_LIMIT: u32 = 15;
pub const MAX_FPS_LIMIT: u32 = 240;
pub const MIN_RENDER_SCALE_PCT: u32 = 50;
pub const MAX_RENDER_SCALE_PCT: u32 = 100;

/// `(width, height)` of a `<w>x<h>` size within 320x240 ..= 7680x4320.
pub fn parse_resolution(value: &str) -> Option<(u32, u32)> {
    let (w, h) = value.split_once('x')?;
    let digits = |v: &str| !v.is_empty() && v.len() <= 4 && v.bytes().all(|b| b.is_ascii_digit()) && !v.starts_with('0');
    if !digits(w) || !digits(h) {
        return None;
    }
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    ((320..=7680).contains(&w) && (240..=4320).contains(&h)).then_some((w, h))
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            translator: TranslatorChoice::Auto,
            preset: TranslatorPreset::Default,
            components: BTreeMap::new(),
            dxvk: true,
            vkd3d: true,
            separate_prefix: false,
            env: BTreeMap::new(),
            resolution: None,
            display_mode: None,
            fps_limit: None,
            perf_profile: PerfProfile::Balanced,
            sync_mode: WineSyncMode::Auto,
            render_scale: None,
            turnip_sysmem: None,
            panvk_noafbc: None,
            cpu_affinity: CpuAffinityMode::Auto,
            upscale_mode: PresentUpscaleMode::Auto,
            frame_gen: FrameGenMode::Off,
            gpu_spoof: GpuSpoofProfile::Native,
            dxvk_hud: DxvkHudMode::Auto,
            windows_version: WineWindowsVersion::Auto,
            dxvk_async: None,
            shader_warmup: false,
            eac_offline: true,
        }
    }
}

/// Keys the component injection and the launcher own; a game may not replace them.
const RESERVED_KEYS: &[&str] = &[
    "WINEPREFIX",
    "WINEDLLOVERRIDES",
    "VK_ICD_FILENAMES",
    "VK_DRIVER_FILES",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "PATH",
    "HOME",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "FEX_ROOTFS",
    "FEX_APP_CONFIG_LOCATION",
];
const RESERVED_PREFIXES: &[&str] = &["LUNET_", "PROOT_"];
const MAX_ENV: usize = 64;
const MAX_VALUE: usize = 1024;

fn invalid(message: impl Into<String>) -> ComponentError {
    ComponentError::InvalidGameConfig(message.into())
}

/// Preserve the user's DXVK entries in order. For missing keys the first default wins.
pub fn merge_dxvk_config(existing: Option<&str>, defaults: &[(&str, &str)]) -> String {
    let mut keys = Vec::new();
    let mut config = String::new();
    for item in existing.unwrap_or_default().split(';').map(str::trim) {
        if item.is_empty() {
            continue;
        }
        if let Some((key, _)) = item.split_once('=') {
            keys.push(key.trim());
        }
        if !config.is_empty() {
            config.push_str("; ");
        }
        config.push_str(item);
    }
    for &(key, value) in defaults {
        if keys.iter().any(|seen| seen.eq_ignore_ascii_case(key.trim())) {
            continue;
        }
        keys.push(key.trim());
        if !config.is_empty() {
            config.push_str("; ");
        }
        config.push_str(key);
        config.push_str(" = ");
        config.push_str(value);
    }
    config
}

fn valid_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    key.len() <= 128
        && bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl GameConfig {
    pub fn effective_display_mode(&self) -> DisplayMode {
        self.display_mode.unwrap_or(if self.resolution.is_some() {
            DisplayMode::Fit
        } else {
            DisplayMode::Smart
        })
    }

    /// Shape checks that need no catalog: environment keys/values, slots that belong to the
    /// session type, and contradicting choices.
    pub fn validate(&self, profile: GuestProfile) -> Result<()> {
        if self.env.len() > MAX_ENV {
            return Err(invalid(format!("环境变量最多 {MAX_ENV} 个")));
        }
        for (key, value) in &self.env {
            if !valid_key(key) {
                return Err(invalid(format!("环境变量名非法：{key:?}")));
            }
            if RESERVED_KEYS.contains(&key.as_str()) || RESERVED_PREFIXES.iter().any(|p| key.starts_with(p)) {
                return Err(invalid(format!("环境变量 {key} 由 Lunet 管理，不能按游戏覆盖")));
            }
            if value.len() > MAX_VALUE || value.contains(['\0', '\n', '\r']) {
                return Err(invalid(format!("环境变量 {key} 的值非法")));
            }
        }
        for (slot, id) in &self.components {
            if *slot == Slot::SteamProton {
                return Err(invalid("Steam 兼容工具由 Steam 管理，不能作为游戏会话组件绑定"));
            }
            if slot.is_rootfs() && *slot != profile.rootfs_slot() {
                return Err(invalid(format!("{} 会话不能使用 {} 槽位的 rootfs", profile.name(), slot.name())));
            }
            if !safe_name(id, 64) {
                return Err(invalid(format!("组件 id 非法：{id:?}")));
            }
        }
        if self.translator == TranslatorChoice::Box64
            && (self.components.contains_key(&Slot::X86Emulator)
                || self.components.contains_key(&Slot::FexRootfs)
                || self.components.contains_key(&Slot::FexRootfsDir))
        {
            return Err(invalid("选择了 box64，却又指定了 FEX 组件（x86Emulator / fexRootfs）"));
        }
        if let Some(size) = &self.resolution
            && parse_resolution(size).is_none()
        {
            return Err(invalid(format!("分辨率格式应为 宽x高（320x240 到 7680x4320）：{size:?}")));
        }
        if !self.dxvk && self.components.contains_key(&Slot::Dxvk) {
            return Err(invalid("关闭了 DXVK，却又指定了 DXVK 组件"));
        }
        if !self.vkd3d && self.components.contains_key(&Slot::Vkd3d) {
            return Err(invalid("关闭了 VKD3D-Proton，却又指定了 VKD3D 组件"));
        }
        if let Some(fps) = self.fps_limit
            && !(MIN_FPS_LIMIT..=MAX_FPS_LIMIT).contains(&fps)
        {
            return Err(invalid(format!("帧率上限须在 {MIN_FPS_LIMIT} 到 {MAX_FPS_LIMIT} 之间：{fps}")));
        }
        if let Some(scale) = self.render_scale
            && !(MIN_RENDER_SCALE_PCT..=MAX_RENDER_SCALE_PCT).contains(&scale)
        {
            return Err(invalid(format!(
                "渲染缩放须在 {MIN_RENDER_SCALE_PCT}% 到 {MAX_RENDER_SCALE_PCT}% 之间：{scale}"
            )));
        }
        Ok(())
    }

    /// Component the game pins for `slot`, checked against catalog, state and tier.
    pub(crate) fn component_for(&self, catalog: &Catalog, state: &State, tier: GpuTier, slot: Slot) -> Result<Option<String>> {
        let Some(id) = self.components.get(&slot) else { return Ok(None) };
        let manifest = catalog.get(id)?;
        if manifest.slot != slot {
            return Err(invalid(format!("组件 {id} 不属于 {} 槽位", slot.name())));
        }
        if !manifest.supports(tier) {
            return Err(ComponentError::IncompatibleTier(id.clone()));
        }
        if !state.installed.get(id).is_some_and(|i| i.slot == slot && i.sha256 == manifest.sha256) {
            return Err(ComponentError::NotInstalled(id.clone()));
        }
        Ok(Some(id.clone()))
    }

    /// Whether the session keeps `slot` at all (translation layers or the emulator switched off).
    pub(crate) fn keeps(&self, slot: Slot) -> bool {
        match slot {
            Slot::Dxvk => self.dxvk,
            Slot::Vkd3d => self.vkd3d,
            Slot::X86Emulator | Slot::FexRootfs | Slot::FexRootfsDir => {
                self.translator != TranslatorChoice::Box64
            }
            // Smoke payload is never required for a PlaySession; keep it off game pins.
            Slot::SmokeHello => false,
            _ => true,
        }
    }

    /// Environment of the game for the translator that runs: preset first, then structured
    /// tuning options, then the game's own variables (which win). Variables of the other
    /// translator are left out.
    pub fn env_for(&self, translator: Option<Translator>) -> Vec<(String, String)> {
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        if let Some(t) = translator {
            for &(k, v) in preset_env(t, self.preset) {
                out.insert(k.to_owned(), v.to_owned());
            }
            if t == Translator::Fex && self.perf_profile == PerfProfile::Performance {
                out.entry("FEX_SMALLTSCSCALE".to_owned()).or_insert_with(|| "1".to_owned());
                out.entry("FEX_HALFBARRIERTSOENABLED".to_owned()).or_insert_with(|| "0".to_owned());
            }
        }
        if let Some(fps) = self.fps_limit.filter(|f| (MIN_FPS_LIMIT..=MAX_FPS_LIMIT).contains(f)) {
            let s = fps.to_string();
            out.insert(FPS_LIMIT_ENV.to_owned(), s.clone());
            out.insert("DXVK_FRAME_RATE".to_owned(), s.clone());
            out.insert("VKD3D_FRAME_RATE".to_owned(), s);
        }
        if let Some(scale) = self
            .render_scale
            .filter(|s| (MIN_RENDER_SCALE_PCT..=MAX_RENDER_SCALE_PCT).contains(s))
        {
            out.insert(RENDER_SCALE_ENV.to_owned(), format!("{:.2}", f64::from(scale) / 100.0));
            if scale < MAX_RENDER_SCALE_PCT && self.upscale_mode == PresentUpscaleMode::Auto {
                // Pair sub-native render scale with single-pass GPU CAS sharpening automatically
                // (zero extra render passes; explicit upscale_mode or LUNET_PRESENT_SHARPEN wins).
                out.entry("LUNET_PRESENT_SHARPEN".to_owned())
                    .or_insert_with(|| "0.55".to_owned());
            }
        }
        match self.upscale_mode {
            PresentUpscaleMode::Auto => {}
            PresentUpscaleMode::Off => {
                out.insert(UPSCALE_ENV.to_owned(), "off".to_owned());
                out.insert("LUNET_PRESENT_SHARPEN".to_owned(), "off".to_owned());
            }
            PresentUpscaleMode::Cas => {
                out.insert(UPSCALE_ENV.to_owned(), "cas".to_owned());
                out.entry("LUNET_PRESENT_SHARPEN".to_owned())
                    .or_insert_with(|| "0.55".to_owned());
            }
            PresentUpscaleMode::Fsr1 => {
                out.insert(UPSCALE_ENV.to_owned(), "fsr1".to_owned());
                out.entry("LUNET_PRESENT_SHARPEN".to_owned())
                    .or_insert_with(|| "0.45".to_owned());
            }
        }
        match self.frame_gen {
            FrameGenMode::Off => {}
            FrameGenMode::X2 => {
                out.insert(FRAME_GEN_ENV.to_owned(), "2x".to_owned());
            }
            FrameGenMode::Adaptive => {
                out.insert(FRAME_GEN_ENV.to_owned(), "auto".to_owned());
            }
        }
        match self.perf_profile {
            PerfProfile::Balanced => {}
            PerfProfile::Performance => {
                out.insert(PERF_PROFILE_ENV.to_owned(), "performance".to_owned());
            }
            PerfProfile::Battery => {
                out.insert(PERF_PROFILE_ENV.to_owned(), "battery".to_owned());
            }
        }
        match self.sync_mode {
            WineSyncMode::Auto => {}
            WineSyncMode::Esync => {
                out.insert("WINEESYNC".to_owned(), "1".to_owned());
                out.insert("WINEFSYNC".to_owned(), "0".to_owned());
                out.insert("PROTON_USE_NTSYNC".to_owned(), "0".to_owned());
            }
            WineSyncMode::Fsync => {
                out.insert("WINEESYNC".to_owned(), "0".to_owned());
                out.insert("WINEFSYNC".to_owned(), "1".to_owned());
                out.insert("PROTON_USE_NTSYNC".to_owned(), "0".to_owned());
            }
            WineSyncMode::Ntsync => {
                out.insert("WINEESYNC".to_owned(), "0".to_owned());
                out.insert("WINEFSYNC".to_owned(), "0".to_owned());
                out.insert("PROTON_USE_NTSYNC".to_owned(), "1".to_owned());
            }
            WineSyncMode::Disabled => {
                out.insert("WINEESYNC".to_owned(), "0".to_owned());
                out.insert("WINEFSYNC".to_owned(), "0".to_owned());
                out.insert("PROTON_USE_NTSYNC".to_owned(), "0".to_owned());
            }
        }
        match self.cpu_affinity {
            CpuAffinityMode::Auto => {}
            CpuAffinityMode::PerformanceCores => {
                out.insert(CPU_AFFINITY_ENV.to_owned(), "performanceCores".to_owned());
            }
            CpuAffinityMode::AllCores => {
                out.insert(CPU_AFFINITY_ENV.to_owned(), "allCores".to_owned());
            }
        }
        match self.dxvk_hud {
            DxvkHudMode::Auto => {}
            DxvkHudMode::Off => {
                out.insert("DXVK_HUD".to_owned(), "0".to_owned());
            }
            DxvkHudMode::Fps => {
                out.insert("DXVK_HUD".to_owned(), "fps".to_owned());
            }
            DxvkHudMode::Compact => {
                out.insert("DXVK_HUD".to_owned(), "fps,frametimes,gpuload,memory".to_owned());
            }
            DxvkHudMode::Full => {
                out.insert("DXVK_HUD".to_owned(), "full".to_owned());
            }
        }
        if let Some(async_on) = self.dxvk_async {
            out.insert("DXVK_ASYNC".to_owned(), if async_on { "1" } else { "0" }.to_owned());
        }
        if self.shader_warmup {
            out.insert("LUNET_SHADER_WARMUP".into(), "1".into());
        }
        if !self.eac_offline {
            out.insert(EAC_OFFLINE_ENV.to_owned(), "0".to_owned());
        }
        match self.windows_version {
            WineWindowsVersion::Auto => {}
            WineWindowsVersion::Win7 => {
                out.insert(WINE_WINVER_ENV.to_owned(), "win7".to_owned());
            }
            WineWindowsVersion::Win10 => {
                out.insert(WINE_WINVER_ENV.to_owned(), "win10".to_owned());
            }
            WineWindowsVersion::Win11 => {
                out.insert(WINE_WINVER_ENV.to_owned(), "win11".to_owned());
            }
        }
        for (k, v) in &self.env {
            out.insert(k.clone(), v.clone());
        }
        let spoof_pairs = self.gpu_spoof.dxgi_pairs();
        if !spoof_pairs.is_empty() {
            let existing = out.get("DXVK_CONFIG").map(String::as_str);
            let merged = merge_dxvk_config(existing, spoof_pairs);
            out.insert("DXVK_CONFIG".to_owned(), merged);
        }
        for (k, v) in self.gpu_spoof.vk_spoof_env() {
            out.entry((*k).to_owned()).or_insert_with(|| (*v).to_owned());
        }
        if let Some(size) = self.resolution.as_ref().filter(|s| parse_resolution(s).is_some()) {
            out.insert(RESOLUTION_ENV.to_owned(), size.clone());
        }
        let foreign = match translator {
            Some(Translator::Fex) => Some("BOX64_"),
            Some(Translator::Box64) => Some("FEX_"),
            None => None,
        };
        out.into_iter().filter(|(k, _)| foreign.is_none_or(|p| !k.starts_with(p))).collect()
    }

    /// [`Self::env_for`] extended with GPU-tier-scoped driver tuning (`TU_DEBUG` only on Adreno,
    /// `PANVK_DEBUG` only on Mali) without leaking vendor flags across SoCs.
    pub fn env_for_tier(&self, translator: Option<Translator>, tier: GpuTier) -> Vec<(String, String)> {
        let mut out = self.env_for(translator);
        let (key, value) = match tier {
            GpuTier::AdrenoA8xx | GpuTier::AdrenoA7xx | GpuTier::AdrenoA6xx
                if self.turnip_sysmem == Some(true) => ("TU_DEBUG", "sysmem"),
            GpuTier::Mali if self.panvk_noafbc == Some(true) => ("PANVK_DEBUG", "noafbc"),
            _ => return out,
        };
        if !out.iter().any(|(k, _)| k == key) {
            out.push((key.to_owned(), value.to_owned()));
        }
        out
    }
}

/// Documented FEX config options (as `FEX_<OPTION>` variables) and Box64 dynarec switches.
pub fn preset_env(translator: Translator, preset: TranslatorPreset) -> &'static [(&'static str, &'static str)] {
    use TranslatorPreset::*;
    match (translator, preset) {
        (_, Default) => &[],
        (Translator::Fex, Performance) => &[("FEX_TSOENABLED", "0"), ("FEX_MULTIBLOCK", "1"), ("FEX_X87REDUCEDPRECISION", "1")],
        (Translator::Fex, Compatibility) => &[("FEX_TSOENABLED", "1"), ("FEX_MULTIBLOCK", "1"), ("FEX_X87REDUCEDPRECISION", "0")],
        (Translator::Fex, Stable) => &[("FEX_TSOENABLED", "1"), ("FEX_MULTIBLOCK", "0"), ("FEX_X87REDUCEDPRECISION", "0")],
        (Translator::Box64, Performance) => &[
            ("BOX64_DYNAREC_BIGBLOCK", "2"),
            ("BOX64_DYNAREC_STRONGMEM", "0"),
            ("BOX64_DYNAREC_SAFEFLAGS", "0"),
            ("BOX64_DYNAREC_FASTNAN", "1"),
            ("BOX64_DYNAREC_FASTROUND", "1"),
        ],
        (Translator::Box64, Compatibility) => &[
            ("BOX64_DYNAREC_BIGBLOCK", "1"),
            ("BOX64_DYNAREC_STRONGMEM", "1"),
            ("BOX64_DYNAREC_SAFEFLAGS", "1"),
            ("BOX64_DYNAREC_FASTNAN", "0"),
            ("BOX64_DYNAREC_FASTROUND", "0"),
        ],
        (Translator::Box64, Stable) => &[
            ("BOX64_DYNAREC_BIGBLOCK", "0"),
            ("BOX64_DYNAREC_STRONGMEM", "2"),
            ("BOX64_DYNAREC_SAFEFLAGS", "2"),
            ("BOX64_DYNAREC_FASTNAN", "0"),
            ("BOX64_DYNAREC_FASTROUND", "0"),
            ("BOX64_DYNAREC_CALLRET", "0"),
        ],
    }
}

fn check_game(game: &str) -> Result<()> {
    if safe_name(game, 64) { Ok(()) } else { Err(invalid(format!("游戏 id 非法：{game:?}"))) }
}

/// Steam AppID shape, as `steam://rungameid/<id>` takes it: a positive integer without sign or
/// leading zero (`lunet_core::play_session::steam_app_id`).
fn is_steam_app_id(game: &str) -> bool {
    !game.starts_with(['0', '+']) && game.parse::<u64>().is_ok_and(|id| id > 0)
}

/// Whether `profile`'s record of `game` is the one shared per Steam AppID: the Steam client
/// (`steam` sessions) and a direct launch of the installed game (`steamDirect`, a `vkcube`
/// session) read and write the same settings.
fn shares_steam_app(profile: GuestProfile, game: &str) -> bool {
    matches!(profile, GuestProfile::Steam | GuestProfile::Vkcube) && is_steam_app_id(game)
}

/// Rootfs slot of the other session type sharing a Steam AppID record: a pin of it stays in the
/// record but is not part of `profile`'s view (each type boots its own rootfs variant).
fn shared_other_rootfs(profile: GuestProfile) -> Slot {
    match profile {
        GuestProfile::Steam => GuestProfile::Vkcube.rootfs_slot(),
        GuestProfile::Vkcube | GuestProfile::Desktop => GuestProfile::Steam.rootfs_slot(),
    }
}

/// A stored record as written (no per-type view, not validated); `None` without a file.
fn read_game_config(path: &Path) -> Result<Option<GameConfig>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| invalid(e.to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl Store {
    fn games_path(&self, profile: GuestProfile, game: &str) -> PathBuf {
        self.root().join("games").join(profile.name()).join(format!("{game}.json"))
    }

    /// Where `profile`'s overrides of `game` are written: `games/steam/<appid>.json` for a Steam
    /// AppID of the Steam client or of a direct launch, `games/<profile>/<game>.json` otherwise.
    fn game_config_path(&self, profile: GuestProfile, game: &str) -> PathBuf {
        if shares_steam_app(profile, game) {
            self.games_path(GuestProfile::Steam, game)
        } else {
            self.games_path(profile, game)
        }
    }

    /// The direct launch's own record from before the AppID record was shared
    /// (`games/vkcube/<appid>.json`): read while the shared one is absent, carried into it by the
    /// next save, removed together with it.
    fn legacy_game_config_path(&self, profile: GuestProfile, game: &str) -> Option<PathBuf> {
        shares_steam_app(profile, game).then(|| self.games_path(GuestProfile::Vkcube, game))
    }

    /// The record `profile` reads for `game`: the shared one, else the legacy one.
    fn stored_game_config(&self, profile: GuestProfile, game: &str) -> Result<Option<GameConfig>> {
        if let Some(config) = read_game_config(&self.game_config_path(profile, game))? {
            return Ok(Some(config));
        }
        match self.legacy_game_config_path(profile, game) {
            Some(legacy) => read_game_config(&legacy),
            None => Ok(None),
        }
    }

    /// The game's overrides; `None` when it has none (it inherits every default). A Steam AppID
    /// reads the same record from the Steam client and from a direct launch.
    pub fn game_config(&self, profile: GuestProfile, game: &str) -> Result<Option<GameConfig>> {
        check_game(game)?;
        let Some(mut config) = self.stored_game_config(profile, game)? else {
            return Ok(None);
        };
        if shares_steam_app(profile, game) {
            config.components.remove(&shared_other_rootfs(profile));
        }
        config.validate(profile)?;
        Ok(Some(config))
    }

    /// Validate and store the game's overrides atomically (a failed write keeps the old file).
    /// For a Steam AppID the shared record keeps the other session type's rootfs pin, and the
    /// legacy direct-launch record it was read from is removed once the shared one holds it.
    pub fn save_game_config(&self, profile: GuestProfile, game: &str, config: &GameConfig) -> Result<()> {
        check_game(game)?;
        config.validate(profile)?;
        let path = self.game_config_path(profile, game);
        let mut record = config.clone();
        let legacy = self.legacy_game_config_path(profile, game);
        let shared_existed = fs::symlink_metadata(&path).is_ok();
        if legacy.is_some() {
            let other = shared_other_rootfs(profile);
            // An unreadable old record is replaced, as before; it then has no pin to keep.
            let kept = self.stored_game_config(profile, game).ok().flatten().and_then(|c| c.components.get(&other).cloned());
            if let Some(id) = kept {
                record.components.insert(other, id);
            }
        }
        fs::create_dir_all(path.parent().expect("config has parent"))?;
        write_atomic(&path, &serde_json::to_vec_pretty(&record)?)?;
        // Without a shared record the caller read (and changed) the legacy one: it now lives on in
        // the shared record. A legacy record next to an existing shared one is left alone.
        if !shared_existed && let Some(legacy) = legacy {
            remove_if_present(&legacy)?;
        }
        Ok(())
    }

    /// Drop the game's overrides; it inherits the defaults again. Its own prefix is kept.
    pub fn remove_game_config(&self, profile: GuestProfile, game: &str) -> Result<()> {
        check_game(game)?;
        remove_if_present(&self.game_config_path(profile, game))?;
        if let Some(legacy) = self.legacy_game_config_path(profile, game) {
            remove_if_present(&legacy)?;
        }
        Ok(())
    }
}

/// Wine prefix of a session: the session type's shared prefix, or the game's own one next to it
/// (`prefixes/<profile>.games/<game>`, never inside another prefix).
pub fn session_prefix_dir(store_root: &Path, profile: GuestProfile, game: Option<(&str, &GameConfig)>) -> PathBuf {
    match game {
        Some((id, config)) if config.separate_prefix => {
            store_root.join("prefixes").join(format!("{}.games", profile.name())).join(id)
        }
        _ => crate::wine_prefix::prefix_dir(store_root, profile),
    }
}

/// Own-prefix directories a reset of `game` must consider. A Steam AppID of the Steam
/// client or a direct launch uses both `prefixes/steam.games/<id>` and
/// `prefixes/vkcube.games/<id>`; any other game uses only `prefixes/<profile>.games/<id>`.
pub fn reset_game_prefix_dirs(
    store_root: &Path,
    profile: GuestProfile,
    game: &str,
) -> Vec<(GuestProfile, PathBuf)> {
    let own = GameConfig { separate_prefix: true, ..GameConfig::default() };
    if shares_steam_app(profile, game) {
        [GuestProfile::Steam, GuestProfile::Vkcube]
            .into_iter()
            .map(|p| (p, session_prefix_dir(store_root, p, Some((game, &own)))))
            .collect()
    } else {
        vec![(profile, session_prefix_dir(store_root, profile, Some((game, &own))))]
    }
}

#[cfg(test)]
#[path = "steam_app_config_tests.rs"]
mod steam_app_config_tests;
