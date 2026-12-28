use lunet_core::{
    LunetDecoderProbe, LunetDecoderProbeOutcome, LunetDeviceClass, LunetPlaybackAdmission,
    LunetPlaybackCapabilities, LunetPlaybackTarget, LunetVideoIngress,
};
use lunet_stream_protocol::{
    SofaChannel, SofaHostFramePath, SofaMediaProfile, SofaVideoCodec, SofaVideoFrame,
    encode_video_frame,
};
use lunet_stream_transport::{
    MediaFrameCadence, MediaFrameDatagram, MediaFrameLoss, MediaFrameLossOrigin,
    MediaFrameLossReason, MediaFrameSink,
};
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

fn frame(key_frame: bool) -> SofaVideoFrame {
    SofaVideoFrame {
        configuration_generation: 1,
        codec: SofaVideoCodec::H264,
        media_profile: SofaMediaProfile::sdr8_bt709_limited_420(),
        hdr_static_metadata: None,
        width: 1920,
        height: 1080,
        timestamp_us: 100,
        duration_us: 16_667,
        key_frame,
        cached_frame: false,
        source_discontinuity: false,
        host_frame_path: SofaHostFramePath::DirectCaptureZeroCopy,
        decoder_config: vec![1, 2],
        payload: vec![0, 0, 0, 1, 0x65],
    }
}

fn datagram(frame: SofaVideoFrame) -> MediaFrameDatagram {
    MediaFrameDatagram {
        channel: SofaChannel::Video,
        session_id: 7,
        sequence: 1,
        frame_id: 1,
        key_frame: Some(frame.key_frame),
        payload: encode_video_frame(&frame).unwrap(),
    }
}

fn numbered(sequence: u64, key: bool) -> MediaFrameDatagram {
    let mut video = frame(key);
    video.timestamp_us += sequence * video.duration_us;
    if !key {
        video.decoder_config.clear();
        video.payload = vec![0, 0, 0, 1, 0x41, 0x80];
    }
    MediaFrameDatagram {
        sequence,
        frame_id: sequence as u32,
        ..datagram(video)
    }
}

#[test]
fn whole_frame_blackout_stops_deltas_and_recovers_on_the_next_key() {
    let ingress = ingress();
    ingress.accept_media_frame(numbered(1, true)).unwrap();
    ingress.take_video_frame().unwrap().unwrap();
    ingress.accept_media_frame(numbered(2, false)).unwrap();
    // A burst lost every data and parity packet of frames 3 and 4: no
    // partial frame exists for the reassembler to report as a loss.
    ingress.accept_media_frame(numbered(5, false)).unwrap();
    let request = ingress.take_media_key_frame_request().unwrap();
    assert_eq!(request.video_session_id, 7);
    assert_eq!(request.reference_frame_id, None);
    ingress.accept_media_frame(numbered(6, false)).unwrap();
    assert!(ingress.take_media_key_frame_request().is_none());
    assert!(ingress.take_video_frame().unwrap().is_none());
    let stats = ingress.stats().unwrap();
    assert!(stats.waiting_for_key_frame);
    assert_eq!(stats.transport_loss_dropped_frames, 1);
    assert_eq!(stats.keyframe_wait_dropped_frames, 2);
    assert_eq!(stats.queue_pressure_dropped_frames, 0);

    ingress.accept_media_frame(numbered(7, true)).unwrap();
    ingress.accept_media_frame(numbered(8, false)).unwrap();
    assert!(ingress.take_video_frame().unwrap().unwrap().key_frame);
    assert!(!ingress.take_video_frame().unwrap().unwrap().key_frame);
    assert!(!ingress.stats().unwrap().waiting_for_key_frame);
    assert!(ingress.take_media_key_frame_request().is_none());
}

fn superseded_frame() -> MediaFrameLoss {
    MediaFrameLoss {
        channel: SofaChannel::Video,
        key_frame: Some(false),
        session_id: 7,
        sequence: 2,
        frame_id: 2,
        fragment_count: 1,
        received_fragments: 1,
        fec_fragments: 0,
        recovered_fragments: 0,
        largest_missing_burst: 0,
        reason: MediaFrameLossReason::Superseded,
        origin: MediaFrameLossOrigin::ReassemblyFrontier,
    }
}

#[test]
fn explicit_loss_and_the_following_delta_request_one_keyframe() {
    let ingress = ingress();
    ingress.accept_media_frame(numbered(1, true)).unwrap();
    ingress.accept_media_frame_loss(superseded_frame()).unwrap();
    assert!(ingress.take_media_key_frame_request().is_some());
    ingress.accept_media_frame(numbered(3, false)).unwrap();
    assert!(ingress.take_media_key_frame_request().is_none());
    assert!(ingress.take_video_frame().unwrap().is_none());
    // A second outage can also swallow the host's requested IDR.
    ingress.accept_media_frame(numbered(5, false)).unwrap();
    assert!(ingress.take_media_key_frame_request().is_some());
}

