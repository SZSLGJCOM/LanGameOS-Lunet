//! Typed, versioned host status for the tray, `lunet-host status`/`stats` and a future
//! settings UI: the startup phase, structured startup errors and warnings, and per-session
//! live statistics sampled once per second from QUIC path statistics and encoder timing.
//! Free of Win32 so it can be tested without a desktop session.

use std::{collections::VecDeque, fmt};

use lunet_stream_transport::direct_wire::{
    DirectCapabilities, DirectNegotiation, FecReceiveReport,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// Bumped when a field changes meaning or is removed, or an enum gains a value; adding fields
/// alone keeps the version.
///
/// 2: `phase` may be `stopped` (`lunet-host stats` without a running host), the error code
/// `gamepad-unavailable`, and appended fields: `encoder` (snapshot), `deviceName` (session).
/// `lunet-host status` (`statusVersion`) adds `encoder`, `trustedClients` (live),
/// `ready.audioEnabled` and `ready.gamepadUnavailableReason`; there `ready.trustedClients` is
/// the live count and `ready.warnings` (deprecated) always equals `warnings`.
///
/// Still 2 (fields appended only, no meaning changed, no existing enum gained a value):
/// sessions append `videoWidth`, `videoHeight`, `videoFps`, `videoCodec`; `lunet-host status`
/// appends `sessions` ([`SessionMedia`]) and `autostartDetails`. Later, sessions also append
/// the measured values `measuredWindowMs`, `measuredEncodeFps`, `measuredBitrateKbps`,
/// `measuredDroppedFramesTotal` and `measuredSkippedFramesTotal`. A reader tells these apart
/// from an earlier version 2 host by the field being absent, which it reads as `null`.
pub const HOST_STATUS_VERSION: u32 = 2;

/// Why the host could not start, or what it runs without. Stable kebab-case identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostErrorCode {
    /// Another process already binds the listening UDP port (WSAEADDRINUSE).
    PortInUse,
    /// The port cannot be bound for another reason, e.g. a Windows excluded port range.
    PortUnavailable,
    /// Another host already owns this state directory.
    StateLocked,
    /// The state directory cannot be created, secured or opened.
    StateDirectoryUnavailable,
    /// The DPAPI-protected host identity exists but cannot be read or decrypted.
    IdentityUnreadable,
    /// `trusted-clients.json` cannot be read; the host never starts with an unknown trust list.
    TrustStateUnreadable,
    /// Desktop Duplication cannot open the primary output (no session, locked, RDP, ...).
    CaptureUnavailable,
    /// `--input-log` cannot be opened.
    InputLogUnavailable,
    /// Warning: `--encoder auto` fell back to the software encoder.
    EncoderFallback,
    /// Warning: ViGEmBus is not installed (the driver was not found); gamepad input is disabled.
    GamepadDriverMissing,
    /// Any other startup failure.
    StartupFailed,
    /// Warning (status version 2): ViGEmBus is installed but could not be used (access or
    /// version error, probe crashed); gamepad input is disabled.
    GamepadUnavailable,
}

impl HostErrorCode {
    pub fn label(self) -> &'static str {
        match self {
            Self::PortInUse => "端口被占用",
            Self::PortUnavailable => "端口不可用",
            Self::StateLocked => "另一个主机进程正在使用此文件夹",
            Self::StateDirectoryUnavailable => "无法访问主机文件夹",
            Self::IdentityUnreadable => "无法读取主机身份",
            Self::TrustStateUnreadable => "无法读取已配对设备列表",
            Self::CaptureUnavailable => "无法捕获电脑画面",
            Self::InputLogUnavailable => "无法打开输入日志",
            Self::EncoderFallback => "正在使用软件编码",
            Self::GamepadDriverMissing => "未安装虚拟手柄驱动（ViGEmBus）",
            Self::StartupFailed => "启动失败",
            Self::GamepadUnavailable => "手柄不可用",
        }
    }
}

/// One startup error or warning with the underlying message (paths and OS errors, no secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostIssue {
    pub code: HostErrorCode,
    pub message: String,
}

impl HostIssue {
    pub fn new(code: HostErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Classifies a listener bind failure by its OS error.
    pub fn bind(message: impl Into<String>) -> Self {
        let message = message.into();
        let lower = message.to_ascii_lowercase();
        let code = if lower.contains("10048")
            || lower.contains("addrinuse")
            || lower.contains("address already in use")
        {
            HostErrorCode::PortInUse
        } else if lower.contains("10013")
            || lower.contains("10049")
            || lower.contains("permission denied")
            || lower.contains("addrnotavailable")
        {
            HostErrorCode::PortUnavailable
        } else {
            HostErrorCode::StartupFailed
        };
        Self::new(code, message)
    }
}

impl fmt::Display for HostIssue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = serde_json::to_value(self.code)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        write!(
            formatter,
            "{}（{code}）：{}",
            self.code.label(),
            self.message
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostPhase {
    Starting,
    Serving,
    /// Startup failed; a tray host keeps running in this phase until it is stopped.
    Failed,
    /// No host runs for the state directory (status version 2; only from `lunet-host stats`).
    Stopped,
}

/// The video encoder a session opened (status version 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderStatus {
    /// Media Foundation transform name, e.g. `NVIDIA H.264 Encoder MFT`.
    pub name: String,
    /// Hardware MFT (`true`) or the software encoder (`false`).
    pub hardware: bool,
}

/// Why `gamepadAvailable` is false (status version 2); `null` while it is true.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GamepadUnavailableReason {
    /// ViGEmBus is not installed (`bus not found`).
    DriverMissing,
    /// Turned off with `--no-gamepad`; the driver was not probed.
    DisabledByFlag,
    /// The driver exists but could not be used, or the probe itself failed.
    Other,
}

/// Outcome of probing ViGEmBus at startup; `None` when the probe was skipped (`--no-gamepad`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GamepadProbe {
    Available,
    DriverMissing(String),
    Failed(String),
}

