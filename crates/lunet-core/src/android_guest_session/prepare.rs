use super::graphics::{LocalGraphics, VkDriverMode, local_graphics};
use super::{GuestKind, RootfsSource, SessionConfig, Shared, WorkerFailure, invalid, parse_sha};
use crate::android_components::device_tier;
use crate::component_trial::ComponentTrial;
use crate::guest_components::{self, GuestComponents, Lease, X86Translator};
use crate::launch_status::{self, LaunchError};
use lunet_components::direct_history::DirectAttempt;
use lunet_components::game_config::GameConfig;
use lunet_components::game_trial::GameTrial;
use lunet_components::session::verify_entry;
use lunet_components::tier::GpuTier;
use lunet_components::{ComponentError, extract};
use lunet_guest_launcher::steam_session;
use lunet_guest_launcher::{Bind, SessionDirs};
use lunet_pc_runtime::backend::GpuBackend;
use lunet_pc_runtime::session::FailureKind;
use std::path::Path;
use std::sync::atomic::Ordering;

pub(super) fn check_storage(
    config: &SessionConfig,
    shared: &Shared,
    files_dir: Option<&str>,
) -> Result<Option<String>, WorkerFailure> {
    let mut volume_host_dir: Option<String> = None;
    if matches!(config.kind, GuestKind::Desktop) {
        // Desktop sessions boot only the component store's desktop rootfs; refuse early (before
        // pinning) when it is missing, busy in the app's pre-unpack, or does not fit.
        let RootfsSource::Components(spec) = &config.source else {
            return Err(invalid("desktop session needs the component store".into()));
        };
        let tier = crate::components_api::dev_tier(spec.dev_tier.as_deref())
            .map_err(invalid)?
            .unwrap_or_else(device_tier);
        guest_components::desktop::launch_gate(spec, tier).map_err(|gate| {
            use guest_components::desktop::LaunchGate;
            let error = match &gate {
                LaunchGate::NotInstalled => LaunchError::DesktopNotInstalled,
                LaunchGate::SpaceInsufficient(_) => LaunchError::SpaceInsufficient,
                LaunchGate::Preparing | LaunchGate::Store(_) => LaunchError::ComponentsInvalid,
            };
            shared.launch_failed(error);
            invalid(gate.to_string())
        })?;
    }
    if let GuestKind::Steam { host_steam_dir } = &config.kind {
        // Before the rootfs import: host Steam dir must exist (may be empty; no steam.sh required).
        // An external-volume library that is already gone is game_volume_unavailable, not SteamMissing.
        let steam_host = Path::new(host_steam_dir);
        if !crate::local_app::library_bind::host_dir_accessible(steam_host)
            && crate::local_app::library_bind::unavailable_host_error(steam_host, files_dir)
                == LaunchError::GameVolumeUnavailable
        {
            shared.launch_failed(LaunchError::GameVolumeUnavailable);
            return Err(invalid("存放 Steam 的存储卡或外置存储现在不可用".into()));
        }
        steam_session::prepare_host_dir(steam_host).map_err(|error| {
            (
                FailureKind::SteamMissing,
                format!("Steam directory: {error}"),
            )
        })?;
        if crate::local_app::library_bind::is_external_volume_path(
            host_steam_dir,
            files_dir.unwrap_or(""),
        ) {
            volume_host_dir = Some(host_steam_dir.clone());
        }
    }
    if let GuestKind::WineApp(app) | GuestKind::LinuxApp(app) = &config.kind {
        // Only the resolved install directory is bound (validated path; must not be a symlink).
        let host_dir = app.bind().0;
        let host = Path::new(&host_dir);
        crate::local_app::check_host_dir(host).map_err(|e| {
            shared.launch_failed(crate::local_app::library_bind::unavailable_host_error(
                host, files_dir,
            ));
            invalid(e)
        })?;
        if crate::local_app::library_bind::is_external_volume_path(
            &app.host_dir,
            files_dir.unwrap_or(""),
        ) {
            volume_host_dir = Some(app.host_dir.clone());
        }
    }
    Ok(volume_host_dir)
}

