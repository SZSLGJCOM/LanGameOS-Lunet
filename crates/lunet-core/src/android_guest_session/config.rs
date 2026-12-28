use super::{Frontend, GuestKind, RootfsSource, SessionConfig, parse_sha};
use crate::launch_status::{self, LaunchError, LaunchMarks};
use crate::local_app::LocalApp;
use crate::play_session::{LinuxGuestLaunchSpec, LinuxGuestProgram};
use lunet_components::desktop as desktop_session;
use lunet_components::session::GuestProfile;
use lunet_components::title_library::TitleSource;
use lunet_guest_launcher::{GuestExit, SessionDirs};
use lunet_pc_runtime::present_watchdog_policy::LocalSessionClass;
use lunet_pc_runtime::session::{ExitRule, FailureKind, session_exit_failure};
use std::path::{Path, PathBuf};

/// Session kinds in `startSession` strings (`LocalGuestPlaybackSource.GuestSessionType`).
const KIND_VKCUBE: &str = "vkcube";
const KIND_STEAM: &str = "steam";
const KIND_D3D11: &str = "d3d11";
const KIND_X11ECHO: &str = "x11echo";
const KIND_XIMECHO: &str = "ximecho";
const KIND_DESKTOP: &str = "desktop";
const X11_ECHO_FIRST_FRAME_MS: u64 = 90_000;
const XIM_FIRST_FRAME_MS: u64 = 90_000;

impl GuestKind {
    /// `kind` then the rest of the `startSession` strings: the guest argv for vkcube, exactly
    /// the host Steam directory for steam.
    pub(super) fn parse(kind: &str, rest: Vec<String>) -> Result<Self, String> {
        match kind {
            KIND_VKCUBE if rest.is_empty() => Err("guest program is empty".into()),
            KIND_VKCUBE => Ok(Self::Vkcube { program: rest }),
            KIND_D3D11 if rest.is_empty() => Err("guest program is empty".into()),
            KIND_D3D11 => Ok(Self::D3d11 { program: rest }),
            KIND_STEAM => match <[String; 1]>::try_from(rest) {
                Ok([host_steam_dir]) => Ok(Self::Steam { host_steam_dir }),
                Err(rest) => Err(format!(
                    "steam session takes one Steam directory, got {}",
                    rest.len()
                )),
            },
            KIND_X11ECHO => Ok(Self::X11Echo {
                echo_host_path: rest.into_iter().next(),
            }),
            KIND_XIMECHO => Ok(Self::XimEcho {
                bridge_host_path: rest.into_iter().next(),
            }),
            KIND_DESKTOP if rest.is_empty() => Ok(Self::Desktop),
            KIND_DESKTOP => Err("desktop session takes no arguments".into()),
            other => Err(format!("unknown session kind {other:?}")),
        }
    }

    pub(super) fn presentation_class(&self) -> LocalSessionClass {
        match self {
            Self::Vkcube { .. } => LocalSessionClass::Vkcube,
            Self::D3d11 { .. } | Self::WineApp(_) | Self::LinuxApp(_) => {
                LocalSessionClass::D3d11OrWine
            }
            Self::Steam { .. } => LocalSessionClass::Steam,
            Self::X11Echo { .. } => LocalSessionClass::StartupOnly {
                first_frame_ms: match std::env::var("LUNET_OFFICIAL_OPENTTD").as_deref() {
                    Ok("1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON") => 180_000,
                    _ => X11_ECHO_FIRST_FRAME_MS,
                },
            },
            Self::XimEcho { .. } => LocalSessionClass::StartupOnly {
                first_frame_ms: XIM_FIRST_FRAME_MS,
            },
            Self::Desktop => LocalSessionClass::StartupOnly {
                first_frame_ms: desktop_session::FIRST_FRAME_MS,
            },
        }
    }

