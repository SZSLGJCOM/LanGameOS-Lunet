//! Phone-side classification of streaming failures into stable codes for the failure text
//! table (`StreamFailureText.kt`).
//!
//! Sources, in order:
//!
//! * Typed transport errors: `TransportError::Connect { kind, .. }` (and `Timeout`) carry a
//!   `ConnectFailureKind` the transport derived from typed QUIC / TLS errors and the host's
//!   close code and reason; a session close outcome carries the reason bytes, parsed with
//!   `HostCloseReason::from_wire`.
//! * Host startup failures: a host that failed to start is not listening, so the connect times
//!   out; a new host in its failed tray phase answers a LAN status probe with its
//!   `HostErrorCode` ([`StreamFailure::HostStartup`], see `android_session.rs`).
//! * Legacy fallback only: hosts and transports from before the typed errors produce plain
//!   `TransportError::Quic` / `Media` text. [`legacy_text`] recognises those by stable tokens
//!   (the host's close reasons, quinn 0.11 / rustls 0.23 wording). An unknown text falls back
//!   to [`StreamFailure::Unknown`] rather than guessing.

use lunet_stream_transport::{
    ConnectFailureKind, HostCloseReason, SofaLinkCloseOutcome, TransportError,
};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamFailure {
    /// No answer from the host within the connect deadline (host off, asleep, not started,
    /// another network, firewall, or the host failed at startup).
    Timeout,
    /// The host does not accept this phone's certificate: never paired, or the pairing was
    /// removed before this connection.
    NotPaired,
    /// The host removed this phone from its trusted list while the session ran.
    TrustRevoked,
    /// The pinned host certificate no longer matches (host identity was reset or replaced).
    HostIdentityChanged,
    /// Protocol or codec negotiation failed (no common ALPN / version, malformed control).
    ProtocolMismatch,
    /// The host had no current stream grant for this phone (`no-activity`), or rejected the
    /// subscription for that reason.
    SessionExpired,
    /// The host rejected the media subscription for another reason.
    SubscriptionRejected,
    /// The host stopped or ended the session (`host-exit`, `session-end`).
    HostStopped,
    /// The same phone started a newer session that replaced this one (`host-disconnected`).
    Replaced,
    /// The host reported an internal error for this session (`host-error`).
    HostError,
    /// The network path was lost after the session started (idle timeout, reset).
    NetworkLost,
    /// The input channel could not be attached.
    InputFailed,
    /// The connect timed out and the host answered the LAN status probe that its startup
    /// failed with this `HostErrorCode` id (one of [`HOST_STARTUP_CODES`]).
    HostStartup(&'static str),
    Unknown,
}

/// `HostErrorCode` ids a failed host can report (the host codes of the failure text table).
pub(crate) const HOST_STARTUP_CODES: [&str; 12] = [
    "port-in-use",
    "port-unavailable",
    "state-locked",
    "state-directory-unavailable",
    "identity-unreadable",
    "trust-state-unreadable",
    "capture-unavailable",
    "input-log-unavailable",
    "encoder-fallback",
    "gamepad-driver-missing",
    "startup-failed",
    "gamepad-unavailable",
];

/// The failure for a host status reply's error code; an id this build does not know reads
/// as the generic `startup-failed`.
pub(crate) fn host_startup(code: &str) -> StreamFailure {
    StreamFailure::HostStartup(
        HOST_STARTUP_CODES
            .iter()
            .find(|known| **known == code)
            .copied()
            .unwrap_or("startup-failed"),
    )
}

impl StreamFailure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::NotPaired => "not-paired",
            Self::TrustRevoked => "trust-revoked",
            Self::HostIdentityChanged => "host-identity-changed",
            Self::ProtocolMismatch => "protocol-mismatch",
            Self::SessionExpired => "session-expired",
            Self::SubscriptionRejected => "subscription-rejected",
            Self::HostStopped => "host-stopped",
            Self::Replaced => "replaced",
            Self::HostError => "host-error",
            Self::NetworkLost => "network-lost",
            Self::InputFailed => "input-failed",
            Self::HostStartup(code) => code,
            Self::Unknown => "unknown",
        }
    }

    /// Only these two codes may enter a later reconnect wait. Identity, trust, protocol
    /// and every other classified failure stay terminal.
    pub fn retryable(self) -> bool {
        matches!(self, Self::Timeout | Self::NetworkLost)
    }
}

