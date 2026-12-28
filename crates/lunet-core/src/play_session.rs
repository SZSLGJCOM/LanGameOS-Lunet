//! One lifecycle for every Lunet play mode: `start(LaunchSpec, surface)`, `set_surface`, `stop`.
//!
//! Backends keep their real resources. MediaCodec decodes PC streams, so its Surface stays
//! with the platform decoder; the Linux guest presents into an `ANativeWindow` owned natively.
//! This module holds the platform-neutral launch contract and the shared handle space; the JNI
//! dispatch lives in `android_play_session`.

use crate::guest_components::GuestComponents;
use crate::{
    LunetDecoderProbeOutcome, LunetDeviceClass, LunetPlaybackCapabilities, LunetPlaybackTarget,
};
use lunet_stream_protocol::{SofaInputCapabilities, SofaMediaProfile, SofaReceiverVideoCapabilities};
use lunet_stream_transport::{MediaFrameCadence, SofaLinkMediaSubscriberId};
use serde::Deserialize;
use std::{
    net::SocketAddr,
    num::{NonZeroU32, NonZeroU64},
    sync::atomic::{AtomicU64, Ordering},
};

/// Specs are bounded before parsing; receiver mode inventories stay well below this.
pub(crate) const MAX_LAUNCH_SPEC_BYTES: usize = 64 * 1024;

static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

/// Handles are unique across backends so `set_surface`/`status`/`stop` dispatch by handle alone.
pub(crate) fn next_handle() -> u64 {
    NEXT_HANDLE.fetch_add(1, Ordering::Relaxed)
}

/// What to play; the JSON `kind` tag selects the backend.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum LaunchSpec {
    PcStream(Box<StreamLaunchSpec>),
    LinuxGuest(Box<LinuxGuestLaunchSpec>),
}

impl LaunchSpec {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_LAUNCH_SPEC_BYTES {
            return Err(format!(
                "Launch spec exceeds {MAX_LAUNCH_SPEC_BYTES} bytes ({} bytes)",
                text.len()
            ));
        }
        serde_json::from_str(text).map_err(|error| format!("Invalid launch spec: {error}"))
    }
}

/// An authorized nearby PC host. Client identity bytes travel beside the spec, never in it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StreamLaunchSpec {
    endpoint: String,
    host_fingerprint: String,
    subscriber_id: String,
    mime: String,
    media_profile: String,
    /// Unsigned decimal; the streaming video session identity is an opaque 64-bit hash.
    video_session_id: String,
    audio_session_id: Option<String>,
    width: u32,
    height: u32,
    fps_numerator: u32,
    fps_denominator: u32,
    /// Zero leaves the download rate to the host.
    download_limit_bps: u64,
    /// `SurfaceDecoderKind.nativeValue`: 1 hardware, 2 software, 3 emulator.
    decoder_kind: i32,
    input_capabilities: Option<SofaInputCapabilities>,
    receiver_modes: Option<SofaReceiverVideoCapabilities>,
}

/// A validated PC streaming launch, ready for the receiver to connect.
pub(crate) struct StreamLaunch {
    pub(crate) server_addr: SocketAddr,
    pub(crate) host_certificate_fingerprint: String,
    pub(crate) subscriber_id: SofaLinkMediaSubscriberId,
    pub(crate) video_session: NonZeroU64,
    pub(crate) audio_session: Option<NonZeroU64>,
    pub(crate) download_limit_bps: Option<NonZeroU64>,
    pub(crate) capabilities: LunetPlaybackCapabilities,
    pub(crate) input_capabilities: Option<SofaInputCapabilities>,
    pub(crate) rendered_outcome: LunetDecoderProbeOutcome,
}

