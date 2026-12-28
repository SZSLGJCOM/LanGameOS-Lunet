//! `lunet-host serve`: one receiver session at a time over Lunet direct QUIC.
//! A video thread captures and encodes the desktop. An audio thread encodes WASAPI loopback
//! with Opus. Both feed bounded queues. After a lost reference the sender waits for a key frame.

use std::{
    fs::File,
    io::BufWriter,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use lunet_stream_protocol::{OpusFrameDuration, SofaChannel, encode_opus_audio_payload};
use lunet_stream_transport::{
    DISCOVERY_PORT, DirectHostConfig, DirectHostEvent, DirectHostListener, DirectHostSession,
    DiscoveryBeacon, InputDatagram, InputDeliveryMode, MediaFecConfig, MediaFrameDatagram,
    MediaSendStats, PairingUri, SofaInputPermissionSnapshot,
    direct_wire::{DirectCapabilities, DirectNegotiation, HostLiveStats, MAX_FEC_FRAME_BYTES},
};
use serde::Serialize;
use tokio::sync::{mpsc, watch};

use crate::{
    bitrate::{
        BitrateController, NetworkSample, OPUS_BITRATE_BPS, audio_media_bps, session_ceiling,
        video_ceiling,
    },
    control,
    display_model::{DisplaySelection, pick_best_mode, pick_target_display},
    host_state::{
        Activity, CodecPreference, HostAuthorizer, HostPairing, HostState, HostVideoMode,
    },
    host_status::{
        self, EncoderStatus, GamepadProbe, HostErrorCode, HostIssue, LiveCounters, StatusBoard,
    },
    input_log::{InputEventLog, InputLogEvent, InputLogOutcome},
    input_map::{HeldInputs, InjectAction, InputRejection, actions_for_payload},
    lan_addr, pairing_qr,
    settings_model::{StartSettings, TrustedDevice},
    tray_model::{Phase, Snapshot, TrayHost},
    win::{
        audio::{
            AudioStats, DEFAULT_OPUS_FRAME_DURATION, render_silence,
            run_loopback_opus_with_frame_duration,
        },
        capture::{CaptureInfo, DesktopCapture},
        clipboard,
        display::{DisplayModeGuard, PointerTarget, list_displays, pointer_target},
        encoder::{
            EncoderConfig, EncoderInfo, EncoderPreference, EncoderQuality, VideoEncoder,
            startup_thread,
        },
        gamepad::GamepadSession,
        gpu_convert::GpuColorConverter,
        inject::inject,
        tray::Tray,
    },
};

mod cadence;
mod quality;
mod video;
use cadence::KeyFrameWatchdog;
use quality::VideoRate;

/// A late capture or QUIC wakeup can consume several 16 ms slots on a busy PC.
/// Apply a single scheduling step once per worker, even across repeated parks.
pub(super) fn prepare_stream_thread() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    thread_local! {
        static PREPARED: () = {
            // SAFETY: the pseudo-handle is used only by its owning thread.
            let result = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
            if let Err(error) = result {
                eprintln!("lunet-host: continuing with default thread priority: {error}");
            }
        };
    }
    PREPARED.with(|_| {});
}

pub struct ServeOptions {
    pub bind: SocketAddr,
    pub state_dir: PathBuf,
    pub auto_approve: bool,
    pub fps: u32,
    pub max_size: (u32, u32),
    pub bitrate_bps: u32,
    /// Reed-Solomon FEC datagrams for media; `None` sends every frame on a reliable stream.
    pub media_fec: Option<MediaFecConfig>,
    pub audio: bool,
    pub opus_frame_duration: OpusFrameDuration,
    pub gamepad: bool,
    pub exit_after_session: bool,
    /// Address for the pairing string instead of the detected LAN address.
    pub advertise: Option<(IpAddr, Option<u16>)>,
    /// Per-event input injection log (JSON Lines, content-free).
    pub input_log: Option<PathBuf>,
    pub report: Option<PathBuf>,
    pub ready_file: Option<PathBuf>,
    /// Show the notification-area icon (background hosts started by `lunet-host start`).
    pub tray: bool,
    /// Answer LAN discovery probes (`discovery` in settings.json; there is no CLI option).
    pub discovery: bool,
    /// Display target (`primary`, `virtual-preferred`, or Windows GDI device name).
    pub display: DisplaySelection,
    /// Allow HDR10 10-bit P010 streaming when both host and client support it.
    pub hdr: bool,
    /// settings.json for `settings …` commands and next-session `encoder`/`renderSilence`.
    pub settings: Arc<crate::settings::LiveSettings>,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoStats {
    pub captured: u64,
    pub repeated: u64,
    pub encoded: u64,
    pub gpu_frames: u64,
    pub cpu_fallback_frames: u64,
    pub gpu_fallback_reason: Option<String>,
    pub key_frames: u64,
    pub forced_key_frames: u64,
    pub queued: u64,
    pub queue_full_dropped: u64,
    pub bytes: u64,
    pub convert_us_avg: u64,
    pub encode_us_avg: u64,
    pub access_lost: u64,
    pub bitrate_updates: u64,
    pub final_bitrate_bps: u32,
    pub adaptation_error: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputStats {
    pub reliable: u64,
    pub datagram: u64,
    pub injected_actions: u64,
    pub injected_packets: u64,
    pub rejected_stale: u64,
    pub rejected_permission: u64,
    pub rejected_unsupported: u64,
    pub rejected_malformed: u64,
    pub inject_failures: u64,
    pub last_error: Option<String>,
    /// Records written to `--input-log` during this session.
    pub logged_events: u64,
    pub log_error: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionReport {
    pub peer_fingerprint: String,
    pub remote_address: String,
    pub activity_id: String,
    pub input_generation: u64,
    pub encoder: Option<EncoderInfo>,
    pub capture: Option<CaptureInfo>,
    pub encoded_size: (u32, u32),
    pub video: VideoStats,
    pub audio: Option<AudioStats>,
    pub audio_error: Option<String>,
    pub silence_rendered_frames: Option<u64>,
    pub video_sent: u64,
    pub video_abandoned: u64,
    pub audio_sent: u64,
    pub audio_abandoned: u64,
    pub key_frame_requests: u64,
    pub clipboard_reads: u64,
    pub clipboard_writes: u64,
    pub clipboard_rejected: u64,
    pub input: InputStats,
    pub held_released: usize,
    pub gamepad_backend: Option<String>,
    pub gamepad_error: Option<String>,
    pub gamepads_released: usize,
    pub nominal_audio_bps: u32,
    /// Encoder target after allowing for audio and FEC parity.
    pub bitrate_ceiling_bps: u32,
    pub fec_parity_percent: Option<u8>,
    pub media_send: MediaSendStats,
    pub network_samples: u64,
    pub network_rtt_us: u64,
    pub network_lost_packets: u64,
    pub close_outcome: String,
    pub duration_ms: u64,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct ServeReport {
    address: String,
    host_fingerprint: String,
    mode: (u32, u32, u16, u32),
    sessions: Vec<SessionReport>,
}

fn write_json(path: &PathBuf, value: &impl Serialize) {
    match serde_json::to_vec_pretty(value) {
        Ok(bytes) => {
            if let Err(error) = std::fs::write(path, bytes) {
                eprintln!("lunet-host: cannot write {}: {error}", path.display());
            }
        }
        Err(error) => eprintln!("lunet-host: report encoding failed: {error}"),
    }
}

type InputLog = InputEventLog<BufWriter<File>>;

/// The pairing string for the best advertised address, plus the other candidates.
fn pairing_uri(
    listening: SocketAddr,
    advertise: Option<(IpAddr, Option<u16>)>,
    host_fingerprint: &str,
) -> Result<(PairingUri, Vec<SocketAddr>), String> {
    let mut addresses = lan_addr::advertised(listening, advertise, lan_addr::interfaces)?;
    let best = addresses.remove(0);
    let name = std::env::var("COMPUTERNAME").ok();
    let uri = PairingUri::new(vec![best], host_fingerprint, name.as_deref())
        .or_else(|_| PairingUri::new(vec![best], host_fingerprint, None))
        .map_err(|error| error.to_string())?;
    Ok((uri, addresses))
}

/// The listening host as the tray sees it.
struct Serving {
    state: Arc<HostState>,
    pairing_uri: Option<String>,
    settings: StartSettings,
}

/// What the tray and its settings window read and do; filled in once the host listens.
struct TrayLink {
    serving: OnceLock<Serving>,
    /// Set when startup failed; the tray then shows the failed phase until stopped.
    failed: OnceLock<HostErrorCode>,
    board: Arc<StatusBoard>,
    shutdown: watch::Sender<bool>,
}

impl TrayLink {
    fn new(shutdown: watch::Sender<bool>) -> Self {
        Self {
            serving: OnceLock::new(),
            failed: OnceLock::new(),
            board: Arc::new(StatusBoard::default()),
            shutdown,
        }
    }
}

impl TrayHost for TrayLink {
    fn snapshot(&self) -> Snapshot {
        if let Some(code) = self.failed.get() {
            return Snapshot {
                phase: Phase::Failed(*code),
                ..Snapshot::starting()
            };
        }
        match self.serving.get() {
            None => Snapshot::starting(),
            Some(serving) => Snapshot {
                phase: Phase::Serving,
                pairing_uri: serving.pairing_uri.clone(),
                receivers: serving.state.active_receivers(),
                pending: serving.state.pending_pairings(),
            },
        }
    }

    fn approve(&self, code: &str) -> usize {
        self.serving
            .get()
            .map_or(0, |serving| serving.state.approve(code))
    }

    fn reject(&self, code: &str) -> usize {
        self.serving
            .get()
            .map_or(0, |serving| serving.state.reject(code))
    }

    fn stop(&self) {
        let _ = self.shutdown.send(true);
    }

    fn devices(&self) -> Result<Vec<TrustedDevice>, String> {
        let Some(serving) = self.serving.get() else {
            return Ok(Vec::new());
        };
        Ok(serving
            .state
            .clients()?
            .iter()
            .map(|client| TrustedDevice {
                name: client.name().to_owned(),
                fingerprint: client.fingerprint().to_owned(),
            })
            .collect())
    }

    /// The console `revoke`: removes trust and closes that receiver's live session.
    fn revoke(&self, fingerprint: &str) -> Result<bool, String> {
        match self.serving.get() {
            Some(serving) => serving.state.revoke(fingerprint),
            None => Err("主机尚未就绪".to_owned()),
        }
    }

    fn start_settings(&self) -> Option<StartSettings> {
        self.serving.get().map(|serving| serving.settings.clone())
    }

    fn disconnect_current(&self) -> usize {
        self.serving
            .get()
            .map_or(0, |serving| serving.state.disconnect_current())
    }
}

/// Runs the host. A startup failure is returned as a structured `HostIssue` message (and
/// logged as JSON); with `--tray` and a shown icon the host first stays in the failed phase,
/// answering `quit`/`stats`, until it is stopped, so the operator can see why.
pub async fn serve(options: ServeOptions) -> Result<(), String> {
    let _state_owner = crate::state_store::lock(&options.state_dir).map_err(|error| {
        let code = if crate::state_store::in_use(&options.state_dir).unwrap_or(false) {
            HostErrorCode::StateLocked
        } else {
            HostErrorCode::StateDirectoryUnavailable
        };
        startup_failed(&HostIssue::new(code, error))
    })?;
    control::prepare(&options.state_dir).map_err(|error| {
        startup_failed(&HostIssue::new(
            HostErrorCode::StateDirectoryUnavailable,
            error,
        ))
    })?;
    let (shutdown, stopped) = watch::channel(false);
    let tray_link = Arc::new(TrayLink::new(shutdown.clone()));
    // Dropped before the state lock: the icon goes away when this host stops serving.
    let tray = if options.tray {
        match Tray::show(tray_link.clone(), options.state_dir.clone()) {
            Ok(tray) => Some(tray),
            Err(error) => {
                eprintln!("lunet-host: no notification-area icon: {error}");
                None
            }
        }
    } else {
        None
    };
    match serve_started(&options, &tray_link, shutdown.clone(), stopped.clone()).await {
        Ok(()) => Ok(()),
        Err(issue) => {
            let message = startup_failed(&issue);
            tray_link.board.fail(issue.clone());
            let _ = tray_link.failed.set(issue.code);
            if tray.is_some() {
                hold_failed(
                    &options.state_dir,
                    options
                        .discovery
                        .then(|| SocketAddr::new(options.bind.ip(), DISCOVERY_PORT)),
                    &issue,
                    options.settings.clone(),
                    tray_link.board.clone(),
                    shutdown,
                    stopped,
                )
                .await;
            }
            Err(message)
        }
    }
}

/// Logs a startup failure as one JSON line for tools and returns the operator message.
fn startup_failed(issue: &HostIssue) -> String {
    eprintln!(
        "lunet-host: startup failed {}",
        serde_json::json!({ "error": issue })
    );
    issue.to_string()
}

/// A tray host whose startup failed: publishes the failure, keeps the icon in the failed
/// phase and answers `quit` (`lunet-host stop`, the tray's stop item) and `stats`.
async fn hold_failed(
    state_dir: &Path,
    discovery: Option<SocketAddr>,
    issue: &HostIssue,
    settings: Arc<crate::settings::LiveSettings>,
    board: Arc<StatusBoard>,
    shutdown: watch::Sender<bool>,
    mut stopped: watch::Receiver<bool>,
) {
    control::publish_failure(state_dir, issue);
    // Only `lunet-discover/2` status probes are answered (see `lunet_stream_transport`
    // discovery): a phone whose connect timed out can show this code, old phones never list
    // a host that is not listening.
    let name = std::env::var("COMPUTERNAME").ok();
    let beacon = match discovery {
        Some(addr) => Some(
            DiscoveryBeacon::bind_failed(addr, &error_code_id(issue.code), name.as_deref()).await,
        ),
        None => None,
    };
    let failure_beacon = match beacon {
        None => None,
        Some(Ok(beacon)) => {
            let mut stop = stopped.clone();
            Some(tokio::spawn(async move {
                beacon
                    .serve(async {
                        let _ = stop.wait_for(|stopped| *stopped).await;
                    })
                    .await;
            }))
        }
        Some(Err(error)) => {
            eprintln!("lunet-host: failed-state LAN status is unavailable: {error}");
            None
        }
    };
    control::publish_runtime(state_dir, &board.snapshot().runtime_facts());
    let ui_task = crate::ui_snapshot::spawn(state_dir.to_path_buf(), board.clone(), || {
        crate::ui_snapshot::Live::default()
    });
    let serving = Arc::new(AtomicBool::new(true));
    let interrupt = shutdown.clone();
    let signal_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = interrupt.send(true);
        }
    });
    let control_thread = {
        let (serving, state_dir, issue) = (serving.clone(), state_dir.to_owned(), issue.clone());
        let state_dir_for_clients = state_dir.clone();
        std::thread::spawn(move || {
            control::serve_requests(
                state_dir,
                || serving.load(Ordering::SeqCst),
                |command| {
                    let (ok, message) = settings_command(&settings, command).unwrap_or_else(|| {
                        failed_command(&state_dir_for_clients, &board, &shutdown, &issue, command)
                    });
                    format!("{}\n{message}", if ok { "ok" } else { "error" })
                },
            )
        })
    };
    let _ = stopped.wait_for(|stopped| *stopped).await;
    signal_task.abort();
    serving.store(false, Ordering::SeqCst);
    let _ = tokio::task::spawn_blocking(move || control_thread.join()).await;
    if let Some(task) = failure_beacon {
        task.abort();
    }
    ui_task.abort();
    control::unpublish(state_dir);
}

/// The kebab-case id of a `HostErrorCode` (`port-in-use`, ...), as in `lunet-host status`.
fn error_code_id(code: HostErrorCode) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "startup-failed".to_owned())
}

