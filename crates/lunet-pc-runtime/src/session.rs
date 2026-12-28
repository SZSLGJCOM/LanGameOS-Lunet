//! PC session lifecycle and the presentation watchdog.

use crate::route::{after_local_failure, RouteDecision};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Idle,
    Preparing,
    Running,
    /// Presentation stalled; restarting compositor/gamescope without losing the guest.
    Recovering {
        attempt: u8,
    },
    Stopped,
    Failed(FailureKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    ComponentsInvalid,
    SpawnFailed,
    PresentationLost,
    /// Steam session: the configured Steam directory has no `steam.sh`.
    SteamMissing,
    /// Steam session: box64 or the x86 libraries are missing from the rootfs, or the box64
    /// process tree exited before the first frame.
    X86LaunchFailed,
    /// The guest is still running but presented no first frame within its budget.
    NoFrame,
    /// The session's native client (the ARM64 Steam client) died from a signal, read from the
    /// launcher's `128 + n` exit code, before or after its first frame. Not a spawn failure and
    /// not an x86/box64 problem; the app reports it as `steam_client_crashed`.
    ClientCrashed,
}

/// Signal behind a launcher exit code, by the shell convention `128 + n`: `lunet-steam` ends with
/// `exit "$rc"`, and bash reports a child killed by signal `n` as `128 + n` (139 = SIGSEGV).
/// 128 is not a signal and 255 is PRoot's own setup failure, so only 129..=159 count; this is the
/// same range as the app's `exit_signal=<n>` token.
pub fn exit_code_signal(code: i32) -> Option<u8> {
    match code {
        129..=159 => u8::try_from(code - 128).ok(),
        _ => None,
    }
}

/// How a guest exit the app did not ask for is classified, before it is reported.
///
/// K50 2026-11-12 13:24:49: the Steam client segfaulted 15 s after a publicbeta update, the
/// launcher exited 139, and the session reported `SpawnFailed`. A signal exit, or a non-zero exit
/// after the main program had started, is not a spawn failure; only [`Self::LaunchFailed`] keeps
/// the launch-failure kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestExitClass {
    /// Exit code 0.
    Clean,
    /// The main program died from `signal` (from the launcher's `128 + n` exit code), whether or
    /// not it had shown a frame. The app reports it as `launch_error=steam_client_crashed
    /// exit_signal=<signal>` for a Steam session.
    Crashed { signal: u8 },
    /// The main program had started, then exited non-zero on its own (or the launcher ended
    /// without an exit code). Not a spawn failure.
    ExitedAfterStart { code: Option<i32> },
    /// The guest never got going: 126/127 (not executable / not found) and 255 (PRoot setup)
    /// are [`FailureKind::ComponentsInvalid`], anything else [`FailureKind::SpawnFailed`].
    LaunchFailed(FailureKind),
}

impl GuestExitClass {
    /// The launch-failure kind, only for exits that really are launch failures. `Crashed` and
    /// `ExitedAfterStart` return `None`: the caller reports them by their own code
    /// (`steam_client_crashed`) instead of a spawn failure.
    pub fn launch_failure(self) -> Option<FailureKind> {
        match self {
            Self::LaunchFailed(kind) => Some(kind),
            Self::Clean | Self::Crashed { .. } | Self::ExitedAfterStart { .. } => None,
        }
    }

    /// Signal for `exit_signal=<n>`, if the exit was a crash.
    pub fn signal(self) -> Option<u8> {
        match self {
            Self::Crashed { signal } => Some(signal),
            _ => None,
        }
    }
}

/// Which exit rule [`session_exit_failure`] applies for a session kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitRule {
    /// The native ARM64 Steam client (`lunet-steam`): an exit before the first frame means the
    /// client did not come up (a launch failure of the native client, never x86/box64: box64
    /// problems are found before spawn as [`FailureKind::X86LaunchFailed`]); a signal exit is
    /// [`FailureKind::ClientCrashed`] before or after the first frame.
    NativeClient,
    /// A Windows game under Wine: ending before its first frame is a launch failure whatever the
    /// exit code (a Steam DRM stub exits 0 after asking the absent client to relaunch it).
    WindowsApp,
    /// Everything else: only the exit code counts.
    Other,
}

/// Session failure for a guest exit the app did not ask for. `code` is the launcher's exit code
/// (`Some(0)` for a clean exit, `None` when the launcher itself was ended by a signal);
/// `presented` counts the frames the session showed. Pure, so it is tested on the host; the
/// Android session (`GuestKind::exit_failure`) only maps its types onto it.
pub fn session_exit_failure(
    rule: ExitRule,
    code: Option<i32>,
    presented: u64,
) -> Option<FailureKind> {
    let class = classify_guest_exit(code, presented > 0);
    match rule {
        ExitRule::NativeClient => match class {
            GuestExitClass::Crashed { .. } => Some(FailureKind::ClientCrashed),
            GuestExitClass::Clean if presented == 0 => Some(FailureKind::SpawnFailed),
            GuestExitClass::Clean => None,
            GuestExitClass::LaunchFailed(kind) => Some(kind),
            GuestExitClass::ExitedAfterStart { code } => exit_code_failure(code),
        },
        ExitRule::WindowsApp if presented == 0 => Some(FailureKind::SpawnFailed),
        ExitRule::WindowsApp | ExitRule::Other => exit_code_failure(code),
    }
}

/// The exit-code-only rule (`GuestExit::failure_kind` in lunet-guest-launcher): 126/127 are the
/// shell conventions for "not executable"/"not found", 255 is PRoot's own setup failure.
fn exit_code_failure(code: Option<i32>) -> Option<FailureKind> {
    match code {
        Some(0) => None,
        Some(126 | 127 | 255) => Some(FailureKind::ComponentsInvalid),
        _ => Some(FailureKind::SpawnFailed),
    }
}