impl StreamLaunchSpec {
    pub(crate) fn resolve(self) -> Result<StreamLaunch, String> {
        let rendered_outcome = match self.decoder_kind {
            1 => LunetDecoderProbeOutcome::HardwareSurfaceReady,
            2 if cfg!(debug_assertions) => LunetDecoderProbeOutcome::SoftwareSurfaceReady,
            3 if cfg!(debug_assertions) => LunetDecoderProbeOutcome::EmulatorSurfaceReady,
            _ => {
                return Err(
                    "Lunet requires a configured hardware decoder outside emulator validation"
                        .to_owned(),
                );
            }
        };
        let codec =
            crate::android_decoder_codec(&self.mime).ok_or("Unsupported Lunet video codec")?;
        let profile = match self.media_profile.as_str() {
            "sdr8_bt709_limited_420" => SofaMediaProfile::default(),
            "hdr10_main10_bt2020_pq_full_420" => {
                SofaMediaProfile::hdr10_main10_bt2020_pq_full_420()
            }
            _ => return Err("Unsupported Lunet color profile".to_owned()),
        };
        let cadence = MediaFrameCadence::new(self.fps_numerator, self.fps_denominator)
            .map_err(|error| error.to_string())?;
        let target = LunetPlaybackTarget::new(self.width, self.height, cadence)
            .map_err(|error| error.to_string())?;
        let mut capabilities = LunetPlaybackCapabilities::awaiting_first_surface_frame(
            LunetDeviceClass::Phone,
            target,
            codec,
        )
        .with_media_profile(profile)?;
        if let Some(modes) = self.receiver_modes {
            capabilities = capabilities.with_receiver_modes(modes, profile)?;
        }
        let input_capabilities = self
            .input_capabilities
            .map(SofaInputCapabilities::validate)
            .transpose()?;
        Ok(StreamLaunch {
            server_addr: self
                .endpoint
                .parse()
                .map_err(|_| "Invalid host endpoint".to_owned())?,
            host_certificate_fingerprint: self.host_fingerprint,
            subscriber_id: SofaLinkMediaSubscriberId::new(self.subscriber_id)
                .map_err(|error| error.to_string())?,
            video_session: session_id(&self.video_session_id)?,
            audio_session: self
                .audio_session_id
                .as_deref()
                .map(session_id)
                .transpose()?,
            download_limit_bps: NonZeroU64::new(self.download_limit_bps),
            capabilities,
            input_capabilities,
            rendered_outcome,
        })
    }
}

fn session_id(text: &str) -> Result<NonZeroU64, String> {
    text.parse::<u64>()
        .ok()
        .and_then(NonZeroU64::new)
        .ok_or_else(|| "Session identity must be a nonzero unsigned decimal".to_owned())
}

/// A local Linux guest: rootfs import, PRoot guest process, Wayland compositor presenting into
/// the Surface, AAudio output and the guest gamepad. Paths are app-private Android paths. The
/// rootfs and the injected Turnip/DXVK/VKD3D/FEX come from the component store
/// ([`crate::guest_components`]), pinned when the session starts.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LinuxGuestLaunchSpec {
    pub(crate) native_lib_dir: String,
    pub(crate) runtime_dir: String,
    pub(crate) tmp_dir: String,
    /// Component store selection for launches without an imported rootfs bundle.
    #[serde(default)]
    pub(crate) components: Option<GuestComponents>,
    /// Absolute host path of an imported rootfs `*.tar.zst`.
    #[serde(default)]
    pub(crate) rootfs_bundle: Option<String>,
    /// Pinned whole-archive SHA-256 hex for [`Self::rootfs_bundle`].
    #[serde(default)]
    pub(crate) rootfs_sha256: Option<String>,
    /// Absolute host path of the imported rootfs tree directory.
    #[serde(default)]
    pub(crate) rootfs_dir: Option<String>,
    /// Whether a paired PC host can take this title if the local guest fails.
    /// Defaults to false: EngineeringLaunch / unmapped guest sessions must not claim a streaming route.
    #[serde(default)]
    pub(crate) stream_available: bool,
    /// One-shot `LUNET_*` payload for this launch only. Re-classified at
    /// spawn; never written to disk or the rootfs.
    #[serde(default)]
    pub(crate) engineering_guest_env: Option<String>,
    pub(crate) guest: LinuxGuestProgram,
}

/// Client UI requests do not launch a title or select its component pins.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum SteamClientAction {
    Install {
        #[serde(rename = "appId", deserialize_with = "client_app_id")]
        app_id: NonZeroU32,
    },
    ControllerConfig {
        #[serde(rename = "layoutId", deserialize_with = "controller_layout_id")]
        layout_id: NonZeroU64,
        #[serde(rename = "appId", deserialize_with = "client_app_id")]
        app_id: NonZeroU32,
    },
    Downloads {},
}

