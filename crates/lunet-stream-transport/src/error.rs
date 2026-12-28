use lunet_stream_protocol::SofaProtocolError;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TransportError {
    #[error("malformed SofaLink datagram")]
    MalformedDatagram,
    #[error("SofaLink protocol error")]
    Protocol,
    #[error("QUIC transport error: {0}")]
    Quic(String),
    #[error("input transport error: {0}")]
    Input(String),
    #[error("Sofa host permissions do not allow this input generation or class")]
    InputNotPermitted,
    #[error("media transport error: {0}")]
    Media(String),
    #[error("media subscriber was not found")]
    MediaSubscriberNotFound,
    #[error("telemetry transport error: {0}")]
    Telemetry(String),
    #[error("pairing transport error: {0}")]
    Pairing(String),
    #[error("transport timed out")]
    Timeout,
    #[error("SofaLink transport identity is invalid")]
    InvalidIdentity,
    /// A connect or subscribe failure whose cause the transport recognised from typed QUIC /
    /// TLS errors and the host's close code and reason. `message` is exactly the text the
    /// untyped error had before ([`TransportError::Quic`], [`TransportError::Media`] or
    /// [`TransportError::Timeout`] wording), so logs and status lines read the same.
    #[error("{message}")]
    Connect {
        kind: ConnectFailureKind,
        message: String,
    },
}

/// Why a connect, handshake or media subscription failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectFailureKind {
    /// No answer, or the handshake did not finish in time.
    Timeout,
    /// The host does not accept this receiver's certificate (never paired, or removed before
    /// this connection): TLS alert from the host, or close `paired-client-certificate-required`.
    NotPaired,
    /// The host removed this receiver from its trusted list (`receiver-trust-revoked`).
    TrustRevoked,
    /// The host certificate does not match the pinned fingerprint.
    HostIdentityChanged,
    /// No common ALPN / QUIC version, or a control-protocol violation.
    ProtocolMismatch,
    /// The host had no current stream grant for this receiver (`no-activity`, or a rejected
    /// subscription that names no negotiated session).
    SessionExpired,
    /// The host rejected the media subscription for another reason.
    SubscriptionRejected,
    /// The host stopped or ended the session (`host-exit`, `session-end`).
    HostStopped,
    /// A newer session of the same receiver replaced this one (`host-disconnected`).
    Replaced,
    /// The host reported an internal error (`host-error`).
    HostError,
    /// The path was reset or lost after the handshake.
    NetworkLost,
}

/// Close reasons a Lunet host puts in its QUIC `CONNECTION_CLOSE` (application close),
/// together with the close codes of the direct transport. Parsed from the reason bytes; an
/// unknown reason is `None` so callers keep their own fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostCloseReason {
    /// `paired-client-certificate-required` (code 4).
    PairedClientCertificateRequired,
    /// `pairing-unavailable` (code 4).
    PairingUnavailable,
    /// `unsupported-protocol` (code 2).
    UnsupportedProtocol,
    /// `subscription-expected` (code 2).
    SubscriptionExpected,
    /// `invalid-receiver-control` (code 2).
    InvalidReceiverControl,
    /// `invalid-input-datagram` (code 2).
    InvalidInputDatagram,
    /// `subscription-rejected` (code 5).
    SubscriptionRejected,
    /// `receiver-trust-revoked` (lunet-host).
    ReceiverTrustRevoked,
    /// `no-activity` (lunet-host).
    NoActivity,
    /// `host-disconnected` (lunet-host: a newer session replaced this one).
    HostDisconnected,
    /// `host-exit` (lunet-host).
    HostExit,
    /// `host-error` (lunet-host).
    HostError,
    /// `session-end` (lunet-host).
    SessionEnd,
}

