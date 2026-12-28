#![forbid(unsafe_code)]

//! Pairing and direct QUIC streaming between Android and the Windows host.
//!
//! [`DirectQuicStreamConnector`] connects to [`DirectHostListener`]. LAN discovery
//! only delivers a pairing URI. The host must still approve the receiver.
//! Media uses Reed-Solomon FEC datagrams when the frame and path permit them.
//! Larger frames travel on reliable streams.

mod direct;
mod discovery;
mod error;
mod identity;
mod input;
mod input_permissions;
mod key_frame;
mod media;
mod media_loss;
mod pairing;
mod pairing_uri;
mod session;

/// Versioned public wire contract for compatible hosts. Product authorization stays with the host.
pub use direct::wire as direct_wire;
pub use direct::{
    AllowPairedSubscriptions, DirectHostConfig, DirectHostEvent, DirectHostListener,
    DirectHostSession, DirectProtocol, DirectQuicClientSession, DirectQuicStreamConnector,
    DirectSubscriptionAuthorizer, GamepadRumble, MediaFecConfig, MediaFecReceiveStats,
    MediaSendStats, PairingPeerContext, PairingRequestHandler, PairingRequestResult,
    TrustedClientCertificateAllowlist,
};
pub use discovery::{
    DISCOVERY_MAX_DATAGRAM, DISCOVERY_PORT, DISCOVERY_PROBE, DISCOVERY_STATUS_PROBE,
    DiscoveryBeacon, HostDiscoveryPhase, HostStatusReply, consider_probe, decode_reply,
    encode_reply, is_probe, is_status_probe, probe_host_status,
};
pub use error::{ConnectFailureKind, HostCloseReason, SubscriptionRejection, TransportError};
pub use identity::{
    SofaLinkClientIdentity, SofaLinkHostIdentity, SofaLinkIdentitySecret, certificate_fingerprint,
};
pub use input::{InputDatagram, InputDeliveryMode, TelemetryDatagram};
pub use input_permissions::{
    SofaInputPermissionSnapshot, decode_input_permissions, encode_input_permissions,
};
pub use key_frame::{
    MediaKeyFrameRequest, decode_media_key_frame_request, encode_media_key_frame_request,
};
pub use media::{
    MediaFrameCadence, MediaFrameDatagram, MediaFrameSink, SofaLinkCloseOutcome,
    SofaLinkMediaRouteClass, SofaLinkMediaSubscriberId, SofaLinkMediaSubscription,
    SofaLinkVideoDecodeFormatCapability,
};
pub use media_loss::{MediaFrameLoss, MediaFrameLossOrigin, MediaFrameLossReason};
pub use pairing::{PairingRemoteResponse, PairingRequest, pairing_confirmation_code};
pub use pairing_uri::{PAIRING_URI_PREFIX, PAIRING_URI_VERSION, PairingUri, PairingUriError};
pub use session::{ClientLinkStats, StreamClientSession, StreamConnectRequest, StreamConnector};
