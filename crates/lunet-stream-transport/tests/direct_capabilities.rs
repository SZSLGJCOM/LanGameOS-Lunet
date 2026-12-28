//! Capability negotiation across the three host/receiver generations (see
//! `docs/capabilities.md`). `DirectProtocol::LegacyV1` stands for a build from before
//! negotiation: it offers and accepts only the `lunet-direct/1` ALPN and never sends the
//! version 2 control kinds, i.e. it runs the original version 1 code paths.
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use lunet_stream_protocol::{SofaChannel, SofaVideoCodec};
use lunet_stream_transport::{
    AllowPairedSubscriptions, DirectHostConfig, DirectHostEvent, DirectHostListener,
    DirectHostSession, DirectProtocol, DirectQuicClientSession, InputDatagram, MediaFecConfig,
    MediaFrameDatagram, MediaFrameSink, SofaLinkClientIdentity, SofaLinkHostIdentity,
    SofaLinkMediaSubscription, StreamClientSession, StreamConnectRequest, TransportError,
    TrustedClientCertificateAllowlist,
    direct_wire::{
        DIRECT_PROTOCOL_V1, DIRECT_PROTOCOL_V2, DirectCapabilities, DirectNegotiation,
        HostLiveStats,
    },
};
use tokio::sync::mpsc;

const WAIT: Duration = Duration::from_secs(10);
/// Longer than two receiver report intervals.
const SETTLE: Duration = Duration::from_millis(2_500);
const FRAMES: u64 = 12;

struct CountingSink(mpsc::UnboundedSender<MediaFrameDatagram>);

impl MediaFrameSink for CountingSink {
    fn accept_media_frame(&self, frame: MediaFrameDatagram) -> Result<(), TransportError> {
        self.0
            .send(frame)
            .map_err(|_| TransportError::Media("test receiver dropped".to_owned()))
    }
}

struct Pair {
    _listener: DirectHostListener,
    host: Arc<DirectHostSession>,
    client: Arc<DirectQuicClientSession>,
    frames: mpsc::UnboundedReceiver<MediaFrameDatagram>,
}

async fn connect(host_protocol: DirectProtocol, client_protocol: DirectProtocol) -> Pair {
    let identity = SofaLinkHostIdentity::generate().unwrap();
    let host_fingerprint = identity.certificate_fingerprint().to_owned();
    let client_identity = SofaLinkClientIdentity::generate().unwrap();
    let allowlist = Arc::new(TrustedClientCertificateAllowlist::new([client_identity
        .certificate_fingerprint()
        .to_owned()]));
    let listener = DirectHostListener::bind(DirectHostConfig {
        bind_addr: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0),
        identity,
        client_allowlist: allowlist,
        pairing_handler: None,
        subscription_authorizer: Arc::new(AllowPairedSubscriptions),
        media_fec: Some(MediaFecConfig::default()),
        protocol: host_protocol,
    })
    .unwrap();
    let client = Arc::new(
        DirectQuicClientSession::connect_with_protocol(
            StreamConnectRequest {
                server_addr: listener.local_addr(),
                host_certificate_fingerprint: host_fingerprint,
                client_identity,
            },
            client_protocol,
        )
        .await
        .unwrap(),
    );
    client
        .subscribe_media_downstream(SofaLinkMediaSubscription::new([SofaVideoCodec::H264]), WAIT)
        .await
        .unwrap();
    let host = Arc::new(
        tokio::time::timeout(WAIT, listener.accept())
            .await
            .unwrap()
            .unwrap(),
    );
    let (frames_tx, frames) = mpsc::unbounded_channel();
    let _media = client.spawn_media_frame_loop(Arc::new(CountingSink(frames_tx)));
    Pair {
        _listener: listener,
        host,
        client,
        frames,
    }
}

/// Media over FEC datagrams, then reliable input: the session is still healthy.
async fn exchange(pair: &mut Pair) {
    for sequence in 1..=FRAMES {
        let frame = MediaFrameDatagram {
            channel: SofaChannel::Video,
            key_frame: Some(sequence == 1),
            session_id: 9,
            sequence,
            frame_id: sequence as u32,
            payload: vec![sequence as u8; 3_000],
        };
        assert!(
            pair.host
                .send_media_frame(&frame, Duration::from_secs(2))
                .await
                .unwrap()
        );
    }
    let mut received = Vec::new();
    for _ in 1..=FRAMES {
        let frame = tokio::time::timeout(WAIT, pair.frames.recv())
            .await
            .unwrap()
            .unwrap();
        received.push(frame.sequence);
    }
    received.sort_unstable();
    assert_eq!(received, (1..=FRAMES).collect::<Vec<_>>());
    assert_still_connected(pair).await;
}

