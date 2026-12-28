//! Receiver-side measurements for the streaming HUD.
//!
//! Everything here is measured on the phone at the media sink, after transport reassembly:
//! a video access unit counts when the transport hands it to Lunet, and its size is the
//! reassembled payload (no QUIC, FEC or fragment headers). Nothing here is a host-side value.
//! Network RTT, the negotiated `lunet-direct` version and FEC recovery counts live on the
//! concrete transport session and are not reachable through `StreamClientSession`, so this
//! module never reports them; the HUD shows them as unavailable.

use lunet_stream_protocol::{SofaChannel, SofaVideoMode};
use lunet_stream_transport::{ClientLinkStats, MediaFrameLoss};
use std::collections::VecDeque;

/// Sliding window for the receive rates and recent loss counts.
pub(crate) const RECEIVE_WINDOW_MS: u64 = 2_000;
/// Shorter spans than this report no rate instead of a noisy one.
const MIN_RATE_SPAN_MS: u64 = 500;

#[derive(Debug, Default)]
pub(crate) struct ReceiveMeter {
    /// `(arrival_ms, payload_bytes)` of video access units inside the window.
    arrivals: VecDeque<(u64, u64)>,
    /// `(loss_ms, unrecoverable)` of video losses inside the window.
    losses: VecDeque<(u64, bool)>,
    first_arrival_ms: Option<u64>,
    video_frames: u64,
    video_bytes: u64,
    unrecoverable_frames: u64,
    late_frames: u64,
}

/// One receiver reading. `None` rates mean "not enough data yet", never zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReceiveSnapshot {
    /// Span the rates were computed over (at most [`RECEIVE_WINDOW_MS`]).
    pub window_ms: u64,
    pub video_fps_x10: Option<u64>,
    pub video_kbps: Option<u64>,
    pub video_frames: u64,
    pub video_bytes: u64,
    /// Frames the transport gave up on with fragments missing (FEC could not rebuild them).
    pub unrecoverable_frames: u64,
    /// Frames that were complete but arrived after a newer frame and were discarded.
    pub late_frames: u64,
    pub window_unrecoverable_frames: u64,
    pub window_late_frames: u64,
}

impl ReceiveMeter {
    pub fn record_video_frame(&mut self, at_ms: u64, payload_bytes: usize) {
        let bytes = payload_bytes as u64;
        self.first_arrival_ms.get_or_insert(at_ms);
        self.video_frames = self.video_frames.saturating_add(1);
        self.video_bytes = self.video_bytes.saturating_add(bytes);
        self.arrivals.push_back((at_ms, bytes));
        self.prune(at_ms);
    }

    /// Audio losses are ignored: the HUD reports video frames only.
    pub fn record_loss(&mut self, at_ms: u64, loss: &MediaFrameLoss) {
        if loss.channel != SofaChannel::Video {
            return;
        }
        let unrecoverable = loss.received_fragments < loss.fragment_count;
        if unrecoverable {
            self.unrecoverable_frames = self.unrecoverable_frames.saturating_add(1);
        } else {
            self.late_frames = self.late_frames.saturating_add(1);
        }
        self.losses.push_back((at_ms, unrecoverable));
        self.prune(at_ms);
    }

    fn prune(&mut self, now_ms: u64) {
        let keep = |at: u64| at.saturating_add(RECEIVE_WINDOW_MS) > now_ms;
        while self.arrivals.front().is_some_and(|&(at, _)| !keep(at)) {
            self.arrivals.pop_front();
        }
        while self.losses.front().is_some_and(|&(at, _)| !keep(at)) {
            self.losses.pop_front();
        }
    }

    pub fn snapshot(&mut self, now_ms: u64) -> ReceiveSnapshot {
        self.prune(now_ms);
        let span = self
            .first_arrival_ms
            .map(|first| now_ms.saturating_sub(first).min(RECEIVE_WINDOW_MS))
            .unwrap_or(0);
        let rated = span >= MIN_RATE_SPAN_MS;
        let frames = self.arrivals.len() as u64;
        let bytes: u64 = self.arrivals.iter().map(|&(_, bytes)| bytes).sum();
        let window_unrecoverable = self.losses.iter().filter(|&&(_, lost)| lost).count() as u64;
        ReceiveSnapshot {
            window_ms: span,
            video_fps_x10: rated.then(|| frames * 10_000 / span),
            // bits per millisecond equals kilobits per second.
            video_kbps: rated.then(|| bytes.saturating_mul(8) / span),
            video_frames: self.video_frames,
            video_bytes: self.video_bytes,
            unrecoverable_frames: self.unrecoverable_frames,
            late_frames: self.late_frames,
            window_unrecoverable_frames: window_unrecoverable,
            window_late_frames: self.losses.len() as u64 - window_unrecoverable,
        }
    }
}