    /// `session_kind=` token ([`launch_status`]): the lowercase session type.
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Vkcube { .. } => KIND_VKCUBE,
            Self::D3d11 { .. } => KIND_D3D11,
            Self::Steam { .. } => KIND_STEAM,
            Self::X11Echo { .. } => KIND_X11ECHO,
            Self::XimEcho { .. } => KIND_XIMECHO,
            Self::WineApp(_) => "wineapp",
            Self::LinuxApp(_) => "linuxapp",
            Self::Desktop => KIND_DESKTOP,
        }
    }

    /// Component-store session type: selects the rootfs variant and the Wine prefix.
    ///
    /// Direct-launched Steam games (`LocalRoot::SteamLibrary`) use `GuestProfile::Steam` so they
    /// share the Steam rootfs (`Xwayland` available for x86 Wine under FEX) and match Home's
    /// Steam readiness check without requiring the separate `m1` rootfs.
    pub(super) fn profile(&self) -> GuestProfile {
        match self {
            Self::Vkcube { .. } | Self::D3d11 { .. } => GuestProfile::Vkcube,
            Self::WineApp(app) if app.root == crate::local_app::LocalRoot::SteamLibrary => {
                GuestProfile::Steam
            }
            Self::WineApp(_) => GuestProfile::Vkcube,
            Self::Steam { .. }
            | Self::X11Echo { .. }
            | Self::XimEcho { .. }
            | Self::LinuxApp(_) => GuestProfile::Steam,
            Self::Desktop => GuestProfile::Desktop,
        }
    }

    /// Session failure for a guest exit; the rules (and their host tests) live in
    /// `lunet_pc_runtime::session::session_exit_failure`. The native ARM64 Steam client ending
    /// before its first frame is a launch failure of that client (not x86/box64), and a signal
    /// exit (`128 + n`) is `ClientCrashed` before or after the first frame.
    pub(super) fn exit_failure(&self, exit: GuestExit, presented: u64) -> Option<FailureKind> {
        let rule = match self {
            Self::Steam { .. } => ExitRule::NativeClient,
            Self::WineApp(_) => ExitRule::WindowsApp,
            _ => ExitRule::Other,
        };
        let code = match exit {
            GuestExit::Clean => Some(0),
            GuestExit::Failed { code } => code,
        };
        session_exit_failure(rule, code, presented)
    }
}

/// Local / Epic direct title launch: the title's own executable under Wine, no launcher. A
/// refusal throws `launch_error=<code> …` from PlaySessionNative.start, never with
/// `launch_suggest=steam_client` (there is no Steam client route for these titles).
/// Library whitelist + title-shadow of a local / Epic direct launch, before resolve.
fn refuse_library(
    source: TitleSource,
    library_dir: &str,
    game: &str,
    runtime_dir: &str,
) -> Result<(), String> {
    use crate::local_app::library_bind::{self, LibraryKind};
    let kind = match source {
        TitleSource::Local => LibraryKind::Games,
        TitleSource::Epic => LibraryKind::Epic,
        TitleSource::Gog => LibraryKind::Gog,
    };
    let files = library_bind::files_dir_of(runtime_dir).ok_or_else(|| {
        launch_status::start_failure(
            LaunchError::LibraryDirNotAllowed,
            false,
            "无法确定应用的私有目录，拒绝启动游戏库",
        )
    })?;
    library_bind::allow_library_dir(library_dir, files, kind)
        .map_err(|f| launch_status::start_failure(f.error, false, &f.detail))?;
    if library_bind::bind_id_too_long(game) {
        return Err(launch_status::start_failure(
            LaunchError::LibraryDirNotAllowed,
            false,
            "游戏 id 含 ':' 且编码后超过路径长度限制",
        ));
    }
    crate::local_app::title_shadow::refuse_shadowed(source, library_dir, game, runtime_dir)
}