impl GamepadProbe {
    /// `gamepadUnavailableReason` and the startup warning for a probe (or its absence).
    pub fn assess(probe: Option<&Self>) -> (Option<GamepadUnavailableReason>, Option<HostIssue>) {
        match probe {
            None => (Some(GamepadUnavailableReason::DisabledByFlag), None),
            Some(Self::Available) => (None, None),
            Some(Self::DriverMissing(detail)) => (
                Some(GamepadUnavailableReason::DriverMissing),
                Some(HostIssue::new(
                    HostErrorCode::GamepadDriverMissing,
                    detail.clone(),
                )),
            ),
            Some(Self::Failed(detail)) => (
                Some(GamepadUnavailableReason::Other),
                Some(HostIssue::new(
                    HostErrorCode::GamepadUnavailable,
                    detail.clone(),
                )),
            ),
        }
    }
}

/// Length of the sliding window behind the `measured*` rates.
pub const MEASURED_WINDOW_MS: u64 = 5_000;

/// One receiver session, sampled once per second. Totals are cumulative for the session;
/// rates and averages cover the last sample interval, except the `measured*` rates, which
/// cover the last [`MEASURED_WINDOW_MS`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLiveStats {
    pub peer_fingerprint: String,
    pub remote_address: String,
    pub session_elapsed_ms: u64,
    pub sample_interval_ms: u64,
    /// Rate controller target from QUIC and negotiated receiver playback feedback.
    pub bitrate_target_bps: u64,
    /// Bitrate the encoder last accepted.
    pub bitrate_applied_bps: u64,
    /// Video target ceiling after the negotiated audio and FEC shares.
    pub bitrate_ceiling_bps: u64,
    /// Encoded video payload produced in the interval.
    pub video_encoded_bps: u64,
    /// All UDP bytes QUIC sent in the interval: video, audio, FEC parity, retransmits, overhead.
    pub transport_sent_bps: u64,
    pub rtt_us: u64,
    pub min_rtt_us: u64,
    pub sent_packets_total: u64,
    pub lost_packets_total: u64,
    pub congestion_events_total: u64,
    /// QUIC packets declared lost per thousand sent in the interval.
    pub loss_permille: u64,
    /// Mean encoder call duration in the interval; 0 when nothing was encoded.
    pub encode_us_avg: u64,
    pub encoded_frames_total: u64,
    /// Video frames fully handed to QUIC.
    pub video_frames_sent_total: u64,
    /// Video frames abandoned at their send deadline.
    pub video_frames_abandoned_total: u64,
    /// Encoded frames dropped because the send queue was full.
    pub video_frames_queue_dropped_total: u64,
    /// Key frames requested by the receiver or the host operator.
    pub key_frame_requests_total: u64,
    pub fec_parity_percent: Option<u8>,
    pub fec_frames_total: u64,
    pub fec_fallbacks_total: u64,
    /// Direct-QUIC session protocol: 1 (legacy receiver or host setting) or 2 (negotiated).
    #[serde(default)]
    pub protocol_version: u16,
    /// Whether the receiver agreed to send FEC receive reports (protocol 2, capability bit 0).
    #[serde(default)]
    pub receiver_fec_report_negotiated: bool,
    /// Receiver-side FEC totals for the session, from its latest report (about 1 s old).
    /// `null` when the report was not negotiated or none has arrived yet.
    #[serde(default)]
    pub receiver_fec_frames_intact_total: Option<u64>,
    /// FEC frames the receiver could only complete with parity.
    #[serde(default)]
    pub receiver_fec_frames_recovered_total: Option<u64>,
    /// Data shards the receiver rebuilt from parity.
    #[serde(default)]
    pub receiver_fec_recovered_shards_total: Option<u64>,
    /// FEC frames the receiver gave up as incomplete.
    #[serde(default)]
    pub receiver_fec_frames_unrecoverable_total: Option<u64>,
    /// Data shards those frames still lacked beyond what parity could rebuild.
    #[serde(default)]
    pub receiver_fec_unrecoverable_shards_total: Option<u64>,
    /// Complete frames the receiver dropped because a newer frame was already shown.
    #[serde(default)]
    pub receiver_fec_late_frames_total: Option<u64>,
    /// Name of the receiver from its trusted-client entry (status version 2); `null` when the
    /// fingerprint has no entry (e.g. revoked during the session).
    #[serde(default)]
    pub device_name: Option<String>,
    /// Current encoded picture width in pixels. `null` only in snapshots from hosts before this field.
    #[serde(default)]
    pub video_width: Option<u32>,
    /// Encoded picture height in pixels; `null` as for `videoWidth`.
    #[serde(default)]
    pub video_height: Option<u32>,
    /// Frame rate the encoder was configured for (a target, not a measured rate); `null` as
    /// for `videoWidth`.
    #[serde(default)]
    pub video_fps: Option<u16>,
    /// Negotiated video codec in lower case (`h264`, `h265`, `av1`). `null` in older snapshots.
    #[serde(default)]
    pub video_codec: Option<String>,
    /// Milliseconds the `measured*` rates actually cover: the sliding window of the last
    /// 5000 ms of 1 s samples (a little more when a tick ran late, less in the first 5 s of a
    /// session). `null` while the window has no completed interval, and in older snapshots.
    #[serde(default)]
    pub measured_window_ms: Option<u64>,
    /// Frames the encoder actually produced per second over `measuredWindowMs`, one decimal.
    /// Compare with the configured `videoFps`; `encodedFramesTotal` is the same count,
    /// cumulative. `null` like `measuredWindowMs`.
    #[serde(default)]
    pub measured_encode_fps: Option<f64>,
    /// Encoded video payload bitrate over `measuredWindowMs`, in kbit/s. It measures the same
    /// bytes as `videoEncodedBps` (last 1 s interval, bit/s), so over a steady second
    /// `measuredBitrateKbps ≈ videoEncodedBps / 1000`; `bitrateTargetBps`/`bitrateAppliedBps`
    /// are what was asked of the encoder, and `transportSentBps` adds audio, FEC parity,
    /// retransmits and QUIC overhead. `null` like `measuredWindowMs`.
    #[serde(default)]
    pub measured_bitrate_kbps: Option<u64>,
    /// Encoded video frames that never reached QUIC, for the session:
    /// `videoFramesQueueDroppedTotal` + `videoFramesAbandonedTotal` + delta frames discarded
    /// while waiting for a key frame (a receiver cannot start on them). `null` only in older
    /// snapshots.
    #[serde(default)]
    pub measured_dropped_frames_total: Option<u64>,
    /// Frame-clock ticks with no encode for this session. Counts whole periods missed
    /// during a stall, ticks with a full sender queue and ticks before the first desktop
    /// frame arrived. Re-encoding an unchanged desktop frame still counts as an encode.
    /// `null` only in older snapshots.
    #[serde(default)]
    pub measured_skipped_frames_total: Option<u64>,
    /// Most recent reason for a bitrate reduction or rejected update in this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_reduction_reason: Option<String>,
}

