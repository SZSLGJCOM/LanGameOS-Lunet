//! Versioned component catalog and download-source configuration.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{ComponentError, Result};
use crate::tier::GpuTier;

/// Catalog/manifest schema understood by this build. Bump on any incompatible field change.
pub const SCHEMA_VERSION: u32 = 1;
/// Upper bound for one payload; guards size fields against garbage before any disk work.
pub const MAX_COMPONENT_BYTES: u64 = 16 << 30;
/// Upper bound for `unpackedSize`; same purpose as [`MAX_COMPONENT_BYTES`].
pub const MAX_UNPACKED_BYTES: u64 = 64 << 30;

/// The slot a component fills. At most one component per slot is selected at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Slot {
    /// Base rootfs (vkcube and other native aarch64 guests).
    Rootfs,
    /// Steam rootfs variant (`steamos-x86`: x86 libraries, x86 bash, optional box64).
    RootfsSteam,
    VulkanDriver,
    Dxvk,
    /// GE-Proton / Wine CM spellings accepted by serde (Slot::parse already maps these).
    #[serde(alias = "vkd3dProton", alias = "vkd3d-proton")]
    Vkd3d,
    X86Emulator,
    /// x86-64 guest rootfs FEX resolves x86 libraries from (`FEX_ROOTFS`); bound, not imported,
    /// and only used when an x86Emulator component runs.
    FexRootfs,
    /// Unpacked FEX RootFS directory form (draft); same role as [`Self::FexRootfs`].
    FexRootfsDir,
    /// FEX smoke payload (x86_64 static hello); not required for PlaySession guests.
    SmokeHello,
    /// Wine or Proton (ARM64EC / x86-64) build; `entry` names its `wine` launcher.
    Wine,
    /// Desktop rootfs variant (Debian + KDE Plasma, `guest/lunet-plasma`); imported like the
    /// other rootfs variants, used only by desktop sessions ([`crate::desktop`]).
    RootfsDesktop,
    /// ARM64EC / WoW64 FEX translation DLLs (`libarm64ecfex.dll`, `libwow64fex.dll`) placed
    /// into the Wine prefix's `system32` so native ARM64 Wine runs x86/x86-64 Windows titles
    /// without wrapping Wine itself in `FEXInterpreter`.
    FexDll,
    /// Standalone Steam compatibility tool. Installed into Steam by the launcher, never
    /// used as the guest's Wine executable or as a general-purpose session bind.
    SteamProton,
}

impl Slot {
    pub const ALL: [Slot; 13] = [
        Slot::Rootfs,
        Slot::RootfsSteam,
        Slot::VulkanDriver,
        Slot::Dxvk,
        Slot::Vkd3d,
        Slot::X86Emulator,
        Slot::FexRootfs,
        Slot::FexRootfsDir,
        Slot::SmokeHello,
        Slot::Wine,
        Slot::RootfsDesktop,
        Slot::FexDll,
        Slot::SteamProton,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Rootfs => "rootfs",
            Self::RootfsSteam => "rootfsSteam",
            Self::VulkanDriver => "vulkanDriver",
            Self::Dxvk => "dxvk",
            Self::Vkd3d => "vkd3d",
            Self::X86Emulator => "x86Emulator",
            Self::FexRootfs => "fexRootfs",
            Self::FexRootfsDir => "fexRootfsDir",
            Self::SmokeHello => "smokeHello",
            Self::Wine => "wine",
            Self::RootfsDesktop => "rootfsDesktop",
            Self::FexDll => "fexDll",
            Self::SteamProton => "steamProton",
        }
    }

    /// Whether the slot holds a guest root filesystem (imported, never bound).
    pub fn is_rootfs(self) -> bool {
        matches!(self, Self::Rootfs | Self::RootfsSteam | Self::RootfsDesktop)
    }

    /// Directory-root payload slots: `entry` names a directory (or `"."` / empty = tree root),
    /// not a binary. Used by catalog validate + [`crate::session::verify_entry`].
    ///
    /// Inventory (device catalog + FEX drafts 2026-11-04): `rootfs`, `rootfsSteam`,
    /// `fexRootfsDir`. File/binary slots stay `fexRootfs` (`.sqsh`), `vulkanDriver`,
    /// `x86Emulator`, `wine`, `smokeHello`, `dxvk`, `vkd3d`.
    pub fn entry_is_directory_root(self) -> bool {
        matches!(self, Self::Rootfs | Self::RootfsSteam | Self::RootfsDesktop | Self::FexRootfsDir)
    }

    pub fn parse(value: &str) -> Option<Self> {
        if let Some(slot) = Self::ALL.into_iter().find(|s| s.name() == value) {
            return Some(slot);
        }
        // Catalog aliases: geProton/DX stack spellings; unknown names still skip in Catalog::parse.
        match value {
            "vkd3dProton" | "vkd3d-proton" => Some(Self::Vkd3d),
            "fex-dll" | "fexArm64ec" => Some(Self::FexDll),
            _ => None,
        }
    }
}