/// The lease covers the imported tree and every process using the selected components.
pub(super) struct Components {
    pub(super) binds: Vec<Bind>,
    pub(super) env: Vec<(String, String)>,
    pub(super) game: Option<GameConfig>,
    pub(super) tier: Option<GpuTier>,
    pub(super) graphics: Option<LocalGraphics>,
    pub(super) game_trial: Option<GameTrial>,
    pub(super) direct_attempt: Option<DirectAttempt>,
    _lease: Option<Lease>,
}

pub(super) fn pin(
    config: &SessionConfig,
    dirs: &mut SessionDirs,
    shared: &Shared,
    component_trial: &mut ComponentTrial,
) -> Result<Option<Components>, WorkerFailure> {
    let spec = match &config.source {
        RootfsSource::Components(spec) => spec,
        RootfsSource::Bundle { bundle, sha, .. } => {
            shared.milestone("components_resolved");
            if !super::rootfs::import(&config.kind, shared, Path::new(&dirs.rootfs), bundle, sha)? {
                return Ok(None);
            }
            return Ok(Some(Components {
                binds: Vec::new(),
                env: Vec::new(),
                game: None,
                tier: None,
                graphics: None,
                game_trial: None,
                direct_attempt: None,
                _lease: None,
            }));
        }
    };
    shared.set_status("pinning components");
    let session = format!(
        "guest-{}",
        shared.record().map(|r| r.id).unwrap_or_default()
    );
    let profile = config.kind.profile();
    let tier = crate::components_api::dev_tier(spec.dev_tier.as_deref())
        .map_err(invalid)?
        .unwrap_or_else(device_tier);
    let windows_install = match &config.kind {
        GuestKind::WineApp(app) => Some((
            Path::new(&app.host_dir),
            (app.root == crate::local_app::LocalRoot::SteamLibrary).then_some(app.game_id.as_str()),
        )),
        _ => None,
    };
    let prepared =
        guest_components::prepare_for_title(spec, tier, profile, &session, windows_install)
            .map_err(invalid)?;
    let lease = Lease::new(spec, &session);
    for c in &prepared.unpack {
        // sessionStatus carries the percent (parsed by the Kotlin overlay); stopSession
        // is the cancel, answered between archive entries.
        shared.set_status(format!("unpacking {} {}", c.id, c.version));
        let last = std::cell::Cell::new(None);
        let unpacked = extract::unpack_with_progress(
            &c.payload,
            &c.sha256,
            &c.tree,
            &|| shared.stop.load(Ordering::Acquire),
            &|p| {
                if let Some(line) = guest_components::unpack_status(&c.id, &c.version, p, &last) {
                    shared.set_status(line);
                }
            },
        );
        if matches!(unpacked, Err(ComponentError::Cancelled)) {
            shared.set_status(guest_components::UNPACK_CANCELLED);
            return Ok(None);
        }
        unpacked
            .and_then(|_| verify_entry(c))
            .map_err(|e| invalid(e.to_string()))?;
    }
    shared.milestone("components_resolved");
    dirs.rootfs = prepared.rootfs_dir.clone();
    let rootfs = Path::new(&dirs.rootfs);
    if let Some(parent) = rootfs.parent() {
        std::fs::create_dir_all(parent).map_err(|e| invalid(format!("rootfs dir: {e}")))?;
    }
    let sha = parse_sha(&prepared.rootfs_sha256).map_err(invalid)?;
    if !super::rootfs::import(&config.kind, shared, rootfs, &prepared.rootfs_payload, &sha)? {
        return Ok(None);
    }
    let mut graphics = None;
    let vk_driver_mode = VkDriverMode::resolve(&prepared.env, Path::new(&config.dirs.runtime_dir));
    let pinned_icd = prepared
        .snapshot
        .get(lunet_components::manifest::Slot::VulkanDriver);
    // Recheck after unpack using this title's pinned driver rather than the global
    // selection. Keep the same choice through cache accounting and PRoot setup.
    if vk_driver_mode == VkDriverMode::Auto && !matches!(config.kind, GuestKind::Desktop) {
        let probe = || local_graphics(
            None,
            Some(Path::new(&dirs.native_lib_dir)),
            Some(Path::new(&spec.root)),
            Path::new(&dirs.runtime_dir).parent(),
            pinned_icd.map(|pin| pin.tree.as_path()),
        );
        let mut probed = probe();
        if spec.dev_tier.is_none() {
            if let (Some(report), Some(driver)) = (probed.pending_report, pinned_icd) {
                if !super::preflight::measure(dirs, shared, Path::new(&spec.root), &driver.tree, report)? {
                    return Ok(None);
                }
                probed = probe();
            }
            probed.check_launch(config).map_err(invalid)?;
        }
        graphics = Some(probed);
    }
    let driver_id = pinned_icd
        .map(|p| format!("{}@{}", p.id, p.version))
        .unwrap_or_else(|| "system-vulkan".to_owned());
    let effective_driver = graphics
        .as_ref()
        .and_then(|g| g.decision.backend)
        .map(GpuBackend::tag)
        .unwrap_or_else(|| vk_driver_mode.label());
    let android_icd = format!("{}|{}|{}", tier.name(), effective_driver, driver_id);
    let direct_attempt = steam_direct_attempt(config, spec, &prepared, &android_icd);
    let mut game_trial = None;
    if matches!(config.kind, GuestKind::WineApp(_))
        && spec.dev_tier.is_none()
        && config.engineering_guest_env.is_none()
        && let Some(game) = prepared.game.as_ref()
    {
        game_trial = GameTrial::from_launch(&prepared.snapshot, game, android_icd.clone());
    }
    // A title or the Steam shell cannot establish global component health. In
    // particular a title exit must never restore another game's global component pins.
    if prepared.snapshot.game.is_none()
        && config.steam_args.is_empty()
        && matches!(
            config.kind,
            GuestKind::Vkcube { .. } | GuestKind::D3d11 { .. }
        )
    {
        component_trial
            .begin(Path::new(&spec.root), &prepared.snapshot, &android_icd)
            .map_err(invalid)?;
    }
    // DXVK / VKD3D-Proton DLLs from the same pinned trees into the Wine prefix.
    shared.set_status("preparing Wine prefix");
    let synced_dlls = guest_components::sync_prefix(&prepared).map_err(invalid)?;
    if matches!(
        synced_dlls,
        lunet_components::wine_prefix::DllSync::Updated { .. }
    ) {
        // Host sync rewrote system32/syswow64 DLLs (e.g. reverting DXVK-Sarek back to
        // pinned DXVK 3.1.1); invalidate the guest overlay stamp so `lunet-wine` re-syncs
        // cleanly when `LUNET_DXVK_FORCE_SYNC=1` is active.
        let _ = std::fs::remove_file(prepared.prefix.join(".lunet-guest-dlls.stamp"));
    }
    // CJK font-name replacements: best effort, recorded as a diagnostics event; never
    // refuses the launch and leaves the status line alone.
    if let guest_components::PrefixFonts::Failed(reason) =
        guest_components::sync_prefix_fonts(&prepared)
    {
        eprintln!("lunet-guest: wine_fonts_sync_failed {reason}");
        crate::android_diagnostics::record_application(serde_json::json!({
            "event": "wine_fonts_sync_failed",
            "reason": reason,
        }));
    }
    let binds: Vec<Bind> = prepared
        .binds
        .into_iter()
        .map(|(host, guest)| Bind { host, guest })
        .collect();
    Ok(Some(Components {
        binds,
        env: prepared.env,
        game: prepared.game,
        tier: Some(tier),
        graphics,
        game_trial,
        direct_attempt,
        _lease: Some(lease),
    }))
}

