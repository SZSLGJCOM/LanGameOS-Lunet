use super::*;

fn quic(text: &str) -> TransportError {
    TransportError::Quic(text.to_owned())
}

#[test]
fn connect_timeouts_are_timeout() {
    assert_eq!(
        classify_connect_error(&TransportError::Timeout),
        StreamFailure::Timeout
    );
    assert_eq!(
        classify_connect_error(&quic("timed out")),
        StreamFailure::Timeout
    );
    assert_eq!(
        classify_connect_error(&TransportError::Media(
            "Lunet Nearby connection timed out".to_owned()
        )),
        StreamFailure::Timeout
    );
}

#[test]
fn host_rejecting_our_certificate_is_not_paired() {
    // Host allowlist rejection: rustls ApplicationVerificationFailure -> alert 49, peer-sent.
    assert_eq!(
        classify_connect_error(&quic(
            "aborted by peer: the cryptographic handshake failed: error 49"
        )),
        StreamFailure::NotPaired
    );
    assert_eq!(
        classify_connect_error(&quic(
            "closed by peer: paired-client-certificate-required (code 4)"
        )),
        StreamFailure::NotPaired
    );
}

#[test]
fn our_pin_rejecting_the_host_is_host_identity_changed() {
    assert_eq!(
        classify_connect_error(&quic(
            "the cryptographic handshake failed: error 49: invalid peer certificate: ApplicationVerificationFailure"
        )),
        StreamFailure::HostIdentityChanged
    );
}

#[test]
fn alpn_and_version_mismatch_are_protocol_mismatch() {
    for text in [
        "the cryptographic handshake failed: error 120: peer doesn't support any known protocol",
        "aborted by peer: the cryptographic handshake failed: error 120",
        "peer doesn't implement any supported version",
        "closed by peer: unsupported-protocol (code 2)",
    ] {
        assert_eq!(
            classify_connect_error(&quic(text)),
            StreamFailure::ProtocolMismatch,
            "{text}"
        );
    }
    assert_eq!(
        classify_connect_error(&TransportError::Protocol),
        StreamFailure::ProtocolMismatch
    );
    assert_eq!(
        classify_connect_error(&TransportError::Media(
            "host rejected media subscription: this host only streams H.264".to_owned()
        )),
        StreamFailure::ProtocolMismatch
    );
}

#[test]
fn subscription_rejections_keep_their_reason() {
    assert_eq!(
        classify_connect_error(&TransportError::Media(
            "host rejected media subscription: no active session was negotiated for this identity"
                .to_owned()
        )),
        StreamFailure::SessionExpired
    );
    assert_eq!(
        classify_connect_error(&TransportError::Media(
            "host rejected media subscription: something new".to_owned()
        )),
        StreamFailure::SubscriptionRejected
    );
    assert_eq!(
        classify_connect_error(&quic("something nobody has seen")),
        StreamFailure::Unknown
    );
}

#[test]
fn host_close_reasons_map_to_codes() {
    let closed = |reason: &[u8]| {
        classify_close(&SofaLinkCloseOutcome::PeerApplicationClosed {
            error_code: 0,
            reason: reason.to_vec(),
        })
    };
    assert_eq!(
        closed(b"receiver-trust-revoked"),
        Some(StreamFailure::TrustRevoked)
    );
    assert_eq!(closed(b"no-activity"), Some(StreamFailure::SessionExpired));
    assert_eq!(closed(b"host-disconnected"), Some(StreamFailure::Replaced));
    assert_eq!(closed(b"host-exit"), Some(StreamFailure::HostStopped));
    assert_eq!(closed(b"session-end"), Some(StreamFailure::HostStopped));
    assert_eq!(closed(b"host-error"), Some(StreamFailure::HostError));
    assert_eq!(closed(b"?"), Some(StreamFailure::Unknown));
    assert_eq!(classify_close(&SofaLinkCloseOutcome::LocallyClosed), None);
    assert_eq!(
        classify_close(&SofaLinkCloseOutcome::DirectPathRecoveryRequested),
        None
    );
    assert_eq!(
        classify_close(&SofaLinkCloseOutcome::TimedOut),
        Some(StreamFailure::NetworkLost)
    );
    assert_eq!(
        classify_close(&SofaLinkCloseOutcome::Reset),
        Some(StreamFailure::NetworkLost)
    );
}

#[test]
fn trust_revoked_during_subscribe_is_still_trust_revoked() {
    assert_eq!(
        classify_connect_error(&quic("closed by peer: receiver-trust-revoked (code 0)")),
        StreamFailure::TrustRevoked
    );
}