/// Warning codes for one session: the host's live warnings plus `gamepad-unavailable` when
/// this session's virtual gamepad could not be opened. Sorted and deduplicated, so a change
/// is a plain inequality.
fn session_warning_codes(board: &StatusBoard, gamepad_open_failed: bool) -> Vec<String> {
    let mut codes: Vec<String> = board
        .snapshot()
        .warnings
        .iter()
        .map(|issue| error_code_id(issue.code))
        .collect();
    if gamepad_open_failed {
        codes.push(error_code_id(HostErrorCode::GamepadUnavailable));
    }
    codes.sort();
    codes.dedup();
    codes
}

/// The `HostLiveStats` control message (capability `HOST_LIVE_STATS`) from one published
/// session sample: the same window, rates and totals as `measured*` in `lunet-host stats`.
fn host_live_stats(stats: &host_status::SessionLiveStats) -> HostLiveStats {
    HostLiveStats {
        window_ms: stats.measured_window_ms,
        encode_fps_x100: stats
            .measured_encode_fps
            .filter(|fps| fps.is_finite() && *fps >= 0.0)
            .map(|fps| (fps * 100.0).round() as u64),
        bitrate_kbps: stats.measured_bitrate_kbps,
        dropped_frames_total: stats.measured_dropped_frames_total,
        skipped_frames_total: stats.measured_skipped_frames_total,
    }
}

/// Console commands while startup has failed: stopping, reading the status, and listing the
/// trusted receivers read-only from the state directory (this process holds its lock, so the
/// offline `clients` cannot run). Everything that changes state is refused.
fn failed_command(
    state_dir: &Path,
    board: &StatusBoard,
    shutdown: &watch::Sender<bool>,
    issue: &HostIssue,
    command: &str,
) -> (bool, String) {
    match command {
        "quit" | "exit" | "quit-if-idle" => {
            let _ = shutdown.send(true);
            (true, "lunet-host: stopping".to_owned())
        }
        "stats" => status_reply(board),
        "clients" => clients_reply(crate::host_state::client_views_in(state_dir)),
        command if command.starts_with("clients page ") => {
            clients_page_reply(&command[13..], || {
                crate::host_state::client_views_in(state_dir)
            })
        }
        _ => (
            false,
            format!("lunet-host: 主机启动失败，不能执行该命令：{issue}"),
        ),
    }
}

/// `settings …` and `autostart enable|disable`, answered alike by a serving and a failed host
/// (a failed start is often fixed in settings, e.g. another `bind`); `None` for other commands.
fn settings_command(
    settings: &crate::settings::LiveSettings,
    command: &str,
) -> Option<(bool, String)> {
    if let Some(action) = command.strip_prefix("steam-games ") {
        return Some(crate::steam_launch::games::change(
            settings.state_dir(),
            action,
        ));
    }
    if let Some(action) = command.strip_prefix("autostart ") {
        return Some(autostart_reply(action, settings.state_dir()));
    }
    let rest = command
        .strip_prefix("settings ")
        .or((command == "settings").then_some(""))?;
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => return Some((false, format!("lunet-host: settings: {error}"))),
    };
    let autostart = crate::host_entry::SystemAutostart {
        value: &crate::win::autostart::RUN_VALUE,
        executable,
    };
    let context = crate::settings::Context {
        state_dir: settings.state_dir(),
        live: Some(settings),
        cli: settings.cli(),
        autostart: &autostart,
    };
    Some(crate::settings::command(&context, rest))
}

/// `autostart enable|disable` for this host: `enable` registers only `start` for this
/// executable (and a non-default state directory) in `HKCU\...\Run\LunetHost`, see
/// `host_entry::autostart_control`.
fn autostart_reply(action: &str, state_dir: &Path) -> (bool, String) {
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => return (false, format!("lunet-host: autostart: {error}")),
    };
    crate::host_entry::autostart_control(
        action.trim(),
        &crate::win::autostart::RUN_VALUE,
        &executable,
        state_dir,
    )
}

fn clients_reply(clients: Result<Vec<crate::host_state::ClientView>, String>) -> (bool, String) {
    match clients.and_then(|clients| {
        serde_json::to_string_pretty(&clients).map_err(|error| error.to_string())
    }) {
        Ok(clients) => (true, clients),
        Err(error) => (false, format!("lunet-host: {error}")),
    }
}

/// `clients page OFFSET`, paged for the control channel whose replies are capped.
fn clients_page_reply(
    offset: &str,
    clients: impl FnOnce() -> Result<Vec<crate::host_state::ClientView>, String>,
) -> (bool, String) {
    match offset
        .trim()
        .parse::<usize>()
        .map_err(|_| "page offset must be a number".to_owned())
        .and_then(|offset| {
            crate::host_state::client_page(
                &clients()?,
                offset,
                crate::host_state::CLIENT_PAGE_BYTES,
            )
        }) {
        Ok(page) => (true, page),
        Err(error) => (false, format!("lunet-host: {error}")),
    }
}

fn status_reply(board: &StatusBoard) -> (bool, String) {
    match serde_json::to_string(&board.snapshot()) {
        Ok(json) => (true, json),
        Err(error) => (false, format!("lunet-host: {error}")),
    }
}

