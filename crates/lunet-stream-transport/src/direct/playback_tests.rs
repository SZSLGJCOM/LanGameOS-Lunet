//! Real QUIC coverage for playback reports: negotiated, authenticated, subscribed and bound
//! to the current video. Private control access deliberately exercises a misbehaving peer.
use super::*;
use crate::{
    AllowPairedSubscriptions, DirectHostConfig, DirectHostEvent, DirectHostListener,
    DirectHostSession, DirectSubscriptionAuthorizer, GamepadRumble, MediaFecConfig,
    MediaKeyFrameRequest, SofaLinkClientIdentity, SofaLinkHostIdentity,
    TrustedClientCertificateAllowlist,
    direct_wire::PlaybackPresentTiming,
};
use lunet_stream_protocol::{SofaChannel, SofaVideoCodec};

const WAIT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn lan_receiver_reserves_burst_capacity_without_enabling_public_probes() {
    let (_endpoint, udp) = bind_client_endpoint("192.168.0.1:4000".parse().unwrap()).unwrap();
    let udp = udp.expect("LAN reachability handle");
    let capacity = socket2::SockRef::from(&udp).recv_buffer_size().unwrap();
    // OS policy may clamp SO_RCVBUF, especially on Linux. Compare to a
    // separate socket with the same OS limit instead of assuming a fixed cap.
    let probe = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let probe = socket2::SockRef::from(&probe);
    let original = probe.recv_buffer_size().unwrap();
    probe.set_recv_buffer_size(1024 * 1024).unwrap();
    assert!(capacity >= original.max(probe.recv_buffer_size().unwrap().min(1024 * 1024)));
    let (_, public) = bind_client_endpoint("192.0.2.1:4000".parse().unwrap()).unwrap();
    assert!(public.is_none());
}

struct Pair {
    _listener: DirectHostListener,
    host: DirectHostSession,
    client: DirectQuicClientSession,
}

fn fixture(
    protocol: DirectProtocol,
    authorizer: Arc<dyn DirectSubscriptionAuthorizer>,
    media_fec: Option<MediaFecConfig>,
) -> (DirectHostListener, StreamConnectRequest) {
    let identity = SofaLinkHostIdentity::generate().unwrap();
    let host_certificate_fingerprint = identity.certificate_fingerprint().to_owned();
    let client_identity = SofaLinkClientIdentity::generate().unwrap();
    let listener = DirectHostListener::bind(DirectHostConfig {
        bind_addr: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0),
        identity,
        client_allowlist: Arc::new(TrustedClientCertificateAllowlist::new([client_identity
            .certificate_fingerprint()
            .to_owned()])),
        pairing_handler: None,
        subscription_authorizer: authorizer,
        media_fec,
        protocol,
    })
    .unwrap();
    let request = StreamConnectRequest {
        server_addr: listener.local_addr(),
        host_certificate_fingerprint,
        client_identity,
    };
    (listener, request)
}

async fn pair(host_protocol: DirectProtocol, client_protocol: DirectProtocol) -> Pair {
    let pair = media_pair(host_protocol, client_protocol, None).await;
    video(&pair.host, 9).await;
    pair
}

async fn media_pair(
    host_protocol: DirectProtocol,
    client_protocol: DirectProtocol,
    media_fec: Option<MediaFecConfig>,
) -> Pair {
    let (listener, request) = fixture(host_protocol, Arc::new(AllowPairedSubscriptions), media_fec);
    let client = DirectQuicClientSession::connect_with_protocol(request, client_protocol)
        .await
        .unwrap();
    client
        .subscribe_media_downstream(SofaLinkMediaSubscription::new([SofaVideoCodec::H264]), WAIT)
        .await
        .unwrap();
    let host = tokio::time::timeout(WAIT, listener.accept())
        .await
        .unwrap()
        .unwrap();
    Pair {
        _listener: listener,
        host,
        client,
    }
}

async fn video(host: &DirectHostSession, session_id: u64) {
    assert!(
        host.send_media_frame(
            &MediaFrameDatagram {
                channel: SofaChannel::Video,
                key_frame: Some(true),
                session_id,
                sequence: 1,
                frame_id: 1,
                payload: vec![1, 2, 3],
            },
            WAIT
        )
        .await
        .unwrap()
    );
}

struct RecoverySink {
    frames: mpsc::UnboundedSender<MediaFrameDatagram>,
    pending: Mutex<Option<MediaKeyFrameRequest>>,
}

impl MediaFrameSink for RecoverySink {
    fn accept_media_frame(&self, frame: MediaFrameDatagram) -> Result<(), TransportError> {
        self.frames.send(frame).unwrap();
        Ok(())
    }

    fn take_media_key_frame_request(&self) -> Option<MediaKeyFrameRequest> {
        self.pending.lock().unwrap().take()
    }
}

