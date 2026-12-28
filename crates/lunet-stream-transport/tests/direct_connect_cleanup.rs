//! Local cleanup receipts for Direct-QUIC first-connect: cancel, handshake
//! deadline, subscribe failure, and control-task join. Bind only 127.0.0.1.
//! A completed `closed`/`wait_idle`/join is a local receipt, not a host-slot release.
use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::Arc,
    time::{Duration, Instant},
};

use lunet_stream_protocol::SofaVideoCodec;
use lunet_stream_transport::{
    AllowPairedSubscriptions, ConnectFailureKind, DirectHostConfig, DirectHostListener,
    DirectQuicClientSession, DirectQuicStreamConnector, SofaLinkClientIdentity,
    SofaLinkHostIdentity, SofaLinkMediaSubscription, StreamClientSession, StreamConnectRequest,
    StreamConnector, TransportError, TrustedClientCertificateAllowlist,
};
use tokio::sync::watch;

// Hang detector for the test body, not the 4s local cleanup cap or the 22s
// first-connect budget. Must stay strictly larger than LOCAL_CLEANUP_CAP so a
// full cap wait cannot be mistaken for a hung test.
const WAIT: Duration = Duration::from_secs(10);

fn loopback() -> SocketAddr {
    SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0)
}

fn request(
    server_addr: SocketAddr,
    host_fingerprint: String,
    client: SofaLinkClientIdentity,
) -> StreamConnectRequest {
    StreamConnectRequest {
        server_addr,
        host_certificate_fingerprint: host_fingerprint,
        client_identity: client,
    }
}

async fn listen_allowing(
    client: &SofaLinkClientIdentity,
) -> (DirectHostListener, String) {
    let host_identity = SofaLinkHostIdentity::generate().unwrap();
    let fingerprint = host_identity.certificate_fingerprint().to_owned();
    let allowlist = Arc::new(TrustedClientCertificateAllowlist::default());
    allowlist.insert(client.certificate_fingerprint().to_owned());
    let listener = DirectHostListener::bind(DirectHostConfig {
        bind_addr: loopback(),
        identity: host_identity,
        client_allowlist: allowlist,
        pairing_handler: None,
        subscription_authorizer: Arc::new(AllowPairedSubscriptions),
        media_fec: None,
        protocol: Default::default(),
    })
    .unwrap();
    (listener, fingerprint)
}

