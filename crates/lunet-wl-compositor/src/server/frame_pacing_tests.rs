//! Wire-level tests of frame pacing: frame callbacks, presentation feedback and buffer release
//! against a gated presenter, so ordering is driven by the test rather than by timing.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use pretty_assertions::assert_eq;
use smithay::reexports::rustix;

use super::tests::{Harness, has, request, u32_at};
use super::{FramePresenter, PresentFrame, PresentOutcome, PresentPathTag};

const WAIT: Duration = Duration::from_secs(5);
const REFRESH: Duration = Duration::from_nanos(8_333_333);

/// Blocks each present until the test sends its outcome; announces the frame width first.
struct Gate {
    started: Sender<u32>,
    release: Receiver<PresentOutcome>,
}

impl FramePresenter for Gate {
    fn present(&mut self, frame: &mut PresentFrame) -> PresentOutcome {
        let _ = self.started.send(frame.width());
        self.release
            .recv_timeout(WAIT)
            .unwrap_or(PresentOutcome::Failed("test timeout".into()))
    }
}

fn shown() -> PresentOutcome {
    PresentOutcome::Shown {
        window: (8, 1),
        refresh: Some(REFRESH),
        present_us: 0,
        path: PresentPathTag::ACpu,
        why: "cpu",
    }
}

/// A mapped xdg toplevel with `wp_presentation` and one `width`x1 buffer per entry of `widths`.
pub(super) struct Scene {
    pub(super) h: Harness,
    surface: u32,
    presentation: u32,
    buffers: Vec<u32>,
    pub(super) started: Receiver<u32>,
    pub(super) release: Sender<PresentOutcome>,
}

impl Scene {
    pub(super) fn new(tag: &str, widths: &[u32]) -> Self {
        let mut h = Harness::new(tag);
        let compositor = h.bind("wl_compositor", 4);
        let shm = h.bind("wl_shm", 1);
        let wm_base = h.bind("xdg_wm_base", 2);
        let presentation = h.bind("wp_presentation", 1);
        let size: u32 = widths.iter().map(|w| w * 4).sum::<u32>() + 4;
        let memfd = rustix::fs::memfd_create("lunet-wl-pacing", rustix::fs::MemfdFlags::CLOEXEC)
            .expect("memfd");
        rustix::fs::ftruncate(&memfd, u64::from(size)).expect("ftruncate");
        let pool = h.client.new_id();
        h.client
            .send_with_fd(&request(shm, 0, &[pool, size]), &memfd);
        let mut offset = 0;
        let mut buffers = Vec::new();
        // A 1x1 warm-up buffer first, then the test buffers.
        for width in std::iter::once(1).chain(widths.iter().copied()) {
            let buffer = h.client.new_id();
            h.client
                .send(&request(pool, 0, &[buffer, offset, width, 1, width * 4, 1]));
            offset += width * 4;
            buffers.push(buffer);
        }
        let surface = h.client.new_id();
        h.client.send(&request(compositor, 0, &[surface]));
        let xdg_surface = h.client.new_id();
        h.client.send(&request(wm_base, 2, &[xdg_surface, surface]));
        let toplevel = h.client.new_id();
        h.client.send(&request(xdg_surface, 1, &[toplevel]));
        h.client.send(&request(surface, 6, &[]));
        let serial = h
            .roundtrip()
            .iter()
            .find(|e| e.0 == xdg_surface && e.1 == 0)
            .map(|e| u32_at(&e.2, 0))
            .expect("configure");
        h.client.send(&request(xdg_surface, 4, &[serial]));
        // Warm-up commit before the presenter is attached (completes immediately).
        h.client.send(&request(surface, 1, &[buffers[0], 0, 0]));
        h.client.send(&request(surface, 6, &[]));
        h.roundtrip();

        let (started_tx, started) = channel();
        let (release, release_rx) = channel();
        h.server
            .attach_presenter(Gate {
                started: started_tx,
                release: release_rx,
            })
            .expect("presenter");
        buffers.remove(0);
        Self {
            h,
            surface,
            presentation,
            buffers,
            started,
            release,
        }
    }

