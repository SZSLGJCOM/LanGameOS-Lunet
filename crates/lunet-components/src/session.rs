//! Session snapshot of the active components and how they reach the guest.
//!
//! When a Linux guest session starts, [`Store::pin_session`] resolves the effective component of
//! every slot for the device tier and records it (id, version, digest, payload, tree) in a lease
//! `sessions/<session>.json`. The session only ever uses the pinned digests: payloads and trees
//! are content-addressed (`store/<id>/<sha>.bin`, `trees/<id>/<sha>/`), selection changes never
//! touch them, and garbage collection keeps every leased digest, so switching or upgrading a
//! component while a session runs cannot change or delete what that session uses. The lease is
//! dropped when the session ends ([`Store::release_session`]).
//!
//! [`guest_injection`] turns the pinned snapshot into PRoot binds and environment
//! variables. Executable components such as FEX run in the Linux guest process tree.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{ComponentError, Result};
use crate::game_config::GameConfig;
use crate::manifest::{Catalog, Slot, safe_name};
use crate::store::{Store, remove_if_present, resolve, write_atomic};
use crate::tier::GpuTier;

/// Session type of a Linux guest. Each type boots its own rootfs variant: native aarch64
/// guests (vkcube) use the base rootfs, Steam uses the `steamos-x86` variant with the x86
/// libraries. A session pins only its own variant, so the two never share a rootfs tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestProfile {
    #[default]
    Vkcube,
    Steam,
    /// KDE Plasma desktop on its own rootfs variant; component store only, no Vulkan driver
    /// needed (llvmpipe). See [`crate::desktop`].
    Desktop,
}

impl GuestProfile {
    pub const ALL: [GuestProfile; 3] = [GuestProfile::Vkcube, GuestProfile::Steam, GuestProfile::Desktop];

    pub fn name(self) -> &'static str {
        match self {
            Self::Vkcube => "vkcube",
            Self::Steam => "steam",
            Self::Desktop => "desktop",
        }
    }

    /// Rootfs variant this session type boots.
    pub fn rootfs_slot(self) -> Slot {
        match self {
            Self::Vkcube => Slot::Rootfs,
            Self::Steam => Slot::RootfsSteam,
            Self::Desktop => Slot::RootfsDesktop,
        }
    }

    /// The desktop can render with llvmpipe. Game sessions also pin a guest Vulkan driver.
    pub fn required_slots(self) -> Vec<Slot> {
        match self {
            Self::Desktop => vec![self.rootfs_slot()],
            Self::Vkcube | Self::Steam => vec![self.rootfs_slot(), Slot::VulkanDriver],
        }
    }

    /// Whether a session of this type pins `slot` at all. The desktop only uses its rootfs and an
    /// optional Vulkan driver; Wine, DXVK, VKD3D and FEX are not bound into it.
    pub fn pins(self, slot: Slot) -> bool {
        match self {
            Self::Desktop => matches!(slot, Slot::RootfsDesktop | Slot::VulkanDriver),
            Self::Vkcube | Self::Steam => slot != Slot::SteamProton,
        }
    }
}

/// First-run / `status` readiness profile. Pin-session still uses [`GuestProfile`]: D3D11
/// titles boot the vkcube (m1) rootfs. This only affects `status.profiles` and `status.setup`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SetupProfile {
    Vkcube,
    Steam,
    D3d11,
    /// The KDE Plasma desktop ([`GuestProfile::Desktop`]): only its rootfs is required.
    Desktop,
}

impl SetupProfile {
    pub const ALL: [SetupProfile; 4] =
        [SetupProfile::Vkcube, SetupProfile::Steam, SetupProfile::D3d11, SetupProfile::Desktop];

