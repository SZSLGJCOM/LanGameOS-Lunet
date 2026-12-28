use super::*;

#[test]
fn transport_close_cause_survives_cleanup_without_becoming_a_decoder_fault() {
    let mut feedback = PlaybackFeedback::default();
    assert!(feedback.record_submitted());
    assert!(feedback.record_decoder_fault());
    let outcome = lunet_stream_transport::SofaLinkCloseOutcome::PeerApplicationClosed {
        error_code: 8,
        reason: b"host input failed: failed to neutralize previously applied input".to_vec(),
    };
    let cause = format!("会话已停止：{outcome}");
    assert!(cause.contains("peer application closed (8)"));
    assert!(cause.contains("failed to neutralize"));
    feedback.close_with_reason(cause.clone());
    feedback.close();
    feedback.close_with_reason("later cleanup".to_owned());
    feedback.begin_configuration();
    assert_eq!(feedback.record_decoded(1, 1920, 1080, 1), Err(cause));
    assert!(!feedback.record_decoder_fault());
    assert_eq!(
        feedback.snapshot(Duration::from_millis(16)).decode_faults,
        1
    );
}

fn decode(feedback: &mut PlaybackFeedback, pts: i64, nanos: u64) {
    assert!(feedback.record_submitted());
    feedback.record_decoded(pts, 1920, 1080, nanos).unwrap();
}

#[test]
fn configuration_change_keeps_totals_but_retires_output_identity_size_and_timing() {
    let mut feedback = PlaybackFeedback::default();
    decode(&mut feedback, 10, 1_000_000);
    decode(&mut feedback, 20, 20_000_000);
    assert!(feedback.record_rendered(10, 25_000_000));
    feedback.record_decoder_fault();
    feedback.begin_configuration();
    assert!(!feedback.record_rendered(20, 30_000_000));
    let snapshot = feedback.snapshot(Duration::from_millis(33));
    assert_eq!(
        (
            snapshot.submitted_frames,
            snapshot.decoded_frames,
            snapshot.presented_frames
        ),
        (2, 2, 1)
    );
    assert_eq!(snapshot.decode_faults, 1);
    assert_eq!(snapshot.presentation_dropped_frames, 0);
    assert_eq!(snapshot.decoded_visible_size, None);
    assert_eq!(snapshot.decode_cadence, None);
    assert_eq!(snapshot.present_cadence, None);
}

#[test]
fn decoder_reconstruction_retires_unresolved_callbacks_without_inventing_drops() {
    let mut feedback = PlaybackFeedback::default();
    decode(&mut feedback, 10, 1_000);
    decode(&mut feedback, 11, 1_500);
    assert!(feedback.record_presentation_drop(11));
    feedback.record_decoder_fault();
    feedback.discard_decoder_outputs();
    assert!(!feedback.record_rendered(10, 2_000));
    decode(&mut feedback, 20, 3_000);
    assert!(feedback.record_rendered(20, 4_000));
    let measurements = feedback.snapshot(Duration::from_millis(20));
    assert_eq!(measurements.decode_faults, 1);
    assert_eq!(measurements.presentation_dropped_frames, 1);
    assert_eq!(measurements.decoded_frames, 3);
    assert_eq!(measurements.presented_frames, 1);
}

#[test]
fn explicit_presentation_drop_consumes_one_output_without_inventing_callbacks() {
    let mut feedback = PlaybackFeedback::default();
    decode(&mut feedback, 10, 1_000);
    decode(&mut feedback, 20, 2_000);
    assert!(feedback.record_presentation_drop(10));
    assert!(!feedback.record_presentation_drop(10));
    assert!(!feedback.record_rendered(10, 3_000));
    assert!(feedback.record_rendered(20, 4_000));
    let snapshot = feedback.snapshot(Duration::from_millis(20));
    assert_eq!(snapshot.decoded_frames, 2);
    assert_eq!(snapshot.presented_frames, 1);
    assert_eq!(snapshot.presentation_dropped_frames, 1);
    assert_eq!(snapshot.present_cadence, None);
    assert_eq!(snapshot.decode_faults, 0);
    feedback.close();
    assert!(!feedback.record_presentation_drop(20));
}

#[test]
fn empty_and_first_frame_do_not_invent_cadence_or_requested_dimensions() {
    let mut feedback = PlaybackFeedback::default();
    assert_eq!(
        feedback.snapshot(std::time::Duration::from_millis(20)),
        PlaybackMeasurements::default()
    );
    assert!(!feedback.record_rendered(1, 10));
    assert!(feedback.record_decoded(1, 1920, 1080, 10).is_err());
    assert!(feedback.record_submitted());
    assert!(feedback.record_decoded(1, 0, 1080, 10).is_err());
    feedback.record_decoded(1, 1280, 720, 10).unwrap();
    assert!(feedback.record_rendered(1, 20));
    let snapshot = feedback.snapshot(std::time::Duration::from_millis(20));
    assert_eq!(snapshot.decoded_visible_size, Some((1280, 720)));
    assert_eq!(snapshot.decode_cadence, None);
    assert_eq!(snapshot.present_cadence, None);
    assert_eq!(snapshot.presented_frames, 1);
}

#[test]
fn batched_callbacks_use_actual_render_timestamps_and_ignore_duplicates() {
    let mut feedback = PlaybackFeedback::default();
    for index in 0..4 {
        decode(&mut feedback, index, (index as u64 + 1) * 20_000_000);
    }
    // All callbacks may arrive together. Their recorded surface times remain 50Hz.
    for index in 0..4 {
        assert!(feedback.record_rendered(index, (index as u64 + 2) * 20_000_000));
    }
    assert!(!feedback.record_rendered(3, 1_000_000_000));
    assert!(!feedback.record_rendered(99, 1_000_000_001));
    let snapshot = feedback.snapshot(std::time::Duration::from_millis(20));
    assert_eq!(snapshot.presented_frames, 4);
    assert_eq!(snapshot.decode_faults, 0);
    assert_eq!(
        snapshot.present_cadence,
        Some(PlaybackCadence {
            samples: 3,
            fps_x100: 5000,
            gap_p95_micros: 20_000,
            gap_p99_micros: 20_000,
            gap_max_micros: 20_000,
            freeze_events: 0,
        })
    );
}