/// Startup until the listener runs, then the accept loop. Every startup error is classified.
async fn serve_started(
    options: &ServeOptions,
    tray_link: &Arc<TrayLink>,
    shutdown: watch::Sender<bool>,
    mut stopped: watch::Receiver<bool>,
) -> Result<(), HostIssue> {
    let board = tray_link.board.clone();
    let mut input_log = match &options.input_log {
        Some(path) => InputLog::open(path)
            .map_err(|error| HostIssue::new(HostErrorCode::InputLogUnavailable, error))?,
        None => InputLog::disabled(),
    };
    // Resolve the capture adapter once. The authenticated receiver's exact
    // requested size, cadence and budget are only known during negotiation.
    let display_selection = options.display.clone();
    let prefer_hdr = options.hdr;
    let (desktop, target_display_device, probe_device) =
        tokio::task::spawn_blocking(move || -> Result<_, String> {
            let displays = list_displays();
            let chosen = pick_target_display(&displays, &display_selection);
            let target_device = chosen.map(|d| d.device_name.clone());
            let capture = DesktopCapture::open(target_device.as_deref(), prefer_hdr)?;
            Ok((
                capture.info().clone(),
                target_device,
                capture.device().clone(),
            ))
        })
        .await
        .map_err(|error| error.to_string())
        .and_then(|result| result)
        .map_err(|error| HostIssue::new(HostErrorCode::CaptureUnavailable, error))?;
    let mode = HostVideoMode::for_desktop(
        (desktop.width, desktop.height),
        options.max_size,
        options.fps,
        options.bitrate_bps,
    );
    let (width, height) = (mode.width, mode.height);
    let identity = crate::host_identity::load_or_create(&options.state_dir)
        .map_err(|error| HostIssue::new(HostErrorCode::IdentityUnreadable, error))?;
    let host_fingerprint = identity.certificate_fingerprint().to_owned();
    let state = HostState::new(
        host_fingerprint.clone(),
        mode,
        options.audio,
        options.auto_approve,
        Some(options.state_dir.clone()),
    )
    .map_err(|error| HostIssue::new(HostErrorCode::TrustStateUnreadable, error))?;
    quality::install_selector(
        &state,
        options,
        probe_device,
        target_display_device.clone(),
        desktop.hdr_source,
    );
    // `None` with --no-gamepad: the driver is not probed at all.
    let gamepad_probe = if options.gamepad {
        Some(
            match tokio::task::spawn_blocking(crate::win::gamepad::available).await {
                Ok(probe) => probe,
                Err(error) => GamepadProbe::Failed(format!("gamepad probe failed: {error}")),
            },
        )
    } else {
        None
    };
    let (gamepad_unavailable_reason, gamepad_warning) =
        GamepadProbe::assess(gamepad_probe.as_ref());
    if let Some(warning) = gamepad_warning {
        eprintln!(
            "lunet-host: gamepad input is unavailable: {}",
            warning.message
        );
        board.warn(warning);
    }
    let gamepad_available = gamepad_probe == Some(GamepadProbe::Available);
    state.set_gamepad_available(gamepad_available);
    let listener = DirectHostListener::bind(DirectHostConfig {
        bind_addr: options.bind,
        identity,
        client_allowlist: state.allowlist(),
        pairing_handler: Some(Arc::new(HostPairing(state.clone()))),
        subscription_authorizer: Arc::new(HostAuthorizer(state.clone())),
        media_fec: options.media_fec,
        protocol: Default::default(),
    })
    .map_err(|error| HostIssue::bind(error.to_string()))?;
    let address = listener.local_addr();
    let pairing = pairing_uri(address, options.advertise, &host_fingerprint);
    let discovery = match &pairing {
        Ok(_) if !options.discovery => None,
        Ok((uri, alternates)) => match listener.bind_discovery(uri, alternates).await {
            Ok(beacon) => Some(beacon),
            Err(error) => {
                eprintln!("lunet-host: LAN discovery is unavailable: {error}");
                None
            }
        },
        Err(_) => None,
    };
    let ready = serde_json::json!({
        "address": address.to_string(),
        "hostFingerprint": host_fingerprint,
        "pairingUri": pairing.as_ref().ok().map(|(uri, _)| uri.to_string()),
        "discoveryPort": discovery.as_ref().and_then(|beacon| beacon.local_addr().ok().map(|addr| addr.port())),
        "desktop": desktop,
        "mode": { "width": width, "height": height, "fps": mode.fps, "bitrateBps": mode.bitrate_bps },
        "fecParityPercent": options.media_fec.map(MediaFecConfig::parity_percent),
        // At startup; `lunet-host status` replaces it with the live count.
        "trustedClients": state.trusted_count(),
        "gamepadAvailable": gamepad_available,
        // Deprecated: startup warnings only. `status.warnings` (and `stats.warnings`) are live.
        "warnings": board.snapshot().warnings,
        // Status version 2. `false` with --no-audio; a session may still run without audio
        // when capture fails (see its session report).
        "audioEnabled": options.audio,
        // Status version 2: null while gamepadAvailable is true.
        "gamepadUnavailableReason": gamepad_unavailable_reason,
    });
    println!("{ready}");
    if let Some(path) = &options.ready_file {
        write_json(path, &ready);
    }
    // A background host has no console, so the pairing string must also be readable on disk.
    control::publish(
        &options.state_dir,
        &ready,
        pairing
            .as_ref()
            .ok()
            .map(|(uri, _)| pairing_text(&uri.to_string(), options.tray))
            .as_deref(),
    );
    // Human-facing pairing hints go to stderr; stdout stays the single ready JSON line.
    match &pairing {
        Ok((uri, others)) => {
            let uri = uri.to_string();
            eprintln!(
                "lunet-host: to pair, paste the pairing string in Lunet's Stream > Add device screen"
            );
            match pairing_qr::render(&uri) {
                Ok(art) => eprintln!("{art}"),
                Err(error) => eprintln!("lunet-host: {error}"),
            }
            eprintln!("lunet-host: pairing string: {uri}");
            if !others.is_empty() {
                let others: Vec<String> = others.iter().map(ToString::to_string).collect();
                eprintln!(
                    "lunet-host: other LAN addresses: {}; pick one with --advertise IP",
                    others.join(", ")
                );
            }
        }
        Err(error) => eprintln!("lunet-host: no pairing string: {error}"),
    }
    let _ = tray_link.serving.set(Serving {
        state: state.clone(),
        pairing_uri: pairing.as_ref().ok().map(|(uri, _)| uri.to_string()),
        settings: StartSettings {
            address: address.to_string(),
            width,
            height,
            fps: mode.fps,
            bitrate_bps: mode.bitrate_bps,
            fec_parity_percent: options.media_fec.map(MediaFecConfig::parity_percent),
            audio: options.audio,
            gamepad: gamepad_available,
        },
    });
    board.serving();
    options.settings.mark_serving();
    let runtime_task = spawn_runtime_publisher(options.state_dir.clone(), &board);
    let ui_task = crate::ui_snapshot::spawn(options.state_dir.clone(), board.clone(), {
        let state = state.clone();
        let ready = ready.clone();
        let pairing = pairing.as_ref().ok().map(|(uri, _)| uri.to_string());
        move || crate::ui_snapshot::Live {
            pairing_uri: pairing.clone(),
            ready: Some(ready.clone()),
            pending_pairings: state.ui_pending_pairings(),
            active_receivers: state.active_receivers(),
            trusted_clients: Some(state.trusted_count()),
        }
    });
    let discovery_task = discovery.map(|beacon| {
        let mut stop = stopped.clone();
        tokio::spawn(async move {
            beacon
                .serve(async {
                    let _ = stop.changed().await;
                })
                .await;
        })
    });
    let interrupt = shutdown.clone();
    let signal_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = interrupt.send(true);
        }
    });
    let approver = state.clone();
    let console_board = board.clone();
    let console_shutdown = shutdown.clone();
    let console_settings = options.settings.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        while std::io::stdin()
            .read_line(&mut line)
            .is_ok_and(|read| read > 0)
        {
            let command = line.trim();
            let reply = settings_command(&console_settings, command).unwrap_or_else(|| {
                console_command(&approver, &console_board, &console_shutdown, command)
            });
            eprintln!("{}", reply.1);
            if matches!(command, "quit" | "exit") {
                break;
            }
            line.clear();
        }
    });
    // The same commands from `lunet-host approve/reject/stop` when no console is attached.
    let serving = Arc::new(AtomicBool::new(true));
    let control_thread = {
        let (state, serving, state_dir, board, settings) = (
            state.clone(),
            serving.clone(),
            options.state_dir.clone(),
            board.clone(),
            options.settings.clone(),
        );
        std::thread::spawn(move || {
            control::serve_requests(
                state_dir,
                || serving.load(Ordering::SeqCst),
                |command| {
                    let (ok, message) = settings_command(&settings, command)
                        .unwrap_or_else(|| console_command(&state, &board, &shutdown, command));
                    format!("{}\n{message}", if ok { "ok" } else { "error" })
                },
            )
        })
    };

    let mut report = ServeReport {
        address: address.to_string(),
        host_fingerprint,
        mode: (mode.width, mode.height, mode.fps, mode.bitrate_bps),
        sessions: Vec::new(),
    };
    let host = SessionHost {
        options,
        state: &state,
        board: &board,
        display: target_display_device,
        gamepad_available,
    };
    let mut generation = 0u64;
    loop {
        let session = tokio::select! {
            biased;
            _ = stopped.changed() => break,
            session = listener.accept() => match session { Some(session) => Arc::new(session), None => break },
        };
        if let Err(error) = state.register_session(&session) {
            eprintln!("lunet-host: {error}");
            session.close(b"receiver-trust-revoked");
            continue;
        }
        generation += 1;
        let Some(activity) = state.activity_for(session.peer_fingerprint()) else {
            session.close(b"no-activity");
            continue;
        };
        eprintln!(
            "lunet-host: session from {} ({})",
            session.remote_address(),
            session.peer_fingerprint()
        );
        let result = run_session(
            &host,
            session,
            activity,
            generation,
            &mut input_log,
            stopped.clone(),
        )
        .await;
        eprintln!(
            "lunet-host: session ended: {}; video sent {}, audio sent {}, input actions {}",
            result.close_outcome,
            result.video_sent,
            result.audio_sent,
            result.input.injected_actions
        );
        if let Some(path) = &options.report {
            report.sessions.push(result);
            write_json(path, &report);
        }
        if options.exit_after_session || *stopped.borrow() {
            break;
        }
    }
    listener.close(b"host-exit");
    signal_task.abort();
    runtime_task.abort();
    ui_task.abort();
    if let Some(task) = discovery_task {
        task.abort();
    }
    // Let an in-flight reply finish before the published files and messages are removed.
    serving.store(false, Ordering::SeqCst);
    let _ = control_thread.join();
    control::unpublish(&options.state_dir);
    Ok(())
}

/// Rewrites `runtime.json` whenever the live warnings or encoder change (not on every
/// statistics sample), so `lunet-host status` reports them without asking the host.
fn spawn_runtime_publisher(
    state_dir: std::path::PathBuf,
    board: &StatusBoard,
) -> tokio::task::JoinHandle<()> {
    let mut updates = board.subscribe();
    tokio::spawn(async move {
        let mut published = None;
        loop {
            let facts = updates.borrow_and_update().runtime_facts();
            if published.as_ref() != Some(&facts) {
                control::publish_runtime(&state_dir, &facts);
                published = Some(facts);
            }
            if updates.changed().await.is_err() {
                break;
            }
        }
    })
}

/// Text written to `pairing.txt` for an operator without the host console.
fn pairing_text(uri: &str, tray: bool) -> String {
    let qr = pairing_qr::render(uri).unwrap_or_else(|error| format!("（无法生成二维码：{error}）"));
    let approve = if tray {
        "手机显示核验码后，点击通知或托盘里的 Lunet 图标核对核验码，批准或拒绝；\n\
         也可以与主机日志中的核验码比对后，在本机运行："
    } else {
        "手机显示核验码后，与主机日志中的核验码比对，然后在本机运行："
    };
    format!(
        "Lunet 主机配对信息\n\n配对串：{uri}\n\n\
         在 Lunet「串流 > 添加设备」中粘贴配对串、扫描下方二维码，或在同一局域网内直接查找本机。\n\
         {approve}\n\
         lunet-host approve --code 完整核验码\n\n\
         核验码不一致或不认识这台手机时，运行下面的命令拒绝仍在等待的请求：\n\
         lunet-host reject --code 完整核验码\n\
         拒绝只对仍在等待的请求生效，已经批准的授权不会被撤回；\n\
         要移除已信任的手机，请运行 lunet-host revoke --fingerprint sha256:完整指纹\n\n{qr}\n"
    )
}

fn key_frame_reply(result: Result<usize, String>) -> (bool, String) {
    match result {
        Ok(0) => (
            false,
            "lunet-host: no live session to ask for a key frame".to_owned(),
        ),
        Ok(count) => (
            true,
            format!("lunet-host: key frame requested from {count} session(s)"),
        ),
        Err(error) => (false, format!("lunet-host: keyframe failed: {error}")),
    }
}

/// One host console command; returns whether it succeeded and the operator-facing reply.
fn console_command(
    state: &HostState,
    board: &StatusBoard,
    shutdown: &watch::Sender<bool>,
    command: &str,
) -> (bool, String) {
    match command {
        "quit-if-idle" => {
            if !board.snapshot().sessions.is_empty() {
                return (false, "请先结束当前串流".to_owned());
            }
            if let Err(error) = state.stop_for_update_if_idle() {
                return (false, error);
            }
            shutdown.send_replace(true);
            (true, "lunet-host: stopping for update".to_owned())
        }
        "quit" | "exit" => {
            let _ = shutdown.send(true);
            (true, "lunet-host: stopping".to_owned())
        }
        "stats" => status_reply(board),
        "keyframe" => key_frame_reply(state.request_key_frame(None)),
        command if command.starts_with("keyframe ") => {
            key_frame_reply(state.request_key_frame(Some(command[9..].trim())))
        }
        // Ends the live session only; the receiver stays trusted and may reconnect.
        command if command.starts_with("disconnect ") => {
            match state.disconnect(command[11..].trim()) {
                Ok(true) => (
                    true,
                    "lunet-host: receiver disconnected; it stays trusted".to_owned(),
                ),
                Ok(false) => (
                    false,
                    "lunet-host: that receiver has no live session".to_owned(),
                ),
                Err(error) => (false, format!("lunet-host: disconnect failed: {error}")),
            }
        }
        // Paged for the control channel, whose replies are capped (`control::respond`).
        command if command.starts_with("clients page ") => {
            clients_page_reply(&command[13..], || state.client_views())
        }
        "clients" => clients_reply(state.client_views()),
        command if command.starts_with("revoke ") => match state.revoke(command[7..].trim()) {
            Ok(removed) => (true, format!("lunet-host: receiver revoked: {removed}")),
            Err(error) => (false, format!("lunet-host: revoke failed: {error}")),
        },
        // Same decision as the tray's reject: only waiting requests, never an approved one.
        command if command.starts_with("reject ") => {
            let rejected = state.reject(&command[7..]);
            (
                rejected > 0,
                format!("lunet-host: rejected {rejected} waiting pairing(s)"),
            )
        }
        // The host window only ever sends the request id, never the confirmation code.
        command if command.starts_with("approve-request ") => {
            let approved = state.approve_request(command[16..].trim());
            (
                approved > 0,
                format!("lunet-host: approved {approved} pending pairing(s)"),
            )
        }
        command if command.starts_with("reject-request ") => {
            let rejected = state.reject_request(command[15..].trim());
            (
                rejected > 0,
                format!("lunet-host: rejected {rejected} waiting pairing(s)"),
            )
        }
        _ => {
            let approved = state.approve(command.strip_prefix("approve ").unwrap_or(command));
            (
                approved > 0,
                format!("lunet-host: approved {approved} pending pairing(s)"),
            )
        }
    }
}

/// Resources selected once at startup and shared across successive receiver sessions.
struct SessionHost<'a> {
    options: &'a ServeOptions,
    state: &'a HostState,
    board: &'a StatusBoard,
    display: Option<String>,
    gamepad_available: bool,
}

