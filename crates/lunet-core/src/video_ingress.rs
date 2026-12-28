use std::{
    collections::VecDeque,
    num::NonZeroU64,
    sync::Mutex,
    time::{Duration, Instant},
};

use lunet_stream_protocol::{SofaChannel, SofaVideoFrame, borrow_video_frame};
use lunet_stream_transport::{
    MediaFrameDatagram, MediaFrameLoss, MediaFrameSink, MediaKeyFrameRequest, TransportError,
};
use tokio_util::bytes::Bytes;

use crate::{LunetDecoderProbeOutcome, LunetPlaybackAdmission, LunetPlaybackCapabilities};

const STEADY_QUEUE_LIMIT: usize = 3;
const BURST_QUEUE_LIMIT: usize = 6;
const BURST_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LunetVideoIngressStats {
    pub received_frames: u64,
    pub dropped_frames: u64,
    /// Frames discarded because the decoder consumer did not drain the bounded queue.
    pub queue_pressure_dropped_frames: u64,
    /// Frames accepted past the steady limit during short delivery bursts.
    pub burst_buffered_frames: u64,
    /// Delta frames discarded while waiting for a recoverable dependency chain.
    pub keyframe_wait_dropped_frames: u64,
    /// Queued frames invalidated by a transport loss or a gap in video delivery.
    pub transport_loss_dropped_frames: u64,
    /// Queued frames invalidated while rebuilding a failed platform decoder.
    pub decoder_reset_dropped_frames: u64,
    pub pending_frames: usize,
    pub waiting_for_key_frame: bool,
    pub closed: bool,
    pub surface_rendered_frames: u64,
    pub admission: Option<LunetPlaybackAdmission>,
}

struct QueuedFrame {
    frame: SofaVideoFrame<Bytes>,
    received: Instant,
}

// QUIC can deliver a run of dependent frames in one turn. Allow immediate
// drain of an intact chain, but never wait to fill the queue or extend the
// deadline as new packets arrive. A stalled decoder still needs a fresh IDR.
fn short_burst(queue: &VecDeque<QueuedFrame>, frame: &SofaVideoFrame<Bytes>, now: Instant) -> bool {
    let Some(first) = queue.front() else {
        return false;
    };
    if frame.key_frame
        || queue.len() >= BURST_QUEUE_LIMIT
        || now.duration_since(first.received)
            >= Duration::from_micros(frame.duration_us.saturating_mul(2).min(35_000))
        || frame.timestamp_us.saturating_sub(first.frame.timestamp_us) > 85_000
    {
        return false;
    }
    let mut next = frame.timestamp_us;
    let mut bytes = frame.payload.len() + frame.decoder_config.len();
    for queued in queue.iter().rev() {
        bytes += queued.frame.payload.len() + queued.frame.decoder_config.len();
        if bytes > BURST_BYTES || queued.frame.timestamp_us >= next {
            return false;
        }
        next = queued.frame.timestamp_us;
    }
    true
}

struct State {
    session_id: NonZeroU64,
    generation: u64,
    last_sequence: Option<u64>,
    mode: Option<lunet_stream_protocol::SofaVideoMode>,
    frames: VecDeque<QueuedFrame>,
    stats: LunetVideoIngressStats,
    recovery_pending: bool,
    issued_frames: u64,
    configuration_pending: bool,
}

#[cfg(any(test, feature = "android-jni"))]
pub(crate) struct VideoFeedbackSnapshot {
    pub session_id: u64,
    pub generation: u64,
    pub cadence: lunet_stream_transport::MediaFrameCadence,
    pub stats: LunetVideoIngressStats,
}

/// Holds compressed video for one authorized session. The decoder drains this
/// queue off the transport thread. Surface receipts must match the encoder generation.
pub struct LunetVideoIngress {
    capabilities: LunetPlaybackCapabilities,
    state: Mutex<State>,
}