#[test]
fn bounded_callback_correlation_does_not_claim_decoder_pressure() {
    let mut feedback = PlaybackFeedback::default();
    for index in 0..1000 {
        decode(&mut feedback, index, (index as u64 + 1) * 10_000_000);
    }
    assert_eq!(feedback.pending_outputs.len(), MAX_OBSERVATIONS);
    assert_eq!(feedback.decode_cadence.times.len(), MAX_OBSERVATIONS + 1);
    assert!(!feedback.record_rendered(0, 10_000_000));
    assert!(feedback.record_rendered(999, 10_000_000_000));
    let snapshot = feedback.snapshot(std::time::Duration::from_millis(20));
    assert_eq!(snapshot.decode_faults, 0);
    assert_eq!(snapshot.decoded_frames, 1000);
    assert_eq!(snapshot.presented_frames, 1);
    assert_eq!(snapshot.decode_cadence.unwrap().samples, 120);
    assert_eq!(snapshot.present_cadence, None);
}

#[test]
fn clock_regression_restarts_cadence_evidence_without_losing_frame_counts() {
    let mut feedback = PlaybackFeedback::default();
    decode(&mut feedback, 1, 20_000_000);
    decode(&mut feedback, 2, 40_000_000);
    assert!(
        feedback
            .snapshot(std::time::Duration::from_millis(20))
            .decode_cadence
            .is_some()
    );
    decode(&mut feedback, 3, 10_000_000);
    assert_eq!(
        feedback
            .snapshot(std::time::Duration::from_millis(20))
            .decode_cadence,
        None
    );
    decode(&mut feedback, 4, 30_000_000);
    let snapshot = feedback.snapshot(std::time::Duration::from_millis(20));
    assert_eq!(snapshot.decoded_frames, 4);
    assert_eq!(snapshot.decode_cadence.unwrap().fps_x100, 5000);
}

#[test]
fn close_rejects_late_callbacks_and_new_owner_has_fresh_counter_baseline() {
    let mut feedback = PlaybackFeedback::default();
    decode(&mut feedback, 1, 10);
    assert!(feedback.record_decoder_fault());
    feedback.close();
    assert!(!feedback.record_submitted());
    assert!(!feedback.record_decoder_fault());
    assert!(!feedback.record_rendered(1, 20));
    assert!(feedback.record_decoded(1, 1920, 1080, 10).is_err());
    assert_eq!(
        feedback
            .snapshot(std::time::Duration::from_millis(20))
            .decode_faults,
        1
    );
    assert_eq!(
        PlaybackFeedback::default().snapshot(std::time::Duration::from_millis(20)),
        PlaybackMeasurements::default()
    );
}

#[test]
fn silent_callbacks_expire_cadence_without_claiming_a_surface_freeze() {
    let mut feedback = PlaybackFeedback::default();
    decode(&mut feedback, 1, 20_000_000);
    decode(&mut feedback, 2, 40_000_000);
    feedback.record_rendered(1, 40_000_000);
    feedback.record_rendered(2, 60_000_000);
    let now = feedback.present_cadence.last_observed.unwrap();
    let stalled = feedback.snapshot_at(now + Duration::from_secs(10), Duration::from_millis(20));
    assert_eq!(stalled.present_cadence, None);
    assert_eq!(stalled.decode_cadence, None);
    assert_eq!(stalled.presented_frames, 2);
    assert_eq!(stalled.decode_faults, 0);
}

#[test]
fn only_completed_render_gaps_prove_a_freeze_and_one_callback_is_not_cadence() {
    let mut feedback = PlaybackFeedback::default();
    decode(&mut feedback, 0, 10_000_000);
    feedback.record_rendered(0, 20_000_000);
    let now = feedback.present_cadence.last_observed.unwrap();
    assert_eq!(
        feedback
            .snapshot_at(now + Duration::from_secs(10), Duration::from_millis(20))
            .present_cadence,
        None
    );
    for index in 1..200 {
        decode(&mut feedback, index, (index as u64 + 1) * 20_000_000);
        feedback.record_rendered(index, (index as u64 + 2) * 20_000_000);
    }
    let now = feedback.present_cadence.last_observed.unwrap();
    assert_eq!(
        feedback
            .snapshot_at(now + Duration::from_secs(10), Duration::from_millis(20))
            .present_cadence,
        None
    );
    // A late-delivered callback with a normal media render interval restores
    // cadence evidence without turning callback delivery delay into a freeze.
    decode(&mut feedback, 200, 4_020_000_000);
    feedback.record_rendered(200, 4_040_000_000);
    let restored = feedback
        .snapshot(Duration::from_millis(20))
        .present_cadence
        .unwrap();
    assert_eq!(restored.freeze_events, 0);
    // A ten-second interval in the callback's actual render timestamps does
    // prove one completed presentation gap, regardless of delivery batching.
    decode(&mut feedback, 201, 14_020_000_000);
    feedback.record_rendered(201, 14_040_000_000);
    let cadence = feedback
        .snapshot(Duration::from_millis(20))
        .present_cadence
        .unwrap();
    assert_eq!(cadence.samples, 120);
    assert_eq!(cadence.freeze_events, 1);
    assert_eq!(cadence.gap_max_micros, 10_000_000);
}