async fn run_session(
    host: &SessionHost<'_>,
    session: Arc<DirectHostSession>,
    activity: Activity,
    generation: u64,
    input_log: &mut InputLog,
    mut shutdown: watch::Receiver<bool>,
) -> SessionReport {
    let options = host.options;
    let board = host.board;
    let started = Instant::now();
    // `NextSession` settings are sampled once per session (CLI still wins).
    let session_cfg = options.settings.begin_session_config();
    let auto_encoder = session_cfg.encoder == "auto";
    let session_render_silence = session_cfg.render_silence;
    let session_clipboard = session_cfg.clipboard;
    let session_match_client_mode = session_cfg.match_client_mode;
    let mode = activity.video_mode;
    let session_hdr = session_cfg.hdr || mode.media_profile.is_hdr();

    let quality =
        EncoderQuality::parse(&session_cfg.encoder_quality).expect("validated encoder quality");

    // Restore the original desktop mode when the session ends, including early returns.
    let _display_mode_guard =
        if session_match_client_mode && let Some(device) = host.display.clone() {
            let req_w = mode.width;
            let req_h = mode.height;
            let req_fps = mode.fps;
            tokio::task::spawn_blocking(move || {
                let displays = list_displays();
                let chosen = displays.iter().find(|d| d.device_name == device)?;
                let best = pick_best_mode(&chosen.modes, req_w, req_h, req_fps)?;
                match DisplayModeGuard::apply(&device, &best) {
                    Ok(guard) => {
                        eprintln!(
                            "lunet-host: matched display {device} to {}x{}@{}Hz",
                            best.width, best.height, best.refresh_hz
                        );
                        Some(guard)
                    }
                    Err(error) => {
                        eprintln!("lunet-host: display mode match skipped: {error}");
                        None
                    }
                }
            })
            .await
            .ok()
            .flatten()
        } else {
            None
        };

    let logged_before = input_log.written();
    let fec_parity_percent = options.media_fec.map(MediaFecConfig::parity_percent);
    let audio_duration = session_audio_duration(session.negotiation(), options.opus_frame_duration);
    let nominal_audio_bps = if options.audio {
        audio_media_bps(audio_duration, options.media_fec.is_some())
    } else {
        0
    };
    let bitrate_ceiling = video_ceiling(
        session_ceiling(
            activity.bitrate_bps,
            session.subscription().download_limit_bps,
        ),
        nominal_audio_bps,
        fec_parity_percent,
    );
    let mut report = SessionReport {
        peer_fingerprint: session.peer_fingerprint().to_owned(),
        remote_address: session.remote_address().to_string(),
        activity_id: activity.activity_id.clone(),
        input_generation: generation,
        encoded_size: (mode.width, mode.height),
        nominal_audio_bps,
        bitrate_ceiling_bps: bitrate_ceiling,
        fec_parity_percent,
        ..SessionReport::default()
    };
    let (rumble_tx, mut rumble_rx) = mpsc::channel::<lunet_stream_transport::GamepadRumble>(32);
    let gamepad = if host.gamepad_available {
        match tokio::task::spawn_blocking(move || GamepadSession::open_with_rumble(Some(rumble_tx)))
            .await
        {
            Ok(Ok(session)) => {
                report.gamepad_backend = Some("ViGEmBus (compatibility)".to_owned());
                Some(session)
            }
            result => {
                report.gamepad_error = Some(format!("Create session gamepad: {result:?}"));
                None
            }
        }
    } else {
        None
    };
    // Mode matching may move neighbouring screens as well as resize the capture output.
    let pointer = pointer_target(host.display.as_deref());
    if pointer.is_none() {
        report.input.last_error = Some("Cannot locate the captured display for mouse input".into());
    }
    let grant = SofaInputPermissionSnapshot {
        generation,
        allow_gamepad: gamepad.is_some(),
        allow_keyboard_mouse: true,
        allow_keyboard: true,
        allow_mouse: pointer.is_some(),
        allow_clipboard: session_clipboard,
    };
    if let Err(error) = session.set_input_permissions(grant) {
        report.close_outcome = format!("input grant failed: {error}");
        session.close(b"host-error");
        return report;
    }

    let stop = Arc::new(AtomicBool::new(false));
    let force_key = Arc::new(AtomicBool::new(false));
    // `lunet-host keyframe` sets the same flag as a receiver's key-frame request.
    host.state
        .attach_key_frame_trigger(session.peer_fingerprint(), &force_key);
    let live_video = Arc::new(LiveVideoCounters::default());
    let (_live_control, changes) = host.state.attach_video(
        activity.video_session_id,
        session_cfg,
        session.subscription().download_limit_bps,
    );
    let rate = Arc::new(Mutex::new(VideoRate::new(
        mode,
        bitrate_ceiling,
        nominal_audio_bps,
        fec_parity_percent,
        network_sample(&session, 0),
        session
            .negotiation()
            .allows(DirectCapabilities::PLAYBACK_RECEIVE_REPORT)
            .then_some(activity.video_session_id),
    )));
    let shared = Arc::new(Mutex::new((None::<EncoderInfo>, None::<CaptureInfo>)));
    let audio_deadline = Duration::from_micros((audio_duration.duration_us() * 3).max(30_000));
    let audio_capacity =
        audio_deadline.as_micros() as usize / audio_duration.duration_us() as usize;
    let (video_tx, mut video_rx) = mpsc::channel::<QueuedFrame>(4);
    let (audio_tx, mut audio_rx) = mpsc::channel::<QueuedFrame>(audio_capacity);

    let video_thread = {
        let (stop, force_key, shared, live_video) = (
            stop.clone(),
            force_key.clone(),
            shared.clone(),
            live_video.clone(),
        );
        let rate = rate.clone();
        let config = {
            let current = rate.lock().expect("video rate lock");
            current.stream_config(mode, current.controller.target(), quality)
        };
        let path = activity.encoder_path;
        let session_id = activity.video_session_id;
        let capture_device = host.display.clone();
        let prefer_hdr_capture = session_hdr;
        std::thread::spawn(move || {
            prepare_stream_thread();
            let mut stats = VideoStats::default();
            let worker = video::VideoWorker {
                session_id,
                session_started: started,
                stop: &stop,
                force_key: &force_key,
                rate: &rate,
                changes,
                shared: &shared,
                sender: &video_tx,
                stats: &mut stats,
                live: &live_video,
            };
            if let Err(error) =
                worker.run(config, path, capture_device.as_deref(), prefer_hdr_capture)
            {
                eprintln!("lunet-host: video stopped: {error}");
                stats.error = Some(error);
            }
            stats
        })
    };
    let silence_thread = (options.audio && session_render_silence).then(|| {
        let stop = stop.clone();
        std::thread::spawn(move || -> Result<u64, String> {
            let _media_runtime = startup_thread()?;
            render_silence(stop)
        })
    });
    let audio_thread = options.audio.then(|| {
        let stop = stop.clone();
        let session_id = activity.audio_session_id;
        std::thread::spawn(move || -> Result<AudioStats, String> {
            prepare_stream_thread();
            let _media_runtime = startup_thread()?;
            let mut dropped = 0;
            let mut stats = run_loopback_opus_with_frame_duration(
                OPUS_BITRATE_BPS,
                audio_duration,
                audio_capacity,
                started,
                stop,
                |packet| {
                    let payload = encode_opus_audio_payload(&packet)
                        .map_err(|error| format!("encode Opus envelope: {error:?}"))?;
                    let frame = MediaFrameDatagram {
                        channel: SofaChannel::Audio,
                        key_frame: None,
                        session_id,
                        sequence: packet.timing.sequence,
                        frame_id: packet.timing.sequence as u32,
                        payload,
                    };
                    match frame_try_send(&audio_tx, frame) {
                        Ok(()) => Ok(true),
                        Err(false) => {
                            dropped += 1;
                            Ok(true)
                        }
                        Err(true) => Ok(false),
                    }
                },
            )?;
            stats.queue_full_dropped = dropped;
            Ok(stats)
        })
    });

    let video_sent = Arc::new(AtomicU64::new(0));
    let video_abandoned = Arc::new(AtomicU64::new(0));
    let mut video_sender = {
        let rate = rate.clone();
        let force_key = force_key.clone();
        let (session, sent, abandoned) =
            (session.clone(), video_sent.clone(), video_abandoned.clone());
        tokio::spawn(async move {
            let mut waiting_for_key = false;
            while let Some(queued) = video_rx.recv().await {
                let key = queued.frame.key_frame == Some(true);
                if waiting_for_key && !key {
                    abandoned.fetch_add(1, Ordering::Relaxed);
                    // An oversized delta can already be waiting behind the
                    // failed reference. Release its producer to encode the IDR.
                    queued.complete();
                    continue;
                }
                let (frame_period, send_bps) = {
                    let mut current = rate.lock().expect("video rate lock");
                    if !key {
                        current.controller.observe_delta(queued.frame.payload.len());
                    }
                    (current.period(), current.controller.target())
                };
                let budget = if queued.fallback_complete.is_some() {
                    large_video_budget(
                        queued.frame.payload.len(),
                        send_bps,
                        session.transport_stats().path.rtt,
                        waiting_for_key,
                    )
                } else {
                    video_send_budget(frame_period, key)
                };
                let finish =
                    if fec_parity_percent.is_some() && !key && queued.fallback_complete.is_none() {
                        frame_period
                    } else {
                        Duration::ZERO
                    };
                match queued.send(&session, budget, finish).await {
                    Ok(true) => {
                        waiting_for_key = false;
                        sent.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(false) => {
                        // A lost reference invalidates queued deltas. Request one fresh IDR
                        // immediately, even if the receiver never saw any part of this frame.
                        waiting_for_key = true;
                        force_key.store(true, Ordering::Relaxed);
                        abandoned.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(error) => return Err(error),
                }
                queued.complete();
            }
            Ok(())
        })
    };
    let audio_sent = Arc::new(AtomicU64::new(0));
    let audio_abandoned = Arc::new(AtomicU64::new(0));
    let audio_sender = {
        let (session, sent, abandoned) =
            (session.clone(), audio_sent.clone(), audio_abandoned.clone());
        tokio::spawn(async move {
            while let Some(queued) = audio_rx.recv().await {
                match queued.send(&session, audio_deadline, Duration::ZERO).await {
                    Ok(true) => sent.fetch_add(1, Ordering::Relaxed),
                    Ok(false) => abandoned.fetch_add(1, Ordering::Relaxed),
                    Err(error) => return Err(error),
                };
            }
            Ok(())
        })
    };

    let mut input = SessionInput {
        grant,
        pointer,
        display: host.display.as_deref(),
        capture_generation: 0,
        held: HeldInputs::default(),
        gamepad,
        started,
    };
    let mut network_tick = tokio::time::interval(Duration::from_secs(1));
    network_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    network_tick.tick().await;
    let peer = session.peer_fingerprint().to_owned();
    let remote = session.remote_address().to_string();
    let device_name = host.state.client_name(&peer);
    let counters_now = |key_frame_requests: u64, current: &VideoRate| {
        live_counters(
            &session,
            &live_video,
            LiveTotals {
                started,
                target_bitrate_bps: u64::from(current.controller.target()),
                ceiling_bps: u64::from(current.controller.ceiling()),
                frames_sent: video_sent.load(Ordering::Relaxed),
                frames_abandoned: video_abandoned.load(Ordering::Relaxed),
                key_frame_requests,
            },
        )
    };
    let mut previous_counters = counters_now(0, &rate.lock().expect("video rate lock"));
    let mut measured_generation = 1;
    let mut measured = host_status::MeasuredWindow::default();
    measured.push(&previous_counters);
    // Sent right away and again whenever the set changes; a no-op without HOST_WARNINGS.
    let gamepad_open_failed = host.gamepad_available && input.gamepad.is_none();
    let mut sent_warnings = session_warning_codes(board, gamepad_open_failed);
    let _ = session.send_host_warnings(sent_warnings.clone());
    let closed = session.wait_closed_outcome();
    tokio::pin!(closed);
    let outcome = loop {
        tokio::select! {
            biased;
            _ = shutdown.changed() => break "host stopped".to_owned(),
            outcome = &mut closed => break outcome.to_string(),
            result = &mut video_sender => break match result {
                Ok(Ok(())) => "video producer stopped".to_owned(),
                Ok(Err(error)) => format!("video send failed: {error}"),
                Err(error) => format!("video sender failed: {error}"),
            },
            Some(rumble) = rumble_rx.recv() => {
                let _ = session.send_gamepad_rumble(rumble);
            }
            _ = network_tick.tick() => {
                let sample = network_sample(&session, video_abandoned.load(Ordering::Relaxed));
                report.network_samples += 1;
                report.network_rtt_us = sample.rtt.as_micros() as u64;
                report.network_lost_packets = sample.lost_packets;
                let (counters, mode, reason, current_generation) = {
                    let mut current = rate.lock().expect("video rate lock");
                    if current.adapting {
                        current.controller.observe(sample, session.take_playback_report(), Instant::now());
                    }
                    let reason = if current.adapting {
                        current.controller.reduction_reason()
                    } else {
                        Some("encoder-rejected")
                    };
                    (counters_now(report.key_frame_requests, &current), current.mode, reason, current.generation)
                };
                if measured_generation != current_generation {
                    // Never label the previous mode's 5 s window with the new resolution.
                    measured = host_status::MeasuredWindow::default();
                    measured_generation = current_generation;
                }
                measured.push(&counters);
                let mut live = host_status::sample(
                    &peer,
                    &remote,
                    fec_parity_percent,
                    &previous_counters,
                    &counters,
                )
                .with_receiver_fec(session.negotiation(), session.fec_receive_report())
                .with_device_name(device_name.clone())
                .with_video(mode.width, mode.height, mode.fps, Some(mode.codec.label()))
                .with_measured(&measured);
                live.bitrate_reduction_reason = reason.map(str::to_owned);
                // Once a second, only with HOST_LIVE_STATS agreed (otherwise `Ok(false)`).
                let _ = session.send_host_live_stats(host_live_stats(&live));
                board.publish_session(live);
                let warnings = session_warning_codes(board, gamepad_open_failed);
                if warnings != sent_warnings {
                    let _ = session.send_host_warnings(warnings.clone());
                    sent_warnings = warnings;
                }
                previous_counters = counters;
                // The hardware transform can be replaced after a mid-session GPU failure.
                if let Some(encoder) = shared.lock().ok().and_then(|guard| guard.0.clone())
                    && board.set_encoder(EncoderStatus {
                        name: encoder.name.clone(),
                        hardware: encoder.hardware,
                    })
                    && !encoder.hardware && auto_encoder
                {
                    board.warn(HostIssue::new(
                        HostErrorCode::EncoderFallback,
                        format!("--encoder auto 使用了软件编码器 {}", encoder.name),
                    ));
                }
            }
            event = session.next_event() => match event {
                None => break "event stream ended".to_owned(),
                Some(DirectHostEvent::Input { datagram, delivery }) => {
                    input.handle(
                        &datagram,
                        delivery,
                        live_video.capture_generation.load(Ordering::Relaxed),
                        &mut report.input,
                        input_log,
                    );
                }
                Some(DirectHostEvent::KeyFrameRequest(request)) => {
                    if request.video_session_id == activity.video_session_id {
                        report.key_frame_requests += 1;
                        force_key.store(true, Ordering::Relaxed);
                    }
                }
                Some(DirectHostEvent::ClipboardRead(reply)) => {
                    if !session_clipboard {
                        report.clipboard_rejected += 1;
                        let _ =
                            reply.send(Err("clipboard sharing is disabled on this host".to_owned()));
                    } else {
                        let res = tokio::task::spawn_blocking(|| {
                            clipboard::read_text(lunet_stream_transport::direct_wire::MAX_CLIPBOARD_BYTES)
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("clipboard worker failed: {e}")));
                        if res.is_ok() {
                            report.clipboard_reads += 1;
                        }
                        let _ = reply.send(res);
                    }
                }
                Some(DirectHostEvent::ClipboardWrite(text, reply)) => {
                    if !session_clipboard {
                        report.clipboard_rejected += 1;
                        let _ =
                            reply.send(Err("clipboard sharing is disabled on this host".to_owned()));
                    } else {
                        let res = tokio::task::spawn_blocking(move || {
                            clipboard::write_text(
                                &text,
                                lunet_stream_transport::direct_wire::MAX_CLIPBOARD_BYTES,
                            )
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("clipboard worker failed: {e}")));
                        if res.is_ok() {
                            report.clipboard_writes += 1;
                        }
                        let _ = reply.send(res);
                    }
                }
            }
        }
    };
    board.end_session(&peer);
    stop.store(true, Ordering::Relaxed);
    input.release(&mut report);
    session.close(b"session-end");
    video_sender.abort();
    audio_sender.abort();
    match audio_sender.await {
        Ok(Err(error)) => report.audio_error = Some(format!("audio send failed: {error}")),
        Err(error) if !error.is_cancelled() => {
            report.audio_error = Some(format!("audio sender failed: {error}"));
        }
        _ => {}
    }
    report.video = match tokio::task::spawn_blocking(move || video_thread.join()).await {
        Ok(Ok(stats)) => stats,
        _ => VideoStats {
            error: Some("video thread panicked".to_owned()),
            ..VideoStats::default()
        },
    };
    if let Some(thread) = audio_thread {
        match tokio::task::spawn_blocking(move || thread.join()).await {
            Ok(Ok(Ok(stats))) => report.audio = Some(stats),
            Ok(Ok(Err(error))) => report.audio_error = Some(error),
            _ => report.audio_error = Some("audio thread panicked".to_owned()),
        }
    }
    if let Some(thread) = silence_thread {
        match tokio::task::spawn_blocking(move || thread.join()).await {
            Ok(Ok(Ok(frames))) => report.silence_rendered_frames = Some(frames),
            Ok(Ok(Err(error))) => {
                report
                    .audio_error
                    .get_or_insert(format!("silence render: {error}"));
            }
            _ => {}
        }
    }
    if let Ok(guard) = shared.lock() {
        report.encoder = guard.0.clone();
        report.capture = guard.1.clone();
    }
    if let Ok(current) = rate.lock() {
        report.encoded_size = (current.mode.width, current.mode.height);
        report.bitrate_ceiling_bps = current.controller.ceiling();
    }
    report.video_sent = video_sent.load(Ordering::Relaxed);
    report.video_abandoned = video_abandoned.load(Ordering::Relaxed);
    report.audio_sent = audio_sent.load(Ordering::Relaxed);
    report.audio_abandoned = audio_abandoned.load(Ordering::Relaxed);
    report.media_send = session.media_send_stats();
    report.close_outcome = outcome;
    report.duration_ms = started.elapsed().as_millis() as u64;
    report.input.logged_events = input_log.written() - logged_before;
    report
}

fn network_sample(session: &DirectHostSession, abandoned_frames: u64) -> NetworkSample {
    let path = session.transport_stats().path;
    NetworkSample {
        sent_packets: path.sent_packets,
        lost_packets: path.lost_packets,
        congestion_events: path.congestion_events,
        rtt: path.rtt,
        min_rtt: path.min_rtt,
        abandoned_frames,
        fec_receive: session.timed_fec_receive_report(),
    }
}

/// Video-thread counters the 1 s network tick samples for live statistics.
#[derive(Default)]
struct LiveVideoCounters {
    /// A DXGI duplication reset can signal a new desktop layout.
    capture_generation: AtomicU64,
    encode_calls: AtomicU64,
    encode_us_total: AtomicU64,
    encoded_frames: AtomicU64,
    encoded_bytes: AtomicU64,
    applied_bitrate_bps: AtomicU64,
    queue_dropped: AtomicU64,
    /// Delta frames discarded while waiting for a key frame.
    discarded_before_key: AtomicU64,
    /// Frame-clock ticks without an encode: fell behind, or no desktop frame yet.
    skipped_ticks: AtomicU64,
}

/// Session-side values for one live sample.
struct LiveTotals {
    started: Instant,
    target_bitrate_bps: u64,
    ceiling_bps: u64,
    frames_sent: u64,
    frames_abandoned: u64,
    key_frame_requests: u64,
}

/// Cumulative QUIC path statistics plus encoder and sender counters at this instant.
fn live_counters(
    session: &DirectHostSession,
    video: &LiveVideoCounters,
    totals: LiveTotals,
) -> LiveCounters {
    let transport = session.transport_stats();
    let media = session.media_send_stats();
    LiveCounters {
        at_ms: totals.started.elapsed().as_millis() as u64,
        udp_tx_bytes: transport.udp_tx.bytes,
        sent_packets: transport.path.sent_packets,
        lost_packets: transport.path.lost_packets,
        congestion_events: transport.path.congestion_events,
        rtt_us: transport.path.rtt.as_micros() as u64,
        min_rtt_us: transport.path.min_rtt.as_micros() as u64,
        target_bitrate_bps: totals.target_bitrate_bps,
        applied_bitrate_bps: video.applied_bitrate_bps.load(Ordering::Relaxed),
        ceiling_bps: totals.ceiling_bps,
        encoded_bytes: video.encoded_bytes.load(Ordering::Relaxed),
        encoded_frames: video.encoded_frames.load(Ordering::Relaxed),
        encode_calls: video.encode_calls.load(Ordering::Relaxed),
        encode_us_total: video.encode_us_total.load(Ordering::Relaxed),
        frames_sent: totals.frames_sent,
        frames_abandoned: totals.frames_abandoned,
        queue_dropped: video.queue_dropped.load(Ordering::Relaxed),
        key_frame_requests: totals.key_frame_requests,
        fec_frames: media.fec_frames,
        fec_fallbacks: media.fec_fallbacks,
        discarded_before_key: video.discarded_before_key.load(Ordering::Relaxed),
        skipped_ticks: video.skipped_ticks.load(Ordering::Relaxed),
    }
}

/// One permission grant owns the held inputs and virtual devices released at disconnect.
struct SessionInput<'a> {
    grant: SofaInputPermissionSnapshot,
    pointer: Option<PointerTarget>,
    display: Option<&'a str>,
    capture_generation: u64,
    held: HeldInputs,
    gamepad: Option<GamepadSession>,
    started: Instant,
}

impl SessionInput<'_> {
    fn handle(
        &mut self,
        datagram: &InputDatagram,
        delivery: InputDeliveryMode,
        capture_generation: u64,
        stats: &mut InputStats,
        log: &mut InputLog,
    ) {
        match delivery {
            InputDeliveryMode::ReliableOrderedStream => stats.reliable += 1,
            InputDeliveryMode::UnreliableSequencedDatagram => stats.datagram += 1,
        }
        // Desktop duplication can restart on a different monitor layout.
        if self.capture_generation != capture_generation {
            self.pointer = pointer_target(self.display);
            self.capture_generation = capture_generation;
        }
        let (kind, decoded) =
            actions_for_payload(&datagram.payload, datagram.session_id, self.grant);
        let outcome = match decoded {
            Ok(actions) => {
                let mut outcome = InputLogOutcome::Injected;
                for action in actions {
                    let result = match &action {
                        InjectAction::Gamepad(event) => self
                            .gamepad
                            .as_mut()
                            .ok_or_else(|| "No session gamepad owner".to_owned())
                            .and_then(|gamepad| gamepad.apply(event)),
                        _ => inject(&action, self.pointer),
                    };
                    match result {
                        Ok(packets) => {
                            self.held.observe(&action);
                            stats.injected_actions += 1;
                            stats.injected_packets += packets as u64;
                        }
                        Err(error) => {
                            stats.inject_failures += 1;
                            stats.last_error = Some(error);
                            outcome = InputLogOutcome::InjectFailed;
                        }
                    }
                }
                outcome
            }
            Err(rejection) => {
                let outcome = InputLogOutcome::from(&rejection);
                match &rejection {
                    InputRejection::Stale | InputRejection::NotForHost => stats.rejected_stale += 1,
                    InputRejection::NotPermitted(_) => stats.rejected_permission += 1,
                    InputRejection::Unsupported(_) => stats.rejected_unsupported += 1,
                    InputRejection::Malformed(_) => stats.rejected_malformed += 1,
                }
                stats.last_error = Some(format!("{rejection:?}"));
                outcome
            }
        };
        let event = InputLogEvent {
            wire_sequence: datagram.sequence,
            generation: datagram.session_id,
            kind,
            delivery: delivery.into(),
            outcome,
        };
        if let Err(error) = log.record(self.started, event) {
            eprintln!("lunet-host: {error}");
            stats.log_error = Some(error);
        }
    }

    fn release(mut self, report: &mut SessionReport) {
        for action in self.held.release_all() {
            match inject(&action, self.pointer) {
                Ok(_) => report.held_released += 1,
                Err(error) => {
                    report.input.inject_failures += 1;
                    report.input.last_error = Some(format!("Release held input: {error}"));
                }
            }
        }
        if let Some(gamepad) = &mut self.gamepad {
            match gamepad.release_all() {
                Ok(count) => report.gamepads_released = count,
                Err(error) => report.gamepad_error = Some(error),
            }
        }
    }
}