/// Rates over the last [`MEASURED_WINDOW_MS`] of samples, for `SessionLiveStats::with_measured`.
#[derive(Debug, Clone, Default)]
pub struct MeasuredWindow {
    /// `(at_ms, encoded_frames, encoded_bytes)`, oldest first.
    points: VecDeque<(u64, u64, u64)>,
}

impl MeasuredWindow {
    /// Adds a sample; keeps the newest point at least the window length old as the base.
    pub fn push(&mut self, counters: &LiveCounters) {
        if self
            .points
            .back()
            .is_some_and(|&(at_ms, _, _)| counters.at_ms < at_ms)
        {
            self.points.clear(); // clock went backwards: start over
        }
        self.points.push_back((
            counters.at_ms,
            counters.encoded_frames,
            counters.encoded_bytes,
        ));
        while self.points.len() > 2 && self.points[1].0 + MEASURED_WINDOW_MS <= counters.at_ms {
            self.points.pop_front();
        }
    }

    /// `(window_ms, encode_fps, bitrate_kbps)`; all `None` without a completed interval.
    pub fn rates(&self) -> (Option<u64>, Option<f64>, Option<u64>) {
        let (Some(&(start, frames0, bytes0)), Some(&(end, frames1, bytes1))) =
            (self.points.front(), self.points.back())
        else {
            return (None, None, None);
        };
        let span = end.saturating_sub(start);
        if span == 0 {
            return (None, None, None);
        }
        let frames = frames1.saturating_sub(frames0);
        let bits = u128::from(bytes1.saturating_sub(bytes0)) * 8;
        let fps = (frames as f64 * 1000.0 / span as f64 * 10.0).round() / 10.0;
        // bit per millisecond = kbit/s
        let kbps = (bits / u128::from(span)).min(u128::from(u64::MAX)) as u64;
        (Some(span), Some(fps), Some(kbps))
    }
}

/// The current video parameters of one session, as `lunet-host status` reports them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMedia {
    pub peer_fingerprint: String,
    #[serde(default)]
    pub device_name: Option<String>,
    #[serde(default)]
    pub video_width: Option<u32>,
    #[serde(default)]
    pub video_height: Option<u32>,
    #[serde(default)]
    pub video_fps: Option<u16>,
    #[serde(default)]
    pub video_codec: Option<String>,
}

impl SessionLiveStats {
    /// Adds the negotiated protocol and the receiver's FEC report. A report is only used when
    /// its capability was agreed, so un-negotiated sessions always show `null`.
    pub fn with_receiver_fec(
        mut self,
        negotiation: DirectNegotiation,
        report: Option<FecReceiveReport>,
    ) -> Self {
        let negotiated = negotiation.allows(DirectCapabilities::FEC_RECEIVE_REPORT);
        let report = report.filter(|_| negotiated);
        self.protocol_version = negotiation.protocol_version;
        self.receiver_fec_report_negotiated = negotiated;
        self.receiver_fec_frames_intact_total = report.map(|report| report.frames_intact);
        self.receiver_fec_frames_recovered_total = report.map(|report| report.frames_recovered);
        self.receiver_fec_recovered_shards_total = report.map(|report| report.recovered_shards);
        self.receiver_fec_frames_unrecoverable_total =
            report.map(|report| report.frames_unrecoverable);
        self.receiver_fec_unrecoverable_shards_total =
            report.map(|report| report.unrecoverable_shards);
        self.receiver_fec_late_frames_total = report.map(|report| report.late_frames);
        self
    }

    pub fn with_device_name(mut self, name: Option<String>) -> Self {
        self.device_name = name;
        self
    }

    /// Adds the active encoder size, frame rate and codec.
    pub fn with_video(mut self, width: u32, height: u32, fps: u16, codec: Option<&str>) -> Self {
        self.video_width = Some(width);
        self.video_height = Some(height);
        self.video_fps = Some(fps);
        self.video_codec = codec.map(str::to_owned);
        self
    }

    /// Adds the sliding-window rates (see [`MeasuredWindow`]).
    pub fn with_measured(mut self, window: &MeasuredWindow) -> Self {
        let (window_ms, fps, kbps) = window.rates();
        self.measured_window_ms = window_ms;
        self.measured_encode_fps = fps;
        self.measured_bitrate_kbps = kbps;
        self
    }

    /// The current session summary for status queries.
    pub fn media(&self) -> SessionMedia {
        SessionMedia {
            peer_fingerprint: self.peer_fingerprint.clone(),
            device_name: self.device_name.clone(),
            video_width: self.video_width,
            video_height: self.video_height,
            video_fps: self.video_fps,
            video_codec: self.video_codec.clone(),
        }
    }
}