    pub fn name(self) -> &'static str {
        match self {
            Self::Vkcube => "vkcube",
            Self::Steam => "steam",
            Self::D3d11 => "d3d11",
            Self::Desktop => "desktop",
        }
    }

    /// Pin-session profile whose rootfs this readiness plan uses.
    pub fn guest_profile(self) -> GuestProfile {
        match self {
            Self::Vkcube | Self::D3d11 => GuestProfile::Vkcube,
            Self::Steam => GuestProfile::Steam,
            Self::Desktop => GuestProfile::Desktop,
        }
    }

    const D3D11_COMPONENTS: [Slot; 3] = [Slot::Wine, Slot::Dxvk, Slot::X86Emulator];

    /// ARM64 Wine translates Windows code in process. Its launcher is not an x86 ELF.
    pub fn required_slots(self, wine_abi: Option<&str>) -> Vec<Slot> {
        let mut slots = self.guest_profile().required_slots();
        if self == Self::D3d11 {
            let native = matches!(wine_abi, Some("aarch64-linux" | "arm64ec-linux" | "arm64x-linux"));
            slots.extend(Self::D3D11_COMPONENTS.into_iter().filter(|&s| !native || s != Slot::X86Emulator));
        }
        slots
    }

    /// Setup offers optional components separately from the download required to start.
    pub fn optional_slots(self) -> Vec<Slot> {
        if self == Self::Desktop {
            return vec![Slot::VulkanDriver];
        }
        [
            Slot::Wine, Slot::Dxvk, Slot::Vkd3d, Slot::X86Emulator,
            Slot::FexRootfs, Slot::FexRootfsDir, Slot::FexDll,
        ]
        .into_iter()
        .filter(|slot| self != Self::D3d11 || !Self::D3D11_COMPONENTS.contains(slot))
        .collect()
    }
}

/// Guest directory under which component trees are bound.
pub const GUEST_COMPONENT_ROOT: &str = "/opt/lunet";
/// Guest directory under which persistent shader, pipeline, and JIT caches are bound.
pub const GUEST_CACHE_ROOT: &str = "/opt/lunet/cache";
/// Default Mesa shader cache cap (balances warm-launch hit rate and flash usage).
pub const MESA_SHADER_CACHE_MAX_SIZE: &str = "2G";
/// DLL overrides that make Wine load DXVK's / VKD3D-Proton's native DLLs first.
pub const DXVK_DLLS: &str = "d3d9,d3d10core,d3d11,dxgi=n,b";
pub const VKD3D_DLLS: &str = "d3d12,d3d12core=n,b";

/// One component frozen for a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pinned {
    pub id: String,
    pub slot: Slot,
    pub version: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Verified payload archive (input of the unpack).
    pub payload: PathBuf,
    /// Content-addressed unpack destination.
    pub tree: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionSnapshot {
    pub session: String,
    #[serde(default)]
    pub profile: GuestProfile,
    /// Game whose overrides were applied, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    pub components: Vec<Pinned>,
}

impl SessionSnapshot {
    pub fn get(&self, slot: Slot) -> Option<&Pinned> {
        self.components.iter().find(|c| c.slot == slot)
    }

    /// The pinned rootfs variant of the session type; present in every snapshot
    /// [`Store::pin_session`] returns.
    pub fn rootfs(&self) -> Result<&Pinned> {
        let slot = self.profile.rootfs_slot();
        self.get(slot).ok_or_else(|| ComponentError::MissingComponents(vec![slot]))
    }
}

impl Store {
    /// Unpack destination of a payload digest.
    pub fn tree_path(&self, component_id: &str, sha256: &str) -> PathBuf {
        self.root().join("trees").join(component_id).join(sha256)
    }

    fn lease_path(&self, session: &str) -> PathBuf {
        self.root().join("sessions").join(format!("{session}.json"))
    }

    /// A game's explicit choice is independent of the component manager's
    /// default. Never substitute another installed Steam tool for this ID.
    pub fn steam_proton_named(
        &self,
        catalog: &Catalog,
        tier: GpuTier,
        id: &str,
    ) -> Result<Option<Pinned>> {
        let state = self.state()?;
        let Some(installed) = state.installed.get(id) else {
            return Ok(None);
        };
        let usable = catalog.components.iter().any(|entry| {
            entry.id == id
                && entry.slot == Slot::SteamProton
                && installed.slot == Slot::SteamProton
                && entry.supports(tier)
                && entry.sha256 == installed.sha256
        });
        usable.then(|| self.pin_payload(catalog, id.to_owned())).transpose()
    }