impl LunetVideoIngress {
    pub fn new(session_id: NonZeroU64, capabilities: LunetPlaybackCapabilities) -> Self {
        let admission = Some(capabilities.admission());
        Self {
            capabilities,
            state: Mutex::new(State {
                session_id,
                generation: 0,
                last_sequence: None,
                mode: None,
                frames: VecDeque::with_capacity(BURST_QUEUE_LIMIT),
                stats: LunetVideoIngressStats {
                    waiting_for_key_frame: true,
                    admission,
                    ..Default::default()
                },
                recovery_pending: true,
                issued_frames: 0,
                configuration_pending: true,
            }),
        }
    }

    pub fn take_video_frame(&self) -> Result<Option<SofaVideoFrame>, TransportError> {
        Ok(self
            .take_decoder_frame()?
            .map(|frame| frame.map_buffers(Vec::from)))
    }

    pub(crate) fn take_decoder_frame(
        &self,
    ) -> Result<Option<SofaVideoFrame<Bytes>>, TransportError> {
        let mut state = self.lock()?;
        let frame = state.frames.pop_front().map(|queued| queued.frame);
        if frame.is_some() {
            state.issued_frames += 1;
        }
        state.stats.pending_frames = state.frames.len();
        Ok(frame)
    }

    pub fn stats(&self) -> Result<LunetVideoIngressStats, TransportError> {
        Ok(self.lock()?.stats)
    }

    /// The video mode the host configured for the current stream (resolution, frame rate,
    /// codec); `None` before the first configured key frame. Read by the streaming HUD.
    #[cfg(feature = "android-jni")]
    pub(crate) fn current_mode(
        &self,
    ) -> Result<Option<lunet_stream_protocol::SofaVideoMode>, TransportError> {
        Ok(self.lock()?.mode)
    }

    #[cfg(any(test, feature = "android-jni"))]
    pub(crate) fn feedback_snapshot(&self) -> Result<VideoFeedbackSnapshot, TransportError> {
        let state = self.lock()?;
        let initial = self.capabilities.target().cadence();
        let cadence = match state.mode {
            Some(mode)
                if u32::from(mode.fps) != initial.numerator().div_ceil(initial.denominator()) =>
            {
                lunet_stream_transport::MediaFrameCadence::from_frames_per_second(mode.fps)?
            }
            _ => initial,
        };
        Ok(VideoFeedbackSnapshot {
            session_id: state.session_id.get(),
            generation: state.generation,
            cadence,
            stats: state.stats,
        })
    }

    pub fn record_surface_rendered_frame(
        &self,
        outcome: LunetDecoderProbeOutcome,
    ) -> Result<(), TransportError> {
        let mut state = self.lock()?;
        Self::record_surface_rendered(&mut state, outcome)
    }

    #[cfg(any(test, feature = "android-jni"))]
    pub(crate) fn record_surface_configuration(
        &self,
        outcome: LunetDecoderProbeOutcome,
        generation: u64,
    ) -> Result<bool, TransportError> {
        let mut state = self.lock()?;
        if generation != state.generation {
            return Ok(false);
        }
        Self::record_surface_rendered(&mut state, outcome)?;
        Ok(true)
    }

    fn record_surface_rendered(
        state: &mut State,
        outcome: LunetDecoderProbeOutcome,
    ) -> Result<(), TransportError> {
        if state.stats.closed || state.issued_frames == 0 {
            return Err(TransportError::Media(
                "No active host frame was issued to the Lunet Surface".to_owned(),
            ));
        }
        let admission = match outcome {
            LunetDecoderProbeOutcome::HardwareSurfaceReady => {
                LunetPlaybackAdmission::HardwareSurfaceReady
            }
            LunetDecoderProbeOutcome::SoftwareSurfaceReady => {
                LunetPlaybackAdmission::SoftwareSurfaceReady
            }
            LunetDecoderProbeOutcome::EmulatorSurfaceReady => {
                LunetPlaybackAdmission::EmulatorSurfaceReady
            }
            _ => {
                return Err(TransportError::Media(
                    "Lunet requires actual Surface rendering evidence".to_owned(),
                ));
            }
        };
        state.stats.surface_rendered_frames += 1;
        state.stats.admission = Some(admission);
        Ok(())
    }

