//! Receiver (phone) side of the Lunet direct-QUIC backend.
use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use quinn::VarInt;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use super::{
    DirectProtocol, classify_close_outcome,
    media_fec_receive::{FecReassembler, MediaDelivery, MediaFecReceiveStats},
    tls::{
        LUNET_DIRECT_SERVER_NAME, LUNET_DIRECT_SESSION_ALPN, LUNET_DIRECT_SESSION_ALPN_V2,
        MAX_UNI_STREAMS, client_config, negotiated_alpn,
    },
    wire::{
        CLIPBOARD_OK, CLIPBOARD_READ, CLIPBOARD_REJECTED, CLIPBOARD_WRITE, ControlMessage,
        DIRECT_PROTOCOL_V1, DIRECT_PROTOCOL_V2, DirectCapabilities, DirectHello, DirectNegotiation,
        FecReceiveReport, HostLiveStats, HostWarnings, MAX_CLIPBOARD_BYTES, MAX_MEDIA_FRAME_BYTES,
        MEDIA_HEADER_BYTES, PlaybackReceiveReport, decode_media_header, encode_control,
        encode_input_datagram, read_control_as,
    },
};
use crate::{
    ClientLinkStats, ConnectFailureKind, HostCloseReason, InputDatagram, MediaFrameCadence,
    MediaFrameDatagram, MediaFrameSink, PairingRemoteResponse, PairingRequest,
    SofaInputPermissionSnapshot, SofaLinkCloseOutcome, SofaLinkMediaSubscription,
    StreamClientSession, StreamConnectRequest, StreamConnector, SubscriptionRejection,
    TransportError,
};

const CONTROL_QUEUE_CAPACITY: usize = 1024;
const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(5);
/// Upper bound for awaiting local close, task join, and endpoint idle after a
/// failed or cancelled connect. Lead design: 4s leaves margin over Quinn 0.11
/// close drain of 3*PTO ≈ 2997ms at the default initial_rtt (333ms), which
/// Lunet does not override. This is a design value, not a measured guarantee.
/// Each wait is min(this cap, remaining caller deadline) from cleanup start.
/// Independent of the Nearby receive-task close bound, which stays 2s and is
/// not part of this drain cap. A local I/O bound, not a product retry default;
/// the 22s first-connect budget is unchanged.
const LOCAL_CLEANUP_CAP: Duration = Duration::from_secs(4);
const LOCAL_CLEANUP_REASON: &[u8] = b"lunet-local-cleanup";
const FEC_EXPIRY_TICK: Duration = Duration::from_millis(25);
const CLOSE_PROTOCOL_ERROR: u32 = 2;
/// How often a receiver with the agreed capability sends its cumulative FEC counters.
pub(crate) const FEC_REPORT_INTERVAL: Duration = Duration::from_secs(1);

fn quic_error(error: impl std::fmt::Display) -> TransportError {
    TransportError::Quic(error.to_string())
}

/// TLS alert numbers inside QUIC crypto error codes (`0x100 + alert`).
const CRYPTO_ERROR_BASE: u64 = 0x100;
const ALERT_NO_APPLICATION_PROTOCOL: u64 = 120;

/// What a receiver can tell from a typed QUIC connection error while connecting or
/// subscribing. `None` when the error does not say why (the caller keeps the untyped error).
pub(crate) fn connect_failure_kind(error: &quinn::ConnectionError) -> Option<ConnectFailureKind> {
    let alert = |code: u64| {
        code.checked_sub(CRYPTO_ERROR_BASE)
            .filter(|&alert| alert <= 0xff)
    };
    match error {
        quinn::ConnectionError::ApplicationClosed(close) => {
            HostCloseReason::from_wire(&close.reason)
                .map(HostCloseReason::failure_kind)
                .or(match close.error_code.into_inner() {
                    2 => Some(ConnectFailureKind::ProtocolMismatch),
                    4 => Some(ConnectFailureKind::NotPaired),
                    5 => Some(ConnectFailureKind::SubscriptionRejected),
                    _ => None,
                })
        }
        // The host's TLS stack refused the handshake.
        quinn::ConnectionError::ConnectionClosed(close) => {
            match alert(u64::from(close.error_code)) {
                Some(ALERT_NO_APPLICATION_PROTOCOL) => Some(ConnectFailureKind::ProtocolMismatch),
                // bad_certificate .. access_denied, certificate_required: the host's client
                // certificate allowlist does not contain this receiver.
                Some(42..=49 | 116) => Some(ConnectFailureKind::NotPaired),
                _ => None,
            }
        }
        // Raised by this receiver: during the handshake that is the pinned host certificate
        // check, or no common application protocol.
        quinn::ConnectionError::TransportError(local) => match alert(u64::from(local.code)) {
            Some(ALERT_NO_APPLICATION_PROTOCOL) => Some(ConnectFailureKind::ProtocolMismatch),
            Some(42..=49) => Some(ConnectFailureKind::HostIdentityChanged),
            _ => None,
        },
        quinn::ConnectionError::VersionMismatch => Some(ConnectFailureKind::ProtocolMismatch),
        quinn::ConnectionError::TimedOut => Some(ConnectFailureKind::Timeout),
        quinn::ConnectionError::Reset => Some(ConnectFailureKind::NetworkLost),
        quinn::ConnectionError::LocallyClosed | quinn::ConnectionError::CidsExhausted => None,
    }
}

