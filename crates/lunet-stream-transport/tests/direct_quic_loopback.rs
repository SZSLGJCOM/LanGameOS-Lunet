//! Loopback integration test of the Lunet direct-QUIC backend: handshake, certificate pinning,
//! client-certificate allowlist, pairing channel, subscription, media frames in per-channel order
//! over FEC datagrams and the reliable stream fallback, key-frame feedback, reliable and datagram
//! input, clipboard and close classification.
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use lunet_stream_protocol::{PairingOperation, PairingResponseStatus, SofaChannel, SofaVideoCodec};
use lunet_stream_transport::{
    AllowPairedSubscriptions, ConnectFailureKind, DirectHostConfig, DirectHostEvent,
    DirectHostListener, DirectQuicClientSession, DirectQuicStreamConnector,
    DirectSubscriptionAuthorizer, InputDatagram, InputDeliveryMode, MediaFecConfig,
    MediaFrameDatagram, MediaFrameSink, MediaKeyFrameRequest, PairingPeerContext, PairingRequest,
    PairingRequestHandler, PairingRequestResult, SofaInputPermissionSnapshot,
    SofaLinkClientIdentity, SofaLinkCloseOutcome, SofaLinkHostIdentity, SofaLinkMediaRouteClass,
    SofaLinkMediaSubscription, StreamClientSession, StreamConnectRequest, StreamConnector,
    TransportError, TrustedClientCertificateAllowlist, direct_wire,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const WAIT: Duration = Duration::from_secs(10);

type SeenPairing = (PairingOperation, Option<String>, Vec<u8>);

struct RecordingPairing(Mutex<Vec<SeenPairing>>);

#[async_trait]
impl PairingRequestHandler for RecordingPairing {
    async fn handle_pairing_request(
        &self,
        context: PairingPeerContext,
        operation: PairingOperation,
        payload: Vec<u8>,
    ) -> PairingRequestResult {
        self.0.lock().unwrap().push((
            operation,
            context.certificate_fingerprint.clone(),
            payload.clone(),
        ));
        if operation == PairingOperation::ActiveSession && context.certificate_fingerprint.is_none()
        {
            return PairingRequestResult::rejected(b"identity required".to_vec());
        }
        PairingRequestResult::ok([b"echo:".as_slice(), &payload].concat())
    }
}

struct OnlyH264;

impl DirectSubscriptionAuthorizer for OnlyH264 {
    fn authorize(&self, _: &str, subscription: &SofaLinkMediaSubscription) -> Result<(), String> {
        if subscription.video_codecs.first() == Some(&SofaVideoCodec::H264) {
            Ok(())
        } else {
            Err("codec not offered".to_owned())
        }
    }
}

struct ChannelSink {
    frames: mpsc::UnboundedSender<MediaFrameDatagram>,
    key_frame_request: Mutex<Option<MediaKeyFrameRequest>>,
}

impl MediaFrameSink for ChannelSink {
    fn accept_media_frame(&self, frame: MediaFrameDatagram) -> Result<(), TransportError> {
        self.frames
            .send(frame)
            .map_err(|_| TransportError::Media("test receiver dropped".to_owned()))
    }

    fn take_media_key_frame_request(&self) -> Option<MediaKeyFrameRequest> {
        self.key_frame_request.lock().unwrap().take()
    }
}

fn loopback() -> SocketAddr {
    SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0)
}