fn refuse_steam_library(host_steam_dir: &str, runtime_dir: &str) -> Result<(), String> {
    use crate::local_app::library_bind::{self, LibraryKind};
    let files = library_bind::files_dir_of(runtime_dir).ok_or_else(|| {
        launch_status::start_failure(
            LaunchError::LibraryDirNotAllowed,
            false,
            "无法确定应用的私有目录，拒绝启动 Steam 游戏库",
        )
    })?;
    library_bind::allow_library_dir(host_steam_dir, files, LibraryKind::Steam)
        .map_err(|f| launch_status::start_failure(f.error, false, &f.detail))
}

/// External-volume host path that is already gone (unplugged / unmounted) becomes
/// `game_volume_unavailable` before title resolve, so it is not reported as a missing install.
fn refuse_if_volume_unavailable(host_dir: &str, runtime_dir: &str) -> Result<(), String> {
    use crate::local_app::library_bind;
    let files = library_bind::files_dir_of(runtime_dir);
    let host = Path::new(host_dir);
    if library_bind::host_dir_accessible(host) {
        return Ok(());
    }
    if library_bind::unavailable_host_error(host, files) == LaunchError::GameVolumeUnavailable {
        return Err(launch_status::start_failure(
            LaunchError::GameVolumeUnavailable,
            false,
            "存放游戏的存储卡或外置存储现在不可用",
        ));
    }
    Ok(())
}

fn direct_title(source: TitleSource, library_dir: &str, game: &str) -> Result<GuestKind, String> {
    let title = lunet_components::title_library::resolve(source, Path::new(library_dir), game)
        .map_err(|e| launch_status::start_failure(e.kind.into(), false, &e.detail))?;
    // Launch arguments recorded at import (local) or in the manifest (Epic); argv elements after
    // the executable, never shell-parsed (`LocalApp::wine_program`). Only their count is logged.
    let args = lunet_components::title_library::launch_args(source, Path::new(library_dir), game)
        .map_err(|e| launch_status::start_failure(e.kind.into(), false, &e.detail))?;
    eprintln!(
        "lunet-guest: {source:?} direct id={:?} exe={:?} machine={:?} args={}",
        title.id,
        title.target.exe,
        title.target.machine,
        args.len()
    );
    let mut app = LocalApp::from_title(&title);
    app.args = args;
    Ok(GuestKind::WineApp(app))
}

