//! Receiver half of Lunet media FEC: per-frame shard collection, block recovery and the
//! per-channel delivery frontier shared by FEC datagrams and reliable frame streams.
//!
//! * A frame is delivered as soon as every block has `data_shards` shards (data or parity).
//! * Delivery is in sequence order per channel and video session. When a newer frame is
//!   delivered, older incomplete frames of that channel are retired as
//!   [`MediaFrameLossReason::Superseded`]. Packets behind the frontier are ignored (late or
//!   redundant parity). A complete frame behind the frontier is reported as a superseded loss
//!   instead of being delivered out of order (a copy of the frontier frame is ignored).
//! * While the receive loop has a frame stream in flight, completed FEC frames are held so an
//!   older stream frame (the host waits for its acknowledgement before sending newer FEC
//!   frames on that channel) is not overtaken. Held frames are released when no stream is in
//!   flight, in order behind an arriving stream frame, or after a bounded wait. Audio has
//!   a shorter wait to avoid building a playout backlog behind a large video key frame.
//! * An incomplete frame older than [`FEC_REASSEMBLY_DEADLINE`] is retired as
//!   [`MediaFrameLossReason::Expired`]. At most [`MAX_PENDING_FRAMES`] frames and
//!   [`MAX_PENDING_BYTES`] of padded payloads and repair shards are held. When either
//!   limit is reached, the oldest frame makes room unless the incoming repair shard
//!   belongs to it. In that case, keep the frame and skip the shard.
//! * Frames still pending when the session ends are dropped without a loss report.
use std::time::{Duration, Instant};

use lunet_stream_protocol::SofaChannel;
use serde::Serialize;

use super::media_fec::{
    FecPacket, MAX_FEC_DATA_SHARDS, block_data_shards, decode_fec_packet, frame_data_shards,
    recover_block,
};
use crate::{
    MediaFrameDatagram, MediaFrameLoss, MediaFrameLossOrigin, MediaFrameLossReason, TransportError,
};

pub(crate) const FEC_REASSEMBLY_DEADLINE: Duration = Duration::from_millis(200);
const AUDIO_STREAM_HOLD: Duration = Duration::from_millis(10);
pub(crate) const MAX_PENDING_FRAMES: usize = 32;
pub(crate) const MAX_PENDING_BYTES: usize = 4 << 20;

/// Receiver-side FEC counters for diagnostics.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaFecReceiveStats {
    /// Frames completed from FEC datagrams without needing parity.
    pub frames_intact: u64,
    /// Frames completed using parity, including frames still waiting for an earlier stream.
    pub frames_recovered: u64,
    pub recovered_shards: u64,
    /// FEC frames retired before they could be completed.
    pub frames_lost: u64,
    /// Data shards those retired frames still lacked beyond what their received parity could
    /// rebuild (a block with no packet counts all of its data shards).
    pub unrecoverable_shards: u64,
    /// Frames delivered from reliable per-frame streams.
    pub stream_frames: u64,
    /// Complete frames that arrived after a newer frame of their channel; reported as losses.
    pub late_frames: u64,
    /// Late or duplicate packets, redundant parity and repair shards skipped at capacity.
    pub ignored: u64,
    /// Incomplete and held frames discarded at session end.
    pub dropped_at_close: u64,
}

pub(crate) enum MediaDelivery {
    Frame(MediaFrameDatagram),
    Loss(MediaFrameLoss),
}

struct PendingBlock {
    data_shards: usize,
    received: Vec<bool>,
    parity: Vec<(usize, Vec<u8>)>,
    present: usize,
}

impl PendingBlock {
    fn complete(&self) -> bool {
        self.present == self.data_shards
    }

    fn insert(&mut self, packet: &FecPacket<'_>, data: &mut [u8]) -> usize {
        let index = packet.shard_index;
        if index < self.data_shards {
            let offset = index * packet.shard_bytes;
            data[offset..offset + packet.shard_bytes].copy_from_slice(packet.shard);
        } else {
            self.parity
                .push((index - self.data_shards, packet.shard.to_vec()));
        }
        self.received[index] = true;
        self.present += 1;
        if !self.complete() || self.parity.is_empty() {
            return 0;
        }
        // Keep the arrival map intact for loss reports if another block expires.
        let received = &self.received[..self.data_shards];
        let recovered = recover_block(data, received, &mut self.parity)
            .expect("a complete block has one repair shard per missing data shard");
        self.parity.clear();
        recovered
    }
}

