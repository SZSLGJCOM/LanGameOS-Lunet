use super::*;

fn frame(channel: SofaChannel, bytes: usize) -> MediaFrameDatagram {
    MediaFrameDatagram {
        channel,
        key_frame: (channel == SofaChannel::Video).then_some(true),
        session_id: 7,
        sequence: 3,
        frame_id: 3,
        payload: (0..bytes).map(|index| (index * 31 + 7) as u8).collect(),
    }
}

#[test]
fn short_audio_frames_keep_parity_without_mtu_padding() {
    let audio = frame(SofaChannel::Audio, 120);
    let shard = path_shard_size(audio.payload.len(), 1200).unwrap();
    let encoded = encode_fec_frame(&audio, shard, MediaFecConfig::default()).unwrap();
    assert_eq!(encoded.packets.len(), 2);
    for packet in encoded.packets {
        assert_eq!(packet.len(), MIN_FEC_SHARD_BYTES + FEC_HEADER_BYTES);
        let parsed = decode_fec_packet(&packet).unwrap();
        assert_eq!(parsed.frame_bytes, 120);
        assert_eq!(parsed.data_shards, 1);
        assert_eq!(parsed.parity_shards, 1);
    }
    assert_eq!(path_shard_size(360, 1200), Some(360));
    assert_eq!(path_shard_size(10_000, 1200), Some(1200 - FEC_HEADER_BYTES));
    assert_eq!(path_shard_size(10_000, 9000), Some(MAX_FEC_SHARD_BYTES));
    assert_eq!(
        path_shard_size(120, FEC_HEADER_BYTES + MIN_FEC_SHARD_BYTES - 1),
        None
    );
}

#[test]
fn galois_field_is_consistent() {
    for value in 1..=255u8 {
        assert_eq!(gf_mul(value, gf_inv(value)), 1);
        assert_eq!(gf_mul(value, 1), value);
        assert_eq!(gf_mul(value, 0), 0);
    }
    // x^8 = x^4 + x^3 + x^2 + 1 for polynomial 0x11d.
    assert_eq!(gf_mul(0x80, 2), 0x1d);
}

#[test]
fn policy_bounds_parity_and_rejects_bad_percentages() {
    let config = MediaFecConfig::default();
    assert_eq!(config.parity_percent(), 20);
    assert_eq!(config.parity_shards(1), 1);
    assert_eq!(config.parity_shards(10), 2);
    assert_eq!(config.parity_shards(128), 26);
    assert_eq!(
        MediaFecConfig::new(100).unwrap().parity_shards(128),
        MAX_FEC_PARITY_SHARDS
    );
    assert!(MediaFecConfig::new(0).is_err());
    assert!(MediaFecConfig::new(101).is_err());
}

#[test]
fn layout_is_deterministic_and_header_is_exact() {
    let config = MediaFecConfig::default();
    let source = frame(SofaChannel::Video, 2_500);
    let encoded = encode_fec_frame(&source, 1_000, config).unwrap();
    assert_eq!(encoded.parity_packets, 1);
    let packets = encoded.packets;
    // 3 data shards (last padded) + 1 parity, one block.
    assert_eq!(packets.len(), 4);
    assert!(
        packets
            .iter()
            .all(|packet| packet.len() == FEC_HEADER_BYTES + 1_000)
    );
    assert_eq!(
        &packets[0][..4],
        &[FEC_DATAGRAM_TAG, FEC_WIRE_VERSION, 1, 2]
    );
    let last = decode_fec_packet(&packets[2]).unwrap();
    assert_eq!(
        (
            last.frame_bytes,
            last.shard_bytes,
            last.block_count,
            last.data_shards
        ),
        (2_500, 1_000, 1, 3)
    );
    assert_eq!(&last.shard[..500], &source.payload[2_000..]);
    assert!(last.shard[500..].iter().all(|byte| *byte == 0));
    assert_eq!(
        encode_fec_frame(&source, 1_000, config).unwrap().packets,
        packets
    );

    // Multi-block frame: 300 shards -> 128 + 128 + 44.
    let large = frame(SofaChannel::Video, 300 * 256 - 10);
    let packets = encode_fec_frame(&large, 256, config).unwrap().packets;
    let blocks: Vec<(usize, usize)> = (0..3)
        .map(|block| {
            let packet = packets
                .iter()
                .map(|bytes| decode_fec_packet(bytes).unwrap())
                .find(|packet| packet.block_index == block)
                .unwrap();
            (packet.data_shards, packet.parity_shards)
        })
        .collect();
    assert_eq!(blocks, vec![(128, 26), (128, 26), (44, 9)]);
    assert_eq!(packets.len(), 128 + 26 + 128 + 26 + 44 + 9);
    assert!(
        packets
            .windows(2)
            .all(|pair| pair[0].as_ptr_range().end == pair[1].as_ptr())
    );
}