#[test]
fn codes_are_unique_kebab_case() {
    use StreamFailure::*;
    let all = [
        Timeout,
        NotPaired,
        TrustRevoked,
        HostIdentityChanged,
        ProtocolMismatch,
        SessionExpired,
        SubscriptionRejected,
        HostStopped,
        Replaced,
        HostError,
        NetworkLost,
        InputFailed,
        Unknown,
    ];
    for code in HOST_STARTUP_CODES {
        assert!(!all.iter().any(|failure| failure.code() == code), "{code}");
    }
    let codes: std::collections::BTreeSet<_> = all.iter().map(|failure| failure.code()).collect();
    assert_eq!(codes.len(), all.len());
    assert!(
        codes
            .iter()
            .all(|code| code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
    );
}

fn typed(kind: ConnectFailureKind, message: &str) -> TransportError {
    TransportError::Connect {
        kind,
        message: message.to_owned(),
    }
}

#[test]
fn typed_connect_errors_win_over_their_text() {
    use ConnectFailureKind as K;
    for (kind, expected) in [
        (K::Timeout, StreamFailure::Timeout),
        (K::NotPaired, StreamFailure::NotPaired),
        (K::TrustRevoked, StreamFailure::TrustRevoked),
        (K::HostIdentityChanged, StreamFailure::HostIdentityChanged),
        (K::ProtocolMismatch, StreamFailure::ProtocolMismatch),
        (K::SessionExpired, StreamFailure::SessionExpired),
        (K::SubscriptionRejected, StreamFailure::SubscriptionRejected),
        (K::HostStopped, StreamFailure::HostStopped),
        (K::Replaced, StreamFailure::Replaced),
        (K::HostError, StreamFailure::HostError),
        (K::NetworkLost, StreamFailure::NetworkLost),
    ] {
        // The text says something else entirely: only the kind counts.
        assert_eq!(
            classify_connect_error(&typed(kind, "QUIC transport error: host-exit timed out")),
            expected,
            "{kind:?}"
        );
    }
    assert_eq!(
        classify_connect_error(&typed(
            K::Timeout,
            "media transport error: Lunet Nearby connection timed out"
        ))
        .code(),
        "timeout"
    );
}

#[test]
fn host_startup_codes_come_from_the_status_reply() {
    assert_eq!(host_startup("port-in-use").code(), "port-in-use");
    assert_eq!(
        host_startup("capture-unavailable").code(),
        "capture-unavailable"
    );
    assert_eq!(host_startup("something-newer").code(), "startup-failed");
    assert_eq!(HOST_STARTUP_CODES.len(), 12);
}

#[test]
fn unknown_close_reason_bytes_still_use_the_legacy_tokens() {
    let closed = |reason: &[u8]| {
        classify_close(&SofaLinkCloseOutcome::PeerApplicationClosed {
            error_code: 0,
            reason: reason.to_vec(),
        })
    };
    // Exact reasons are typed; a decorated legacy reason still maps through the fallback.
    assert_eq!(closed(b"host-exit"), Some(StreamFailure::HostStopped));
    assert_eq!(closed(b"old: host-exit"), Some(StreamFailure::HostStopped));
}

use std::time::{Duration, Instant};

fn plan(start: Instant, max_attempts: u32, max_duration: Duration) -> ReconnectBudget {
    ReconnectBudget::new(start, max_attempts, max_duration)
}

fn non_retryable_failures() -> [StreamFailure; 12] {
    [
        StreamFailure::NotPaired,
        StreamFailure::TrustRevoked,
        StreamFailure::HostIdentityChanged,
        StreamFailure::ProtocolMismatch,
        StreamFailure::SessionExpired,
        StreamFailure::SubscriptionRejected,
        StreamFailure::HostStopped,
        StreamFailure::Replaced,
        StreamFailure::HostError,
        StreamFailure::InputFailed,
        StreamFailure::HostStartup("port-in-use"),
        StreamFailure::Unknown,
    ]
}

#[test]
fn only_timeout_and_network_lost_are_retryable() {
    assert!(StreamFailure::Timeout.retryable());
    assert!(StreamFailure::NetworkLost.retryable());
    for failure in non_retryable_failures() {
        assert!(!failure.retryable(), "{}", failure.code());
    }
}

#[test]
fn non_retryable_failures_stop_without_consuming_another_attempt() {
    let start = Instant::now();
    for failure in non_retryable_failures() {
        let mut budget = plan(start, 3, Duration::from_secs(30));
        assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
        assert_eq!(budget.attempts_used(), 1);
        assert_eq!(
            budget.after_failure(failure, Duration::from_millis(200), start, false),
            ReconnectPoll::Stop(ReconnectStop::NotRetryable(failure)),
            "{}",
            failure.code()
        );
        assert_eq!(budget.attempts_used(), 1);
        assert_eq!(
            budget.begin_attempt(start, false),
            BeginAttempt::Stop(ReconnectStop::NotRetryable(failure))
        );
        assert_eq!(budget.attempts_used(), 1);
    }
}

#[test]
fn zero_attempts_cannot_begin() {
    let start = Instant::now();
    let mut budget = plan(start, 0, Duration::from_secs(30));
    assert_eq!(
        budget.begin_attempt(start, false),
        BeginAttempt::Stop(ReconnectStop::AttemptsExhausted)
    );
    assert_eq!(budget.attempts_used(), 0);
}

#[test]
fn zero_duration_cannot_begin_even_with_attempts_left() {
    let start = Instant::now();
    let mut budget = plan(start, 3, Duration::ZERO);
    assert_eq!(
        budget.begin_attempt(start, false),
        BeginAttempt::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(budget.attempts_used(), 0);
}

#[test]
fn last_attempt_failure_is_exhausted() {
    let start = Instant::now();
    let mut budget = plan(start, 1, Duration::from_secs(30));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, Duration::from_millis(200), start, false),
        ReconnectPoll::Stop(ReconnectStop::AttemptsExhausted)
    );
    assert_eq!(budget.attempts_used(), 1);
    let later = start + Duration::from_secs(1);
    assert_eq!(
        budget.poll(later, false),
        ReconnectPoll::Stop(ReconnectStop::AttemptsExhausted)
    );
    assert_eq!(
        budget.begin_attempt(later, false),
        BeginAttempt::Stop(ReconnectStop::AttemptsExhausted)
    );
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, Duration::from_millis(200), later, false),
        ReconnectPoll::Stop(ReconnectStop::AttemptsExhausted)
    );
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn wait_is_before_ready_at_equal_after() {
    let start = Instant::now();
    let delay = Duration::from_millis(200);
    let ready_at = start.checked_add(delay).unwrap();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(StreamFailure::NetworkLost, delay, start, false),
        ReconnectPoll::Wait { ready_at }
    );
    assert_eq!(
        budget.poll(start + Duration::from_millis(199), false),
        ReconnectPoll::Wait { ready_at }
    );
    assert_eq!(
        budget.begin_attempt(start + Duration::from_millis(199), false),
        BeginAttempt::TooEarly { ready_at }
    );
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(budget.poll(ready_at, false), ReconnectPoll::Ready);
    assert_eq!(
        budget.poll(ready_at + Duration::from_millis(1), false),
        ReconnectPoll::Ready
    );
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn repeated_poll_and_wait_queries_do_not_consume_attempts() {
    let start = Instant::now();
    let delay = Duration::from_millis(50);
    let ready_at = start.checked_add(delay).unwrap();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, delay, start, false),
        ReconnectPoll::Wait { ready_at }
    );
    for _ in 0..3 {
        assert_eq!(
            budget.poll(start + Duration::from_millis(10), false),
            ReconnectPoll::Wait { ready_at }
        );
        assert_eq!(budget.attempts_used(), 1);
    }
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, delay, start, false),
        ReconnectPoll::NotApplicable
    );
    assert_eq!(
        budget.poll(start + Duration::from_millis(10), false),
        ReconnectPoll::Wait { ready_at }
    );
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn begin_attempt_is_the_only_consume_point() {
    let start = Instant::now();
    let delay = Duration::from_millis(10);
    let ready_at = start.checked_add(delay).unwrap();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(budget.attempts_used(), 0);
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(
        budget.begin_attempt(start, false),
        BeginAttempt::InFlight
    );
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, delay, start, false),
        ReconnectPoll::Wait { ready_at }
    );
    assert_eq!(budget.poll(ready_at, false), ReconnectPoll::Ready);
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(budget.begin_attempt(ready_at, false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 2);
}

