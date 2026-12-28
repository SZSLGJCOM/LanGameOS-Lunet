//! Host (PC) side of the Lunet direct-QUIC backend, used by `lunet-host` and loopback tests.
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use quinn::VarInt;
use serde::Serialize;
use tokio::{
    sync::{Semaphore, mpsc, oneshot},
    task::JoinHandle,
};

use super::{
    DirectProtocol, classify_close_outcome,
    media_fec::{FecEncodedFrame, MediaFecConfig, encode_fec_frame, path_shard_size},
    pairing::{
        PAIRING_MAX_CONCURRENT_CONNECTIONS, PairingRequestHandler, serve_pairing_connection,
    },
    playback::PlaybackReportInbox,
    tls::{
        LUNET_DIRECT_PAIRING_ALPN, LUNET_DIRECT_SESSION_ALPN, LUNET_DIRECT_SESSION_ALPN_V2,
        TrustedClientCertificateAllowlist, negotiated_alpn, peer_certificate_fingerprint,
        server_config,
    },
    wire::{
        CLIPBOARD_OK, CLIPBOARD_READ, CLIPBOARD_REJECTED, CLIPBOARD_WRITE, ControlMessage,
        DIRECT_PROTOCOL_V2, DirectCapabilities, DirectHello, DirectNegotiation, FecReceiveReport,
        HostLiveStats, HostWarnings, MAX_CLIPBOARD_BYTES, PlaybackReceiveReport,
        decode_input_datagram, encode_control, encode_media_header, read_control_as,
    },
};
use crate::{
    InputDatagram, InputDeliveryMode, MediaFrameDatagram, MediaKeyFrameRequest,
    SofaInputPermissionSnapshot, SofaLinkCloseOutcome, SofaLinkHostIdentity,
    SofaLinkMediaSubscription, TransportError,
};
use lunet_stream_protocol::SofaChannel;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const SUBSCRIBE_TIMEOUT: Duration = Duration::from_secs(10);
const CLIPBOARD_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const SESSION_QUEUE_CAPACITY: usize = 8;
const EVENT_QUEUE_CAPACITY: usize = 1024;
const CONTROL_QUEUE_CAPACITY: usize = 64;
// Give Quinn and the independent audio/control tasks a turn before a video
// frame fills the host's datagram queue. Quinn wakes a blocked sender when
// it drains a batch; no per-packet timer or polling loop is needed.
const FEC_SEND_BATCH: usize = 4;
const CLOSE_PROTOCOL_ERROR: u32 = 2;
const CLOSE_UNAUTHENTICATED: u32 = 4;
const CLOSE_SUBSCRIPTION_REJECTED: u32 = 5;

// A video key frame that outgrows FEC can be much larger than a Wi-Fi
// transmit queue. Bound the unacknowledged stream bytes, letting real ACKs
// release the next part. Use the baseline RTT, not transient queueing delay.
// 40 MB/s leaves headroom beyond the 150 Mbps preset and lets higher-RTT
// paths keep more data in flight. Quinn's congestion window still applies.
fn fallback_send_window(min_rtt: Duration) -> u64 {
    const MIN_BYTES: u64 = 64 * 1024;
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    let bytes = min_rtt.as_micros().saturating_mul(40);
    bytes.clamp(u128::from(MIN_BYTES), u128::from(MAX_BYTES)) as u64
}

#[test]
fn fallback_requires_multiple_ack_rounds_on_lan_but_scales_with_path_delay() {
    let local = fallback_send_window(Duration::from_micros(1_250));
    // A minimum oversize frame cannot be offered as a single burst.
    let smallest = super::media_fec::MAX_FEC_FRAME_BYTES as u64 + 1;
    assert!(smallest.div_ceil(local) >= 4);
    assert!(fallback_send_window(Duration::ZERO) >= 32 * 1024);
    // A 40 ms path must still have room for a full RTT of 150 Mbps video.
    assert!(fallback_send_window(Duration::from_millis(40)) >= 750_000);
    assert!(fallback_send_window(Duration::MAX) <= 8 * 1024 * 1024);
}