#[test]
fn fec_does_not_apply_outside_its_limits() {
    let config = MediaFecConfig::default();
    let mut input = frame(SofaChannel::Video, 10);
    input.channel = SofaChannel::Input;
    assert!(encode_fec_frame(&input, 1_000, config).is_none());
    let oversized = frame(SofaChannel::Video, MAX_FEC_FRAME_BYTES + 1);
    assert!(encode_fec_frame(&oversized, 1_000, config).is_none());
    let small = frame(SofaChannel::Audio, 10);
    assert!(encode_fec_frame(&small, MIN_FEC_SHARD_BYTES - 1, config).is_none());
    assert!(encode_fec_frame(&small, MAX_FEC_SHARD_BYTES + 1, config).is_none());
    // Empty frames still send one (zero) data shard plus parity.
    let empty = frame(SofaChannel::Audio, 0);
    assert_eq!(
        encode_fec_frame(&empty, 300, config).unwrap().packets.len(),
        2
    );
}

#[test]
fn any_k_of_n_shards_rebuild_a_block() {
    let config = MediaFecConfig::new(25).unwrap();
    let source = frame(SofaChannel::Video, 20 * 400);
    let packets = encode_fec_frame(&source, 400, config).unwrap().packets;
    assert_eq!(packets.len(), 25);
    let loss_patterns: [&[usize]; 5] = [
        &[0, 1, 2, 3, 4],      // burst at the start
        &[15, 16, 17, 18, 19], // burst at the end of data
        &[0, 5, 10, 15, 24],   // spread, one parity lost
        &[3, 20, 21, 22, 23],  // one data, four parity
        &[19],
    ];
    for lost in loss_patterns {
        let mut data = source.payload.clone();
        let mut received = [true; 20];
        for &index in lost.iter().filter(|&&index| index < 20) {
            received[index] = false;
            data[index * 400..][..400].fill(0xFF);
        }
        let mut parity: Vec<_> = packets[20..]
            .iter()
            .enumerate()
            .filter(|(row, _)| !lost.contains(&(20 + row)))
            .map(|(row, packet)| (row, decode_fec_packet(packet).unwrap().shard.to_vec()))
            .collect();
        let count = received.iter().filter(|&&arrived| !arrived).count();
        assert_eq!(
            recover_block(&mut data, &received, &mut parity),
            Some(count),
            "{lost:?}"
        );
        assert_eq!(data, source.payload, "{lost:?}");
    }
}

#[test]
fn more_losses_than_parity_cannot_be_recovered_and_change_nothing() {
    let config = MediaFecConfig::new(10).unwrap();
    let source = frame(SofaChannel::Video, 10 * 300);
    let packets = encode_fec_frame(&source, 300, config).unwrap().packets;
    assert_eq!(packets.len(), 11);
    let mut data = source.payload;
    let mut received = [true; 10];
    for index in [2, 7] {
        data[index * 300..][..300].fill(0);
        received[index] = false;
    }
    let mut parity = [(0, decode_fec_packet(&packets[10]).unwrap().shard.to_vec())];
    let before = (data.clone(), parity.clone());
    assert_eq!(recover_block(&mut data, &received, &mut parity), None);
    assert_eq!((data, parity), before);
}

#[test]
fn truncated_unknown_and_inconsistent_packets_are_rejected() {
    let packets = encode_fec_frame(
        &frame(SofaChannel::Video, 1_000),
        300,
        MediaFecConfig::default(),
    )
    .unwrap()
    .packets;
    let good = &packets[0];
    assert!(decode_fec_packet(good).is_ok());
    assert_eq!(
        decode_fec_packet(&good[..good.len() - 1]).unwrap_err(),
        TransportError::MalformedDatagram
    );
    assert_eq!(
        decode_fec_packet(&good[..FEC_HEADER_BYTES - 1]).unwrap_err(),
        TransportError::MalformedDatagram
    );
    assert_eq!(
        decode_fec_packet(&[0x49; 64]).unwrap_err(),
        TransportError::MalformedDatagram
    );
    let corrupt = |offset: usize, value: u8| {
        let mut bytes = good.to_vec();
        bytes[offset] = value;
        decode_fec_packet(&bytes).unwrap_err()
    };
    assert_eq!(corrupt(1, 2), TransportError::Protocol); // unknown version
    assert_eq!(corrupt(2, 99), TransportError::Protocol); // unknown channel
    assert_eq!(corrupt(3, 3), TransportError::Protocol); // key-frame flag
    assert_eq!(corrupt(31, 2), TransportError::Protocol); // block count
    assert_eq!(corrupt(30, 1), TransportError::Protocol); // block index
    assert_eq!(corrupt(32, 5), TransportError::Protocol); // data shards
    assert_eq!(corrupt(33, 0), TransportError::Protocol); // parity shards
    assert_eq!(corrupt(34, 200), TransportError::Protocol); // shard index
    let mut oversized = good.to_vec();
    oversized[24..28].copy_from_slice(&((MAX_FEC_FRAME_BYTES + 1) as u32).to_le_bytes());
    assert_eq!(
        decode_fec_packet(&oversized).unwrap_err(),
        TransportError::Protocol
    );
}
