use super::*;

fn packet() -> EncodedOpusPacket {
    EncodedOpusPacket {
        timing: OpusPacketTiming {
            sequence: 0x0807_0605_0403_0201,
            timestamp: AudioMediaTimestamp {
                media_time_us: 0x1817_1615_1413_1211,
                sample_index: 0x2827_2625_2423_2221,
            },
            channels: AudioChannels::Stereo,
            frame_duration: OpusFrameDuration::Millis10,
        },
        payload: vec![0xfc, 0xff, 0xfe],
    }
}

#[test]
fn lgsa_wire_bytes_remain_identical_for_native_and_platform_decoders() {
    let expected = [
        b'L', b'G', b'S', b'A', 1, 1, 2, 40, 1, 2, 3, 4, 5, 6, 7, 8, 0x11, 0x12, 0x13, 0x14, 0x15,
        0x16, 0x17, 0x18, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0xe0, 1, 0x80, 0xbb, 3,
        0, 0, 0, 0xfc, 0xff, 0xfe,
    ];
    assert_eq!(encode_opus_audio_payload(&packet()).unwrap(), expected);
    assert_eq!(decode_opus_audio_payload(&expected).unwrap(), packet());
}

#[test]
fn all_wire_layouts_and_durations_preserve_unsigned_timestamps() {
    for channels in [
        AudioChannels::Mono,
        AudioChannels::Stereo,
        AudioChannels::Surround51,
        AudioChannels::Surround71,
    ] {
        for frame_duration in [
            OpusFrameDuration::Millis2_5,
            OpusFrameDuration::Millis5,
            OpusFrameDuration::Millis10,
            OpusFrameDuration::Millis20,
        ] {
            let mut value = packet();
            value.timing.channels = channels;
            value.timing.frame_duration = frame_duration;
            value.timing.sequence = u64::MAX;
            value.timing.timestamp.media_time_us = u64::MAX;
            value.timing.timestamp.sample_index = u64::MAX;
            assert_eq!(
                decode_opus_audio_payload(&encode_opus_audio_payload(&value).unwrap()).unwrap(),
                value
            );
        }
    }
}

#[test]
fn payload_boundary_preserves_empty_loss_concealment_and_full_surround_packet() {
    for bytes in [0, OPUS_AUDIO_MAX_PACKET_BYTES] {
        let mut value = packet();
        value.payload = vec![0x55; bytes];
        assert_eq!(
            decode_opus_audio_payload(&encode_opus_audio_payload(&value).unwrap()).unwrap(),
            value
        );
    }
    let mut value = packet();
    value.payload = vec![0; OPUS_AUDIO_MAX_PACKET_BYTES + 1];
    assert_eq!(
        encode_opus_audio_payload(&value),
        Err(OpusAudioEnvelopeError::OversizedPayload(4_001))
    );
    let mut bytes = encode_opus_audio_payload(&packet()).unwrap();
    bytes[36..40].copy_from_slice(&4_001u32.to_le_bytes());
    assert_eq!(
        decode_opus_audio_payload(&bytes),
        Err(OpusAudioEnvelopeError::OversizedPayload(4_001))
    );
}

#[test]
fn malformed_headers_report_the_specific_wire_boundary() {
    let valid = encode_opus_audio_payload(&packet()).unwrap();
    for length in 0..OPUS_AUDIO_HEADER_LEN {
        assert_eq!(
            decode_opus_audio_payload(&valid[..length]),
            Err(OpusAudioEnvelopeError::TruncatedPacket)
        );
    }
    for (index, byte, error) in [
        (0, 0, OpusAudioEnvelopeError::InvalidMagic),
        (4, 2, OpusAudioEnvelopeError::UnsupportedVersion(2)),
        (5, 2, OpusAudioEnvelopeError::UnsupportedCodec(2)),
        (6, 3, OpusAudioEnvelopeError::UnsupportedChannels(3)),
        (7, 39, OpusAudioEnvelopeError::InvalidHeaderLength(39)),
    ] {
        let mut bytes = valid.clone();
        bytes[index] = byte;
        assert_eq!(decode_opus_audio_payload(&bytes), Err(error));
    }
    let mut bytes = valid.clone();
    bytes[32..34].copy_from_slice(&481u16.to_le_bytes());
    assert_eq!(
        decode_opus_audio_payload(&bytes),
        Err(OpusAudioEnvelopeError::InvalidFrameSamples(481))
    );
    bytes = valid.clone();
    bytes[34..36].copy_from_slice(&44_100u16.to_le_bytes());
    assert_eq!(
        decode_opus_audio_payload(&bytes),
        Err(OpusAudioEnvelopeError::UnsupportedSampleRate(44_100))
    );
    bytes = valid.clone();
    bytes.pop();
    assert_eq!(
        decode_opus_audio_payload(&bytes),
        Err(OpusAudioEnvelopeError::InvalidPayloadLength {
            expected: 3,
            actual: 2
        })
    );
    bytes = valid;
    bytes.push(0);
    assert_eq!(
        decode_opus_audio_payload(&bytes),
        Err(OpusAudioEnvelopeError::InvalidPayloadLength {
            expected: 3,
            actual: 4
        })
    );
}

#[test]
fn timing_adjacency_rejects_discontinuities_and_counter_overflow() {
    let current = packet().timing;
    let next = current.next();
    assert!(current.is_followed_by(next));
    for changed in [
        OpusPacketTiming {
            sequence: next.sequence + 1,
            ..next
        },
        OpusPacketTiming {
            timestamp: AudioMediaTimestamp {
                sample_index: 0,
                ..next.timestamp
            },
            ..next
        },
        OpusPacketTiming {
            timestamp: AudioMediaTimestamp {
                media_time_us: 0,
                ..next.timestamp
            },
            ..next
        },
        OpusPacketTiming {
            channels: AudioChannels::Surround51,
            ..next
        },
        OpusPacketTiming {
            frame_duration: OpusFrameDuration::Millis20,
            ..next
        },
    ] {
        assert!(!current.is_followed_by(changed));
    }
    let at_end = OpusPacketTiming {
        sequence: u64::MAX,
        ..current
    };
    assert!(!at_end.is_followed_by(at_end.next()));
}