/// Cumulative counters read at one instant; two of them make a [`SessionLiveStats`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveCounters {
    pub at_ms: u64,
    pub udp_tx_bytes: u64,
    pub sent_packets: u64,
    pub lost_packets: u64,
    pub congestion_events: u64,
    pub rtt_us: u64,
    pub min_rtt_us: u64,
    pub target_bitrate_bps: u64,
    pub applied_bitrate_bps: u64,
    pub ceiling_bps: u64,
    pub encoded_bytes: u64,
    pub encoded_frames: u64,
    pub encode_calls: u64,
    pub encode_us_total: u64,
    pub frames_sent: u64,
    pub frames_abandoned: u64,
    pub queue_dropped: u64,
    pub key_frame_requests: u64,
    pub fec_frames: u64,
    pub fec_fallbacks: u64,
    /// Encoded delta frames discarded while waiting for a key frame.
    pub discarded_before_key: u64,
    /// Frame-clock ticks without an encode (see `measuredSkippedFramesTotal`).
    pub skipped_ticks: u64,
}

fn per_second_bits(bytes: u64, interval_ms: u64) -> u64 {
    if interval_ms == 0 {
        return 0;
    }
    (u128::from(bytes) * 8 * 1000 / u128::from(interval_ms)).min(u128::from(u64::MAX)) as u64
}