/// Decides whether a paired receiver may start the media subscription it requested.
pub trait DirectSubscriptionAuthorizer: Send + Sync {
    fn authorize(
        &self,
        peer_fingerprint: &str,
        subscription: &SofaLinkMediaSubscription,
    ) -> Result<(), String>;
}

/// Accepts every subscription from an allowlisted (paired) client certificate.
#[derive(Clone, Copy, Debug, Default)]
pub struct AllowPairedSubscriptions;

impl DirectSubscriptionAuthorizer for AllowPairedSubscriptions {
    fn authorize(&self, _: &str, _: &SofaLinkMediaSubscription) -> Result<(), String> {
        Ok(())
    }
}

pub struct DirectHostConfig {
    pub bind_addr: SocketAddr,
    pub identity: SofaLinkHostIdentity,
    pub client_allowlist: Arc<TrustedClientCertificateAllowlist>,
    /// `None` disables the pairing ALPN entirely.
    pub pairing_handler: Option<Arc<dyn PairingRequestHandler>>,
    pub subscription_authorizer: Arc<dyn DirectSubscriptionAuthorizer>,
    /// FEC-protected datagrams for media frames that fit (see `media_fec.rs`); `None` sends
    /// every frame on its own reliable stream.
    pub media_fec: Option<MediaFecConfig>,
    /// Session protocol: negotiate version 2 capabilities (default) or speak only version 1.
    pub protocol: DirectProtocol,
}

/// Host-side media send counters for diagnostics.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSendStats {
    /// Frames fully queued as FEC datagrams.
    pub fec_frames: u64,
    pub fec_data_packets: u64,
    pub fec_parity_packets: u64,
    /// Frames fully written to a reliable per-frame stream.
    pub stream_frames: u64,
    /// Frames that used a stream although FEC was configured: too large for the FEC limits,
    /// datagrams unsupported by the receiver, or a path MTU that stopped fitting the shards.
    pub fec_fallbacks: u64,
    /// Reliable fallback streams whose acknowledgement missed the frame deadline.
    pub fallback_ack_timeouts: u64,
}

#[derive(Default)]
struct MediaSendCounters {
    fec_frames: AtomicU64,
    fec_data_packets: AtomicU64,
    fec_parity_packets: AtomicU64,
    stream_frames: AtomicU64,
    fec_fallbacks: AtomicU64,
    fallback_ack_timeouts: AtomicU64,
}

/// Something the receiver sent on an established session.
#[derive(Debug)]
pub enum DirectHostEvent {
    Input {
        datagram: InputDatagram,
        delivery: InputDeliveryMode,
    },
    KeyFrameRequest(MediaKeyFrameRequest),
    ClipboardRead(oneshot::Sender<Result<String, String>>),
    ClipboardWrite(String, oneshot::Sender<Result<(), String>>),
}

pub struct DirectHostListener {
    endpoint: quinn::Endpoint,
    udp: std::net::UdpSocket,
    local_addr: SocketAddr,
    fingerprint: String,
    sessions: tokio::sync::Mutex<mpsc::Receiver<DirectHostSession>>,
    accept_task: JoinHandle<()>,
}

