//! Direct QUIC connections between the receiver and the Windows host.
//!
//! Quinn controls congestion. The host adapts bitrate using QUIC statistics and
//! playback observations. Datagram recovery is implemented in media_fec.rs.

mod client;
mod host;
mod media_fec;
mod media_fec_receive;
mod pairing;
mod playback;
mod tls;
pub mod wire;

pub use client::{DirectQuicClientSession, DirectQuicStreamConnector};
pub use host::{
    AllowPairedSubscriptions, DirectHostConfig, DirectHostEvent, DirectHostListener,
    DirectHostSession, DirectSubscriptionAuthorizer, MediaSendStats,
};
pub use media_fec::MediaFecConfig;
pub use media_fec_receive::MediaFecReceiveStats;
pub use pairing::{PairingPeerContext, PairingRequestHandler, PairingRequestResult};
pub use tls::TrustedClientCertificateAllowlist;
pub use wire::GamepadRumble;

use wire::DirectCapabilities;

// Keep a send-only handle to the same UDP port for LAN reachability checks.
// Quinn remains the only reader and owns all authenticated traffic.
fn bind_udp(
    addr: std::net::SocketAddr,
    server: Option<quinn::ServerConfig>,
) -> std::io::Result<(quinn::Endpoint, std::net::UdpSocket)> {
    let socket = std::net::UdpSocket::bind(addr)?;
    socket.set_nonblocking(true)?;
    let endpoint = quinn::Endpoint::new(
        quinn::EndpointConfig::default(),
        server,
        socket.try_clone()?,
        std::sync::Arc::new(quinn::TokioRuntime),
    )?;
    Ok((endpoint, socket))
}

/// How a host or receiver chooses the session protocol (see `docs/capabilities.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectProtocol {
    /// Offer version 2 first and announce these capabilities; version 1 peers still work.
    Negotiate(DirectCapabilities),
    /// Behave exactly like a build without negotiation: offer and accept only version 1.
    LegacyV1,
}

impl Default for DirectProtocol {
    fn default() -> Self {
        Self::Negotiate(DirectCapabilities::SUPPORTED)
    }
}

use crate::SofaLinkCloseOutcome;

pub(crate) fn classify_close_outcome(error: quinn::ConnectionError) -> SofaLinkCloseOutcome {
    match error {
        quinn::ConnectionError::ApplicationClosed(close) => {
            SofaLinkCloseOutcome::PeerApplicationClosed {
                error_code: close.error_code.into_inner(),
                reason: close.reason.to_vec(),
            }
        }
        quinn::ConnectionError::LocallyClosed => SofaLinkCloseOutcome::LocallyClosed,
        quinn::ConnectionError::Reset => SofaLinkCloseOutcome::Reset,
        quinn::ConnectionError::TimedOut => SofaLinkCloseOutcome::TimedOut,
        error => SofaLinkCloseOutcome::TransportFailure(error.to_string()),
    }
}