#[test]
fn late_stream_loss_cannot_invalidate_a_newer_key_after_a_gap() {
    let ingress = ingress();
    ingress.accept_media_frame(numbered(1, true)).unwrap();
    ingress.take_video_frame().unwrap().unwrap();
    ingress.accept_media_frame(numbered(4, true)).unwrap();
    assert!(ingress.take_media_key_frame_request().is_none());
    // A stalled reliable stream completed after the FEC hold deadline.
    let late = superseded_frame();
    ingress.accept_media_frame_loss(late.clone()).unwrap();
    ingress.accept_media_frame_loss(late).unwrap();
    ingress.accept_media_frame(numbered(5, false)).unwrap();
    assert!(ingress.take_media_key_frame_request().is_none());
    assert!(ingress.take_video_frame().unwrap().unwrap().key_frame);
    assert!(!ingress.take_video_frame().unwrap().unwrap().key_frame);
    assert_eq!(ingress.stats().unwrap().dropped_frames, 0);
}

fn negotiated_ingress() -> LunetVideoIngress {
    let target =
        LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60, 1).unwrap()).unwrap();
    let modes = lunet_stream_protocol::SofaReceiverVideoCapabilities {
        hdr_display: false,
        modes: vec![
            lunet_stream_protocol::SofaVideoMode {
                width: 1920,
                height: 1080,
                fps: 60,
                codec: SofaVideoCodec::H264,
                media_profile: SofaMediaProfile::default(),
            },
            lunet_stream_protocol::SofaVideoMode {
                width: 1280,
                height: 720,
                fps: 30,
                codec: SofaVideoCodec::H265,
                media_profile: SofaMediaProfile::default(),
            },
        ],
    };
    LunetVideoIngress::new(
        NonZeroU64::new(7).unwrap(),
        LunetPlaybackCapabilities::awaiting_first_surface_frame(
            LunetDeviceClass::Phone,
            target,
            SofaVideoCodec::H264,
        )
        .with_receiver_modes(modes, SofaMediaProfile::default())
        .unwrap(),
    )
}

#[test]
fn configuration_change_replaces_queued_video_and_rejects_old_generation() {
    let ingress = negotiated_ingress();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    let mut next = frame(true);
    next.configuration_generation = 2;
    next.width = 1280;
    next.height = 720;
    next.duration_us = 33_333;
    next.codec = SofaVideoCodec::H265;
    ingress.accept_media_frame(datagram(next.clone())).unwrap();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    assert_eq!(ingress.take_video_frame().unwrap(), Some(next));
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert_eq!(ingress.stats().unwrap().dropped_frames, 2);
}

#[test]
fn lost_generation_keyframe_fences_previous_frames_until_fresh_keyframe() {
    let ingress = negotiated_ingress();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    let mut next = frame(false);
    next.configuration_generation = 2;
    ingress.accept_media_frame(datagram(next.clone())).unwrap();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert!(ingress.take_media_key_frame_request().is_some());
    next.key_frame = true;
    ingress.accept_media_frame(datagram(next.clone())).unwrap();
    assert_eq!(ingress.take_video_frame().unwrap(), Some(next));
}

#[test]
fn mode_cannot_change_inside_one_configuration_generation() {
    let ingress = negotiated_ingress();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    let mut altered = frame(true);
    altered.width = 1280;
    altered.height = 720;
    altered.duration_us = 33_333;
    altered.codec = SofaVideoCodec::H265;
    assert!(ingress.accept_media_frame(datagram(altered)).is_err());
}

#[test]
fn decoder_restart_revokes_admission_and_reacquires_a_fresh_keyframe() {
    let ingress = ingress();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    ingress.restart_decoder().unwrap();
    let stats = ingress.stats().unwrap();
    assert_eq!(
        stats.admission,
        Some(LunetPlaybackAdmission::AwaitingFirstSurfaceFrame)
    );
    assert_eq!(stats.decoder_reset_dropped_frames, 1);
    assert_eq!(stats.transport_loss_dropped_frames, 0);
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert!(ingress.take_media_key_frame_request().is_some());
    ingress.accept_media_frame(datagram(frame(false))).unwrap();
    assert!(ingress.take_video_frame().unwrap().is_none());
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    assert!(ingress.take_video_frame().unwrap().is_some());
    ingress
        .record_surface_rendered_frame(LunetDecoderProbeOutcome::HardwareSurfaceReady)
        .unwrap();
    assert_eq!(
        ingress.stats().unwrap().admission,
        Some(LunetPlaybackAdmission::HardwareSurfaceReady)
    );
    ingress.close().unwrap();
    assert!(ingress.restart_decoder().is_err());
}

#[test]
fn initial_delta_frames_wait_for_a_key_frame() {
    let ingress = ingress();
    ingress.accept_media_frame(datagram(frame(false))).unwrap();
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert_eq!(
        ingress
            .take_media_key_frame_request()
            .unwrap()
            .video_session_id,
        7
    );
    assert!(ingress.take_media_key_frame_request().is_none());
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    assert!(ingress.take_video_frame().unwrap().unwrap().key_frame);
}