struct PendingFrame {
    channel: SofaChannel,
    key_frame: Option<bool>,
    session_id: u64,
    sequence: u64,
    frame_id: u32,
    frame_bytes: usize,
    shard_bytes: usize,
    payload: Vec<u8>,
    blocks: Vec<Option<PendingBlock>>,
    first_seen: Instant,
    parity_received: usize,
    recovered: usize,
}

impl PendingFrame {
    fn new(packet: &FecPacket<'_>, padded_bytes: usize, now: Instant) -> Self {
        Self {
            channel: packet.channel,
            key_frame: packet.key_frame,
            session_id: packet.session_id,
            sequence: packet.sequence,
            frame_id: packet.frame_id,
            frame_bytes: packet.frame_bytes,
            shard_bytes: packet.shard_bytes,
            payload: vec![0; padded_bytes],
            blocks: (0..packet.block_count).map(|_| None).collect(),
            first_seen: now,
            parity_received: 0,
            recovered: 0,
        }
    }

    fn needs_shard(&self, packet: &FecPacket<'_>) -> Result<bool, TransportError> {
        if self.key_frame != packet.key_frame
            || self.frame_id != packet.frame_id
            || self.frame_bytes != packet.frame_bytes
            || self.shard_bytes != packet.shard_bytes
            || self.blocks.len() != packet.block_count
        {
            return Err(TransportError::Protocol);
        }
        let Some(block) = &self.blocks[packet.block_index] else {
            return Ok(true);
        };
        if block.received.len() != packet.data_shards + packet.parity_shards {
            return Err(TransportError::Protocol);
        }
        Ok(!block.complete() && !block.received[packet.shard_index])
    }

    fn complete(&self) -> bool {
        self.blocks
            .iter()
            .all(|block| block.as_ref().is_some_and(PendingBlock::complete))
    }

    fn stored_bytes(&self) -> usize {
        self.payload.len() + (self.parity_received - self.recovered) * self.shard_bytes
    }

    /// Data shards still needed to rebuild this incomplete frame.
    fn missing_data_shards(&self) -> u64 {
        let total = frame_data_shards(self.frame_bytes, self.shard_bytes);
        self.blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let data_shards = block_data_shards(total, index);
                match block {
                    None => data_shards,
                    Some(block) => block.data_shards - block.present,
                }
            })
            .sum::<usize>() as u64
    }

    fn loss(&self, reason: MediaFrameLossReason, origin: MediaFrameLossOrigin) -> MediaFrameLoss {
        let total = frame_data_shards(self.frame_bytes, self.shard_bytes);
        let mut fragment_count = 0;
        let mut received = 0;
        let mut burst = 0;
        let mut largest_missing_burst = 0;
        for (index, block) in self.blocks.iter().enumerate() {
            let data_shards = block_data_shards(total, index);
            match block {
                // Parity count of a block with no packet is unknown; count its data only.
                None => {
                    fragment_count += data_shards;
                    burst += data_shards;
                    largest_missing_burst = largest_missing_burst.max(burst);
                }
                Some(block) => {
                    fragment_count += block.received.len();
                    for &present in &block.received {
                        if present {
                            received += 1;
                            burst = 0;
                        } else {
                            burst += 1;
                            largest_missing_burst = largest_missing_burst.max(burst);
                        }
                    }
                }
            }
        }
        MediaFrameLoss {
            channel: self.channel,
            key_frame: self.key_frame,
            session_id: self.session_id,
            sequence: self.sequence,
            frame_id: self.frame_id,
            fragment_count,
            received_fragments: received,
            fec_fragments: self.parity_received,
            recovered_fragments: self.recovered,
            largest_missing_burst,
            reason,
            origin,
        }
    }
}

#[derive(Clone, Copy)]
struct Frontier {
    session_id: u64,
    sequence: u64,
}

#[derive(Default)]
pub(crate) struct FecReassembler {
    pending: Vec<PendingFrame>,
    pending_bytes: usize,
    /// Completed FEC frames waiting for an in-flight frame stream, with completion time.
    held: Vec<(Instant, MediaFrameDatagram)>,
    hold: bool,
    video: Option<Frontier>,
    audio: Option<Frontier>,
    stats: MediaFecReceiveStats,
}

