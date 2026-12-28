//! Launch outcome contract of a Linux guest session, as the app reads it.
//!
//! The channel is the existing session status line (`PlaySessionNative.status`, built by
//! `android_guest_session::status_line`): right after `fallback=…` it carries these
//! space-separated tokens before the free-form status text.
//!
//! - `first_present=0|1`: 1 once the first guest buffer was shown on the Android Surface (a
//!   compositor present backed by a guest content commit, or a host-export JSON present).
//!   Sticky for the session. `first_present_ms=<n>` (only with 1): milliseconds from guest spawn.
//!   It means "the guest put a picture on screen", not "the game rendered its first 3D frame":
//!   a game that opens a black window first reaches it on that window.
//! - `launch_hint=steam_api`: a direct launch (`steamDirect`) whose executable sits next to
//!   `steam_api*.dll`; the game may need the Steam client. Present from the start.
//! - `launch_error=<code>`: why the session failed, one of [`LaunchError::code`]. Set once; the
//!   most specific cause wins over the generic [`FailureKind`] mapping.
//!   `steam_present_unavailable`: a Steam session ran but never showed a usable
//!   (near-fullscreen) picture; tiny X11 surfaces and a reconnect loop do not count.
//!   `steam_client_crashed`: the Steam client died from a signal while the session ran; it is
//!   followed by `exit_signal=<n>` (e.g. 11 = SIGSEGV). Read only from the launcher's `128 + n`
//!   exit code, so a guest the host stopped (no exit code) never reports it.
//!   `steamworks_bridge_missing`: a direct launch next to `steam_api*.dll` that exited before
//!   its first present while the Steamworks bridge (`lsteamclient`) was missing; always with
//!   `launch_suggest`. The launch itself is not refused up front.
//!   `library_dir_not_allowed`: `hostGamesDir` / `hostEpicDir` is outside the app's allowed
//!   library roots (internal `filesDir`, phone storage, or an external volume's app files dir).
//!   `game_volume_unavailable`: a game on an external volume is no longer reachable (card gone).
//! - `launch_suggest=steam_client` accompanies a launch error when the UI can offer
//!   a retry through Steam. Compatibility still depends on the game and device.
//!
//! - `session_kind=<kind>`: the session type, lowercase (`desktop`, `steam`, `vkcube`, `d3d11`,
//!   `wineapp`, `linuxapp`, `x11echo`, `ximecho`). Present from the start on every session.
//! - `session_end=user_logout|host_stop|crash|timeout`: desktop sessions only, once the desktop
//!   ended ([`SessionEnd`]); after `session_kind=`.
//! - `usable_present=0|1`: in the surface group, right after `content_present=`. 1 once a
//!   present's actual buffer was at least 640x360 and at least half the Android Surface on both
//!   sides: the Steam watchdog's own flag (`steam_present_usable`). Sticky for the session.
//! - `present_latency_ms=<x.y>`: right after `usable_present=`; absent until a frame was shown.
//!   Median (p50) of the last [`PRESENT_LATENCY_WINDOW`] shown frames of the time from native
//!   receiving a compositor `PresentFrame` (entry of `GuestPresenter::present` on the present
//!   thread) to that frame's submit to the Android Surface returning (`ANativeWindow_unlockAndPost`
//!   or the GPU queue present). One thread, one monotonic clock. It does not include the guest
//!   commit -> compositor copy, the wait in the present queue, or SurfaceFlinger scan-out, and
//!   host-export JSON presents (presented outside this presenter) are not sampled.
//!
//! After the app stops a session the same handle keeps answering `status` with that session's
//! last line (`launch_error=`, `session_end=host_stop`, ...) until another session is stopped
//! (`android_guest_session::status_line`). A session whose guest ended by itself stays readable
//! until the app stops it or starts another.
//!
//! The two session tokens are not part of [`LaunchMarks::tokens`]: `status_line` places
//! [`LaunchMarks::session_tokens`] after the surface fields, right before the free-form text
//! (pending merge). Readers take every token by key, not by position.
//!
//! Local and Epic direct launches (`localDirect` / `epicDirect`) use the same tokens but never
//! carry `launch_hint` or `launch_suggest`: they have no Steam client route.
//!
//! A launch refused before a session exists (`PlaySessionNative.start` throws) uses the same
//! tokens as a message prefix: `launch_error=<code>[ launch_suggest=steam_client] <detail>`
//! ([`start_failure`]). Kotlin: `GuestLaunchStatus`.

