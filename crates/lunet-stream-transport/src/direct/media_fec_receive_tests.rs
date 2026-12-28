use super::*;
use crate::direct::media_fec::{MAX_FEC_FRAME_BYTES, MediaFecConfig, encode_fec_frame};
use tokio_util::bytes::Bytes;

fn frame(channel: SofaChannel, sequence: u64, bytes: usize) -> MediaFrameDatagram {
    MediaFrameDatagram {
        channel,
        key_frame: (channel == SofaChannel::Video).then_some(sequence == 1),
        session_id: if channel == SofaChannel::Video { 7 } else { 8 },
        sequence,
        frame_id: sequence as u32,
        payload: (0..bytes)
            .map(|index| ((index as u64 * 13) ^ sequence) as u8)
            .collect(),
    }
}

fn packets(source: &MediaFrameDatagram, percent: u8) -> Vec<Bytes> {
    encode_fec_frame(source, 500, MediaFecConfig::new(percent).unwrap())
        .unwrap()
        .packets
}

fn feed(
    reassembler: &mut FecReassembler,
    packets: &[Bytes],
    skip: &[usize],
    now: Instant,
) -> Vec<MediaDelivery> {
    let mut output = Vec::new();
    for (index, packet) in packets.iter().enumerate() {
        if !skip.contains(&index) {
            reassembler.accept_packet(packet, now, &mut output).unwrap();
        }
    }
    output
}

fn delivered(output: &[MediaDelivery]) -> Vec<&MediaFrameDatagram> {
    output
        .iter()
        .filter_map(|delivery| match delivery {
            MediaDelivery::Frame(frame) => Some(frame),
            MediaDelivery::Loss(_) => None,
        })
        .collect()
}

fn losses(output: &[MediaDelivery]) -> Vec<&MediaFrameLoss> {
    output
        .iter()
        .filter_map(|delivery| match delivery {
            MediaDelivery::Loss(loss) => Some(loss),
            MediaDelivery::Frame(_) => None,
        })
        .collect()
}

#[test]
fn intact_and_recovered_frames_are_delivered_byte_exact() {
    let now = Instant::now();
    let mut reassembler = FecReassembler::default();
    let first = frame(SofaChannel::Video, 1, 10 * 500);
    let output = feed(&mut reassembler, &packets(&first, 20), &[], now);
    assert_eq!(delivered(&output), vec![&first]);

    // 30 data + 6 parity: lose 6 packets, data and parity mixed, out of order arrival.
    let second = frame(SofaChannel::Video, 2, 30 * 500 - 123);
    let mut wire = packets(&second, 20);
    assert_eq!(wire.len(), 36);
    wire.reverse();
    let output = feed(&mut reassembler, &wire, &[0, 4, 9, 10, 11, 30], now);
    assert_eq!(delivered(&output), vec![&second]);
    assert!(losses(&output).is_empty());
    let stats = reassembler.stats();
    assert_eq!((stats.frames_intact, stats.frames_recovered), (1, 1));
    assert_eq!(stats.recovered_shards, 4);
    assert_eq!(reassembler.pending_bytes, 0);
}

#[test]
fn every_block_of_a_multi_block_frame_recovers_independently() {
    let now = Instant::now();
    let mut reassembler = FecReassembler::default();
    let source = frame(SofaChannel::Video, 1, 300 * 500);
    let wire = packets(&source, 10);
    // Blocks: 128+13, 128+13, 44+5. Lose the parity count from the start of each block.
    let skip: Vec<usize> = (0..13).chain(141..154).chain(282..287).collect();
    let output = feed(&mut reassembler, &wire, &skip, now);
    assert_eq!(delivered(&output), vec![&source]);
    assert_eq!(reassembler.stats().recovered_shards, 31);
}

#[test]
fn recovery_releases_repair_bytes_and_delivers_the_same_unpadded_buffer() {
    let now = Instant::now();
    let mut rx = FecReassembler::default();
    let source = frame(SofaChannel::Video, 1, 129 * 500 - 21);
    let wire = packets(&source, 1); // 128+2, then 1+1
    let mut output = Vec::new();
    rx.accept_packet(&wire[129], now, &mut output).unwrap();
    let payload = rx.pending[0].payload.as_ptr();
    assert_eq!(rx.pending_bytes, 130 * 500);
    assert!(feed(&mut rx, &wire[1..128], &[], now).is_empty());
    assert_eq!(rx.pending_bytes, 129 * 500);
    // The original missing data shard and the other parity are now redundant.
    rx.accept_packet(&wire[0], now, &mut output).unwrap();
    rx.accept_packet(&wire[128], now, &mut output).unwrap();
    rx.accept_packet(&wire[130], now, &mut output).unwrap();
    assert_eq!(delivered(&output), vec![&source]);
    assert_eq!(delivered(&output)[0].payload.as_ptr(), payload);
    assert_eq!(rx.pending_bytes, 0);
    assert_eq!(rx.stats().recovered_shards, 1);
    assert_eq!(rx.stats().ignored, 2);
}