    /// Surface destruction, backgrounding, and authority cancellation all revoke
    /// the queue. A new Surface requires decoder preparation and a new ingress owner.
    pub fn close(&self) -> Result<(), TransportError> {
        let mut state = self.lock()?;
        state.frames.clear();
        state.stats.pending_frames = 0;
        state.stats.closed = true;
        state.stats.admission = None;
        state.recovery_pending = false;
        Ok(())
    }

    pub fn request_decoder_recovery(&self) -> Result<(), TransportError> {
        let mut state = self.lock()?;
        Self::invalidate_transport_chain(&mut state);
        Ok(())
    }

    fn invalidate_transport_chain(state: &mut State) {
        if !state.stats.closed {
            let dropped = state.frames.len() as u64;
            state.stats.dropped_frames += dropped;
            state.stats.transport_loss_dropped_frames += dropped;
            state.frames.clear();
            state.stats.pending_frames = 0;
            state.stats.waiting_for_key_frame = true;
            state.recovery_pending = true;
        }
    }

    pub fn restart_decoder(&self) -> Result<(), TransportError> {
        let mut state = self.lock()?;
        if state.stats.closed {
            return Err(TransportError::Media(
                "Lunet video ingress is closed".to_owned(),
            ));
        }
        let dropped = state.frames.len() as u64;
        state.stats.dropped_frames += dropped;
        state.stats.decoder_reset_dropped_frames += dropped;
        state.frames.clear();
        state.stats.pending_frames = 0;
        state.stats.waiting_for_key_frame = true;
        state.stats.admission = Some(LunetPlaybackAdmission::AwaitingFirstSurfaceFrame);
        state.issued_frames = 0;
        state.recovery_pending = true;
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, TransportError> {
        self.state
            .lock()
            .map_err(|_| TransportError::Media("Lunet video ingress lock poisoned".to_owned()))
    }
}

impl MediaFrameSink for LunetVideoIngress {
    fn accept_media_frame(&self, datagram: MediaFrameDatagram) -> Result<(), TransportError> {
        if datagram.channel != SofaChannel::Video || datagram.session_id == 0 {
            return Err(TransportError::Protocol);
        }
        // The queue and JNI share the reassembled envelope. No codec bytes
        // are copied for stale frames, queue eviction or decoder recovery.
        let envelope = Bytes::from(datagram.payload);
        let frame = borrow_video_frame(&envelope)
            .map_err(TransportError::Media)?
            .map_buffers(|part| envelope.slice_ref(part));
        let mut state = self.lock()?;
        if state.stats.closed {
            return Err(TransportError::Media(
                "Lunet video ingress is closed".to_owned(),
            ));
        }
        if datagram.session_id != state.session_id.get() && state.generation == 0 {
            return Err(TransportError::Protocol);
        }
        // A delayed frame from a retired encoder must not fail current playback
        // just because its old mode is no longer one of the active combinations.
        if frame.configuration_generation < state.generation
            || (datagram.session_id != state.session_id.get()
                && frame.configuration_generation == state.generation)
        {
            state.stats.dropped_frames += 1;
            return Ok(());
        }
        let target = self.capabilities.target();
        let mode = lunet_stream_protocol::SofaVideoMode {
            width: frame.width,
            height: frame.height,
            fps: lunet_stream_protocol::video_envelope::target_fps_from_frame_duration_us(
                frame.duration_us,
            ),
            codec: frame.codec,
            media_profile: frame.media_profile,
        };
        let configured_target = self.capabilities.video_codecs().contains(&frame.codec)
            && frame.width == target.width()
            && frame.height == target.height()
            && u128::from(frame.duration_us).abs_diff(target.cadence().frame_period().as_micros())
                <= 1
            && frame.media_profile == self.capabilities.active_profile;
        if !(if self.capabilities.has_receiver_modes() {
            self.capabilities.supports_mode(mode)
        } else {
            configured_target
        }) {
            return Err(TransportError::Media(
                "Lunet video format does not match the configured Surface target".to_owned(),
            ));
        }
        if datagram.session_id != state.session_id.get() {
            // Only the already authenticated media connection may select a
            // newer receiver-supported encoder generation. Initial grants keep
            // their exact session fence; stale packets cannot switch it back.
            state.session_id =
                NonZeroU64::new(datagram.session_id).ok_or(TransportError::Protocol)?;
        }
        state.stats.received_frames += 1;
        if frame.configuration_generation > state.generation {
            let dropped = state.frames.len() as u64;
            state.stats.dropped_frames += dropped;
            state.frames.clear();
            state.stats.pending_frames = 0;
            state.generation = frame.configuration_generation;
            state.last_sequence = None;
            state.mode = Some(mode);
            state.issued_frames = 0;
            state.configuration_pending = true;
            state.stats.admission = Some(LunetPlaybackAdmission::AwaitingFirstSurfaceFrame);
        } else if state.mode != Some(mode) {
            return Err(TransportError::Media(
                "Video mode changed without a configuration generation".to_owned(),
            ));
        }
        // Host numbers video independently. After FEC repair and stream ordering,
        // a gap can mean every shard was lost or a reliable frame was reset.
        // Neither case leaves a partial frame for the transport to report.
        if !frame.key_frame
            && state
                .last_sequence
                .is_some_and(|last| datagram.sequence.saturating_sub(last) > 1)
        {
            Self::invalidate_transport_chain(&mut state);
        }
        state.last_sequence = Some(datagram.sequence);
        if state.configuration_pending {
            if !frame.key_frame || frame.decoder_config.is_empty() {
                state.stats.dropped_frames += 1;
                state.stats.keyframe_wait_dropped_frames += 1;
                state.stats.waiting_for_key_frame = true;
                state.recovery_pending = true;
                return Ok(());
            }
            state.configuration_pending = false;
        }
        let received = Instant::now();
        if state.frames.len() >= STEADY_QUEUE_LIMIT {
            if state.issued_frames > 0 && short_burst(&state.frames, &frame, received) {
                state.stats.burst_buffered_frames += 1;
            } else {
                let dropped = state.frames.len() as u64;
                state.stats.dropped_frames += dropped;
                state.stats.queue_pressure_dropped_frames += dropped;
                state.frames.clear();
                state.stats.waiting_for_key_frame = true;
                state.recovery_pending = true;
            }
        }
        if state.stats.waiting_for_key_frame && !frame.key_frame {
            state.stats.dropped_frames += 1;
            state.stats.keyframe_wait_dropped_frames += 1;
        } else {
            if frame.key_frame {
                state.stats.waiting_for_key_frame = false;
                state.recovery_pending = false;
            }
            state.frames.push_back(QueuedFrame { frame, received });
        }
        state.stats.pending_frames = state.frames.len();
        Ok(())
    }

    fn accept_media_frame_loss(&self, loss: MediaFrameLoss) -> Result<(), TransportError> {
        if loss.channel == SofaChannel::Video {
            let mut state = self.lock()?;
            // A delayed stream can be reported after a newer IDR has repaired
            // the chain. Remember explicit losses so the following delta
            // doesn't request a second IDR for the same gap.
            if loss.session_id == state.session_id.get()
                && state.last_sequence.is_none_or(|last| loss.sequence >= last)
            {
                state.last_sequence = Some(loss.sequence);
                Self::invalidate_transport_chain(&mut state);
            }
        }
        Ok(())
    }

    fn take_media_key_frame_request(&self) -> Option<MediaKeyFrameRequest> {
        let mut state = self.state.lock().ok()?;
        if state.stats.closed || !std::mem::take(&mut state.recovery_pending) {
            return None;
        }
        Some(MediaKeyFrameRequest {
            video_session_id: state.session_id.get(),
            reference_frame_id: None,
        })
    }
}

#[cfg(test)]
#[path = "video_ingress_tests.rs"]
mod tests;