impl FecReassembler {
    pub(crate) fn stats(&self) -> MediaFecReceiveStats {
        self.stats
    }

    fn frontier(&mut self, channel: SofaChannel) -> &mut Option<Frontier> {
        if channel == SofaChannel::Audio {
            &mut self.audio
        } else {
            &mut self.video
        }
    }

    fn behind_frontier(&mut self, channel: SofaChannel, session_id: u64, sequence: u64) -> bool {
        self.frontier(channel).is_some_and(|frontier| {
            frontier.session_id == session_id && sequence <= frontier.sequence
        })
    }

    fn remove(&mut self, index: usize) -> PendingFrame {
        let frame = self.pending.remove(index);
        self.pending_bytes -= frame.stored_bytes();
        frame
    }

    /// Advances the channel frontier to `frame` and emits it after retiring the older pending
    /// frames of that channel (a new session retires all of them).
    fn deliver(&mut self, frame: MediaFrameDatagram, output: &mut Vec<MediaDelivery>) {
        let (channel, session_id, sequence) = (frame.channel, frame.session_id, frame.sequence);
        let mut retired: Vec<PendingFrame> = Vec::new();
        let mut index = 0;
        while index < self.pending.len() {
            let pending = &self.pending[index];
            if pending.channel == channel
                && (pending.session_id != session_id || pending.sequence <= sequence)
            {
                retired.push(self.remove(index));
            } else {
                index += 1;
            }
        }
        retired.sort_by_key(|pending| pending.sequence);
        for pending in retired {
            if pending.session_id == session_id && pending.sequence == sequence {
                continue; // The same frame arrived on a reliable stream.
            }
            self.stats.frames_lost += 1;
            self.stats.unrecoverable_shards += pending.missing_data_shards();
            output.push(MediaDelivery::Loss(pending.loss(
                MediaFrameLossReason::Superseded,
                MediaFrameLossOrigin::ReassemblyFrontier,
            )));
        }
        *self.frontier(channel) = Some(Frontier {
            session_id,
            sequence,
        });
        output.push(MediaDelivery::Frame(frame));
    }

    /// Delivers a complete frame unless a newer frame of its channel was already delivered;
    /// then it is reported as a superseded loss (an exact copy of the frontier is ignored).
    fn deliver_in_order(
        &mut self,
        frame: MediaFrameDatagram,
        output: &mut Vec<MediaDelivery>,
    ) -> bool {
        if !self.behind_frontier(frame.channel, frame.session_id, frame.sequence) {
            self.deliver(frame, output);
            return true;
        }
        let duplicate = self
            .frontier(frame.channel)
            .is_some_and(|frontier| frontier.sequence == frame.sequence);
        if duplicate {
            self.stats.ignored += 1;
            return false;
        }
        self.stats.late_frames += 1;
        output.push(MediaDelivery::Loss(MediaFrameLoss {
            channel: frame.channel,
            key_frame: frame.key_frame,
            session_id: frame.session_id,
            sequence: frame.sequence,
            frame_id: frame.frame_id,
            fragment_count: 1,
            received_fragments: 1,
            fec_fragments: 0,
            recovered_fragments: 0,
            largest_missing_burst: 0,
            reason: MediaFrameLossReason::Superseded,
            origin: MediaFrameLossOrigin::ReassemblyFrontier,
        }));
        false
    }

    /// Releases held frames selected by `release`, per channel in sequence order.
    fn release(
        &mut self,
        release: impl Fn(&MediaFrameDatagram) -> bool,
        output: &mut Vec<MediaDelivery>,
    ) {
        let (mut released, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|(_, frame)| release(frame));
        self.held = kept;
        released.sort_by_key(|(_, frame)| (frame.channel == SofaChannel::Audio, frame.sequence));
        for (_, frame) in released {
            self.deliver_in_order(frame, output);
        }
    }

    pub(crate) fn held_audio_deadline(&self) -> Option<Instant> {
        self.held.iter().find_map(|(held_at, frame)| {
            (frame.channel == SofaChannel::Audio).then(|| *held_at + AUDIO_STREAM_HOLD)
        })
    }