impl SessionConfig {
    /// Builds a `PlaySession` config from a validated launch spec.
    pub(crate) fn from_launch(spec: LinuxGuestLaunchSpec) -> Result<Self, String> {
        spec.validate()?;
        let components_game = spec.components.as_ref().and_then(|c| c.game.as_deref());
        let steam_game = spec.guest.steam_game(components_game).map(str::to_owned);
        let steam_args = spec.guest.steam_client_args(components_game);
        let mut launch = LaunchMarks::default();
        let mut direct_steam_dir = None;
        let kind = match spec.guest {
            LinuxGuestProgram::Vkcube { program } => GuestKind::parse(KIND_VKCUBE, program)?,
            LinuxGuestProgram::D3d11 { program } => GuestKind::parse(KIND_D3D11, program)?,
            LinuxGuestProgram::Steam { host_steam_dir, .. } => {
                refuse_steam_library(&host_steam_dir, &spec.runtime_dir)?;
                refuse_if_volume_unavailable(&host_steam_dir, &spec.runtime_dir)?;
                GuestKind::parse(KIND_STEAM, vec![host_steam_dir])?
            }
            LinuxGuestProgram::SteamDirect {
                host_steam_dir,
                game,
            } => {
                // Direct title launch: the installed game's own executable under Wine, no client.
                refuse_steam_library(&host_steam_dir, &spec.runtime_dir)?;
                refuse_if_volume_unavailable(&host_steam_dir, &spec.runtime_dir)?;
                let app_id = crate::play_session::steam_app_id(&game)?;
                // A refusal throws `launch_error=<code> …` from PlaySessionNative.start.
                // Respect explicit LUNET_EAC_OFFLINE=0 opt-out; otherwise allow offline single-
                // player direct launch for EAC titles shipping a separate start_protected_game.exe
                // launcher (saves ~1.5 GiB Steam/CEF RAM on mobile devices).
                let eac_offline = std::env::var(lunet_components::game_config::EAC_OFFLINE_ENV)
                    .map(|v| v.trim() != "0")
                    .unwrap_or(true);
                let direct = lunet_components::direct_launch::resolve_with_eac_offline(
                    Path::new(&host_steam_dir),
                    app_id,
                    eac_offline,
                )
                .map_err(|e| launch_status::start_failure(e.kind.into(), true, &e.detail))?;
                eprintln!(
                    "lunet-guest: steam direct app={} exe={:?} machine={:?} steam_api={}",
                    direct.app_id,
                    direct.target.exe,
                    direct.target.machine,
                    direct.target.steam_api
                );
                launch = LaunchMarks::direct(direct.target.steam_api);
                direct_steam_dir = Some(host_steam_dir);
                GuestKind::WineApp(LocalApp::from_steam_direct(&direct))
            }
            LinuxGuestProgram::LocalDirect {
                host_games_dir,
                game,
            } => {
                refuse_library(
                    TitleSource::Local,
                    &host_games_dir,
                    &game,
                    &spec.runtime_dir,
                )?;
                refuse_if_volume_unavailable(&host_games_dir, &spec.runtime_dir)?;
                direct_title(TitleSource::Local, &host_games_dir, &game)?
            }
            LinuxGuestProgram::EpicDirect {
                host_epic_dir,
                game,
            } => {
                refuse_library(TitleSource::Epic, &host_epic_dir, &game, &spec.runtime_dir)?;
                refuse_if_volume_unavailable(&host_epic_dir, &spec.runtime_dir)?;
                direct_title(TitleSource::Epic, &host_epic_dir, &game)?
            }
            LinuxGuestProgram::GogDirect { host_gog_dir, game } => {
                refuse_library(TitleSource::Gog, &host_gog_dir, &game, &spec.runtime_dir)?;
                refuse_if_volume_unavailable(&host_gog_dir, &spec.runtime_dir)?;
                direct_title(TitleSource::Gog, &host_gog_dir, &game)?
            }
            LinuxGuestProgram::Desktop {} => GuestKind::Desktop,
            LinuxGuestProgram::WineApp(app) => GuestKind::WineApp(app),
            LinuxGuestProgram::LinuxApp(app) => GuestKind::LinuxApp(app),
            LinuxGuestProgram::X11Echo { echo_host_path } => {
                GuestKind::parse(KIND_X11ECHO, echo_host_path.into_iter().collect())?
            }
            LinuxGuestProgram::XimEcho { bridge_host_path } => {
                GuestKind::parse(KIND_XIMECHO, bridge_host_path.into_iter().collect())?
            }
        };
        // Use the imported bundle when its path, digest and destination are all present.
        let (rootfs, source) = match (
            spec.rootfs_bundle.as_ref(),
            spec.rootfs_sha256.as_ref(),
            spec.rootfs_dir.as_ref(),
        ) {
            (Some(bundle), Some(sha), Some(dir)) => (
                dir.clone(),
                RootfsSource::Bundle {
                    bundle: PathBuf::from(bundle),
                    sha: parse_sha(sha)?,
                    steam_game,
                },
            ),
            _ => {
                let mut components = spec.components.ok_or_else(|| {
                    "Linux guest components required without rootfsBundle".to_owned()
                })?;
                // The executable / Steam URI owns its game identity, even with older or
                // inconsistent callers which also supply a component settings key.
                match &kind {
                    GuestKind::Steam { .. } => components.game = steam_game,
                    GuestKind::WineApp(app) | GuestKind::LinuxApp(app)
                        if matches!(
                            app.root,
                            crate::local_app::LocalRoot::SteamLibrary
                                | crate::local_app::LocalRoot::Imported
                        ) =>
                    {
                        components.game = Some(app.game_id.clone());
                    }
                    _ => {}
                }
                (String::new(), RootfsSource::Components(components))
            }
        };
        Ok(Self {
            dirs: SessionDirs {
                native_lib_dir: spec.native_lib_dir,
                rootfs,
                runtime_dir: spec.runtime_dir,
                tmp_dir: spec.tmp_dir,
            },
            source,
            kind,
            frontend: Frontend::PlaySession,
            stream_available: spec.stream_available,
            engineering_guest_env: spec.engineering_guest_env,
            steam_args,
            direct_steam_dir,
            launch,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FailureKind, GuestExit, GuestKind, GuestProfile, KIND_D3D11, KIND_DESKTOP, KIND_STEAM,
        KIND_VKCUBE, LocalSessionClass, desktop_session,
    };

    #[test]
    fn session_kinds_parse_from_start_strings() {
        let vk = GuestKind::parse(KIND_VKCUBE, vec!["/usr/bin/vkcube".into()]).expect("vkcube");
        assert_eq!(vk.presentation_class(), LocalSessionClass::Vkcube);
        assert!(GuestKind::parse(KIND_VKCUBE, vec![]).is_err());
        let desktop = GuestKind::parse(KIND_DESKTOP, vec![]).expect("desktop");
        assert_eq!(
            desktop.presentation_class().first_frame_ms(),
            desktop_session::FIRST_FRAME_MS
        );
        assert_eq!(desktop.profile(), GuestProfile::Desktop);
        assert_eq!(desktop.name(), "desktop");
        assert!(desktop.presentation_class().stall_watchdog().is_none());
        assert!(GuestKind::parse(KIND_DESKTOP, vec!["x".into()]).is_err());
        let steam = GuestKind::parse(KIND_STEAM, vec!["/sdcard/steam".into()]).expect("steam");
        assert_eq!(steam.presentation_class(), LocalSessionClass::Steam);
        let d3d11 =
            GuestKind::parse(KIND_D3D11, vec!["/usr/bin/lunet-d3d11".into()]).expect("d3d11");
        assert_eq!(d3d11.presentation_class(), LocalSessionClass::D3d11OrWine);
        assert!(matches!(d3d11.profile(), GuestProfile::Vkcube));
        assert!(GuestKind::parse(KIND_D3D11, vec![]).is_err());
        assert!(GuestKind::parse(KIND_STEAM, vec![]).is_err());
        assert!(GuestKind::parse(KIND_STEAM, vec!["/a".into(), "/b".into()]).is_err());
        assert!(GuestKind::parse("wine", vec!["/x".into()]).is_err());
    }

    #[test]
    fn steam_exit_before_first_frame_is_a_native_launch_failure() {
        // Rules and the full table: lunet-pc-runtime session.rs (host tests). This only checks
        // the GuestKind/GuestExit mapping onto them.
        let steam = GuestKind::parse(KIND_STEAM, vec!["/sdcard/steam".into()]).expect("steam");
        let vk = GuestKind::parse(KIND_VKCUBE, vec!["/usr/bin/vkcube".into()]).expect("vkcube");
        let crashed = GuestExit::Failed { code: Some(1) };
        let segv = GuestExit::Failed { code: Some(139) };
        assert_eq!(
            steam.exit_failure(GuestExit::Clean, 0),
            Some(FailureKind::SpawnFailed)
        );
        assert_eq!(
            steam.exit_failure(crashed, 0),
            Some(FailureKind::SpawnFailed)
        );
        assert_eq!(
            steam.exit_failure(segv, 0),
            Some(FailureKind::ClientCrashed)
        );
        assert_eq!(
            steam.exit_failure(segv, 3),
            Some(FailureKind::ClientCrashed)
        );
        assert_eq!(vk.exit_failure(segv, 0), Some(FailureKind::SpawnFailed));
        assert_eq!(
            steam.exit_failure(crashed, 3),
            Some(FailureKind::SpawnFailed)
        );
        assert_eq!(steam.exit_failure(GuestExit::Clean, 3), None);
        assert_eq!(vk.exit_failure(crashed, 0), Some(FailureKind::SpawnFailed));
    }
}