/// The live statistics between two samples. Counters that went backwards count as zero.
pub fn sample(
    peer_fingerprint: &str,
    remote_address: &str,
    fec_parity_percent: Option<u8>,
    previous: &LiveCounters,
    current: &LiveCounters,
) -> SessionLiveStats {
    let interval_ms = current.at_ms.saturating_sub(previous.at_ms);
    let sent = current.sent_packets.saturating_sub(previous.sent_packets);
    let lost = current.lost_packets.saturating_sub(previous.lost_packets);
    let calls = current.encode_calls.saturating_sub(previous.encode_calls);
    let encode_us = current
        .encode_us_total
        .saturating_sub(previous.encode_us_total);
    SessionLiveStats {
        peer_fingerprint: peer_fingerprint.to_owned(),
        remote_address: remote_address.to_owned(),
        session_elapsed_ms: current.at_ms,
        sample_interval_ms: interval_ms,
        bitrate_target_bps: current.target_bitrate_bps,
        bitrate_applied_bps: current.applied_bitrate_bps,
        bitrate_ceiling_bps: current.ceiling_bps,
        video_encoded_bps: per_second_bits(
            current.encoded_bytes.saturating_sub(previous.encoded_bytes),
            interval_ms,
        ),
        transport_sent_bps: per_second_bits(
            current.udp_tx_bytes.saturating_sub(previous.udp_tx_bytes),
            interval_ms,
        ),
        rtt_us: current.rtt_us,
        min_rtt_us: current.min_rtt_us,
        sent_packets_total: current.sent_packets,
        lost_packets_total: current.lost_packets,
        congestion_events_total: current.congestion_events,
        loss_permille: (u128::from(lost.min(sent)) * 1000)
            .checked_div(u128::from(sent))
            .unwrap_or(0) as u64,
        encode_us_avg: encode_us.checked_div(calls).unwrap_or(0),
        encoded_frames_total: current.encoded_frames,
        video_frames_sent_total: current.frames_sent,
        video_frames_abandoned_total: current.frames_abandoned,
        video_frames_queue_dropped_total: current.queue_dropped,
        key_frame_requests_total: current.key_frame_requests,
        fec_parity_percent,
        fec_frames_total: current.fec_frames,
        fec_fallbacks_total: current.fec_fallbacks,
        // Filled by `with_receiver_fec`; until then a protocol 1 session without reports.
        protocol_version: DirectNegotiation::V1.protocol_version,
        receiver_fec_report_negotiated: false,
        receiver_fec_frames_intact_total: None,
        receiver_fec_frames_recovered_total: None,
        receiver_fec_recovered_shards_total: None,
        receiver_fec_frames_unrecoverable_total: None,
        receiver_fec_unrecoverable_shards_total: None,
        receiver_fec_late_frames_total: None,
        device_name: None,
        video_width: None,
        video_height: None,
        video_fps: None,
        video_codec: None,
        // Filled by `with_measured`.
        measured_window_ms: None,
        measured_encode_fps: None,
        measured_bitrate_kbps: None,
        measured_dropped_frames_total: Some(
            current
                .queue_dropped
                .saturating_add(current.frames_abandoned)
                .saturating_add(current.discarded_before_key),
        ),
        measured_skipped_frames_total: Some(current.skipped_ticks),
        bitrate_reduction_reason: None,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatusSnapshot {
    pub version: u32,
    pub phase: HostPhase,
    pub failure: Option<HostIssue>,
    pub warnings: Vec<HostIssue>,
    /// Live receiver sessions, sorted by fingerprint.
    pub sessions: Vec<SessionLiveStats>,
    /// The encoder the most recent session opened (status version 2). `null` until the first
    /// session of this host run has opened its encoder, and always `null` when stopped or
    /// failed. It is not cleared when that session ends.
    #[serde(default)]
    pub encoder: Option<EncoderStatus>,
}

impl Default for HostStatusSnapshot {
    fn default() -> Self {
        Self {
            version: HOST_STATUS_VERSION,
            phase: HostPhase::Starting,
            failure: None,
            warnings: Vec::new(),
            sessions: Vec::new(),
            encoder: None,
        }
    }
}

impl HostStatusSnapshot {
    /// What `lunet-host stats` prints when no host runs for the state directory.
    pub fn stopped() -> Self {
        Self {
            phase: HostPhase::Stopped,
            ..Self::default()
        }
    }

    /// The parts `lunet-host status` reads from `runtime.json` without asking the host.
    pub fn runtime_facts(&self) -> RuntimeFacts {
        RuntimeFacts {
            warnings: self.warnings.clone(),
            encoder: self.encoder.clone(),
            sessions: Some(self.sessions.iter().map(SessionLiveStats::media).collect()),
        }
    }
}

/// Published by a running host as `runtime.json` whenever its warnings, encoder or set of
/// sessions change (not on every statistics sample), so `lunet-host status` reports them live
/// without a control round trip.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeFacts {
    pub warnings: Vec<HostIssue>,
    pub encoder: Option<EncoderStatus>,
    /// Live sessions' current video parameters, sorted by fingerprint. Absent in the file of an
    /// earlier host, which reads as `None` (`lunet-host status` then reports `sessions: null`).
    #[serde(default)]
    pub sessions: Option<Vec<SessionMedia>>,
}

/// The single source of [`HostStatusSnapshot`]s; subscribers get every change through a
/// `watch` channel (a future UI bridge forwards it as typed events).
pub struct StatusBoard {
    sender: watch::Sender<HostStatusSnapshot>,
}

impl Default for StatusBoard {
    fn default() -> Self {
        Self {
            sender: watch::Sender::new(HostStatusSnapshot::default()),
        }
    }
}

impl StatusBoard {
    pub fn snapshot(&self) -> HostStatusSnapshot {
        self.sender.borrow().clone()
    }

    /// Every change as it happens (the `runtime.json` publisher, a future settings UI bridge).
    pub fn subscribe(&self) -> watch::Receiver<HostStatusSnapshot> {
        self.sender.subscribe()
    }

    pub fn serving(&self) {
        self.sender.send_modify(|status| {
            status.phase = HostPhase::Serving;
            status.failure = None;
        });
    }

    pub fn fail(&self, issue: HostIssue) {
        self.sender.send_modify(|status| {
            status.phase = HostPhase::Failed;
            status.failure = Some(issue);
            status.sessions.clear();
            status.encoder = None;
        });
    }

    /// Adds a warning once per code; returns whether it was new.
    pub fn warn(&self, issue: HostIssue) -> bool {
        self.sender.send_if_modified(|status| {
            if status.warnings.iter().any(|known| known.code == issue.code) {
                return false;
            }
            status.warnings.push(issue);
            true
        })
    }

    /// Records the encoder a session opened; returns whether it changed.
    pub fn set_encoder(&self, encoder: EncoderStatus) -> bool {
        self.sender.send_if_modified(|status| {
            if status.encoder.as_ref() == Some(&encoder) {
                return false;
            }
            status.encoder = Some(encoder);
            true
        })
    }

    pub fn publish_session(&self, stats: SessionLiveStats) {
        self.sender.send_modify(|status| {
            status
                .sessions
                .retain(|known| known.peer_fingerprint != stats.peer_fingerprint);
            status.sessions.push(stats);
            status
                .sessions
                .sort_by(|a, b| a.peer_fingerprint.cmp(&b.peer_fingerprint));
        });
    }

    pub fn end_session(&self, peer_fingerprint: &str) {
        self.sender.send_if_modified(|status| {
            let before = status.sessions.len();
            status
                .sessions
                .retain(|known| known.peer_fingerprint != peer_fingerprint);
            status.sessions.len() != before
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counters(at_ms: u64) -> LiveCounters {
        LiveCounters {
            at_ms,
            ..LiveCounters::default()
        }
    }

    #[test]
    fn sample_turns_cumulative_counters_into_interval_rates() {
        let previous = LiveCounters {
            udp_tx_bytes: 1_000,
            sent_packets: 100,
            lost_packets: 2,
            encoded_bytes: 500,
            encode_calls: 10,
            encode_us_total: 40_000,
            ..counters(1_000)
        };
        let current = LiveCounters {
            udp_tx_bytes: 1_251_000,
            sent_packets: 1_100,
            lost_packets: 12,
            congestion_events: 3,
            rtt_us: 4_500,
            min_rtt_us: 1_200,
            target_bitrate_bps: 9_000_000,
            applied_bitrate_bps: 8_000_000,
            ceiling_bps: 10_000_000,
            encoded_bytes: 1_000_500,
            encoded_frames: 70,
            encode_calls: 70,
            encode_us_total: 340_000,
            frames_sent: 68,
            frames_abandoned: 1,
            queue_dropped: 1,
            key_frame_requests: 2,
            fec_frames: 60,
            fec_fallbacks: 4,
            ..counters(2_000)
        };
        let stats = sample("sha256:aa", "127.0.0.1:5", Some(20), &previous, &current);
        assert_eq!(stats.sample_interval_ms, 1_000);
        assert_eq!(stats.session_elapsed_ms, 2_000);
        assert_eq!(stats.transport_sent_bps, 10_000_000);
        assert_eq!(stats.video_encoded_bps, 8_000_000);
        assert_eq!(stats.loss_permille, 10);
        assert_eq!(stats.encode_us_avg, 5_000);
        assert_eq!(stats.bitrate_target_bps, 9_000_000);
        assert_eq!(stats.bitrate_applied_bps, 8_000_000);
        assert_eq!(stats.bitrate_ceiling_bps, 10_000_000);
        assert_eq!(stats.rtt_us, 4_500);
        assert_eq!(stats.lost_packets_total, 12);
        assert_eq!(stats.video_frames_queue_dropped_total, 1);
        assert_eq!(stats.fec_parity_percent, Some(20));

        // No time elapsed, nothing sent, counters reset: never divides by zero or underflows.
        let idle = sample("fp", "addr", None, &current, &counters(2_000));
        assert_eq!(
            (
                idle.transport_sent_bps,
                idle.loss_permille,
                idle.encode_us_avg
            ),
            (0, 0, 0)
        );
        let saturated = LiveCounters {
            sent_packets: u64::MAX,
            lost_packets: u64::MAX,
            ..counters(1_000)
        };
        assert_eq!(
            sample("fp", "addr", None, &counters(0), &saturated).loss_permille,
            1000
        );
    }

    #[test]
    fn snapshot_is_versioned_and_uses_unit_suffixed_camel_case() {
        let board = StatusBoard::default();
        board.publish_session(sample("fp", "addr", None, &counters(0), &counters(1_000)));
        let json = serde_json::to_value(board.snapshot()).unwrap();
        assert_eq!(json["version"], HOST_STATUS_VERSION);
        assert_eq!(json["phase"], "starting");
        let session = &json["sessions"][0];
        for field in [
            "bitrateTargetBps",
            "bitrateAppliedBps",
            "videoEncodedBps",
            "transportSentBps",
            "rttUs",
            "lossPermille",
            "encodeUsAvg",
            "sampleIntervalMs",
            "videoFramesSentTotal",
            "videoFramesQueueDroppedTotal",
        ] {
            assert!(session.get(field).is_some(), "missing {field}");
        }
        let decoded: HostStatusSnapshot = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, board.snapshot());
    }

    #[test]
    fn receiver_fec_report_is_null_unless_negotiated() {
        let report = FecReceiveReport {
            frames_intact: 90,
            frames_recovered: 7,
            recovered_shards: 11,
            frames_unrecoverable: 2,
            unrecoverable_shards: 3,
            late_frames: 1,
        };
        let base = sample("fp", "addr", Some(20), &counters(0), &counters(1_000));

        let legacy = base
            .clone()
            .with_receiver_fec(DirectNegotiation::V1, Some(report));
        let json = serde_json::to_value(&legacy).unwrap();
        assert_eq!(json["protocolVersion"], 1);
        assert_eq!(json["receiverFecReportNegotiated"], false);
        for field in [
            "receiverFecFramesIntactTotal",
            "receiverFecFramesRecoveredTotal",
            "receiverFecRecoveredShardsTotal",
            "receiverFecFramesUnrecoverableTotal",
            "receiverFecUnrecoverableShardsTotal",
            "receiverFecLateFramesTotal",
        ] {
            assert!(json[field].is_null(), "{field} must be null on protocol 1");
        }

        let without_bit = DirectNegotiation {
            protocol_version: 2,
            capabilities: DirectCapabilities::NONE,
        };
        let none = base.clone().with_receiver_fec(without_bit, Some(report));
        assert!(!none.receiver_fec_report_negotiated);
        assert_eq!(none.receiver_fec_frames_recovered_total, None);

        let agreed = DirectNegotiation {
            protocol_version: 2,
            capabilities: DirectCapabilities::FEC_RECEIVE_REPORT,
        };
        let waiting = base.clone().with_receiver_fec(agreed, None);
        assert!(waiting.receiver_fec_report_negotiated);
        assert_eq!(waiting.receiver_fec_frames_intact_total, None);

        let reported = base.with_receiver_fec(agreed, Some(report));
        let json = serde_json::to_value(&reported).unwrap();
        assert_eq!(json["protocolVersion"], 2);
        assert_eq!(json["receiverFecFramesIntactTotal"], 90);
        assert_eq!(json["receiverFecFramesRecoveredTotal"], 7);
        assert_eq!(json["receiverFecRecoveredShardsTotal"], 11);
        assert_eq!(json["receiverFecFramesUnrecoverableTotal"], 2);
        assert_eq!(json["receiverFecUnrecoverableShardsTotal"], 3);
        assert_eq!(json["receiverFecLateFramesTotal"], 1);
        let decoded: SessionLiveStats = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, reported);
    }

    #[tokio::test]
    async fn subscribers_see_sessions_failures_and_deduplicated_warnings() {
        let board = StatusBoard::default();
        let mut updates = board.subscribe();
        board.publish_session(sample("b", "x", None, &counters(0), &counters(1_000)));
        board.publish_session(sample("a", "x", None, &counters(0), &counters(1_000)));
        board.publish_session(sample("b", "y", None, &counters(0), &counters(2_000)));
        updates.changed().await.unwrap();
        let sessions = updates.borrow_and_update().sessions.clone();
        assert_eq!(
            sessions
                .iter()
                .map(|s| (s.peer_fingerprint.as_str(), s.remote_address.as_str()))
                .collect::<Vec<_>>(),
            [("a", "x"), ("b", "y")]
        );
        board.end_session("a");
        assert_eq!(board.snapshot().sessions.len(), 1);

        let missing = HostIssue::new(HostErrorCode::GamepadDriverMissing, "ViGEmBus");
        assert!(board.warn(missing.clone()));
        assert!(!board.warn(missing), "one warning per code");
        board.serving();
        assert_eq!(board.snapshot().phase, HostPhase::Serving);
        board.fail(HostIssue::bind("bind 0.0.0.0:47990 (os error 10048)"));
        updates.changed().await.unwrap();
        let status = updates.borrow_and_update().clone();
        assert_eq!(status.phase, HostPhase::Failed);
        assert_eq!(status.failure.unwrap().code, HostErrorCode::PortInUse);
        assert!(status.sessions.is_empty());
        assert_eq!(status.warnings.len(), 1);
    }

    #[test]
    fn bind_errors_are_classified_and_issues_render_their_code() {
        assert_eq!(
            HostIssue::bind("通常每个套接字地址只允许使用一次。 (os error 10048)").code,
            HostErrorCode::PortInUse
        );
        assert_eq!(
            HostIssue::bind(
                "以一种访问权限不允许的方式做了一个访问套接字的尝试。 (os error 10013)"
            )
            .code,
            HostErrorCode::PortUnavailable
        );
        assert_eq!(
            HostIssue::bind("tls config").code,
            HostErrorCode::StartupFailed
        );
        let text = HostIssue::new(HostErrorCode::StateLocked, "in use").to_string();
        assert_eq!(
            text,
            "另一个主机进程正在使用此文件夹（state-locked）：in use"
        );
        assert_eq!(
            serde_json::to_value(HostErrorCode::GamepadDriverMissing).unwrap(),
            "gamepad-driver-missing"
        );
    }

    #[test]
    fn version_2_fields_are_appended_and_old_snapshots_still_decode() {
        assert_eq!(HOST_STATUS_VERSION, 2);
        let stats = sample("fp", "addr", None, &counters(0), &counters(1_000))
            .with_device_name(Some("Pixel 8".to_owned()));
        // Struct order is the wire order: the new field comes after every version 1 field.
        let text = serde_json::to_string(&stats).unwrap();
        assert!(
            text.contains(
                r#""receiverFecLateFramesTotal":null,"deviceName":"Pixel 8","videoWidth""#
            ),
            "appended after the version 1 fields: {text}"
        );
        let json = serde_json::to_value(&stats).unwrap();
        assert_eq!(json["deviceName"], "Pixel 8");
        let unknown = sample("fp", "addr", None, &counters(0), &counters(1_000));
        assert!(serde_json::to_value(&unknown).unwrap()["deviceName"].is_null());

        // A version 1 snapshot (no encoder, no deviceName) still decodes.
        let mut old = serde_json::to_value(HostStatusSnapshot {
            sessions: vec![unknown.clone()],
            ..HostStatusSnapshot::default()
        })
        .unwrap();
        old.as_object_mut().unwrap().remove("encoder");
        old["sessions"][0]
            .as_object_mut()
            .unwrap()
            .remove("deviceName");
        old["version"] = 1.into();
        let decoded: HostStatusSnapshot = serde_json::from_value(old).unwrap();
        assert_eq!(decoded.encoder, None);
        assert_eq!(decoded.sessions[0].device_name, None);
    }

    #[test]
    fn bitrate_reason_is_live_only_and_optional_in_older_snapshots() {
        let mut stats = sample("fp", "addr", None, &counters(0), &counters(1_000));
        assert_eq!(stats.bitrate_reduction_reason, None);
        stats.bitrate_reduction_reason = Some("network-delay".to_owned());
        let board = StatusBoard::default();
        board.publish_session(stats);
        let snapshot = board.snapshot();
        let mut json = serde_json::to_value(&snapshot).unwrap();
        let session = &mut json["sessions"][0];
        assert_eq!(session["bitrateReductionReason"], "network-delay");
        session
            .as_object_mut()
            .unwrap()
            .remove("bitrateReductionReason");
        let old: HostStatusSnapshot = serde_json::from_value(json).unwrap();
        assert_eq!(old.sessions[0].bitrate_reduction_reason, None);
        assert_eq!(old.runtime_facts(), snapshot.runtime_facts());
    }

    #[test]
    fn session_video_fields_are_appended_and_reach_the_runtime_facts() {
        let stats = sample("fp", "addr", None, &counters(0), &counters(1_000))
            .with_device_name(Some("Pixel 8".to_owned()))
            .with_video(1920, 1080, 60, Some("h264"));
        let text = serde_json::to_string(&stats).unwrap();
        assert!(
            text.contains(
                r#""deviceName":"Pixel 8","videoWidth":1920,"videoHeight":1080,"videoFps":60,"videoCodec":"h264","measuredWindowMs""#
            ),
            "appended after deviceName: {text}"
        );
        let unknown =
            serde_json::to_value(sample("fp", "a", None, &counters(0), &counters(1))).unwrap();
        for field in ["videoWidth", "videoHeight", "videoFps", "videoCodec"] {
            assert!(unknown[field].is_null(), "{field} null until set");
        }
        // A snapshot from before these fields decodes with them as None.
        let mut old = serde_json::to_value(&stats).unwrap();
        for field in ["videoWidth", "videoHeight", "videoFps", "videoCodec"] {
            old.as_object_mut().unwrap().remove(field);
        }
        let decoded: SessionLiveStats = serde_json::from_value(old).unwrap();
        assert_eq!(
            (decoded.video_width, decoded.video_fps, decoded.video_codec),
            (None, None, None)
        );
        assert_eq!(decoded.device_name.as_deref(), Some("Pixel 8"));

        let board = StatusBoard::default();
        assert_eq!(board.snapshot().runtime_facts().sessions, Some(Vec::new()));
        board.publish_session(stats.clone());
        let before = board.snapshot().runtime_facts();
        assert_eq!(
            before.sessions,
            Some(vec![SessionMedia {
                peer_fingerprint: "fp".to_owned(),
                device_name: Some("Pixel 8".to_owned()),
                video_width: Some(1920),
                video_height: Some(1080),
                video_fps: Some(60),
                video_codec: Some("h264".to_owned()),
            }])
        );
        // A later sample of the same session leaves the facts (and runtime.json) unchanged.
        board.publish_session(
            sample("fp", "addr", Some(20), &counters(1_000), &counters(2_000))
                .with_device_name(Some("Pixel 8".to_owned()))
                .with_video(1920, 1080, 60, Some("h264")),
        );
        assert_eq!(board.snapshot().runtime_facts(), before);
        board.end_session("fp");
        assert_eq!(board.snapshot().runtime_facts().sessions, Some(Vec::new()));
        // runtime.json of an earlier host has no sessions.
        let facts: RuntimeFacts =
            serde_json::from_str(r#"{"warnings":[],"encoder":null}"#).unwrap();
        assert_eq!(facts.sessions, None);
    }

    #[test]
    fn measured_rates_use_a_five_second_window_and_start_null() {
        let at = |ms: u64, frames: u64, bytes: u64| LiveCounters {
            encoded_frames: frames,
            encoded_bytes: bytes,
            ..counters(ms)
        };
        let mut window = MeasuredWindow::default();
        assert_eq!(window.rates(), (None, None, None), "no sample");
        window.push(&at(0, 0, 0));
        assert_eq!(
            window.rates(),
            (None, None, None),
            "one point is no interval"
        );
        let stats = sample("fp", "a", None, &at(0, 0, 0), &at(0, 0, 0)).with_measured(&window);
        let json = serde_json::to_value(&stats).unwrap();
        for field in [
            "measuredWindowMs",
            "measuredEncodeFps",
            "measuredBitrateKbps",
        ] {
            assert!(json[field].is_null(), "{field}");
        }
        // 1 s in: 59 frames, 1.25 MB → 10 000 kbit/s.
        window.push(&at(1_000, 59, 1_250_000));
        assert_eq!(window.rates(), (Some(1_000), Some(59.0), Some(10_000)));
        // Ten more seconds at 60 fps and 8 Mbit/s: only the last 5 s count.
        for second in 2..=11u64 {
            window.push(&at(
                second * 1_000,
                59 + (second - 1) * 60,
                1_250_000 + (second - 1) * 1_000_000,
            ));
        }
        assert_eq!(window.rates(), (Some(5_000), Some(60.0), Some(8_000)));
        // A late tick widens the span a little instead of shrinking the window.
        window.push(&at(12_400, 59 + 11 * 60 + 24, 1_250_000 + 11_400_000));
        let (span, fps, _) = window.rates();
        assert_eq!(span, Some(5_400));
        assert_eq!(fps, Some(60.0));
        let stats =
            sample("fp", "a", None, &at(11_000, 0, 0), &at(12_400, 0, 0)).with_measured(&window);
        assert_eq!(stats.measured_window_ms, Some(5_400));
        assert_eq!(stats.measured_bitrate_kbps, Some(8_000));
        // Clock reset (should not happen) starts the window over instead of panicking.
        window.push(&at(10, 1, 1));
        assert_eq!(window.rates(), (None, None, None));
    }

    #[test]
    fn dropped_and_skipped_totals_add_up_the_existing_counters() {
        let current = LiveCounters {
            frames_abandoned: 4,
            queue_dropped: 3,
            discarded_before_key: 2,
            skipped_ticks: 7,
            ..counters(1_000)
        };
        let stats = sample("fp", "a", None, &counters(0), &current);
        assert_eq!(stats.measured_dropped_frames_total, Some(9));
        assert_eq!(
            stats.measured_dropped_frames_total.unwrap(),
            stats.video_frames_queue_dropped_total + stats.video_frames_abandoned_total + 2
        );
        assert_eq!(stats.measured_skipped_frames_total, Some(7));
        let text = serde_json::to_string(&stats).unwrap();
        assert!(
            text.ends_with(
                r#""videoCodec":null,"measuredWindowMs":null,"measuredEncodeFps":null,"measuredBitrateKbps":null,"measuredDroppedFramesTotal":9,"measuredSkippedFramesTotal":7}"#
            ),
            "appended after videoCodec: {text}"
        );
        // Snapshots from before these fields decode with them as None.
        let mut old = serde_json::to_value(&stats).unwrap();
        for field in [
            "measuredWindowMs",
            "measuredEncodeFps",
            "measuredBitrateKbps",
            "measuredDroppedFramesTotal",
            "measuredSkippedFramesTotal",
        ] {
            old.as_object_mut().unwrap().remove(field);
        }
        let decoded: SessionLiveStats = serde_json::from_value(old).unwrap();
        assert_eq!(decoded.measured_dropped_frames_total, None);
        assert_eq!(decoded.measured_encode_fps, None);
    }

    #[test]
    fn encoder_is_null_until_a_session_opens_one_and_cleared_on_failure() {
        let board = StatusBoard::default();
        let json = serde_json::to_value(board.snapshot()).unwrap();
        assert!(json["encoder"].is_null(), "null before the first session");
        let nvenc = EncoderStatus {
            name: "NVIDIA H.264 Encoder MFT".to_owned(),
            hardware: true,
        };
        assert!(board.set_encoder(nvenc.clone()));
        assert!(!board.set_encoder(nvenc.clone()), "unchanged");
        let json = serde_json::to_value(board.snapshot()).unwrap();
        assert_eq!(json["encoder"]["name"], "NVIDIA H.264 Encoder MFT");
        assert_eq!(json["encoder"]["hardware"], true);
        board.publish_session(sample("fp", "addr", None, &counters(0), &counters(1)));
        board.end_session("fp");
        assert_eq!(
            board.snapshot().encoder,
            Some(nvenc),
            "kept after the session"
        );
        assert_eq!(
            board.snapshot().runtime_facts().encoder,
            board.snapshot().encoder
        );
        board.fail(HostIssue::new(HostErrorCode::StartupFailed, "x"));
        assert_eq!(board.snapshot().encoder, None);
    }

    #[test]
    fn stopped_snapshot_has_the_stopped_phase_and_nothing_live() {
        let json = serde_json::to_value(HostStatusSnapshot::stopped()).unwrap();
        assert_eq!(json["phase"], "stopped");
        assert_eq!(json["version"], HOST_STATUS_VERSION);
        assert!(json["failure"].is_null() && json["encoder"].is_null());
        assert_eq!(json["sessions"], serde_json::json!([]));
        assert_eq!(json["warnings"], serde_json::json!([]));
    }

    #[test]
    fn gamepad_reasons_separate_flag_driver_and_other_failures() {
        assert_eq!(
            GamepadProbe::assess(None),
            (Some(GamepadUnavailableReason::DisabledByFlag), None)
        );
        assert_eq!(
            GamepadProbe::assess(Some(&GamepadProbe::Available)),
            (None, None)
        );
        let (reason, warning) =
            GamepadProbe::assess(Some(&GamepadProbe::DriverMissing("bus not found".into())));
        assert_eq!(reason, Some(GamepadUnavailableReason::DriverMissing));
        assert_eq!(warning.unwrap().code, HostErrorCode::GamepadDriverMissing);
        let (reason, warning) =
            GamepadProbe::assess(Some(&GamepadProbe::Failed("bus version mismatch".into())));
        assert_eq!(reason, Some(GamepadUnavailableReason::Other));
        assert_eq!(warning.unwrap().code, HostErrorCode::GamepadUnavailable);
        for (reason, text) in [
            (GamepadUnavailableReason::DriverMissing, "driver-missing"),
            (GamepadUnavailableReason::DisabledByFlag, "disabled-by-flag"),
            (GamepadUnavailableReason::Other, "other"),
        ] {
            assert_eq!(serde_json::to_value(reason).unwrap(), text);
        }
    }
}