/// Classifies a guest exit from the launcher's exit code (`None` when the launcher itself was
/// ended by a signal) and whether the main program had started (for Steam: it presented a frame
/// or otherwise showed it was running). A signal exit is a crash before or after the first frame.
pub fn classify_guest_exit(code: Option<i32>, main_started: bool) -> GuestExitClass {
    if code == Some(0) {
        return GuestExitClass::Clean;
    }
    if let Some(signal) = code.and_then(exit_code_signal) {
        return GuestExitClass::Crashed { signal };
    }
    if main_started {
        return GuestExitClass::ExitedAfterStart { code };
    }
    match code {
        Some(126 | 127 | 255) => GuestExitClass::LaunchFailed(FailureKind::ComponentsInvalid),
        _ => GuestExitClass::LaunchFailed(FailureKind::SpawnFailed),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    Start,
    Ready,
    PresentStalled,
    Recovered,
    Fail(FailureKind),
    /// The local guest failed while preparing or running. The same session stays open: the
    /// route becomes PC streaming when a host is reachable, otherwise explicit Unavailable.
    FallbackToStream(FailureKind),
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidTransition {
    pub from: SessionState,
    pub event: SessionEvent,
}

pub const MAX_RECOVERY_ATTEMPTS: u8 = 2;

pub fn transition(
    from: SessionState,
    event: SessionEvent,
) -> Result<SessionState, InvalidTransition> {
    use SessionEvent as E;
    use SessionState as S;
    let next = match (from, event) {
        (S::Idle | S::Stopped | S::Failed(_), E::Start) => S::Preparing,
        (S::Preparing, E::Ready) => S::Running,
        (S::Running, E::PresentStalled) => S::Recovering { attempt: 1 },
        (S::Recovering { attempt }, E::PresentStalled) if attempt < MAX_RECOVERY_ATTEMPTS => {
            S::Recovering {
                attempt: attempt + 1,
            }
        }
        (S::Recovering { .. }, E::PresentStalled) => S::Failed(FailureKind::PresentationLost),
        (S::Recovering { .. }, E::Recovered) => S::Running,
        (S::Preparing | S::Running | S::Recovering { .. }, E::Fail(kind)) => S::Failed(kind),
        (S::Preparing | S::Running | S::Recovering { .. }, E::FallbackToStream(_)) => S::Preparing,
        (S::Preparing | S::Running | S::Recovering { .. }, E::Stop) => S::Stopped,
        _ => return Err(InvalidTransition { from, event }),
    };
    Ok(next)
}

/// One playback session: its identity survives leaving the local route; only the route and
/// state change. A session that already left Local, or has ended, cannot fall back again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionRecord {
    pub id: u64,
    pub route: RouteDecision,
    pub state: SessionState,
    /// Why the session left the local route, if it did.
    pub fallback: Option<FailureKind>,
    /// Whether a paired PC host can run this title after a local failure.
    stream_available: bool,
}

impl SessionRecord {
    pub fn new(id: u64, route: RouteDecision, stream_available: bool) -> Self {
        Self {
            id,
            route,
            state: SessionState::Idle,
            fallback: None,
            stream_available,
        }
    }

    pub fn apply(&mut self, event: SessionEvent) -> Result<SessionState, InvalidTransition> {
        if let SessionEvent::FallbackToStream(kind) = event {
            if self.route != RouteDecision::Local {
                return Err(InvalidTransition {
                    from: self.state,
                    event,
                });
            }
            self.state = transition(self.state, event)?;
            self.route = after_local_failure(self.stream_available);
            self.fallback = Some(kind);
            return Ok(self.state);
        }
        self.state = transition(self.state, event)?;
        Ok(self.state)
    }
}

/// Platform-facing session handle (implemented in lunet-core for Android).
pub trait PcSession {
    type Error;
    fn start(&mut self, route: RouteDecision) -> Result<(), Self::Error>;
    fn stop(&mut self) -> Result<(), Self::Error>;
    fn state(&self) -> SessionState;
}

/// Tracks silence after a local frame reaches the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentWatchdog {
    stall_after_ms: u64,
    last_present_ms: Option<u64>,
    generation: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogVerdict {
    WaitingFirstFrame,
    Healthy,
    Stalled { silent_ms: u64 },
}

impl PresentWatchdog {
    pub fn new(stall_after_ms: u64) -> Self {
        Self {
            stall_after_ms,
            last_present_ms: None,
            generation: None,
        }
    }

    pub fn on_present(&mut self, now_ms: u64) {
        self.last_present_ms = Some(now_ms);
    }

    /// Advance once per local presentation batch using the foreground session clock.
    /// A replacement Surface starts with a fresh silence budget after the first frame.
    pub fn observe_surface(
        &mut self,
        now_ms: u64,
        generation: Option<u64>,
        presented: bool,
    ) -> Option<SessionEvent> {
        let changed = self.generation != generation;
        self.generation = generation;
        generation?;
        if presented || (changed && self.last_present_ms.is_some()) {
            self.on_present(now_ms);
        }
        self.poll(now_ms)
    }

    /// The session event a stalled local presentation raises: leave the guest route for PC streaming.
    pub fn poll(&self, now_ms: u64) -> Option<SessionEvent> {
        match self.check(now_ms) {
            WatchdogVerdict::Stalled { .. } => {
                Some(SessionEvent::FallbackToStream(FailureKind::PresentationLost))
            }
            WatchdogVerdict::WaitingFirstFrame | WatchdogVerdict::Healthy => None,
        }
    }

    /// Call while the app is visible; a backgrounded session must not be judged stalled.
    pub fn check(&self, now_ms: u64) -> WatchdogVerdict {
        match self.last_present_ms {
            None => WatchdogVerdict::WaitingFirstFrame,
            Some(last) => {
                let silent_ms = now_ms.saturating_sub(last);
                if silent_ms >= self.stall_after_ms {
                    WatchdogVerdict::Stalled { silent_ms }
                } else {
                    WatchdogVerdict::Healthy
                }
            }
        }
    }
}

/// Recent small-window commits grant Steam one extra usable-present interval.
/// Count slow updater ticks without treating an old splash screen as progress.
pub const STEAM_PROGRESS_WINDOW_MS: u64 = 30_000;
/// A present is usable when both sides are at least this large, and at least half of the
/// Android Surface when that size is known. Above the largest K50 fallback hexp surface
/// (480x176) and at or below a 1280x800 Xwayland geometry.
pub const STEAM_USABLE_PRESENT_MIN: (u32, u32) = (640, 360);
pub const STEAM_RULE_NO_USABLE_180S: &str = "no_usable_present_180s";
pub const STEAM_RULE_NO_USABLE_AFTER_EXT: &str = "no_usable_present_after_extension";

/// Whether a Steam present is large enough to count as a usable session picture.
pub fn steam_present_usable(fw: u32, fh: u32, surface_w: u32, surface_h: u32) -> bool {
    let min_w = if surface_w > 0 {
        (surface_w / 2).max(STEAM_USABLE_PRESENT_MIN.0)
    } else {
        STEAM_USABLE_PRESENT_MIN.0
    };
    let min_h = if surface_h > 0 {
        (surface_h / 2).max(STEAM_USABLE_PRESENT_MIN.1)
    } else {
        STEAM_USABLE_PRESENT_MIN.1
    };
    fw >= min_w && fh >= min_h
}

/// Watchdog tick after the usable-present budget (and the one-time extension) is considered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteamPresentWatch {
    Running,
    Extended,
    Fire { rule: &'static str },
}

pub fn steam_note_max_present(max: &mut (u32, u32), w: u32, h: u32) {
    if w == 0 && h == 0 {
        return;
    }
    let area = (w as u64).saturating_mul(h as u64);
    let max_area = (max.0 as u64).saturating_mul(max.1 as u64);
    if area >= max_area {
        *max = (w, h);
    }
}

/// Record a present's actual buffer size for the Steam usable-present watchdog.
#[allow(clippy::too_many_arguments)]
pub fn steam_note_present(
    usable: &mut bool,
    last_progress_ms: &mut Option<u64>,
    max_present: &mut (u32, u32),
    now_ms: u64,
    fw: u32,
    fh: u32,
    surface_w: u32,
    surface_h: u32,
) {
    if fw == 0 && fh == 0 {
        return;
    }
    steam_note_max_present(max_present, fw, fh);
    if steam_present_usable(fw, fh, surface_w, surface_h) {
        *usable = true;
    } else {
        *last_progress_ms = Some(now_ms);
    }
}

pub fn steam_present_watch_tick(
    now_ms: u64,
    deadline_ms: u64,
    already_extended: bool,
    last_progress_ms: Option<u64>,
) -> SteamPresentWatch {
    if now_ms < deadline_ms {
        return SteamPresentWatch::Running;
    }
    let recent = last_progress_ms
        .is_some_and(|t| now_ms.saturating_sub(t) <= STEAM_PROGRESS_WINDOW_MS);
    if !already_extended && recent {
        SteamPresentWatch::Extended
    } else if already_extended {
        SteamPresentWatch::Fire {
            rule: STEAM_RULE_NO_USABLE_AFTER_EXT,
        }
    } else {
        SteamPresentWatch::Fire {
            rule: STEAM_RULE_NO_USABLE_180S,
        }
    }
}

pub fn write_steam_present_unavailable_marker(
    runtime_dir: &std::path::Path,
    max_present: (u32, u32),
    rule: &str,
) {
    let path = runtime_dir.join("steam_present_unavailable.marker");
    let body = format!(
        "launch_error=steam_present_unavailable max_present={}x{} rule={rule}\n",
        max_present.0, max_present.1,
    );
    let _ = std::fs::write(&path, body);
}

// ---- Steam client update hold. While Valve's updater visibly makes progress (only its small
// SDL window is on screen during a client re-download), the usable-present deadline is held open
// in short steps, up to an absolute cap. Without a progress signal the rules above are unchanged.

/// An update progress sample counts as recent for this long. Bootstrap log lines and package/
/// bytes are polled every few seconds; extract/install phases can go ~30-40 s without a new line.
pub const STEAM_UPDATE_PROGRESS_WINDOW_MS: u64 = 60_000;
/// Each update hold moves the deadline at most this far past `now`.
pub const STEAM_UPDATE_HOLD_STEP_MS: u64 = 60_000;
/// Absolute cap, on the session clock the watchdog ticks with, for a session that was held for an
/// update. A full package/ re-fetch is ~655 MiB (686,532,526 B): ~11.5 min at 1 MB/s plus ~1-3
/// min to extract and install, so 20 min covers links down to ~0.6 MB/s. Slower links end with a
/// marker that names the cap instead of hanging on the update window indefinitely.
pub const STEAM_UPDATE_TOTAL_CAP_MS: u64 = 20 * 60_000;
/// package/ growth below this between counted samples is filesystem noise, not download.
pub const STEAM_UPDATE_MIN_PACKAGE_STEP: u64 = 256 * 1024;
/// How much of the bootstrap log tail [`steam_update_sample`] reads.
pub const STEAM_BOOTSTRAP_TAIL_BYTES: u64 = 32 * 1024;
pub const STEAM_RULE_UPDATE_CAP: &str = "no_usable_present_update_cap";

/// One observation of the Steam updater's progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteamUpdateSignal {
    /// [`steam_bootstrap_update_counter`] of the bootstrap log tail.
    BootstrapLog(u64),
    /// Sum of the file sizes directly under `<steam>/package`.
    PackageBytes(u64),
}