fn fill_byte_budget(now: Instant) -> FecReassembler {
    let mut rx = FecReassembler::default();
    let mut output = Vec::new();
    let capacity = MAX_PENDING_BYTES / MAX_FEC_FRAME_BYTES;
    for sequence in 1..=capacity as u64 {
        let source = frame(SofaChannel::Video, sequence, MAX_FEC_FRAME_BYTES);
        let wire = encode_fec_frame(&source, 1024, MediaFecConfig::new(1).unwrap()).unwrap();
        rx.accept_packet(&wire.packets[0], now, &mut output)
            .unwrap();
    }
    assert!(output.is_empty());
    assert_eq!(rx.pending_bytes, MAX_PENDING_BYTES);
    rx
}

#[test]
fn single_shard_audio_does_not_evict_pending_video() {
    let now = Instant::now();
    let mut rx = fill_byte_budget(now);
    let first = frame(SofaChannel::Audio, 1, 120);
    let second = frame(SofaChannel::Audio, 2, 200);
    let mut output = feed(&mut rx, &packets(&first, 20), &[], now);
    let mut wire = packets(&second, 20);
    wire.reverse(); // The repair copy arrives before the original.
    output.extend(feed(&mut rx, &wire, &[], now));

    assert_eq!(delivered(&output), vec![&first, &second]);
    assert!(losses(&output).is_empty());
    assert_eq!(rx.pending_bytes, MAX_PENDING_BYTES);
    let stats = rx.stats();
    assert_eq!((stats.frames_intact, stats.frames_recovered), (1, 1));
    assert_eq!((stats.recovered_shards, stats.ignored), (1, 2));
}

#[test]
fn oldest_frame_can_recover_at_the_byte_limit_without_evicting_itself() {
    let now = Instant::now();
    let mut rx = fill_byte_budget(now);
    let source = frame(SofaChannel::Video, 1, MAX_FEC_FRAME_BYTES);
    let wire = encode_fec_frame(&source, 1024, MediaFecConfig::new(1).unwrap()).unwrap();
    let mut output = Vec::new();
    // An early repair shard would have to evict its own frame to make room.
    rx.accept_packet(&wire.packets[MAX_FEC_DATA_SHARDS], now, &mut output)
        .unwrap();
    assert!(output.is_empty());
    assert_eq!(rx.pending_bytes, MAX_PENDING_BYTES);

    // Leave one hole in the first block. The next repair shard fills it immediately.
    for bytes in &wire.packets[2..] {
        let packet = decode_fec_packet(bytes).unwrap();
        if packet.shard_index < packet.data_shards {
            rx.accept_packet(bytes, now, &mut output).unwrap();
        }
    }
    assert!(output.is_empty());
    rx.accept_packet(&wire.packets[MAX_FEC_DATA_SHARDS + 1], now, &mut output)
        .unwrap();
    assert_eq!(delivered(&output), vec![&source]);
    assert!(losses(&output).is_empty());
    assert_eq!(rx.pending_bytes, MAX_PENDING_BYTES - MAX_FEC_FRAME_BYTES);
    assert_eq!(rx.stats().recovered_shards, 1);
}

#[test]
fn byte_budget_counts_entire_frames_but_duplicates_do_not_evict() {
    let now = Instant::now();
    let mut rx = fill_byte_budget(now);
    let mut output = Vec::new();
    let last = (MAX_PENDING_BYTES / MAX_FEC_FRAME_BYTES) as u64;
    let source = frame(SofaChannel::Video, last, MAX_FEC_FRAME_BYTES);
    let wire = encode_fec_frame(&source, 1024, MediaFecConfig::new(1).unwrap()).unwrap();
    rx.accept_packet(&wire.packets[0], now, &mut output)
        .unwrap();
    rx.accept_packet(&wire.packets[1], now, &mut output)
        .unwrap();
    assert!(output.is_empty());
    assert_eq!(rx.stats().ignored, 1);
    // One repair shard needs extra storage. Eviction moves the receiving frame.
    rx.accept_packet(&wire.packets[MAX_FEC_DATA_SHARDS], now, &mut output)
        .unwrap();
    let lost = losses(&output);
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].sequence, 1);
    assert_eq!(lost[0].origin, MediaFrameLossOrigin::ReassemblyCapacity);
    assert_eq!(
        rx.pending_bytes,
        MAX_PENDING_BYTES - MAX_FEC_FRAME_BYTES + 1024
    );
    rx.expire(now + FEC_REASSEMBLY_DEADLINE, &mut output);
    assert_eq!(rx.pending_bytes, 0);
}

