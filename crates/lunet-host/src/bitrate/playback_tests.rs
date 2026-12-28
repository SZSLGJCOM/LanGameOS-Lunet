use super::*;

const VIDEO_SESSION: u64 = 17;

fn playback(sequence: u64, frames: u64) -> PlaybackReceiveReport {
    PlaybackReceiveReport {
        video_session_id: VIDEO_SESSION,
        sequence,
        submitted_frames: frames,
        decoded_frames: frames,
        presented_frames: frames.saturating_sub(2),
        queue_pressure_dropped_frames: 0,
        presentation_dropped_frames: 0,
        decode_faults: 0,
        decode_fps_x100: Some(6_000),
        present_fps_x100: Some(6_000),
        target_fps: 60,
        decoded_visible_size: Some((1280, 720)),
        present_timing: None,
    }
}

fn progress(report: &mut PlaybackReceiveReport) {
    report.sequence += 1;
    report.submitted_frames += 60;
    report.decoded_frames += 60;
    report.presented_frames += 60;
}

fn observe(
    controller: &mut BitrateController,
    network: &mut NetworkSample,
    report: Option<PlaybackReceiveReport>,
    at: Instant,
) -> Option<u32> {
    if let Some(report) = report {
        report
            .validate()
            .expect("test reports retain valid wire observations");
    }
    network.sent_packets += 100;
    controller.observe(*network, report, at)
}

#[test]
fn actual_receiver_drops_and_faults_reduce_rate_on_a_healthy_network() {
    let pressure_kinds: [fn(&mut PlaybackReceiveReport); 3] = [
        |report| report.queue_pressure_dropped_frames += 1,
        |report| {
            report.presented_frames -= 2;
            report.presentation_dropped_frames += 2;
        },
        |report| report.decode_faults += 1,
    ];
    for add_pressure in pressure_kinds {
        let start = Instant::now();
        let mut network = NetworkSample::default();
        let mut controller = BitrateController::new(8_000_000, network, Some(VIDEO_SESSION));
        let mut report = playback(1, 60);
        // Cumulative values that predate our first observation are not current pressure.
        add_pressure(&mut report);
        assert_eq!(
            observe(&mut controller, &mut network, Some(report), start),
            None
        );
        progress(&mut report);
        add_pressure(&mut report);
        assert_eq!(
            observe(
                &mut controller,
                &mut network,
                Some(report),
                start + Duration::from_secs(1)
            ),
            Some(6_400_000)
        );
        for seconds in 2..=3 {
            progress(&mut report);
            assert_eq!(
                observe(
                    &mut controller,
                    &mut network,
                    Some(report),
                    start + Duration::from_secs(seconds)
                ),
                None
            );
        }
        progress(&mut report);
        assert_eq!(
            observe(
                &mut controller,
                &mut network,
                Some(report),
                start + Duration::from_secs(4)
            ),
            Some(6_720_000)
        );
        for seconds in 5..=100 {
            progress(&mut report);
            observe(
                &mut controller,
                &mut network,
                Some(report),
                start + Duration::from_secs(seconds),
            );
        }
        assert_eq!(controller.target, 8_000_000);
    }
}

#[test]
fn network_and_playback_pressure_share_one_target_and_one_reduction() {
    let start = Instant::now();
    let mut network = NetworkSample::default();
    let mut controller = BitrateController::new(8_000_000, network, Some(VIDEO_SESSION));
    let mut report = playback(1, 60);
    observe(&mut controller, &mut network, Some(report), start);
    progress(&mut report);
    report.queue_pressure_dropped_frames += 1;
    network.lost_packets += 3;
    assert_eq!(
        observe(
            &mut controller,
            &mut network,
            Some(report),
            start + Duration::from_secs(1)
        ),
        Some(6_400_000)
    );
    // A clean network sample cannot heal receiver pressure or apply an independent target.
    for seconds in 2..=4 {
        progress(&mut report);
        report.decode_faults += 1;
        observe(
            &mut controller,
            &mut network,
            Some(report),
            start + Duration::from_secs(seconds),
        );
    }
    assert!(controller.target < 6_400_000);
}