/// Guest glibc Vulkan ICD ABI tags accepted for [`Slot::VulkanDriver`] alongside the Android
/// device ABI (which designates an Android/Bionic host ICD).
pub const GUEST_GLIBC_DRIVER_ABIS: [&str; 2] = ["aarch64-glibc", "aarch64-linux-gnu"];

/// Returns `true` when `abi` explicitly identifies a Linux guest glibc Vulkan driver payload.
pub fn is_guest_glibc_driver_abi(abi: &str) -> bool {
    GUEST_GLIBC_DRIVER_ABIS.contains(&abi)
}

/// Runtime ABI domain of a Vulkan driver component: Android/Bionic host ICD vs. guest glibc ICD.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DriverKind {
    #[serde(rename = "android-bionic")]
    AndroidBionic,
    #[serde(rename = "guest-glibc")]
    GuestGlibc,
}

impl DriverKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AndroidBionic => "android-bionic",
            Self::GuestGlibc => "guest-glibc",
        }
    }
}

/// Optional compatibility metadata attached to a [`Slot::VulkanDriver`] manifest for
/// independent driver upgrades. Omitted in legacy catalogs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DriverCompatSpec {
    /// Explicit runtime ABI domain (`"android-bionic"` or `"guest-glibc"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_kind: Option<DriverKind>,
    /// Upstream Mesa commit (8..=64 ASCII hex chars) for Turnip/PanVK builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesa_commit: Option<String>,
    /// Allowed Adreno KGSL `chip_id`s; empty means unrestricted within `gpuTiers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chip_ids: Vec<u32>,
    /// Allowed Arm Mali `gpu_id`s; empty means unrestricted within `gpuTiers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpu_ids: Vec<u32>,
    /// Minimum Arm kbase `(major, minor)` uAPI version required on Mali, if constrained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_kbase_uapi: Option<(u16, u16)>,
    /// Minimum DXVK version tag required alongside this driver, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dxvk_min_version: Option<String>,
    /// Minimum VKD3D-Proton version tag required alongside this driver, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vkd3d_min_version: Option<String>,
}