    /// Commit buffer `index` with a frame callback and a presentation feedback; returns both ids.
    pub(super) fn commit(&mut self, index: usize) -> (u32, u32) {
        let (surface, buffer) = (self.surface, self.buffers[index]);
        let callback = self.h.client.new_id();
        let feedback = self.h.client.new_id();
        self.h.client.send(&request(surface, 1, &[buffer, 0, 0]));
        self.h.client.send(&request(surface, 2, &[0, 0, 64, 1]));
        self.h.client.send(&request(surface, 3, &[callback]));
        self.h
            .client
            .send(&request(self.presentation, 1, &[surface, feedback]));
        self.h.client.send(&request(surface, 6, &[]));
        (callback, feedback)
    }

    fn started(&self) -> u32 {
        self.started.recv_timeout(WAIT).expect("present started")
    }
}

const DONE: u16 = 0;
const PRESENTED: u16 = 1;
const DISCARDED: u16 = 2;

/// FIFO: the frame callback and presentation feedback complete only after the presenter
/// returned, `presented` carries the post time and the reported refresh, the output mode
/// follows that refresh, and every commit is presented.
#[test]
fn fifo_frame_done_follows_present_and_presented_carries_refresh() {
    let mut s = Scene::new("pacing-fifo", &[2, 3, 4]);
    let output = s.h.bind("wl_output", 4);
    s.h.roundtrip();
    let before = super::present_thread::monotonic_now();
    for index in 0..3 {
        let (callback, feedback) = s.commit(index);
        let events = s.h.roundtrip();
        assert_eq!(s.started(), [2, 3, 4][index]);
        assert!(
            !has(&events, callback, DONE),
            "frame done before present: {events:?}"
        );
        assert!(
            !has(&events, feedback, PRESENTED),
            "presented before present"
        );
        s.release.send(shown()).unwrap();
        let events = s.h.dispatch_until(|events| has(events, callback, DONE));
        let presented = events
            .iter()
            .find(|e| e.0 == feedback && e.1 == PRESENTED)
            .expect("presented");
        let secs = (u64::from(u32_at(&presented.2, 0)) << 32) | u64::from(u32_at(&presented.2, 1));
        let at = Duration::new(secs, u32_at(&presented.2, 2));
        assert!(
            at >= before && at <= super::present_thread::monotonic_now(),
            "post time {at:?}"
        );
        assert_eq!(
            (u32_at(&presented.2, 3), u32_at(&presented.2, 6)),
            (8_333_333, 0),
            "refresh, flags"
        );
        if index == 0 {
            // wl_output.mode (opcode 1): current mode at 120 Hz.
            let mode = events
                .iter()
                .filter(|e| e.0 == output && e.1 == 1)
                .map(|e| u32_at(&e.2, 3))
                .next_back();
            assert_eq!(mode, Some(120_000));
        }
    }
    assert_eq!(s.h.server.state().replaced_frames(), 0);
    for _ in 0..3 {
        assert_eq!(s.h.server.state_mut().next_present_outcome(), Some(shown()));
    }
    assert_eq!(s.h.server.state_mut().next_present_outcome(), None);
}

