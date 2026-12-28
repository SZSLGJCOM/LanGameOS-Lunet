//! Bounded host-side rate control from QUIC measurements and negotiated receiver reports.
//! The receiver ceiling, including the FEC share, remains a hard encoder target ceiling.

use std::time::{Duration, Instant};

use lunet_stream_protocol::{OPUS_AUDIO_HEADER_LEN, OpusFrameDuration, SofaVideoMode};
use lunet_stream_transport::direct_wire::{
    FEC_HEADER_BYTES, FecReceiveReport, MAX_FEC_FRAME_BYTES, MEDIA_HEADER_BYTES,
    MIN_FEC_SHARD_BYTES, PLAYBACK_REPORT_MAX_AGE, PlaybackReceiveReport,
};

pub const OPUS_BITRATE_BPS: u32 = 128_000;
const MIN_VIDEO_BPS: u32 = 500_000;

/// Nominal media bytes only. Opus VBR and QUIC/IP overhead vary at runtime.
/// Each audio packet fits one data shard and therefore has one parity copy.
pub fn audio_media_bps(duration: OpusFrameDuration, fec: bool) -> u32 {
    let packets = 1_000_000 / duration.duration_us() as usize;
    let payload = (OPUS_BITRATE_BPS as usize).div_ceil(8 * packets) + OPUS_AUDIO_HEADER_LEN;
    let bytes = if fec {
        (payload.max(MIN_FEC_SHARD_BYTES) + FEC_HEADER_BYTES) * 2
    } else {
        payload + MEDIA_HEADER_BYTES
    };
    (bytes * 8 * packets) as u32
}

#[derive(Clone, Copy, Default)]
pub struct NetworkSample {
    pub sent_packets: u64,
    pub lost_packets: u64,
    pub congestion_events: u64,
    pub abandoned_frames: u64,
    pub fec_receive: Option<(FecReceiveReport, Instant)>,
    pub rtt: Duration,
    pub min_rtt: Duration,
}

impl NetworkSample {
    /// Compare adjacent reports only. Corrected shards, cumulative counters from an
    /// earlier interval, and old reports redisplayed by the status board are not losses.
    fn new_fec_losses(&self, previous: &Self, now: Instant) -> bool {
        let (Some((report, at)), Some((old, before))) = (self.fec_receive, previous.fec_receive)
        else {
            return false;
        };
        at > before
            && at.duration_since(before) <= PLAYBACK_REPORT_MAX_AGE
            && now.saturating_duration_since(at) <= PLAYBACK_REPORT_MAX_AGE
            && report.frames_unrecoverable >= old.frames_unrecoverable
            && report.late_frames >= old.late_frames
            && (report.frames_unrecoverable > old.frames_unrecoverable
                || report.late_frames > old.late_frames)
    }
}

pub struct BitrateController {
    ceiling: u32,
    floor: u32,
    mode_floor: u32,
    target: u32,
    previous: NetworkSample,
    healthy_samples: u8,
    playback: Option<PlaybackFeedback>,
    pending: Option<Pressure>,
    last_reduction: Option<Pressure>,
    fec_frames: Option<FrameSizes>,
}

/// The reliable fallback can acknowledge every frame with zero QUIC loss
/// while blocking capture for multiple periods. Measure the actual video
/// envelopes, excluding recovery frames and one scene cut per interval.
#[derive(Default)]
struct FrameSizes {
    largest: usize,
    second: usize,
    startup: u32,
}

impl FrameSizes {
    fn sample(&mut self, bytes: usize) {
        self.second = self.second.max(bytes.min(self.largest));
        self.largest = self.largest.max(bytes);
    }

    fn take_peak(&mut self) -> usize {
        self.largest = 0;
        std::mem::take(&mut self.second)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pressure {
    Loss,
    Delay,
    Deadline,
    Unrecoverable,
    DecodeFault,
    DecodeQueue,
    Presentation,
    FrameSize,
}

impl Pressure {
    fn label(self) -> &'static str {
        match self {
            Self::Loss => "network-loss",
            Self::Delay => "network-delay",
            Self::Deadline => "send-deadline",
            Self::Unrecoverable => "receiver-loss",
            Self::DecodeFault => "decode-fault",
            Self::DecodeQueue => "decode-queue",
            Self::Presentation => "presentation-drop",
            Self::FrameSize => "fec-frame-size",
        }
    }
}

impl BitrateController {
    pub fn new(ceiling: u32, initial: NetworkSample, playback_session_id: Option<u64>) -> Self {
        let ceiling = ceiling.max(1);
        Self {
            ceiling,
            floor: ceiling.min(MIN_VIDEO_BPS),
            mode_floor: 0,
            target: ceiling,
            previous: initial,
            healthy_samples: 0,
            pending: None,
            last_reduction: None,
            fec_frames: None,
            playback: playback_session_id.map(|session_id| PlaybackFeedback {
                session_id,
                previous: None,
            }),
        }
    }

