use super::*;
use crate::{LunetDeviceClass, LunetPlaybackTarget};
use lunet_stream_protocol::{
    SofaHostFramePath, SofaMediaProfile, SofaReceiverVideoCapabilities, SofaVideoCodec,
    SofaVideoMode, encode_video_frame,
};
use lunet_stream_transport::MediaFrameCadence;

fn ingress() -> LunetVideoIngress {
    let target =
        LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60, 1).unwrap()).unwrap();
    let modes = SofaReceiverVideoCapabilities {
        hdr_display: false,
        modes: vec![mode(false), mode(true)],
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
fn closed_decoder_cannot_acknowledge_a_frame_after_the_host_counter_restarts() {
    let retired = ingress();
    retired
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    let first = retired.take_video_frame().unwrap().unwrap();
    retired.close().unwrap();

    let current = ingress();
    current
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    let next = current.take_video_frame().unwrap().unwrap();
    assert_eq!(
        first.configuration_generation,
        next.configuration_generation
    );
    let outcome = LunetDecoderProbeOutcome::HardwareSurfaceReady;
    assert!(
        retired
            .record_surface_configuration(outcome, first.configuration_generation)
            .is_err()
    );
    assert_eq!(retired.stats().unwrap().surface_rendered_frames, 0);
    assert_eq!(
        current.stats().unwrap().admission,
        Some(LunetPlaybackAdmission::AwaitingFirstSurfaceFrame)
    );
    assert!(
        current
            .record_surface_configuration(outcome, next.configuration_generation)
            .unwrap()
    );
    assert_eq!(current.stats().unwrap().surface_rendered_frames, 1);
}

fn mode(low: bool) -> SofaVideoMode {
    SofaVideoMode {
        width: if low { 1280 } else { 1920 },
        height: if low { 720 } else { 1080 },
        fps: if low { 30 } else { 60 },
        codec: if low {
            SofaVideoCodec::H265
        } else {
            SofaVideoCodec::H264
        },
        media_profile: SofaMediaProfile::default(),
    }
}

fn frame(generation: u64, low: bool) -> SofaVideoFrame {
    let mode = mode(low);
    SofaVideoFrame {
        configuration_generation: generation,
        codec: mode.codec,
        media_profile: mode.media_profile,
        hdr_static_metadata: None,
        width: mode.width,
        height: mode.height,
        timestamp_us: generation * 100,
        duration_us: if low { 33_333 } else { 16_667 },
        key_frame: true,
        cached_frame: false,
        source_discontinuity: false,
        host_frame_path: SofaHostFramePath::DirectCaptureZeroCopy,
        decoder_config: vec![1, 2],
        payload: vec![0, 0, 0, 1, 0x65],
    }
}

fn datagram(session_id: u64, frame: SofaVideoFrame) -> MediaFrameDatagram {
    MediaFrameDatagram {
        channel: SofaChannel::Video,
        session_id,
        sequence: 1,
        frame_id: 1,
        key_frame: Some(frame.key_frame),
        payload: encode_video_frame(&frame).unwrap(),
    }
}

fn dependent(index: u64) -> SofaVideoFrame {
    let mut next = frame(1, false);
    next.key_frame = false;
    next.timestamp_us += index * next.duration_us;
    next
}

#[test]
fn decoder_uses_the_received_buffer_for_both_key_and_delta_frames() {
    let video = ingress();
    let mut delta = dependent(1);
    delta.decoder_config.clear();
    delta.payload.resize(64 * 1024, 7);
    for (sequence, source) in [(1, frame(1, false)), (2, delta)] {
        let mut packet = datagram(7, source.clone());
        packet.sequence = sequence;
        // FEC truncates the padding without shrinking the allocation.
        packet.payload.reserve(1024);
        let bytes = packet.payload.as_ptr_range();
        let config_start =
            packet.payload.len() - source.payload.len() - source.decoder_config.len();
        video.accept_media_frame(packet).unwrap();
        let decoded = video.take_decoder_frame().unwrap().unwrap();
        assert_eq!(decoded.payload.as_ptr_range().end, bytes.end);
        if !source.decoder_config.is_empty() {
            assert_eq!(
                decoded.decoder_config.as_ptr(),
                bytes.start.wrapping_add(config_start)
            );
        }
        assert_eq!(decoded.map_buffers(Vec::from), source);
    }
}

#[test]
fn burst_grace_requires_fresh_ordered_frames_with_bounded_time_and_memory() {
    let shared = |index| dependent(index).map_buffers(Bytes::from);
    let received = Instant::now();
    let mut queue = VecDeque::new();
    for index in 1..=3 {
        queue.push_back(QueuedFrame {
            frame: shared(index),
            received,
        });
    }
    let next = shared(4);
    assert!(short_burst(
        &queue,
        &next,
        received + Duration::from_millis(10)
    ));
    assert!(!short_burst(
        &queue,
        &next,
        received + Duration::from_millis(34)
    ));
    assert!(!short_burst(&queue, &shared(3), received));
    assert!(!short_burst(&queue, &shared(7), received));
    let mut large = shared(4);
    large.payload = Bytes::from(vec![0; BURST_BYTES]);
    assert!(!short_burst(&queue, &large, received));
    for index in 4..=6 {
        queue.push_back(QueuedFrame {
            frame: shared(index),
            received,
        });
    }
    for (index, queued) in queue.iter_mut().enumerate() {
        queued.frame.timestamp_us = 60_000 + index as u64 * 8_000;
    }
    assert!(!short_burst(&queue, &shared(7), received));
}

#[test]
fn burst_drains_in_order_and_stalled_decoder_still_restarts_from_key() {
    let video = ingress();
    video
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    video.take_video_frame().unwrap().unwrap();
    for index in 1..=4 {
        video
            .accept_media_frame(datagram(7, dependent(index)))
            .unwrap();
    }
    assert_eq!(video.stats().unwrap().burst_buffered_frames, 1);
    for index in 1..=4 {
        assert_eq!(
            video.take_video_frame().unwrap().unwrap().timestamp_us,
            dependent(index).timestamp_us
        );
    }
    assert!(video.take_media_key_frame_request().is_none());
    for index in 5..=7 {
        video
            .accept_media_frame(datagram(7, dependent(index)))
            .unwrap();
    }
    video.lock().unwrap().frames.front_mut().unwrap().received -= Duration::from_millis(50);
    video.accept_media_frame(datagram(7, dependent(8))).unwrap();
    assert!(video.take_video_frame().unwrap().is_none());
    assert!(video.take_media_key_frame_request().is_some());
    assert_eq!(video.stats().unwrap().queue_pressure_dropped_frames, 3);
}

#[test]
fn switching_configuration_rejects_outstanding_receipts_but_preserves_lifetime_counts() {
    let ingress = ingress();
    let outcome = LunetDecoderProbeOutcome::HardwareSurfaceReady;
    ingress
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    let old = ingress
        .take_video_frame()
        .unwrap()
        .unwrap()
        .configuration_generation;
    assert!(ingress.record_surface_configuration(outcome, old).unwrap());

    ingress
        .accept_media_frame(datagram(9, frame(2, true)))
        .unwrap();
    let current = ingress
        .take_video_frame()
        .unwrap()
        .unwrap()
        .configuration_generation;
    assert_ne!(old, current);
    assert!(!ingress.record_surface_configuration(outcome, old).unwrap());
    let waiting = ingress.feedback_snapshot().unwrap();
    assert_eq!(waiting.generation, current);
    assert_eq!(waiting.stats.surface_rendered_frames, 1);
    assert_eq!(
        waiting.stats.admission,
        Some(LunetPlaybackAdmission::AwaitingFirstSurfaceFrame)
    );

    assert!(
        ingress
            .record_surface_configuration(outcome, current)
            .unwrap()
    );
    let active = ingress.stats().unwrap();
    assert_eq!(active.surface_rendered_frames, 2);
    assert_eq!(
        active.admission,
        Some(LunetPlaybackAdmission::HardwareSurfaceReady)
    );
}

#[test]
fn initial_grant_cannot_be_replaced_by_another_session_with_a_newer_generation() {
    let ingress = ingress();
    assert!(
        ingress
            .accept_media_frame(datagram(9, frame(20, true)))
            .is_err()
    );
    assert_eq!(ingress.feedback_snapshot().unwrap().session_id, 7);
    assert_eq!(ingress.stats().unwrap().received_frames, 0);
    ingress
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    assert!(ingress.take_video_frame().unwrap().is_some());
}

#[test]
fn switching_tiers_and_back_updates_feedback_and_retires_old_queues() {
    let ingress = ingress();
    ingress
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    ingress
        .accept_media_frame(datagram(9, frame(2, true)))
        .unwrap();
    let current = ingress.feedback_snapshot().unwrap();
    assert_eq!((current.session_id, current.generation), (9, 2));
    assert_eq!(current.cadence, MediaFrameCadence::new(30, 1).unwrap());
    ingress
        .accept_media_frame(datagram(7, frame(3, false)))
        .unwrap();
    let mut stale = frame(2, true);
    stale.width = 320;
    ingress.accept_media_frame(datagram(9, stale)).unwrap();
    ingress
        .accept_media_frame(datagram(9, frame(3, true)))
        .unwrap();
    let current = ingress.feedback_snapshot().unwrap();
    assert_eq!((current.session_id, current.generation), (7, 3));
    assert_eq!(current.cadence, MediaFrameCadence::new(60, 1).unwrap());
    assert_eq!(ingress.take_video_frame().unwrap(), Some(frame(3, false)));
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert_eq!(current.stats.dropped_frames, 4);
}

#[test]
fn unsupported_new_tier_does_not_change_the_feedback_or_recovery_owner() {
    let ingress = ingress();
    ingress
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    let mut unsupported = frame(2, true);
    unsupported.width = 320;
    assert!(
        ingress
            .accept_media_frame(datagram(9, unsupported))
            .is_err()
    );
    let current = ingress.feedback_snapshot().unwrap();
    assert_eq!((current.session_id, current.generation), (7, 1));
    assert_eq!(ingress.take_video_frame().unwrap(), Some(frame(1, false)));
}

#[test]
fn new_generation_requires_a_configured_keyframe_even_after_the_first_packet() {
    let ingress = ingress();
    ingress
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    let mut pending = frame(2, true);
    pending.key_frame = false;
    ingress
        .accept_media_frame(datagram(9, pending.clone()))
        .unwrap();
    assert_eq!(
        ingress
            .take_media_key_frame_request()
            .unwrap()
            .video_session_id,
        9
    );
    pending.key_frame = true;
    pending.decoder_config.clear();
    ingress.accept_media_frame(datagram(9, pending)).unwrap();
    assert!(ingress.take_video_frame().unwrap().is_none());
    assert!(ingress.stats().unwrap().waiting_for_key_frame);
    ingress
        .accept_media_frame(datagram(9, frame(2, true)))
        .unwrap();
    assert_eq!(ingress.take_video_frame().unwrap(), Some(frame(2, true)));
}

#[test]
fn tier_change_revokes_old_surface_admission_until_new_frame_is_issued() {
    let ingress = ingress();
    ingress
        .accept_media_frame(datagram(7, frame(1, false)))
        .unwrap();
    ingress.take_video_frame().unwrap();
    ingress
        .record_surface_rendered_frame(LunetDecoderProbeOutcome::HardwareSurfaceReady)
        .unwrap();
    ingress
        .accept_media_frame(datagram(9, frame(2, true)))
        .unwrap();
    assert!(
        ingress
            .record_surface_rendered_frame(LunetDecoderProbeOutcome::HardwareSurfaceReady)
            .is_err()
    );
    assert_eq!(
        ingress.stats().unwrap().admission,
        Some(LunetPlaybackAdmission::AwaitingFirstSurfaceFrame)
    );
    #[cfg(feature = "android-jni")]
    {
        ingress.take_video_frame().unwrap();
        assert!(
            !ingress
                .record_surface_configuration(LunetDecoderProbeOutcome::HardwareSurfaceReady, 1)
                .unwrap()
        );
        assert!(
            ingress
                .record_surface_configuration(LunetDecoderProbeOutcome::HardwareSurfaceReady, 2)
                .unwrap()
        );
    }
}

#[test]
fn loss_invalidates_only_the_current_tier_without_reentering_the_state_lock() {
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let ingress = ingress();
        ingress
            .accept_media_frame(datagram(7, frame(1, false)))
            .unwrap();
        ingress
            .accept_media_frame(datagram(9, frame(2, true)))
            .unwrap();
        let mut loss = MediaFrameLoss {
            channel: SofaChannel::Video,
            key_frame: Some(true),
            session_id: 7,
            sequence: 1,
            frame_id: 1,
            fragment_count: 2,
            received_fragments: 1,
            fec_fragments: 0,
            recovered_fragments: 0,
            largest_missing_burst: 1,
            reason: lunet_stream_transport::MediaFrameLossReason::Expired,
            origin: lunet_stream_transport::MediaFrameLossOrigin::FragmentDeadline,
        };
        ingress.accept_media_frame_loss(loss.clone()).unwrap();
        assert_eq!(ingress.stats().unwrap().pending_frames, 1);
        loss.session_id = 9;
        ingress.accept_media_frame_loss(loss).unwrap();
        assert_eq!(ingress.stats().unwrap().pending_frames, 0);
        assert_eq!(
            ingress
                .take_media_key_frame_request()
                .unwrap()
                .video_session_id,
            9
        );
        send.send(()).unwrap();
    });
    receive
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("video loss handler must complete without recursive locking");
    worker.join().unwrap();
}