/// Update-progress state for the Steam usable-present watchdog (one per session).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SteamUpdateWatch {
    log_high: Option<u64>,
    package_high: Option<u64>,
    last_progress_ms: Option<u64>,
    last_source: Option<&'static str>,
    hold_from_ms: Option<u64>,
    hold_until_ms: Option<u64>,
}

impl SteamUpdateWatch {
    /// Feed one sample; true when it is progress. Each source keeps a high-water mark: the first
    /// sample is a baseline, and repeats, drops and jitter below the mark (plus
    /// [`STEAM_UPDATE_MIN_PACKAGE_STEP`] for package bytes) are not progress.
    pub fn note(&mut self, now_ms: u64, signal: SteamUpdateSignal) -> bool {
        let (high, value, step, source) = match signal {
            SteamUpdateSignal::BootstrapLog(v) => (&mut self.log_high, v, 1, "bootstrap_log"),
            SteamUpdateSignal::PackageBytes(v) => (
                &mut self.package_high,
                v,
                STEAM_UPDATE_MIN_PACKAGE_STEP,
                "package_bytes",
            ),
        };
        match *high {
            None => {
                *high = Some(value);
                false
            }
            Some(h) if value >= h.saturating_add(step) => {
                *high = Some(value);
                self.last_progress_ms = Some(now_ms);
                self.last_source = Some(source);
                true
            }
            Some(_) => false,
        }
    }

    pub fn progress_recent(&self, now_ms: u64) -> bool {
        self.last_progress_ms
            .is_some_and(|t| now_ms.saturating_sub(t) <= STEAM_UPDATE_PROGRESS_WINDOW_MS)
    }

    /// Whether the deadline was ever held for an update.
    pub fn extended(&self) -> bool {
        self.hold_from_ms.is_some()
    }

    /// How far update holds moved the deadline past where it stood at the first hold.
    pub fn extended_ms(&self) -> u64 {
        match (self.hold_from_ms, self.hold_until_ms) {
            (Some(from), Some(until)) => until.saturating_sub(from),
            _ => 0,
        }
    }

    pub fn last_progress_ms(&self) -> Option<u64> {
        self.last_progress_ms
    }

    /// ` update_extended=.. update_extended_ms=.. update_last_progress_ms=.. update_source=..`
    pub fn marker_fields(&self) -> String {
        format!(
            " update_extended={} update_extended_ms={} update_last_progress_ms={} update_source={}",
            u8::from(self.extended()),
            self.extended_ms(),
            self.last_progress_ms
                .map_or_else(|| "none".to_owned(), |t| t.to_string()),
            self.last_source.unwrap_or("none"),
        )
    }
}