fn server_addr(listener: &DirectHostListener) -> SocketAddr {
    SocketAddr::new(Ipv4Addr::LOCALHOST.into(), listener.local_addr().port())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_partial_handshake_awaits_local_cleanup() {
    // Black-hole UDP: no peer session exists. This only checks the client's
    // public cleanup bool and that the future returns; it is not a peer receipt.

    let sink = UdpSocket::bind(loopback()).unwrap();
    let server_addr = sink.local_addr().unwrap();
    assert_eq!(server_addr.ip(), Ipv4Addr::LOCALHOST);
    let client = SofaLinkClientIdentity::generate().unwrap();
    let (cancel, cancelled) = watch::channel(false);
    let connect = tokio::spawn(async move {
        // Sufficient remaining: pass the 22s overall budget so settle_local
        // can use a full LOCAL_CLEANUP_CAP from cleanup start. Do not pass a
        // short overall that expires before the 4s cap while still expecting
        // complete.
        DirectQuicClientSession::connect_cancellable(
            request(
                server_addr,
                client.certificate_fingerprint().to_owned(),
                client,
            ),
            cancelled,
            Instant::now() + Duration::from_secs(10),
            Instant::now() + Duration::from_secs(22),
        )
        .await
    });
    cancel.send(true).unwrap();
    let result = tokio::time::timeout(WAIT, connect)
        .await
        .expect("cancel path must not hang")
        .expect("task");
    let (error, complete) = match result {
        Err(value) => value,
        Ok(_) => panic!("cancelled connect must fail"),
    };
    assert!(
        error.to_string().contains("cancelled"),
        "{error}"
    );
    assert!(complete, "cancel must await local cleanup before returning");
    drop(sink);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handshake_deadline_awaits_local_cleanup_and_reports_timeout() {
    // Black-hole UDP: no peer session exists. This only checks Timeout plus the
    // client's public cleanup bool; it is not a peer receipt.

    let sink = UdpSocket::bind(loopback()).unwrap();
    let server_addr = sink.local_addr().unwrap();
    let client = SofaLinkClientIdentity::generate().unwrap();
    let (_cancel, cancelled) = watch::channel(false);
    let result = tokio::time::timeout(
        WAIT,
        DirectQuicClientSession::connect_cancellable(
            request(
                server_addr,
                client.certificate_fingerprint().to_owned(),
                client,
            ),
            cancelled,
            Instant::now() + Duration::from_millis(100),
            // Sufficient remaining after the 100ms handshake gate: 22s overall
            // leaves a full 4s cap. A now+LOCAL_CLEANUP_CAP overall set at
            // connect start would be truncated by the handshake wait.
            Instant::now() + Duration::from_secs(22),
        ),
    )
    .await
    .expect("deadline path must not hang");
    let (error, complete) = match result {
        Err(value) => value,
        Ok(_) => panic!("deadline must fail the handshake"),
    };
    match error {
        TransportError::Connect {
            kind: ConnectFailureKind::Timeout,
            ..
        } => {}
        other => panic!("{other}"),
    }
    assert!(complete, "deadline must await local cleanup before returning");
    drop(sink);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn past_cleanup_deadline_is_incomplete_not_a_join_receipt() {
    // A lapsed deadline must stay incomplete; this does not prove the background
    // close finished, and must not be treated as a join receipt.

    let client = SofaLinkClientIdentity::generate().unwrap();
    let (listener, host_fingerprint) = listen_allowing(&client).await;
    let session = DirectQuicClientSession::connect(request(
        server_addr(&listener),
        host_fingerprint,
        client,
    ))
    .await
    .expect("loopback connect");
    let complete = session.close_and_join(Instant::now()).await;
    assert!(
        !complete,
        "a lapsed cleanup deadline must not be reported as joined"
    );
    listener.close(b"test-complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribe_failure_then_close_and_join_completes_locally() {
    // Rejected subscribe never yields a DirectHostSession, so there is no peer
    // wait_closed_outcome to assert; only the local close_and_join receipt.

    let client = SofaLinkClientIdentity::generate().unwrap();
    let host_identity = SofaLinkHostIdentity::generate().unwrap();
    let host_fingerprint = host_identity.certificate_fingerprint().to_owned();
    let allowlist = Arc::new(TrustedClientCertificateAllowlist::default());
    allowlist.insert(client.certificate_fingerprint().to_owned());
    struct RejectAll;
    impl lunet_stream_transport::DirectSubscriptionAuthorizer for RejectAll {
        fn authorize(
            &self,
            _: &str,
            _: &SofaLinkMediaSubscription,
        ) -> Result<(), String> {
            Err("rejected in test".to_owned())
        }
    }
    let listener = DirectHostListener::bind(DirectHostConfig {
        bind_addr: loopback(),
        identity: host_identity,
        client_allowlist: allowlist,
        pairing_handler: None,
        subscription_authorizer: Arc::new(RejectAll),
        media_fec: None,
        protocol: Default::default(),
    })
    .unwrap();
    let session = DirectQuicClientSession::connect(request(
        server_addr(&listener),
        host_fingerprint,
        client,
    ))
    .await
    .expect("handshake");
    let subscription = SofaLinkMediaSubscription::new([SofaVideoCodec::H264]);
    let subscribe = session
        .subscribe_media_downstream(subscription, Duration::from_secs(3))
        .await;
    assert!(subscribe.is_err(), "{subscribe:?}");
    let complete = session
        .close_and_join(Instant::now() + DirectQuicClientSession::LOCAL_CLEANUP_CAP)
        .await;
    assert!(complete, "subscribe failure must join local tasks");
    listener.close(b"test-complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn successful_session_close_and_join_is_observed_by_the_peer() {
    let client = SofaLinkClientIdentity::generate().unwrap();
    let (listener, host_fingerprint) = listen_allowing(&client).await;
    let session = DirectQuicClientSession::connect(request(
        server_addr(&listener),
        host_fingerprint,
        client,
    ))
    .await
    .expect("loopback connect");
    let accept = listener.accept();
    session
        .subscribe_media_downstream(
            SofaLinkMediaSubscription::new([SofaVideoCodec::H264]),
            Duration::from_secs(3),
        )
        .await
        .expect("subscribe");
    let host = tokio::time::timeout(WAIT, accept)
        .await
        .expect("host accept timed out")
        .expect("listener closed before accept");
    let complete = session
        .close_and_join(Instant::now() + DirectQuicClientSession::LOCAL_CLEANUP_CAP)
        .await;
    assert!(
        complete,
        "local close, task join, and wait_idle must finish"
    );
    // Independent of the client's own bool: the host session must see the close.
    let _outcome = tokio::time::timeout(WAIT, host.wait_closed_outcome())
        .await
        .expect("peer did not observe local cleanup");
    listener.close(b"test-complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dyn_connector_error_still_returns_transport_error() {
    let client = SofaLinkClientIdentity::generate().unwrap();
    let (listener, _host_fingerprint) = listen_allowing(&client).await;
    let stranger = SofaLinkClientIdentity::generate().unwrap();
    let connector = DirectQuicStreamConnector;
    let refused = tokio::time::timeout(
        WAIT,
        connector.connect(request(
            server_addr(&listener),
            stranger.certificate_fingerprint().to_owned(),
            client,
        )),
    )
    .await
    .expect("dyn connect error path must not hang");
    match &refused {
        Err(TransportError::Connect {
            kind: ConnectFailureKind::HostIdentityChanged,
            ..
        })
        | Err(TransportError::Quic(_)) => {}
        Err(error) => panic!("unexpected dyn connect error: {error}"),
        Ok(_) => panic!("dyn connect with wrong pin must return TransportError"),
    }
    listener.close(b"test-complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overall_deadline_truncates_cleanup_as_incomplete_not_a_join_receipt() {
    // Black-hole UDP. The overall deadline cuts cleanup well below the 4s cap
    // and the source 3*PTO close drain. complete must stay false and is not a
    // join receipt. This is not a peer observation.

    let sink = UdpSocket::bind(loopback()).unwrap();
    let server_addr = sink.local_addr().unwrap();
    let client = SofaLinkClientIdentity::generate().unwrap();
    let (_cancel, cancelled) = watch::channel(false);
    let start = Instant::now();
    let result = tokio::time::timeout(
        WAIT,
        DirectQuicClientSession::connect_cancellable(
            request(
                server_addr,
                client.certificate_fingerprint().to_owned(),
                client,
            ),
            cancelled,
            start + Duration::from_millis(100),
            start + Duration::from_millis(200),
        ),
    )
    .await
    .expect("truncated cleanup must not hang");
    let (error, complete) = match result {
        Err(value) => value,
        Ok(_) => panic!("deadline must fail the handshake"),
    };
    match error {
        TransportError::Connect {
            kind: ConnectFailureKind::Timeout,
            ..
        } => {}
        other => panic!("{other}"),
    }
    assert!(
        !complete,
        "an overall deadline shorter than the cleanup cap must stay incomplete"
    );
    drop(sink);
}