fn target_only_metadata(
    profile: SofaMediaProfile,
) -> Option<lunet_stream_protocol::SofaHdrStaticMetadata> {
    profile
        .is_hdr()
        .then_some(lunet_stream_protocol::SofaHdrStaticMetadata {
            max_content_light_level: 1000,
            max_frame_average_light_level: 400,
            max_display_mastering_luminance: 1000,
            min_display_mastering_luminance: 1,
        })
}

#[test]
fn target_only_protocol_ingress_preserves_profile_and_exact_cadence() {
    for (numerator, denominator) in [(60_000, 1001), (30, 1), (10, 1), (1, 2)] {
        let target = LunetPlaybackTarget::new(
            1920,
            1080,
            MediaFrameCadence::new(numerator, denominator).unwrap(),
        )
        .unwrap();
        for (codec, profile) in [
            (SofaVideoCodec::H264, SofaMediaProfile::default()),
            (
                SofaVideoCodec::H265,
                SofaMediaProfile::hdr10_main10_bt2020_pq_full_420(),
            ),
        ] {
            let capabilities = LunetPlaybackCapabilities::awaiting_first_surface_frame(
                LunetDeviceClass::Phone,
                target,
                codec,
            )
            .with_media_profile(profile)
            .unwrap();
            assert!(!capabilities.has_receiver_modes());
            assert!(!capabilities.supports_mode(mode(true)));
            let ingress = LunetVideoIngress::new(NonZeroU64::new(7).unwrap(), capabilities);
            let mut encoded = frame(1, false);
            encoded.codec = codec;
            encoded.media_profile = profile;
            encoded.hdr_static_metadata = target_only_metadata(profile);
            encoded.duration_us = target.cadence().frame_period().as_micros() as u64;
            // This exercises the production protocol encode/decode and ingress,
            // not a hardware decoder or HDR display.
            ingress
                .accept_media_frame(datagram(7, encoded.clone()))
                .unwrap();
            assert_eq!(ingress.take_video_frame().unwrap(), Some(encoded));
            assert_eq!(
                ingress.feedback_snapshot().unwrap().cadence,
                target.cadence()
            );
        }
    }
}