async fn assert_still_connected(pair: &Pair) {
    pair.client
        .send_reliable_input(InputDatagram {
            session_id: 1,
            sequence: 1,
            payload: b"ping".to_vec(),
        })
        .unwrap();
    match tokio::time::timeout(WAIT, pair.host.next_event())
        .await
        .unwrap()
    {
        Some(DirectHostEvent::Input { datagram, .. }) => assert_eq!(datagram.payload, b"ping"),
        other => panic!("session ended or misbehaved: {other:?}"),
    }
}

async fn wait_for_report(host: &DirectHostSession, frames: u64) {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if host
            .fec_receive_report()
            .is_some_and(|report| report.frames_intact + report.frames_recovered >= frames)
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no FEC report: {:?}",
            host.fec_receive_report()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn live_sample() -> HostLiveStats {
    HostLiveStats {
        window_ms: Some(5_000),
        encode_fps_x100: Some(5_990),
        bitrate_kbps: Some(9_600),
        dropped_frames_total: Some(2),
        skipped_frames_total: Some(1),
    }
}

/// The host-side sends of `HOST_LIVE_STATS` / `HOST_WARNINGS` without the agreed bits: not
/// sent (`Ok(false)`), and the session survives several report intervals.
async fn assert_no_host_reports(pair: &Pair) {
    assert_eq!(pair.host.send_host_live_stats(live_sample()), Ok(false));
    assert_eq!(
        pair.host
            .send_host_warnings(vec!["gamepad-driver-missing".to_owned()]),
        Ok(false)
    );
    tokio::time::sleep(SETTLE).await;
    assert_still_connected(pair).await;
    assert_eq!(pair.client.host_live_stats(), None);
    assert_eq!(pair.client.host_warnings(), None);
    let link = pair.client.link_stats().unwrap();
    assert_eq!(link.host_live, None);
    assert_eq!(link.host_warnings, None);
}

async fn wait_for<T>(mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_client_new_host_negotiates_v2_and_reports_fec() {
    let mut pair = connect(DirectProtocol::default(), DirectProtocol::default()).await;
    let agreed = DirectNegotiation {
        protocol_version: DIRECT_PROTOCOL_V2,
        capabilities: DirectCapabilities::SUPPORTED,
    };
    assert_eq!(pair.host.negotiation(), agreed);
    assert_eq!(pair.client.negotiation(), Some(agreed));
    assert!(agreed.allows(DirectCapabilities::OPUS_SHORT_FRAMES));
    exchange(&mut pair).await;
    wait_for_report(&pair.host, FRAMES).await;
    let report = pair.host.fec_receive_report().unwrap();
    assert_eq!(report.frames_unrecoverable, 0);
    assert_eq!(report.unrecoverable_shards, 0);
    assert_eq!(report, {
        let stats = pair.client.media_fec_receive_stats();
        lunet_stream_transport::direct_wire::FecReceiveReport {
            frames_intact: stats.frames_intact,
            frames_recovered: stats.frames_recovered,
            recovered_shards: stats.recovered_shards,
            frames_unrecoverable: stats.frames_lost,
            unrecoverable_shards: stats.unrecoverable_shards,
            late_frames: stats.late_frames,
        }
    });
    assert_still_connected(&pair).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_client_new_host_carries_host_live_stats_and_warnings() {
    let mut pair = connect(DirectProtocol::default(), DirectProtocol::default()).await;
    exchange(&mut pair).await;
    assert_eq!(pair.host.send_host_live_stats(live_sample()), Ok(true));
    assert_eq!(
        wait_for(|| pair.client.host_live_stats()).await,
        live_sample()
    );
    let warnings = vec![
        "gamepad-driver-missing".to_owned(),
        "encoder-fallback".to_owned(),
    ];
    assert_eq!(pair.host.send_host_warnings(warnings.clone()), Ok(true));
    assert_eq!(wait_for(|| pair.client.host_warnings()).await, warnings);
    // A later list replaces the earlier one; an empty list clears it.
    assert_eq!(pair.host.send_host_warnings(Vec::new()), Ok(true));
    wait_for(|| pair.client.host_warnings().filter(Vec::is_empty)).await;
    let update = HostLiveStats {
        encode_fps_x100: None,
        ..live_sample()
    };
    pair.host.send_host_live_stats(update).unwrap();
    wait_for(|| {
        pair.client
            .host_live_stats()
            .filter(|stats| *stats == update)
    })
    .await;
    assert!(pair.host.send_host_warnings(vec![String::new()]).is_err());
    let link = pair.client.link_stats().unwrap();
    assert_eq!(link.protocol_version, Some(DIRECT_PROTOCOL_V2));
    assert_eq!(
        link.capabilities,
        Some(DirectCapabilities::SUPPORTED.bits())
    );
    assert!(link.rtt_micros.is_some_and(|rtt| rtt > 0));
    assert!(link.lost_packets.is_some());
    assert_eq!(
        link.fec_frames_intact.unwrap() + link.fec_frames_recovered.unwrap(),
        FRAMES
    );
    assert_eq!(link.host_live, Some(update));
    assert_eq!(link.host_warnings, Some(Vec::new()));
    assert_still_connected(&pair).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_client_old_host_falls_back_to_v1_without_reports() {
    let mut pair = connect(DirectProtocol::LegacyV1, DirectProtocol::default()).await;
    assert_eq!(pair.host.negotiation(), DirectNegotiation::V1);
    assert_eq!(pair.client.negotiation(), Some(DirectNegotiation::V1));
    exchange(&mut pair).await;
    // An old host closes the connection on any unknown control kind; the session must
    // survive several report intervals because the receiver never sends one.
    tokio::time::sleep(SETTLE).await;
    assert_still_connected(&pair).await;
    assert_eq!(pair.host.fec_receive_report(), None);
    assert_no_host_reports(&pair).await;
    assert_eq!(
        pair.client.link_stats().unwrap().protocol_version,
        Some(DIRECT_PROTOCOL_V1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_client_new_host_stays_on_v1_without_reports() {
    let mut pair = connect(DirectProtocol::default(), DirectProtocol::LegacyV1).await;
    assert_eq!(pair.host.negotiation(), DirectNegotiation::V1);
    assert_eq!(pair.client.negotiation(), Some(DirectNegotiation::V1));
    exchange(&mut pair).await;
    tokio::time::sleep(SETTLE).await;
    // An old receiver closes on unknown host control kinds; the host sent none.
    assert_still_connected(&pair).await;
    assert_eq!(pair.host.fec_receive_report(), None);
    // The host's live stats and warnings are never sent to a version 1 receiver.
    assert_no_host_reports(&pair).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn old_client_old_host_is_plain_v1() {
    let mut pair = connect(DirectProtocol::LegacyV1, DirectProtocol::LegacyV1).await;
    assert_eq!(pair.host.negotiation().protocol_version, DIRECT_PROTOCOL_V1);
    exchange(&mut pair).await;
    assert_eq!(pair.host.fec_receive_report(), None);
    assert_no_host_reports(&pair).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_without_a_common_capability_sends_no_report() {
    let mut pair = connect(
        DirectProtocol::Negotiate(DirectCapabilities::NONE),
        DirectProtocol::default(),
    )
    .await;
    let agreed = DirectNegotiation {
        protocol_version: DIRECT_PROTOCOL_V2,
        capabilities: DirectCapabilities::NONE,
    };
    assert_eq!(pair.host.negotiation(), agreed);
    assert_eq!(pair.client.negotiation(), Some(agreed));
    exchange(&mut pair).await;
    tokio::time::sleep(SETTLE).await;
    // A report without the agreed bit would be a protocol violation and close the session.
    assert_still_connected(&pair).await;
    assert_eq!(pair.host.fec_receive_report(), None);
    assert_no_host_reports(&pair).await;
}

/// A version 2 host from before `HOST_LIVE_STATS` / `HOST_WARNINGS` (it announces only the
/// FEC report): FEC reports still flow, the newer host messages are not sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_with_only_the_fec_report_negotiated_sends_no_host_reports() {
    let mut pair = connect(
        DirectProtocol::Negotiate(DirectCapabilities::FEC_RECEIVE_REPORT),
        DirectProtocol::default(),
    )
    .await;
    let agreed = DirectNegotiation {
        protocol_version: DIRECT_PROTOCOL_V2,
        capabilities: DirectCapabilities::FEC_RECEIVE_REPORT,
    };
    assert_eq!(pair.host.negotiation(), agreed);
    assert_eq!(pair.client.negotiation(), Some(agreed));
    exchange(&mut pair).await;
    wait_for_report(&pair.host, FRAMES).await;
    assert_no_host_reports(&pair).await;
    assert_eq!(
        pair.client.link_stats().unwrap().capabilities,
        Some(DirectCapabilities::FEC_RECEIVE_REPORT.bits())
    );
}

/// The mirror case: a new host with a version 2 receiver that announces only the FEC report.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_receiver_with_only_the_fec_report_gets_no_host_reports() {
    let mut pair = connect(
        DirectProtocol::default(),
        DirectProtocol::Negotiate(DirectCapabilities::FEC_RECEIVE_REPORT),
    )
    .await;
    assert_eq!(
        pair.host.negotiation().capabilities,
        DirectCapabilities::FEC_RECEIVE_REPORT
    );
    exchange(&mut pair).await;
    wait_for_report(&pair.host, FRAMES).await;
    assert_no_host_reports(&pair).await;
}