#[test]
fn duplicate_old_and_wrong_session_reports_neither_reduce_nor_recover() {
    let start = Instant::now();
    let mut network = NetworkSample::default();
    let mut controller = BitrateController::new(8_000_000, network, Some(VIDEO_SESSION));
    let mut report = playback(1, 60);
    observe(&mut controller, &mut network, Some(report), start);
    progress(&mut report);
    report.queue_pressure_dropped_frames = 1;
    observe(
        &mut controller,
        &mut network,
        Some(report),
        start + Duration::from_secs(1),
    );
    let mut replay = report;
    replay.queue_pressure_dropped_frames = 100;
    let mut old = replay;
    old.sequence -= 1;
    let mut other_session = replay;
    other_session.sequence += 10;
    other_session.video_session_id += 1;
    for (index, invalid) in [replay, old, other_session, report].into_iter().enumerate() {
        assert_eq!(
            observe(
                &mut controller,
                &mut network,
                Some(invalid),
                start + Duration::from_secs(index as u64 + 2)
            ),
            None
        );
        assert_eq!(controller.target, 6_400_000);
    }
}

#[test]
fn regressed_counters_rebaseline_without_fake_pressure_or_recovery() {
    let start = Instant::now();
    let mut network = NetworkSample::default();
    let mut controller = BitrateController::new(8_000_000, network, Some(VIDEO_SESSION));
    let mut report = playback(1, 60);
    observe(&mut controller, &mut network, Some(report), start);
    progress(&mut report);
    report.presentation_dropped_frames = 2;
    observe(
        &mut controller,
        &mut network,
        Some(report),
        start + Duration::from_secs(1),
    );
    for seconds in 2..=4 {
        report = playback(report.sequence + 1, 120 - seconds);
        assert_eq!(
            observe(
                &mut controller,
                &mut network,
                Some(report),
                start + Duration::from_secs(seconds)
            ),
            None
        );
        assert_eq!(controller.target, 6_400_000);
    }
    for seconds in 5..=7 {
        progress(&mut report);
        observe(
            &mut controller,
            &mut network,
            Some(report),
            start + Duration::from_secs(seconds),
        );
    }
    assert_eq!(controller.target, 6_720_000);
}

#[test]
fn missing_unknown_zero_and_slow_surface_measurements_do_not_invent_loss_or_health() {
    let start = Instant::now();
    let mut network = NetworkSample::default();
    let mut controller = BitrateController::new(8_000_000, network, Some(VIDEO_SESSION));
    let mut report = playback(1, 60);
    observe(&mut controller, &mut network, Some(report), start);
    progress(&mut report);
    report.decode_faults = 1;
    observe(
        &mut controller,
        &mut network,
        Some(report),
        start + Duration::from_secs(1),
    );
    for seconds in 2..=12 {
        progress(&mut report);
        match seconds {
            2..=4 => report.present_fps_x100 = None,
            5..=7 => report.present_fps_x100 = Some(0),
            8..=10 => report.present_fps_x100 = Some(1_500),
            _ => report.decode_fps_x100 = None,
        }
        assert_eq!(
            observe(
                &mut controller,
                &mut network,
                Some(report),
                start + Duration::from_secs(seconds)
            ),
            None
        );
    }
    report.decode_fps_x100 = Some(6_000);
    report.present_fps_x100 = Some(6_000);
    for seconds in 13..=15 {
        report.sequence += 1;
        report.submitted_frames += 60;
        report.decoded_frames += 60;
        // No Surface callback progress. Absence alone is not a presentation drop.
        assert_eq!(
            observe(
                &mut controller,
                &mut network,
                Some(report),
                start + Duration::from_secs(seconds)
            ),
            None
        );
    }
    for seconds in 16..=18 {
        report.sequence += 1;
        // Static image: even previous nonzero cadence does not establish current progress.
        assert_eq!(
            observe(
                &mut controller,
                &mut network,
                Some(report),
                start + Duration::from_secs(seconds)
            ),
            None
        );
    }
    assert_eq!(controller.target, 6_400_000);
}

