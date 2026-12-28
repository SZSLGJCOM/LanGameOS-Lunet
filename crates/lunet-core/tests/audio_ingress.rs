use lunet_core::LunetAudioIngress;
use lunet_stream_protocol::{
    AudioChannels, AudioMediaTimestamp, EncodedOpusPacket, OpusFrameDuration, OpusPacketTiming,
    SofaChannel, encode_opus_audio_payload,
};
use lunet_stream_transport::MediaFrameDatagram;
use std::{
    num::NonZeroU64,
    time::{Duration, Instant},
};

fn datagram(sequence: u64) -> MediaFrameDatagram {
    let packet = EncodedOpusPacket {
        timing: OpusPacketTiming {
            sequence,
            timestamp: AudioMediaTimestamp {
                media_time_us: sequence * 10_000,
                sample_index: sequence * 480,
            },
            channels: AudioChannels::Stereo,
            frame_duration: OpusFrameDuration::Millis10,
        },
        payload: vec![1, 2, 3],
    };
    MediaFrameDatagram {
        channel: SofaChannel::Audio,
        session_id: 1 << 63,
        sequence,
        frame_id: u32::try_from(sequence + 1).unwrap(),
        key_frame: None,
        payload: encode_opus_audio_payload(&packet).unwrap(),
    }
}
fn ingress() -> LunetAudioIngress {
    LunetAudioIngress::new(NonZeroU64::new(1 << 63).unwrap())
}

#[test]
fn high_bit_audio_identity_is_independent_from_video_and_metadata_must_match() {
    let ingress = ingress();
    let mut wrong = datagram(1);
    wrong.session_id = 7;
    assert!(ingress.accept(wrong).is_err());
    let mut wrong = datagram(1);
    wrong.sequence = 2;
    assert!(ingress.accept(wrong).is_err());
    let mut wrong = datagram(1);
    wrong.channel = SofaChannel::Video;
    assert!(ingress.accept(wrong).is_err());
    ingress.accept(datagram(1)).unwrap();
    assert_eq!(ingress.take().unwrap().unwrap().packet.timing.sequence, 1);
}

#[test]
fn bounded_reordering_waits_for_missing_predecessor_without_resetting_decoder() {
    let ingress = ingress();
    let now = Instant::now();
    ingress.accept_at(datagram(0), now).unwrap();
    ingress.take_at(now).unwrap().unwrap();
    ingress.accept_at(datagram(2), now).unwrap();
    assert!(
        ingress
            .take_at(now + Duration::from_millis(4))
            .unwrap()
            .is_none()
    );
    ingress
        .accept_at(datagram(1), now + Duration::from_millis(4))
        .unwrap();
    let first = ingress
        .take_at(now + Duration::from_millis(4))
        .unwrap()
        .unwrap();
    assert_eq!(first.packet.timing.sequence, 1);
    assert!(!first.discontinuity);
    assert!(
        !ingress
            .take_at(now + Duration::from_millis(4))
            .unwrap()
            .unwrap()
            .discontinuity
    );
}

#[test]
fn true_loss_expires_once_and_late_packets_cannot_rewind_playback() {
    let ingress = ingress();
    let now = Instant::now();
    ingress.accept_at(datagram(0), now).unwrap();
    ingress.take_at(now).unwrap().unwrap();
    ingress.accept_at(datagram(2), now).unwrap();
    assert!(
        ingress
            .take_at(now + Duration::from_millis(5))
            .unwrap()
            .unwrap()
            .discontinuity
    );
    ingress.accept_at(datagram(1), now).unwrap();
    assert!(
        ingress
            .take_at(now + Duration::from_millis(6))
            .unwrap()
            .is_none()
    );
    ingress.accept_at(datagram(3), now).unwrap();
    assert!(
        !ingress
            .take_at(now + Duration::from_millis(6))
            .unwrap()
            .unwrap()
            .discontinuity
    );
}

#[test]
fn slow_decoder_backlog_stays_bounded_and_close_revokes_audio() {
    let ingress = ingress();
    let now = Instant::now();
    for sequence in 0..20 {
        ingress.accept_at(datagram(sequence), now).unwrap();
    }
    assert_eq!(ingress.stats().unwrap().pending_packets, 6);
    assert_eq!(ingress.stats().unwrap().dropped_packets, 14);
    ingress.close().unwrap();
    assert_eq!(ingress.stats().unwrap().pending_packets, 0);
    assert!(ingress.take().unwrap().is_none());
    assert!(ingress.accept(datagram(20)).is_err());
}

#[test]
fn native_plc_request_remains_a_gap_and_never_becomes_empty_codec_input() {
    let ingress = ingress();
    let now = Instant::now();
    ingress.accept_at(datagram(0), now).unwrap();
    ingress.take_at(now).unwrap().unwrap();
    let mut empty = datagram(1);
    let mut packet = lunet_stream_protocol::decode_opus_audio_payload(&empty.payload).unwrap();
    packet.payload.clear();
    empty.payload = encode_opus_audio_payload(&packet).unwrap();
    ingress.accept_at(empty, now).unwrap();
    assert!(ingress.take_at(now).unwrap().is_none());
    ingress.accept_at(datagram(2), now).unwrap();
    let recovered = ingress
        .take_at(now + Duration::from_millis(5))
        .unwrap()
        .unwrap();
    assert!(recovered.discontinuity);
    assert!(!recovered.packet.payload.is_empty());
}