fn steam_direct_attempt(
    config: &SessionConfig,
    spec: &GuestComponents,
    prepared: &guest_components::PreparedGuest,
    android_icd: &str,
) -> Option<DirectAttempt> {
    let GuestKind::WineApp(app) = &config.kind else {
        return None;
    };
    if !config.launch.direct || !config.launch.steam_api || config.engineering_guest_env.is_some() {
        return None;
    }
    let app_id = crate::play_session::steam_app_id(&app.game_id).ok()?;
    let (install, manifest) = lunet_components::library::installed_game(
        Path::new(config.direct_steam_dir.as_deref()?),
        app_id,
    )?;
    if Path::new(&app.host_dir).canonicalize().ok()? != install {
        return None;
    }
    DirectAttempt::new(
        &manifest,
        &install,
        &app.exe,
        spec.direct_runtime.as_deref()?,
        android_icd,
        &prepared.snapshot,
        prepared.game.as_ref()?,
    )
}

impl Components {
    fn host_path(&self, key: &str) -> Option<&Path> {
        self.env
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .and_then(|(_, guest)| self.binds.iter().find(|b| &b.guest == guest))
            .map(|b| Path::new(&b.host))
    }

    /// Returns whether a direct launch lacks the Steamworks bridge. Check before importing the rootfs.
    pub(super) fn check_wine(
        &self,
        config: &SessionConfig,
        shared: &Shared,
    ) -> Result<bool, WorkerFailure> {
        let mut steamworks_bridge_absent = false;
        if let GuestKind::WineApp(app) = &config.kind {
            // Before the rootfs import: the pinned Wine tree must carry PE modules for the game's
            // machine (a win64-only Wine cannot start a 32-bit game).
            let wine_host = self.host_path("LUNET_WINE_DIR");
            let machine = app.check_wine_pe(wine_host).map_err(|f| {
                shared.launch_failed(f.error);
                invalid(f.detail)
            })?;
            // A Steam direct launch of a game that ships steam_api*.dll: probe the Steamworks
            // bridge (lsteamclient) but do not refuse. A 0-frame exit is classified later.
            if config.launch.direct
                && let Some(wine) = wine_host
            {
                let prefix = self.host_path("WINEPREFIX");
                let found = launch_status::find_steamworks_bridge(
                    config.launch.steam_api,
                    wine,
                    prefix,
                    machine,
                );
                let lunet_bridge_ready =
                    config.direct_steam_dir.as_deref().is_some_and(|sd| {
                        Path::new(sd).join("linuxarm64/steamclient.so").is_file()
                    }) && Path::new(&config.dirs.native_lib_dir)
                        .join(crate::guest_evdev_shim::STEAM_BRIDGE_SHIPPED_NAME)
                        .is_file()
                        && Path::new(&config.dirs.runtime_dir)
                            .parent()
                            .is_some_and(|g| {
                                g.join(crate::guest_evdev_shim::STEAMCLIENT64_SHIPPED_NAME)
                                    .is_file()
                            });
                if config.launch.steam_api && found.is_none() && !lunet_bridge_ready {
                    steamworks_bridge_absent = true;
                    crate::android_diagnostics::record_application(serde_json::json!({
                        "event": "steamworks_bridge_absent",
                        "steam_api": true,
                        "lsteamclient": false,
                    }));
                }
                if let Some(found) = found {
                    eprintln!("lunet-guest: steamworks bridge {}", found.display());
                } else if lunet_bridge_ready {
                    eprintln!("lunet-guest: lunet clean-room steamworks bridge ready");
                }
            }
        }
        Ok(steamworks_bridge_absent)
    }