    pub fn reduction_reason(&self) -> Option<&'static str> {
        self.last_reduction.map(Pressure::label)
    }

    pub fn target(&self) -> u32 {
        self.target
    }

    pub fn ceiling(&self) -> u32 {
        self.ceiling
    }

    /// Use the committed encoder mode, never dimensions from an asynchronous
    /// receiver report. Half of the 1440p60 preset's 32.56 Mbps video share
    /// is about 1 bit per 14 pixels. At 1440p60 that protects up to 15.8 Mbps.
    pub fn set_video_mode(&mut self, mode: SofaVideoMode) {
        self.mode_floor = (mode.pixel_rate() / 14) as u32;
    }

    /// Allow a 2x peak before we have a sample of this mode's motion.
    pub fn initial_fec_target(fps: u16) -> u32 {
        (MAX_FEC_FRAME_BYTES as u32 * 8 / 2).saturating_mul(u32::from(fps.max(1)))
    }

    pub fn start_fec_window(&mut self, fps: u16) {
        let startup = Self::initial_fec_target(fps);
        self.target = self.target.min(startup);
        self.fec_frames = Some(FrameSizes {
            startup,
            ..Default::default()
        });
    }

    pub fn observe_delta(&mut self, bytes: usize) {
        if let Some(sizes) = &mut self.fec_frames {
            sizes.sample(bytes);
        }
    }

    fn reduction_floor(&self, reason: Pressure) -> u32 {
        match reason {
            Pressure::DecodeFault
            | Pressure::DecodeQueue
            | Pressure::Presentation
            | Pressure::FrameSize => {
                // Keep the full adaptation range on constrained links (3 Mbps
                // before 20% FEC, at most 2.5 Mbps for video). Protect only half
                // of the additional budget. Playback pressure alone cannot undo
                // a lower target established by a network cut or a mode change.
                let budget = self.floor + self.ceiling.saturating_sub(2_500_000) / 2;
                self.mode_floor.clamp(self.floor, budget).min(self.target)
            }
            Pressure::Loss | Pressure::Delay | Pressure::Deadline | Pressure::Unrecoverable => {
                self.floor
            }
        }
    }

    /// A new configuration invalidates playback deltas. Do not erase congestion
    /// information on an ordinary format change or jump over a reduced path budget.
    pub fn target_for_ceiling(&self, ceiling: u32) -> u32 {
        if self.target == self.ceiling {
            ceiling
        } else {
            self.target.min(ceiling)
        }
    }

    pub fn reconfigure(&mut self, ceiling: u32) {
        let ceiling = ceiling.max(1);
        self.target = self.target_for_ceiling(ceiling);
        self.ceiling = ceiling;
        self.floor = ceiling.min(MIN_VIDEO_BPS);
        self.pending = None;
        self.healthy_samples = 0;
        if let Some(feedback) = &mut self.playback {
            feedback.previous = None;
        }
    }