/// One watchdog step with the update hold; replaces [`steam_present_watch_tick`] at call sites
/// that feed a [`SteamUpdateWatch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteamWatchStep {
    Running,
    /// Move the deadline. `by_update: false` is the one-time small-window extension (the caller
    /// marks it used); `by_update: true` is an update hold and does not use it up.
    Extend {
        deadline_ms: u64,
        by_update: bool,
    },
    Fire {
        rule: &'static str,
    },
}

/// [`steam_present_watch_tick`] plus the update hold. With no update progress ever noted this
/// returns exactly what the old tick did (the extension deadline is `now + extension_ms`).
/// Once a session was held, the normal extension is clamped to, and the session ends at,
/// [`STEAM_UPDATE_TOTAL_CAP_MS`].
pub fn steam_watch_step(
    now_ms: u64,
    deadline_ms: u64,
    already_extended: bool,
    last_small_window_ms: Option<u64>,
    extension_ms: u64,
    update: &mut SteamUpdateWatch,
) -> SteamWatchStep {
    if now_ms < deadline_ms {
        return SteamWatchStep::Running;
    }
    if update.progress_recent(now_ms) && now_ms < STEAM_UPDATE_TOTAL_CAP_MS {
        let until = now_ms
            .saturating_add(STEAM_UPDATE_HOLD_STEP_MS)
            .min(STEAM_UPDATE_TOTAL_CAP_MS);
        if update.hold_from_ms.is_none() {
            update.hold_from_ms = Some(deadline_ms);
        }
        update.hold_until_ms = Some(until);
        return SteamWatchStep::Extend {
            deadline_ms: until,
            by_update: true,
        };
    }
    let held = update.extended();
    if held && now_ms >= STEAM_UPDATE_TOTAL_CAP_MS {
        return SteamWatchStep::Fire {
            rule: STEAM_RULE_UPDATE_CAP,
        };
    }
    match steam_present_watch_tick(now_ms, deadline_ms, already_extended, last_small_window_ms) {
        SteamPresentWatch::Running => SteamWatchStep::Running,
        SteamPresentWatch::Extended => {
            let mut deadline = now_ms.saturating_add(extension_ms);
            if held {
                deadline = deadline.min(STEAM_UPDATE_TOTAL_CAP_MS);
            }
            SteamWatchStep::Extend {
                deadline_ms: deadline,
                by_update: false,
            }
        }
        SteamPresentWatch::Fire { rule } => SteamWatchStep::Fire { rule },
    }
}

/// Monotone progress counter of the updater run in the last `Startup - updater` block of a
/// bootstrap log tail, or `None` when no update is in flight there (no block, nothing
/// downloading, or the block already says the update finished or was skipped).
/// Phase ranks sit above the downloaded KB so a later phase is always larger:
/// downloading (`Downloading update (A of B KB)`) < download complete < extracting <
/// installing < cleaning up. Line texts follow Valve's bootstrapper; not yet confirmed against a
/// K50 re-fetch log, so [`SteamUpdateSignal::PackageBytes`] is the format-free fallback.
pub fn steam_bootstrap_update_counter(tail: &str) -> Option<u64> {
    const RANK: u32 = 40;
    let block = tail.rfind("Startup - updater").map_or(tail, |i| &tail[i..]);
    let mut counter = None;
    for line in block.lines() {
        if line.contains("Update complete")
            || line.contains("Download skipped")
            || line.contains("Verification complete")
        {
            counter = None;
        } else if let Some(rest) = line.split("Downloading update (").nth(1) {
            let done = rest.split(" of ").next().unwrap_or("");
            let kb: String = done.chars().filter(char::is_ascii_digit).collect();
            let kb = kb.parse::<u64>().unwrap_or(0).min((1 << RANK) - 1);
            counter = Some((1u64 << RANK) | kb);
        } else if line.contains("Download Complete") || line.contains("Download complete") {
            counter = Some(2u64 << RANK);
        } else if line.contains("Extracting package") {
            counter = Some(3u64 << RANK);
        } else if line.contains("Installing update") {
            counter = Some(4u64 << RANK);
        } else if line.contains("Cleaning up") {
            counter = Some(5u64 << RANK);
        }
    }
    counter
}

/// Read the update signals from a host Steam directory: the bootstrap log tail counter (when an
/// update is in flight) and the byte sum of `package/` (when the directory exists).
pub fn steam_update_sample(steam_dir: &std::path::Path) -> Vec<SteamUpdateSignal> {
    use std::io::{Read, Seek, SeekFrom};
    let mut out = Vec::new();
    let log = steam_dir.join("logs").join("bootstrap_log.txt");
    if let Ok(mut f) = std::fs::File::open(&log) {
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let from = len.saturating_sub(STEAM_BOOTSTRAP_TAIL_BYTES);
        let mut buf = Vec::new();
        let counter = (f.seek(SeekFrom::Start(from)).is_ok() && f.read_to_end(&mut buf).is_ok())
            .then(|| steam_bootstrap_update_counter(&String::from_utf8_lossy(&buf)))
            .flatten();
        if let Some(c) = counter {
            out.push(SteamUpdateSignal::BootstrapLog(c));
        }
    }
    if let Ok(entries) = std::fs::read_dir(steam_dir.join("package")) {
        let bytes = entries
            .filter_map(Result::ok)
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .fold(0u64, u64::saturating_add);
        out.push(SteamUpdateSignal::PackageBytes(bytes));
    }
    out
}