    pub(super) fn check_runtime(
        &self,
        config: &SessionConfig,
        rootfs_dir: &Path,
        shared: &Shared,
    ) -> Result<X86Translator, WorkerFailure> {
        // Native ARM64 Steam never needs an x86 runner itself. Direct x86 games are checked now,
        // after rootfs import, so Box64's runner/libraries are inspected on first launch too.
        let translator = guest_components::x86_translator(&self.env);
        let host_of_runtime = |guest: &str| {
            crate::local_app::host_path_of(
                guest,
                self.binds
                    .iter()
                    .map(|b| (b.host.as_str(), b.guest.as_str())),
            )
            .or_else(|| {
                guest
                    .starts_with('/')
                    .then(|| lunet_x86_runtime::host_path(rootfs_dir, guest))
            })
        };
        let runtime_check = match &config.kind {
            GuestKind::WineApp(_) => crate::local_app::check_wine_runtime(
                &self.env,
                self.game.as_ref().map_or(true, |g| g.dxvk),
                host_of_runtime,
            ),
            GuestKind::LinuxApp(app) => {
                let machine = match app.arch {
                    Some(crate::local_app::LocalArch::X86_64) => {
                        lunet_x86_runtime::ElfMachine::X86_64
                    }
                    Some(crate::local_app::LocalArch::I386) => lunet_x86_runtime::ElfMachine::I386,
                    _ => lunet_x86_runtime::ElfMachine::Aarch64,
                };
                crate::local_app::check_x86_runtime(
                    &translator,
                    machine,
                    &self.env,
                    host_of_runtime,
                )
            }
            _ => Ok(()),
        };
        runtime_check.map_err(|f| {
            shared.launch_failed(f.error);
            invalid(f.detail)
        })?;
        Ok(translator)
    }
}