fn controller_layout_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<NonZeroU64, D::Error> {
    let text = String::deserialize(deserializer)?;
    text.parse::<NonZeroU64>()
        .ok()
        .filter(|id| id.to_string() == text)
        .ok_or_else(|| serde::de::Error::custom("Steam Input requires a canonical positive u64 layout ID"))
}

fn client_app_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<NonZeroU32, D::Error> {
    let text = String::deserialize(deserializer)?;
    text.parse::<NonZeroU32>()
        .ok()
        .filter(|id| id.to_string() == text)
        .ok_or_else(|| serde::de::Error::custom("Steam client requires a canonical positive u32 AppID"))
}

/// What the guest runs; mirrors `android_guest_session::GuestKind`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum LinuxGuestProgram {
    /// A native aarch64 Wayland client inside the rootfs (argv, absolute program path).
    Vkcube { program: Vec<String> },
    /// Wine + DXVK D3D11 runner inside the rootfs (argv, absolute program path).
    D3d11 { program: Vec<String> },
    /// Native ARM64 Steam; host directory is bound at `/opt/steam`.
    Steam {
        #[serde(rename = "hostSteamDir")]
        host_steam_dir: String,
        /// Steam app id to open (`steam://rungameid/<id>`). Carried here so it also reaches
        /// bundle-mode sessions, which have no `components.game`.
        #[serde(default)]
        game: Option<String>,
        #[serde(default)]
        action: Option<SteamClientAction>,
        /// First confirmed official download, in place of the run URI. The same client
        /// keeps this game's pins while Lunet waits for the other dependencies.
        #[serde(default, rename = "protonInstall")]
        proton_install: Option<String>,
    },
    /// An installed Steam game started directly under the pinned Wine, without the Steam
    /// client: the session resolves the game's install directory and executable from the
    /// Steam library and runs it as a [`Self::WineApp`] with `root: steamLibrary`.
    SteamDirect {
        #[serde(rename = "hostSteamDir")]
        host_steam_dir: String,
        /// Steam AppID.
        game: String,
    },
    /// A local game folder `<hostGamesDir>/<game>` started directly under the pinned Wine: the
    /// session picks its executable (`lunet_components::title_library`) and runs it as a
    /// [`Self::WineApp`]. No Steam client route.
    LocalDirect {
        #[serde(rename = "hostGamesDir")]
        host_games_dir: String,
        /// Folder name inside `hostGamesDir`.
        game: String,
    },
    /// An Epic install copied with its manifest (`<hostEpicDir>/Manifests/*.item`) started
    /// directly under the pinned Wine, without the Epic launcher.
    EpicDirect {
        #[serde(rename = "hostEpicDir")]
        host_epic_dir: String,
        /// Epic `AppName`.
        game: String,
    },
    /// A GOG offline/DRM-Free install (`<hostGogDir>/*/goggame-*.info`) started directly under Wine.
    GogDirect {
        #[serde(rename = "hostGogDir")]
        host_gog_dir: String,
        /// GOG `gameId` or folder id.
        game: String,
    },
    /// An imported Windows game under Wine on the vkcube (m1) rootfs.
    WineApp(crate::local_app::LocalApp),
    /// An imported Linux game on the SteamOS rootfs (arm64 native, x86 under FEX).
    LinuxApp(crate::local_app::LocalApp),
    /// Independent homemade X11 echo guest. Not Steam.
    #[serde(rename = "x11echo")]
    X11Echo {
        #[serde(default, rename = "echoHostPath")]
        echo_host_path: Option<String>,
    },
    /// Session-scoped homemade XIM bridge guest. Not Steam.
    #[serde(rename = "ximecho")]
    XimEcho {
        #[serde(default, rename = "bridgeHostPath")]
        bridge_host_path: Option<String>,
    },
    /// KDE Plasma desktop (`{"desktop":{}}`): `/usr/local/bin/lunet-plasma` on the component
    /// store's desktop rootfs (`rootfsDesktop`). No bundle mode.
    Desktop {},
}