/// [`quic_error`] with the cause attached when it is known; the text is unchanged.
fn connection_error(error: &quinn::ConnectionError) -> TransportError {
    let legacy = quic_error(error);
    match connect_failure_kind(error) {
        Some(kind) => TransportError::Connect {
            kind,
            message: legacy.to_string(),
        },
        None => legacy,
    }
}

// A Wi-Fi burst can deliver most of a frame before the Android QUIC worker
// wakes. The kernel charges packet metadata too. Leave room for a full FEC
// frame plus parity and packet accounting, without delaying media delivery.
const MEDIA_RCVBUF: usize = 1024 * 1024;

fn reserve_media_receive_buffer(socket: &std::net::UdpSocket) -> std::io::Result<()> {
    let udp = socket2::SockRef::from(socket);
    if udp.recv_buffer_size()? < MEDIA_RCVBUF {
        udp.set_recv_buffer_size(MEDIA_RCVBUF)?;
    }
    Ok(())
}

pub(crate) fn bind_client_endpoint(
    server_addr: SocketAddr,
) -> Result<(quinn::Endpoint, Option<std::net::UdpSocket>), TransportError> {
    let bind_addr = if server_addr.is_ipv6() {
        SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
    } else {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
    };
    let lan_probe = matches!(server_addr.ip(), IpAddr::V4(ip) if ip.is_private());
    if lan_probe || cfg!(target_os = "android") {
        let (endpoint, udp) = super::bind_udp(bind_addr, None).map_err(quic_error)?;
        // Both handles refer to one socket. Set the kernel limit before
        // connecting, keeping the existing default on restricted devices.
        if let Err(error) = reserve_media_receive_buffer(&udp) {
            eprintln!("lunet: unable to increase media receive buffer: {error}");
        }
        return Ok((endpoint, lan_probe.then_some(udp)));
    }
    quinn::Endpoint::client(bind_addr)
        .map(|endpoint| (endpoint, None))
        .map_err(quic_error)
}

/// The default Lunet backend: a direct QUIC connection to a host address, pinned to the host
/// certificate fingerprint and authenticated with the receiver's client certificate.
/// The address may come from a pairing URI, paste, saved host, or an out-of-band LAN probe.
/// Media arrives as FEC-protected datagrams or reliable per-frame streams (see `wire.rs`).
/// When both peers support it, the receiver reports cumulative FEC counters on the control stream.
#[derive(Clone, Copy, Debug, Default)]
pub struct DirectQuicStreamConnector;

#[async_trait]
impl StreamConnector for DirectQuicStreamConnector {
    async fn connect(
        &self,
        request: StreamConnectRequest,
    ) -> Result<Arc<dyn StreamClientSession>, TransportError> {
        let session = DirectQuicClientSession::connect(request).await?;
        Ok(Arc::new(session))
    }

    async fn pairing_request(
        &self,
        request: PairingRequest,
    ) -> Result<PairingRemoteResponse, TransportError> {
        super::pairing::request(request).await
    }
}

pub struct DirectQuicClientSession {
    _endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    control: mpsc::Sender<ControlMessage>,
    subscribe_result: Mutex<Option<oneshot::Receiver<Result<(), String>>>>,
    subscribed: AtomicBool,
    permissions: watch::Receiver<SofaInputPermissionSnapshot>,
    cadence: Mutex<Option<MediaFrameCadence>>,
    media_loop_started: AtomicBool,
    fec_stats: Arc<Mutex<MediaFecReceiveStats>>,
    /// Set once the protocol is known: at connect for version 1, on the host's
    /// `Capabilities` for version 2.
    negotiation: Arc<OnceLock<DirectNegotiation>>,
    /// Latest [`HostLiveStats`] (capability `HOST_LIVE_STATS`).
    host_live: Arc<Mutex<Option<HostLiveStats>>>,
    /// Latest [`HostWarnings`] (capability `HOST_WARNINGS`).
    host_warnings: Arc<Mutex<Option<Vec<String>>>>,
    /// Latest [`GamepadRumble`] (capability `GAMEPAD_RUMBLE`).
    gamepad_rumble: Arc<Mutex<Option<crate::GamepadRumble>>>,
    tasks: Vec<JoinHandle<()>>,
}