impl DirectHostListener {
    /// Must be called inside a Tokio runtime.
    pub fn bind(config: DirectHostConfig) -> Result<Self, TransportError> {
        let negotiate = match config.protocol {
            DirectProtocol::Negotiate(capabilities) => Some(capabilities),
            DirectProtocol::LegacyV1 => None,
        };
        let server = server_config(
            &config.identity,
            config.client_allowlist,
            config.pairing_handler.is_some(),
            negotiate.is_some(),
        )?;
        let (endpoint, udp) = super::bind_udp(config.bind_addr, Some(server))
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let local_addr = endpoint
            .local_addr()
            .map_err(|error| TransportError::Quic(error.to_string()))?;
        let (session_tx, sessions) = mpsc::channel(SESSION_QUEUE_CAPACITY);
        let accept_task = tokio::spawn(accept_loop(
            endpoint.clone(),
            session_tx,
            config.pairing_handler,
            config.subscription_authorizer,
            config.media_fec,
            negotiate,
        ));
        Ok(Self {
            endpoint,
            udp,
            local_addr,
            fingerprint: config.identity.certificate_fingerprint().to_owned(),
            sessions: tokio::sync::Mutex::new(sessions),
            accept_task,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Discovery and the session listener have separate ports. Reachability
    /// replies must originate from the latter, including on a custom port.
    pub async fn bind_discovery(
        &self,
        uri: &crate::PairingUri,
        alternates: &[SocketAddr],
    ) -> Result<crate::DiscoveryBeacon, String> {
        let addr = SocketAddr::new(self.local_addr.ip(), crate::DISCOVERY_PORT);
        let udp = self.udp.try_clone().map_err(|error| error.to_string())?;
        crate::DiscoveryBeacon::bind_with_alternates(addr, uri, alternates, Some(udp)).await
    }

    pub fn certificate_fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Next receiver whose client certificate is allowlisted and whose subscription the
    /// authorizer accepted. `None` after [`Self::close`].
    pub async fn accept(&self) -> Option<DirectHostSession> {
        self.sessions.lock().await.recv().await
    }

    pub fn close(&self, reason: &[u8]) {
        self.accept_task.abort();
        self.endpoint.close(VarInt::from_u32(0), reason);
    }
}

impl Drop for DirectHostListener {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn accept_loop(
    endpoint: quinn::Endpoint,
    sessions: mpsc::Sender<DirectHostSession>,
    pairing: Option<Arc<dyn PairingRequestHandler>>,
    authorizer: Arc<dyn DirectSubscriptionAuthorizer>,
    media_fec: Option<MediaFecConfig>,
    negotiate: Option<DirectCapabilities>,
) {
    let pairing_slots = Arc::new(Semaphore::new(PAIRING_MAX_CONCURRENT_CONNECTIONS));
    while let Some(incoming) = endpoint.accept().await {
        let sessions = sessions.clone();
        let pairing = pairing.clone();
        let authorizer = authorizer.clone();
        let pairing_slots = pairing_slots.clone();
        tokio::spawn(async move {
            let Ok(Ok(connection)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming).await else {
                return;
            };
            match negotiated_alpn(&connection).as_deref() {
                Some(LUNET_DIRECT_PAIRING_ALPN) => {
                    match (pairing, pairing_slots.try_acquire_owned()) {
                        (Some(handler), Ok(slot)) => {
                            serve_pairing_connection(connection, handler, slot).await;
                        }
                        _ => connection.close(
                            VarInt::from_u32(CLOSE_PROTOCOL_ERROR),
                            b"pairing-unavailable",
                        ),
                    }
                }
                Some(LUNET_DIRECT_SESSION_ALPN) => {
                    if let Some(session) =
                        establish_session(connection, authorizer, media_fec, None).await
                    {
                        let _ = sessions.send(session).await;
                    }
                }
                // Only selectable when this host offered it, i.e. with `negotiate`.
                Some(LUNET_DIRECT_SESSION_ALPN_V2) if negotiate.is_some() => {
                    if let Some(session) =
                        establish_session(connection, authorizer, media_fec, negotiate).await
                    {
                        let _ = sessions.send(session).await;
                    }
                }
                _ => connection.close(
                    VarInt::from_u32(CLOSE_PROTOCOL_ERROR),
                    b"unsupported-protocol",
                ),
            }
        });
    }
}

/// `v2` holds this host's capabilities when the client selected version 2: each side then
/// sends `Capabilities` first, and the session uses their intersection.
async fn establish_session(
    connection: quinn::Connection,
    authorizer: Arc<dyn DirectSubscriptionAuthorizer>,
    media_fec: Option<MediaFecConfig>,
    v2: Option<DirectCapabilities>,
) -> Option<DirectHostSession> {
    let Some(peer_fingerprint) = peer_certificate_fingerprint(&connection) else {
        connection.close(
            VarInt::from_u32(CLOSE_UNAUTHENTICATED),
            b"paired-client-certificate-required",
        );
        return None;
    };
    let opened = tokio::time::timeout(SUBSCRIBE_TIMEOUT, async {
        let (mut send, mut receive) = connection.accept_bi().await.ok()?;
        let negotiation = match v2 {
            None => DirectNegotiation::V1,
            Some(local) => {
                let Ok(Some(ControlMessage::Capabilities(peer))) =
                    read_control_as(&mut receive, DIRECT_PROTOCOL_V2).await
                else {
                    return None;
                };
                let hello = encode_control(&ControlMessage::Capabilities(DirectHello {
                    protocol_version: DIRECT_PROTOCOL_V2,
                    capabilities: local,
                }))
                .ok()?;
                send.write_all(&hello).await.ok()?;
                DirectNegotiation {
                    protocol_version: DIRECT_PROTOCOL_V2,
                    capabilities: local.intersection(peer.capabilities),
                }
            }
        };
        match read_control_as(&mut receive, negotiation.protocol_version).await {
            Ok(Some(ControlMessage::Subscribe(subscription))) => {
                Some((send, receive, subscription, negotiation))
            }
            _ => None,
        }
    })
    .await;
    let Ok(Some((mut send, receive, subscription, negotiation))) = opened else {
        connection.close(
            VarInt::from_u32(CLOSE_PROTOCOL_ERROR),
            b"subscription-expected",
        );
        return None;
    };
    let decision = authorizer.authorize(&peer_fingerprint, &subscription);
    let reply = encode_control(&ControlMessage::SubscribeResult(decision.clone())).ok()?;
    if send.write_all(&reply).await.is_err() {
        return None;
    }
    if decision.is_err() {
        let _ = send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(1), send.stopped()).await;
        connection.close(
            VarInt::from_u32(CLOSE_SUBSCRIPTION_REJECTED),
            b"subscription-rejected",
        );
        return None;
    }
    Some(DirectHostSession::start(
        connection,
        peer_fingerprint,
        subscription,
        media_fec,
        negotiation,
        send,
        receive,
    ))
}

/// One authenticated, subscribed receiver.
pub struct DirectHostSession {
    connection: quinn::Connection,
    peer_fingerprint: String,
    subscription: SofaLinkMediaSubscription,
    media_fec: Option<MediaFecConfig>,
    send_stats: MediaSendCounters,
    control: mpsc::Sender<ControlMessage>,
    events: tokio::sync::Mutex<mpsc::Receiver<DirectHostEvent>>,
    negotiation: DirectNegotiation,
    fec_report: Arc<Mutex<Option<(FecReceiveReport, Instant)>>>,
    playback_report: Arc<Mutex<PlaybackReportInbox>>,
    tasks: Vec<JoinHandle<()>>,
}

impl DirectHostSession {
    fn start(
        connection: quinn::Connection,
        peer_fingerprint: String,
        subscription: SofaLinkMediaSubscription,
        media_fec: Option<MediaFecConfig>,
        negotiation: DirectNegotiation,
        mut send: quinn::SendStream,
        mut receive: quinn::RecvStream,
    ) -> Self {
        let fec_report = Arc::new(Mutex::new(None));
        let playback_report = Arc::new(Mutex::new(PlaybackReportInbox::default()));
        let (control, mut outgoing) = mpsc::channel::<ControlMessage>(CONTROL_QUEUE_CAPACITY);
        let (events_tx, events) = mpsc::channel(EVENT_QUEUE_CAPACITY);

        let writer = tokio::spawn(async move {
            while let Some(message) = outgoing.recv().await {
                let Ok(encoded) = encode_control(&message) else {
                    return;
                };
                if send.write_all(&encoded).await.is_err() {
                    return;
                }
            }
            let _ = send.finish();
        });

        let reader_connection = connection.clone();
        let reader_events = events_tx.clone();
        let reader_report = fec_report.clone();
        let reader_playback = playback_report.clone();
        let reader = tokio::spawn(async move {
            async {
                loop {
                    let event = match read_control_as(&mut receive, negotiation.protocol_version)
                        .await
                    {
                        Ok(Some(ControlMessage::ReliableInput(datagram))) => {
                            DirectHostEvent::Input {
                                datagram,
                                delivery: InputDeliveryMode::ReliableOrderedStream,
                            }
                        }
                        Ok(Some(ControlMessage::KeyFrameRequest(request))) => {
                            DirectHostEvent::KeyFrameRequest(request)
                        }
                        // Only when agreed; otherwise the receiver broke the rule and is closed.
                        Ok(Some(ControlMessage::FecReceiveReport(report)))
                            if negotiation.allows(DirectCapabilities::FEC_RECEIVE_REPORT) =>
                        {
                            *reader_report
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                Some((report, Instant::now()));
                            continue;
                        }
                        Ok(Some(ControlMessage::PlaybackReceiveReport(report)))
                            if negotiation.allows(DirectCapabilities::PLAYBACK_RECEIVE_REPORT) =>
                        {
                            if reader_playback
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .accept(report, Instant::now())
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Ok(None) | Err(TransportError::Quic(_)) => return,
                        Ok(Some(_)) | Err(_) => break,
                    };
                    if reader_events.send(event).await.is_err() {
                        return;
                    }
                }
                reader_connection.close(
                    VarInt::from_u32(CLOSE_PROTOCOL_ERROR),
                    b"invalid-receiver-control",
                );
            }
            .await;
            reader_playback
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        });

        let datagram_connection = connection.clone();
        let datagram_events = events_tx.clone();
        let datagrams = tokio::spawn(async move {
            while let Ok(bytes) = datagram_connection.read_datagram().await {
                let Ok(datagram) = decode_input_datagram(&bytes) else {
                    datagram_connection.close(
                        VarInt::from_u32(CLOSE_PROTOCOL_ERROR),
                        b"invalid-input-datagram",
                    );
                    return;
                };
                // Unreliable input: drop rather than stall when the host falls behind.
                let _ = datagram_events.try_send(DirectHostEvent::Input {
                    datagram,
                    delivery: InputDeliveryMode::UnreliableSequencedDatagram,
                });
            }
        });

        let clipboard_connection = connection.clone();
        let clipboard = tokio::spawn(async move {
            while let Ok((send, receive)) = clipboard_connection.accept_bi().await {
                tokio::spawn(serve_clipboard(send, receive, events_tx.clone()));
            }
        });

        Self {
            connection,
            peer_fingerprint,
            subscription,
            media_fec,
            send_stats: MediaSendCounters::default(),
            control,
            events: tokio::sync::Mutex::new(events),
            negotiation,
            fec_report,
            playback_report,
            tasks: vec![writer, reader, datagrams, clipboard],
        }
    }

    /// Protocol version and agreed capabilities of this session.
    pub fn negotiation(&self) -> DirectNegotiation {
        self.negotiation
    }

    /// The receiver's latest cumulative FEC counters; `None` until the first report, and
    /// always on sessions that did not agree [`DirectCapabilities::FEC_RECEIVE_REPORT`].
    pub fn fec_receive_report(&self) -> Option<FecReceiveReport> {
        self.timed_fec_receive_report().map(|(report, _)| report)
    }

    /// Same cumulative counters with the local receipt time, for freshness checks.
    pub fn timed_fec_receive_report(&self) -> Option<(FecReceiveReport, Instant)> {
        *self
            .fec_report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Consumes the newest report for the currently sent video exactly once. Unknown,
    /// expired or closed-session observations never become a fresh bitrate signal.
    pub fn take_playback_report(&self) -> Option<PlaybackReceiveReport> {
        let mut inbox = self
            .playback_report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.connection.close_reason().is_some() {
            inbox.clear();
            return None;
        }
        inbox.take(Instant::now())
    }

    pub fn peer_fingerprint(&self) -> &str {
        &self.peer_fingerprint
    }

    pub fn remote_address(&self) -> SocketAddr {
        self.connection.remote_address()
    }

    pub fn subscription(&self) -> &SofaLinkMediaSubscription {
        &self.subscription
    }

    /// QUIC's observed path feedback for host-side rate control. A successful frame write
    /// only means it was queued; delivery/loss must be inferred from transport feedback.
    pub fn transport_stats(&self) -> quinn::ConnectionStats {
        self.connection.stats()
    }

    /// Grants a new input generation. Generations must increase.
    pub fn set_input_permissions(
        &self,
        snapshot: SofaInputPermissionSnapshot,
    ) -> Result<(), TransportError> {
        snapshot.validate()?;
        self.control
            .try_send(ControlMessage::InputPermissions(snapshot))
            .map_err(|error| TransportError::Input(error.to_string()))
    }

    /// Queues the host's live media stats for the receiver. `Ok(false)`: not sent because the
    /// session did not agree [`DirectCapabilities::HOST_LIVE_STATS`] (version 1 receivers and
    /// version 2 receivers without the bit never see kind 8).
    pub fn send_host_live_stats(&self, stats: HostLiveStats) -> Result<bool, TransportError> {
        if !self.negotiation.allows(DirectCapabilities::HOST_LIVE_STATS) {
            return Ok(false);
        }
        self.control
            .try_send(ControlMessage::HostLiveStats(stats))
            .map(|()| true)
            .map_err(|error| TransportError::Media(error.to_string()))
    }

    /// Queues the host's current warning codes (replacing the previous set on the receiver).
    /// `Ok(false)`: the session did not agree [`DirectCapabilities::HOST_WARNINGS`].
    pub fn send_host_warnings(&self, codes: Vec<String>) -> Result<bool, TransportError> {
        if !self.negotiation.allows(DirectCapabilities::HOST_WARNINGS) {
            return Ok(false);
        }
        // Rejected here rather than by the writer, which would end the control stream.
        encode_control(&ControlMessage::HostWarnings(HostWarnings(codes.clone())))?;
        self.control
            .try_send(ControlMessage::HostWarnings(HostWarnings(codes)))
            .map(|()| true)
            .map_err(|error| TransportError::Media(error.to_string()))
    }

    /// Queues an XInput rumble state for the receiver. `Ok(false)`: the session did not agree
    /// [`DirectCapabilities::GAMEPAD_RUMBLE`].
    pub fn send_gamepad_rumble(
        &self,
        rumble: crate::GamepadRumble,
    ) -> Result<bool, TransportError> {
        if !self.negotiation.allows(DirectCapabilities::GAMEPAD_RUMBLE) {
            return Ok(false);
        }
        self.control
            .try_send(ControlMessage::GamepadRumble(rumble))
            .map(|()| true)
            .map_err(|error| TransportError::Input(error.to_string()))
    }

    /// Media send counters since the session started.
    pub fn media_send_stats(&self) -> MediaSendStats {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let counters = &self.send_stats;
        MediaSendStats {
            fec_frames: load(&counters.fec_frames),
            fec_data_packets: load(&counters.fec_data_packets),
            fec_parity_packets: load(&counters.fec_parity_packets),
            stream_frames: load(&counters.stream_frames),
            fec_fallbacks: load(&counters.fec_fallbacks),
            fallback_ack_timeouts: load(&counters.fallback_ack_timeouts),
        }
    }

    /// Sends one frame. With FEC configured, a frame within the FEC limits goes out as
    /// FEC datagrams sized to the current path; anything else uses its own reliable stream.
    /// Returns `Ok(false)` when the frame was abandoned or its fallback acknowledgement
    /// missed the deadline. A late acknowledgement cannot establish timely delivery.
    pub async fn send_media_frame(
        &self,
        frame: &MediaFrameDatagram,
        deadline: Duration,
    ) -> Result<bool, TransportError> {
        if deadline.is_zero() {
            return Ok(false);
        }
        if frame.channel == SofaChannel::Video {
            self.playback_report
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .set_video_session(frame.session_id);
        }
        let Some(config) = self.media_fec else {
            return self.send_media_stream(frame, deadline, false).await;
        };
        let started = tokio::time::Instant::now();
        let encoded = self
            .connection
            .max_datagram_size()
            .and_then(|max| path_shard_size(frame.payload.len(), max))
            .and_then(|shard| encode_fec_frame(frame, shard, config))
            .map(FecEncodedFrame::into_send_order);
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok(false);
        }
        if let Some(encoded) = encoded
            && let Some(sent) = self.send_fec_datagrams(encoded, remaining).await?
        {
            return Ok(sent);
        }
        self.send_stats
            .fec_fallbacks
            .fetch_add(1, Ordering::Relaxed);
        self.send_media_stream(frame, deadline.saturating_sub(started.elapsed()), true)
            .await
    }

    /// `Ok(None)`: the connection stopped accepting datagrams of this size (no peer
    /// support or a smaller path MTU); the caller resends the whole frame on a stream.
    async fn send_fec_datagrams(
        &self,
        encoded: FecEncodedFrame,
        deadline: Duration,
    ) -> Result<Option<bool>, TransportError> {
        let parity = encoded.parity_packets as u64;
        let data = encoded.packets.len() as u64 - parity;
        let started = tokio::time::Instant::now();
        let sent = tokio::time::timeout(deadline, async {
            for (index, packet) in encoded.packets.into_iter().enumerate() {
                // A small Opus frame and its single repair shard otherwise
                // fit in *one* QUIC packet. Let the driver flush the first
                // copy before submitting the second.
                if index != 0 && (data == 1 || index % FEC_SEND_BATCH == 0) {
                    tokio::task::yield_now().await;
                }
                // An immediately ready send can keep winning over Tokio's
                // outer timeout even if the task resumed past the deadline.
                if started.elapsed() >= deadline {
                    return Ok(false);
                }
                self.connection.send_datagram_wait(packet).await?;
            }
            Ok::<bool, quinn::SendDatagramError>(true)
        })
        .await;
        match sent {
            Err(_) | Ok(Ok(false)) => Ok(Some(false)),
            Ok(Ok(true)) => {
                let counters = &self.send_stats;
                counters.fec_frames.fetch_add(1, Ordering::Relaxed);
                counters.fec_data_packets.fetch_add(data, Ordering::Relaxed);
                counters
                    .fec_parity_packets
                    .fetch_add(parity, Ordering::Relaxed);
                Ok(Some(true))
            }
            Ok(Err(quinn::SendDatagramError::ConnectionLost(error))) => {
                Err(TransportError::Quic(error.to_string()))
            }
            Ok(Err(_)) => Ok(None),
        }
    }

    /// With `await_ack`, waits (within `deadline`) until the receiver acknowledged the whole
    /// stream, so the next FEC frames of this channel cannot overtake it.
    async fn send_media_stream(
        &self,
        frame: &MediaFrameDatagram,
        deadline: Duration,
        await_ack: bool,
    ) -> Result<bool, TransportError> {
        if deadline.is_zero() {
            return Ok(false);
        }
        let header = encode_media_header(frame)?;
        let started = tokio::time::Instant::now();
        if await_ack && frame.channel == SofaChannel::Video {
            // This session's media normally uses datagrams. The stream
            // window is connection-wide, so only the fallback video sender
            // updates it. Audio and control never overwrite its estimate.
            self.connection
                .set_send_window(fallback_send_window(self.connection.stats().path.min_rtt));
        }
        let mut stream = match tokio::time::timeout(deadline, self.connection.open_uni()).await {
            Err(_) => return Ok(false),
            Ok(stream) => stream.map_err(|error| TransportError::Quic(error.to_string()))?,
        };
        let priority = if frame.channel == SofaChannel::Audio {
            1
        } else {
            0
        };
        let _ = stream.set_priority(priority);
        let remaining = deadline.saturating_sub(started.elapsed());
        let written = tokio::time::timeout(remaining, async {
            stream.write_all(&header).await?;
            stream.write_all(&frame.payload).await
        })
        .await;
        match written {
            Err(_) => {
                let _ = stream.reset(VarInt::from_u32(0));
                Ok(false)
            }
            Ok(Err(error)) => Err(TransportError::Quic(error.to_string())),
            Ok(Ok(())) => {
                stream
                    .finish()
                    .map_err(|error| TransportError::Quic(error.to_string()))?;
                if await_ack {
                    let remaining = deadline.saturating_sub(started.elapsed());
                    match tokio::time::timeout(remaining, stream.stopped()).await {
                        Ok(Ok(None)) if started.elapsed() < deadline => {}
                        Ok(Ok(Some(_))) => return Ok(false), // peer stopped reading
                        Ok(Err(error)) => return Err(TransportError::Quic(error.to_string())),
                        Err(_) | Ok(Ok(None)) => {
                            self.send_stats
                                .fallback_ack_timeouts
                                .fetch_add(1, Ordering::Relaxed);
                            let _ = stream.reset(VarInt::from_u32(0));
                            return Ok(false);
                        }
                    }
                }
                self.send_stats
                    .stream_frames
                    .fetch_add(1, Ordering::Relaxed);
                Ok(true)
            }
        }
    }

    pub async fn next_event(&self) -> Option<DirectHostEvent> {
        self.events.lock().await.recv().await
    }

    pub fn close(&self, reason: &[u8]) {
        self.playback_report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.connection.close(VarInt::from_u32(0), reason);
    }

    pub async fn wait_closed_outcome(&self) -> SofaLinkCloseOutcome {
        classify_close_outcome(self.connection.closed().await)
    }
}

impl Drop for DirectHostSession {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

async fn serve_clipboard(
    mut send: quinn::SendStream,
    mut receive: quinn::RecvStream,
    events: mpsc::Sender<DirectHostEvent>,
) {
    let Ok(request) = receive.read_to_end(MAX_CLIPBOARD_BYTES).await else {
        return;
    };
    let reply = match request.split_first() {
        Some((&CLIPBOARD_READ, [])) => {
            let (reply_tx, reply_rx) = oneshot::channel();
            let _ = events.send(DirectHostEvent::ClipboardRead(reply_tx)).await;
            match tokio::time::timeout(CLIPBOARD_REPLY_TIMEOUT, reply_rx).await {
                Ok(Ok(Ok(text))) if text.len() < MAX_CLIPBOARD_BYTES => {
                    let mut reply = vec![CLIPBOARD_OK];
                    reply.extend_from_slice(text.as_bytes());
                    reply
                }
                Ok(Ok(Err(reason))) => [&[CLIPBOARD_REJECTED], reason.as_bytes()].concat(),
                _ => vec![CLIPBOARD_REJECTED],
            }
        }
        Some((&CLIPBOARD_WRITE, text)) => match String::from_utf8(text.to_vec()) {
            Ok(text) => {
                let (reply_tx, reply_rx) = oneshot::channel();
                let _ = events
                    .send(DirectHostEvent::ClipboardWrite(text, reply_tx))
                    .await;
                match tokio::time::timeout(CLIPBOARD_REPLY_TIMEOUT, reply_rx).await {
                    Ok(Ok(Ok(()))) => vec![CLIPBOARD_OK],
                    Ok(Ok(Err(reason))) => [&[CLIPBOARD_REJECTED], reason.as_bytes()].concat(),
                    _ => vec![CLIPBOARD_REJECTED],
                }
            }
            Err(_) => vec![CLIPBOARD_REJECTED],
        },
        _ => vec![CLIPBOARD_REJECTED],
    };
    if send.write_all(&reply).await.is_ok() {
        let _ = send.finish();
        let _ = tokio::time::timeout(Duration::from_secs(1), send.stopped()).await;
    }
}