#[tokio::test]
async fn fec_video_burst_yields_and_does_not_evict_concurrent_audio() {
    let pair = media_pair(
        DirectProtocol::default(),
        DirectProtocol::default(),
        Some(MediaFecConfig::default()),
    )
    .await;
    let key = MediaFrameDatagram {
        channel: SofaChannel::Video,
        key_frame: Some(true),
        session_id: 9,
        sequence: 1,
        frame_id: 1,
        payload: vec![1; crate::direct_wire::MAX_FEC_FRAME_BYTES],
    };
    let audio = MediaFrameDatagram {
        channel: SofaChannel::Audio,
        key_frame: None,
        session_id: 10,
        sequence: 1,
        frame_id: 1,
        payload: vec![2; 120],
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let media = pair.client.spawn_media_frame_loop(Arc::new(RecoverySink {
        frames: tx,
        pending: Mutex::new(None),
    }));
    let video = pair.host.send_media_frame(&key, WAIT);
    tokio::pin!(video);
    // Poll exactly once on this single-threaded runtime. The old sender
    // could enqueue the entire IDR before giving any other task a turn.
    tokio::select! {
        biased;
        sent = &mut video => panic!("single-poll frame burst: {sent:?}"),
        _ = std::future::ready(()) => {}
    }
    let (sound, picture) = tokio::join!(biased; pair.host.send_media_frame(&audio, WAIT), video);
    assert!(sound.unwrap() && picture.unwrap());
    for expected in [&audio, &key] {
        let frame = tokio::time::timeout(WAIT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&frame, expected);
    }
    assert_eq!(pair.host.media_send_stats().fec_frames, 2);
    assert_eq!(pair.client.media_fec_receive_stats().frames_lost, 0);
    pair.client.close(b"done");
    tokio::time::timeout(WAIT, media)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn recovery_key_precedes_buffered_fec_delta_when_receiver_starts_late() {
    let pair = media_pair(
        DirectProtocol::default(),
        DirectProtocol::default(),
        Some(MediaFecConfig::default()),
    )
    .await;
    let key = MediaFrameDatagram {
        channel: SofaChannel::Video,
        key_frame: Some(true),
        session_id: 9,
        sequence: 1,
        frame_id: 1,
        payload: vec![1; crate::direct_wire::MAX_FEC_FRAME_BYTES + 1],
    };
    let delta = MediaFrameDatagram {
        channel: SofaChannel::Video,
        key_frame: Some(false),
        session_id: 9,
        sequence: 2,
        frame_id: 2,
        payload: vec![2],
    };
    assert!(pair.host.send_media_frame(&key, WAIT).await.unwrap());
    assert!(pair.host.send_media_frame(&delta, WAIT).await.unwrap());
    // QUIC has acknowledged the fallback and buffered the next datagram before
    // the application gets its first turn to accept either frame.
    tokio::time::timeout(WAIT, async {
        while pair.client.connection.stats().frame_rx.datagram == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let media = pair.client.spawn_media_frame_loop(Arc::new(RecoverySink {
        frames: tx,
        pending: Mutex::new(None),
    }));
    for expected in [key, delta] {
        let frame = tokio::time::timeout(WAIT, rx.recv()).await.unwrap().unwrap();
        assert_eq!(frame.sequence, expected.sequence);
        assert_eq!(frame, expected);
    }
    assert_eq!(pair.client.media_fec_receive_stats().late_frames, 0);
    pair.client.close(b"done");
    tokio::time::timeout(WAIT, media).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn recovery_request_survives_a_full_control_queue_without_blocking_media() {
    let pair = pair(DirectProtocol::default(), DirectProtocol::default()).await;
    let reserved = pair.client.control.reserve_many(CONTROL_QUEUE_CAPACITY).await.unwrap();
    let request = MediaKeyFrameRequest {
        video_session_id: 9,
        reference_frame_id: None,
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sink = Arc::new(RecoverySink {
        frames: tx,
        pending: Mutex::new(Some(request)),
    });
    let media = pair.client.spawn_media_frame_loop(sink.clone());
    // The current-thread runtime processes the whole receive iteration before
    // waking us. There is still no control queue slot for the single request.
    tokio::time::timeout(WAIT, rx.recv()).await.unwrap().unwrap();
    assert_eq!(*sink.pending.lock().unwrap(), Some(request));
    drop(reserved);
    let event = tokio::time::timeout(WAIT, pair.host.next_event()).await.unwrap();
    assert!(matches!(event, Some(DirectHostEvent::KeyFrameRequest(r)) if r == request));
    barrier(&pair).await;
    pair.client.close(b"done");
    tokio::time::timeout(WAIT, media).await.unwrap().unwrap().unwrap();
}

fn report(sequence: u64) -> PlaybackReceiveReport {
    PlaybackReceiveReport {
        video_session_id: 9,
        sequence,
        submitted_frames: 60,
        decoded_frames: 56,
        presented_frames: 52,
        queue_pressure_dropped_frames: 3,
        presentation_dropped_frames: 2,
        decode_faults: 1,
        decode_fps_x100: Some(5_800),
        present_fps_x100: None,
        target_fps: 60,
        decoded_visible_size: Some((1280, 720)),
        present_timing: None,
    }
}

/// The same ordered control reader must have processed earlier reports before this input.
async fn barrier(pair: &Pair) {
    pair.client
        .send_reliable_input(InputDatagram {
            session_id: 1,
            sequence: 1,
            payload: b"barrier".to_vec(),
        })
        .unwrap();
    match tokio::time::timeout(WAIT, pair.host.next_event())
        .await
        .unwrap()
    {
        Some(DirectHostEvent::Input { datagram, .. }) => assert_eq!(datagram.payload, b"barrier"),
        other => panic!("expected healthy control channel: {other:?}"),
    }
}

async fn protocol_closed(client: &DirectQuicClientSession) {
    let closed = tokio::time::timeout(WAIT, client.connection.closed())
        .await
        .unwrap();
    match closed {
        quinn::ConnectionError::ApplicationClosed(close) => {
            assert_eq!(close.error_code.into_inner(), 2)
        }
        other => panic!("expected protocol close: {other:?}"),
    }
}

#[tokio::test]
async fn negotiated_playback_reports_are_latest_only_and_consumed_once() {
    let pair = pair(DirectProtocol::default(), DirectProtocol::default()).await;
    assert!(
        pair.host
            .negotiation()
            .allows(DirectCapabilities::PLAYBACK_RECEIVE_REPORT)
    );
    assert_eq!(pair.client.send_playback_report(report(1)), Ok(true));
    let measured = PlaybackReceiveReport {
        present_fps_x100: Some(5_600),
        present_timing: Some(PlaybackPresentTiming {
            samples: 40,
            gap_p95_micros: 18_000,
            gap_p99_micros: 20_000,
            gap_max_micros: 150_000,
            freeze_events: 1,
        }),
        ..report(2)
    };
    assert_eq!(pair.client.send_playback_report(measured), Ok(true));
    barrier(&pair).await;
    assert_eq!(pair.host.take_playback_report(), Some(measured));
    assert_eq!(pair.host.take_playback_report(), None);
    barrier(&pair).await;
    pair.client.close(b"done");
}

#[tokio::test]
async fn v1_and_older_v2_peers_never_receive_playback_messages() {
    let old_v2 = DirectProtocol::Negotiate(DirectCapabilities::from_bits(0b111));
    for (host, client) in [
        (DirectProtocol::LegacyV1, DirectProtocol::default()),
        (DirectProtocol::default(), DirectProtocol::LegacyV1),
        (old_v2, DirectProtocol::default()),
        (DirectProtocol::default(), old_v2),
    ] {
        let pair = pair(host, client).await;
        assert_eq!(pair.client.send_playback_report(report(1)), Ok(false));
        barrier(&pair).await;
        assert_eq!(pair.host.take_playback_report(), None);
        pair.client.close(b"done");
    }
}

#[tokio::test]
async fn unnegotiated_raw_playback_message_is_a_protocol_error() {
    let pair = pair(
        DirectProtocol::Negotiate(DirectCapabilities::FEC_RECEIVE_REPORT),
        DirectProtocol::default(),
    )
    .await;
    pair.client
        .control
        .try_send(ControlMessage::PlaybackReceiveReport(report(1)))
        .unwrap();
    protocol_closed(&pair.client).await;
    assert_eq!(pair.host.take_playback_report(), None);
}

#[tokio::test]
async fn duplicate_sequence_and_rollback_counters_are_rejected_after_consumption() {
    for invalid in [
        report(1),
        PlaybackReceiveReport {
            queue_pressure_dropped_frames: 2,
            ..report(2)
        },
    ] {
        let pair = pair(DirectProtocol::default(), DirectProtocol::default()).await;
        pair.client.send_playback_report(report(1)).unwrap();
        barrier(&pair).await;
        assert_eq!(pair.host.take_playback_report(), Some(report(1)));
        pair.client.send_playback_report(invalid).unwrap();
        protocol_closed(&pair.client).await;
        assert_eq!(pair.host.take_playback_report(), None);
    }
}

#[tokio::test]
async fn changed_video_discards_inflight_old_observations_without_disconnect() {
    let pair = pair(DirectProtocol::default(), DirectProtocol::default()).await;
    pair.client.send_playback_report(report(1)).unwrap();
    barrier(&pair).await;
    video(&pair.host, 10).await;
    assert_eq!(pair.host.take_playback_report(), None);
    pair.client.send_playback_report(report(2)).unwrap();
    barrier(&pair).await;
    assert_eq!(pair.host.take_playback_report(), None);
    let next = PlaybackReceiveReport {
        video_session_id: 10,
        decoded_visible_size: None,
        ..report(3)
    };
    pair.client.send_playback_report(next).unwrap();
    barrier(&pair).await;
    assert_eq!(pair.host.take_playback_report(), Some(next));
    pair.client.close(b"done");
}

#[tokio::test]
async fn closing_host_discards_pending_observations_and_rejects_new_sends() {
    let pair = pair(DirectProtocol::default(), DirectProtocol::default()).await;
    pair.client.send_playback_report(report(1)).unwrap();
    barrier(&pair).await;
    pair.host.close(b"revoked");
    assert_eq!(pair.host.take_playback_report(), None);
    tokio::time::timeout(WAIT, pair.client.connection.closed())
        .await
        .unwrap();
    assert!(pair.client.send_playback_report(report(2)).is_err());
}

#[tokio::test]
async fn playback_sends_use_the_existing_bounded_control_queue() {
    let pair = pair(DirectProtocol::default(), DirectProtocol::default()).await;
    // This current-thread runtime cannot drain the writer until this synchronous loop yields.
    let available = pair.client.control.capacity();
    assert!(available <= CONTROL_QUEUE_CAPACITY);
    for sequence in 1..=available as u64 {
        assert_eq!(pair.client.send_playback_report(report(sequence)), Ok(true));
    }
    assert!(
        pair.client
            .send_playback_report(report(available as u64 + 1))
            .is_err()
    );
    pair.client.close(b"done");
}

#[tokio::test]
async fn playback_before_subscription_cannot_create_an_authorized_session() {
    let (listener, request) = fixture(
        DirectProtocol::default(),
        Arc::new(AllowPairedSubscriptions),
        None,
    );
    let client = DirectQuicClientSession::connect(request).await.unwrap();
    tokio::time::timeout(WAIT, async {
        while client.negotiation().is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(client.send_playback_report(report(1)).is_err());
    client
        .control
        .try_send(ControlMessage::PlaybackReceiveReport(report(1)))
        .unwrap();
    protocol_closed(&client).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}

struct Denied;
impl DirectSubscriptionAuthorizer for Denied {
    fn authorize(&self, _: &str, _: &SofaLinkMediaSubscription) -> Result<(), String> {
        Err("playback test denied".to_owned())
    }
}

#[tokio::test]
async fn rejected_subscription_never_enables_playback_publication() {
    let (listener, request) = fixture(DirectProtocol::default(), Arc::new(Denied), None);
    let client = DirectQuicClientSession::connect(request).await.unwrap();
    assert!(
        client
            .subscribe_media_downstream(
                SofaLinkMediaSubscription::new([SofaVideoCodec::H264]),
                WAIT
            )
            .await
            .is_err()
    );
    assert!(client.send_playback_report(report(1)).is_err());
    tokio::time::timeout(WAIT, client.connection.closed())
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn missing_client_certificate_cannot_reach_playback_subscription() {
    let (listener, request) = fixture(
        DirectProtocol::default(),
        Arc::new(AllowPairedSubscriptions),
        None,
    );
    let (endpoint, _) = bind_client_endpoint(request.server_addr).unwrap();
    let config = client_config(
        &request.host_certificate_fingerprint,
        None,
        &[LUNET_DIRECT_SESSION_ALPN_V2],
    )
    .unwrap();
    let connection = endpoint
        .connect_with(config, request.server_addr, LUNET_DIRECT_SERVER_NAME)
        .unwrap()
        .await
        .unwrap();
    match tokio::time::timeout(WAIT, connection.closed())
        .await
        .unwrap()
    {
        quinn::ConnectionError::ApplicationClosed(close) => {
            assert_eq!(close.error_code.into_inner(), 4)
        }
        other => panic!("expected missing-client-certificate rejection: {other:?}"),
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(50), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn host_gamepad_rumble_reaches_v2_client_and_skips_v1() {
    let v2 = pair(DirectProtocol::default(), DirectProtocol::default()).await;
    let sent = v2
        .host
        .send_gamepad_rumble(GamepadRumble {
            slot: 1,
            large_motor: 210,
            small_motor: 90,
        })
        .unwrap();
    assert!(sent);
    let received = tokio::time::timeout(WAIT, async {
        loop {
            if let Some(r) = v2.client.take_gamepad_rumble() {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        received,
        GamepadRumble {
            slot: 1,
            large_motor: 210,
            small_motor: 90,
        }
    );

    let v1 = pair(DirectProtocol::LegacyV1, DirectProtocol::default()).await;
    assert!(
        !v1.host
            .send_gamepad_rumble(GamepadRumble {
                slot: 0,
                large_motor: 255,
                small_motor: 0,
            })
            .unwrap()
    );
}
