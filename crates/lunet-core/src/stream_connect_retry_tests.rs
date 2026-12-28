use super::*;
use crate::playback_feedback::stream_failure::{
    BeginAttempt, ReconnectBudget, ReconnectPoll, ReconnectStop, StreamFailure,
};
use std::time::{Duration, Instant};

fn t0() -> Instant {
    Instant::now()
}

/// T1 group 1: idle/Wait `after_failure` at or past the deadline is NotApplicable;
/// the following poll/begin are TimeExhausted. Uses the signed pub(crate) API only.
#[test]
fn failures_past_the_deadline_cannot_start_another_attempt() {
    let start = t0();
    let mut budget = ReconnectBudget::new(start, 2, Duration::from_secs(22));
    // Idle, no in-flight attempt.
    assert_eq!(
        budget.after_failure(
            StreamFailure::Timeout,
            Duration::from_millis(250),
            start + Duration::from_secs(22),
            false,
        ),
        ReconnectPoll::NotApplicable
    );
    assert_eq!(
        budget.poll(start + Duration::from_secs(22), false),
        ReconnectPoll::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(
        budget.begin_attempt(start + Duration::from_secs(22), false),
        BeginAttempt::Stop(ReconnectStop::TimeExhausted)
    );

    let mut waiting = ReconnectBudget::new(start, 2, Duration::from_secs(22));
    assert_eq!(waiting.begin_attempt(start, false), BeginAttempt::Proceed);
    assert!(matches!(
        waiting.after_failure(
            StreamFailure::Timeout,
            Duration::from_millis(250),
            start + Duration::from_millis(10),
            false,
        ),
        ReconnectPoll::Wait { .. }
    ));
    assert_eq!(
        waiting.after_failure(
            StreamFailure::NetworkLost,
            Duration::from_millis(250),
            start + Duration::from_secs(22),
            false,
        ),
        ReconnectPoll::NotApplicable
    );
    assert_eq!(
        waiting.poll(start + Duration::from_secs(22), false),
        ReconnectPoll::Stop(ReconnectStop::TimeExhausted)
    );
    assert_eq!(
        waiting.begin_attempt(start + Duration::from_secs(22), false),
        BeginAttempt::Stop(ReconnectStop::TimeExhausted)
    );
}

/// T1 group 2: idle `after_failure(..., cancelled=true)` is Stop(Cancelled).
#[test]
fn cancelling_an_idle_budget_after_failure_stops_it() {
    let start = t0();
    let mut budget = ReconnectBudget::new(start, 2, Duration::from_secs(22));
    assert_eq!(
        budget.after_failure(
            StreamFailure::Timeout,
            Duration::from_millis(250),
            start,
            true
        ),
        ReconnectPoll::Stop(ReconnectStop::Cancelled)
    );
    assert_eq!(
        budget.poll(start + Duration::from_secs(1), false),
        ReconnectPoll::Stop(ReconnectStop::Cancelled)
    );
    assert_eq!(
        budget.begin_attempt(start + Duration::from_secs(1), false),
        BeginAttempt::Stop(ReconnectStop::Cancelled)
    );
}

#[test]
fn incomplete_cleanup_never_authorizes_a_second_attempt() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    assert!(matches!(
        permit_attempt(&mut budget, start, false, overall),
        AttemptPermit::Proceed { .. }
    ));
    assert_eq!(
        after_attempt(
            &mut budget,
            StreamFailure::Timeout,
            false,
            start + Duration::from_millis(20),
            false,
            overall,
        ),
        AttemptPermit::Stop(FirstConnectStop::CleanupIncomplete)
    );
    assert!(matches!(
        permit_attempt(
            &mut budget,
            start + Duration::from_millis(30),
            false,
            overall,
        ),
        AttemptPermit::Stop(_)
    ));
}

#[test]
fn cancel_has_priority_and_blocks_the_next_proceed() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    assert!(matches!(
        permit_attempt(&mut budget, start, true, overall),
        AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::Cancelled))
    ));
}