impl LinuxGuestProgram {
    /// Steam app id requested by the launch: the program's own `game`, else `components.game`
    /// (older Kotlin builds only set the latter, which bundle mode does not have).
    pub(crate) fn steam_game<'a>(&'a self, components_game: Option<&'a str>) -> Option<&'a str> {
        match self {
            Self::Steam { action: Some(_), .. } => None,
            Self::Steam { game: Some(game), .. } => Some(game.as_str()),
            Self::Steam { .. } => components_game,
            _ => None,
        }
    }

    /// Only the typed client request can supply the launcher's positional argument.
    pub(crate) fn steam_client_args(&self, components_game: Option<&str>) -> Vec<String> {
        match self {
            Self::Steam { proton_install: Some(id), .. } => vec![format!("steam://install/{id}")],
            Self::Steam { action: Some(SteamClientAction::Install { app_id }), .. } => {
                vec![format!("steam://install/{app_id}")]
            }
            Self::Steam { action: Some(SteamClientAction::ControllerConfig { app_id, layout_id }), .. } => {
                vec![format!("steam://controllerconfig/{app_id}/{layout_id}")]
            }
            Self::Steam { action: Some(SteamClientAction::Downloads {}), .. } => {
                vec!["steam://open/downloads".to_owned()]
            }
            _ => crate::guest_components::steam_game_args(self.steam_game(components_game)),
        }
    }
}