#[test]
fn send_order_spreads_a_contiguous_loss_across_uneven_block_budgets() {
    let source = frame(SofaChannel::Video, 1, 160 * 500 - 13);
    let wire = encode_fec_frame(&source, 500, MediaFecConfig::default())
        .unwrap()
        .into_send_order()
        .packets;
    // A 30-packet outage exceeds either individual block's repair budget
    // (128+26, 32+7). Simple round-robin would exhaust the smaller block.
    for start in [0, 48, 112] {
        let mut rx = FecReassembler::default();
        let missing: Vec<_> = (start..start + 30).collect();
        let output = feed(&mut rx, &wire, &missing, Instant::now());
        assert_eq!(delivered(&output), vec![&source]);
        assert!(losses(&output).is_empty());
        assert_eq!(rx.stats().recovered_shards, 30);
        assert_eq!(rx.pending_bytes, 0);
    }
}

#[test]
fn unrecoverable_frames_expire_and_are_reported() {
    let now = Instant::now();
    let mut reassembler = FecReassembler::default();
    let source = frame(SofaChannel::Video, 4, 10 * 500);
    let output = feed(&mut reassembler, &packets(&source, 20), &[1, 2, 3], now);
    assert!(output.is_empty());
    let mut output = Vec::new();
    reassembler.expire(now + FEC_REASSEMBLY_DEADLINE / 2, &mut output);
    assert!(output.is_empty());
    reassembler.expire(now + FEC_REASSEMBLY_DEADLINE, &mut output);
    let lost = losses(&output);
    assert_eq!(lost.len(), 1);
    assert_eq!(
        (
            lost[0].sequence,
            lost[0].fragment_count,
            lost[0].received_fragments
        ),
        (4, 12, 9)
    );
    assert_eq!(
        (lost[0].fec_fragments, lost[0].largest_missing_burst),
        (2, 3)
    );
    assert_eq!(lost[0].reason, MediaFrameLossReason::Expired);
    assert_eq!(lost[0].origin, MediaFrameLossOrigin::FragmentDeadline);
    assert_eq!(reassembler.stats().frames_lost, 1);
    // 10 data shards, 9 of 12 packets present: one more shard was needed.
    assert_eq!(reassembler.stats().unrecoverable_shards, 1);
    assert_eq!(reassembler.pending_bytes, 0);
}

#[test]
fn expired_frame_counts_received_and_recovered_shards_separately() {
    let now = Instant::now();
    let mut rx = FecReassembler::default();
    let wire = packets(&frame(SofaChannel::Video, 1, 129 * 500), 1);
    // Repair two missing data shards in the first block. The final block never arrives.
    let mut output = feed(&mut rx, &wire[2..130], &[], now);
    assert!(output.is_empty());
    rx.expire(now + FEC_REASSEMBLY_DEADLINE, &mut output);
    let lost = losses(&output);
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].received_fragments, 128);
    assert_eq!(lost[0].recovered_fragments, 2);
    assert_eq!(lost[0].largest_missing_burst, 2);
    assert_eq!(rx.stats().unrecoverable_shards, 1);
}

