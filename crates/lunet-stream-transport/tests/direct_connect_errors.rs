//! Typed connect / subscribe failures (`TransportError::Connect`): the cause comes from typed
//! QUIC / TLS errors and the host's close code and reason, and the message keeps the exact
//! text of the untyped error it replaces.
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use lunet_stream_protocol::SofaVideoCodec;
use lunet_stream_transport::{
    AllowPairedSubscriptions, ConnectFailureKind, DirectHostConfig, DirectHostListener,
    DirectProtocol, DirectQuicClientSession, DirectSubscriptionAuthorizer, SofaLinkClientIdentity,
    SofaLinkHostIdentity, SofaLinkMediaSubscription, StreamClientSession, StreamConnectRequest,
    SubscriptionRejection, TransportError, TrustedClientCertificateAllowlist,
};

const WAIT: Duration = Duration::from_secs(10);

struct Reject(&'static str);

impl DirectSubscriptionAuthorizer for Reject {
    fn authorize(&self, _: &str, _: &SofaLinkMediaSubscription) -> Result<(), String> {
        Err(self.0.to_owned())
    }
}

struct Host {
    listener: DirectHostListener,
    fingerprint: String,
}

fn host(
    allow: Option<&SofaLinkClientIdentity>,
    authorizer: Arc<dyn DirectSubscriptionAuthorizer>,
) -> Host {
    let identity = SofaLinkHostIdentity::generate().unwrap();
    let fingerprint = identity.certificate_fingerprint().to_owned();
    let allowlist = Arc::new(TrustedClientCertificateAllowlist::new(
        allow.map(|client| client.certificate_fingerprint().to_owned()),
    ));
    let listener = DirectHostListener::bind(DirectHostConfig {
        bind_addr: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0),
        identity,
        client_allowlist: allowlist,
        pairing_handler: None,
        subscription_authorizer: authorizer,
        media_fec: None,
        protocol: DirectProtocol::default(),
    })
    .unwrap();
    Host {
        listener,
        fingerprint,
    }
}

/// Connect and subscribe; the first error of either step.
async fn connect_and_subscribe(
    host: &Host,
    fingerprint: &str,
    client: SofaLinkClientIdentity,
) -> TransportError {
    let session = DirectQuicClientSession::connect(StreamConnectRequest {
        server_addr: host.listener.local_addr(),
        host_certificate_fingerprint: fingerprint.to_owned(),
        client_identity: client,
    })
    .await;
    let session = match session {
        Ok(session) => session,
        Err(error) => return error,
    };
    session
        .subscribe_media_downstream(SofaLinkMediaSubscription::new([SofaVideoCodec::H264]), WAIT)
        .await
        .expect_err("the host must refuse this receiver")
}

fn kind(error: &TransportError) -> ConnectFailureKind {
    match error {
        TransportError::Connect { kind, .. } => *kind,
        other => panic!("untyped error: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_host_certificate_is_host_identity_changed() {
    let client = SofaLinkClientIdentity::generate().unwrap();
    let host = host(Some(&client), Arc::new(AllowPairedSubscriptions));
    let other = SofaLinkHostIdentity::generate().unwrap();
    let error = connect_and_subscribe(&host, other.certificate_fingerprint(), client).await;
    assert_eq!(kind(&error), ConnectFailureKind::HostIdentityChanged);
    // Same text as the untyped `TransportError::Quic` it replaces.
    let text = error.to_string();
    assert!(text.starts_with("QUIC transport error: "), "{text}");
    assert!(text.contains("invalid peer certificate"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpaired_receiver_is_not_paired() {
    let host = host(None, Arc::new(AllowPairedSubscriptions));
    let client = SofaLinkClientIdentity::generate().unwrap();
    let fingerprint = host.fingerprint.clone();
    let error = connect_and_subscribe(&host, &fingerprint, client).await;
    assert_eq!(kind(&error), ConnectFailureKind::NotPaired, "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscription_rejections_keep_their_text_and_name_the_cause() {
    for (reason, expected) in [
        (
            SubscriptionRejection::NoNegotiatedSession.reason(),
            ConnectFailureKind::SessionExpired,
        ),
        (
            SubscriptionRejection::DeviceMismatch.reason(),
            ConnectFailureKind::NotPaired,
        ),
        (
            SubscriptionRejection::UnsupportedCodec.reason(),
            ConnectFailureKind::ProtocolMismatch,
        ),
        (
            "some newer host reason",
            ConnectFailureKind::SubscriptionRejected,
        ),
    ] {
        let client = SofaLinkClientIdentity::generate().unwrap();
        let host = host(Some(&client), Arc::new(Reject(reason)));
        let fingerprint = host.fingerprint.clone();
        let error = connect_and_subscribe(&host, &fingerprint, client).await;
        assert_eq!(kind(&error), expected, "{reason}");
        assert_eq!(
            error.to_string(),
            format!("media transport error: host rejected media subscription: {reason}")
        );
    }
}
