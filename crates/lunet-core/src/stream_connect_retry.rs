//! Keep the initial handshake, media subscription and endpoint cleanup inside one deadline.

use std::time::{Duration, Instant};

use super::stream_failure::{
    BeginAttempt, ReconnectBudget, ReconnectPoll, ReconnectStop, StreamFailure,
};

/// Includes the first user start.
pub(crate) const MAX_ATTEMPTS: u32 = 2;
pub(crate) const TOTAL_BUDGET: Duration = Duration::from_secs(22);
pub(crate) const BACKOFF: Duration = Duration::from_millis(250);
pub(crate) const CONNECT_GATE: Duration = Duration::from_secs(10);
pub(crate) const SUBSCRIBE_CAP: Duration = Duration::from_secs(5);
const CLEANUP_CAP: Duration = lunet_stream_transport::DirectQuicClientSession::LOCAL_CLEANUP_CAP;

pub(crate) fn start_budget(start: Instant) -> Result<(ReconnectBudget, Instant), ReconnectStop> {
    let Some(overall) = start.checked_add(TOTAL_BUDGET) else {
        return Err(ReconnectStop::ScheduleOverflow);
    };
    Ok((
        ReconnectBudget::new(start, MAX_ATTEMPTS, TOTAL_BUDGET),
        overall,
    ))
}

/// A new attempt needs the 10s handshake, the existing 5s subscribe bound, and
/// the local cleanup cap still inside the 22s budget after `now` (remaining
/// must be strictly greater than 10s+5s+4s = 19s).
pub(crate) fn remaining_allows_attempt(now: Instant, overall: Instant) -> bool {
    overall.checked_duration_since(now).is_some_and(|left| {
        left > CONNECT_GATE
            .saturating_add(SUBSCRIBE_CAP)
            .saturating_add(CLEANUP_CAP)
    })
}

pub(crate) fn connect_deadline(now: Instant, overall: Instant) -> Instant {
    let gated = now.checked_add(CONNECT_GATE).unwrap_or(overall);
    if gated < overall { gated } else { overall }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstConnectStop {
    Budget(ReconnectStop),
    /// The previous connection still owns local resources.
    CleanupIncomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttemptPermit {
    Proceed {
        connect_deadline: Instant,
        cleanup_deadline: Instant,
    },
    Wait {
        ready_at: Instant,
    },
    Stop(FirstConnectStop),
}

pub(crate) fn permit_attempt(
    budget: &mut ReconnectBudget,
    now: Instant,
    cancelled: bool,
    overall: Instant,
) -> AttemptPermit {
    if cancelled {
        return match budget.begin_attempt(now, true) {
            BeginAttempt::Stop(stop) => AttemptPermit::Stop(FirstConnectStop::Budget(stop)),
            _ => AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::Cancelled)),
        };
    }
    if !remaining_allows_attempt(now, overall) {
        // Exhaust the overall budget without
        // authorizing a handshake that cannot finish plus clean up.
        return match budget.poll(overall, false) {
            ReconnectPoll::Stop(stop) => AttemptPermit::Stop(FirstConnectStop::Budget(stop)),
            _ => AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::TimeExhausted)),
        };
    }
    match budget.begin_attempt(now, false) {
        BeginAttempt::Proceed => AttemptPermit::Proceed {
            connect_deadline: connect_deadline(now, overall),
            // Latest instant cleanup may run to (the 22s overall). The transport
            // still caps each cleanup wait at CLEANUP_CAP from when it starts.
            cleanup_deadline: overall,
        },
        BeginAttempt::TooEarly { ready_at } => AttemptPermit::Wait { ready_at },
        BeginAttempt::InFlight => {
            AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::AttemptsExhausted))
        }
        BeginAttempt::Stop(stop) => AttemptPermit::Stop(FirstConnectStop::Budget(stop)),
    }
}

/// Classify a finished attempt. Cleanup must already have been awaited.
/// Incomplete cleanup or a cancelled attempt never authorizes another Proceed.
pub(crate) fn after_attempt(
    budget: &mut ReconnectBudget,
    failure: StreamFailure,
    cleanup_complete: bool,
    now: Instant,
    cancelled: bool,
    overall: Instant,
) -> AttemptPermit {
    if !cleanup_complete {
        if cancelled {
            let _ = budget.begin_attempt(now, true);
        } else {
            let _ = budget.poll(overall, false);
        }
        return AttemptPermit::Stop(FirstConnectStop::CleanupIncomplete);
    }
    if cancelled {
        return match budget.after_failure(failure, BACKOFF, now, true) {
            ReconnectPoll::Stop(stop) => AttemptPermit::Stop(FirstConnectStop::Budget(stop)),
            _ => AttemptPermit::Stop(FirstConnectStop::Budget(ReconnectStop::Cancelled)),
        };
    }
    match budget.after_failure(failure, BACKOFF, now, false) {
        ReconnectPoll::Wait { ready_at } => AttemptPermit::Wait { ready_at },
        ReconnectPoll::Ready => AttemptPermit::Wait { ready_at: now },
        ReconnectPoll::Stop(stop) => AttemptPermit::Stop(FirstConnectStop::Budget(stop)),
        ReconnectPoll::Idle | ReconnectPoll::InFlight | ReconnectPoll::NotApplicable => {
            AttemptPermit::Wait { ready_at: now }
        }
    }
}

#[cfg(test)]
#[path = "stream_connect_retry_tests.rs"]
mod tests;
