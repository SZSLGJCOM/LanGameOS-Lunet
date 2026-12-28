use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_OBSERVATIONS: usize = 120;
/// Expire local cadence independently of the capability-gated public report.
const PLAYBACK_EVIDENCE_FRESHNESS: Duration = Duration::from_secs(3);

/// Measured completion cadence, never decoder/GPU execution time. An absent
/// value means fewer than two usable timestamps, rather than a zero-duration stage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PlaybackCadence {
    pub samples: u16,
    pub fps_x100: u32,
    pub gap_p95_micros: u64,
    pub gap_p99_micros: u64,
    pub gap_max_micros: u64,
    pub freeze_events: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct PlaybackMeasurements {
    pub submitted_frames: u64,
    pub decoded_frames: u64,
    pub presented_frames: u64,
    pub presentation_dropped_frames: u64,
    pub decode_faults: u64,
    pub decoded_visible_size: Option<(u32, u32)>,
    pub decode_cadence: Option<PlaybackCadence>,
    pub present_cadence: Option<PlaybackCadence>,
}

#[derive(Default)]
struct CadenceWindow {
    times: VecDeque<u64>,
    last_observed: Option<Instant>,
}

impl CadenceWindow {
    fn record(&mut self, time_nanos: u64) {
        if self.times.back().is_some_and(|last| *last >= time_nanos) {
            // A clock regression or equal timestamps cannot prove cadence. Start
            // a new observation window; frame counters remain independently true.
            self.times.clear();
        }
        if self.times.len() == MAX_OBSERVATIONS + 1 {
            self.times.pop_front();
        }
        self.times.push_back(time_nanos);
        self.last_observed = Some(Instant::now());
    }

    fn snapshot(&self, now: Instant, frame_period: Duration) -> Option<PlaybackCadence> {
        let first = self.times.front()?;
        let last = self.times.back()?;
        let elapsed = last.checked_sub(*first)?;
        if self.times.len() < 2 || elapsed == 0 {
            return None;
        }
        // Delayed/batched callbacks do not prove that Surface stopped rendering.
        // Match the host's freshness policy: expire timing evidence instead of
        // converting a callback's absence into a fabricated render gap or 0 FPS.
        if now.saturating_duration_since(self.last_observed?)
            > PLAYBACK_EVIDENCE_FRESHNESS
        {
            return None;
        }
        let mut gaps = self
            .times
            .iter()
            .zip(self.times.iter().skip(1))
            .map(|(previous, next)| (next - previous).div_ceil(1_000))
            .collect::<Vec<_>>();
        gaps.sort_unstable();
        let percentile = |percent: usize| gaps[(gaps.len() * percent).div_ceil(100) - 1];
        let rate = (gaps.len() as u128 * 100_000_000_000u128) / u128::from(elapsed);
        let freeze_threshold = frame_period.as_micros().saturating_mul(8);
        Some(PlaybackCadence {
            samples: gaps.len() as u16,
            fps_x100: rate.min(u128::from(u32::MAX)) as u32,
            gap_p95_micros: percentile(95),
            gap_p99_micros: percentile(99),
            gap_max_micros: percentile(100),
            freeze_events: gaps
                .iter()
                .filter(|gap| u128::from(**gap) > freeze_threshold)
                .count() as u64,
        })
    }
}

/// One active MediaCodec/Surface owner's observations. JNI calls hold the owner's
/// mutex; this collector performs no I/O and never authorizes or opens a session.
/// All supplied completion times are from Android's monotonic nanosecond clock.
#[derive(Default)]
pub(crate) struct PlaybackFeedback {
    measurements: PlaybackMeasurements,
    decode_cadence: CadenceWindow,
    present_cadence: CadenceWindow,
    pending_outputs: VecDeque<i64>,
    closed: bool,
    closed_reason: Option<String>,
}

impl PlaybackFeedback {
    /// Call only after a successful queueInputBuffer for a non-CSD access unit.
    /// Removing an ingress frame or queuing codec configuration is not submission.
    pub fn record_submitted(&mut self) -> bool {
        if self.closed {
            return false;
        }
        self.measurements.submitted_frames = self.measurements.submitted_frames.saturating_add(1);
        true
    }