use lunet_components::direct_launch::{DirectLaunchErrorKind, PeMachine, steamworks_bridge};
use lunet_components::desktop::SessionEnd;
use lunet_pc_runtime::session::FailureKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Stable failure codes. [`Self::code`] strings are the app contract; never rename them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchError {
    // Direct launch, refused before anything is spawned (`direct_launch::resolve`).
    AppNotInstalled,
    InstallIncomplete,
    ManifestInvalid,
    /// Also: an imported game's private copy is missing.
    InstallDirMissing,
    ExeNotFound,
    AntiCheat,
    /// A local / Epic title that only its own launcher may start (`launcher_required`).
    LauncherRequired,
    // Windows executable against the pinned Wine, refused before the rootfs import.
    /// The executable is not a PE image.
    ExeNotWindows,
    /// PE machine Wine has no PE directory name for.
    ExeArchUnsupported,
    /// No Wine component is pinned.
    WineMissing,
    /// The pinned Wine lacks `lib/wine/<arch>-windows` (a 32-bit game on a win64-only Wine).
    WineArchMissing,
    // After the guest was spawned.
    /// A direct launch next to `steam_api*.dll` exited before its first present (typically
    /// `SteamAPI_RestartAppIfNecessary` handing over to a Steam client that is not running).
    SteamClientRequired,
    /// A Windows game exited before its first present.
    ExitedBeforeFirstPresent,
    /// The guest kept running but showed nothing within its first-frame budget.
    NoFirstPresent,
    // Session failures without a more specific cause.
    ComponentsInvalid,
    SpawnFailed,
    PresentationLost,
    SteamMissing,
    X86LaunchFailed,
    // Desktop session (KDE Plasma).
    /// No desktop rootfs is installed.
    DesktopNotInstalled,
    /// The desktop died after its shell was shown (`session_end=crash`).
    DesktopExited,
    /// Not enough free storage to import the desktop rootfs.
    SpaceInsufficient,
    /// A Steam session ran but never showed a usable (near-fullscreen) picture.
    /// Tiny X11 surfaces or a reconnect loop do not count; the session is ended
    /// rather than left flickering.
    SteamPresentUnavailable,
    /// A local / Epic direct launch of a copy outside `filesDir` whose id `filesDir` also lists
    /// (`title_shadow`): the app lists, and would start, that other copy for the id.
    TitleShadowed,
    /// The Steam client died from a signal (`exit_signal=<n>`, e.g. 11 = SIGSEGV): a crash of the
    /// running client, not a launch that never started. Only from the launcher's `128 + n` exit.
    SteamClientCrashed,
    /// A direct launch whose executable ships `steam_api*.dll` exited before its first present
    /// while neither the pinned Wine nor the prefix had the Steamworks bridge (`lsteamclient`).
    /// The launch is not refused up front; see [`wine_app_zero_frame_error`].
    SteamworksBridgeMissing,
    /// `hostGamesDir` / `hostEpicDir` is outside the app's allowed library roots.
    LibraryDirNotAllowed,
    /// A game on an external volume (SD card) is no longer reachable (unplugged or unmounted).
    GameVolumeUnavailable,
    /// Two direct sessions of this exact Steam build, runtime and configuration exited with no frame.
    RepeatedSteamDirectExit,
}

