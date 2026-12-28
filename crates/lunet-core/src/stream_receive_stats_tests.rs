use super::*;
use lunet_stream_protocol::{SofaMediaProfile, SofaVideoCodec};
use lunet_stream_transport::{MediaFrameLossOrigin, MediaFrameLossReason};

fn loss(channel: SofaChannel, fragment_count: usize, received: usize) -> MediaFrameLoss {
    MediaFrameLoss {
        channel,
        key_frame: Some(false),
        session_id: 7,
        sequence: 1,
        frame_id: 1,
        fragment_count,
        received_fragments: received,
        fec_fragments: 0,
        recovered_fragments: 0,
        largest_missing_burst: fragment_count - received,
        reason: MediaFrameLossReason::Superseded,
        origin: MediaFrameLossOrigin::ReassemblyFrontier,
    }
}

#[test]
fn no_rate_before_enough_data_and_never_a_fake_zero() {
    let mut meter = ReceiveMeter::default();
    let empty = meter.snapshot(1_000);
    assert_eq!((empty.video_fps_x10, empty.video_kbps), (None, None));
    meter.record_video_frame(1_000, 10_000);
    meter.record_video_frame(1_016, 10_000);
    let early = meter.snapshot(1_200);
    assert_eq!((early.video_fps_x10, early.video_kbps), (None, None));
    assert_eq!(early.video_frames, 2);
}

#[test]
fn steady_sixty_fps_stream_reads_sixty_and_its_bitrate() {
    let mut meter = ReceiveMeter::default();
    // 60 fps of 20 000-byte frames for 3 s: 9 600 kbit/s.
    for index in 0..180u64 {
        meter.record_video_frame(index * 1_000 / 60, 20_000);
    }
    let now = 179 * 1_000 / 60;
    let reading = meter.snapshot(now);
    assert_eq!(reading.window_ms, RECEIVE_WINDOW_MS);
    let fps = reading.video_fps_x10.unwrap();
    assert!((595..=605).contains(&fps), "fps_x10 = {fps}");
    let kbps = reading.video_kbps.unwrap();
    assert!((9_500..=9_700).contains(&kbps), "kbps = {kbps}");
    assert_eq!(reading.video_frames, 180);
}

#[test]
fn a_stalled_stream_drops_to_zero_after_the_window() {
    let mut meter = ReceiveMeter::default();
    for index in 0..60u64 {
        meter.record_video_frame(index * 16, 5_000);
    }
    let stalled = meter.snapshot(960 + RECEIVE_WINDOW_MS + 1);
    assert_eq!(stalled.video_fps_x10, Some(0));
    assert_eq!(stalled.video_kbps, Some(0));
    assert_eq!(stalled.video_frames, 60);
}

#[test]
fn losses_split_into_unrecoverable_and_late_and_ignore_audio() {
    let mut meter = ReceiveMeter::default();
    meter.record_loss(100, &loss(SofaChannel::Video, 8, 5));
    meter.record_loss(120, &loss(SofaChannel::Video, 1, 1));
    meter.record_loss(130, &loss(SofaChannel::Audio, 1, 0));
    let now = meter.snapshot(200);
    assert_eq!((now.unrecoverable_frames, now.late_frames), (1, 1));
    assert_eq!(
        (now.window_unrecoverable_frames, now.window_late_frames),
        (1, 1)
    );
    let later = meter.snapshot(200 + RECEIVE_WINDOW_MS);
    assert_eq!((later.unrecoverable_frames, later.late_frames), (1, 1));
    assert_eq!(
        (later.window_unrecoverable_frames, later.window_late_frames),
        (0, 0)
    );
}

#[test]
fn hud_line_omits_unavailable_values() {
    let mut meter = ReceiveMeter::default();
    let line = hud_line(
        &meter.snapshot(0),
        &LocalPlaybackReading::default(),
        None,
        None,
    );
    assert!(line.starts_with("v=1 "));
    for absent in [
        "width=",
        "codec=",
        "rx_fps_x10=",
        "rx_kbps=",
        "decoded_fps_x100=",
        "failure=",
        "rtt",
    ] {
        assert!(!line.contains(absent), "{absent} in {line}");
    }
    let local = LocalPlaybackReading {
        mode: Some(SofaVideoMode {
            width: 1920,
            height: 1080,
            fps: 60,
            codec: SofaVideoCodec::H264,
            media_profile: SofaMediaProfile::default(),
        }),
        ingress_dropped_frames: 3,
        decoded_fps_x100: Some(5_990),
        ..LocalPlaybackReading::default()
    };
    for index in 0..60u64 {
        meter.record_video_frame(index * 16, 1_000);
    }
    let line = hud_line(&meter.snapshot(1_000), &local, None, Some("network-lost"));
    for present in [
        "width=1920",
        "height=1080",
        "mode_fps=60",
        "codec=h264",
        "rx_fps_x10=",
        "rx_kbps=",
        "ingress_dropped=3",
        "decoded_fps_x100=5990",
        "failure=network-lost",
    ] {
        assert!(line.contains(present), "{present} missing in {line}");
    }
    assert!(!line.contains("presented_fps_x100"));
    assert!(line.split(' ').all(|token| token.split_once('=').is_some()));
}

#[test]
fn hud_line_carries_link_and_host_stats_when_known() {
    use lunet_stream_transport::{ClientLinkStats, direct_wire::HostLiveStats};
    let mut meter = ReceiveMeter::default();
    let link = ClientLinkStats {
        rtt_micros: Some(4_200),
        lost_packets: Some(3),
        sent_packets: Some(900),
        protocol_version: Some(2),
        capabilities: Some(0b111),
        fec_frames_intact: Some(590),
        fec_frames_recovered: Some(7),
        host_live: Some(HostLiveStats {
            window_ms: Some(5_000),
            encode_fps_x100: Some(5_990),
            bitrate_kbps: Some(9_600),
            dropped_frames_total: Some(1),
            skipped_frames_total: None,
        }),
        host_warnings: Some(vec![
            "gamepad-driver-missing".to_owned(),
            "bad code".to_owned(),
            "encoder-fallback".to_owned(),
        ]),
    };
    let line = hud_line(
        &meter.snapshot(0),
        &LocalPlaybackReading::default(),
        Some(&link),
        None,
    );
    for present in [
        "rtt_us=4200",
        "lost_packets=3",
        "sent_packets=900",
        "proto=2",
        "caps=7",
        "fec_intact=590",
        "fec_recovered=7",
        "host_window_ms=5000",
        "host_fps_x100=5990",
        "host_kbps=9600",
        "host_dropped=1",
        "host_warnings=gamepad-driver-missing,encoder-fallback",
    ] {
        assert!(line.contains(present), "{present} missing in {line}");
    }
    assert!(!line.contains("host_skipped"));
    assert!(line.split(' ').all(|token| token.split_once('=').is_some()));
    // A v1 session: no host figures at all.
    let v1 = ClientLinkStats {
        protocol_version: Some(1),
        capabilities: Some(0),
        ..ClientLinkStats::default()
    };
    let line = hud_line(
        &ReceiveMeter::default().snapshot(0),
        &LocalPlaybackReading::default(),
        Some(&v1),
        None,
    );
    assert!(line.contains("proto=1"));
    assert!(!line.contains("host_"));
    assert!(!line.contains("rtt_us"));
}
