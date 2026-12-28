use super::*;
use crate::{LunetDeviceClass, LunetPlaybackCapabilities, LunetPlaybackTarget};
use lunet_stream_protocol::{
    SofaChannel, SofaHostFramePath, SofaMediaProfile, SofaReceiverVideoCapabilities,
    SofaVideoCodec, SofaVideoFrame, SofaVideoMode, encode_video_frame,
};
use lunet_stream_transport::{MediaFrameCadence, MediaFrameDatagram, MediaFrameSink};
use std::num::NonZeroU64;

#[test]
fn nearby_terminal_reason_reaches_output_callback_before_video_ingress_closes() {
    let target =
        LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60, 1).unwrap()).unwrap();
    let video = LunetVideoIngress::new(
        NonZeroU64::new(7).unwrap(),
        LunetPlaybackCapabilities::awaiting_first_surface_frame(
            LunetDeviceClass::Phone,
            target,
            SofaVideoCodec::H264,
        ),
    );
    let feedback = AndroidPlaybackFeedback::new();
    accept(&video, 7, 1, false);
    feedback
        .observe(&video, 1, |observer| observer.record_submitted())
        .unwrap();
    feedback.close_with_reason("peer application closed (8): failed to neutralize".to_owned());
    feedback.close();
    assert_eq!(
        feedback
            .observe(&video, 1, |observer| observer
                .record_decoded(1, 1920, 1080, 1))
            .unwrap(),
        Some(Err(
            "peer application closed (8): failed to neutralize".to_owned()
        )),
    );
    let (_, measured) = feedback.snapshot(&video).unwrap();
    assert_eq!(measured.decode_faults, 0);
}

fn mode(low: bool) -> SofaVideoMode {
    SofaVideoMode {
        width: if low { 1280 } else { 1920 },
        height: if low { 720 } else { 1080 },
        fps: if low { 30 } else { 60 },
        codec: SofaVideoCodec::H264,
        media_profile: SofaMediaProfile::default(),
    }
}

fn accept(video: &LunetVideoIngress, session_id: u64, generation: u64, low: bool) {
    let mode = mode(low);
    let frame = SofaVideoFrame {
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
    };
    video
        .accept_media_frame(MediaFrameDatagram {
            channel: SofaChannel::Video,
            session_id,
            sequence: generation,
            frame_id: generation as u32,
            key_frame: Some(true),
            payload: encode_video_frame(&frame).unwrap(),
        })
        .unwrap();
}

/// Same gate and fields the removed gameplay report read: no evidence before the
/// first ingress frame or after close; session, target FPS and measurements otherwise.
fn local_report(
    feedback: &AndroidPlaybackFeedback,
    video: &LunetVideoIngress,
) -> Option<(u64, u64, PlaybackMeasurements)> {
    let (current, measurements) = feedback.snapshot(video).unwrap();
    if current.stats.closed || current.stats.received_frames == 0 {
        return None;
    }
    let target_fps = current
        .cadence
        .numerator()
        .div_ceil(current.cadence.denominator());
    Some((current.session_id, u64::from(target_fps), measurements))
}

#[test]
fn serialized_feedback_follows_tier_switches_without_reusing_old_output_evidence() {
    let target =
        LunetPlaybackTarget::new(1920, 1080, MediaFrameCadence::new(60, 1).unwrap()).unwrap();
    let video = LunetVideoIngress::new(
        NonZeroU64::new(7).unwrap(),
        LunetPlaybackCapabilities::awaiting_first_surface_frame(
            LunetDeviceClass::Phone,
            target,
            SofaVideoCodec::H264,
        )
        .with_receiver_modes(
            SofaReceiverVideoCapabilities {
                hdr_display: false,
                modes: vec![mode(false), mode(true)],
            },
            SofaMediaProfile::default(),
        )
        .unwrap(),
    );
    let feedback = AndroidPlaybackFeedback::new();
    assert!(local_report(&feedback, &video).is_none());
    accept(&video, 7, 1, false);
    feedback
        .observe(&video, 1, |observations| {
            for index in 0..3 {
                observations.record_submitted();
                observations
                    .record_decoded(index, 1920, 1080, (index as u64 + 1) * 16_667_000)
                    .unwrap();
                if index < 2 {
                    assert!(observations.record_rendered(index, (index as u64 + 2) * 16_667_000));
                }
            }
            observations.record_decoder_fault();
        })
        .unwrap();
    let (session, target_fps, report) = local_report(&feedback, &video).unwrap();
    assert_eq!(
        (
            session,
            target_fps,
            report.decoded_visible_size.map(|size| size.0)
        ),
        (7, 60, Some(1920))
    );
    assert!(report.present_cadence.is_some());

    accept(&video, 9, 2, true);
    let (session, target_fps, report) = local_report(&feedback, &video).unwrap();
    assert_eq!(
        (
            session,
            target_fps,
            report.submitted_frames,
            report.decode_faults
        ),
        (9, 30, 3, 1)
    );
    assert!(report.decoded_visible_size.is_none());
    assert!(report.present_cadence.is_none());
    assert!(
        feedback
            .observe(&video, 1, |observations| {
                observations.record_submitted();
                observations
                    .record_decoded(10, 1920, 1080, 90_000_000)
                    .unwrap();
                observations.record_rendered(2, 90_000_000)
            })
            .unwrap()
            .is_none()
    );
    assert_eq!(
        feedback
            .observe(&video, 2, |observations| {
                observations.record_rendered(2, 90_000_000)
            })
            .unwrap(),
        Some(false)
    );
    feedback
        .observe(&video, 2, |observations| {
            observations.record_submitted();
            observations
                .record_decoded(3, 1280, 720, 100_000_000)
                .unwrap();
            assert!(observations.record_rendered(3, 110_000_000));
            assert_eq!(
                observations
                    .snapshot(std::time::Duration::from_millis(33))
                    .presentation_dropped_frames,
                0
            );
        })
        .unwrap();
    let (_, _, report) = local_report(&feedback, &video).unwrap();
    assert_eq!(
        (
            report.submitted_frames,
            report.decoded_visible_size.map(|size| size.0)
        ),
        (4, Some(1280))
    );
    assert!(report.present_cadence.is_none());

    accept(&video, 7, 3, false);
    assert!(
        feedback
            .observe(&video, 1, |_| panic!(
                "retired generation must stay rejected on switch-back"
            ))
            .unwrap()
            .is_none()
    );
    let (session, target_fps, report) = local_report(&feedback, &video).unwrap();
    assert_eq!((session, target_fps, report.submitted_frames), (7, 60, 4));
    assert!(report.decoded_visible_size.is_none());
    video.close().unwrap();
    assert!(local_report(&feedback, &video).is_none());
}