#[test]
fn after_failure_without_begin_does_not_invent_an_attempt() {
    let start = Instant::now();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, Duration::from_millis(200), start, false),
        ReconnectPoll::NotApplicable
    );
    assert_eq!(budget.attempts_used(), 0);
    let later = start + Duration::from_secs(1);
    assert_eq!(budget.poll(later, false), ReconnectPoll::Idle);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, Duration::from_millis(200), later, false),
        ReconnectPoll::NotApplicable
    );
    assert_eq!(budget.attempts_used(), 0);
    assert_eq!(budget.begin_attempt(later, false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn cancel_during_wait_is_terminal_and_cannot_resurrect() {
    let start = Instant::now();
    let delay = Duration::from_millis(200);
    let ready_at = start.checked_add(delay).unwrap();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, delay, start, false),
        ReconnectPoll::Wait { ready_at }
    );
    assert_eq!(
        budget.poll(start + Duration::from_millis(20), true),
        ReconnectPoll::Stop(ReconnectStop::Cancelled)
    );
    assert_eq!(budget.attempts_used(), 1);
    for now in [start, ready_at, ready_at + Duration::from_secs(1)] {
        assert_eq!(
            budget.poll(now, false),
            ReconnectPoll::Stop(ReconnectStop::Cancelled)
        );
        assert_eq!(
            budget.begin_attempt(now, false),
            BeginAttempt::Stop(ReconnectStop::Cancelled)
        );
        assert_eq!(
            budget.after_failure(StreamFailure::Timeout, delay, now, false),
            ReconnectPoll::Stop(ReconnectStop::Cancelled)
        );
    }
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn cancel_before_first_attempt_cannot_resurrect() {
    let start = Instant::now();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(
        budget.begin_attempt(start, true),
        BeginAttempt::Stop(ReconnectStop::Cancelled)
    );
    assert_eq!(budget.attempts_used(), 0);
    assert_eq!(
        budget.begin_attempt(start, false),
        BeginAttempt::Stop(ReconnectStop::Cancelled)
    );
}

#[test]
fn time_budget_exhausted_with_attempts_remaining() {
    let start = Instant::now();
    let mut budget = plan(start, 5, Duration::from_millis(100));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(
            StreamFailure::Timeout,
            Duration::from_millis(10),
            start,
            false
        ),
        ReconnectPoll::Wait {
            ready_at: start + Duration::from_millis(10)
        }
    );
    let later = start + Duration::from_millis(100);
    assert_eq!(
        budget.poll(later, false),
        ReconnectPoll::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(
        budget.begin_attempt(later, false),
        BeginAttempt::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(
        budget.poll(later + Duration::from_millis(1), false),
        ReconnectPoll::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn wait_that_would_reach_or_pass_the_deadline_is_time_exhausted() {
    let start = Instant::now();
    let mut budget = plan(start, 3, Duration::from_millis(100));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(
            StreamFailure::NetworkLost,
            Duration::from_millis(100),
            start,
            false
        ),
        ReconnectPoll::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn exact_deadline_boundary_is_time_exhausted() {
    let start = Instant::now();
    let deadline_offset = Duration::from_millis(50);
    let mut budget = plan(start, 3, deadline_offset);
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(
            StreamFailure::Timeout,
            Duration::from_millis(10),
            start,
            false
        ),
        ReconnectPoll::Wait {
            ready_at: start + Duration::from_millis(10)
        }
    );
    assert_eq!(
        budget.poll(start + Duration::from_millis(10), false),
        ReconnectPoll::Ready
    );
    let at_deadline = start + deadline_offset;
    assert_eq!(
        budget.poll(at_deadline, false),
        ReconnectPoll::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(
        budget.begin_attempt(at_deadline, false),
        BeginAttempt::Stop(ReconnectStop::TimeExhausted)
    );
    let past = at_deadline + Duration::from_millis(1);
    assert_eq!(
        budget.poll(past, false),
        ReconnectPoll::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(
        budget.begin_attempt(past, false),
        BeginAttempt::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, Duration::from_millis(10), past, false),
        ReconnectPoll::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn zero_delay_after_retryable_failure_is_ready_without_consuming() {
    let start = Instant::now();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, Duration::ZERO, start, false),
        ReconnectPoll::Ready
    );
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(budget.poll(start, false), ReconnectPoll::Ready);
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn schedule_overflow_on_deadline_and_ready_at() {
    let start = Instant::now();
    let mut overflowed_deadline = plan(start, 3, Duration::MAX);
    assert_eq!(
        overflowed_deadline.begin_attempt(start, false),
        BeginAttempt::Stop(ReconnectStop::ScheduleOverflow)
    );
    assert_eq!(overflowed_deadline.attempts_used(), 0);

    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, Duration::MAX, start, false),
        ReconnectPoll::Stop(ReconnectStop::ScheduleOverflow)
    );
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn in_flight_repeated_begin_does_not_issue_a_second_proceed() {
    let start = Instant::now();
    let delay = Duration::from_millis(10);
    let ready_at = start.checked_add(delay).unwrap();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(budget.poll(start, false), ReconnectPoll::InFlight);
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::InFlight);
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::InFlight);
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, delay, start, false),
        ReconnectPoll::Wait { ready_at }
    );
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(budget.begin_attempt(ready_at, false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 2);
}

#[test]
fn new_repeated_poll_then_first_begin_is_proceed() {
    let start = Instant::now();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    for offset in [0, 1, 5] {
        let now = start + Duration::from_millis(offset);
        assert_eq!(budget.poll(now, false), ReconnectPoll::Idle);
        assert_eq!(budget.attempts_used(), 0);
    }
    assert_eq!(budget.begin_attempt(start + Duration::from_millis(5), false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn cancel_has_priority_over_deadline_and_cannot_resurrect() {
    let start = Instant::now();
    let deadline = Duration::from_millis(50);
    let mut budget = plan(start, 3, deadline);
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(
            StreamFailure::Timeout,
            Duration::from_millis(10),
            start,
            false
        ),
        ReconnectPoll::Wait {
            ready_at: start + Duration::from_millis(10)
        }
    );
    let at_deadline = start + deadline;
    assert_eq!(
        budget.poll(at_deadline, true),
        ReconnectPoll::Stop(ReconnectStop::Cancelled)
    );
    for now in [at_deadline, at_deadline + Duration::from_millis(1)] {
        assert_eq!(
            budget.poll(now, false),
            ReconnectPoll::Stop(ReconnectStop::Cancelled)
        );
        assert_eq!(
            budget.begin_attempt(now, false),
            BeginAttempt::Stop(ReconnectStop::Cancelled)
        );
        assert_eq!(
            budget.after_failure(StreamFailure::Timeout, Duration::from_millis(10), now, false),
            ReconnectPoll::Stop(ReconnectStop::Cancelled)
        );
    }
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn idle_repeated_after_failure_is_not_applicable_and_does_not_consume() {
    let start = Instant::now();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    for offset in [0, 1, 8] {
        let now = start + Duration::from_millis(offset);
        assert_eq!(
            budget.after_failure(StreamFailure::Timeout, Duration::from_millis(200), now, false),
            ReconnectPoll::NotApplicable
        );
        assert_eq!(budget.attempts_used(), 0);
        assert_eq!(budget.poll(now, false), ReconnectPoll::Idle);
    }
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 1);
}

#[test]
fn scheduled_wait_is_not_overwritten_by_repeated_after_failure() {
    let start = Instant::now();
    let delay = Duration::from_millis(200);
    let ready_at = start.checked_add(delay).unwrap();
    let mut budget = plan(start, 3, Duration::from_secs(30));
    assert_eq!(budget.begin_attempt(start, false), BeginAttempt::Proceed);
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, delay, start, false),
        ReconnectPoll::Wait { ready_at }
    );
    assert_eq!(
        budget.after_failure(
            StreamFailure::NetworkLost,
            Duration::from_secs(5),
            start + Duration::from_millis(10),
            false
        ),
        ReconnectPoll::NotApplicable
    );
    assert_eq!(
        budget.poll(start + Duration::from_millis(10), false),
        ReconnectPoll::Wait { ready_at }
    );
    assert_eq!(budget.attempts_used(), 1);
    assert_eq!(
        budget.begin_attempt(start + Duration::from_millis(199), false),
        BeginAttempt::TooEarly { ready_at }
    );
    assert_eq!(budget.begin_attempt(ready_at, false), BeginAttempt::Proceed);
    assert_eq!(budget.attempts_used(), 2);
}

#[test]
fn zero_attempts_poll_is_sticky_exhausted_before_begin() {
    let start = Instant::now();
    let mut budget = plan(start, 0, Duration::from_secs(30));
    assert_eq!(
        budget.poll(start, false),
        ReconnectPoll::Stop(ReconnectStop::AttemptsExhausted)
    );
    assert_eq!(budget.attempts_used(), 0);
    let later = start + Duration::from_millis(1);
    assert_eq!(
        budget.poll(later, false),
        ReconnectPoll::Stop(ReconnectStop::AttemptsExhausted)
    );
    assert_eq!(
        budget.begin_attempt(later, false),
        BeginAttempt::Stop(ReconnectStop::AttemptsExhausted)
    );
    assert_eq!(
        budget.after_failure(StreamFailure::Timeout, Duration::from_millis(10), later, false),
        ReconnectPoll::Stop(ReconnectStop::AttemptsExhausted)
    );
}
