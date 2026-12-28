use lunet_stream_protocol::{AudioChannels, EncodedOpusPacket, SofaChannel, decode_opus_audio_payload};
use lunet_stream_transport::{MediaFrameDatagram, TransportError};
use std::{
    collections::BTreeMap,
    num::NonZeroU64,
    sync::Mutex,
    time::{Duration, Instant},
};

const MAX_PENDING_AUDIO_PACKETS: usize = 6;
const REORDER_GRACE: Duration = Duration::from_millis(5);

pub struct LunetAudioFrame {
    pub packet: EncodedOpusPacket,
    pub discontinuity: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LunetAudioIngressStats {
    pub received_packets: u64,
    pub dropped_packets: u64,
    pub pending_packets: usize,
    pub closed: bool,
}

#[derive(Default)]
struct State {
    pending: BTreeMap<u64, (EncodedOpusPacket, Instant)>,
    last_issued_sequence: Option<u64>,
    expected_sample_index: Option<u64>,
    stats: LunetAudioIngressStats,
}

/// Validates the shared LGSA envelope before handing raw Opus to Android.
/// Six packets bound decoder backlog; discarded or missing intervals are explicit
/// discontinuities, never fabricated decoded samples or silent FEC success.
pub struct LunetAudioIngress {
    session_id: NonZeroU64,
    state: Mutex<State>,
}

impl LunetAudioIngress {
    pub fn new(session_id: NonZeroU64) -> Self {
        Self {
            session_id,
            state: Mutex::new(State::default()),
        }
    }

    pub fn accept(&self, datagram: MediaFrameDatagram) -> Result<(), TransportError> {
        self.accept_at(datagram, Instant::now())
    }

    pub fn accept_at(
        &self,
        datagram: MediaFrameDatagram,
        now: Instant,
    ) -> Result<(), TransportError> {
        if datagram.channel != SofaChannel::Audio
            || datagram.session_id != self.session_id.get()
            || datagram.key_frame.is_some()
            || datagram.frame_id == 0
        {
            return Err(TransportError::Protocol);
        }
        let packet = decode_opus_audio_payload(&datagram.payload).map_err(|error| {
            TransportError::Media(format!("Invalid Lunet audio envelope: {error}"))
        })?;
        if packet.timing.sequence != datagram.sequence
            || packet.timing.channels != AudioChannels::Stereo
        {
            return Err(TransportError::Media(
                "Lunet audio requires matching stereo Opus sequence metadata".to_owned(),
            ));
        }
        let mut state = self.lock()?;
        if state.stats.closed {
            return Err(TransportError::Media(
                "Lunet audio owner is closed".to_owned(),
            ));
        }
        state.stats.received_packets += 1;
        // An empty LGSA packet is a native Opus PLC request, not a MediaCodec
        // input sample. Preserve the gap for explicit recovery at the next packet.
        if packet.payload.is_empty() {
            state.stats.dropped_packets += 1;
            return Ok(());
        }
        if state
            .last_issued_sequence
            .is_some_and(|last| packet.timing.sequence <= last)
            || state.pending.contains_key(&packet.timing.sequence)
        {
            state.stats.dropped_packets += 1;
            return Ok(());
        }
        state.pending.insert(packet.timing.sequence, (packet, now));
        if state.pending.len() > MAX_PENDING_AUDIO_PACKETS {
            state.pending.pop_first();
            state.stats.dropped_packets += 1;
        }
        state.stats.pending_packets = state.pending.len();
        Ok(())
    }

    pub fn take(&self) -> Result<Option<LunetAudioFrame>, TransportError> {
        self.take_at(Instant::now())
    }

    pub fn take_at(&self, now: Instant) -> Result<Option<LunetAudioFrame>, TransportError> {
        let mut state = self.lock()?;
        if let Some((first_sequence, (_, arrived))) = state.pending.first_key_value()
            && state
                .last_issued_sequence
                .is_some_and(|previous| previous.checked_add(1) != Some(*first_sequence))
            && now.saturating_duration_since(*arrived) < REORDER_GRACE
        {
            return Ok(None);
        }
        let Some((sequence, (packet, _))) = state.pending.pop_first() else {
            return Ok(None);
        };
        let discontinuity = state
            .expected_sample_index
            .is_some_and(|expected| expected != packet.timing.timestamp.sample_index);
        state.last_issued_sequence = Some(sequence);
        state.expected_sample_index = packet.timing.timestamp.sample_index.checked_add(u64::from(
            packet.timing.frame_duration.samples_per_channel(),
        ));
        state.stats.pending_packets = state.pending.len();
        Ok(Some(LunetAudioFrame {
            packet,
            discontinuity,
        }))
    }

    pub fn stats(&self) -> Result<LunetAudioIngressStats, TransportError> {
        Ok(self.lock()?.stats)
    }

    pub fn close(&self) -> Result<(), TransportError> {
        let mut state = self.lock()?;
        state.pending.clear();
        state.stats.pending_packets = 0;
        state.stats.closed = true;
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, TransportError> {
        self.state
            .lock()
            .map_err(|_| TransportError::Media("Lunet audio ingress lock poisoned".to_owned()))
    }
}
