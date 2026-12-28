use std::{net::SocketAddr, sync::Arc, time::Duration};

use async_trait::async_trait;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::{
    InputDatagram, MediaFrameCadence, MediaFrameSink, PairingRemoteResponse, PairingRequest,
    SofaInputPermissionSnapshot, SofaLinkClientIdentity, SofaLinkCloseOutcome,
    SofaLinkMediaSubscription, TransportError,
    direct_wire::{HostLiveStats, PlaybackReceiveReport},
};

/// Read-only link figures of a receiver session, for diagnostics and the phone HUD. `None`
/// fields are not known to this backend (or not yet); they are never filled with zero.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientLinkStats {
    /// Smoothed round-trip time of the QUIC path, microseconds.
    pub rtt_micros: Option<u64>,
    /// Packets the QUIC path declared lost since the connection started.
    pub lost_packets: Option<u64>,
    /// Packets sent on the QUIC path since the connection started (loss denominator).
    pub sent_packets: Option<u64>,
    /// Session protocol version (`lunet-direct/<n>`); `None` until negotiated.
    pub protocol_version: Option<u16>,
    /// Agreed capability bits (`DirectCapabilities`); `None` until negotiated.
    pub capabilities: Option<u64>,
    /// FEC frames that arrived complete without parity.
    pub fec_frames_intact: Option<u64>,
    /// FEC frames rebuilt from parity.
    pub fec_frames_recovered: Option<u64>,
    /// The host's latest live media stats (capability `HOST_LIVE_STATS`).
    pub host_live: Option<HostLiveStats>,
    /// The host's current warning codes (capability `HOST_WARNINGS`); `Some(empty)` means
    /// the host said it has none.
    pub host_warnings: Option<Vec<String>>,
}

/// One authenticated connection from the receiver to the host. Input, media
/// delivery and clipboard transfers share the lifetime of this connection.
#[async_trait]
pub trait StreamClientSession: Send + Sync {
    /// Latest host-authorized input generation; `PENDING` until the host grants one.
    fn input_permissions(&self) -> SofaInputPermissionSnapshot;
    /// A successful send means enqueued on the reliable ordered channel, not acknowledged.
    fn send_reliable_input(&self, datagram: InputDatagram) -> Result<(), TransportError>;
    /// Unreliable, sequenced delivery for high-rate input such as relative pointer motion.
    fn send_input_datagram(&self, datagram: InputDatagram) -> Result<(), TransportError>;
    /// Local receive-queue scheduling hint; it is not sent to the host.
    fn configure_media_receive_target_cadence(&self, cadence: MediaFrameCadence);
    /// Enqueues measured playback observations on the bounded control channel. `Ok(false)`
    /// means this peer/backend did not negotiate playback reports, and sends nothing.
    fn send_playback_report(&self, _report: PlaybackReceiveReport) -> Result<bool, TransportError> {
        Ok(false)
    }
    /// Drains the latest host-to-receiver gamepad rumble notification, if any.
    fn take_gamepad_rumble(&self) -> Option<crate::GamepadRumble> {
        None
    }
    async fn subscribe_media_downstream(
        &self,
        subscription: SofaLinkMediaSubscription,
        timeout: Duration,
    ) -> Result<(), TransportError>;
    /// Starts the receive loop. The task ends with the connection or the first sink error.
    fn spawn_media_frame_loop(
        &self,
        sink: Arc<dyn MediaFrameSink>,
    ) -> JoinHandle<Result<(), TransportError>>;
    async fn wait_closed_outcome(&self) -> SofaLinkCloseOutcome;
    /// Current link figures; read-only and cheap enough for a HUD tick. Backends without
    /// them return `None`.
    fn link_stats(&self) -> Option<ClientLinkStats> {
        None
    }
    async fn read_clipboard_text(
        &self,
        cancellation: CancellationToken,
    ) -> Result<String, TransportError>;
    async fn write_clipboard_text(
        &self,
        text: String,
        cancellation: CancellationToken,
    ) -> Result<(), TransportError>;
    fn close(&self, reason: &[u8]);
}

/// A paired host reached by a manually entered or previously saved address.
#[derive(Clone)]
pub struct StreamConnectRequest {
    pub server_addr: SocketAddr,
    /// TLS pin for the host certificate (`sha256:<hex>`).
    pub host_certificate_fingerprint: String,
    pub client_identity: SofaLinkClientIdentity,
}

/// Backend entry point. Lunet never discovers hosts: callers supply the address and pin.
#[async_trait]
pub trait StreamConnector: Send + Sync {
    async fn connect(
        &self,
        request: StreamConnectRequest,
    ) -> Result<Arc<dyn StreamClientSession>, TransportError>;

    async fn pairing_request(
        &self,
        request: PairingRequest,
    ) -> Result<PairingRemoteResponse, TransportError>;
}