    fn release_due_audio(&mut self, now: Instant, output: &mut Vec<MediaDelivery>) {
        if self
            .held_audio_deadline()
            .is_some_and(|deadline| now >= deadline)
        {
            self.release(|frame| frame.channel == SofaChannel::Audio, output);
        }
    }

    /// Whether the receive loop has a frame stream in flight. Clearing it releases held frames.
    pub(crate) fn set_stream_in_flight(
        &mut self,
        in_flight: bool,
        output: &mut Vec<MediaDelivery>,
    ) {
        self.hold = in_flight;
        if !in_flight && !self.held.is_empty() {
            self.release(|_| true, output);
        }
    }

    /// A complete frame from a reliable per-frame stream. Older held FEC frames of its channel
    /// are delivered first.
    pub(crate) fn accept_stream_frame(
        &mut self,
        frame: MediaFrameDatagram,
        output: &mut Vec<MediaDelivery>,
    ) {
        let (channel, session_id, sequence) = (frame.channel, frame.session_id, frame.sequence);
        self.release(
            |held| {
                held.channel == channel && held.session_id == session_id && held.sequence < sequence
            },
            output,
        );
        if self.deliver_in_order(frame, output) {
            self.stats.stream_frames += 1;
        }
    }

    /// One FEC datagram. Malformed or inconsistent packets are errors: the host is
    /// authenticated, so they indicate a protocol violation rather than network loss.
    pub(crate) fn accept_packet(
        &mut self,
        bytes: &[u8],
        now: Instant,
        output: &mut Vec<MediaDelivery>,
    ) -> Result<(), TransportError> {
        let packet = decode_fec_packet(bytes)?;
        let held = self.held.iter().any(|(_, frame)| {
            frame.channel == packet.channel
                && frame.session_id == packet.session_id
                && frame.sequence == packet.sequence
        });
        if held || self.behind_frontier(packet.channel, packet.session_id, packet.sequence) {
            self.stats.ignored += 1;
            return Ok(());
        }
        let existing = self.find(&packet);
        if let Some(index) = existing
            && !self.pending[index].needs_shard(&packet)?
        {
            self.stats.ignored += 1;
            return Ok(());
        }
        let Some((payload, recovered)) = self.collect_shard(&packet, existing, now, output) else {
            return Ok(());
        };
        let frame = MediaFrameDatagram {
            channel: packet.channel,
            key_frame: packet.key_frame,
            session_id: packet.session_id,
            sequence: packet.sequence,
            frame_id: packet.frame_id,
            payload,
        };
        if recovered > 0 {
            self.stats.frames_recovered += 1;
            self.stats.recovered_shards += recovered as u64;
        } else {
            self.stats.frames_intact += 1;
        }
        if self.hold {
            self.held.push((now, frame));
            if packet.channel == SofaChannel::Audio {
                self.release_due_audio(now, output);
            }
            if self.held.len() > MAX_PENDING_FRAMES {
                self.release(|_| true, output);
            }
        } else {
            self.deliver_in_order(frame, output);
        }
        Ok(())
    }