impl LaunchError {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 29] = [
        Self::AppNotInstalled,
        Self::InstallIncomplete,
        Self::ManifestInvalid,
        Self::InstallDirMissing,
        Self::ExeNotFound,
        Self::AntiCheat,
        Self::ExeNotWindows,
        Self::ExeArchUnsupported,
        Self::WineMissing,
        Self::WineArchMissing,
        Self::SteamClientRequired,
        Self::ExitedBeforeFirstPresent,
        Self::NoFirstPresent,
        Self::ComponentsInvalid,
        Self::SpawnFailed,
        Self::PresentationLost,
        Self::SteamMissing,
        Self::X86LaunchFailed,
        Self::LauncherRequired,
        Self::DesktopNotInstalled,
        Self::DesktopExited,
        Self::SpaceInsufficient,
        Self::SteamPresentUnavailable,
        Self::TitleShadowed,
        Self::SteamClientCrashed,
        Self::SteamworksBridgeMissing,
        Self::LibraryDirNotAllowed,
        Self::GameVolumeUnavailable,
        Self::RepeatedSteamDirectExit,
    ];

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::AppNotInstalled => "app_not_installed",
            Self::InstallIncomplete => "install_incomplete",
            Self::ManifestInvalid => "manifest_invalid",
            Self::InstallDirMissing => "install_dir_missing",
            Self::ExeNotFound => "exe_not_found",
            Self::AntiCheat => "anti_cheat",
            Self::ExeNotWindows => "exe_not_windows",
            Self::ExeArchUnsupported => "exe_arch_unsupported",
            Self::WineMissing => "wine_missing",
            Self::WineArchMissing => "wine_arch_missing",
            Self::SteamClientRequired => "steam_client_required",
            Self::ExitedBeforeFirstPresent => "exited_before_first_present",
            Self::NoFirstPresent => "no_first_present",
            Self::ComponentsInvalid => "components_invalid",
            Self::SpawnFailed => "spawn_failed",
            Self::PresentationLost => "presentation_lost",
            Self::SteamMissing => "steam_missing",
            Self::X86LaunchFailed => "x86_launch_failed",
            Self::LauncherRequired => "launcher_required",
            Self::DesktopNotInstalled => "desktop_not_installed",
            Self::DesktopExited => "desktop_exited",
            Self::SpaceInsufficient => "space_insufficient",
            Self::SteamPresentUnavailable => "steam_present_unavailable",
            Self::TitleShadowed => "title_shadowed",
            Self::SteamClientCrashed => "steam_client_crashed",
            Self::SteamworksBridgeMissing => "steamworks_bridge_missing",
            Self::LibraryDirNotAllowed => "library_dir_not_allowed",
            Self::GameVolumeUnavailable => "game_volume_unavailable",
            Self::RepeatedSteamDirectExit => "repeated_steam_direct_exit",
        }
    }

    /// Whether the app should offer the Steam client route. Only a direct launch has one; there
    /// it is offered when the cause is the missing client (DRM / anti-cheat), something the
    /// client handles itself (launch options, pending update, its own Proton) or unknown.
    pub(crate) fn suggests_steam_client(self, direct: bool) -> bool {
        direct
            && matches!(
                self,
                Self::AntiCheat
                    | Self::RepeatedSteamDirectExit
                    | Self::SteamworksBridgeMissing
                    | Self::SteamClientRequired
                    | Self::InstallIncomplete
                    | Self::ExeNotFound
                    | Self::ExeArchUnsupported
                    | Self::WineArchMissing
                    | Self::ExitedBeforeFirstPresent
                    | Self::NoFirstPresent
            )
    }

    /// A Windows game that exited before its first present.
    pub(crate) fn exited_before_first_present(steam_api: bool) -> Self {
        if steam_api {
            Self::SteamClientRequired
        } else {
            Self::ExitedBeforeFirstPresent
        }
    }

    /// Grace window after `first_present` within which a direct launch shipping `steam_api`
    /// without a Steamworks bridge (`lsteamclient`) that exits on its own is classified as
    /// [`Self::SteamworksBridgeMissing`] (e.g. Unity / LÖVE2D games such as RACCOIN or Balatro
    /// that render splash/loading frames before `SteamAPI_Init()` fails and quits).
    pub(crate) const EARLY_STEAMWORKS_EXIT_AFTER_PRESENT_MS: u64 = 15_000;

    /// A Wine app that left with no frame: the Steamworks-bridge case wins only when the game
    /// ships `steam_api` and the bridge was missing. A game that presented a frame is not
    /// classified here (the caller only runs this on a 0-frame exit).
    pub(crate) fn wine_app_zero_frame_error(direct: bool, steam_api: bool, bridge_present: bool) -> Self {
        if steam_api && !bridge_present {
            Self::SteamworksBridgeMissing
        } else {
            Self::exited_before_first_present(direct && steam_api)
        }
    }

    /// Classify a Wine app that exited shortly after presenting initial splash/loading frames.
    /// Triggers only on direct launches shipping `steam_api` without a bridge so normal user
    /// exits after playing remain quiet.
    pub(crate) fn wine_app_early_post_present_error(
        direct: bool,
        steam_api: bool,
        bridge_present: bool,
        ms_since_first_present: u64,
    ) -> Option<Self> {
        if direct
            && steam_api
            && !bridge_present
            && ms_since_first_present <= Self::EARLY_STEAMWORKS_EXIT_AFTER_PRESENT_MS
        {
            Some(Self::SteamworksBridgeMissing)
        } else {
            None
        }
    }
}

impl From<DirectLaunchErrorKind> for LaunchError {
    fn from(kind: DirectLaunchErrorKind) -> Self {
        match kind {
            DirectLaunchErrorKind::AppNotInstalled => Self::AppNotInstalled,
            DirectLaunchErrorKind::InstallIncomplete => Self::InstallIncomplete,
            DirectLaunchErrorKind::ManifestInvalid => Self::ManifestInvalid,
            DirectLaunchErrorKind::InstallDirMissing => Self::InstallDirMissing,
            DirectLaunchErrorKind::ExeNotFound => Self::ExeNotFound,
            DirectLaunchErrorKind::AntiCheat => Self::AntiCheat,
            DirectLaunchErrorKind::LauncherRequired => Self::LauncherRequired,
        }
    }
}