    /// Call for an actual non-CSD/non-EOS output before releasing it to Surface.
    /// Width and height come from the output format/crop, never the requested target.
    pub fn record_decoded(
        &mut self,
        presentation_time_us: i64,
        width: u32,
        height: u32,
        completion_time_nanos: u64,
    ) -> Result<(), String> {
        if self.closed {
            return Err(self
                .closed_reason
                .clone()
                .unwrap_or_else(|| "Playback feedback owner is closed".to_owned()));
        }
        if width == 0 || height == 0 {
            return Err("Decoded output has no visible-size evidence".to_owned());
        }
        if self.measurements.decoded_frames >= self.measurements.submitted_frames {
            return Err("Decoded output has no successful input submission".to_owned());
        }
        self.measurements.decoded_frames += 1;
        self.measurements.decoded_visible_size = Some((width, height));
        self.decode_cadence.record(completion_time_nanos);
        if self.pending_outputs.len() == MAX_OBSERVATIONS {
            // Delayed or missing callbacks do not prove a dropped decoded frame.
            // Bound correlation memory without feeding this eviction into pressure.
            self.pending_outputs.pop_front();
        }
        self.pending_outputs.push_back(presentation_time_us);
        Ok(())
    }

    /// Match each rendered callback to one real decoded output. Android may batch
    /// callbacks: use its supplied render timestamp, not callback arrival time.
    pub fn record_rendered(&mut self, presentation_time_us: i64, render_time_nanos: u64) -> bool {
        if self.closed {
            return false;
        }
        let Some(index) = self
            .pending_outputs
            .iter()
            .position(|pending| *pending == presentation_time_us)
        else {
            return false;
        };
        self.pending_outputs.remove(index);
        self.measurements.presented_frames = self.measurements.presented_frames.saturating_add(1);
        self.present_cadence.record(render_time_nanos);
        true
    }

    /// A successful MediaCodec release with render=false is an observed discard,
    /// unlike missing/batched Surface callbacks. Consume its correlation once.
    pub fn record_presentation_drop(&mut self, presentation_time_us: i64) -> bool {
        if self.closed {
            return false;
        }
        let Some(index) = self
            .pending_outputs
            .iter()
            .position(|pending| *pending == presentation_time_us)
        else {
            return false;
        };
        self.pending_outputs.remove(index);
        self.measurements.presentation_dropped_frames = self
            .measurements
            .presentation_dropped_frames
            .saturating_add(1);
        true
    }

    /// Only a real running MediaCodec failure belongs here. Cancellation, network
    /// closure, invalid Surface, and decoder-candidate rejection are separate facts.
    pub fn record_decoder_fault(&mut self) -> bool {
        if self.closed {
            return false;
        }
        self.measurements.decode_faults = self.measurements.decode_faults.saturating_add(1);
        true
    }

    pub fn discard_decoder_outputs(&mut self) {
        // Recovery fences old callbacks, including outputs already released to
        // Surface. Only an explicit render=false release proves a dropped frame.
        self.pending_outputs.clear();
    }

    /// Encoder generations cannot share output identities, dimensions or timing.
    /// Keep connection-lifetime counters monotonic for the host's delta consumer.
    pub fn begin_configuration(&mut self) {
        // Retiring correlations does not prove whether an already released
        // buffer reached the Surface before the old callback was fenced.
        self.pending_outputs.clear();
        self.measurements.decoded_visible_size = None;
        self.decode_cadence = CadenceWindow::default();
        self.present_cadence = CadenceWindow::default();
    }

    pub fn snapshot(&self, frame_period: Duration) -> PlaybackMeasurements {
        self.snapshot_at(Instant::now(), frame_period)
    }

    fn snapshot_at(&self, now: Instant, frame_period: Duration) -> PlaybackMeasurements {
        PlaybackMeasurements {
            decode_cadence: self.decode_cadence.snapshot(now, frame_period),
            present_cadence: self.present_cadence.snapshot(now, frame_period),
            ..self.measurements.clone()
        }
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.pending_outputs.clear();
    }

    pub fn close_with_reason(&mut self, reason: String) {
        // Cleanup and later callbacks cannot replace the original close cause.
        if !self.closed {
            self.closed_reason = Some(reason);
        }
        self.close();
    }
}

#[cfg(test)]
#[path = "playback_feedback_tests.rs"]
mod tests;

#[path = "stream_receive_stats.rs"]
pub(crate) mod stream_receive_stats;

#[path = "stream_failure.rs"]
pub(crate) mod stream_failure;

#[path = "stream_connect_retry.rs"]
pub(crate) mod stream_connect_retry;