fn from_kind(kind: ConnectFailureKind) -> StreamFailure {
    match kind {
        ConnectFailureKind::Timeout => StreamFailure::Timeout,
        ConnectFailureKind::NotPaired => StreamFailure::NotPaired,
        ConnectFailureKind::TrustRevoked => StreamFailure::TrustRevoked,
        ConnectFailureKind::HostIdentityChanged => StreamFailure::HostIdentityChanged,
        ConnectFailureKind::ProtocolMismatch => StreamFailure::ProtocolMismatch,
        ConnectFailureKind::SessionExpired => StreamFailure::SessionExpired,
        ConnectFailureKind::SubscriptionRejected => StreamFailure::SubscriptionRejected,
        ConnectFailureKind::HostStopped => StreamFailure::HostStopped,
        ConnectFailureKind::Replaced => StreamFailure::Replaced,
        ConnectFailureKind::HostError => StreamFailure::HostError,
        ConnectFailureKind::NetworkLost => StreamFailure::NetworkLost,
    }
}

/// Legacy fallback: an untyped error text from an older host or transport.
fn legacy_text(text: &str) -> Option<StreamFailure> {
    classify_reason(text).or_else(|| classify_handshake(text))
}

/// Legacy fallback: host close reasons (`lunet-host` and the direct transport host) inside
/// a stringified quinn error. Order matters: specific reasons first.
fn classify_reason(text: &str) -> Option<StreamFailure> {
    const TABLE: &[(&str, StreamFailure)] = &[
        ("receiver-trust-revoked", StreamFailure::TrustRevoked),
        (
            "paired-client-certificate-required",
            StreamFailure::NotPaired,
        ),
        ("no-activity", StreamFailure::SessionExpired),
        (
            "no active session was negotiated",
            StreamFailure::SessionExpired,
        ),
        (
            "subscription does not match the paired device",
            StreamFailure::NotPaired,
        ),
        ("unsupported-protocol", StreamFailure::ProtocolMismatch),
        ("invalid-host-control", StreamFailure::ProtocolMismatch),
        ("invalid-receiver-control", StreamFailure::ProtocolMismatch),
        ("subscription-expected", StreamFailure::ProtocolMismatch),
        ("only streams h.264", StreamFailure::ProtocolMismatch),
        ("host-disconnected", StreamFailure::Replaced),
        ("host-error", StreamFailure::HostError),
        ("host-exit", StreamFailure::HostStopped),
        ("session-end", StreamFailure::HostStopped),
        ("subscription-rejected", StreamFailure::SubscriptionRejected),
        (
            "host rejected media subscription",
            StreamFailure::SubscriptionRejected,
        ),
    ];
    let lower = text.to_ascii_lowercase();
    TABLE
        .iter()
        .find(|(token, _)| lower.contains(token))
        .map(|&(_, failure)| failure)
}

/// Legacy fallback: TLS / QUIC handshake wording (quinn-proto 0.11, rustls 0.23).
fn classify_handshake(text: &str) -> Option<StreamFailure> {
    let lower = text.to_ascii_lowercase();
    // Our own verifier rejected the host certificate (pin mismatch): a local error, so the
    // text has no "by peer" prefix.
    if lower.contains("invalid peer certificate") && !lower.contains("by peer") {
        return Some(StreamFailure::HostIdentityChanged);
    }
    // TLS alert 120 no_application_protocol, or no common QUIC version.
    if lower.contains("error 120")
        || lower.contains("no_application_protocol")
        || lower.contains("no application protocol")
        || lower.contains("doesn't implement any supported version")
    {
        return Some(StreamFailure::ProtocolMismatch);
    }
    // The host's client-certificate allowlist rejected us: alert 49 access_denied, or
    // 42 bad_certificate, sent by the peer.
    if lower.contains("by peer") && (lower.contains("error 49") || lower.contains("error 42")) {
        return Some(StreamFailure::NotPaired);
    }
    if lower.contains("timed out") {
        return Some(StreamFailure::Timeout);
    }
    None
}

/// A failed connect or subscribe (`LunetNearbyReceiver::connect`).
pub(crate) fn classify_connect_error(error: &TransportError) -> StreamFailure {
    if let Some(kind) = error.connect_failure() {
        return from_kind(kind);
    }
    match error {
        TransportError::Protocol | TransportError::MalformedDatagram => {
            StreamFailure::ProtocolMismatch
        }
        TransportError::Input(_) | TransportError::InputNotPermitted => StreamFailure::InputFailed,
        other => legacy_text(&other.to_string()).unwrap_or(StreamFailure::Unknown),
    }
}