impl From<FailureKind> for LaunchError {
    fn from(kind: FailureKind) -> Self {
        match kind {
            FailureKind::ComponentsInvalid => Self::ComponentsInvalid,
            FailureKind::SpawnFailed => Self::SpawnFailed,
            FailureKind::PresentationLost => Self::PresentationLost,
            FailureKind::SteamMissing => Self::SteamMissing,
            FailureKind::X86LaunchFailed => Self::X86LaunchFailed,
            FailureKind::NoFrame => Self::NoFirstPresent,
            // Only a Steam session raises it (ExitRule::NativeClient); the marks add exit_signal=.
            FailureKind::ClientCrashed => Self::SteamClientCrashed,
        }
    }
}

/// Signal number behind a shell-style `128 + n` exit code (`lunet-steam` ends with
/// `exit "$rc"`, and bash reports a child killed by signal `n` as `128 + n`). 255 is PRoot's
/// own setup failure and 128 is not a signal, so only 129..=159 count.
pub(crate) fn signal_of_exit_code(code: i32) -> Option<u8> {
    // One definition with the FailureKind classification (lunet-pc-runtime session.rs).
    lunet_pc_runtime::session::exit_code_signal(code)
}

/// A classified refusal: the code plus the user-facing detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaunchFailure {
    pub(crate) error: LaunchError,
    pub(crate) detail: String,
}

impl LaunchFailure {
    pub(crate) fn new(error: LaunchError, detail: impl Into<String>) -> Self {
        Self {
            error,
            detail: detail.into(),
        }
    }
}

/// Launch facts and outcome of one session, rendered by [`Self::tokens`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaunchMarks {
    /// A direct title launch (`steamDirect`).
    pub(crate) direct: bool,
    /// The direct launch's executable sits next to `steam_api*.dll`.
    pub(crate) steam_api: bool,
    first_present_ms: Option<u64>,
    error: Option<LaunchError>,
    /// `session_kind=` (set by the session when it starts).
    kind: Option<&'static str>,
    /// `session_end=` (desktop sessions).
    end: Option<SessionEnd>,
    /// `exit_signal=` (only with [`LaunchError::SteamClientCrashed`]).
    exit_signal: Option<u8>,
}

impl LaunchMarks {
    pub(crate) fn direct(steam_api: bool) -> Self {
        Self {
            direct: true,
            steam_api,
            ..Self::default()
        }
    }

    /// First call wins.
    pub(crate) fn mark_first_present(&mut self, ms: u64) {
        self.first_present_ms.get_or_insert(ms);
    }

    /// First call wins, so call sites with a specific cause run before the generic mapping.
    pub(crate) fn fail(&mut self, error: LaunchError) {
        self.error.get_or_insert(error);
    }

    pub(crate) fn with_kind(mut self, kind: &'static str) -> Self {
        self.kind = Some(kind);
        self
    }

    /// A Steam client crash by `signal`. First call wins, like [`Self::fail`]: an earlier, more
    /// specific cause keeps its code and no `exit_signal=` is added.
    pub(crate) fn crashed(&mut self, signal: u8) {
        if self.error.is_none() {
            self.error = Some(LaunchError::SteamClientCrashed);
            self.exit_signal = Some(signal);
        }
    }

    /// First call wins: the first classification of the end is the one the app sees.
    pub(crate) fn end(&mut self, end: SessionEnd) {
        self.end.get_or_insert(end);
    }

    /// ` session_kind=<kind>[ session_end=<reason>]` (leading spaces; empty until the kind is set).
    /// `session_end` is written only together with `session_kind`, so the app's `sessionEnd`
    /// (which requires `session_kind=desktop`) never sees a lone end token. An end recorded
    /// before the kind is kept and appears once the kind is set.
    /// `status_line` puts it after the surface fields, before the free-form text.
    pub(crate) fn session_tokens(&self) -> String {
        let mut out = String::new();
        if let Some(kind) = self.kind {
            out.push_str(" session_kind=");
            out.push_str(kind);
            if let Some(end) = self.end {
                out.push_str(" session_end=");
                out.push_str(end.code());
            }
        }
        out
    }