impl DriverCompatSpec {
    fn validate(&self, id: &str, slot: Slot, manifest_abi: &str, device_abi: &str) -> Result<()> {
        if slot != Slot::VulkanDriver {
            return Err(ComponentError::InvalidManifest(format!(
                "{id} 的 driverCompat 仅适用于 vulkanDriver 槽位"
            )));
        }
        if let Some(kind) = self.driver_kind {
            match kind {
                DriverKind::GuestGlibc => {
                    if !is_guest_glibc_driver_abi(manifest_abi) {
                        return Err(ComponentError::InvalidManifest(format!(
                            "{id} 声明 driverKind=guest-glibc，但 abi={manifest_abi:?} 不是 guest glibc 标签"
                        )));
                    }
                }
                DriverKind::AndroidBionic => {
                    if manifest_abi != device_abi || is_guest_glibc_driver_abi(manifest_abi) {
                        return Err(ComponentError::InvalidManifest(format!(
                            "{id} 声明 driverKind=android-bionic，但 abi={manifest_abi:?} 与设备 ABI {device_abi:?} 不匹配"
                        )));
                    }
                }
            }
        }
        if let Some(commit) = &self.mesa_commit
            && !((8..=64).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(ComponentError::InvalidManifest(format!(
                "{id} 的 driverCompat.mesaCommit 不是 8..=64 位十六进制提交号"
            )));
        }
        if self.chip_ids.contains(&0) {
            return Err(ComponentError::InvalidManifest(format!(
                "{id} 的 driverCompat.chipIds 包含无效的 0"
            )));
        }
        if self.gpu_ids.contains(&0) {
            return Err(ComponentError::InvalidManifest(format!(
                "{id} 的 driverCompat.gpuIds 包含无效的 0"
            )));
        }
        if let Some(ver) = &self.dxvk_min_version
            && !safe_name(ver, 32)
        {
            return Err(ComponentError::InvalidManifest(format!(
                "{id} 的 driverCompat.dxvkMinVersion 含非法字符"
            )));
        }
        if let Some(ver) = &self.vkd3d_min_version
            && !safe_name(ver, 32)
        {
            return Err(ComponentError::InvalidManifest(format!(
                "{id} 的 driverCompat.vkd3dMinVersion 含非法字符"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComponentManifest {
    pub id: String,
    pub slot: Slot,
    pub version: String,
    /// Schema of this entry; must equal [`SCHEMA_VERSION`].
    pub schema: u32,
    /// Android ABI the payload targets (e.g. `arm64-v8a`), or a documented guest ABI tag
    /// (e.g. `aarch64-glibc` / `aarch64-linux-gnu` for guest glibc Vulkan drivers).
    pub abi: String,
    /// Lowercase hex SHA-256 of the payload file.
    pub sha256: String,
    pub size: u64,
    /// Network volumes are named `file.part0001`, etc. The digest always covers the joined bytes.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "part_size")]
    pub part_size: Option<u64>,
    /// File name appended to the configured source base URL.
    pub file: String,
    /// Key into [`SourceConfig`]; the catalog never carries a host.
    pub source: String,
    /// Tiers allowed to select this component; empty means every tier.
    #[serde(default)]
    pub gpu_tiers: Vec<GpuTier>,
    /// Higher wins when several installed components fit the same slot and tier.
    #[serde(default)]
    pub priority: u32,
    /// Path inside the unpacked payload that the guest uses: the Vulkan ICD JSON for
    /// `vulkanDriver`, the emulator executable for `x86Emulator`. `/`-separated and relative;
    /// required for those two slots and `wine` (its launcher). For directory-root slots
    /// (`Rootfs` / `RootfsSteam` / `FexRootfsDir`) the field names a directory (or `"."` /
    /// empty = tree root); Guest CM packing must not reject the whole catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Bytes of the unpacked tree (sum of regular-file sizes, hard links counted per link), when
    /// the catalog states it. Free-space checks of the desktop rootfs use it ([`crate::desktop`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpacked_size: Option<u64>,
    /// Optional driver compatibility metadata for independent Vulkan driver upgrades.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_compat: Option<DriverCompatSpec>,
}

fn part_size<'de, D: serde::Deserializer<'de>>(input: D) -> std::result::Result<Option<u64>, D::Error> {
    // An absent field means a single file. Explicit null should not silently change the URL.
    u64::deserialize(input).map(Some)
}

impl ComponentManifest {
    pub fn supports(&self, tier: GpuTier) -> bool {
        self.gpu_tiers.is_empty() || self.gpu_tiers.contains(&tier)
    }

    /// Resolve whether a [`Slot::VulkanDriver`] manifest targets the Android/Bionic host domain
    /// or the Linux guest glibc domain. Returns `None` for non-driver slots or unrecognized ABIs.
    pub fn driver_kind(&self, device_abi: &str) -> Option<DriverKind> {
        if self.slot != Slot::VulkanDriver {
            return None;
        }
        if let Some(kind) = self.driver_compat.as_ref().and_then(|c| c.driver_kind) {
            return Some(kind);
        }
        if is_guest_glibc_driver_abi(&self.abi) {
            Some(DriverKind::GuestGlibc)
        } else if self.abi == device_abi {
            Some(DriverKind::AndroidBionic)
        } else {
            None
        }
    }

    fn validate(&self, abi: &str) -> Result<()> {
        if self.schema != SCHEMA_VERSION {
            return Err(ComponentError::UnsupportedSchema(self.schema));
        }
        if !safe_name(&self.id, 64) {
            return Err(ComponentError::InvalidManifest(format!("组件 id 非法：{:?}", self.id)));
        }
        if !safe_name(&self.version, 32) || !safe_name(&self.file, 128) || !safe_name(&self.source, 64) {
            return Err(ComponentError::InvalidManifest(format!("{} 的 version/file/source 含非法字符", self.id)));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(ComponentError::InvalidManifest(format!("{} 的 sha256 不是 64 位小写十六进制", self.id)));
        }
        if self.size == 0 || self.size > MAX_COMPONENT_BYTES {
            return Err(ComponentError::InvalidManifest(format!("{} 的 size 超出范围", self.id)));
        }
        if self.part_size.is_some_and(|n| {
            n == 0 || n >= self.size || n > i32::MAX as u64 || self.size.div_ceil(n) > 9999
        }) {
            return Err(ComponentError::InvalidManifest(format!("{} 的分卷大小或数量超出范围", self.id)));
        }
        match (&self.entry, self.slot) {
            (entry, Slot::SteamProton) if entry.as_deref() != Some("lunet-proton") => {
                return Err(ComponentError::InvalidManifest(format!("{} 的 steamProton entry 应为 lunet-proton", self.id)));
            }
            // Directory-root slots (Rootfs / RootfsSteam / FexRootfsDir): entry names a
            // directory (or "." / "" = tree root). Do not poison Catalog::parse.
            (Some(entry), slot) if slot.entry_is_directory_root() => {
                if !(entry.is_empty() || entry == "." || safe_rel_path(entry)) {
                    return Err(ComponentError::InvalidManifest(format!(
                        "{} 的 entry 不是安全的相对路径",
                        self.id
                    )));
                }
            }
            (Some(entry), _) if !safe_rel_path(entry) => {
                return Err(ComponentError::InvalidManifest(format!("{} 的 entry 不是安全的相对路径", self.id)));
            }
            (None, Slot::VulkanDriver | Slot::X86Emulator | Slot::Wine) => {
                return Err(ComponentError::InvalidManifest(format!(
                    "{} 缺少 entry（vulkanDriver 需指明 ICD JSON，x86Emulator / wine 需指明可执行文件）",
                    self.id
                )));
            }
            _ => {}
        }
        if self.unpacked_size.is_some_and(|n| n == 0 || n > MAX_UNPACKED_BYTES) {
            return Err(ComponentError::InvalidManifest(format!("{} 的 unpackedSize 超出范围", self.id)));
        }
        if !self.abi_matches_device(abi) {
            return Err(ComponentError::AbiMismatch {
                expected: abi.to_owned(),
                found: self.abi.clone(),
            });
        }
        if let Some(compat) = &self.driver_compat {
            compat.validate(&self.id, self.slot, &self.abi, abi)?;
        }
        Ok(())
    }

    /// Device Android ABI, or a documented guest ABI tag (e.g. guest glibc Vulkan driver / FEX).
    fn abi_matches_device(&self, device_abi: &str) -> bool {
        if self.abi == device_abi && self.slot != Slot::SteamProton {
            return true;
        }
        match self.slot {
            // Guest rootfs tags (Steam aarch64 rootfs is not the device ABI string).
            Slot::Rootfs | Slot::RootfsSteam | Slot::RootfsDesktop => self.abi == "aarch64-rootfs",
            // Guest glibc Vulkan ICD tags explicitly separate guest drivers from Android/Bionic ICDs.
            Slot::VulkanDriver => is_guest_glibc_driver_abi(&self.abi),
            Slot::FexRootfs => self.abi == "x86_64-rootfs",
            Slot::FexRootfsDir => matches!(self.abi.as_str(), "x86_64-rootfs-dir" | "x86_64-rootfs"),
            Slot::SmokeHello => self.abi == "x86_64-static",
            // Honest ELF x86_64 Linux Wine under FEX, plus native ARM64 / ARM64EC / ARM64X Wine.
            Slot::Wine => matches!(
                self.abi.as_str(),
                "x86_64-linux" | "aarch64-linux" | "arm64ec-linux" | "arm64x-linux"
            ),
            // Guest Wine CM PASS registered abis + ARM64EC / ARM64X DXVK/VKD3D builds.
            Slot::Dxvk => matches!(self.abi.as_str(), "win-dll-x64-x32" | "win-dll-arm64ec" | "win-dll-arm64x"),
            Slot::Vkd3d => matches!(self.abi.as_str(), "win-dll-x64-x86" | "win-dll-arm64ec" | "win-dll-arm64x"),
            Slot::FexDll => matches!(self.abi.as_str(), "win-dll-fex" | "win-dll-arm64ec"),
            Slot::SteamProton => self.abi == "aarch64-linux",
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Catalog {
    pub schema: u32,
    pub components: Vec<ComponentManifest>,
}

impl Catalog {
    /// Parse and validate against the device ABI.
    ///
    /// Unknown slot names are skipped (forward-compat for FEX/aux entries) so the rest of the
    /// catalog stays usable. Entries with **known** slots still reject the whole parse when
    /// invalid. PlaySession-required slots keep strict device-ABI checks; FEX guest payloads
    /// may use documented foreign ABI tags (`x86_64-rootfs`, `x86_64-rootfs-dir`, `x86_64-static`, `aarch64-rootfs`, `x86_64-linux`, `win-dll-x64-x32`, `win-dll-x64-x86`).
    pub fn parse(json: &str, abi: &str) -> Result<Self> {
        let mut value: serde_json::Value = serde_json::from_str(json)?;
        if let Some(arr) = value.get_mut("components").and_then(|v| v.as_array_mut()) {
            arr.retain(|item| {
                item.get("slot")
                    .and_then(|v| v.as_str())
                    .map(|s| Slot::parse(s).is_some())
                    .unwrap_or(false)
            });
            // Canonicalize aliases (e.g. vkd3dProton -> vkd3d) so serde camelCase matches Slot.
            for item in arr.iter_mut() {
                if let Some(raw) = item.get("slot").and_then(|v| v.as_str()).map(str::to_owned)
                    && let Some(slot) = Slot::parse(&raw)
                {
                    let canon = slot.name();
                    if canon != raw {
                        item["slot"] = serde_json::Value::String(canon.to_owned());
                    }
                }
            }
        }
        let catalog: Catalog = serde_json::from_value(value)?;
        if catalog.schema != SCHEMA_VERSION {
            return Err(ComponentError::UnsupportedSchema(catalog.schema));
        }
        let mut ids = BTreeSet::new();
        for c in &catalog.components {
            c.validate(abi)?;
            if !ids.insert(c.id.as_str()) {
                return Err(ComponentError::InvalidManifest(format!("重复的组件 id：{}", c.id)));
            }
        }
        Ok(catalog)
    }

    pub fn get(&self, id: &str) -> Result<&ComponentManifest> {
        self.components.iter().find(|c| c.id == id).ok_or_else(|| ComponentError::UnknownComponent(id.to_owned()))
    }
}

/// Download base URLs keyed by [`ComponentManifest::source`]. Supplied by configuration only
/// (`sources.json`); nothing here names a host.
///
/// - `sources`: the primary base per key.
/// - `mirrors` (optional): further bases per key, tried in order after the primary one when a
///   transfer fails. Same rules as a primary base; a payload is still checked against the
///   catalog SHA-256, so a mirror cannot change what gets installed.
/// - `proxy` (optional): `http://host:port` HTTP proxy for component downloads. Unset means the
///   system network settings apply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceConfig {
    pub sources: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mirrors: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
}

/// HTTP proxy endpoint from [`SourceConfig::proxy`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProxyEndpoint {
    pub host: String,
    pub port: u16,
}

impl SourceConfig {
    /// The local integration APK is its own source. Never treat its asset names as network URLs,
    /// combine it with remote mirrors, or accept a path supplied by an imported configuration.
    pub fn offline_apk(&self) -> bool {
        self.sources.len() == 1
            && self.sources.get("bundled").is_some_and(|s| s == "apk://lunet-offline")
            && self.mirrors.is_empty()
            && self.proxy.is_none()
    }

    /// Parse `sources.json`. A configured proxy must be well formed, so a typo is reported here
    /// instead of silently downloading without it.
    pub fn parse(json: &str) -> Result<Self> {
        let config: Self = serde_json::from_str(json)?;
        config.proxy_endpoint()?;
        Ok(config)
    }

    /// Resolve the payload URL; only `https://` bases without whitespace are accepted.
    pub fn url_for(&self, component: &ComponentManifest) -> Result<String> {
        self.url_for_with(component, false)
    }

    /// Debug builds additionally support a local development server or signed APK assets.
    pub fn url_for_with(&self, component: &ComponentManifest, dev_http: bool) -> Result<String> {
        let base = self
            .sources
            .get(&component.source)
            .ok_or_else(|| ComponentError::SourceNotConfigured(component.source.clone()))?;
        if dev_http && self.offline_apk() {
            return Ok(format!("{base}/{}.bin", component.sha256));
        }
        payload_url(base, component, dev_http, &component.source)
    }

    /// Every URL the payload may be fetched from: the primary one first, then each configured
    /// mirror in order, without duplicates. Without mirrors this is exactly
    /// `[url_for_with(..)]`. A malformed mirror is an error rather than skipped, so a broken
    /// configuration is visible.
    pub fn urls_for_with(&self, component: &ComponentManifest, dev_http: bool) -> Result<Vec<String>> {
        let mut urls = vec![self.url_for_with(component, dev_http)?];
        for base in self.mirrors.get(&component.source).into_iter().flatten() {
            let url = payload_url(base, component, dev_http, &format!("{} 的备用源", component.source))?;
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
        Ok(urls)
    }

    /// The configured download proxy, if any: `http://host[:port][/]`, host made of
    /// `[A-Za-z0-9.-]` (or a bracketed IPv6 literal), no credentials. Port defaults to 80.
    pub fn proxy_endpoint(&self) -> Result<Option<ProxyEndpoint>> {
        let Some(raw) = self.proxy.as_deref() else { return Ok(None) };
        parse_proxy(raw.trim())
            .map(Some)
            .ok_or_else(|| ComponentError::InvalidInput("下载代理需要写成 http://主机:端口".into()))
    }
}

fn payload_url(base: &str, component: &ComponentManifest, dev_http: bool, label: &str) -> Result<String> {
    let base = base.trim_end_matches('/');
    if base.is_empty() {
        return Err(ComponentError::SourceNotConfigured(label.to_owned()));
    }
    let https = base.starts_with("https://") && base.len() > "https://".len();
    if !(https || dev_http && dev_http_base(base)) || base.chars().any(char::is_whitespace) {
        return Err(ComponentError::SourceNotConfigured(format!("{label}（需要 https 地址）")));
    }
    Ok(format!("{base}/{}", component.file))
}

fn parse_proxy(raw: &str) -> Option<ProxyEndpoint> {
    let authority = raw.strip_prefix("http://")?.trim_end_matches('/');
    if authority.is_empty() || authority.contains(['/', '@', '?', '#']) || authority.chars().any(char::is_whitespace) {
        return None;
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (inner, tail) = rest.split_once(']')?;
        if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
            return None;
        }
        let port = match tail {
            "" => None,
            tail => Some(tail.strip_prefix(':')?),
        };
        (inner, port)
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')) {
            return None;
        }
        (host, port)
    };
    let port = match port {
        None => 80,
        Some(p) if !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) => p.parse::<u16>().ok().filter(|&p| p != 0)?,
        Some(_) => return None,
    };
    Some(ProxyEndpoint { host: host.to_owned(), port })
}

/// Hosts a development source may use over cleartext HTTP: the emulator's alias of the
/// development machine and the device's own loopback. Nothing routable is accepted.
pub const DEV_HTTP_HOSTS: [&str; 3] = ["10.0.2.2", "127.0.0.1", "localhost"];

/// `http://<DEV_HTTP_HOSTS>[:port][/path]` with a numeric port and no credentials.
pub fn dev_http_base(base: &str) -> bool {
    let Some(rest) = base.strip_prefix("http://") else { return false };
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    DEV_HTTP_HOSTS.contains(&host)
        && port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// `[A-Za-z0-9._-]`, not starting with `.`; keeps ids usable as path components.
pub(crate) fn safe_name(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value.starts_with('.')
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Relative `/`-separated path whose every segment is a [`safe_name`] (no `..`, no root).
pub(crate) fn safe_rel_path(value: &str) -> bool {
    value.len() <= 512 && value.split('/').all(|segment| safe_name(segment, 128))
}