/// [`write_steam_present_unavailable_marker`] plus the update-hold fields
/// (`update_extended`, `update_extended_ms`, `update_last_progress_ms`, `update_source`).
pub fn write_steam_present_unavailable_marker_with_update(
    runtime_dir: &std::path::Path,
    max_present: (u32, u32),
    rule: &str,
    update: &SteamUpdateWatch,
) {
    let path = runtime_dir.join("steam_present_unavailable.marker");
    let body = format!(
        "launch_error=steam_present_unavailable max_present={}x{} rule={rule}{}\n",
        max_present.0,
        max_present.1,
        update.marker_fields(),
    );
    let _ = std::fs::write(&path, body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_present_usable_rejects_tiny_x11_surfaces() {
        // K50 stream-xbridge hexp sizes against last night's vkcube fullscreen surface.
        assert!(!steam_present_usable(480, 176, 2322, 1038));
        assert!(!steam_present_usable(64, 24, 2322, 1038));
        assert!(!steam_present_usable(1, 1, 2322, 1038));
        assert!(steam_present_usable(2322, 1038, 2322, 1038));
        assert!(steam_present_usable(1280, 800, 2322, 1038));
        // Half of 2322x1038 is 1161x519.
        assert!(!steam_present_usable(1160, 800, 2322, 1038));
        assert!(steam_present_usable(1161, 519, 2322, 1038));
        // Unknown surface: the 640x360 floor.
        assert!(steam_present_usable(640, 360, 0, 0));
        assert!(!steam_present_usable(639, 360, 0, 0));
        assert!(!steam_present_usable(640, 359, 0, 0));
    }

    #[test]
    fn steam_present_watch_fires_at_180s_without_recent_progress() {
        assert_eq!(
            steam_present_watch_tick(179_999, 180_000, false, Some(179_999)),
            SteamPresentWatch::Running
        );
        assert_eq!(
            steam_present_watch_tick(180_000, 180_000, false, None),
            SteamPresentWatch::Fire {
                rule: STEAM_RULE_NO_USABLE_180S
            }
        );
        // 30_001 ms since the last small window is outside the progress window.
        assert_eq!(
            steam_present_watch_tick(180_000, 180_000, false, Some(149_999)),
            SteamPresentWatch::Fire {
                rule: STEAM_RULE_NO_USABLE_180S
            }
        );
        // Disconnect count is no longer a trigger: 8 disconnects at 60 s stay running.
        assert_eq!(
            steam_present_watch_tick(60_000, 180_000, false, None),
            SteamPresentWatch::Running
        );
    }

    #[test]
    fn steam_present_watch_extends_once_for_recent_small_windows() {
        // Exactly 30 s since the last small-window commit still counts as recent.
        assert_eq!(
            steam_present_watch_tick(180_000, 180_000, false, Some(150_000)),
            SteamPresentWatch::Extended
        );
        assert_eq!(
            steam_present_watch_tick(180_000, 180_000, false, Some(180_000)),
            SteamPresentWatch::Extended
        );
        // Second expiry ends the session even if small windows are still committing.
        assert_eq!(
            steam_present_watch_tick(360_000, 360_000, true, Some(360_000)),
            SteamPresentWatch::Fire {
                rule: STEAM_RULE_NO_USABLE_AFTER_EXT
            }
        );
        assert_eq!(
            steam_present_watch_tick(359_999, 360_000, true, Some(359_999)),
            SteamPresentWatch::Running
        );
    }

    #[test]
    fn steam_note_present_tracks_max_buffer_size_and_small_window_progress() {
        let mut usable = false;
        let mut last = None;
        let mut max = (0, 0);
        steam_note_present(&mut usable, &mut last, &mut max, 1_000, 480, 176, 2322, 1038);
        assert!(!usable);
        assert_eq!(last, Some(1_000));
        assert_eq!(max, (480, 176));
        steam_note_present(&mut usable, &mut last, &mut max, 2_000, 64, 24, 2322, 1038);
        assert_eq!(max, (480, 176));
        steam_note_present(&mut usable, &mut last, &mut max, 3_000, 1280, 800, 2322, 1038);
        assert!(usable);
        assert_eq!(max, (1280, 800));
    }

    #[test]
    fn write_steam_present_unavailable_marker_records_size_and_rule() {
        let dir = std::env::temp_dir().join(format!(
            "lunet-steam-present-marker-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        write_steam_present_unavailable_marker(&dir, (480, 176), STEAM_RULE_NO_USABLE_180S);
        let body = std::fs::read_to_string(dir.join("steam_present_unavailable.marker"))
            .expect("marker");
        assert!(body.contains("max_present=480x176"), "{body}");
        assert!(body.contains("rule=no_usable_present_180s"), "{body}");
        assert!(
            body.contains("launch_error=steam_present_unavailable"),
            "{body}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_shell_signal_exit_codes_name_a_signal() {
        assert_eq!(exit_code_signal(139), Some(11));
        assert_eq!(exit_code_signal(134), Some(6));
        assert_eq!(exit_code_signal(129), Some(1));
        assert_eq!(exit_code_signal(159), Some(31));
        for code in [0, 1, 42, 126, 127, 128, 160, 255, -1, i32::MIN, i32::MAX] {
            assert_eq!(exit_code_signal(code), None, "{code}");
        }
    }

    #[test]
    fn k50_steam_segfault_is_a_crash_not_a_spawn_failure() {
        // K50 13:24:49: lunet-steam exited 139 (SIGSEGV) before the client's first usable frame.
        for started in [false, true] {
            let class = classify_guest_exit(Some(139), started);
            assert_eq!(class, GuestExitClass::Crashed { signal: 11 });
            assert_eq!(class.launch_failure(), None);
            assert_eq!(class.signal(), Some(11));
        }
        assert_eq!(
            classify_guest_exit(Some(134), false),
            GuestExitClass::Crashed { signal: 6 }
        );
    }

    #[test]
    fn exit_after_the_main_program_started_is_not_a_spawn_failure() {
        for code in [Some(1), Some(42), Some(127), Some(255), None] {
            let class = classify_guest_exit(code, true);
            assert_eq!(class, GuestExitClass::ExitedAfterStart { code }, "{code:?}");
            assert_eq!(class.launch_failure(), None);
            assert_eq!(class.signal(), None);
        }
    }

    #[test]
    fn native_steam_exit_before_first_frame_is_not_an_x86_launch_failure() {
        // Replaces the Android-only `steam_exit_before_first_frame_is_a_box64_launch_failure`,
        // which expected X86LaunchFailed since af773d1 while the code said SpawnFailed.
        let steam = ExitRule::NativeClient;
        let spawn = Some(FailureKind::SpawnFailed);
        assert_eq!(session_exit_failure(steam, Some(0), 0), spawn);
        assert_eq!(session_exit_failure(steam, Some(1), 0), spawn);
        assert_eq!(session_exit_failure(steam, None, 0), spawn);
        assert_eq!(
            session_exit_failure(steam, Some(127), 0),
            Some(FailureKind::ComponentsInvalid)
        );
        assert_eq!(session_exit_failure(steam, Some(1), 3), spawn);
        assert_eq!(session_exit_failure(steam, Some(0), 3), None);
        for presented in [0, 3] {
            for code in [Some(0), Some(1), Some(139), None] {
                assert_ne!(
                    session_exit_failure(steam, code, presented),
                    Some(FailureKind::X86LaunchFailed),
                    "{code:?} {presented}"
                );
            }
        }
    }

    #[test]
    fn steam_signal_exit_is_a_client_crash_before_and_after_the_first_frame() {
        for presented in [0, 3] {
            for code in [139, 134] {
                assert_eq!(
                    session_exit_failure(ExitRule::NativeClient, Some(code), presented),
                    Some(FailureKind::ClientCrashed),
                    "{code} {presented}"
                );
            }
        }
    }

    #[test]
    fn windows_apps_and_other_sessions_keep_their_rules() {
        let wine = ExitRule::WindowsApp;
        let spawn = Some(FailureKind::SpawnFailed);
        for code in [Some(0), Some(1), Some(139), None] {
            assert_eq!(session_exit_failure(wine, code, 0), spawn, "{code:?}");
        }
        assert_eq!(session_exit_failure(wine, Some(0), 2), None);
        assert_eq!(
            session_exit_failure(wine, Some(127), 2),
            Some(FailureKind::ComponentsInvalid)
        );
        let other = ExitRule::Other;
        assert_eq!(session_exit_failure(other, Some(0), 0), None);
        assert_eq!(session_exit_failure(other, Some(1), 0), spawn);
        assert_eq!(session_exit_failure(other, Some(139), 5), spawn);
        assert_eq!(session_exit_failure(other, None, 5), spawn);
        for code in [126, 127, 255] {
            assert_eq!(
                session_exit_failure(other, Some(code), 0),
                Some(FailureKind::ComponentsInvalid)
            );
        }
    }

    #[test]
    fn exits_before_start_keep_the_launch_failure_kinds() {
        assert_eq!(classify_guest_exit(Some(0), false), GuestExitClass::Clean);
        assert_eq!(classify_guest_exit(Some(0), true), GuestExitClass::Clean);
        assert_eq!(GuestExitClass::Clean.launch_failure(), None);
        for code in [126, 127, 255] {
            assert_eq!(
                classify_guest_exit(Some(code), false).launch_failure(),
                Some(FailureKind::ComponentsInvalid),
                "{code}"
            );
        }
        for code in [Some(1), Some(42), Some(128), None] {
            assert_eq!(
                classify_guest_exit(code, false).launch_failure(),
                Some(FailureKind::SpawnFailed),
                "{code:?}"
            );
        }
    }
    #[test]
    fn normal_lifecycle() {
        let s = transition(SessionState::Idle, SessionEvent::Start).unwrap_or(SessionState::Idle);
        assert_eq!(s, SessionState::Preparing);
        assert_eq!(
            transition(s, SessionEvent::Ready),
            Ok(SessionState::Running)
        );
        assert_eq!(
            transition(SessionState::Running, SessionEvent::Stop),
            Ok(SessionState::Stopped)
        );
    }

    #[test]
    fn recovery_is_bounded() {
        let mut s = SessionState::Running;
        for _ in 0..MAX_RECOVERY_ATTEMPTS {
            s = transition(s, SessionEvent::PresentStalled).unwrap_or(s);
        }
        assert_eq!(
            s,
            SessionState::Recovering {
                attempt: MAX_RECOVERY_ATTEMPTS
            }
        );
        assert_eq!(
            transition(s, SessionEvent::PresentStalled),
            Ok(SessionState::Failed(FailureKind::PresentationLost))
        );
        assert_eq!(
            transition(
                SessionState::Recovering { attempt: 1 },
                SessionEvent::Recovered
            ),
            Ok(SessionState::Running)
        );
    }

    #[test]
    fn invalid_transitions_are_rejected() {
        let err = transition(SessionState::Idle, SessionEvent::Ready);
        assert_eq!(
            err,
            Err(InvalidTransition {
                from: SessionState::Idle,
                event: SessionEvent::Ready
            })
        );
        assert!(transition(SessionState::Running, SessionEvent::Start).is_err());
    }

    #[test]
    fn fallback_keeps_the_session_id_and_switches_route_once() {
        let mut record = SessionRecord::new(42, RouteDecision::Local, true);
        assert_eq!(
            record.apply(SessionEvent::Start),
            Ok(SessionState::Preparing)
        );
        assert_eq!(record.apply(SessionEvent::Ready), Ok(SessionState::Running));
        let stalled = SessionEvent::FallbackToStream(FailureKind::PresentationLost);
        assert_eq!(record.apply(stalled), Ok(SessionState::Preparing));
        assert_eq!(record.id, 42);
        assert_eq!(record.route, RouteDecision::Stream);
        assert_eq!(record.fallback, Some(FailureKind::PresentationLost));
        assert!(record.apply(stalled).is_err());
        let mut ended = SessionRecord::new(7, RouteDecision::Local, true);
        ended.state = SessionState::Stopped;
        assert!(ended.apply(stalled).is_err());
    }

    #[test]
    fn local_failure_without_a_stream_host_is_explicitly_unavailable() {
        let mut record = SessionRecord::new(11, RouteDecision::Local, false);
        assert_eq!(
            record.apply(SessionEvent::Start),
            Ok(SessionState::Preparing)
        );
        assert_eq!(
            record.apply(SessionEvent::FallbackToStream(FailureKind::NoFrame)),
            Ok(SessionState::Preparing)
        );
        assert_eq!(record.id, 11);
        assert_eq!(
            record.route,
            RouteDecision::Unavailable(crate::route::UnavailableReason::NoRoute)
        );
        assert_eq!(record.fallback, Some(FailureKind::NoFrame));
        assert!(record
            .apply(SessionEvent::FallbackToStream(FailureKind::NoFrame))
            .is_err());
    }

    #[test]
    fn steam_failures_fall_back_to_stream_with_their_own_kind() {
        for kind in [
            FailureKind::SteamMissing,
            FailureKind::X86LaunchFailed,
            FailureKind::NoFrame,
        ] {
            let mut record = SessionRecord::new(9, RouteDecision::Local, true);
            assert_eq!(
                record.apply(SessionEvent::Start),
                Ok(SessionState::Preparing)
            );
            assert_eq!(
                record.apply(SessionEvent::FallbackToStream(kind)),
                Ok(SessionState::Preparing)
            );
            assert_eq!(record.route, RouteDecision::Stream);
            assert_eq!(record.fallback, Some(kind));
        }
    }

    #[test]
    fn watchdog_timeout_raises_fallback() {
        let mut w = PresentWatchdog::new(1_000);
        assert_eq!(w.poll(5), None);
        w.on_present(0);
        assert_eq!(
            w.poll(1_000),
            Some(SessionEvent::FallbackToStream(FailureKind::PresentationLost))
        );
    }

    #[test]
    fn watchdog_flags_silence_only_after_first_frame() {
        let mut w = PresentWatchdog::new(2_000);
        assert_eq!(w.check(10_000), WatchdogVerdict::WaitingFirstFrame);
        w.on_present(10_000);
        assert_eq!(w.check(11_999), WatchdogVerdict::Healthy);
        assert_eq!(
            w.check(12_500),
            WatchdogVerdict::Stalled { silent_ms: 2_500 }
        );
        assert_eq!(w.check(5), WatchdogVerdict::Healthy);
    }

    // ---- update hold ----

    const EXT: u64 = 180_000;

    type Simulated = (
        Option<(u64, &'static str)>,
        SteamUpdateWatch,
        Vec<(u64, bool)>,
    );

    /// Drive `steam_watch_step` like the Android loop: 1 s ticks, package bytes sampled every
    /// 5 s growing 1 MB/s while `progress_until` lasts (constant afterwards), small windows
    /// committing while `small_windows`. Returns the fire time and rule, or None at `end`.
    fn simulate(
        end: u64,
        progress_until: Option<u64>,
        small_windows: bool,
        usable_at: Option<u64>,
    ) -> Simulated {
        let mut update = SteamUpdateWatch::default();
        let mut deadline = EXT;
        let mut extended = false;
        let mut last_small = None;
        let mut extends = Vec::new();
        let mut bytes = 10_000_000u64;
        let mut t = 0;
        while t <= end {
            if usable_at.is_some_and(|u| t >= u) {
                return (None, update, extends);
            }
            if t % 5_000 == 0 {
                if progress_until.is_some_and(|p| t <= p) && t > 0 {
                    bytes += 5_000_000;
                }
                update.note(t, SteamUpdateSignal::PackageBytes(bytes));
            }
            if small_windows {
                last_small = Some(t);
            }
            match steam_watch_step(t, deadline, extended, last_small, EXT, &mut update) {
                SteamWatchStep::Running => {}
                SteamWatchStep::Extend {
                    deadline_ms,
                    by_update,
                } => {
                    assert!(deadline_ms > t, "deadline {deadline_ms} at {t}");
                    deadline = deadline_ms;
                    extended |= !by_update;
                    extends.push((t, by_update));
                }
                SteamWatchStep::Fire { rule } => return (Some((t, rule)), update, extends),
            }
            t += 1_000;
        }
        (None, update, extends)
    }

    #[test]
    fn update_hold_without_progress_keeps_180s_and_one_extension() {
        // Constant package bytes (no update) behave exactly like the old tick.
        let (fire, update, extends) = simulate(2_000_000, None, true, None);
        assert_eq!(fire, Some((360_000, STEAM_RULE_NO_USABLE_AFTER_EXT)));
        assert_eq!(extends, vec![(180_000, false)]);
        assert!(!update.extended());
        let (fire, _, extends) = simulate(2_000_000, None, false, None);
        assert_eq!(fire, Some((180_000, STEAM_RULE_NO_USABLE_180S)));
        assert!(extends.is_empty());
        // Step-by-step equivalence with steam_present_watch_tick for a default watch.
        for (now, deadline, ext, last) in [
            (179_999, 180_000, false, Some(179_999)),
            (180_000, 180_000, false, None),
            (180_000, 180_000, false, Some(149_999)),
            (180_000, 180_000, false, Some(150_000)),
            (360_000, 360_000, true, Some(360_000)),
        ] {
            let mut u = SteamUpdateWatch::default();
            let old = steam_present_watch_tick(now, deadline, ext, last);
            let new = steam_watch_step(now, deadline, ext, last, EXT, &mut u);
            let mapped = match old {
                SteamPresentWatch::Running => SteamWatchStep::Running,
                SteamPresentWatch::Extended => SteamWatchStep::Extend {
                    deadline_ms: now + EXT,
                    by_update: false,
                },
                SteamPresentWatch::Fire { rule } => SteamWatchStep::Fire { rule },
            };
            assert_eq!(new, mapped, "{now} {deadline} {ext} {last:?}");
        }
    }

    #[test]
    fn update_hold_extends_while_progressing_up_to_the_cap() {
        let (fire, update, extends) = simulate(2_000_000, Some(u64::MAX), true, None);
        assert_eq!(
            fire,
            Some((STEAM_UPDATE_TOTAL_CAP_MS, STEAM_RULE_UPDATE_CAP))
        );
        // Only update holds; the one-time extension is never used while progressing.
        assert!(extends.iter().all(|&(_, by_update)| by_update));
        assert_eq!(extends.first(), Some(&(180_000, true)));
        assert!(update.extended());
        assert_eq!(update.extended_ms(), STEAM_UPDATE_TOTAL_CAP_MS - 180_000);
    }

    #[test]
    fn update_hold_stall_falls_back_to_the_original_rules() {
        // Progress stops at 400 s: the 420 s hold reaches 480 s, then 80 s of silence means the
        // normal one-time extension (small windows still committing) and its expiry.
        let (fire, update, extends) = simulate(2_000_000, Some(400_000), true, None);
        assert_eq!(fire, Some((660_000, STEAM_RULE_NO_USABLE_AFTER_EXT)));
        assert_eq!(extends.last(), Some(&(480_000, false)));
        assert_eq!(update.last_progress_ms(), Some(400_000));
        // Without small windows the stall fires the 180 s rule at the next deadline.
        let (fire, _, _) = simulate(2_000_000, Some(400_000), false, None);
        assert_eq!(fire, Some((480_000, STEAM_RULE_NO_USABLE_180S)));
    }

    #[test]
    fn update_hold_ends_quietly_when_a_usable_present_arrives() {
        let (fire, update, _) = simulate(2_000_000, Some(700_000), true, Some(720_000));
        assert_eq!(fire, None);
        assert!(update.extended());
    }

    #[test]
    fn update_hold_clamps_the_normal_extension_to_the_cap() {
        // Stall shortly before the cap: the normal extension may not run past it.
        let mut u = SteamUpdateWatch::default();
        u.note(0, SteamUpdateSignal::PackageBytes(0));
        u.note(1_000_000, SteamUpdateSignal::PackageBytes(1 << 30));
        assert_eq!(
            steam_watch_step(1_050_000, 1_050_000, false, Some(1_050_000), EXT, &mut u),
            SteamWatchStep::Extend {
                deadline_ms: 1_110_000,
                by_update: true
            }
        );
        assert_eq!(
            steam_watch_step(1_110_000, 1_110_000, false, Some(1_110_000), EXT, &mut u),
            SteamWatchStep::Extend {
                deadline_ms: STEAM_UPDATE_TOTAL_CAP_MS,
                by_update: false
            }
        );
        assert_eq!(
            steam_watch_step(
                STEAM_UPDATE_TOTAL_CAP_MS,
                STEAM_UPDATE_TOTAL_CAP_MS,
                true,
                Some(STEAM_UPDATE_TOTAL_CAP_MS),
                EXT,
                &mut u
            ),
            SteamWatchStep::Fire {
                rule: STEAM_RULE_UPDATE_CAP
            }
        );
        // A hold never runs past the cap either.
        let mut u = SteamUpdateWatch::default();
        u.note(0, SteamUpdateSignal::BootstrapLog(1));
        u.note(1_190_000, SteamUpdateSignal::BootstrapLog(2));
        assert_eq!(
            steam_watch_step(1_190_000, 1_190_000, false, None, EXT, &mut u),
            SteamWatchStep::Extend {
                deadline_ms: STEAM_UPDATE_TOTAL_CAP_MS,
                by_update: true
            }
        );
    }

    #[test]
    fn update_progress_ignores_baseline_repeats_regressions_and_jitter() {
        let mut u = SteamUpdateWatch::default();
        assert!(!u.note(0, SteamUpdateSignal::PackageBytes(100_000_000)));
        assert!(!u.note(1_000, SteamUpdateSignal::PackageBytes(100_000_000)));
        assert!(!u.note(2_000, SteamUpdateSignal::PackageBytes(100_100_000)));
        assert!(!u.note(3_000, SteamUpdateSignal::PackageBytes(90_000_000)));
        assert!(!u.note(4_000, SteamUpdateSignal::PackageBytes(100_200_000)));
        assert_eq!(u.last_progress_ms(), None);
        assert!(u.note(
            5_000,
            SteamUpdateSignal::PackageBytes(100_000_000 + STEAM_UPDATE_MIN_PACKAGE_STEP)
        ));
        assert_eq!(u.last_progress_ms(), Some(5_000));
        // Drop then regrow below the high-water mark is not progress.
        assert!(!u.note(6_000, SteamUpdateSignal::PackageBytes(1_000)));
        assert!(!u.note(7_000, SteamUpdateSignal::PackageBytes(100_000_000)));
        // Log counter: own baseline, any increase counts, a step back does not.
        assert!(!u.note(8_000, SteamUpdateSignal::BootstrapLog(10)));
        assert!(!u.note(9_000, SteamUpdateSignal::BootstrapLog(9)));
        assert!(!u.note(9_500, SteamUpdateSignal::BootstrapLog(10)));
        assert!(u.note(10_000, SteamUpdateSignal::BootstrapLog(11)));
        assert_eq!(u.last_progress_ms(), Some(10_000));
        assert!(u.progress_recent(10_000 + STEAM_UPDATE_PROGRESS_WINDOW_MS));
        assert!(!u.progress_recent(10_001 + STEAM_UPDATE_PROGRESS_WINDOW_MS));
    }

    #[test]
    fn bootstrap_counter_follows_the_last_updater_block() {
        let old = "[2026-11-11 10:00:00] Startup - updater built Oct 1 2026\n\
                   [2026-11-11 10:00:01] Downloading update (5,000 of 670,442 KB)...\n";
        let downloading = format!(
            "{old}[2026-11-12 10:00:00] Startup - updater built Oct 1 2026\n\
             [2026-11-12 10:00:01] Checking for update on startup\n\
             [2026-11-12 10:00:02] Downloading update (1,234 of 670,442 KB)...\n"
        );
        let a = steam_bootstrap_update_counter(&downloading).expect("downloading");
        let more = format!(
            "{downloading}[2026-11-12 10:00:09] Downloading update (98,765 of 670,442 KB)...\n"
        );
        let b = steam_bootstrap_update_counter(&more).expect("more");
        assert!(b > a);
        let extracting = format!(
            "{more}[2026-11-12 10:10:00] Download Complete.\n[2026-11-12 10:10:01] Extracting package...\n"
        );
        let c = steam_bootstrap_update_counter(&extracting).expect("extracting");
        assert!(c > b);
        let installing = format!("{extracting}[2026-11-12 10:11:00] Installing update...\n");
        assert!(steam_bootstrap_update_counter(&installing).expect("installing") > c);
        let done = format!("{installing}[2026-11-12 10:12:00] Update complete, launching...\n");
        assert_eq!(steam_bootstrap_update_counter(&done), None);
        let skipped = "[x] Startup - updater built\n[x] Checking for update on startup\n\
                       [x] Download skipped: /client/steam_client_publicbeta_linuxarm64 installed version 1794424036, existing pending version 0\n";
        assert_eq!(steam_bootstrap_update_counter(skipped), None);
        assert_eq!(steam_bootstrap_update_counter(""), None);
    }

    #[test]
    fn update_sample_reads_log_tail_and_package_bytes() {
        let dir =
            std::env::temp_dir().join(format!("lunet-steam-update-sample-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("logs")).expect("logs");
        assert!(steam_update_sample(&dir).is_empty());
        std::fs::create_dir_all(dir.join("package").join("sub")).expect("package");
        std::fs::write(dir.join("package").join("a.zip"), vec![0u8; 3000]).expect("a");
        std::fs::write(dir.join("package").join("b.installed"), b"12").expect("b");
        std::fs::write(dir.join("package").join("sub").join("c"), vec![0u8; 999]).expect("c");
        let pad = "x".repeat(usize::try_from(STEAM_BOOTSTRAP_TAIL_BYTES).unwrap_or(0));
        std::fs::write(
            dir.join("logs").join("bootstrap_log.txt"),
            format!("{pad}\n[x] Startup - updater built\n[x] Downloading update (7 of 9 KB)...\n"),
        )
        .expect("log");
        assert_eq!(
            steam_update_sample(&dir),
            vec![
                SteamUpdateSignal::BootstrapLog((1u64 << 40) | 7),
                SteamUpdateSignal::PackageBytes(3002),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_marker_records_hold_and_last_progress() {
        let dir =
            std::env::temp_dir().join(format!("lunet-steam-update-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let mut u = SteamUpdateWatch::default();
        assert_eq!(
            u.marker_fields(),
            " update_extended=0 update_extended_ms=0 update_last_progress_ms=none update_source=none"
        );
        u.note(0, SteamUpdateSignal::PackageBytes(0));
        u.note(170_000, SteamUpdateSignal::PackageBytes(1 << 20));
        let _ = steam_watch_step(180_000, 180_000, false, None, EXT, &mut u);
        write_steam_present_unavailable_marker_with_update(
            &dir,
            (480, 176),
            STEAM_RULE_UPDATE_CAP,
            &u,
        );
        let body =
            std::fs::read_to_string(dir.join("steam_present_unavailable.marker")).expect("marker");
        assert!(body.starts_with("launch_error=steam_present_unavailable max_present=480x176 rule=no_usable_present_update_cap "), "{body}");
        assert!(body.contains(" update_extended=1 update_extended_ms=60000 update_last_progress_ms=170000 update_source=package_bytes"), "{body}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