#[test]
fn newer_frames_retire_older_incomplete_ones_and_late_packets_are_ignored() {
    let now = Instant::now();
    let mut reassembler = FecReassembler::default();
    let older = packets(&frame(SofaChannel::Video, 1, 4 * 500), 25);
    let newer = frame(SofaChannel::Video, 2, 500);
    let audio = frame(SofaChannel::Audio, 1, 200);
    assert!(feed(&mut reassembler, &older, &[0, 1, 2], now).is_empty());
    // Audio has its own frontier and does not retire video.
    let output = feed(&mut reassembler, &packets(&audio, 20), &[], now);
    assert_eq!(delivered(&output), vec![&audio]);
    let output = feed(&mut reassembler, &packets(&newer, 20), &[], now);
    let lost = losses(&output);
    assert_eq!(lost.len(), 1);
    assert_eq!(
        (lost[0].sequence, lost[0].reason),
        (1, MediaFrameLossReason::Superseded)
    );
    assert_eq!(lost[0].origin, MediaFrameLossOrigin::ReassemblyFrontier);
    assert_eq!(delivered(&output), vec![&newer]);
    // The late packets of frame 1 and the extra parity are ignored.
    let output = feed(&mut reassembler, &older, &[3, 4], now);
    assert!(output.is_empty());
    assert_eq!(reassembler.stats().ignored, 5);
    // A stream copy of the frontier frame is ignored; an older stream frame is reported as a
    // loss rather than delivered out of order; a newer one is delivered.
    let mut output = Vec::new();
    reassembler.accept_stream_frame(frame(SofaChannel::Video, 2, 1), &mut output);
    assert!(output.is_empty());
    reassembler.accept_stream_frame(frame(SofaChannel::Video, 1, 1), &mut output);
    let lost = losses(&output);
    assert_eq!((lost.len(), lost[0].sequence), (1, 1));
    assert_eq!(lost[0].reason, MediaFrameLossReason::Superseded);
    assert!(delivered(&output).is_empty());
    assert_eq!(reassembler.stats().late_frames, 1);
    output.clear();
    let streamed = frame(SofaChannel::Video, 3, 1);
    reassembler.accept_stream_frame(streamed.clone(), &mut output);
    assert_eq!(delivered(&output), vec![&streamed]);
}

#[test]
fn a_stream_copy_of_a_partially_sent_frame_is_not_reported_as_lost() {
    let now = Instant::now();
    let mut reassembler = FecReassembler::default();
    let source = frame(SofaChannel::Video, 5, 3 * 500);
    let wire = packets(&source, 20);
    assert!(feed(&mut reassembler, &wire[..1], &[], now).is_empty());
    let mut output = Vec::new();
    reassembler.accept_stream_frame(source.clone(), &mut output);
    assert!(losses(&output).is_empty());
    assert_eq!(delivered(&output), vec![&source]);
}

#[test]
fn capacity_retires_the_oldest_frame() {
    let now = Instant::now();
    let mut reassembler = FecReassembler::default();
    let mut output = Vec::new();
    for sequence in 0..=MAX_PENDING_FRAMES as u64 {
        let wire = packets(&frame(SofaChannel::Video, 100 - sequence, 2 * 500), 50);
        reassembler
            .accept_packet(&wire[0], now + Duration::from_micros(sequence), &mut output)
            .unwrap();
    }
    let lost = losses(&output);
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].sequence, 100);
    assert_eq!(lost[0].origin, MediaFrameLossOrigin::ReassemblyCapacity);
    assert_eq!(reassembler.pending.len(), MAX_PENDING_FRAMES);
    reassembler.finish();
    assert_eq!(
        reassembler.stats().dropped_at_close,
        MAX_PENDING_FRAMES as u64
    );
    assert_eq!(reassembler.pending_bytes, 0);
}

#[test]
fn inconsistent_packets_for_one_frame_are_protocol_errors() {
    let now = Instant::now();
    let mut reassembler = FecReassembler::default();
    let mut output = Vec::new();
    let wire = packets(&frame(SofaChannel::Video, 1, 4 * 500), 25);
    reassembler
        .accept_packet(&wire[0], now, &mut output)
        .unwrap();
    for size in [3 * 500, 120] {
        let other = packets(&frame(SofaChannel::Video, 1, size), 25);
        assert_eq!(
            reassembler
                .accept_packet(&other[1], now, &mut output)
                .unwrap_err(),
            TransportError::Protocol
        );
    }
    assert_eq!(
        reassembler
            .accept_packet(&wire[1][..40], now, &mut output)
            .unwrap_err(),
        TransportError::MalformedDatagram
    );
}

#[test]
fn lone_audio_deadline_is_independent_of_held_video_and_new_packets() {
    let now = Instant::now();
    let mut rx = FecReassembler::default();
    let mut output = Vec::new();
    rx.set_stream_in_flight(true, &mut output);
    let video = frame(SofaChannel::Video, 2, 600);
    let audio = frame(SofaChannel::Audio, 1, 120);
    output.extend(feed(&mut rx, &packets(&video, 20), &[], now));
    assert_eq!(rx.held_audio_deadline(), None);
    let arrival = now + Duration::from_millis(3);
    output.extend(feed(&mut rx, &packets(&audio, 20), &[], arrival));
    let deadline = rx.held_audio_deadline().unwrap();
    assert_eq!(deadline, arrival + AUDIO_STREAM_HOLD);
    rx.expire(deadline - Duration::from_micros(1), &mut output);
    assert!(output.is_empty());
    rx.expire(deadline, &mut output);
    assert_eq!(delivered(&output), vec![&audio]);
    assert_eq!(rx.held_audio_deadline(), None);
    rx.set_stream_in_flight(false, &mut output);
    assert_eq!(delivered(&output), vec![&audio, &video]);
}