    fn pin_payload(&self, catalog: &Catalog, id: String) -> Result<Pinned> {
        let manifest = catalog.get(&id)?;
        let payload = self.root().join(Self::payload_rel(&id, &manifest.sha256));
        if !payload.is_file() {
            return Err(ComponentError::NotInstalled(id));
        }
        Ok(Pinned {
            tree: self.tree_path(&id, &manifest.sha256),
            slot: manifest.slot,
            version: manifest.version.clone(),
            sha256: manifest.sha256.clone(),
            entry: manifest.entry.clone(),
            payload,
            id,
        })
    }

    /// Pin the effective components for a new session of type `profile` (its own rootfs
    /// variant plus the shared driver/translation-layer slots). Lunet runs one guest session at a time
    /// and the caller stops the previous one first, so older leases are stale and are dropped,
    /// together with trees and payloads nothing references any more. Callers serialize this
    /// with store transactions.
    pub fn pin_session(
        &self,
        catalog: &Catalog,
        tier: GpuTier,
        profile: GuestProfile,
        session: &str,
    ) -> Result<SessionSnapshot> {
        self.pin_session_for(catalog, tier, profile, session, None)
    }

    /// [`Self::pin_session`] with a game's overrides: its component pins replace the store
    /// selection (each must be installed, fit the slot and the tier, else the pin fails rather
    /// than silently using another build), and slots it switches off are left out, so the
    /// injection and the prefix DLL sync follow. Translator dependencies are checked when an
    /// actual x86 payload launches; native ARM64 clients do not need an x86 emulator.
    pub fn pin_session_for(
        &self,
        catalog: &Catalog,
        tier: GpuTier,
        profile: GuestProfile,
        session: &str,
        game: Option<(&str, &GameConfig)>,
    ) -> Result<SessionSnapshot> {
        if !safe_name(session, 64) {
            return Err(ComponentError::InvalidManifest(format!("会话名非法：{session:?}")));
        }
        if !tier.supports_local_guest() {
            return Err(ComponentError::GuestUnsupported);
        }
        // A state restored or edited outside a transaction may name payloads that are gone.
        self.reconcile()?;
        let state = self.state()?;
        let mut components = Vec::new();
        let mut missing = Vec::new();
        let required = profile.required_slots();
        if let Some((id, config)) = game {
            if !safe_name(id, 64) {
                return Err(ComponentError::InvalidGameConfig(format!("游戏 id 非法：{id:?}")));
            }
            config.validate(profile)?;
        }
        for status in resolve(catalog, &state, tier) {
            // The other session type's rootfs variant is not part of this session.
            if status.slot.is_rootfs() && status.slot != profile.rootfs_slot() {
                continue;
            }
            if !profile.pins(status.slot) {
                continue;
            }
            let config = game.map(|(_, c)| c);
            if config.is_some_and(|c| !c.keeps(status.slot)) {
                continue;
            }
            let pinned = match config {
                Some(c) => c.component_for(catalog, &state, tier, status.slot)?,
                None => None,
            };
            let Some(id) = pinned.or(status.active) else {
                if required.contains(&status.slot) {
                    missing.push(status.slot);
                }
                continue;
            };
            components.push(self.pin_payload(catalog, id)?);
        }
        if !missing.is_empty() {
            return Err(ComponentError::MissingComponents(missing));
        }
        // The FEX rootfs only serves FEX; without a pinned x86Emulator it is not unpacked or bound.
        if !components.iter().any(|c| c.slot == Slot::X86Emulator) {
            components.retain(|c| !matches!(c.slot, Slot::FexRootfs | Slot::FexRootfsDir));
        }
        let snapshot = SessionSnapshot { session: session.to_owned(), profile, game: game.map(|(id, _)| id.to_owned()), components };
        self.release_all_sessions()?;
        self.prune(&snapshot)?;
        fs::create_dir_all(self.root().join("sessions"))?;
        write_atomic(&self.lease_path(session), &serde_json::to_vec_pretty(&snapshot)?)?;
        Ok(snapshot)
    }