fn session_audio_duration(
    negotiation: DirectNegotiation,
    requested: OpusFrameDuration,
) -> OpusFrameDuration {
    if negotiation.allows(DirectCapabilities::OPUS_SHORT_FRAMES) {
        requested
    } else {
        DEFAULT_OPUS_FRAME_DURATION
    }
}

fn video_send_budget(period: Duration, key: bool) -> Duration {
    if key {
        // Large IDRs can fall back to an acknowledged stream, even at high refresh rates.
        (period * 4).clamp(Duration::from_millis(100), Duration::from_millis(150))
    } else {
        (period * 2).clamp(Duration::from_millis(16), Duration::from_millis(80))
    }
}

/// A 300 KiB key frame already takes about 246 ms on a 10 Mbit/s path before ACK.
/// Keep recovery bounded while allowing the reliable stream to finish at that rate.
fn large_video_budget(bytes: usize, bitrate_bps: u32, rtt: Duration, recovering: bool) -> Duration {
    let transfer_us = (bytes as u64).saturating_mul(8_000_000) / u64::from(bitrate_bps.max(1));
    // A large stream is now released in ACK-sized batches. Leave room for
    // both serialization and acknowledgement, especially at high bitrates.
    let normal = Duration::from_micros(transfer_us.saturating_mul(2))
        .saturating_add(rtt.saturating_mul(2))
        .max(Duration::from_millis(100));
    // Once a reference was lost, cancelling the only usable replacement at
    // the same deadline can keep restarting a much larger transfer. Give
    // that IDR another transmission window. Never extend the hard ceiling.
    let budget = if recovering {
        normal.saturating_mul(2)
    } else {
        normal
    };
    budget.min(Duration::from_millis(500))
}