impl LinuxGuestLaunchSpec {
    /// Rejects relative paths, an empty catalog and empty programs before any I/O.
    pub(crate) fn validate(&self) -> Result<(), String> {
        for (what, path) in [
            ("nativeLibDir", &self.native_lib_dir),
            ("runtimeDir", &self.runtime_dir),
            ("tmpDir", &self.tmp_dir),
        ] {
            if !path.starts_with('/') {
                return Err(format!("Linux guest {what} must be an absolute path"));
            }
        }
        let bundle_mode = self.rootfs_bundle.is_some()
            || self.rootfs_sha256.is_some()
            || self.rootfs_dir.is_some();
        if bundle_mode {
            let bundle = self
                .rootfs_bundle
                .as_deref()
                .ok_or_else(|| "rootfsBundle required with rootfsSha256/rootfsDir".to_owned())?;
            let sha = self
                .rootfs_sha256
                .as_deref()
                .ok_or_else(|| "rootfsSha256 required with rootfsBundle".to_owned())?;
            let dir = self
                .rootfs_dir
                .as_deref()
                .ok_or_else(|| "rootfsDir required with rootfsBundle".to_owned())?;
            for (what, path) in [("rootfsBundle", bundle), ("rootfsDir", dir)] {
                if !path.starts_with('/') {
                    return Err(format!("Linux guest {what} must be an absolute path"));
                }
            }
            if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("rootfsSha256 must be 64 hex chars".to_owned());
            }
        } else {
            let components = self
                .components
                .as_ref()
                .ok_or_else(|| "组件清单未配置（files/components/catalog.json）".to_owned())?;
            if !components.root.starts_with('/') {
                return Err("Linux guest components.root must be an absolute path".to_owned());
            }
            if components.catalog.trim().is_empty() {
                return Err("组件清单未配置（files/components/catalog.json）".to_owned());
            }
            if components.abi.is_empty() {
                return Err("Linux guest components.abi is empty".to_owned());
            }
        }
        match &self.guest {
            LinuxGuestProgram::Vkcube { program } | LinuxGuestProgram::D3d11 { program } => {
                match program.first() {
                    Some(path) if path.starts_with('/') => Ok(()),
                    Some(_) => Err("Linux guest program must be an absolute guest path".to_owned()),
                    None => Err("Linux guest program is empty".to_owned()),
                }
            }
            LinuxGuestProgram::Steam { proton_install: Some(id), game, action, .. }
                if !matches!(id.as_str(), "4628740" | "4185400") || action.is_some()
                    || !game.as_deref().is_some_and(|v| v.parse::<NonZeroU32>()
                        .is_ok_and(|n| n.to_string() == v))
                    || self.components.as_ref().and_then(|c| c.game.as_ref())
                        .is_some_and(|component| Some(component) != game.as_ref()) =>
            {
                Err("Invalid Steam Proton setup request".to_owned())
            }
            LinuxGuestProgram::Steam { action: Some(_), game, .. }
                if game.is_some() || self.components.as_ref().is_some_and(|c| c.game.is_some()) =>
            {
                Err("Steam client action cannot be combined with a game".to_owned())
            }
            LinuxGuestProgram::Steam { host_steam_dir, .. } if host_steam_dir.starts_with('/') => {
                Ok(())
            }
            LinuxGuestProgram::Steam { .. } => {
                Err("Linux guest hostSteamDir must be an absolute path".to_owned())
            }
            LinuxGuestProgram::X11Echo { echo_host_path: None } => Ok(()),
            LinuxGuestProgram::X11Echo { echo_host_path: Some(path) } if path.starts_with('/') => {
                Ok(())
            }
            LinuxGuestProgram::X11Echo { .. } => {
                Err("Linux guest echoHostPath must be an absolute path".to_owned())
            }
            LinuxGuestProgram::XimEcho { bridge_host_path: None } => Ok(()),
            LinuxGuestProgram::XimEcho { bridge_host_path: Some(path) } if path.starts_with('/') => {
                Ok(())
            }
            LinuxGuestProgram::XimEcho { .. } => {
                Err("Linux guest bridgeHostPath must be an absolute path".to_owned())
            }
            // Imported games need the pinned Wine / FEX of the component store.
            LinuxGuestProgram::Desktop { .. } if bundle_mode => {
                Err("桌面会话只能使用组件库里的桌面环境".to_owned())
            }
            LinuxGuestProgram::Desktop { .. } => Ok(()),
            LinuxGuestProgram::SteamDirect { .. } if bundle_mode => {
                Err("Steam 直启需要组件清单（不支持 rootfs 整包模式）".to_owned())
            }
            LinuxGuestProgram::SteamDirect { host_steam_dir, .. } if !host_steam_dir.starts_with('/') => {
                Err("Linux guest hostSteamDir must be an absolute path".to_owned())
            }
            LinuxGuestProgram::SteamDirect { game, .. } => steam_app_id(game).map(|_| ()),
            LinuxGuestProgram::LocalDirect { .. }
            | LinuxGuestProgram::EpicDirect { .. }
            | LinuxGuestProgram::GogDirect { .. }
                if bundle_mode =>
            {
                Err("本机 / Epic / GOG 直启需要组件清单（不支持 rootfs 整包模式）".to_owned())
            }
            LinuxGuestProgram::LocalDirect { host_games_dir: dir, game }
            | LinuxGuestProgram::EpicDirect { host_epic_dir: dir, game }
            | LinuxGuestProgram::GogDirect { host_gog_dir: dir, game } => {
                if !dir.starts_with('/') {
                    return Err("Linux guest 游戏库目录必须是绝对路径".to_owned());
                }
                title_id(game)
            }
            LinuxGuestProgram::WineApp(_) | LinuxGuestProgram::LinuxApp(_) if bundle_mode => {
                Err("本地游戏需要组件清单（不支持 rootfs 整包模式）".to_owned())
            }
            LinuxGuestProgram::WineApp(app) | LinuxGuestProgram::LinuxApp(app) => {
                app.validate(&self.runtime_dir)
            }
        }
    }
}
/// A local folder name / Epic `AppName`: one path part (the resolver checks it again).
fn title_id(text: &str) -> Result<(), String> {
    let ok = !text.is_empty()
        && text.len() <= 255
        && !text.starts_with('.')
        && !text.contains(['/', '\\', '\0']);
    if ok { Ok(()) } else { Err(format!("游戏 id 非法：{text:?}")) }
}

/// A Steam AppID: decimal, nonzero, no leading zero.
pub(crate) fn steam_app_id(text: &str) -> Result<u64, String> {
    text.parse::<u64>()
        .ok()
        .filter(|&id| id > 0 && !text.starts_with('0') && !text.starts_with('+'))
        .ok_or_else(|| format!("Steam AppID 非法：{text:?}"))
}

#[cfg(test)]
#[path = "play_session_tests.rs"]
mod tests;