fn frame(channel: SofaChannel, sequence: u64, bytes: usize) -> MediaFrameDatagram {
    MediaFrameDatagram {
        channel,
        key_frame: (channel == SofaChannel::Video).then_some(sequence == 1),
        session_id: if channel == SofaChannel::Video { 7 } else { 8 },
        sequence,
        frame_id: sequence as u32,
        payload: (0..bytes)
            .map(|index| (index as u64 ^ sequence) as u8)
            .collect(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_quic_loopback_session_end_to_end() {
    let host_identity = SofaLinkHostIdentity::generate().unwrap();
    let host_fingerprint = host_identity.certificate_fingerprint().to_owned();
    let paired = SofaLinkClientIdentity::generate().unwrap();
    let stranger = SofaLinkClientIdentity::generate().unwrap();
    let allowlist = Arc::new(TrustedClientCertificateAllowlist::default());
    let pairing = Arc::new(RecordingPairing(Mutex::new(Vec::new())));
    let listener = Arc::new(
        DirectHostListener::bind(DirectHostConfig {
            bind_addr: loopback(),
            identity: host_identity,
            client_allowlist: allowlist.clone(),
            pairing_handler: Some(pairing.clone()),
            subscription_authorizer: Arc::new(OnlyH264),
            media_fec: Some(MediaFecConfig::default()),
            protocol: Default::default(),
        })
        .unwrap(),
    );
    assert_eq!(listener.certificate_fingerprint(), host_fingerprint);
    let server_addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), listener.local_addr().port());
    let connector = DirectQuicStreamConnector;

    // Fingerprint pinning: a wrong host pin fails the TLS handshake for pairing and sessions.
    let wrong_pin = stranger.certificate_fingerprint().to_owned();
    let refused = connector
        .pairing_request(PairingRequest {
            server_addr,
            expected_server_fingerprint: wrong_pin.clone(),
            client_identity: None,
            operation: PairingOperation::Exchange,
            payload: b"x".to_vec(),
        })
        .await;
    assert!(
        matches!(refused, Err(TransportError::Quic(_))),
        "{refused:?}"
    );
    let refused = connector
        .connect(StreamConnectRequest {
            server_addr,
            host_certificate_fingerprint: wrong_pin,
            client_identity: paired.clone(),
        })
        .await;
    // Typed since `ConnectFailureKind`; the text is still the QUIC error's.
    match &refused {
        Err(
            error @ TransportError::Connect {
                kind: ConnectFailureKind::HostIdentityChanged,
                ..
            },
        ) => assert!(
            error.to_string().starts_with("QUIC transport error: "),
            "{error}"
        ),
        other => panic!("{:?}", other.as_ref().err()),
    }

    // Pairing before trust: no client certificate, the handler sees no fingerprint.
    let exchanged = connector
        .pairing_request(PairingRequest {
            server_addr,
            expected_server_fingerprint: host_fingerprint.to_uppercase(),
            client_identity: None,
            operation: PairingOperation::Exchange,
            payload: b"hello".to_vec(),
        })
        .await
        .unwrap();
    assert_eq!(exchanged.status, PairingResponseStatus::Ok);
    assert_eq!(exchanged.payload, b"echo:hello");

    // An unpaired certificate is refused during the handshake.
    let unpaired = connector
        .pairing_request(PairingRequest {
            server_addr,
            expected_server_fingerprint: host_fingerprint.clone(),
            client_identity: Some(stranger.clone()),
            operation: PairingOperation::ActiveSession,
            payload: Vec::new(),
        })
        .await;
    assert!(unpaired.is_err());
    let unpaired_session = connector
        .connect(StreamConnectRequest {
            server_addr,
            host_certificate_fingerprint: host_fingerprint.clone(),
            client_identity: stranger.clone(),
        })
        .await;
    if let Ok(session) = unpaired_session {
        // TLS 1.3 client auth can fail after the client considers the handshake complete.
        let refused = session
            .subscribe_media_downstream(
                SofaLinkMediaSubscription::new([SofaVideoCodec::H264]),
                WAIT,
            )
            .await;
        assert!(refused.is_err());
    }

    // After pairing, the same certificate is authenticated on the pairing channel.
    allowlist.insert(paired.certificate_fingerprint());
    let active = connector
        .pairing_request(PairingRequest {
            server_addr,
            expected_server_fingerprint: host_fingerprint.clone(),
            client_identity: Some(paired.clone()),
            operation: PairingOperation::ActiveSession,
            payload: b"{}".to_vec(),
        })
        .await
        .unwrap();
    assert_eq!(active.status, PairingResponseStatus::Ok);
    {
        let seen = pairing.0.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(
            seen[0],
            (PairingOperation::Exchange, None, b"hello".to_vec())
        );
        assert_eq!(
            seen[1],
            (
                PairingOperation::ActiveSession,
                Some(paired.certificate_fingerprint().to_owned()),
                b"{}".to_vec()
            )
        );
    }

    // A subscription the authorizer refuses is reported to the receiver.
    let rejected = connector
        .connect(StreamConnectRequest {
            server_addr,
            host_certificate_fingerprint: host_fingerprint.clone(),
            client_identity: paired.clone(),
        })
        .await
        .unwrap();
    let error = rejected
        .subscribe_media_downstream(SofaLinkMediaSubscription::new([SofaVideoCodec::H265]), WAIT)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("codec not offered"), "{error}");

    // Accepted session (concrete type, to read its FEC receive counters).
    let session = DirectQuicClientSession::connect(StreamConnectRequest {
        server_addr,
        host_certificate_fingerprint: host_fingerprint.clone(),
        client_identity: paired.clone(),
    })
    .await
    .unwrap();
    assert_eq!(
        session.input_permissions(),
        SofaInputPermissionSnapshot::PENDING
    );
    let subscription = SofaLinkMediaSubscription::with_route_class(
        [SofaVideoCodec::H264],
        SofaLinkMediaRouteClass::LocalLan,
    )
    .with_subscriber_id("activity-1")
    .unwrap();
    session
        .subscribe_media_downstream(subscription.clone(), WAIT)
        .await
        .unwrap();
    let host = tokio::time::timeout(WAIT, listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(host.peer_fingerprint(), paired.certificate_fingerprint());
    assert_eq!(host.subscription(), &subscription);

    let grant = SofaInputPermissionSnapshot {
        generation: 1,
        allow_gamepad: true,
        allow_keyboard_mouse: true,
        allow_keyboard: true,
        allow_mouse: true,
        allow_clipboard: true,
    };
    host.set_input_permissions(grant).unwrap();
    tokio::time::timeout(WAIT, async {
        while session.input_permissions() != grant {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    let (frames_tx, mut frames) = mpsc::unbounded_channel();
    let sink = Arc::new(ChannelSink {
        frames: frames_tx,
        key_frame_request: Mutex::new(Some(MediaKeyFrameRequest {
            video_session_id: 7,
            reference_frame_id: None,
        })),
    });
    let media_loop = session.spawn_media_frame_loop(sink);
    let second_loop = session.spawn_media_frame_loop(Arc::new(ChannelSink {
        frames: mpsc::unbounded_channel().0,
        key_frame_request: Mutex::new(None),
    }));
    assert!(second_loop.await.unwrap().is_err());

    // Frames within the FEC limit go out as FEC datagrams, larger ones on reliable streams; the
    // host waits for a fallback stream's acknowledgement and the receiver holds FEC frames
    // while a stream is in flight, so each channel is delivered intact and in order.
    let sent = vec![
        frame(SofaChannel::Video, 1, 600_000),
        frame(SofaChannel::Audio, 1, 200),
        frame(SofaChannel::Video, 2, 30_000),
        frame(SofaChannel::Video, 3, 1),
        frame(SofaChannel::Video, 4, 0),
        frame(SofaChannel::Video, 5, direct_wire::MAX_FEC_FRAME_BYTES + 1),
    ];
    // An already stale fallback must not open a reliable stream, advance the
    // receiver's frontier or increment the success counters.
    let stale = frame(SofaChannel::Video, 99, direct_wire::MAX_FEC_FRAME_BYTES + 1);
    assert!(!host.send_media_frame(&stale, Duration::ZERO).await.unwrap());
    assert_eq!(host.media_send_stats(), Default::default());
    for media in &sent {
        assert!(host.send_media_frame(media, WAIT).await.unwrap());
    }
    let mut received = Vec::new();
    while received.len() < sent.len() {
        match tokio::time::timeout(WAIT, frames.recv()).await {
            Ok(Some(frame)) => received.push(frame),
            _ => panic!(
                "received {:?}; host {:?}; receiver {:?}; lost packets {}",
                received
                    .iter()
                    .map(|frame| (frame.channel, frame.sequence))
                    .collect::<Vec<_>>(),
                host.media_send_stats(),
                session.media_fec_receive_stats(),
                host.transport_stats().path.lost_packets
            ),
        }
    }
    for channel in [SofaChannel::Video, SofaChannel::Audio] {
        let of = |frames: &[MediaFrameDatagram]| {
            frames
                .iter()
                .filter(|frame| frame.channel == channel)
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(of(&received), of(&sent));
    }
    let sent_stats = host.media_send_stats();
    assert_eq!(
        (
            sent_stats.fec_frames,
            sent_stats.stream_frames,
            sent_stats.fec_fallbacks
        ),
        (4, 2, 2)
    );
    assert!(sent_stats.fec_parity_packets >= 4 && sent_stats.fec_data_packets > 20);
    let received_stats = session.media_fec_receive_stats();
    assert_eq!(
        received_stats.frames_intact + received_stats.frames_recovered,
        4
    );
    assert_eq!(
        (received_stats.stream_frames, received_stats.frames_lost),
        (2, 0)
    );

    // Receiver -> host: key-frame feedback, reliable input, datagram input.
    let reliable = InputDatagram {
        session_id: 7,
        sequence: 1,
        payload: b"key-down".to_vec(),
    };
    session.send_reliable_input(reliable.clone()).unwrap();
    let motion = InputDatagram {
        session_id: 7,
        sequence: 2,
        payload: b"motion".to_vec(),
    };
    session.send_input_datagram(motion.clone()).unwrap();
    let mut saw_key_frame = false;
    let mut saw_reliable = false;
    let mut saw_datagram = false;
    let reader = async {
        while !(saw_key_frame && saw_reliable && saw_datagram) {
            match host.next_event().await.unwrap() {
                DirectHostEvent::KeyFrameRequest(request) => {
                    assert_eq!(request.video_session_id, 7);
                    saw_key_frame = true;
                }
                DirectHostEvent::Input { datagram, delivery } => match delivery {
                    InputDeliveryMode::ReliableOrderedStream => {
                        assert_eq!(datagram, reliable);
                        saw_reliable = true;
                    }
                    InputDeliveryMode::UnreliableSequencedDatagram => {
                        assert_eq!(datagram, motion);
                        saw_datagram = true;
                    }
                },
                other => panic!("unexpected event {other:?}"),
            }
        }
    };
    tokio::time::timeout(WAIT, reader).await.unwrap();

    // Clipboard round trips are answered by the host application.
    let clipboard_host = async {
        for _ in 0..2 {
            match host.next_event().await.unwrap() {
                DirectHostEvent::ClipboardRead(reply) => {
                    reply.send(Ok("host text".to_owned())).unwrap()
                }
                DirectHostEvent::ClipboardWrite(text, reply) => {
                    assert_eq!(text, "phone text");
                    reply.send(Ok(())).unwrap();
                }
                other => panic!("unexpected event {other:?}"),
            }
        }
    };
    let clipboard_client = async {
        assert_eq!(
            session
                .read_clipboard_text(CancellationToken::new())
                .await
                .unwrap(),
            "host text"
        );
        session
            .write_clipboard_text("phone text".to_owned(), CancellationToken::new())
            .await
            .unwrap();
    };
    tokio::time::timeout(WAIT, async {
        tokio::join!(clipboard_host, clipboard_client)
    })
    .await
    .unwrap();
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(session.read_clipboard_text(cancelled).await.is_err());

    // Close: host side sees the receiver's application close; receiver sees a local close and
    // its media loop ends cleanly.
    session.close(b"receiver done");
    assert_eq!(
        session.wait_closed_outcome().await,
        SofaLinkCloseOutcome::LocallyClosed
    );
    assert_eq!(
        tokio::time::timeout(WAIT, host.wait_closed_outcome())
            .await
            .unwrap(),
        SofaLinkCloseOutcome::PeerApplicationClosed {
            error_code: 0,
            reason: b"receiver done".to_vec()
        }
    );
    tokio::time::timeout(WAIT, media_loop)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(session.send_input_datagram(motion).is_err());
    listener.close(b"test done");
}

#[tokio::test]
async fn host_close_is_reported_to_the_receiver() {
    let host_identity = SofaLinkHostIdentity::generate().unwrap();
    let client = SofaLinkClientIdentity::generate().unwrap();
    let fingerprint = host_identity.certificate_fingerprint().to_owned();
    let listener = DirectHostListener::bind(DirectHostConfig {
        bind_addr: loopback(),
        identity: host_identity,
        client_allowlist: Arc::new(TrustedClientCertificateAllowlist::new([
            client.certificate_fingerprint()
        ])),
        pairing_handler: None,
        subscription_authorizer: Arc::new(AllowPairedSubscriptions),
        media_fec: None,
        protocol: Default::default(),
    })
    .unwrap();
    let server_addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), listener.local_addr().port());
    // Pairing ALPN is not offered when no handler is configured.
    assert!(
        DirectQuicStreamConnector
            .pairing_request(PairingRequest {
                server_addr,
                expected_server_fingerprint: fingerprint.clone(),
                client_identity: None,
                operation: PairingOperation::Exchange,
                payload: Vec::new(),
            })
            .await
            .is_err()
    );
    let session = DirectQuicStreamConnector
        .connect(StreamConnectRequest {
            server_addr,
            host_certificate_fingerprint: fingerprint,
            client_identity: client,
        })
        .await
        .unwrap();
    session
        .subscribe_media_downstream(SofaLinkMediaSubscription::new([SofaVideoCodec::H264]), WAIT)
        .await
        .unwrap();
    let host = listener.accept().await.unwrap();
    host.close(b"host stopping");
    assert_eq!(
        tokio::time::timeout(WAIT, session.wait_closed_outcome())
            .await
            .unwrap(),
        SofaLinkCloseOutcome::PeerApplicationClosed {
            error_code: 0,
            reason: b"host stopping".to_vec()
        }
    );
}