#[test]
fn expired_or_stopped_feedback_never_recovers_and_network_pressure_still_applies() {
    let start = Instant::now();
    let mut network = NetworkSample::default();
    let mut controller = BitrateController::new(8_000_000, network, Some(VIDEO_SESSION));
    let mut report = playback(1, 60);
    observe(&mut controller, &mut network, Some(report), start);
    progress(&mut report);
    report.decode_faults = 1;
    observe(
        &mut controller,
        &mut network,
        Some(report),
        start + Duration::from_secs(1),
    );
    // The transport consumes reports once and returns None after expiry or disconnect.
    for seconds in 2..=10 {
        assert_eq!(
            observe(
                &mut controller,
                &mut network,
                None,
                start + Duration::from_secs(seconds)
            ),
            None
        );
    }
    progress(&mut report);
    report.decode_faults += 20;
    assert_eq!(
        observe(
            &mut controller,
            &mut network,
            Some(report),
            start + Duration::from_secs(11)
        ),
        None,
        "a long gap needs a new baseline rather than replaying accumulated faults"
    );
    assert_eq!(controller.target, 6_400_000);
    network.congestion_events += 1;
    network.lost_packets += 3;
    assert_eq!(
        observe(
            &mut controller,
            &mut network,
            None,
            start + Duration::from_secs(12)
        ),
        Some(5_120_000)
    );
    let mut replacement = BitrateController::new(8_000_000, network, Some(VIDEO_SESSION + 1));
    report.video_session_id += 1;
    assert_eq!(
        observe(&mut replacement, &mut network, Some(report), start),
        None
    );
    assert_eq!(replacement.target, 8_000_000, "session state is not reused");
}

#[test]
fn occasional_surface_discard_holds_rate_but_sustained_discard_reduces_once() {
    let start = Instant::now();
    let mut network = NetworkSample::default();
    let mut controller = BitrateController::new(8_000_000, network, Some(VIDEO_SESSION));
    let mut report = playback(1, 60);
    observe(&mut controller, &mut network, Some(report), start);
    for second in 1..=4 {
        progress(&mut report);
        if second != 2 {
            report.presented_frames -= 1;
            report.presentation_dropped_frames += 1;
        }
        let update = observe(
            &mut controller,
            &mut network,
            Some(report),
            start + Duration::from_secs(second),
        );
        assert_eq!(update, (second == 4).then_some(6_400_000));
    }
    assert_eq!(controller.reduction_reason(), Some("presentation-drop"));
}

#[test]
fn receiver_recovery_and_pressure_keep_the_download_limit_fec_share_and_floor() {
    let start = Instant::now();
    let ceiling = fec_encoder_ceiling(session_ceiling(12_000_000, Some(3_000_000)), Some(20));
    assert_eq!(ceiling, 2_500_000);
    let mut network = NetworkSample::default();
    let mut controller = BitrateController::new(ceiling, network, Some(VIDEO_SESSION));
    let mut report = playback(1, 60);
    observe(&mut controller, &mut network, Some(report), start);
    for seconds in 1..=30 {
        progress(&mut report);
        report.queue_pressure_dropped_frames += 1;
        observe(
            &mut controller,
            &mut network,
            Some(report),
            start + Duration::from_secs(seconds),
        );
    }
    assert_eq!(controller.target, 500_000);
    for seconds in 31..=160 {
        progress(&mut report);
        observe(
            &mut controller,
            &mut network,
            Some(report),
            start + Duration::from_secs(seconds),
        );
    }
    assert_eq!(controller.target, ceiling);
}

fn qhd60() -> SofaVideoMode {
    SofaVideoMode {
        width: 2560,
        height: 1440,
        fps: 60,
        codec: lunet_stream_protocol::SofaVideoCodec::H265,
        media_profile: Default::default(),
    }
}