struct QueuedFrame {
    frame: MediaFrameDatagram,
    queued_at: Instant,
    fallback_complete: Option<tokio::sync::oneshot::Sender<()>>,
}

/// Only a fresh delta may use one extra display period for its shards.
/// Cancelling a partially sent reference also discards its queued dependents.
/// Keep the original admission cutoff and never extend a slow mode past it.
fn remaining_send_time(budget: Duration, queued: Duration, finish: Duration) -> Duration {
    let remaining = budget.saturating_sub(queued);
    if remaining.is_zero() {
        return Duration::ZERO;
    }
    let finish_limit = (finish * 3).min(Duration::from_millis(50));
    remaining + finish_limit.saturating_sub(budget).min(finish)
}

impl QueuedFrame {
    fn complete(self) {
        if let Some(complete) = self.fallback_complete {
            let _ = complete.send(());
        }
    }

    async fn send(
        &self,
        session: &DirectHostSession,
        budget: Duration,
        finish: Duration,
    ) -> Result<bool, lunet_stream_transport::TransportError> {
        let remaining = remaining_send_time(budget, self.queued_at.elapsed(), finish);
        if remaining.is_zero() {
            return Ok(false);
        }
        session.send_media_frame(&self.frame, remaining).await
    }
}

/// `Err(true)` when the receiver side is gone, `Err(false)` when the queue is full.
fn frame_try_send(
    sender: &mpsc::Sender<QueuedFrame>,
    frame: MediaFrameDatagram,
) -> Result<(), bool> {
    // Fallback depends on size, not the key bit. A large desktop change can
    // exceed FEC on a delta too. Subsequent frames would expire behind its ACK.
    // Only the dedicated capture thread waits. Dropping the sender also wakes it.
    let barrier = (frame.channel == SofaChannel::Video
        && frame.payload.len() > MAX_FEC_FRAME_BYTES)
        .then(tokio::sync::oneshot::channel);
    let (fallback_complete, wait) = barrier.unzip();
    match sender.try_send(QueuedFrame {
        frame,
        queued_at: Instant::now(),
        fallback_complete,
    }) {
        Ok(()) => {
            if let Some(wait) = wait {
                wait.blocking_recv().map_err(|_| true)?;
            }
            Ok(())
        }
        Err(mpsc::error::TrySendError::Full(_)) => Err(false),
        Err(mpsc::error::TrySendError::Closed(_)) => Err(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{host_entry, state_store};
    use lunet_stream_protocol::{
        PairingOperation,
        nearby_session::{
            NearbyPairingConfirmation, NearbyPairingRequest, NearbyPairingResponse,
            NearbyPairingStatus,
        },
    };
    use lunet_stream_transport::{PairingPeerContext, PairingRequestHandler};
    use std::net::Ipv4Addr;

    const MODE: HostVideoMode = HostVideoMode {
        desktop: (1280, 720),
        width: 1280,
        height: 720,
        fps: 60,
        bitrate_bps: 8_000_000,
    };

    #[test]
    fn input_counts_delivery_and_rejections_without_holding_rejected_events() {
        let mut input = SessionInput {
            grant: SofaInputPermissionSnapshot {
                generation: 2,
                ..SofaInputPermissionSnapshot::PENDING
            },
            display: None,
            pointer: None,
            capture_generation: 0,
            held: HeldInputs::default(),
            gamepad: None,
            started: Instant::now(),
        };
        let mut report = SessionReport::default();
        let mut log = InputLog::disabled();
        for (session_id, delivery) in [
            (1, InputDeliveryMode::UnreliableSequencedDatagram),
            (2, InputDeliveryMode::ReliableOrderedStream),
        ] {
            let packet = InputDatagram {
                session_id,
                sequence: 1,
                payload: Vec::new(),
            };
            input.handle(&packet, delivery, 0, &mut report.input, &mut log);
        }
        input.release(&mut report);
        assert_eq!(report.input.datagram, 1);
        assert_eq!(report.input.reliable, 1);
        assert_eq!(report.input.rejected_stale, 1);
        assert_eq!(report.input.rejected_malformed, 1);
        assert_eq!(report.input.injected_actions, 0);
        assert_eq!(report.held_released, 0);
    }

    #[test]
    fn worker_priority_is_set_once_and_respects_later_changes() {
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
            THREAD_PRIORITY_NORMAL,
        };
        std::thread::spawn(|| {
            // SAFETY: the test changes only the disposable thread running it.
            unsafe {
                let thread = GetCurrentThread();
                prepare_stream_thread();
                assert_eq!(GetThreadPriority(thread), THREAD_PRIORITY_ABOVE_NORMAL.0);
                SetThreadPriority(thread, THREAD_PRIORITY_NORMAL).unwrap();
                prepare_stream_thread();
                assert_eq!(GetThreadPriority(thread), THREAD_PRIORITY_NORMAL.0);
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn short_opus_requires_a_mutually_negotiated_capability() {
        use lunet_stream_transport::direct_wire::DIRECT_PROTOCOL_V2;
        let current = DirectNegotiation {
            protocol_version: DIRECT_PROTOCOL_V2,
            capabilities: DirectCapabilities::SUPPORTED,
        };
        let older = DirectNegotiation {
            capabilities: DirectCapabilities::PLAYBACK_RECEIVE_REPORT,
            ..current
        };
        for requested in [
            OpusFrameDuration::Millis2_5,
            OpusFrameDuration::Millis5,
            OpusFrameDuration::Millis10,
            OpusFrameDuration::Millis20,
        ] {
            assert_eq!(session_audio_duration(current, requested), requested);
            for legacy in [DirectNegotiation::V1, older] {
                assert_eq!(
                    session_audio_duration(legacy, requested),
                    OpusFrameDuration::Millis20
                );
            }
        }
    }

    #[test]
    fn video_queue_shares_a_bounded_budget_with_the_transport() {
        let high_refresh = Duration::from_micros(4_166);
        let low_refresh = Duration::from_millis(66);
        assert_eq!(
            video_send_budget(high_refresh, false),
            Duration::from_millis(16)
        );
        assert_eq!(
            video_send_budget(low_refresh, false),
            Duration::from_millis(80)
        );
        assert!(video_send_budget(high_refresh, true) > video_send_budget(high_refresh, false));
        assert!(video_send_budget(low_refresh, true) < Duration::from_millis(200));
        let normal = large_video_budget(300 * 1024, 10_000_000, Duration::from_millis(10), false);
        assert!(normal >= Duration::from_millis(265));
        assert_eq!(
            large_video_budget(10 << 20, 500_000, Duration::from_millis(200), false),
            Duration::from_millis(500)
        );
    }

    #[test]
    fn a_short_send_stall_can_finish_a_reference_but_cannot_revive_expired_frames() {
        let ms = Duration::from_millis;
        let sixty_hz = Duration::from_micros(16_666);
        let budget = video_send_budget(sixty_hz, false);
        assert!(remaining_send_time(budget, ms(4), sixty_hz) >= ms(40));
        assert!(remaining_send_time(budget, ms(4), sixty_hz) <= ms(46));
        assert_eq!(remaining_send_time(budget, budget, sixty_hz), ms(0));
        assert_eq!(remaining_send_time(budget, ms(40), sixty_hz), ms(0));
        assert_eq!(remaining_send_time(ms(40), ms(8), ms(20)), ms(42));
        assert_eq!(remaining_send_time(ms(80), ms(7), ms(40)), ms(73));
        assert_eq!(remaining_send_time(ms(16), ms(1), ms(4)), ms(15));
        assert_eq!(remaining_send_time(ms(15), ms(5), Duration::ZERO), ms(10));
        assert_eq!(
            remaining_send_time(ms(200), ms(10), Duration::ZERO),
            ms(190)
        );
    }

    #[test]
    fn a_recovery_idr_can_finish_after_the_failed_references_deadline() {
        let budget = |bytes, recovery| {
            large_video_budget(bytes, 124_224_000, Duration::from_millis(3), recovery)
        };
        let delayed = Duration::from_millis(165);
        assert!(budget(1 << 20, false) < delayed);
        assert!(budget(1 << 20, true) > delayed);
        assert_eq!(budget(10 << 20, true), Duration::from_millis(500));
    }

    #[test]
    fn oversized_video_blocks_only_the_video_producer_until_sent_or_cancelled() {
        for (key, cancelled) in [(true, false), (false, false), (true, true), (false, true)] {
            let (tx, mut rx) = mpsc::channel(4);
            let producer = std::thread::spawn(move || {
                frame_try_send(
                    &tx,
                    MediaFrameDatagram {
                        channel: SofaChannel::Video,
                        key_frame: Some(key),
                        session_id: 9,
                        sequence: 1,
                        frame_id: 1,
                        payload: vec![0; MAX_FEC_FRAME_BYTES + 1],
                    },
                )
            });
            let queued = rx.blocking_recv().unwrap();
            assert!(queued.fallback_complete.is_some());
            assert!(!producer.is_finished());
            if cancelled {
                drop(queued);
                assert_eq!(producer.join().unwrap(), Err(true));
            } else {
                queued.complete();
                assert_eq!(producer.join().unwrap(), Ok(()));
            }
        }
    }

    async fn pairing(
        handler: &HostPairing,
        operation: PairingOperation,
        payload: Vec<u8>,
    ) -> NearbyPairingResponse {
        let context = PairingPeerContext {
            address: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 1),
            certificate_fingerprint: None,
        };
        let result = handler
            .handle_pairing_request(context, operation, payload)
            .await;
        serde_json::from_slice(&result.payload).unwrap()
    }

    /// `lunet-host reject --code` goes through the control files to the serving host's
    /// console command, i.e. the same `HostState::reject` the tray calls.
    #[tokio::test]
    async fn cli_reject_reaches_the_running_host_and_never_withdraws_an_approval() {
        let dir = std::env::temp_dir().join(format!("lunet-serve-test-{}", uuid::Uuid::new_v4()));
        let owner = state_store::lock(&dir).unwrap();
        let host_fingerprint = format!("sha256:{}", "a".repeat(64));
        let state = HostState::new(host_fingerprint, MODE, true, false, None).unwrap();
        let handler = HostPairing(state.clone());
        let mut requests = Vec::new();
        for hex in ["d", "e"] {
            let exchange = serde_json::to_vec(&NearbyPairingRequest {
                client_device_id: format!("phone-{hex}"),
                client_fingerprint: hex.repeat(64),
                client_name: format!("Phone {hex}"),
            })
            .unwrap();
            requests.push(pairing(&handler, PairingOperation::Exchange, exchange).await);
        }
        let (rejected, approved) = (&requests[0], &requests[1]);

        let serving = Arc::new(AtomicBool::new(true));
        let host = {
            let (state, serving, dir) = (state.clone(), serving.clone(), dir.clone());
            let (shutdown, _) = watch::channel(false);
            std::thread::spawn(move || {
                control::serve_requests(
                    dir,
                    || serving.load(Ordering::SeqCst),
                    |command| {
                        let board = StatusBoard::default();
                        let (ok, message) = console_command(&state, &board, &shutdown, command);
                        format!("{}\n{message}", if ok { "ok" } else { "error" })
                    },
                )
            })
        };
        let decide =
            |verb: &str, code: &str| host_entry::send(&dir, &format!("{verb} {code}")).unwrap().0;
        assert!(
            !decide("reject", &rejected.confirmation_code[..31]),
            "prefix"
        );
        assert!(!decide("reject", &"0".repeat(32)), "unknown code");
        assert!(decide("reject", &rejected.confirmation_code));
        assert!(
            !decide("reject", &rejected.confirmation_code),
            "already rejected"
        );
        assert!(
            !decide("approve", &rejected.confirmation_code),
            "rejection is final"
        );
        assert!(decide("approve", &approved.confirmation_code));
        assert!(
            !decide("reject", &approved.confirmation_code),
            "approval is not withdrawn"
        );
        serving.store(false, Ordering::SeqCst);
        host.join().unwrap();
        drop(owner);
        assert!(
            host_entry::send(&dir, &format!("reject {}", approved.confirmation_code)).is_err(),
            "no running host"
        );

        let confirm = |request_id: &str| {
            serde_json::to_vec(&NearbyPairingConfirmation {
                request_id: request_id.to_owned(),
            })
            .unwrap()
        };
        let answer = pairing(
            &handler,
            PairingOperation::Confirm,
            confirm(&rejected.request_id),
        )
        .await;
        assert_eq!(answer.status, NearbyPairingStatus::Rejected);
        let answer = pairing(
            &handler,
            PairingOperation::Confirm,
            confirm(&approved.request_id),
        )
        .await;
        assert_eq!(answer.status, NearbyPairingStatus::Approved);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The settings window acts through `TrayLink`: the same full-code approval, waiting-only
    /// rejection and `HostState::revoke` as the console commands.
    #[tokio::test]
    async fn settings_window_link_uses_host_state_and_keeps_its_invariants() {
        let (shutdown, stopped) = watch::channel(false);
        let link = TrayLink::new(shutdown);
        let phone = format!("sha256:{}", "d".repeat(64));
        assert_eq!(link.snapshot(), Snapshot::starting());
        assert_eq!(link.devices(), Ok(Vec::new()));
        assert!(
            link.revoke(&phone).is_err(),
            "nothing to revoke before serving"
        );
        assert_eq!(link.start_settings(), None);

        let state = HostState::new(
            format!("sha256:{}", "a".repeat(64)),
            MODE,
            true,
            false,
            None,
        )
        .unwrap();
        let handler = HostPairing(state.clone());
        let exchange = serde_json::to_vec(&NearbyPairingRequest {
            client_device_id: "phone-d".to_owned(),
            client_fingerprint: "d".repeat(64),
            client_name: "Phone d".to_owned(),
        })
        .unwrap();
        let request = pairing(&handler, PairingOperation::Exchange, exchange).await;
        let settings = StartSettings {
            address: "127.0.0.1:47990".to_owned(),
            width: MODE.width,
            height: MODE.height,
            fps: MODE.fps,
            bitrate_bps: MODE.bitrate_bps,
            fec_parity_percent: Some(20),
            audio: true,
            gamepad: false,
        };
        assert!(
            link.serving
                .set(Serving {
                    state: state.clone(),
                    pairing_uri: Some("lunet://pair?x".to_owned()),
                    settings: settings.clone(),
                })
                .is_ok()
        );
        assert_eq!(link.start_settings(), Some(settings));
        let snapshot = link.snapshot();
        assert_eq!(snapshot.phase, Phase::Serving);
        assert_eq!(
            snapshot.first_waiting().unwrap().code,
            request.confirmation_code
        );

        assert_eq!(link.approve(&request.confirmation_code[..31]), 0, "prefix");
        assert_eq!(link.approve(&request.confirmation_code), 1);
        assert_eq!(
            link.reject(&request.confirmation_code),
            0,
            "approval is not withdrawn"
        );
        let confirm = serde_json::to_vec(&NearbyPairingConfirmation {
            request_id: request.request_id.clone(),
        })
        .unwrap();
        let answer = pairing(&handler, PairingOperation::Confirm, confirm).await;
        assert_eq!(answer.status, NearbyPairingStatus::Approved);
        assert_eq!(
            link.devices(),
            Ok(vec![TrustedDevice {
                name: "Phone d".to_owned(),
                fingerprint: phone.clone(),
            }])
        );

        assert!(link.revoke(&phone[..20]).is_err(), "full fingerprint only");
        assert_eq!(link.devices().unwrap().len(), 1);
        assert_eq!(link.revoke(&phone), Ok(true));
        assert_eq!(link.devices(), Ok(Vec::new()));
        assert_eq!(state.trusted_count(), 0, "same HostState as the console");
        assert_eq!(link.revoke(&phone), Ok(false));

        link.stop();
        assert!(*stopped.borrow());
    }

    fn test_options(state_dir: PathBuf, tray: bool) -> ServeOptions {
        let state_dir_for_settings = state_dir.clone();
        ServeOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            state_dir,
            auto_approve: false,
            fps: 30,
            max_size: (1280, 720),
            bitrate_bps: 8_000_000,
            media_fec: None,
            hdr: false,
            display: DisplaySelection::Primary,
            audio: false,
            opus_frame_duration: OpusFrameDuration::Millis5,
            gamepad: false,
            exit_after_session: true,
            advertise: None,
            input_log: None,
            report: None,
            ready_file: None,
            tray,
            discovery: false,
            settings: Arc::new(crate::settings::LiveSettings::load(
                state_dir_for_settings,
                crate::settings::Values::new(),
            )),
        }
    }

    /// `settings …` and `autostart …` reach the settings handler for serving and failed hosts
    /// alike; everything else falls through to the console commands. settings.json is written
    /// by the host and the next session reads the new `encoder`.
    #[test]
    fn settings_commands_are_answered_by_the_host_and_feed_the_next_session() {
        let dir = std::env::temp_dir().join(format!("lunet-serve-set-{}", uuid::Uuid::new_v4()));
        state_store::private_directory(&dir).unwrap();
        let settings = crate::settings::LiveSettings::load(dir.clone(), Default::default());
        assert!(settings_command(&settings, "stats").is_none());
        assert!(settings_command(&settings, "settingsx").is_none());
        let (ok, reply) = settings_command(&settings, "settings").unwrap();
        assert!(!ok && reply.contains("invalid-request"), "{reply}");
        settings.mark_serving();
        let (ok, view) = settings_command(&settings, "settings get").unwrap();
        assert!(ok, "{view}");
        let view: serde_json::Value = serde_json::from_str(&view).unwrap();
        assert_eq!(view["revision"], 0);
        assert_eq!(view["fields"][7]["key"], "encoder");
        assert_eq!(view["fields"][7]["running"], "auto");
        let (ok, reply) = settings_command(
            &settings,
            r#"settings set 0 {"values":{"encoder":"software"}}"#,
        )
        .unwrap();
        assert!(ok, "{reply}");
        let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["nextSession"], serde_json::json!(["encoder"]));
        assert!(dir.join(crate::settings::SETTINGS_FILE).is_file());
        let session = settings.begin_session_config();
        assert_eq!(session.encoder, "software");
        assert!(!session.render_silence);
        let (ok, reply) = settings_command(&settings, "autostart toggle").unwrap();
        assert!(!ok && reply.contains("enable 或 disable"), "{reply}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn steam_game_changes_reach_the_next_request_while_serving() {
        let dir = std::env::temp_dir().join(format!("lunet-serve-games-{}", uuid::Uuid::new_v4()));
        let apps = dir.join("steamapps");
        let steam = dir.join("steam.exe");
        let id = std::num::NonZeroU32::new(570).unwrap();
        std::fs::create_dir_all(apps.join("common/Game")).unwrap();
        std::fs::write(&steam, "").unwrap();
        std::fs::write(
            apps.join("appmanifest_570.acf"),
            "\"appid\" \"570\"\n\"StateFlags\" \"4\"\n\"installdir\" \"Game\"",
        )
        .unwrap();
        std::fs::write(
            dir.join("steam-launch.json"),
            serde_json::json!({"steam": steam, "games": {}}).to_string(),
        )
        .unwrap();
        let _owner = state_store::lock(&dir).unwrap();
        let settings = crate::settings::LiveSettings::load(dir.clone(), Default::default());
        settings.mark_serving();
        assert!(crate::steam_launch::resolve(&dir, id).is_err());
        let (ok, reply) = settings_command(&settings, "steam-games allow 570").unwrap();
        assert!(ok, "{reply}");
        assert_eq!(crate::steam_launch::resolve(&dir, id).unwrap(), steam);
        let (ok, reply) = settings_command(&settings, "steam-games revoke 570").unwrap();
        assert!(ok, "{reply}");
        assert!(crate::steam_launch::resolve(&dir, id).is_err());
        drop(_owner);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn console_disconnect_keyframe_stats_and_clients_go_through_host_state() {
        let state = HostState::new(
            format!("sha256:{}", "a".repeat(64)),
            MODE,
            true,
            false,
            None,
        )
        .unwrap();
        let board = StatusBoard::default();
        let (shutdown, _) = watch::channel(false);
        let run = |command: &str| console_command(&state, &board, &shutdown, command);
        let phone = format!("sha256:{}", "c".repeat(64));
        assert!(!run("keyframe").0, "no live session");
        let trigger = Arc::new(AtomicBool::new(false));
        state.attach_key_frame_trigger(&phone, &trigger);
        assert!(run(&format!("keyframe {phone}")).0);
        assert!(
            trigger.swap(false, Ordering::Relaxed),
            "reaches the encoder flag"
        );
        assert!(run("keyframe").0);
        assert!(trigger.load(Ordering::Relaxed));
        assert!(!run("keyframe sha256:cc").0, "full fingerprint");
        let (ok, reply) = run(&format!("disconnect {phone}"));
        assert!(!ok && reply.contains("no live session"), "{reply}");
        assert!(!run("disconnect sha256:cc").0);
        assert_eq!(state.trusted_count(), 0, "disconnect never changes trust");
        let (ok, stats) = run("stats");
        assert!(ok);
        let stats: host_status::HostStatusSnapshot = serde_json::from_str(&stats).unwrap();
        assert_eq!(stats.version, host_status::HOST_STATUS_VERSION);
        let (ok, clients) = run("clients");
        assert!(ok);
        assert_eq!(clients.trim(), "[]");
        // Not mistaken for an approval code.
        assert!(!run("keyframe x").0);
        assert!(run("quit-if-idle").0);
        assert!(*shutdown.borrow());
    }

    /// A trust list far beyond one control reply: `lunet-host clients` against the running
    /// host pages through it and prints the same JSON as before, while no single reply (even
    /// to a plain `clients`) exceeds the cap.
    #[test]
    fn cli_clients_pages_a_large_trust_list_through_capped_replies() {
        let dir = std::env::temp_dir().join(format!("lunet-serve-test-{}", uuid::Uuid::new_v4()));
        let owner = state_store::lock(&dir).unwrap();
        let clients: Vec<_> = (0..800u32)
            .map(|index| {
                serde_json::json!({
                    "fingerprint": format!("sha256:{index:064x}"),
                    "name": format!("Receiver {index} {}", "n".repeat(60)),
                    "deviceId": format!("device-{index}"),
                })
            })
            .collect();
        std::fs::write(
            dir.join("trusted-clients.json"),
            serde_json::to_vec(&serde_json::json!({"version": 1, "clients": clients})).unwrap(),
        )
        .unwrap();
        let state = HostState::new(
            format!("sha256:{}", "a".repeat(64)),
            MODE,
            true,
            false,
            Some(dir.clone()),
        )
        .unwrap();
        assert_eq!(state.trusted_count(), 800);
        let expected = serde_json::to_string_pretty(&state.client_views().unwrap()).unwrap();
        assert!(expected.len() > 2 * control::MAX_RESPONSE_BYTES);

        let views = state.client_views().unwrap();
        let (mut offset, mut pages) = (0, 0);
        loop {
            let page = crate::host_state::client_page(
                &views,
                offset,
                crate::host_state::CLIENT_PAGE_BYTES,
            )
            .unwrap();
            assert!(page.len() + 3 <= control::MAX_RESPONSE_BYTES);
            pages += 1;
            let page: crate::host_state::ClientPageReply = serde_json::from_str(&page).unwrap();
            assert!(!page.clients.is_empty());
            match page.next {
                Some(next) => offset = next,
                None => break,
            }
        }
        assert!(pages >= 3, "{pages} pages");

        let serving = Arc::new(AtomicBool::new(true));
        let host = {
            let (state, serving, dir) = (state.clone(), serving.clone(), dir.clone());
            let (shutdown, _) = watch::channel(false);
            std::thread::spawn(move || {
                control::serve_requests(
                    dir,
                    || serving.load(Ordering::SeqCst),
                    |command| {
                        let board = StatusBoard::default();
                        let (ok, message) = console_command(&state, &board, &shutdown, command);
                        format!("{}\n{message}", if ok { "ok" } else { "error" })
                    },
                )
            })
        };
        let (ok, listed) = host_entry::clients(&dir).unwrap();
        assert!(ok);
        assert_eq!(listed, expected, "same output as the unpaged list");
        // The unpaged command cannot blow the reply cap: it is answered with an error.
        let (ok, reply) = host_entry::send(&dir, "clients").unwrap();
        assert!(!ok && reply.contains("64 KiB"), "{reply}");
        let (ok, reply) = host_entry::send(&dir, "clients page 801").unwrap();
        assert!(!ok && reply.contains("past"), "{reply}");
        assert!(!host_entry::send(&dir, "clients page x").unwrap().0);
        serving.store(false, Ordering::SeqCst);
        host.join().unwrap();
        drop(owner);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_link_shows_the_failed_phase() {
        let (shutdown, _) = watch::channel(false);
        let link = TrayLink::new(shutdown);
        link.failed.set(HostErrorCode::CaptureUnavailable).unwrap();
        let snapshot = link.snapshot();
        assert_eq!(
            snapshot.phase,
            Phase::Failed(HostErrorCode::CaptureUnavailable)
        );
        assert_eq!(
            crate::tray_model::Status::of(&snapshot),
            crate::tray_model::Status::Failed
        );
        assert_eq!(link.start_settings(), None);
    }

    /// A tray host whose startup failed keeps answering `stop`, `stats` and (read-only, paged)
    /// `clients`, refuses other commands with the structured error, and cleans up its failure
    /// file when stopped.
    #[tokio::test]
    async fn failed_tray_host_reports_its_error_and_stops_on_request() {
        let dir = std::env::temp_dir().join(format!("lunet-failed-{}", uuid::Uuid::new_v4()));
        let owner = state_store::lock(&dir).unwrap();
        // Enough receivers for several capped pages.
        let clients: Vec<_> = (0..600u32)
            .map(|index| {
                serde_json::json!({
                    "fingerprint": format!("sha256:{index:064x}"),
                    "name": format!("Receiver {index} {}", "n".repeat(60)),
                    "deviceId": (index % 2 == 0).then(|| format!("device-{index}")),
                })
            })
            .collect();
        std::fs::write(
            dir.join("trusted-clients.json"),
            serde_json::to_vec(&serde_json::json!({"version": 1, "clients": clients})).unwrap(),
        )
        .unwrap();
        let trust_before = std::fs::read(dir.join("trusted-clients.json")).unwrap();
        let expected =
            serde_json::to_string_pretty(&crate::host_state::client_views_in(&dir).unwrap())
                .unwrap();
        let board = Arc::new(StatusBoard::default());
        let issue = HostIssue::bind("bind 0.0.0.0:47990 (os error 10048)");
        board.fail(issue.clone());
        let (shutdown, stopped) = watch::channel(false);
        let held = {
            let (dir, issue, board) = (dir.clone(), issue.clone(), board.clone());
            let settings = Arc::new(crate::settings::LiveSettings::load(
                dir.clone(),
                Default::default(),
            ));
            tokio::spawn(async move {
                hold_failed(&dir, None, &issue, settings, board, shutdown, stopped).await
            })
        };
        let client = {
            let dir = dir.clone();
            tokio::task::spawn_blocking(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                while control::read_failure(&dir).is_none() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
                let failure = control::read_failure(&dir).unwrap();
                let (ok, reply) = host_entry::send(&dir, "approve 00").unwrap();
                let (stats_ok, stats) = host_entry::send(&dir, "stats").unwrap();
                let listed = host_entry::clients(&dir).unwrap();
                let (page_ok, page) = host_entry::send(&dir, "clients page 0").unwrap();
                let revoke = host_entry::send(&dir, &format!("revoke sha256:{:064x}", 1)).unwrap();
                let runtime = control::read_runtime(&dir);
                // The usual fix for a failed start: another `bind`, through the failed host.
                let (set_ok, set_reply) =
                    host_entry::settings(&dir, r#"set 0 {"values":{"bind":"0.0.0.0:47991"}}"#)
                        .unwrap();
                assert!(set_ok, "{set_reply}");
                let set_json: serde_json::Value = serde_json::from_str(&set_reply).unwrap();
                assert_eq!(set_json["restartRequired"], serde_json::json!(["bind"]));
                let (get_ok, view) = host_entry::settings(&dir, "get").unwrap();
                let view: serde_json::Value = serde_json::from_str(&view).unwrap();
                assert!(get_ok);
                assert_eq!(view["revision"], 1);
                assert_eq!(
                    view["fields"][0]["running"],
                    serde_json::Value::Null,
                    "failed: not serving"
                );
                let (quit_ok, _) = host_entry::send(&dir, "quit").unwrap();
                assert_eq!(listed, (true, expected), "same list as the offline command");
                assert!(page_ok);
                let page: crate::host_state::ClientPageReply = serde_json::from_str(&page).unwrap();
                assert_eq!(page.total, 600);
                assert!(page.next.is_some(), "paged");
                assert!(!revoke.0 && revoke.1.contains("port-in-use"), "{revoke:?}");
                assert!(runtime.is_some_and(|facts| facts.encoder.is_none()));
                (failure, ok, reply, stats_ok, stats, quit_ok)
            })
        };
        let (failure, ok, reply, stats_ok, stats, quit_ok) = client.await.unwrap();
        assert_eq!(
            std::fs::read(dir.join("trusted-clients.json")).unwrap(),
            trust_before,
            "read-only"
        );
        assert_eq!(failure, issue);
        assert!(!ok && reply.contains("port-in-use"), "{reply}");
        assert!(stats_ok);
        let stats: host_status::HostStatusSnapshot = serde_json::from_str(&stats).unwrap();
        assert_eq!(stats.phase, host_status::HostPhase::Failed);
        assert_eq!(stats.failure.unwrap().code, HostErrorCode::PortInUse);
        assert!(quit_ok);
        tokio::time::timeout(Duration::from_secs(5), held)
            .await
            .unwrap()
            .unwrap();
        assert!(control::read_failure(&dir).is_none(), "unpublished on stop");
        drop(owner);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Without the tray a startup failure still ends `serve` with an error (exit code 2).
    #[tokio::test]
    async fn serve_without_tray_returns_a_structured_state_locked_error() {
        let dir = std::env::temp_dir().join(format!("lunet-locked-{}", uuid::Uuid::new_v4()));
        let owner = state_store::lock(&dir).unwrap();
        let error = serve(test_options(dir.clone(), false)).await.unwrap_err();
        assert!(error.contains("（state-locked）"), "{error}");
        assert!(
            control::read_failure(&dir).is_none(),
            "no tray, nothing kept running"
        );
        drop(owner);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn binding_a_busy_port_is_classified_as_port_in_use() {
        let busy = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let state = HostState::new("host".to_owned(), MODE, true, false, None).unwrap();
        let error = DirectHostListener::bind(DirectHostConfig {
            bind_addr: busy.local_addr().unwrap(),
            identity: lunet_stream_transport::SofaLinkHostIdentity::generate().unwrap(),
            client_allowlist: state.allowlist(),
            pairing_handler: None,
            subscription_authorizer: Arc::new(HostAuthorizer(state.clone())),
            media_fec: None,
            protocol: Default::default(),
        })
        .err()
        .expect("port is taken");
        assert_eq!(
            HostIssue::bind(error.to_string()).code,
            HostErrorCode::PortInUse,
            "{error}"
        );
    }

    #[test]
    fn pairing_text_offers_cli_reject_and_keeps_approvals() {
        for tray in [false, true] {
            let text = pairing_text("lunet://pair?host=127.0.0.1:47995", tray);
            for line in [
                "lunet-host approve --code 完整核验码",
                "lunet-host reject --code 完整核验码",
                "拒绝只对仍在等待的请求生效，已经批准的授权不会被撤回；",
                "lunet-host revoke --fingerprint sha256:完整指纹",
            ] {
                assert!(
                    text.contains(line),
                    "tray={tray}: missing {line:?} in {text}"
                );
            }
        }
    }

    /// `runtime.json` follows warning and encoder changes, so `status` reports them live.
    #[tokio::test]
    async fn runtime_file_follows_warnings_and_the_encoder() {
        let dir = std::env::temp_dir().join(format!("lunet-runtime-{}", uuid::Uuid::new_v4()));
        state_store::private_directory(&dir).unwrap();
        let board = StatusBoard::default();
        let task = spawn_runtime_publisher(dir.clone(), &board);
        async fn wait_for(dir: &Path, check: impl Fn(&host_status::RuntimeFacts) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !control::read_runtime(dir).is_some_and(|facts| check(&facts)) {
                assert!(Instant::now() < deadline, "runtime.json did not follow");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        wait_for(&dir, |facts| facts.warnings.is_empty()).await;
        board.warn(HostIssue::new(
            HostErrorCode::GamepadDriverMissing,
            "bus not found",
        ));
        wait_for(&dir, |facts| {
            facts.warnings.len() == 1 && facts.encoder.is_none()
        })
        .await;
        board.set_encoder(EncoderStatus {
            name: "NVIDIA H.264 Encoder MFT".to_owned(),
            hardware: true,
        });
        wait_for(&dir, |facts| {
            facts
                .encoder
                .as_ref()
                .is_some_and(|encoder| encoder.hardware)
        })
        .await;
        task.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn host_live_stats_mirror_the_measured_session_fields() {
        let stats = host_status::SessionLiveStats {
            measured_window_ms: Some(5_000),
            measured_encode_fps: Some(59.876),
            measured_bitrate_kbps: Some(9_600),
            measured_dropped_frames_total: Some(4),
            measured_skipped_frames_total: Some(2),
            ..Default::default()
        };
        assert_eq!(
            host_live_stats(&stats),
            HostLiveStats {
                window_ms: Some(5_000),
                encode_fps_x100: Some(5_988),
                bitrate_kbps: Some(9_600),
                dropped_frames_total: Some(4),
                skipped_frames_total: Some(2),
            }
        );
        // Not measured yet stays unknown, never zero.
        assert_eq!(
            host_live_stats(&host_status::SessionLiveStats::default()),
            HostLiveStats::default()
        );
    }

    #[test]
    fn session_warnings_are_kebab_ids_with_the_session_gamepad() {
        let board = StatusBoard::default();
        assert!(session_warning_codes(&board, false).is_empty());
        board.warn(HostIssue::new(
            HostErrorCode::GamepadDriverMissing,
            "no ViGEmBus",
        ));
        board.warn(HostIssue::new(HostErrorCode::EncoderFallback, "software"));
        assert_eq!(
            session_warning_codes(&board, true),
            [
                "encoder-fallback",
                "gamepad-driver-missing",
                "gamepad-unavailable"
            ]
        );
        assert_eq!(error_code_id(HostErrorCode::PortInUse), "port-in-use");
        assert_eq!(
            error_code_id(HostErrorCode::StartupFailed),
            "startup-failed"
        );
    }
}
