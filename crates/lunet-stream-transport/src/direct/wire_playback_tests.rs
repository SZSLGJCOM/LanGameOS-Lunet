use super::*;

fn sample() -> PlaybackReceiveReport {
    PlaybackReceiveReport {
        video_session_id: 9,
        sequence: 2,
        submitted_frames: 60,
        decoded_frames: 56,
        presented_frames: 52,
        queue_pressure_dropped_frames: 3,
        presentation_dropped_frames: 2,
        decode_faults: 1,
        decode_fps_x100: Some(5_800),
        present_fps_x100: Some(5_600),
        target_fps: 60,
        decoded_visible_size: Some((1920, 1080)),
        present_timing: Some(PlaybackPresentTiming {
            samples: 40,
            gap_p95_micros: 18_000,
            gap_p99_micros: 20_000,
            gap_max_micros: 150_000,
            freeze_events: 1,
        }),
    }
}

#[test]
fn playback_wire_preserves_measured_unknown_and_zero_values() {
    for report in [
        sample(),
        PlaybackReceiveReport {
            decode_fps_x100: None,
            present_fps_x100: Some(0),
            decoded_visible_size: None,
            present_timing: None,
            ..sample()
        },
    ] {
        let message = ControlMessage::PlaybackReceiveReport(report);
        let encoded = encode_control(&message).unwrap();
        assert_eq!(encoded[4], 10);
        assert_eq!(encoded.len(), 5 + 18 * 8);
        assert_eq!(
            decode_control_v2(encoded[4], &encoded[5..]),
            Ok(message.clone())
        );
        assert_eq!(
            decode_control(encoded[4], &encoded[5..]),
            Err(TransportError::Protocol)
        );
        let mut appended = encoded[5..].to_vec();
        appended.extend_from_slice(&[0xa5; 17]);
        assert_eq!(decode_control_v2(encoded[4], &appended), Ok(message));
        for length in 0..18 * 8 {
            assert_eq!(
                decode_control_v2(10, &encoded[5..5 + length]),
                Err(TransportError::Protocol),
                "truncation {length}"
            );
        }
    }
}

#[test]
fn playback_wire_rejects_invalid_identity_observations_and_integer_overflow() {
    let body =
        encode_control(&ControlMessage::PlaybackReceiveReport(sample())).unwrap()[5..].to_vec();
    for (index, value) in [
        (0, 0),
        (1, 0),
        (2, 55),
        (3, 61),
        (4, 57),
        (6, 5),
        (8, u64::from(u32::MAX) + 1),
        (9, u64::from(u32::MAX) + 1),
        (10, 0),
        (10, 361),
        (10, u64::from(u16::MAX) + 1),
        (11, 0),
        (12, 0),
        (11, u64::from(u32::MAX) + 1),
        (13, 0),
        (13, 121),
        (13, u64::from(u16::MAX) + 1),
        (14, 20_001),
        (15, 150_001),
        (16, 19_999),
        (17, 41),
        (9, u64::MAX),
    ] {
        let mut malformed = body.clone();
        malformed[index * 8..index * 8 + 8].copy_from_slice(&value.to_le_bytes());
        assert_eq!(
            decode_control_v2(10, &malformed),
            Err(TransportError::Protocol),
            "field {index}, value {value}"
        );
    }
    assert!(
        encode_control(&ControlMessage::PlaybackReceiveReport(
            PlaybackReceiveReport {
                video_session_id: 0,
                ..sample()
            }
        ))
        .is_err()
    );
}

#[test]
fn presentation_timing_requires_an_observed_window_and_unambiguous_absence() {
    let observed = sample();
    let timing = observed.present_timing.unwrap();
    for invalid in [
        PlaybackReceiveReport {
            presented_frames: 0,
            ..observed
        },
        PlaybackReceiveReport {
            present_fps_x100: None,
            ..observed
        },
        PlaybackReceiveReport {
            present_timing: Some(PlaybackPresentTiming {
                samples: 0,
                ..timing
            }),
            ..observed
        },
    ] {
        assert_eq!(invalid.validate(), Err(TransportError::Protocol));
        assert!(encode_control(&ControlMessage::PlaybackReceiveReport(invalid)).is_err());
    }

    let unknown = PlaybackReceiveReport {
        present_fps_x100: None,
        present_timing: None,
        ..observed
    };
    let message = ControlMessage::PlaybackReceiveReport(unknown);
    let encoded = encode_control(&message).unwrap();
    let body = &encoded[5..];
    assert_eq!(&body[13 * 8..18 * 8], &[0; 5 * 8]);
    assert_eq!(decode_control_v2(10, body), Ok(message));
    for index in 14..18 {
        let mut malformed = body.to_vec();
        malformed[index * 8..index * 8 + 8].copy_from_slice(&1u64.to_le_bytes());
        assert_eq!(
            decode_control_v2(10, &malformed),
            Err(TransportError::Protocol),
            "absent window cannot carry field {index}"
        );
    }

    // Long pauses are elapsed presentation intervals, not bounded execution time.
    let slow = PlaybackReceiveReport {
        present_timing: Some(PlaybackPresentTiming {
            samples: 120,
            gap_p95_micros: 20_000,
            gap_p99_micros: 12_000_000,
            gap_max_micros: 30_000_000,
            freeze_events: 3,
        }),
        ..observed
    };
    let message = ControlMessage::PlaybackReceiveReport(slow);
    let encoded = encode_control(&message).unwrap();
    assert_eq!(decode_control_v2(10, &encoded[5..]), Ok(message));
}

#[test]
fn playback_sequence_is_connection_wide_and_counters_do_not_rollback() {
    let old = sample();
    assert_eq!(old.validate_after(None), Ok(()));
    assert_eq!(
        old.validate_after(Some(&old)),
        Err(TransportError::Protocol)
    );
    let next = PlaybackReceiveReport { sequence: 3, ..old };
    assert_eq!(next.validate_after(Some(&old)), Ok(()));
    for regressed in [
        PlaybackReceiveReport {
            submitted_frames: 59,
            ..next
        },
        PlaybackReceiveReport {
            decoded_frames: 55,
            ..next
        },
        PlaybackReceiveReport {
            presented_frames: 51,
            ..next
        },
        PlaybackReceiveReport {
            queue_pressure_dropped_frames: 2,
            ..next
        },
        PlaybackReceiveReport {
            presentation_dropped_frames: 1,
            ..next
        },
        PlaybackReceiveReport {
            decode_faults: 0,
            ..next
        },
    ] {
        assert_eq!(
            regressed.validate(),
            Ok(()),
            "the rollback itself is the violation"
        );
        assert_eq!(
            regressed.validate_after(Some(&old)),
            Err(TransportError::Protocol)
        );
    }
    assert_eq!(
        PlaybackReceiveReport {
            video_session_id: 10,
            sequence: 1,
            ..old
        }
        .validate_after(Some(&old)),
        Err(TransportError::Protocol)
    );
    assert_eq!(
        PlaybackReceiveReport {
            video_session_id: 10,
            decoded_visible_size: None,
            ..next
        }
        .validate_after(Some(&old)),
        Ok(())
    );
}