/// Ingress and playback counters read next to the meter; all measured on the phone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LocalPlaybackReading {
    pub mode: Option<SofaVideoMode>,
    /// Frames the receive queue discarded (queue pressure, key-frame wait, transport loss,
    /// decoder reset); see `LunetVideoIngressStats`.
    pub ingress_dropped_frames: u64,
    pub queue_pressure_dropped_frames: u64,
    pub keyframe_wait_dropped_frames: u64,
    pub transport_loss_dropped_frames: u64,
    pub decoder_reset_dropped_frames: u64,
    /// Decoder output cadence (`PlaybackCadence::fps_x100`).
    pub decoded_fps_x100: Option<u32>,
    /// Surface presentation cadence (`PlaybackCadence::fps_x100`).
    pub presented_fps_x100: Option<u32>,
}

/// Space-separated `key=value` line read by the Kotlin HUD model. An unavailable value is
/// omitted, never written as zero. `failure` carries a [`crate::playback_feedback::stream_failure`]
/// code once the session failed.
pub(crate) fn hud_line(
    receive: &ReceiveSnapshot,
    local: &LocalPlaybackReading,
    link: Option<&ClientLinkStats>,
    failure: Option<&str>,
) -> String {
    let mut out = vec!["v=1".to_owned()];
    if let Some(mode) = local.mode {
        out.push(format!("width={}", mode.width));
        out.push(format!("height={}", mode.height));
        out.push(format!("mode_fps={}", mode.fps));
        out.push(format!("codec={}", mode.codec.label()));
    }
    out.push(format!("rx_window_ms={}", receive.window_ms));
    if let Some(fps) = receive.video_fps_x10 {
        out.push(format!("rx_fps_x10={fps}"));
    }
    if let Some(kbps) = receive.video_kbps {
        out.push(format!("rx_kbps={kbps}"));
    }
    out.push(format!("rx_frames={}", receive.video_frames));
    out.push(format!("rx_bytes={}", receive.video_bytes));
    out.push(format!("rx_unrecoverable={}", receive.unrecoverable_frames));
    out.push(format!("rx_late={}", receive.late_frames));
    out.push(format!(
        "rx_window_unrecoverable={}",
        receive.window_unrecoverable_frames
    ));
    out.push(format!("rx_window_late={}", receive.window_late_frames));
    out.push(format!("ingress_dropped={}", local.ingress_dropped_frames));
    out.push(format!(
        "drop_queue={}",
        local.queue_pressure_dropped_frames
    ));
    out.push(format!(
        "drop_keyframe_wait={}",
        local.keyframe_wait_dropped_frames
    ));
    out.push(format!(
        "drop_transport_loss={}",
        local.transport_loss_dropped_frames
    ));
    out.push(format!(
        "drop_decoder_reset={}",
        local.decoder_reset_dropped_frames
    ));
    if let Some(fps) = local.decoded_fps_x100 {
        out.push(format!("decoded_fps_x100={fps}"));
    }
    if let Some(fps) = local.presented_fps_x100 {
        out.push(format!("presented_fps_x100={fps}"));
    }
    if let Some(link) = link {
        push_link(&mut out, link);
    }
    if let Some(code) = failure {
        out.push(format!("failure={code}"));
    }
    out.join(" ")
}

/// Transport-side figures (`StreamClientSession::link_stats`): `rtt_us`, `lost_packets`,
/// `sent_packets`, `proto`, `caps`, `fec_intact`, `fec_recovered`; the host's live stats as
/// `host_*` (capability `HOST_LIVE_STATS`) and its warning codes as a comma list in
/// `host_warnings` (capability `HOST_WARNINGS`; present but empty when the host has none).
fn push_link(out: &mut Vec<String>, link: &ClientLinkStats) {
    let mut put = |key: &str, value: Option<u64>| {
        if let Some(value) = value {
            out.push(format!("{key}={value}"));
        }
    };
    put("rtt_us", link.rtt_micros);
    put("lost_packets", link.lost_packets);
    put("sent_packets", link.sent_packets);
    put("proto", link.protocol_version.map(u64::from));
    put("caps", link.capabilities);
    put("fec_intact", link.fec_frames_intact);
    put("fec_recovered", link.fec_frames_recovered);
    if let Some(host) = &link.host_live {
        put("host_window_ms", host.window_ms);
        put("host_fps_x100", host.encode_fps_x100);
        put("host_kbps", host.bitrate_kbps);
        put("host_dropped", host.dropped_frames_total);
        put("host_skipped", host.skipped_frames_total);
    }
    if let Some(codes) = &link.host_warnings {
        // Codes are kebab-case ids; anything else would break the line format.
        let codes: Vec<&str> = codes
            .iter()
            .map(String::as_str)
            .filter(|code| {
                !code.is_empty()
                    && code.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            })
            .collect();
        out.push(format!("host_warnings={}", codes.join(",")));
    }
}

#[cfg(test)]
#[path = "stream_receive_stats_tests.rs"]
mod tests;
