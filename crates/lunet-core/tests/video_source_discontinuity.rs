//! The shared wire fact reaches Android without prescribing a MediaCodec operation.
use lunet_core::{
    LunetDecoderProbe, LunetDecoderProbeOutcome, LunetDeviceClass, LunetPlaybackCapabilities,
    LunetPlaybackTarget, LunetVideoIngress,
};
use lunet_stream_protocol::{
    SofaChannel, SofaHostFramePath, SofaMediaProfile, SofaVideoCodec, SofaVideoFrame,
    encode_video_frame,
};
use lunet_stream_transport::{MediaFrameCadence, MediaFrameDatagram, MediaFrameSink};
use std::num::NonZeroU64;

fn ingress() -> LunetVideoIngress {
    let target =
        LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60, 1).unwrap()).unwrap();
    LunetVideoIngress::new(
        NonZeroU64::new(7).unwrap(),
        LunetPlaybackCapabilities::from_probes(
            LunetDeviceClass::Phone,
            target,
            [LunetDecoderProbe {
                target,
                codec: SofaVideoCodec::H264,
                outcome: LunetDecoderProbeOutcome::HardwareSurfaceReady,
            }],
        )
        .unwrap(),
    )
}

fn frame(source_discontinuity: bool) -> SofaVideoFrame {
    SofaVideoFrame {
        configuration_generation: 1,
        codec: SofaVideoCodec::H264,
        media_profile: SofaMediaProfile::sdr8_bt709_limited_420(),
        hdr_static_metadata: None,
        width: 1920,
        height: 1080,
        timestamp_us: 500_000,
        duration_us: 16_667,
        key_frame: true,
        cached_frame: false,
        source_discontinuity,
        host_frame_path: SofaHostFramePath::DirectCaptureZeroCopy,
        decoder_config: vec![1, 2],
        payload: vec![0, 0, 0, 1, 0x65, 0x80],
    }
}

fn datagram(sequence: u64, frame: &SofaVideoFrame) -> MediaFrameDatagram {
    MediaFrameDatagram {
        channel: SofaChannel::Video,
        session_id: 7,
        sequence,
        frame_id: sequence as u32,
        key_frame: Some(frame.key_frame),
        payload: encode_video_frame(frame).unwrap(),
    }
}

#[test]
fn source_fact_reaches_the_exact_compressed_frame_without_resetting_admission() {
    let ingress = ingress();
    ingress
        .accept_media_frame(datagram(1, &frame(false)))
        .unwrap();
    ingress.take_video_frame().unwrap().unwrap();
    ingress
        .record_surface_rendered_frame(LunetDecoderProbeOutcome::HardwareSurfaceReady)
        .unwrap();
    let before = ingress.stats().unwrap();
    let source_boundary = frame(true);
    ingress
        .accept_media_frame(datagram(2, &source_boundary))
        .unwrap();
    assert_eq!(ingress.take_video_frame().unwrap(), Some(source_boundary));
    let after = ingress.stats().unwrap();
    assert_eq!(after.admission, before.admission);
    assert_eq!(
        after.surface_rendered_frames,
        before.surface_rendered_frames
    );
    assert_eq!(after.decoder_reset_dropped_frames, 0);
    assert!(!after.waiting_for_key_frame);
    assert!(ingress.take_media_key_frame_request().is_none());
}

#[test]
fn cached_encoded_idr_preserves_the_source_fact_and_media_identity() {
    let ingress = ingress();
    let mut boundary = frame(true);
    boundary.cached_frame = true;
    boundary.host_frame_path = SofaHostFramePath::GpuResidentCacheCopy;
    ingress.accept_media_frame(datagram(1, &boundary)).unwrap();
    assert_eq!(ingress.take_video_frame().unwrap(), Some(boundary));
}

#[test]
fn an_old_generation_source_marker_cannot_leak_into_the_current_frame() {
    let ingress = ingress();
    let mut current = frame(false);
    current.configuration_generation = 2;
    ingress.accept_media_frame(datagram(1, &current)).unwrap();
    ingress
        .accept_media_frame(datagram(2, &frame(true)))
        .unwrap();
    assert_eq!(ingress.take_video_frame().unwrap(), Some(current));
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert_eq!(ingress.stats().unwrap().dropped_frames, 1);
}

#[test]
fn pts_reordering_does_not_create_source_discontinuity_or_decoder_reset() {
    let ingress = ingress();
    for (sequence, timestamp_us) in [(1, 500_000), (2, 333_333)] {
        let mut continuous = frame(false);
        continuous.timestamp_us = timestamp_us;
        ingress
            .accept_media_frame(datagram(sequence, &continuous))
            .unwrap();
        assert_eq!(ingress.take_video_frame().unwrap(), Some(continuous));
    }
    assert_eq!(ingress.stats().unwrap().decoder_reset_dropped_frames, 0);
    assert!(!ingress.stats().unwrap().waiting_for_key_frame);
}

#[test]
fn malformed_delta_source_flag_is_rejected_before_changing_ingress_state() {
    let ingress = ingress();
    ingress
        .accept_media_frame(datagram(1, &frame(false)))
        .unwrap();
    ingress.take_video_frame().unwrap();
    let before = ingress.stats().unwrap();
    let mut delta = frame(false);
    delta.key_frame = false;
    delta.decoder_config.clear();
    delta.payload = vec![0, 0, 0, 1, 0x41, 0x80];
    let mut malformed = datagram(2, &delta);
    malformed.payload[9] |= 0x04;
    assert!(ingress.accept_media_frame(malformed).is_err());
    assert_eq!(ingress.stats().unwrap(), before);
    assert!(ingress.take_video_frame().unwrap().is_none());
}