/// An ended session. `None` when this phone closed it (user stop, path recovery).
pub(crate) fn classify_close(outcome: &SofaLinkCloseOutcome) -> Option<StreamFailure> {
    match outcome {
        SofaLinkCloseOutcome::LocallyClosed | SofaLinkCloseOutcome::DirectPathRecoveryRequested => {
            None
        }
        SofaLinkCloseOutcome::PeerApplicationClosed { reason, .. } => Some(
            HostCloseReason::from_wire(reason)
                .map(|reason| from_kind(reason.failure_kind()))
                .or_else(|| classify_reason(&String::from_utf8_lossy(reason)))
                .unwrap_or(StreamFailure::Unknown),
        ),
        SofaLinkCloseOutcome::TimedOut | SofaLinkCloseOutcome::Reset => {
            Some(StreamFailure::NetworkLost)
        }
        SofaLinkCloseOutcome::TransportFailure(text) => {
            Some(legacy_text(text).unwrap_or(StreamFailure::NetworkLost))
        }
    }
}

/// Caller-supplied attempt and time limits for one reconnect decision sequence.
/// There are no product defaults: both caps are required arguments.
///
/// [`ReconnectBudget::begin_attempt`] is the only call that increments the
/// attempt counter and represents one real connect start. Polling
/// [`ReconnectPoll::Wait`], [`ReconnectPoll::Ready`], [`ReconnectPoll::Idle`],
/// or [`ReconnectPoll::InFlight`] never consumes an attempt and never
/// terminates a budget that can still begin.
/// [`BeginAttempt::Proceed`] means the caller may start that connect;
/// it is not a successful session and does not mean transports or JNI state
/// have been released. [`BeginAttempt::InFlight`] is not a second start permit.
/// [`ReconnectPoll::NotApplicable`] means `after_failure` was called with no
/// in-flight attempt: the budget is unchanged (no fake exhaustion, no
/// reschedule).
pub(crate) struct ReconnectBudget {
    max_attempts: u32,
    start: Instant,
    max_duration: Duration,
    used: u32,
    in_flight: bool,
    ready_at: Option<Instant>,
    terminal: Option<ReconnectStop>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReconnectStop {
    Cancelled,
    NotRetryable(StreamFailure),
    AttemptsExhausted,
    TimeExhausted,
    ScheduleOverflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BeginAttempt {
    Proceed,
    /// A previous [`BeginAttempt::Proceed`] already authorized the in-flight
    /// attempt. This call is not a second start permit and does not consume
    /// another attempt.
    InFlight,
    /// A wait is still scheduled; this call did not start a new attempt.
    TooEarly { ready_at: Instant },
    Stop(ReconnectStop),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReconnectPoll {
    Wait { ready_at: Instant },
    Ready,
    /// No attempt has started and a first [`BeginAttempt::Proceed`] is still
    /// possible. This is not a start permit, does not consume an attempt, and
    /// does not terminate the budget.
    Idle,
    /// An attempt is already in flight and no wait is scheduled. This is not a
    /// start permit and does not consume an attempt.
    InFlight,
    /// `after_failure` was called when no attempt is in flight. Not a stop:
    /// the current schedule and attempt count are left unchanged.
    NotApplicable,
    Stop(ReconnectStop),
}

impl ReconnectBudget {
    pub(crate) fn new(start: Instant, max_attempts: u32, max_duration: Duration) -> Self {
        Self {
            max_attempts,
            start,
            max_duration,
            used: 0,
            in_flight: false,
            ready_at: None,
            terminal: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn attempts_used(&self) -> u32 {
        self.used
    }

    fn terminate(&mut self, stop: ReconnectStop) -> ReconnectStop {
        self.in_flight = false;
        self.ready_at = None;
        self.terminal = Some(stop);
        stop
    }

    fn cancel_if(&mut self, cancelled: bool) -> Option<ReconnectStop> {
        if let Some(stop) = self.terminal {
            return Some(stop);
        }
        if cancelled {
            Some(self.terminate(ReconnectStop::Cancelled))
        } else {
            None
        }
    }

    fn deadline(&self) -> Result<Instant, ReconnectStop> {
        self.start
            .checked_add(self.max_duration)
            .ok_or(ReconnectStop::ScheduleOverflow)
    }

    fn time_exhausted(&self, now: Instant) -> Result<bool, ReconnectStop> {
        Ok(now >= self.deadline()?)
    }

    /// Unique consumption point for a real connect start. A repeated call while
    /// that attempt is still in flight returns [`BeginAttempt::InFlight`]: it
    /// does not authorize a second start and does not increment again.
    pub(crate) fn begin_attempt(&mut self, now: Instant, cancelled: bool) -> BeginAttempt {
        if let Some(stop) = self.cancel_if(cancelled) {
            return BeginAttempt::Stop(stop);
        }
        match self.time_exhausted(now) {
            Ok(true) => return BeginAttempt::Stop(self.terminate(ReconnectStop::TimeExhausted)),
            Err(stop) => return BeginAttempt::Stop(self.terminate(stop)),
            Ok(false) => {}
        }
        if let Some(ready_at) = self.ready_at
            && now < ready_at
        {
            return BeginAttempt::TooEarly { ready_at };
        }
        if self.in_flight {
            return BeginAttempt::InFlight;
        }
        if self.used >= self.max_attempts {
            return BeginAttempt::Stop(self.terminate(ReconnectStop::AttemptsExhausted));
        }
        self.used += 1;
        self.in_flight = true;
        self.ready_at = None;
        BeginAttempt::Proceed
    }

    /// Classify a finished attempt. Never increments [`Self::attempts_used`].
    /// If no attempt is in flight, this does not invent one, does not report
    /// [`ReconnectStop::AttemptsExhausted`], and does not change a scheduled
    /// wait: it returns [`ReconnectPoll::NotApplicable`].
    pub(crate) fn after_failure(
        &mut self,
        failure: StreamFailure,
        delay: Duration,
        now: Instant,
        cancelled: bool,
    ) -> ReconnectPoll {
        if let Some(stop) = self.cancel_if(cancelled) {
            return ReconnectPoll::Stop(stop);
        }
        if !self.in_flight {
            // Observation only: do not invent an attempt, do not fake
            // AttemptsExhausted, and do not move a scheduled ready_at.
            return ReconnectPoll::NotApplicable;
        }
        self.in_flight = false;
        if !failure.retryable() {
            return ReconnectPoll::Stop(self.terminate(ReconnectStop::NotRetryable(failure)));
        }
        if self.used >= self.max_attempts {
            return ReconnectPoll::Stop(self.terminate(ReconnectStop::AttemptsExhausted));
        }
        let deadline = match self.deadline() {
            Ok(deadline) => deadline,
            Err(stop) => return ReconnectPoll::Stop(self.terminate(stop)),
        };
        if now >= deadline {
            return ReconnectPoll::Stop(self.terminate(ReconnectStop::TimeExhausted));
        }
        let Some(ready_at) = now.checked_add(delay) else {
            return ReconnectPoll::Stop(self.terminate(ReconnectStop::ScheduleOverflow));
        };
        if ready_at >= deadline {
            return ReconnectPoll::Stop(self.terminate(ReconnectStop::TimeExhausted));
        }
        self.ready_at = Some(ready_at);
        if now >= ready_at {
            ReconnectPoll::Ready
        } else {
            ReconnectPoll::Wait { ready_at }
        }
    }

    /// Observe current wait / idle / in-flight state. Never increments
    /// [`Self::attempts_used`]. At or past the budget deadline this terminates
    /// with a sticky [`ReconnectStop::TimeExhausted`]. A genuine exhausted or
    /// cancelled budget stays stopped: later poll, begin, or time advancement
    /// cannot resurrect it. Cancel is checked before other new stop reasons.
    /// An unused budget that can still begin returns [`ReconnectPoll::Idle`]
    /// and is not terminated.
    pub(crate) fn poll(&mut self, now: Instant, cancelled: bool) -> ReconnectPoll {
        if let Some(stop) = self.cancel_if(cancelled) {
            return ReconnectPoll::Stop(stop);
        }
        match self.time_exhausted(now) {
            Ok(true) => return ReconnectPoll::Stop(self.terminate(ReconnectStop::TimeExhausted)),
            Err(stop) => return ReconnectPoll::Stop(self.terminate(stop)),
            Ok(false) => {}
        }
        let Some(ready_at) = self.ready_at else {
            if self.in_flight {
                // A connect is already authorized; poll is not a stop and not Ready.
                return ReconnectPoll::InFlight;
            }
            if self.used >= self.max_attempts {
                return ReconnectPoll::Stop(self.terminate(ReconnectStop::AttemptsExhausted));
            }
            return ReconnectPoll::Idle;
        };
        if now >= ready_at {
            ReconnectPoll::Ready
        } else {
            ReconnectPoll::Wait { ready_at }
        }
    }
}

#[cfg(test)]
#[path = "stream_failure_tests.rs"]
mod tests;