#[test]
fn target_only_protocol_ingress_rejects_profile_codec_dimensions_and_cadence_changes() {
    let target =
        LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60_000, 1001).unwrap())
            .unwrap();
    for profile in [
        SofaMediaProfile::default(),
        SofaMediaProfile::hdr10_main10_bt2020_pq_full_420(),
    ] {
        let capabilities = LunetPlaybackCapabilities::awaiting_first_surface_frame(
            LunetDeviceClass::Phone,
            target,
            SofaVideoCodec::H265,
        )
        .with_media_profile(profile)
        .unwrap();
        let mut configured = frame(1, false);
        configured.codec = SofaVideoCodec::H265;
        configured.media_profile = profile;
        configured.hdr_static_metadata = target_only_metadata(profile);
        configured.duration_us = 16_683;
        for change in ["profile", "hdr444", "codec", "width", "height", "cadence"] {
            let ingress = LunetVideoIngress::new(NonZeroU64::new(7).unwrap(), capabilities.clone());
            ingress
                .accept_media_frame(datagram(7, configured.clone()))
                .unwrap();
            let mut rejected = configured.clone();
            rejected.configuration_generation = 2;
            match change {
                "profile" => {
                    rejected.media_profile = if profile.is_hdr() {
                        SofaMediaProfile::default()
                    } else {
                        SofaMediaProfile::hdr10_main10_bt2020_pq_full_420()
                    }
                }
                "hdr444" => {
                    rejected.media_profile = SofaMediaProfile::hdr10_main44410_bt2020_pq_full_444()
                }
                "codec" => {
                    rejected.codec = SofaVideoCodec::H264;
                    rejected.media_profile = SofaMediaProfile::default();
                }
                "width" => rejected.width = 1280,
                "height" => rejected.height = 720,
                "cadence" => rejected.duration_us = 16_667,
                _ => unreachable!(),
            }
            rejected.hdr_static_metadata = target_only_metadata(rejected.media_profile);
            assert!(
                ingress.accept_media_frame(datagram(7, rejected)).is_err(),
                "{change}"
            );
            assert_eq!(
                ingress.take_video_frame().unwrap(),
                Some(configured.clone())
            );
            assert_eq!(
                ingress.feedback_snapshot().unwrap().cadence,
                target.cadence()
            );
            assert_eq!(ingress.stats().unwrap().received_frames, 1);
        }
    }
}