#[test]
fn sustained_receiver_backlog_keeps_detail_within_the_negotiated_video_budget() {
    let start = Instant::now();
    let audio = audio_media_bps(OpusFrameDuration::Millis5, true);
    for (ceiling, expected) in [
        (
            video_ceiling(150_000_000, audio, Some(20)),
            15_000_000..=16_000_000,
        ),
        (
            video_ceiling(40_000_000, audio, Some(20)),
            15_000_000..=16_000_000,
        ),
        (2_500_000, 500_000..=500_000),
        (300_000, 300_000..=300_000),
    ] {
        let mut network = NetworkSample::default();
        let mut controller = BitrateController::new(ceiling, network, Some(VIDEO_SESSION));
        controller.set_video_mode(qhd60());
        let mut report = playback(1, 60);
        report.decoded_visible_size = Some((2560, 1440));
        observe(&mut controller, &mut network, Some(report), start);
        // Replay the observed 1440p60 pattern: frequent queue resets, 47 decoder
        // outputs and 34 presentations per second, without any new network losses.
        for second in 1..=40 {
            report.sequence += 1;
            report.submitted_frames += 47;
            report.decoded_frames += 47;
            report.presented_frames += 34;
            report.queue_pressure_dropped_frames += 9;
            report.presentation_dropped_frames += 13;
            report.decode_fps_x100 = Some(4700);
            report.present_fps_x100 = Some(3400);
            observe(
                &mut controller,
                &mut network,
                Some(report),
                start + Duration::from_secs(second),
            );
            assert!(controller.target() <= ceiling);
        }
        assert!(
            expected.contains(&controller.target()),
            "{}",
            controller.target()
        );
    }
}

#[test]
fn network_cuts_override_the_playback_floor_and_only_healthy_progress_can_raise_them() {
    let mut now = Instant::now();
    let mut network = NetworkSample::default();
    let mut controller = BitrateController::new(124_224_000, network, Some(VIDEO_SESSION));
    controller.set_video_mode(qhd60());
    let mut report = playback(1, 60);
    // The receiver's size measurement may be absent even with valid drop counters.
    report.decoded_visible_size = None;
    let mut tick =
        |controller: &mut BitrateController, network: &mut NetworkSample, drops: bool| {
            now += Duration::from_secs(1);
            progress(&mut report);
            if drops {
                report.queue_pressure_dropped_frames += 3;
            }
            observe(controller, network, Some(report), now)
        };
    for _ in 0..30 {
        tick(&mut controller, &mut network, true);
    }
    let protected = controller.target();
    assert!(protected >= 15_000_000);
    assert_eq!(controller.reduction_reason(), Some("decode-queue"));
    network.congestion_events += 1;
    assert_eq!(tick(&mut controller, &mut network, true), None);
    network.congestion_events += 1;
    assert_eq!(
        tick(&mut controller, &mut network, true),
        Some(protected * 4 / 5)
    );
    assert_eq!(controller.reduction_reason(), Some("network-loss"));
    network.abandoned_frames += 1;
    assert!(tick(&mut controller, &mut network, true).is_some());
    let limited = controller.target();
    assert!(limited < protected * 4 / 5);
    for drops in [true, true, false, false] {
        assert_eq!(tick(&mut controller, &mut network, drops), None);
        assert_eq!(controller.target(), limited);
        assert_eq!(controller.reduction_reason(), Some("send-deadline"));
    }
    assert!(tick(&mut controller, &mut network, false).unwrap() > limited);

    // A cheaper committed mode scales the protection down. Returning to QHD
    // cannot raise the reduced target until playback actually recovers.
    controller.reconfigure(32_557_333);
    controller.set_video_mode(SofaVideoMode {
        width: 1280,
        height: 720,
        ..qhd60()
    });
    for _ in 0..20 {
        tick(&mut controller, &mut network, true);
    }
    let hd = controller.target();
    assert!((3_800_000..=4_000_000).contains(&hd));
    controller.reconfigure(124_224_000);
    controller.set_video_mode(qhd60());
    for _ in 0..4 {
        assert_eq!(tick(&mut controller, &mut network, true), None);
        assert_eq!(controller.target(), hd);
    }
}