#[test]
fn full_ten_second_timeout_leaves_too_little_budget_for_a_second_attempt() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    assert!(matches!(
        permit_attempt(&mut budget, start, false, overall),
        AttemptPermit::Proceed { .. }
    ));
    let after_first = start + CONNECT_GATE + CLEANUP_CAP;
    let outcome = after_attempt(
        &mut budget,
        StreamFailure::Timeout,
        true,
        after_first,
        false,
        overall,
    );
    // 250ms backoff may be scheduled, but admission at ready time must stop.
    match outcome {
        AttemptPermit::Wait { ready_at } => {
            assert!(matches!(
                permit_attempt(&mut budget, ready_at, false, overall),
                AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::TimeExhausted))
            ));
        }
        AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::TimeExhausted)) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn fast_retryable_failure_can_still_be_retried_inside_the_budget() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    assert!(matches!(
        permit_attempt(&mut budget, start, false, overall),
        AttemptPermit::Proceed { .. }
    ));
    let now = start + Duration::from_millis(200);
    let outcome = after_attempt(
        &mut budget,
        StreamFailure::NetworkLost,
        true,
        now,
        false,
        overall,
    );
    let ready_at = match outcome {
        AttemptPermit::Wait { ready_at } => ready_at,
        other => panic!("{other:?}"),
    };
    assert_eq!(ready_at, now + BACKOFF);
    assert!(matches!(
        permit_attempt(&mut budget, ready_at, false, overall),
        AttemptPermit::Proceed { .. }
    ));
}

#[test]
fn subscribe_budget_is_reserved_before_a_second_attempt() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    assert!(matches!(
        permit_attempt(&mut budget, start, false, overall),
        AttemptPermit::Proceed { .. }
    ));
    // After a short failure, 22s still funds handshake+subscribe+cleanup.
    let now = start + Duration::from_millis(200);
    let outcome = after_attempt(
        &mut budget,
        StreamFailure::NetworkLost,
        true,
        now,
        false,
        overall,
    );
    let ready_at = match outcome {
        AttemptPermit::Wait { ready_at } => ready_at,
        other => panic!("{other:?}"),
    };
    assert!(matches!(
        permit_attempt(&mut budget, ready_at, false, overall),
        AttemptPermit::Proceed { .. }
    ));
}

#[test]
fn remaining_equal_to_handshake_plus_cleanup_only_is_not_enough() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    // 10s+4s left is not enough once subscribe's 5s is reserved (need > 19s).
    let now = overall - CONNECT_GATE - CLEANUP_CAP;
    assert!(matches!(
        permit_attempt(&mut budget, now, false, overall),
        AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::TimeExhausted))
    ));
}

#[test]
fn admission_requires_strictly_more_than_handshake_subscribe_and_cleanup() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    // Exactly 10s+5s+4s = 19s remaining is not enough (strictly greater).
    let now = overall - CONNECT_GATE - SUBSCRIBE_CAP - CLEANUP_CAP;
    assert_eq!(
        now.duration_since(start),
        TOTAL_BUDGET - CONNECT_GATE - SUBSCRIBE_CAP - CLEANUP_CAP
    );
    assert!(matches!(
        permit_attempt(&mut budget, now, false, overall),
        AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::TimeExhausted))
    ));
}

#[test]
fn timeout_that_consumes_the_cleanup_cap_cannot_fund_a_second_attempt() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    assert!(matches!(
        permit_attempt(&mut budget, start, false, overall),
        AttemptPermit::Proceed { .. }
    ));
    // A short handshake timeout plus a full 4s cleanup wait and 250ms backoff
    // leaves about 17.65s, which is not strictly greater than 19s.
    let after_cleanup = start + Duration::from_millis(100) + CLEANUP_CAP;
    let outcome = after_attempt(
        &mut budget,
        StreamFailure::Timeout,
        true,
        after_cleanup,
        false,
        overall,
    );
    match outcome {
        AttemptPermit::Wait { ready_at } => {
            assert!(matches!(
                permit_attempt(&mut budget, ready_at, false, overall),
                AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::TimeExhausted))
            ));
        }
        AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::TimeExhausted)) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn overall_deadline_truncation_is_incomplete_and_forbids_retry() {
    let start = t0();
    let (mut budget, overall) = start_budget(start).unwrap();
    assert_eq!(
        permit_attempt(&mut budget, start, false, overall),
        AttemptPermit::Proceed {
            connect_deadline: start + CONNECT_GATE,
            cleanup_deadline: overall,
        }
    );
    let now = overall - Duration::from_millis(200);
    assert_eq!(
        after_attempt(
            &mut budget,
            StreamFailure::Timeout,
            false,
            now,
            false,
            overall,
        ),
        AttemptPermit::Stop(FirstConnectStop::CleanupIncomplete)
    );
    assert!(matches!(
        permit_attempt(&mut budget, now, false, overall),
        AttemptPermit::Stop(_)
    ));
}
