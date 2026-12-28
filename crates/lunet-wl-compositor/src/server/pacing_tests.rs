use pretty_assertions::assert_eq;

use super::{Committed, MAX_IN_FLIGHT, Pacer, Riders};

type TestPacer = Pacer<&'static str, &'static str>;

fn riders(
    callbacks: &[&'static str],
    feedback: &[&'static str],
) -> Riders<&'static str, &'static str> {
    Riders {
        callbacks: callbacks.to_vec(),
        feedback: feedback.to_vec(),
    }
}

/// A FIFO client commits once per completed frame callback: every commit is submitted and its
/// callback completes only with its own frame's report.
#[test]
fn fifo_client_has_every_commit_presented_and_done_after_present() {
    let mut pacer = TestPacer::default();
    for (n, (cb, fb)) in [("cb1", "fb1"), ("cb2", "fb2"), ("cb3", "fb3")]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            pacer.committed(vec![cb], vec![fb]),
            Committed {
                discarded: vec![],
                replaced: false
            }
        );
        let id = pacer.submit().expect("free slot for a FIFO commit");
        assert_eq!(id, n as u64 + 1);
        // Nothing completes before the present thread reports this frame.
        assert_eq!(pacer.completed(id + 1), None);
        assert_eq!(pacer.completed(id), Some(riders(&[cb], &[fb])));
    }
    assert_eq!(pacer.replaced(), 0);
}

/// Even a client with two commits outstanding (double-buffered FIFO) loses nothing.
#[test]
fn two_outstanding_commits_fill_both_slots_without_replacement() {
    let mut pacer = TestPacer::default();
    pacer.committed(vec!["cb1"], vec!["fb1"]);
    assert_eq!(pacer.submit(), Some(1));
    pacer.committed(vec!["cb2"], vec!["fb2"]);
    assert_eq!(pacer.submit(), Some(2));
    assert_eq!(pacer.completed(1), Some(riders(&["cb1"], &["fb1"])));
    assert_eq!(pacer.completed(2), Some(riders(&["cb2"], &["fb2"])));
    assert_eq!(pacer.replaced(), 0);
}

/// A mailbox client committing while both slots are busy: only the newest pending content is
/// submitted, replaced feedback is discarded, and every callback completes with the next frame.
#[test]
fn mailbox_keeps_only_the_newest_pending_commit() {
    let mut pacer = TestPacer::default();
    for n in 1..=MAX_IN_FLIGHT as u64 {
        pacer.committed(vec!["early"], vec!["early-fb"]);
        assert_eq!(pacer.submit(), Some(n));
    }
    assert_eq!(
        pacer.committed(vec!["cb3"], vec!["fb3"]),
        Committed {
            discarded: vec![],
            replaced: false
        }
    );
    assert!(!pacer.can_submit(), "submitted past the in-flight bound");
    assert_eq!(pacer.submit(), None);
    assert_eq!(
        pacer.committed(vec!["cb4"], vec!["fb4"]),
        Committed {
            discarded: vec!["fb3"],
            replaced: true
        }
    );
    assert_eq!(
        pacer.committed(vec!["cb5"], vec!["fb5"]),
        Committed {
            discarded: vec!["fb4"],
            replaced: true
        }
    );

    assert_eq!(pacer.completed(1), Some(riders(&["early"], &["early-fb"])));
    assert_eq!(pacer.submit(), Some(3));
    assert_eq!(pacer.completed(2), Some(riders(&["early"], &["early-fb"])));
    assert_eq!(
        pacer.completed(3),
        Some(riders(&["cb3", "cb4", "cb5"], &["fb5"]))
    );
    assert_eq!(pacer.replaced(), 2);
}

#[test]
fn reports_out_of_order_complete_nothing() {
    let mut pacer = TestPacer::default();
    pacer.committed(vec!["cb1"], vec![]);
    pacer.submit();
    pacer.committed(vec!["cb2"], vec![]);
    pacer.submit();
    assert_eq!(pacer.completed(2), None);
    assert_eq!(pacer.completed(1), Some(riders(&["cb1"], &[])));
}

/// Shutdown and copy failures hand back every rider so no client waits forever.
#[test]
fn abandon_and_drain_return_all_riders() {
    let mut pacer = TestPacer::default();
    pacer.committed(vec!["cb1"], vec!["fb1"]);
    pacer.submit();
    pacer.committed(vec!["cb2"], vec!["fb2"]);
    pacer.submit();
    pacer.committed(vec!["cb3"], vec!["fb3"]);
    assert_eq!(pacer.abandon_pending(), riders(&["cb3"], &["fb3"]));
    assert_eq!(pacer.abandon_pending(), riders(&[], &[]));
    assert_eq!(
        pacer.drain_in_flight(),
        vec![riders(&["cb1"], &["fb1"]), riders(&["cb2"], &["fb2"])]
    );
    assert!(!pacer.can_submit());
}

#[test]
fn fps_cap_holds_pending_frame_until_deadline_and_merges_replacements() {
    use std::time::Duration;

    let mut pacer = TestPacer::with_fps_limit(Some(60));
    assert_eq!(pacer.fps_limit(), Some(60));

    let t0 = Duration::from_millis(100);
    pacer.committed(vec!["cb1"], vec!["fb1"]);
    assert_eq!(pacer.submit_at(t0), Some(1));
    assert_eq!(pacer.completed(1), Some(riders(&["cb1"], &["fb1"])));

    // 5 ms later: new commit must wait for the 16.666 ms cadence even though in-flight is empty.
    let t1 = t0 + Duration::from_millis(5);
    pacer.committed(vec!["cb2"], vec!["fb2"]);
    assert!(!pacer.can_submit_at(t1));
    assert_eq!(pacer.submit_at(t1), None);
    assert!(pacer.wait_duration(t1) >= Duration::from_millis(11));

    // Newer commit arrives before deadline: replaces pending frame and merges callbacks.
    let t2 = t0 + Duration::from_millis(10);
    assert_eq!(
        pacer.committed(vec!["cb3"], vec!["fb3"]),
        Committed {
            discarded: vec!["fb2"],
            replaced: true,
        }
    );
    assert!(!pacer.can_submit_at(t2));

    // Deadline passed: submits merged commit.
    let t3 = t0 + Duration::from_millis(17);
    assert!(pacer.can_submit_at(t3));
    assert_eq!(pacer.submit_at(t3), Some(2));
    assert_eq!(pacer.completed(2), Some(riders(&["cb2", "cb3"], &["fb3"])));
}