impl FecReceiveReport {
    fn from_stats(stats: &MediaFecReceiveStats) -> Self {
        Self {
            frames_intact: stats.frames_intact,
            frames_recovered: stats.frames_recovered,
            recovered_shards: stats.recovered_shards,
            frames_unrecoverable: stats.frames_lost,
            unrecoverable_shards: stats.unrecoverable_shards,
            late_frames: stats.late_frames,
        }
    }
}

fn handshake_timeout_error() -> TransportError {
    TransportError::Connect {
        kind: ConnectFailureKind::Timeout,
        message: TransportError::Media("Lunet Nearby connection timed out".to_owned()).to_string(),
    }
}

fn handshake_cancelled_error() -> TransportError {
    TransportError::Media("Lunet Nearby connection was cancelled".to_owned())
}

async fn wait_interrupt(
    cancelled: Option<&mut watch::Receiver<bool>>,
    deadline: Option<Instant>,
) -> TransportError {
    let cancel = async {
        let Some(cancelled) = cancelled else {
            std::future::pending::<()>().await;
            return;
        };
        loop {
            if *cancelled.borrow_and_update() {
                return;
            }
            if cancelled.changed().await.is_err() {
                return;
            }
        }
    };
    let timer = async {
        if let Some(deadline) = deadline {
            tokio::time::sleep(deadline.saturating_duration_since(Instant::now())).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        biased;
        _ = cancel => handshake_cancelled_error(),
        _ = timer => handshake_timeout_error(),
    }
}

/// Starts close/abort, then awaits closed, task join, and `endpoint.wait_idle`
/// until `cleanup_deadline`. `false` means the wait did not finish in time; the
/// caller must not treat that as a completed join.
async fn settle_local(
    endpoint: &quinn::Endpoint,
    connection: Option<&quinn::Connection>,
    mut tasks: Vec<JoinHandle<()>>,
    cleanup_deadline: Instant,
) -> bool {
    if let Some(connection) = connection {
        connection.close(VarInt::from_u32(0), LOCAL_CLEANUP_REASON);
    }
    // Quinn 0.11 `wait_idle` only waits until the endpoint's connection map is
    // empty; it does not itself close connections. A Connecting attempt with no
    // `Connection` handle would otherwise sit until idle timeout. `Endpoint::close`
    // is the API used by `DirectHostListener::close` and is required to start
    // shutdown of in-flight handshakes before `wait_idle`.
    endpoint.close(VarInt::from_u32(0), LOCAL_CLEANUP_REASON);
    for task in &tasks {
        if !task.is_finished() {
            task.abort();
        }
    }
    // Cap is measured from cleanup start so a long handshake/subscribe cannot
    // expire the wait before it begins. The caller deadline (22s overall on
    // the Android path) still bounds the wait; a lapsed deadline stays incomplete.
    let now = Instant::now();
    let cap = now
        .checked_add(LOCAL_CLEANUP_CAP)
        .unwrap_or(cleanup_deadline);
    let deadline = if cap < cleanup_deadline {
        cap
    } else {
        cleanup_deadline
    };
    if now >= deadline {
        return false;
    }
    let work = async {
        if let Some(connection) = connection {
            let _ = connection.closed().await;
        }
        for task in &mut tasks {
            let _ = task.await;
        }
        endpoint.wait_idle().await;
    };
    tokio::time::timeout(deadline.saturating_duration_since(now), work)
        .await
        .is_ok()
}

async fn race_handshake<T, E>(
    fut: impl std::future::Future<Output = Result<T, E>>,
    map_err: impl FnOnce(E) -> TransportError,
    endpoint: &quinn::Endpoint,
    connection: Option<&quinn::Connection>,
    cancelled: Option<&mut watch::Receiver<bool>>,
    connect_deadline: Option<Instant>,
    cleanup_deadline: Instant,
) -> Result<T, (TransportError, bool)> {
    tokio::select! {
        biased;
        error = wait_interrupt(cancelled, connect_deadline) => {
            let complete = settle_local(endpoint, connection, Vec::new(), cleanup_deadline).await;
            Err((error, complete))
        }
        result = fut => match result {
            Ok(value) => Ok(value),
            Err(error) => {
                let complete = settle_local(endpoint, connection, Vec::new(), cleanup_deadline).await;
                Err((map_err(error), complete))
            }
        },
    }
}

impl DirectQuicClientSession {
    /// Visible on the already-exported session type so callers need no extra `lib.rs` export.
    pub const LOCAL_CLEANUP_CAP: Duration = LOCAL_CLEANUP_CAP;

    /// Negotiates version 2 with [`DirectCapabilities::SUPPORTED`], falling back to version 1
    /// with hosts that do not offer it.
    pub async fn connect(request: StreamConnectRequest) -> Result<Self, TransportError> {
        Self::connect_with_protocol(request, DirectProtocol::default()).await
    }

    /// Android first-connect entry: the handshake observes `cancelled` and
    /// `connect_deadline`, then always awaits local cleanup before returning
    /// `Err`. Local cleanup is also capped by [`LOCAL_CLEANUP_CAP`] from the
    /// moment it starts, and never waits past `cleanup_deadline`. The `bool`
    /// is `true` only when that wait finished. This future must be awaited;
    /// dropping it is not a cleanup receipt.
    pub async fn connect_cancellable(
        request: StreamConnectRequest,
        cancelled: watch::Receiver<bool>,
        connect_deadline: Instant,
        cleanup_deadline: Instant,
    ) -> Result<Self, (TransportError, bool)> {
        Self::connect_with_bounds(
            request,
            DirectProtocol::default(),
            Some(cancelled),
            Some(connect_deadline),
            cleanup_deadline,
        )
        .await
    }

    /// Close this session and await local connection close, control-task join,
    /// and endpoint idle. The wait is capped by [`LOCAL_CLEANUP_CAP`] from this
    /// call and never continues past `cleanup_deadline`. `true` means that wait
    /// finished; `false` means cleanup was started but not confirmed.
    pub async fn close_and_join(mut self, cleanup_deadline: Instant) -> bool {
        let tasks = std::mem::take(&mut self.tasks);
        settle_local(
            &self._endpoint,
            Some(&self.connection),
            tasks,
            cleanup_deadline,
        )
        .await
    }

    /// [`Self::connect`] with an explicit protocol; [`DirectProtocol::LegacyV1`] behaves like a
    /// receiver built before negotiation existed. A failed return waits for local cleanup
    /// (bounded by [`LOCAL_CLEANUP_CAP`]); it does not add a handshake deadline.
    pub async fn connect_with_protocol(
        request: StreamConnectRequest,
        protocol: DirectProtocol,
    ) -> Result<Self, TransportError> {
        let cleanup_deadline = Instant::now() + LOCAL_CLEANUP_CAP;
        Self::connect_with_bounds(request, protocol, None, None, cleanup_deadline)
            .await
            .map_err(|(error, _)| error)
    }

    async fn connect_with_bounds(
        request: StreamConnectRequest,
        protocol: DirectProtocol,
        mut cancelled: Option<watch::Receiver<bool>>,
        connect_deadline: Option<Instant>,
        cleanup_deadline: Instant,
    ) -> Result<Self, (TransportError, bool)> {
        let (alpns, local): (&[&[u8]], _) = match protocol {
            DirectProtocol::Negotiate(capabilities) => (
                &[LUNET_DIRECT_SESSION_ALPN_V2, LUNET_DIRECT_SESSION_ALPN],
                capabilities,
            ),
            DirectProtocol::LegacyV1 => (&[LUNET_DIRECT_SESSION_ALPN], DirectCapabilities::NONE),
        };
        let config = match client_config(
            &request.host_certificate_fingerprint,
            Some(&request.client_identity),
            alpns,
        ) {
            Ok(config) => config,
            Err(error) => return Err((error, true)),
        };
        let (endpoint, udp) = match bind_client_endpoint(request.server_addr) {
            Ok(endpoint) => endpoint,
            Err(error) => return Err((error, true)),
        };
        let connecting =
            match endpoint.connect_with(config, request.server_addr, LUNET_DIRECT_SERVER_NAME) {
                Ok(connecting) => connecting,
                Err(error) => {
                    let complete =
                        settle_local(&endpoint, None, Vec::new(), cleanup_deadline).await;
                    return Err((quic_error(error), complete));
                }
            };
        let connection = race_handshake(
            crate::discovery::with_path_probes(connecting, udp, request.server_addr),
            |error| connection_error(&error),
            &endpoint,
            None,
            cancelled.as_mut(),
            connect_deadline,
            cleanup_deadline,
        )
        .await?;
        let streams = race_handshake(
            async { connection.open_bi().await },
            |error| connection_error(&error),
            &endpoint,
            Some(&connection),
            cancelled.as_mut(),
            connect_deadline,
            cleanup_deadline,
        )
        .await?;
        let (mut send, mut receive) = streams;
        let version_2 =
            negotiated_alpn(&connection).as_deref() == Some(LUNET_DIRECT_SESSION_ALPN_V2);
        let negotiation = Arc::new(OnceLock::new());
        if !version_2 {
            let _ = negotiation.set(DirectNegotiation::V1);
        }

        let (control, mut outgoing) = mpsc::channel::<ControlMessage>(CONTROL_QUEUE_CAPACITY);
        if version_2 {
            // Queued before anything else, so it is the first message on the control stream.
            if control
                .try_send(ControlMessage::Capabilities(DirectHello {
                    protocol_version: DIRECT_PROTOCOL_V2,
                    capabilities: local,
                }))
                .is_err()
            {
                let complete =
                    settle_local(&endpoint, Some(&connection), Vec::new(), cleanup_deadline).await;
                return Err((TransportError::Protocol, complete));
            }
        }
        let writer_connection = connection.clone();
        let writer = tokio::spawn(async move {
            while let Some(message) = outgoing.recv().await {
                let Ok(encoded) = encode_control(&message) else {
                    writer_connection
                        .close(VarInt::from_u32(CLOSE_PROTOCOL_ERROR), b"invalid-control");
                    return;
                };
                if send.write_all(&encoded).await.is_err() {
                    return;
                }
            }
            let _ = send.finish();
        });

        let (subscribe_tx, subscribe_rx) = oneshot::channel();
        let (permissions_tx, permissions) = watch::channel(SofaInputPermissionSnapshot::PENDING);
        let reader_connection = connection.clone();
        let reader_negotiation = negotiation.clone();
        let host_live = Arc::new(Mutex::new(None));
        let host_warnings = Arc::new(Mutex::new(None));
        let gamepad_rumble = Arc::new(Mutex::new(None));
        let (reader_live, reader_warnings, reader_rumble) = (
            host_live.clone(),
            host_warnings.clone(),
            gamepad_rumble.clone(),
        );
        let reader = tokio::spawn(async move {
            let mut subscribe_tx = Some(subscribe_tx);
            if version_2 {
                match read_control_as(&mut receive, DIRECT_PROTOCOL_V2).await {
                    Ok(Some(ControlMessage::Capabilities(host))) => {
                        let _ = reader_negotiation.set(DirectNegotiation {
                            protocol_version: DIRECT_PROTOCOL_V2,
                            capabilities: local.intersection(host.capabilities),
                        });
                    }
                    Ok(None) | Err(TransportError::Quic(_)) => return,
                    Ok(Some(_)) | Err(_) => {
                        reader_connection.close(
                            VarInt::from_u32(CLOSE_PROTOCOL_ERROR),
                            b"invalid-host-control",
                        );
                        return;
                    }
                }
            }
            let protocol_version = if version_2 {
                DIRECT_PROTOCOL_V2
            } else {
                DIRECT_PROTOCOL_V1
            };
            loop {
                match read_control_as(&mut receive, protocol_version).await {
                    Ok(Some(ControlMessage::SubscribeResult(result))) => {
                        match subscribe_tx.take() {
                            Some(sender) => {
                                let _ = sender.send(result);
                            }
                            None => break,
                        }
                    }
                    Ok(Some(ControlMessage::InputPermissions(snapshot))) => {
                        // Generations only move forward; a stale or repeated grant is ignored.
                        permissions_tx.send_if_modified(|current| {
                            let newer = snapshot.generation > current.generation;
                            if newer {
                                *current = snapshot;
                            }
                            newer
                        });
                    }
                    // Only when agreed; otherwise the host broke the rule and is closed.
                    Ok(Some(ControlMessage::HostLiveStats(stats)))
                        if reader_negotiation.get().is_some_and(|agreed| {
                            agreed.allows(DirectCapabilities::HOST_LIVE_STATS)
                        }) =>
                    {
                        *reader_live
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stats);
                    }
                    Ok(Some(ControlMessage::HostWarnings(HostWarnings(codes))))
                        if reader_negotiation.get().is_some_and(|agreed| {
                            agreed.allows(DirectCapabilities::HOST_WARNINGS)
                        }) =>
                    {
                        *reader_warnings
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(codes);
                    }
                    Ok(Some(ControlMessage::GamepadRumble(rumble)))
                        if reader_negotiation.get().is_some_and(|agreed| {
                            agreed.allows(DirectCapabilities::GAMEPAD_RUMBLE)
                        }) =>
                    {
                        *reader_rumble
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rumble);
                    }
                    Ok(None) | Err(TransportError::Quic(_)) => return,
                    Ok(Some(_)) | Err(_) => break,
                }
            }
            reader_connection.close(
                VarInt::from_u32(CLOSE_PROTOCOL_ERROR),
                b"invalid-host-control",
            );
        });

        Ok(Self {
            _endpoint: endpoint,
            connection,
            control,
            subscribe_result: Mutex::new(Some(subscribe_rx)),
            subscribed: AtomicBool::new(false),
            permissions,
            cadence: Mutex::new(None),
            media_loop_started: AtomicBool::new(false),
            fec_stats: Arc::default(),
            negotiation,
            host_live,
            host_warnings,
            gamepad_rumble,
            tasks: vec![writer, reader],
        })
    }

    /// Protocol version and agreed capabilities; `None` until a version 2 host has sent its
    /// `Capabilities` (it does so before answering the subscription).
    pub fn negotiation(&self) -> Option<DirectNegotiation> {
        self.negotiation.get().copied()
    }

    /// Last cadence the media owner configured. Lunet's receive path has no reorder queue, so
    /// this is retained only as local metadata.
    pub fn media_receive_target_cadence(&self) -> Option<MediaFrameCadence> {
        *self
            .cadence
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// FEC receive counters of the media loop (zero before it starts).
    pub fn media_fec_receive_stats(&self) -> MediaFecReceiveStats {
        *self
            .fec_stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The host's latest live media stats; `None` before the first one and on sessions that
    /// did not agree [`DirectCapabilities::HOST_LIVE_STATS`].
    pub fn host_live_stats(&self) -> Option<HostLiveStats> {
        *self
            .host_live
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The host's current warning codes; `None` before the first list and on sessions that
    /// did not agree [`DirectCapabilities::HOST_WARNINGS`].
    pub fn host_warnings(&self) -> Option<Vec<String>> {
        self.host_warnings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    async fn clipboard(&self, request: Vec<u8>) -> Result<Vec<u8>, TransportError> {
        let (mut send, mut receive) = self.connection.open_bi().await.map_err(quic_error)?;
        send.write_all(&request).await.map_err(quic_error)?;
        send.finish().map_err(quic_error)?;
        let reply = receive
            .read_to_end(MAX_CLIPBOARD_BYTES + 1)
            .await
            .map_err(quic_error)?;
        match reply.split_first() {
            Some((&CLIPBOARD_OK, text)) => Ok(text.to_vec()),
            Some((&CLIPBOARD_REJECTED, reason)) => Err(TransportError::Media(format!(
                "host rejected clipboard request: {}",
                String::from_utf8_lossy(reason)
                    .chars()
                    .take(256)
                    .collect::<String>()
            ))),
            _ => Err(TransportError::Protocol),
        }
    }
}

impl Drop for DirectQuicClientSession {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

async fn with_cancellation<T>(
    cancellation: CancellationToken,
    future: impl std::future::Future<Output = Result<T, TransportError>>,
) -> Result<T, TransportError> {
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err(TransportError::Media("clipboard request cancelled".to_owned())),
        result = tokio::time::timeout(CLIPBOARD_TIMEOUT, future) => result.map_err(|_| TransportError::Timeout)?,
    }
}

/// Read the header separately so the receiver can keep Quinn's payload allocation.
async fn read_frame(
    mut stream: quinn::RecvStream,
) -> Result<Option<MediaFrameDatagram>, TransportError> {
    let mut header = [0; MEDIA_HEADER_BYTES];
    match stream.read_exact(&mut header).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(_)) => {
            return Err(TransportError::MalformedDatagram);
        }
        Err(quinn::ReadExactError::ReadError(error)) => return failed_frame_read(error),
    }
    let mut frame = decode_media_header(&header)?;
    match stream
        .read_to_end(MAX_MEDIA_FRAME_BYTES - MEDIA_HEADER_BYTES)
        .await
    {
        Ok(payload) => {
            frame.payload = payload;
            Ok(Some(frame))
        }
        Err(quinn::ReadToEndError::Read(error)) => failed_frame_read(error),
        Err(error) => Err(TransportError::Media(error.to_string())),
    }
}

fn failed_frame_read(
    error: quinn::ReadError,
) -> Result<Option<MediaFrameDatagram>, TransportError> {
    match error {
        // The host abandoned this frame or the session ended.
        quinn::ReadError::Reset(_)
        | quinn::ReadError::ConnectionLost(_)
        | quinn::ReadError::ClosedStream => Ok(None),
        _ => Err(TransportError::Media(error.to_string())),
    }
}

type FrameRead = JoinHandle<Result<Option<MediaFrameDatagram>, TransportError>>;

/// Read streams concurrently, but keep their acceptance order until the sink can
/// advance its frontier. Cancelling the media loop must also stop outstanding reads.
#[derive(Default)]
struct FrameStreams {
    pending: VecDeque<FrameRead>,
}

impl FrameStreams {
    async fn next(&mut self) -> Result<Option<MediaFrameDatagram>, TransportError> {
        // Await by reference so another select branch cannot discard an unfinished read.
        let result = self.pending.front_mut().expect("pending stream").await;
        self.pending.pop_front();
        result.map_err(|error| TransportError::Media(error.to_string()))?
    }
}

impl Drop for FrameStreams {
    fn drop(&mut self) {
        for read in &self.pending {
            read.abort();
        }
    }
}

fn deliver(
    sink: &dyn MediaFrameSink,
    output: &mut Vec<MediaDelivery>,
) -> Result<(), TransportError> {
    for delivery in output.drain(..) {
        match delivery {
            MediaDelivery::Frame(frame) => sink.accept_media_frame(frame)?,
            MediaDelivery::Loss(loss) => sink.accept_media_frame_loss(loss)?,
        }
    }
    Ok(())
}

#[async_trait]
impl StreamClientSession for DirectQuicClientSession {
    fn input_permissions(&self) -> SofaInputPermissionSnapshot {
        *self.permissions.borrow()
    }

    fn send_reliable_input(&self, datagram: InputDatagram) -> Result<(), TransportError> {
        self.control
            .try_send(ControlMessage::ReliableInput(datagram))
            .map_err(|error| TransportError::Input(error.to_string()))
    }

    fn send_input_datagram(&self, datagram: InputDatagram) -> Result<(), TransportError> {
        self.connection
            .send_datagram(encode_input_datagram(&datagram).into())
            .map_err(quic_error)
    }

    fn configure_media_receive_target_cadence(&self, cadence: MediaFrameCadence) {
        *self
            .cadence
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cadence);
    }

    fn send_playback_report(&self, report: PlaybackReceiveReport) -> Result<bool, TransportError> {
        if !self
            .negotiation()
            .is_some_and(|agreed| agreed.allows(DirectCapabilities::PLAYBACK_RECEIVE_REPORT))
        {
            return Ok(false);
        }
        if !self.subscribed.load(Ordering::Acquire) {
            return Err(TransportError::Media(
                "playback report requires an accepted subscription".to_owned(),
            ));
        }
        if let Some(error) = self.connection.close_reason() {
            return Err(connection_error(&error));
        }
        report.validate()?;
        self.control
            .try_send(ControlMessage::PlaybackReceiveReport(report))
            .map(|()| true)
            .map_err(|error| TransportError::Media(error.to_string()))
    }

    fn take_gamepad_rumble(&self) -> Option<crate::GamepadRumble> {
        self.gamepad_rumble
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    async fn subscribe_media_downstream(
        &self,
        subscription: SofaLinkMediaSubscription,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        let pending = self
            .subscribe_result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .ok_or_else(|| {
                TransportError::Media("media subscription was already requested".to_owned())
            })?;
        self.control
            .send(ControlMessage::Subscribe(subscription))
            .await
            .map_err(|_| TransportError::Media("control stream closed".to_owned()))?;
        match tokio::time::timeout(timeout, pending).await {
            Err(_) => Err(TransportError::Timeout),
            Ok(Err(_)) => {
                let legacy = TransportError::Media(
                    "host closed the control stream before answering the subscription".to_owned(),
                );
                // The reader stops once the connection closed, so the close is known here.
                match self
                    .connection
                    .close_reason()
                    .as_ref()
                    .and_then(connect_failure_kind)
                {
                    Some(kind) => Err(TransportError::Connect {
                        kind,
                        message: legacy.to_string(),
                    }),
                    None => Err(legacy),
                }
            }
            Ok(Ok(Ok(()))) => {
                self.subscribed.store(true, Ordering::Release);
                Ok(())
            }
            Ok(Ok(Err(reason))) => Err(TransportError::Connect {
                kind: SubscriptionRejection::from_reason(&reason)
                    .map_or(ConnectFailureKind::SubscriptionRejected, |rejection| {
                        rejection.failure_kind()
                    }),
                message: TransportError::Media(format!(
                    "host rejected media subscription: {reason}"
                ))
                .to_string(),
            }),
        }
    }

    fn spawn_media_frame_loop(
        &self,
        sink: Arc<dyn MediaFrameSink>,
    ) -> JoinHandle<Result<(), TransportError>> {
        if self.media_loop_started.swap(true, Ordering::AcqRel) {
            return tokio::spawn(async {
                Err(TransportError::Media(
                    "media receive loop already started".to_owned(),
                ))
            });
        }
        let connection = self.connection.clone();
        let control = self.control.clone();
        let stats = self.fec_stats.clone();
        let negotiation = self.negotiation.clone();
        tokio::spawn(async move {
            let mut report_tick = tokio::time::interval(FEC_REPORT_INTERVAL);
            report_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut streams = FrameStreams::default();
            let mut streams_open = true;
            let mut reassembler = FecReassembler::default();
            let mut output = Vec::new();
            let expiry = tokio::time::sleep(Duration::ZERO);
            tokio::pin!(expiry);
            let mut datagrams_open = true;
            let result = loop {
                if !streams_open && streams.pending.is_empty() {
                    break Ok(());
                }
                let before = reassembler.stats();
                let mut check_decoder = false;
                tokio::select! {
                    biased;
                    _ = &mut expiry => {
                        let now = Instant::now();
                        expiry.as_mut().reset((now + FEC_EXPIRY_TICK).into());
                        reassembler.expire(now, &mut output);
                        check_decoder = true;
                    }
                    _ = report_tick.tick() => {
                        // Only once both sides announced the capability (never on version 1).
                        if negotiation.get().is_some_and(|negotiation| {
                            negotiation.allows(DirectCapabilities::FEC_RECEIVE_REPORT)
                        }) {
                            let report = FecReceiveReport::from_stats(&reassembler.stats());
                            let _ = control.try_send(ControlMessage::FecReceiveReport(report));
                        }
                    }
                    // QUIC can ACK a large key frame before we accept its stream. If both
                    // it and the next FEC delta are buffered, register the stream first.
                    stream = connection.accept_uni(),
                        if streams_open && streams.pending.len() < MAX_UNI_STREAMS as usize =>
                    {
                        match stream {
                            Ok(stream) => streams.pending.push_back(tokio::spawn(read_frame(stream))),
                            Err(_) => streams_open = false,
                        }
                    }
                    frame = streams.next(), if !streams.pending.is_empty() => match frame {
                        Ok(Some(frame)) => reassembler.accept_stream_frame(frame, &mut output),
                        Ok(None) => {}
                        Err(error) => break Err(error),
                    },
                    datagram = connection.read_datagram(), if datagrams_open => match datagram {
                        Ok(bytes) => {
                            if let Err(error) =
                                reassembler.accept_packet(&bytes, Instant::now(), &mut output)
                            {
                                connection.close(
                                    VarInt::from_u32(CLOSE_PROTOCOL_ERROR),
                                    b"invalid-media-datagram",
                                );
                                break Err(error);
                            }
                        }
                        Err(_) => datagrams_open = false,
                    },
                }
                reassembler.set_stream_in_flight(!streams.pending.is_empty(), &mut output);
                // A solitary audio packet must not wait for the next packet
                // or for the slower decoder recovery tick behind a video stream.
                if let Some(deadline) = reassembler.held_audio_deadline()
                    && deadline < expiry.deadline().into_std()
                {
                    expiry.as_mut().reset(deadline.into());
                }
                check_decoder |= !output.is_empty();
                if let Err(error) = deliver(sink.as_ref(), &mut output) {
                    break Err(error);
                }
                // Poll once per delivery or tick, not for every shard. Reserve
                // before taking a request so backpressure keeps it in the sink.
                while check_decoder
                    && let Ok(slot) = control.try_reserve()
                    && let Some(request) = sink.take_media_key_frame_request()
                {
                    slot.send(ControlMessage::KeyFrameRequest(request));
                }
                // Most datagrams only add a shard. Avoid locking the HUD snapshot for each one.
                let current = reassembler.stats();
                if current != before {
                    *stats
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = current;
                }
            };
            reassembler.finish();
            *stats
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = reassembler.stats();
            result
        })
    }

    fn link_stats(&self) -> Option<ClientLinkStats> {
        let path = self.connection.stats().path;
        let negotiation = self.negotiation();
        let fec = self.media_fec_receive_stats();
        Some(ClientLinkStats {
            rtt_micros: Some(self.connection.rtt().as_micros() as u64),
            lost_packets: Some(path.lost_packets),
            sent_packets: Some(path.sent_packets),
            protocol_version: negotiation.map(|agreed| agreed.protocol_version),
            capabilities: negotiation.map(|agreed| agreed.capabilities.bits()),
            fec_frames_intact: Some(fec.frames_intact),
            fec_frames_recovered: Some(fec.frames_recovered),
            host_live: self.host_live_stats(),
            host_warnings: self.host_warnings(),
        })
    }

    async fn wait_closed_outcome(&self) -> SofaLinkCloseOutcome {
        classify_close_outcome(self.connection.closed().await)
    }

    async fn read_clipboard_text(
        &self,
        cancellation: CancellationToken,
    ) -> Result<String, TransportError> {
        let bytes = with_cancellation(cancellation, self.clipboard(vec![CLIPBOARD_READ])).await?;
        String::from_utf8(bytes).map_err(|_| TransportError::Protocol)
    }

    async fn write_clipboard_text(
        &self,
        text: String,
        cancellation: CancellationToken,
    ) -> Result<(), TransportError> {
        if text.len() > MAX_CLIPBOARD_BYTES - 1 {
            return Err(TransportError::Media(
                "clipboard text is too large".to_owned(),
            ));
        }
        let mut request = Vec::with_capacity(text.len() + 1);
        request.push(CLIPBOARD_WRITE);
        request.extend_from_slice(text.as_bytes());
        with_cancellation(cancellation, self.clipboard(request))
            .await
            .map(|_| ())
    }

    fn close(&self, reason: &[u8]) {
        self.connection.close(VarInt::from_u32(0), reason);
    }
}

#[cfg(test)]
#[path = "playback_tests.rs"]
mod playback_tests;