impl HostCloseReason {
    const ALL: [(&'static str, Self); 13] = [
        (
            "paired-client-certificate-required",
            Self::PairedClientCertificateRequired,
        ),
        ("pairing-unavailable", Self::PairingUnavailable),
        ("unsupported-protocol", Self::UnsupportedProtocol),
        ("subscription-expected", Self::SubscriptionExpected),
        ("invalid-receiver-control", Self::InvalidReceiverControl),
        ("invalid-input-datagram", Self::InvalidInputDatagram),
        ("subscription-rejected", Self::SubscriptionRejected),
        ("receiver-trust-revoked", Self::ReceiverTrustRevoked),
        ("no-activity", Self::NoActivity),
        ("host-disconnected", Self::HostDisconnected),
        ("host-exit", Self::HostExit),
        ("host-error", Self::HostError),
        ("session-end", Self::SessionEnd),
    ];

    /// The exact reason bytes of a host close; `None` for anything else.
    pub fn from_wire(reason: &[u8]) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(text, _)| text.as_bytes() == reason)
            .map(|&(_, reason)| reason)
    }

    pub fn as_wire(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, reason)| *reason == self)
            .map(|&(text, _)| text)
            .expect("every reason is listed")
    }

    /// What this close means for a receiver.
    pub fn failure_kind(self) -> ConnectFailureKind {
        match self {
            Self::PairedClientCertificateRequired | Self::PairingUnavailable => {
                ConnectFailureKind::NotPaired
            }
            Self::UnsupportedProtocol
            | Self::SubscriptionExpected
            | Self::InvalidReceiverControl
            | Self::InvalidInputDatagram => ConnectFailureKind::ProtocolMismatch,
            Self::SubscriptionRejected => ConnectFailureKind::SubscriptionRejected,
            Self::ReceiverTrustRevoked => ConnectFailureKind::TrustRevoked,
            Self::NoActivity => ConnectFailureKind::SessionExpired,
            Self::HostDisconnected => ConnectFailureKind::Replaced,
            Self::HostExit | Self::SessionEnd => ConnectFailureKind::HostStopped,
            Self::HostError => ConnectFailureKind::HostError,
        }
    }
}

/// Rejection reasons a Lunet host puts in `SubscribeResult(Err(reason))`. The reason is free
/// text on the wire (version 1 and 2), so these are the exact texts `lunet-host`'s
/// authorizer sends; any other text is a generic rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubscriptionRejection {
    /// The host has no current stream grant for this identity.
    NoNegotiatedSession,
    /// The subscriber id does not match the paired device identity.
    DeviceMismatch,
    /// The subscription's first codec is not one the host encodes.
    UnsupportedCodec,
}

impl SubscriptionRejection {
    const ALL: [(&'static str, Self); 3] = [
        (
            "no active session was negotiated for this identity",
            Self::NoNegotiatedSession,
        ),
        (
            "subscription does not match the paired device identity",
            Self::DeviceMismatch,
        ),
        ("this host only streams H.264", Self::UnsupportedCodec),
    ];

    pub fn from_reason(reason: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(text, _)| *text == reason)
            .map(|&(_, rejection)| rejection)
    }

    pub fn reason(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, rejection)| *rejection == self)
            .map(|&(text, _)| text)
            .expect("every rejection is listed")
    }

    pub fn failure_kind(self) -> ConnectFailureKind {
        match self {
            Self::NoNegotiatedSession => ConnectFailureKind::SessionExpired,
            Self::DeviceMismatch => ConnectFailureKind::NotPaired,
            Self::UnsupportedCodec => ConnectFailureKind::ProtocolMismatch,
        }
    }
}

impl TransportError {
    /// The typed connect failure, if the transport recognised one.
    pub fn connect_failure(&self) -> Option<ConnectFailureKind> {
        match self {
            Self::Connect { kind, .. } => Some(*kind),
            Self::Timeout => Some(ConnectFailureKind::Timeout),
            _ => None,
        }
    }
}

impl From<SofaProtocolError> for TransportError {
    fn from(error: SofaProtocolError) -> Self {
        match error {
            SofaProtocolError::HeaderTooShort { .. } => Self::MalformedDatagram,
            SofaProtocolError::UnknownChannel(_) => Self::Protocol,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_close_reasons_round_trip_and_unknown_text_is_none() {
        for (text, reason) in HostCloseReason::ALL {
            assert_eq!(HostCloseReason::from_wire(text.as_bytes()), Some(reason));
            assert_eq!(reason.as_wire(), text);
        }
        assert_eq!(HostCloseReason::from_wire(b"host-exit "), None);
        assert_eq!(HostCloseReason::from_wire(b"something-new"), None);
        assert_eq!(
            HostCloseReason::ReceiverTrustRevoked.failure_kind(),
            ConnectFailureKind::TrustRevoked
        );
        for (text, rejection) in SubscriptionRejection::ALL {
            assert_eq!(SubscriptionRejection::from_reason(text), Some(rejection));
            assert_eq!(rejection.reason(), text);
        }
    }

    #[test]
    fn typed_connect_errors_keep_the_legacy_text() {
        let legacy = TransportError::Quic("timed out".to_owned());
        let typed = TransportError::Connect {
            kind: ConnectFailureKind::Timeout,
            message: legacy.to_string(),
        };
        assert_eq!(typed.to_string(), "QUIC transport error: timed out");
        assert_eq!(typed.connect_failure(), Some(ConnectFailureKind::Timeout));
        assert_eq!(
            TransportError::Timeout.connect_failure(),
            Some(ConnectFailureKind::Timeout)
        );
        assert_eq!(legacy.connect_failure(), None);
    }
}