    /// Returns the unpadded payload and number of repaired shards on completion.
    fn collect_shard(
        &mut self,
        packet: &FecPacket<'_>,
        mut existing: Option<usize>,
        now: Instant,
        output: &mut Vec<MediaDelivery>,
    ) -> Option<(Vec<u8>, usize)> {
        let parity = packet.shard_index >= packet.data_shards;
        // With one data shard and one repair shard the coefficient is 1.
        // Either copy is complete and must not evict a pending frame for space.
        if packet.block_count == 1 && packet.data_shards == 1 && packet.parity_shards == 1 {
            let payload = packet.shard[..packet.frame_bytes].to_vec();
            return Some((payload, usize::from(parity)));
        }
        let padded_bytes = if existing.is_none() {
            frame_data_shards(packet.frame_bytes, packet.shard_bytes) * packet.shard_bytes
        } else {
            0
        };
        // The last shard of a block consumes its parity during recovery. Only
        // parity that survives this call needs space in the pending queue.
        let mut required = padded_bytes;
        if parity {
            let present = existing
                .and_then(|i| self.pending[i].blocks[packet.block_index].as_ref())
                .map_or(0, |block| block.present);
            if present + 1 < packet.data_shards {
                required += packet.shard_bytes;
            }
        }
        while (existing.is_none() && self.pending.len() >= MAX_PENDING_FRAMES)
            || self.pending_bytes + required > MAX_PENDING_BYTES
        {
            let oldest = (0..self.pending.len())
                .min_by_key(|&i| self.pending[i].first_seen)
                .expect("a single validated frame fits the reassembly budget");
            if existing == Some(oldest) {
                self.stats.ignored += 1;
                return None;
            }
            self.retire_for_capacity(oldest, output);
            if let Some(i) = &mut existing
                && *i > oldest
            {
                *i -= 1;
            }
        }
        let index = existing.unwrap_or_else(|| {
            self.pending
                .push(PendingFrame::new(packet, padded_bytes, now));
            self.pending_bytes += padded_bytes;
            self.pending.len() - 1
        });
        let frame = &mut self.pending[index];
        let block = frame.blocks[packet.block_index].get_or_insert_with(|| PendingBlock {
            data_shards: packet.data_shards,
            received: vec![false; packet.data_shards + packet.parity_shards],
            parity: Vec::new(),
            present: 0,
        });
        let start = packet.block_index * MAX_FEC_DATA_SHARDS * packet.shard_bytes;
        let end = start + packet.data_shards * packet.shard_bytes;
        let recovered = block.insert(packet, &mut frame.payload[start..end]);
        frame.parity_received += usize::from(parity);
        frame.recovered += recovered;
        self.pending_bytes += usize::from(parity) * packet.shard_bytes;
        self.pending_bytes -= recovered * packet.shard_bytes;
        if !block.complete() || !frame.complete() {
            return None;
        }
        let mut frame = self.remove(index);
        frame.payload.truncate(frame.frame_bytes);
        Some((frame.payload, frame.recovered))
    }

    fn find(&self, packet: &FecPacket<'_>) -> Option<usize> {
        self.pending.iter().position(|frame| {
            frame.channel == packet.channel
                && frame.session_id == packet.session_id
                && frame.sequence == packet.sequence
        })
    }

    fn retire_for_capacity(&mut self, index: usize, output: &mut Vec<MediaDelivery>) {
        let frame = self.remove(index);
        self.stats.frames_lost += 1;
        self.stats.unrecoverable_shards += frame.missing_data_shards();
        output.push(MediaDelivery::Loss(frame.loss(
            MediaFrameLossReason::Expired,
            MediaFrameLossOrigin::ReassemblyCapacity,
        )));
    }

    /// Retires incomplete frames older than [`FEC_REASSEMBLY_DEADLINE`] and stops holding
    /// completed frames for a stream that has not arrived within it.
    pub(crate) fn expire(&mut self, now: Instant, output: &mut Vec<MediaDelivery>) {
        self.release_due_audio(now, output);
        if self.held.first().is_some_and(|(held_at, _)| {
            now.saturating_duration_since(*held_at) >= FEC_REASSEMBLY_DEADLINE
        }) {
            self.release(|_| true, output);
        }
        let mut expired: Vec<PendingFrame> = Vec::new();
        let mut index = 0;
        while index < self.pending.len() {
            if now.saturating_duration_since(self.pending[index].first_seen)
                >= FEC_REASSEMBLY_DEADLINE
            {
                expired.push(self.remove(index));
            } else {
                index += 1;
            }
        }
        expired.sort_by_key(|frame| (frame.channel == SofaChannel::Audio, frame.sequence));
        for frame in expired {
            self.stats.frames_lost += 1;
            self.stats.unrecoverable_shards += frame.missing_data_shards();
            output.push(MediaDelivery::Loss(frame.loss(
                MediaFrameLossReason::Expired,
                MediaFrameLossOrigin::FragmentDeadline,
            )));
        }
    }

    /// Session end: incomplete frames are dropped and counted, not reported to the sink.
    pub(crate) fn finish(&mut self) {
        self.stats.dropped_at_close += (self.pending.len() + self.held.len()) as u64;
        self.pending.clear();
        self.held.clear();
        self.pending_bytes = 0;
    }
}

#[cfg(test)]
#[path = "media_fec_receive_tests.rs"]
mod tests;