    /// The lease of `session`, if the file is present and still parses.
    pub fn session_lease(&self, session: &str) -> Result<Option<SessionSnapshot>> {
        if !safe_name(session, 64) {
            return Ok(None);
        }
        match fs::read(self.lease_path(session)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Drop the lease of an ended session. Its files go at the next pin or install.
    /// A still-pending last-good trial counts as one not-ready, not an immediate rollback.
    pub fn release_session(&self, session: &str) -> Result<()> {
        if !safe_name(session, 64) {
            return Ok(());
        }
        remove_if_present(&self.lease_path(session))?;
        self.release_last_good_combo(session, "会话在组合就绪前结束")?;
        Ok(())
    }

    fn release_all_sessions(&self) -> Result<()> {
        let dir = self.root().join("sessions");
        let mut sessions = Vec::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries {
                let path = entry?.path();
                if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                    sessions.push(name.to_owned());
                }
            }
        }
        for session in &sessions {
            self.release_last_good_combo(session, "会话被新的组合租赁替换")?;
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries {
                remove_if_present(&entry?.path())?;
            }
        }
        Ok(())
    }

    /// `(component id, sha256)` of every live lease. An unreadable lease pins nothing.
    pub(crate) fn leased(&self) -> Result<BTreeSet<(String, String)>> {
        let mut leased = BTreeSet::new();
        let Ok(entries) = fs::read_dir(self.root().join("sessions")) else { return Ok(leased) };
        for entry in entries {
            let Ok(bytes) = fs::read(entry?.path()) else { continue };
            let Ok(snapshot) = serde_json::from_slice::<SessionSnapshot>(&bytes) else { continue };
            leased.extend(snapshot.components.into_iter().map(|c| (c.id, c.sha256)));
        }
        Ok(leased)
    }

    /// Remove trees and payloads that neither the state nor `keep` references.
    fn prune(&self, keep: &SessionSnapshot) -> Result<()> {
        let keep: BTreeSet<(String, String)> = keep.components.iter().map(|c| (c.id.clone(), c.sha256.clone())).collect();
        self.prune_keeping(&keep).map(drop)
    }

    /// Remove trees and payloads that neither the state nor `keep` (`(id, sha256)`) references;
    /// returns the bytes freed.
    pub(crate) fn prune_keeping(&self, keep: &BTreeSet<(String, String)>) -> Result<u64> {
        let state = self.state()?;
        let rollback = crate::setup_bundle::retained(self)?;
        let mut freed = 0u64;
        let wanted = |id: &str, sha: &str| {
            state.installed.get(id).is_some_and(|i| i.sha256 == sha)
                || rollback.get(id).is_some_and(|s| s == sha)
                || keep.iter().any(|(k, s)| k == id && s == sha)
        };
        for (dir, suffix) in [("trees", ""), ("store", ".bin")] {
            let Ok(ids) = fs::read_dir(self.root().join(dir)) else { continue };
            for id in ids {
                let id = id?;
                let name = id.file_name().to_string_lossy().into_owned();
                let Ok(versions) = fs::read_dir(id.path()) else { continue };
                for version in versions {
                    let version = version?;
                    let file = version.file_name().to_string_lossy().into_owned();
                    let sha = file.strip_suffix(suffix).unwrap_or(&file);
                    if file.ends_with(suffix) && wanted(&name, sha) {
                        continue;
                    }
                    let path = version.path();
                    // A tree under import, and its staging tree, belong to a running prepare or
                    // launch ([`crate::desktop::PrepareJob`]), not to garbage.
                    let importing = |tree: &std::path::Path| crate::desktop::preparing(tree);
                    if dir == "trees" && (importing(&path) || crate::desktop::staging_target(&path).is_some_and(|t| importing(&t))) {
                        continue;
                    }
                    // A paused desktop unpack of a wanted tree is resumed later; the app's discard
                    // removes it.
                    if dir == "trees"
                        && file
                            .strip_suffix(crate::desktop::IMPORT_STAGING_SUFFIX)
                            .is_some_and(|sha| wanted(&name, sha))
                        && crate::desktop::resumable(&path)
                    {
                        continue;
                    }
                    freed += crate::maintenance::disk_usage(&path);
                    // PRoot leaves bind targets without owner rwx inside rootfs trees.
                    crate::consistency::remove_tree(&path)?;
                }
            }
        }
        Ok(freed)
    }
}

/// PRoot binds (host tree → guest path) and environment for a pinned session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuestInjection {
    pub binds: Vec<(String, String)>,
    pub env: Vec<(String, String)>,
}