#[test]
fn a_large_video_stream_does_not_hold_audio_for_the_video_deadline() {
    let now = Instant::now();
    let mut rx = FecReassembler::default();
    let mut output = Vec::new();
    rx.set_stream_in_flight(true, &mut output);
    let video = frame(SofaChannel::Video, 2, 600);
    let audio = frame(SofaChannel::Audio, 1, 120);
    let next = frame(SofaChannel::Audio, 2, 120);
    output.extend(feed(&mut rx, &packets(&video, 20), &[], now));
    output.extend(feed(&mut rx, &packets(&audio, 20), &[], now));
    assert!(output.is_empty());
    output.extend(feed(
        &mut rx,
        &packets(&next, 20),
        &[],
        now + AUDIO_STREAM_HOLD,
    ));
    assert_eq!(delivered(&output), vec![&audio, &next]);
    let key = frame(SofaChannel::Video, 1, 300_000);
    rx.accept_stream_frame(key.clone(), &mut output);
    rx.set_stream_in_flight(false, &mut output);
    assert_eq!(delivered(&output), vec![&audio, &next, &key, &video]);
    assert!(losses(&output).is_empty());
}

#[test]
fn repaired_and_duplicated_deltas_leave_no_gap_behind_a_delayed_key() {
    let mut rx = FecReassembler::default();
    let mut output = Vec::new();
    let now = Instant::now();
    rx.set_stream_in_flight(true, &mut output);
    let key = frame(SofaChannel::Video, 1, 300_000);
    let first = frame(SofaChannel::Video, 2, 2_000);
    let second = frame(SofaChannel::Video, 3, 2_000);
    // Each block has four data shards and one repair shard. Delay the key
    // stream, reverse delivery, duplicate shard 3 and drop shard 1.
    for delta in [&second, &first] {
        let wire = packets(delta, 25);
        for index in [4, 3, 3, 2, 0] {
            rx.accept_packet(&wire[index], now, &mut output).unwrap();
        }
    }
    assert!(output.is_empty());
    rx.accept_stream_frame(key.clone(), &mut output);
    rx.set_stream_in_flight(false, &mut output);
    assert_eq!(delivered(&output), vec![&key, &first, &second]);
    assert!(losses(&output).is_empty());
    assert_eq!(rx.stats().recovered_shards, 2);
    assert_eq!(rx.stats().ignored, 2);
}

#[test]
fn fec_frames_wait_for_an_in_flight_stream_frame() {
    let now = Instant::now();
    let mut reassembler = FecReassembler::default();
    let mut output = Vec::new();
    reassembler.set_stream_in_flight(true, &mut output);
    let audio = frame(SofaChannel::Audio, 1, 100);
    let newer = frame(SofaChannel::Video, 2, 600);
    output.extend(feed(&mut reassembler, &packets(&newer, 20), &[], now));
    output.extend(feed(&mut reassembler, &packets(&audio, 20), &[], now));
    assert!(output.is_empty());
    // The older key frame arrives on its stream: it is delivered, then the held frames.
    let key = frame(SofaChannel::Video, 1, 3_000);
    reassembler.accept_stream_frame(key.clone(), &mut output);
    assert_eq!(delivered(&output), vec![&key]);
    reassembler.set_stream_in_flight(false, &mut output);
    assert_eq!(delivered(&output), vec![&key, &newer, &audio]);
    assert!(losses(&output).is_empty());
    assert_eq!(reassembler.stats().ignored, 2); // parity of the held frames

    // A stream that never arrives stops holding after the deadline.
    output.clear();
    reassembler.set_stream_in_flight(true, &mut output);
    let later = frame(SofaChannel::Video, 4, 10);
    output.extend(feed(&mut reassembler, &packets(&later, 20), &[], now));
    reassembler.expire(now + FEC_REASSEMBLY_DEADLINE / 2, &mut output);
    assert!(output.is_empty());
    reassembler.expire(now + FEC_REASSEMBLY_DEADLINE, &mut output);
    assert_eq!(delivered(&output), vec![&later]);
    // The late stream frame is then reported, not delivered out of order.
    output.clear();
    reassembler.accept_stream_frame(frame(SofaChannel::Video, 3, 10), &mut output);
    assert!(delivered(&output).is_empty());
    assert_eq!(losses(&output)[0].sequence, 3);
}