    /// Called once per second. Network and receiver pressure cause one reduction together,
    /// so a healthy network cannot overwrite a receiver-driven reduction. Recovery needs
    /// three healthy intervals on both measured paths. Without negotiated playback reports,
    /// the original QUIC-only policy remains in force.
    pub fn observe(
        &mut self,
        sample: NetworkSample,
        report: Option<PlaybackReceiveReport>,
        now: Instant,
    ) -> Option<u32> {
        let sent = sample
            .sent_packets
            .saturating_sub(self.previous.sent_packets);
        let lost = sample
            .lost_packets
            .saturating_sub(self.previous.lost_packets);
        let delay = sample.rtt.saturating_sub(sample.min_rtt);
        let queue_growing = sent >= 20
            && !sample.min_rtt.is_zero()
            && delay > (sample.min_rtt / 2).max(Duration::from_millis(20));
        let congestion_event = sample.congestion_events > self.previous.congestion_events;
        let network = if sample.abandoned_frames > self.previous.abandoned_frames {
            Some(Pressure::Deadline)
        } else if sample.new_fec_losses(&self.previous, now) {
            Some(Pressure::Unrecoverable)
        } else if sent >= 20 && lost.saturating_mul(100) >= sent.saturating_mul(2) {
            Some(Pressure::Loss)
        } else if queue_growing && (congestion_event || delay >= Duration::from_millis(35)) {
            Some(Pressure::Delay)
        } else {
            None
        };
        self.previous = sample;
        let playback = self
            .playback
            .as_mut()
            .map(|feedback| feedback.observe(report, now))
            .unwrap_or(PlaybackState::Healthy);
        // An isolated Wi-Fi RTT excursion, congestion callback or single
        // Surface discard pauses growth; it takes a second interval to cut.
        // Unrepaired losses, a blocked decoder or an expired send act immediately.
        let soft = if queue_growing {
            Some(Pressure::Delay)
        } else if congestion_event {
            Some(Pressure::Loss)
        } else if playback == PlaybackState::IsolatedDrop {
            Some(Pressure::Presentation)
        } else {
            None
        };
        let confirmed = soft.filter(|_| self.pending == soft);
        // Confirmed congestion must still cut below the playback floor when
        // the receiver reports a full queue in the same interval.
        let peak = self.fec_frames.as_mut().map_or(0, FrameSizes::take_peak);
        let oversized = peak >= MAX_FEC_FRAME_BYTES * 3 / 4;
        let pressure = network
            .or(confirmed)
            .or(match playback {
                PlaybackState::Pressure(cause) => Some(cause),
                _ => None,
            })
            .or(oversized.then_some(Pressure::FrameSize));
        self.pending = soft;
        let next = if let Some(reason) = pressure {
            self.healthy_samples = 0;
            let reduced =
                ((u64::from(self.target) * 4 / 5) as u32).max(self.reduction_floor(reason));
            if reduced < self.target {
                self.last_reduction = Some(reason);
            }
            reduced
        } else if soft.is_none() && sent >= 20 && playback == PlaybackState::Healthy {
            self.healthy_samples = self.healthy_samples.saturating_add(1);
            if self.healthy_samples < 3 {
                return None;
            }
            // Probe conservatively once; sustained headroom allows one bounded
            // increase per second instead of waiting three seconds for every step.
            let step = if self.healthy_samples == 3 {
                self.target / 20
            } else {
                (self.target / 10).max(self.ceiling / 25)
            };
            // Leave hysteresis between the growth and cut thresholds. A
            // static desktop cannot prove that a higher rate fits in FEC.
            let limit = match &self.fec_frames {
                Some(_) if peak >= MAX_FEC_FRAME_BYTES * 3 / 5 => self.target,
                Some(sizes) if peak < MAX_FEC_FRAME_BYTES / 4 => sizes.startup.max(self.target),
                _ => self.ceiling,
            };
            self.target
                .saturating_add(step.max(100_000))
                .min(self.ceiling.min(limit))
        } else {
            self.healthy_samples = 0;
            return None;
        };
        if next == self.target {
            return None;
        }
        self.target = next;
        Some(next)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaybackState {
    Unknown,
    Healthy,
    IsolatedDrop,
    Pressure(Pressure),
}

struct PlaybackFeedback {
    session_id: u64,
    previous: Option<(PlaybackReceiveReport, Instant)>,
}

impl PlaybackFeedback {
    fn observe(&mut self, report: Option<PlaybackReceiveReport>, now: Instant) -> PlaybackState {
        let Some(report) = report.filter(|report| report.video_session_id == self.session_id)
        else {
            return PlaybackState::Unknown;
        };
        let Some((previous, observed_at)) = self.previous else {
            self.previous = Some((report, now));
            return PlaybackState::Unknown;
        };
        if report.sequence <= previous.sequence {
            return PlaybackState::Unknown;
        }
        self.previous = Some((report, now));
        // A long gap cannot describe current headroom. The next fresh interval establishes
        // whether playback is keeping up; old accumulated drops are not replayed as pressure.
        if now.saturating_duration_since(observed_at) > PLAYBACK_REPORT_MAX_AGE {
            return PlaybackState::Unknown;
        }
        let (
            Some(submitted),
            Some(decoded),
            Some(presented),
            Some(queue_drops),
            Some(present_drops),
            Some(faults),
        ) = (
            report
                .submitted_frames
                .checked_sub(previous.submitted_frames),
            report.decoded_frames.checked_sub(previous.decoded_frames),
            report
                .presented_frames
                .checked_sub(previous.presented_frames),
            report
                .queue_pressure_dropped_frames
                .checked_sub(previous.queue_pressure_dropped_frames),
            report
                .presentation_dropped_frames
                .checked_sub(previous.presentation_dropped_frames),
            report.decode_faults.checked_sub(previous.decode_faults),
        )
        else {
            return PlaybackState::Unknown;
        };
        if faults > 0 {
            return PlaybackState::Pressure(Pressure::DecodeFault);
        }
        if queue_drops > 0 {
            return PlaybackState::Pressure(Pressure::DecodeQueue);
        }
        if present_drops > 0 {
            return if present_drops == 1 && presented > 0 && presented.saturating_add(1) >= decoded
            {
                PlaybackState::IsolatedDrop
            } else {
                PlaybackState::Pressure(Pressure::Presentation)
            };
        }
        let (Some(decode_fps), Some(present_fps)) =
            (report.decode_fps_x100, report.present_fps_x100)
        else {
            return PlaybackState::Unknown;
        };
        // Never infer drops from target FPS, a static desktop, or absent/delayed Surface
        // callbacks. Positive recovery evidence needs measured cadence and real progress.
        // One in-flight frame may straddle an interval. Allow 10% cadence-window skew, but
        // sustained slower presentation or a growing pipeline must not trigger recovery.
        if submitted > 0
            && decoded > 0
            && presented > 0
            && decode_fps > 0
            && present_fps > 0
            && decoded.saturating_add(1) >= submitted
            && presented.saturating_add(1) >= decoded
            && u64::from(present_fps) * 10 >= u64::from(decode_fps) * 9
        {
            PlaybackState::Healthy
        } else {
            PlaybackState::Unknown
        }
    }
}

/// Encoder share of `ceiling` when FEC parity of `parity_percent` rides on top of the media, so
/// encoder bitrate plus parity stays near the ceiling. Small frames get at least one parity
/// datagram, so their real overhead can exceed the percentage.
pub fn fec_encoder_ceiling(ceiling: u32, parity_percent: Option<u8>) -> u32 {
    match parity_percent {
        Some(percent) => ((u64::from(ceiling) * 100 / (100 + u64::from(percent))) as u32).max(1),
        None => ceiling,
    }
}

pub fn session_ceiling(negotiated: u32, download_limit: Option<u64>) -> u32 {
    download_limit
        .filter(|limit| *limit > 0)
        .map(|limit| u64::from(negotiated).min(limit) as u32)
        .unwrap_or(negotiated)
        .max(1)
}

pub fn video_ceiling(aggregate_bps: u32, audio_bps: u32, parity_percent: Option<u8>) -> u32 {
    let video = aggregate_bps
        .saturating_sub(audio_bps)
        .max(aggregate_bps.min(MIN_VIDEO_BPS));
    fec_encoder_ceiling(video, parity_percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_ms_audio_reserves_actual_single_shard_overhead_before_video_parity() {
        let audio = audio_media_bps(OpusFrameDuration::Millis5, true);
        assert_eq!(audio, 2 * (256 + 35) * 8 * 200);
        assert_eq!(
            audio_media_bps(OpusFrameDuration::Millis20, false),
            (320 + 40 + 26) * 8 * 50
        );
        assert_eq!(video_ceiling(12_000_000, audio, Some(20)), 9_224_000);
        assert_eq!(video_ceiling(12_000_000, 0, Some(20)), 10_000_000);
        assert_eq!(video_ceiling(300_000, audio, None), 300_000);
    }

    #[test]
    fn post_fec_losses_reduce_once_and_stale_or_repaired_data_does_not_replay() {
        let start = Instant::now();
        let mut sample = NetworkSample::default();
        let mut controller = BitrateController::new(8_000_000, sample, None);
        let mut observe = |seconds, received, repaired, lost, late| {
            sample.sent_packets += 100;
            sample.fec_receive = Some((
                FecReceiveReport {
                    frames_recovered: repaired,
                    frames_unrecoverable: lost,
                    late_frames: late,
                    ..Default::default()
                },
                start + Duration::from_secs(received),
            ));
            controller.observe(sample, None, start + Duration::from_secs(seconds))
        };
        assert_eq!(observe(1, 1, 0, 10, 1), None);
        assert_eq!(observe(2, 2, 5, 10, 1), None);
        assert_eq!(observe(3, 3, 6, 11, 1), Some(6_400_000));
        assert_eq!(observe(4, 3, 6, 11, 1), None);
        assert_eq!(observe(5, 5, 6, 11, 2), Some(5_120_000));
        assert_eq!(observe(10, 10, 6, 45, 2), None);
        assert_eq!(observe(11, 11, 0, 0, 0), None);
    }

    #[test]
    fn loss_and_deadlines_reduce_rate_then_health_recovers_below_receiver_cap() {
        let mut sample = NetworkSample::default();
        let mut controller = BitrateController::new(8_000_000, sample, None);
        sample.sent_packets = 100;
        sample.lost_packets = 4;
        assert_eq!(
            controller.observe(sample, None, Instant::now()),
            Some(6_400_000)
        );
        sample.sent_packets += 100;
        sample.abandoned_frames = 1;
        assert_eq!(
            controller.observe(sample, None, Instant::now()),
            Some(5_120_000)
        );
        for _ in 0..2 {
            sample.sent_packets += 100;
            assert_eq!(controller.observe(sample, None, Instant::now()), None);
        }
        sample.sent_packets += 100;
        assert_eq!(
            controller.observe(sample, None, Instant::now()),
            Some(5_376_000)
        );
        for _ in 0..150 {
            sample.sent_packets += 100;
            controller.observe(sample, None, Instant::now());
        }
        assert_eq!(controller.target, 8_000_000);
        for _ in 0..80 {
            sample.congestion_events += 1;
            controller.observe(sample, None, Instant::now());
        }
        assert_eq!(controller.target, 500_000);
    }

    #[test]
    fn low_caps_are_preserved_and_idle_does_not_increase_rate() {
        assert_eq!(session_ceiling(8_000_000, Some(3_000_000)), 3_000_000);
        assert_eq!(session_ceiling(8_000_000, Some(u64::MAX)), 8_000_000);
        let mut controller = BitrateController::new(100_000, NetworkSample::default(), None);
        assert_eq!(
            controller.observe(
                NetworkSample {
                    congestion_events: 1,
                    ..Default::default()
                },
                None,
                Instant::now()
            ),
            None
        );
        for _ in 0..10 {
            assert_eq!(
                controller.observe(NetworkSample::default(), None, Instant::now()),
                None
            );
        }
        assert_eq!(controller.target, 100_000);
    }

    #[test]
    fn fec_parity_is_budgeted_inside_the_ceiling() {
        assert_eq!(fec_encoder_ceiling(12_000_000, None), 12_000_000);
        assert_eq!(fec_encoder_ceiling(12_000_000, Some(20)), 10_000_000);
        assert_eq!(fec_encoder_ceiling(1, Some(100)), 1);
    }

    #[test]
    fn rtt_queue_growth_is_feedback_even_without_declared_packet_loss() {
        let mut controller = BitrateController::new(4_000_000, NetworkSample::default(), None);
        assert_eq!(
            controller.observe(
                NetworkSample {
                    sent_packets: 100,
                    rtt: Duration::from_millis(45),
                    min_rtt: Duration::from_millis(10),
                    ..Default::default()
                },
                None,
                Instant::now()
            ),
            Some(3_200_000)
        );
    }

    #[test]
    fn wifi_jitter_holds_rate_then_persistent_delay_and_clean_recovery_are_bounded() {
        let mut controller = BitrateController::new(32_000_000, NetworkSample::default(), None);
        let mut sample = NetworkSample {
            min_rtt: Duration::from_millis(4),
            ..Default::default()
        };
        for delay in [26, 4, 26] {
            sample.sent_packets += 100;
            sample.rtt = Duration::from_millis(delay);
            assert_eq!(controller.observe(sample, None, Instant::now()), None);
        }
        sample.sent_packets += 100;
        assert_eq!(
            controller.observe(sample, None, Instant::now()),
            Some(25_600_000)
        );
        assert_eq!(controller.reduction_reason(), Some("network-delay"));
        controller.reconfigure(40_000_000);
        assert_eq!(controller.target(), 25_600_000);
        for _ in 0..9 {
            sample.sent_packets += 100;
            sample.rtt = sample.min_rtt;
            controller.observe(sample, None, Instant::now());
            assert!(controller.target() <= controller.ceiling());
        }
        assert_eq!(controller.target(), 40_000_000);
        controller.reconfigure(9_224_000);
        assert_eq!(controller.target(), 9_224_000);
    }

    #[test]
    fn isolated_congestion_indication_does_not_compound_repaired_link_loss() {
        let mut controller = BitrateController::new(8_000_000, NetworkSample::default(), None);
        let mut sample = NetworkSample {
            sent_packets: 1_000,
            congestion_events: 1,
            lost_packets: 1,
            ..Default::default()
        };
        assert_eq!(controller.observe(sample, None, Instant::now()), None);
        sample.sent_packets += 1_000;
        sample.congestion_events += 1;
        assert_eq!(
            controller.observe(sample, None, Instant::now()),
            Some(6_400_000)
        );
        assert_eq!(controller.reduction_reason(), Some("network-loss"));
    }
}

#[cfg(test)]
mod playback_tests;