/// Guest bind path; rootfs variants are the guest root and Steam tools live in the client.
pub fn guest_dir(slot: Slot) -> Option<String> {
    let leaf = match slot {
        Slot::Rootfs | Slot::RootfsSteam | Slot::RootfsDesktop | Slot::SteamProton => return None,
        Slot::VulkanDriver => "vulkan",
        Slot::Dxvk => "dxvk",
        Slot::Vkd3d => "vkd3d",
        Slot::X86Emulator => "x86",
        Slot::FexRootfs => "fex-rootfs",
        Slot::FexRootfsDir => "fex-rootfs-dir",
        Slot::SmokeHello => "smoke-hello",
        Slot::Wine => "wine",
        Slot::FexDll => "fex-dll",
    };
    Some(format!("{GUEST_COMPONENT_ROOT}/{leaf}"))
}

/// Prepare host-side persistent shader, pipeline, and FEX code cache directories under
/// `<store_root>/caches` and return one PRoot bind (`/opt/lunet/cache`) plus the corresponding
/// Mesa / DXVK / VKD3D-Proton / FEX cache environment variables.
///
/// Mesa's shader cache is shared across games (Mesa keys entries by driver build ID, GPU, and
/// shader hash), while DXVK state caches, VKD3D shader caches, and FEX code caches are scoped
/// per game (or per profile when no game ID is set).
pub fn prepare_guest_caches(
    store_root: &std::path::Path,
    profile: GuestProfile,
    game: Option<&str>,
) -> Result<GuestInjection> {
    let scope = match game {
        Some(id) => {
            if !safe_name(id, 64) {
                return Err(ComponentError::InvalidGameConfig(format!("游戏 id 非法：{id:?}")));
            }
            format!("game-{id}")
        }
        None => profile.name().to_owned(),
    };
    let host_root = store_root.join("caches");
    for rel in [
        "mesa".to_owned(),
        format!("dxvk/{scope}"),
        format!("vkd3d/{scope}"),
        format!("fex/{scope}"),
    ] {
        fs::create_dir_all(host_root.join(rel))?;
    }
    Ok(GuestInjection {
        binds: vec![(host_root.to_string_lossy().into_owned(), GUEST_CACHE_ROOT.to_owned())],
        env: vec![
            ("MESA_SHADER_CACHE_DISABLE".into(), "false".into()),
            ("MESA_SHADER_CACHE_DIR".into(), format!("{GUEST_CACHE_ROOT}/mesa")),
            ("MESA_SHADER_CACHE_MAX_SIZE".into(), MESA_SHADER_CACHE_MAX_SIZE.into()),
            ("DXVK_STATE_CACHE".into(), "1".into()),
            ("DXVK_STATE_CACHE_PATH".into(), format!("{GUEST_CACHE_ROOT}/dxvk/{scope}")),
            ("VKD3D_SHADER_CACHE_PATH".into(), format!("{GUEST_CACHE_ROOT}/vkd3d/{scope}")),
            ("LUNET_FEX_CACHE_DIR".into(), format!("{GUEST_CACHE_ROOT}/fex/{scope}")),
        ],
    })
}

/// Guest path FEX uses as its x86-64 RootFS. The pinned `fexRootfsDir` (else `fexRootfs`) tree is
/// bound at its [`guest_dir`]; the manifest `entry` names the root inside that tree (the sysroot
/// directory of a `fexRootfsDir` tree, the image of a `fexRootfs` one), so the RootFS is the bound
/// directory joined with it, or the bound directory itself when the entry is absent, `""` or `"."`.
/// The unpacked directory wins when both are pinned: it needs no image mount, which the app
/// sandbox does not offer. `None` when no FEX rootfs is pinned. The one source of both
/// `FEX_ROOTFS` and the generated `Config.json` `RootFS`.
pub fn fex_rootfs(snapshot: &SessionSnapshot) -> Option<String> {
    let c = snapshot.get(Slot::FexRootfsDir).or_else(|| snapshot.get(Slot::FexRootfs))?;
    let dir = guest_dir(c.slot)?;
    Some(match c.entry.as_deref() {
        None | Some("" | ".") => dir,
        Some(entry) => format!("{dir}/{entry}"),
    })
}

