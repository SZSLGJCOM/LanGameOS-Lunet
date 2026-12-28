//! Public receiver observations. No SOFA report or host policy is part of this mapping.
use crate::{playback_feedback::PlaybackMeasurements, video_ingress::VideoFeedbackSnapshot};
use lunet_stream_transport::direct_wire::{PlaybackPresentTiming, PlaybackReceiveReport};

pub(crate) fn playback_report(
    current: &VideoFeedbackSnapshot,
    measured: &PlaybackMeasurements,
    sequence: u64,
) -> Option<PlaybackReceiveReport> {
    if current.stats.closed || current.stats.received_frames == 0 {
        return None;
    }
    let target_fps = u16::try_from(
        current
            .cadence
            .numerator()
            .div_ceil(current.cadence.denominator()),
    )
    .ok()?;
    let ceiling = u32::from(target_fps) * 100;
    Some(PlaybackReceiveReport {
        video_session_id: current.session_id,
        sequence,
        submitted_frames: measured.submitted_frames,
        decoded_frames: measured.decoded_frames,
        presented_frames: measured.presented_frames,
        queue_pressure_dropped_frames: current.stats.queue_pressure_dropped_frames,
        presentation_dropped_frames: measured.presentation_dropped_frames,
        decode_faults: measured.decode_faults,
        decode_fps_x100: measured
            .decode_cadence
            .map(|cadence| cadence.fps_x100.min(ceiling)),
        present_fps_x100: measured
            .present_cadence
            .map(|cadence| cadence.fps_x100.min(ceiling)),
        target_fps,
        decoded_visible_size: measured.decoded_visible_size,
        present_timing: measured
            .present_cadence
            .map(|cadence| PlaybackPresentTiming {
                samples: cadence.samples,
                gap_p95_micros: cadence.gap_p95_micros,
                gap_p99_micros: cadence.gap_p99_micros,
                gap_max_micros: cadence.gap_max_micros,
                freeze_events: cadence.freeze_events,
            }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LunetVideoIngressStats, playback_feedback::PlaybackFeedback};
    use lunet_stream_transport::MediaFrameCadence;
    use std::time::Duration;

    fn ingress() -> VideoFeedbackSnapshot {
        VideoFeedbackSnapshot {
            session_id: 7,
            generation: 1,
            cadence: MediaFrameCadence::new(60, 1).unwrap(),
            stats: LunetVideoIngressStats {
                received_frames: 12,
                ..Default::default()
            },
        }
    }

    #[test]
    fn reports_actual_pressure_before_the_first_output_without_inventing_timing() {
        let mut current = ingress();
        current.stats.queue_pressure_dropped_frames = 4;
        current.stats.transport_loss_dropped_frames = 6;
        current.stats.keyframe_wait_dropped_frames = 2;
        let report = playback_report(&current, &PlaybackMeasurements::default(), 1).unwrap();
        report.validate().unwrap();
        assert_eq!(report.queue_pressure_dropped_frames, 4);
        assert_eq!(report.decoded_frames, 0);
        assert_eq!(report.decoded_visible_size, None);
        assert_eq!(report.decode_fps_x100, None);
        assert_eq!(report.present_fps_x100, None);
        assert_eq!(report.present_timing, None);
    }

    #[test]
    fn configuration_switch_keeps_counters_and_retires_old_size_and_cadence() {
        let mut observations = PlaybackFeedback::default();
        for index in 1..=2 {
            observations.record_submitted();
            observations
                .record_decoded(index, 1280, 720, index as u64 * 20_000_000)
                .unwrap();
            observations.record_rendered(index, index as u64 * 20_000_000 + 5_000_000);
        }
        let mut current = ingress();
        let before = playback_report(
            &current,
            &observations.snapshot(Duration::from_millis(16)),
            1,
        )
        .unwrap();
        assert_eq!(before.decode_fps_x100, Some(5000));
        assert_eq!(before.present_fps_x100, Some(5000));
        assert_eq!(before.decoded_visible_size, Some((1280, 720)));
        assert_eq!(
            before.present_timing.unwrap(),
            PlaybackPresentTiming {
                samples: 1,
                gap_p95_micros: 20_000,
                gap_p99_micros: 20_000,
                gap_max_micros: 20_000,
                freeze_events: 0,
            }
        );
        observations.begin_configuration();
        current.session_id = 8;
        current.cadence = MediaFrameCadence::new(30, 1).unwrap();
        let after = playback_report(
            &current,
            &observations.snapshot(Duration::from_millis(33)),
            2,
        )
        .unwrap();
        after.validate_after(Some(&before)).unwrap();
        assert_eq!(after.target_fps, 30);
        assert_eq!(after.submitted_frames, 2);
        assert_eq!(after.decoded_visible_size, None);
        assert_eq!(after.present_fps_x100, None);
        assert_eq!(after.present_timing, None);
    }

    #[test]
    fn no_publication_without_ingress_or_after_close() {
        let mut current = ingress();
        current.stats.received_frames = 0;
        assert!(playback_report(&current, &PlaybackMeasurements::default(), 1).is_none());
        current.stats.received_frames = 1;
        current.stats.closed = true;
        assert!(playback_report(&current, &PlaybackMeasurements::default(), 2).is_none());
    }
}