#[test]
fn saturated_decoder_queue_discards_the_broken_dependency_chain() {
    let ingress = ingress();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    for _ in 0..3 {
        ingress.accept_media_frame(datagram(frame(false))).unwrap();
    }
    let stats = ingress.stats().unwrap();
    assert_eq!(stats.pending_frames, 0);
    assert_eq!(stats.dropped_frames, 4);
    assert_eq!(stats.queue_pressure_dropped_frames, 3);
    assert_eq!(stats.keyframe_wait_dropped_frames, 1);
    assert_eq!(stats.transport_loss_dropped_frames, 0);
    assert!(stats.waiting_for_key_frame);
    assert!(ingress.take_media_key_frame_request().is_some());
    ingress.accept_media_frame(datagram(frame(false))).unwrap();
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert_eq!(ingress.stats().unwrap().queue_pressure_dropped_frames, 3);
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    assert!(ingress.take_video_frame().unwrap().unwrap().key_frame);
}

#[test]
fn transport_recovery_and_keyframe_wait_do_not_claim_decoder_queue_pressure() {
    let ingress = ingress();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    ingress.accept_media_frame(datagram(frame(false))).unwrap();
    ingress.request_decoder_recovery().unwrap();
    // Repeated loss notices cannot count the same invalidated frames twice.
    ingress.request_decoder_recovery().unwrap();
    for _ in 0..20 {
        ingress.accept_media_frame(datagram(frame(false))).unwrap();
    }
    let stats = ingress.stats().unwrap();
    assert_eq!(stats.transport_loss_dropped_frames, 2);
    assert_eq!(stats.keyframe_wait_dropped_frames, 20);
    assert_eq!(stats.queue_pressure_dropped_frames, 0);
    assert_eq!(stats.dropped_frames, 22);
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    assert!(ingress.take_video_frame().unwrap().unwrap().key_frame);
    assert!(!ingress.stats().unwrap().waiting_for_key_frame);
}

#[test]
fn stale_session_and_unprobed_format_cannot_reach_the_decoder() {
    let ingress = ingress();
    let mut wrong_session = datagram(frame(true));
    wrong_session.session_id = 6;
    assert!(ingress.accept_media_frame(wrong_session).is_err());
    let mut higher_cadence = frame(true);
    higher_cadence.duration_us = 8333;
    assert!(
        ingress
            .accept_media_frame(datagram(higher_cadence))
            .is_err()
    );
    let mut wrong_size = frame(true);
    wrong_size.width = 3840;
    assert!(ingress.accept_media_frame(datagram(wrong_size)).is_err());
    assert!(ingress.take_video_frame().unwrap().is_none());
}

#[test]
fn surface_release_revokes_pending_media_and_recovery() {
    let ingress = ingress();
    ingress.accept_media_frame(datagram(frame(true))).unwrap();
    ingress.close().unwrap();
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert!(ingress.take_media_key_frame_request().is_none());
    assert!(ingress.accept_media_frame(datagram(frame(true))).is_err());
    assert!(ingress.stats().unwrap().closed);
}

#[test]
fn configured_decoder_needs_a_host_frame_and_actual_render_callback() {
    let target =
        LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60, 1).unwrap()).unwrap();
    for outcome in [
        LunetDecoderProbeOutcome::HardwareSurfaceReady,
        LunetDecoderProbeOutcome::SoftwareSurfaceReady,
        LunetDecoderProbeOutcome::EmulatorSurfaceReady,
    ] {
        let ingress = LunetVideoIngress::new(
            NonZeroU64::new(7).unwrap(),
            LunetPlaybackCapabilities::awaiting_first_surface_frame(
                LunetDeviceClass::Phone,
                target,
                SofaVideoCodec::H264,
            ),
        );
        assert_eq!(
            ingress.stats().unwrap().admission,
            Some(LunetPlaybackAdmission::AwaitingFirstSurfaceFrame)
        );
        assert!(ingress.record_surface_rendered_frame(outcome).is_err());
        ingress.accept_media_frame(datagram(frame(true))).unwrap();
        assert_eq!(
            ingress.stats().unwrap().admission,
            Some(LunetPlaybackAdmission::AwaitingFirstSurfaceFrame)
        );
        ingress.take_video_frame().unwrap().unwrap();
        assert!(
            ingress
                .record_surface_rendered_frame(LunetDecoderProbeOutcome::SoftwareOnly)
                .is_err()
        );
        ingress.record_surface_rendered_frame(outcome).unwrap();
        assert_eq!(ingress.stats().unwrap().surface_rendered_frames, 1);
        assert_eq!(
            ingress.stats().unwrap().admission,
            Some(
                if outcome == LunetDecoderProbeOutcome::HardwareSurfaceReady {
                    LunetPlaybackAdmission::HardwareSurfaceReady
                } else if outcome == LunetDecoderProbeOutcome::SoftwareSurfaceReady {
                    LunetPlaybackAdmission::SoftwareSurfaceReady
                } else {
                    LunetPlaybackAdmission::EmulatorSurfaceReady
                }
            )
        );
        ingress.close().unwrap();
        assert_eq!(ingress.stats().unwrap().admission, None);
        assert!(ingress.record_surface_rendered_frame(outcome).is_err());
    }
}