/// Binds every pinned non-rootfs tree read-only into the guest and sets:
/// - Vulkan driver: `VK_ICD_FILENAMES` and `VK_DRIVER_FILES` → the pinned ICD JSON.
/// - DXVK: `LUNET_DXVK_DIR`, `DXVK_LOG_LEVEL=error`; VKD3D-Proton: `LUNET_VKD3D_DIR`,
///   `VKD3D_DEBUG=err`; both: `WINEDLLOVERRIDES` for their DLLs.
/// - x86 emulator: `LUNET_X86_EMULATOR` → the pinned executable (run by the guest as its own
///   process, never loaded into the app).
/// - FEX x86-64 rootfs: `FEX_ROOTFS` → [`fex_rootfs`], the root inside its bound tree (FEX's
///   documented RootFS option as an environment variable; box64 sessions drop every `FEX_*` key).
/// - Wine / Proton: `LUNET_WINE` → the pinned launcher, `LUNET_WINE_DIR` → its tree.
/// - `LUNET_COMPONENTS`: `slot=id@version` list for diagnostics.
pub fn guest_injection(snapshot: &SessionSnapshot) -> Result<GuestInjection> {
    let mut out = GuestInjection::default();
    let mut overrides = Vec::new();
    let mut summary = Vec::new();
    for c in &snapshot.components {
        summary.push(format!("{}={}@{}", c.slot.name(), c.id, c.version));
        let Some(dir) = guest_dir(c.slot) else { continue };
        out.binds.push((c.tree.to_string_lossy().into_owned(), dir.clone()));
        let entry = || {
            c.entry
                .as_deref()
                .map(|e| format!("{dir}/{e}"))
                .ok_or_else(|| ComponentError::InvalidManifest(format!("{} 缺少 entry", c.id)))
        };
        match c.slot {
            Slot::Rootfs | Slot::RootfsSteam | Slot::RootfsDesktop | Slot::SteamProton => {}
            Slot::VulkanDriver => {
                let icd = entry()?;
                out.env.push(("VK_ICD_FILENAMES".into(), icd.clone()));
                out.env.push(("VK_DRIVER_FILES".into(), icd));
            }
            Slot::Dxvk => {
                out.env.push(("LUNET_DXVK_DIR".into(), dir));
                out.env.push(("DXVK_LOG_LEVEL".into(), "error".into()));
                overrides.push(DXVK_DLLS);
            }
            Slot::Vkd3d => {
                out.env.push(("LUNET_VKD3D_DIR".into(), dir));
                out.env.push(("VKD3D_DEBUG".into(), "err".into()));
                overrides.push(VKD3D_DLLS);
            }
            Slot::X86Emulator => out.env.push(("LUNET_X86_EMULATOR".into(), entry()?)),
            // FEX_ROOTFS comes from `fex_rootfs` below: the manifest entry, not the bind root.
            Slot::FexRootfs | Slot::FexRootfsDir => {}
            Slot::SmokeHello => {}
            Slot::Wine => {
                out.env.push(("LUNET_WINE".into(), entry()?));
                out.env.push(("LUNET_WINE_DIR".into(), dir));
            }
            Slot::FexDll => {
                out.env.push(("LUNET_FEX_DLL_DIR".into(), dir));
            }
        }
    }
    if let Some(rootfs) = fex_rootfs(snapshot) {
        out.env.push(("FEX_ROOTFS".into(), rootfs));
    }
    if !overrides.is_empty() {
        out.env.push(("WINEDLLOVERRIDES".into(), overrides.join(";")));
    }
    out.env.push(("LUNET_COMPONENTS".into(), summary.join(";")));
    Ok(out)
}

/// Check that the unpacked tree of `c` contains its declared entry.
///
/// Directory-root slots ([`Slot::entry_is_directory_root`]) accept an existing directory
/// (`"."` / empty → the tree itself). Binary/file slots still require a regular file.
pub fn verify_entry(c: &Pinned) -> Result<()> {
    let Some(entry) = &c.entry else {
        return Ok(());
    };
    if c.slot.entry_is_directory_root() {
        let path = if entry.is_empty() || entry.as_str() == "." {
            c.tree.clone()
        } else {
            c.tree.join(entry)
        };
        if path.is_dir() {
            return Ok(());
        }
        return Err(ComponentError::Archive(format!("{} 解包后缺少目录 {entry}", c.id)));
    }
    if !c.tree.join(entry).is_file() {
        return Err(ComponentError::Archive(format!("{} 解包后缺少 {entry}", c.id)));
    }
    Ok(())
}