    pub(crate) fn tokens(&self) -> String {
        let mut out = match self.first_present_ms {
            Some(ms) => format!("first_present=1 first_present_ms={ms}"),
            None => "first_present=0".to_owned(),
        };
        if self.direct && self.steam_api {
            out.push_str(" launch_hint=steam_api");
        }
        if let Some(error) = self.error {
            out.push_str(" launch_error=");
            out.push_str(error.code());
            if error.suggests_steam_client(self.direct) {
                out.push_str(" launch_suggest=steam_client");
            }
            if let Some(signal) = self.exit_signal {
                out.push_str(&format!(" exit_signal={signal}"));
            }
        }
        out
    }
}

/// Shown frames [`PresentLatency`] keeps: about one second at 60 Hz.
pub(crate) const PRESENT_LATENCY_WINDOW: usize = 60;

/// `present_latency_ms=` (module docs): the last [`PRESENT_LATENCY_WINDOW`] native present
/// durations (`PresentFrame` received -> Android Surface submit returned), reported as their p50.
#[derive(Clone, Debug)]
pub(crate) struct PresentLatency {
    /// Microseconds, a ring; only the first `len` entries are valid.
    samples_us: [u32; PRESENT_LATENCY_WINDOW],
    routes: [&'static str; PRESENT_LATENCY_WINDOW],
    len: usize,
    next: usize,
}

impl PresentLatency {
    pub(crate) const fn new() -> Self {
        Self {
            samples_us: [0; PRESENT_LATENCY_WINDOW],
            routes: [""; PRESENT_LATENCY_WINDOW],
            len: 0,
            next: 0,
        }
    }

    /// One shown frame; the oldest sample leaves once the window is full.
    #[cfg(test)]
    pub(crate) fn record(&mut self, took: Duration) {
        self.record_route("", took);
    }

    pub(crate) fn record_route(&mut self, route: &'static str, took: Duration) {
        self.routes[self.next] = route;
        self.samples_us[self.next] = u32::try_from(took.as_micros()).unwrap_or(u32::MAX);
        self.next = (self.next + 1) % PRESENT_LATENCY_WINDOW;
        self.len = (self.len + 1).min(PRESENT_LATENCY_WINDOW);
    }

    /// Same-route samples in the rolling window, separated from SurfaceFlinger intervals.
    /// Only called by a reader on a snapshot, never by the present thread.
    pub(crate) fn route_token(&self) -> String {
        if self.len == 0 {
            return String::new();
        }
        let route = self.routes[(self.next + PRESENT_LATENCY_WINDOW - 1) % PRESENT_LATENCY_WINDOW];
        if route.is_empty() {
            return String::new();
        }
        let mut values = [0; PRESENT_LATENCY_WINDOW];
        let mut n = 0;
        for i in 0..self.len {
            if self.routes[i] == route {
                values[n] = self.samples_us[i];
                n += 1;
            }
        }
        values[..n].sort_unstable();
        format!(
            " wl_submit_route={route} wl_submit_n={n} wl_submit_p95_us={} wl_submit_p99_us={}",
            values[(n * 95).div_ceil(100) - 1],
            values[(n * 99).div_ceil(100) - 1],
        )
    }

    /// Median of the window (the lower one for an even count), or `None` before any frame.
    pub(crate) fn p50_us(&self) -> Option<u32> {
        if self.len == 0 {
            return None;
        }
        let mut sorted = self.samples_us;
        let window = &mut sorted[..self.len];
        window.sort_unstable();
        Some(window[(self.len - 1) / 2])
    }

    /// ` present_latency_ms=<x.y>` (leading space), or empty before any shown frame.
    pub(crate) fn token(&self) -> String {
        match self.p50_us() {
            Some(us) => {
                let ms = f64::from(us) / 1000.0;
                format!(" present_latency_ms={ms:.1}")
            }
            None => String::new(),
        }
    }
}

/// Look up the Steamworks bridge for a direct launch. `None` when the game has no `steam_api`
/// or when the bridge is missing: the launch still proceeds, and a 0-frame exit is then
/// classified as [`LaunchError::SteamworksBridgeMissing`] ([`LaunchError::wine_app_zero_frame_error`]).
pub(crate) fn find_steamworks_bridge(
    steam_api: bool,
    wine_dir: &Path,
    prefix: Option<&Path>,
    machine: PeMachine,
) -> Option<PathBuf> {
    if !steam_api {
        return None;
    }
    steamworks_bridge(wine_dir, prefix, machine)
}

/// Message of a launch refused before the session exists (thrown by `PlaySessionNative.start`).
pub(crate) fn start_failure(error: LaunchError, direct: bool, detail: &str) -> String {
    let suggest = if error.suggests_steam_client(direct) {
        " launch_suggest=steam_client"
    } else {
        ""
    };
    format!("launch_error={}{suggest} {detail}", error.code())
}

#[cfg(test)]
#[path = "launch_status_tests.rs"]
mod tests;