/// Mailbox: a client committing while two frames are unpresented has its pending frame replaced.
/// The replaced feedback gets `discarded`, its buffer is released, its frame callback completes
/// with the newest frame, and only the newest content is copied and presented.
#[test]
fn mailbox_discards_replaced_frame_and_presents_newest() {
    let mut s = Scene::new("pacing-mailbox", &[2, 3, 4, 5]);
    let (cb_a, fb_a) = s.commit(0);
    s.h.roundtrip();
    assert_eq!(s.started(), 2);
    let (cb_b, fb_b) = s.commit(1); // queued behind A
    let (cb_c, fb_c) = s.commit(2); // pending
    let (cb_d, fb_d) = s.commit(3); // replaces C
    let events = s.h.roundtrip();
    assert!(
        has(&events, fb_c, DISCARDED),
        "replaced feedback not discarded: {events:?}"
    );
    assert!(
        has(&events, s.buffers[2], 0),
        "replaced buffer not released"
    );
    assert!(
        !has(&events, cb_c, DONE),
        "replaced callback completed before the newest frame"
    );
    assert_eq!(s.h.server.state().replaced_frames(), 1);

    s.release.send(shown()).unwrap();
    s.h.dispatch_until(|events| has(events, cb_a, DONE));
    assert_eq!(s.started(), 3);
    s.release.send(shown()).unwrap();
    let events = s.h.dispatch_until(|events| has(events, cb_b, DONE));
    assert!(has(&events, fb_b, PRESENTED));
    assert_eq!(s.started(), 5, "newest content (D) copied, not C");
    s.release.send(shown()).unwrap();
    let events = s.h.dispatch_until(|events| has(events, cb_d, DONE));
    assert!(
        has(&events, cb_c, DONE) && has(&events, fb_d, PRESENTED),
        "{events:?}"
    );
    assert!(!has(&events, fb_a, DISCARDED));
    assert!(
        s.started.recv_timeout(Duration::from_millis(50)).is_err(),
        "C presented"
    );
}

/// Detached and failed presents complete callbacks and discard feedback; detaching the presenter
/// (Surface destroyed) completes everything in flight and joins the thread.
#[test]
fn detach_and_failed_presents_never_stall_the_client() {
    let mut s = Scene::new("pacing-detach", &[2, 3, 4]);
    let (cb_a, fb_a) = s.commit(0);
    s.h.roundtrip();
    assert_eq!(s.started(), 2);
    s.release.send(PresentOutcome::Detached).unwrap();
    let events = s.h.dispatch_until(|events| has(events, cb_a, DONE));
    assert!(has(&events, fb_a, DISCARDED), "{events:?}");

    let (cb_b, fb_b) = s.commit(1);
    s.h.roundtrip();
    assert_eq!(s.started(), 3);
    let (cb_c, fb_c) = s.commit(2);
    s.h.roundtrip();
    // Unblock the in-progress present from another thread while detach joins it.
    let release = s.release.clone();
    let unblock = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        release.send(PresentOutcome::Failed("surface destroyed".into()))
    });
    s.h.server.detach_presenter();
    unblock.join().unwrap().unwrap();
    let events = s.h.roundtrip();
    for (callback, feedback) in [(cb_b, fb_b), (cb_c, fb_c)] {
        assert!(
            has(&events, callback, DONE) && has(&events, feedback, DISCARDED),
            "{events:?}"
        );
    }
    // Without a presenter, commits complete immediately again.
    let (cb_d, _) = s.commit(0);
    assert!(has(&s.h.roundtrip(), cb_d, DONE));
}

#[test]
fn guest_commits_record_only_presentable_commits_while_presenter_attached() {
    let mut scene = Scene::new("guest-commit", &[8, 8]);
    assert_eq!(
        scene.h.server.state().guest_content_commits(),
        0,
        "warmup commit before attach must not count"
    );
    assert!(scene.h.server.state().guest_commit_fps_p50_p90().is_none());
    assert!(
        scene
            .h
            .server
            .state_mut()
            .take_guest_commit_windows()
            .is_empty(),
        "in-progress window is not emitted"
    );

    scene.commit(0);
    scene.h.roundtrip();
    scene
        .started
        .recv_timeout(WAIT)
        .expect("present thread saw first attached commit");
    assert_eq!(scene.h.server.state().guest_content_commits(), 1);
    assert!(
        scene
            .h
            .server
            .state_mut()
            .take_guest_commit_windows()
            .is_empty()
    );
    scene
        .release
        .send(PresentOutcome::Shown {
            window: (8, 1),
            refresh: None,
            present_us: 0,
            path: PresentPathTag::ACpu,
            why: "cpu",
        })
        .unwrap();

    scene.h.server.detach_presenter();
    scene.commit(1);
    scene.h.roundtrip();
    assert_eq!(
        scene.h.server.state().guest_content_commits(),
        1,
        "commits after detach_presenter must not count"
    );
}
