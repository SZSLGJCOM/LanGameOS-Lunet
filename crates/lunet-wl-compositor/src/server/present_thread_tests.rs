use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;

use super::{CompositorWake, FramePresenter, PresentOutcome, PresentThread};
use crate::server::{PixelSwizzle, PresentFrame, PresentPathTag, ShmFrame};

const WAIT: Duration = Duration::from_secs(5);

/// Presenter that announces each frame and blocks until the test releases it with an outcome.
/// `alive` is shared so the test sees when the thread dropped its presenter.
struct GatedPresenter {
    started: Sender<(u32, u32)>,
    release: Receiver<PresentOutcome>,
    _alive: Arc<()>,
}

impl FramePresenter for GatedPresenter {
    fn present(&mut self, frame: &mut PresentFrame) -> PresentOutcome {
        let _ = self.started.send((frame.width(), frame.height()));
        self.release
            .recv_timeout(WAIT)
            .unwrap_or(PresentOutcome::Failed("test timeout".into()))
    }
}

struct Rig {
    thread: PresentThread,
    started: Receiver<(u32, u32)>,
    release: Sender<PresentOutcome>,
    alive: Arc<()>,
}

fn rig() -> Rig {
    let (started_tx, started) = channel();
    let (release, release_rx) = channel();
    let alive = Arc::new(());
    let presenter = GatedPresenter {
        started: started_tx,
        release: release_rx,
        _alive: Arc::clone(&alive),
    };
    Rig {
        thread: PresentThread::spawn(presenter, CompositorWake::new().unwrap()).expect("spawn"),
        started,
        release,
        alive,
    }
}

fn frame(width: u32) -> ShmFrame {
    ShmFrame {
        width,
        height: 1,
        rgba: vec![width as u8; width as usize * 4],
        swizzle: PixelSwizzle::Rgba,
        dirty_y: None,
    }
}

/// Wait until the thread reported `count` frames (poll the same descriptor as the server).
fn wait_reports(thread: &mut PresentThread, count: usize) -> Vec<super::PresentReport> {
    let mut reports = Vec::new();
    let deadline = std::time::Instant::now() + WAIT;
    while reports.len() < count {
        assert!(
            std::time::Instant::now() < deadline,
            "only {} reports",
            reports.len()
        );
        let mut fds = [smithay::reexports::rustix::event::PollFd::new(
            thread.wake.fd(),
            smithay::reexports::rustix::event::PollFlags::IN,
        )];
        let timeout = smithay::reexports::rustix::event::Timespec {
            tv_sec: 1,
            tv_nsec: 0,
        };
        let _ = smithay::reexports::rustix::event::poll(&mut fds, Some(&timeout));
        let mut batch = Vec::new();
        thread.take_reports(&mut batch);
        reports.append(&mut batch);
    }
    reports
}

const SHOWN: PresentOutcome = PresentOutcome::Shown {
    window: (8, 4),
    refresh: Some(Duration::from_nanos(8_333_333)),
    present_us: 0,
    path: PresentPathTag::ACpu,
    why: "cpu",
};

/// Frames present in submission order, one at a time, and each pixel buffer comes back.
#[test]
fn frames_present_in_order_and_buffers_return() {
    let mut rig = rig();
    rig.thread.submit(1, PresentFrame::Cpu(frame(2)), None);
    rig.thread.submit(2, PresentFrame::Cpu(frame(3)), None);
    assert_eq!(rig.started.recv_timeout(WAIT), Ok((2, 1)));
    // The second frame waits until the first present returned.
    assert!(rig.started.recv_timeout(Duration::from_millis(50)).is_err());
    rig.release.send(SHOWN).unwrap();
    assert_eq!(rig.started.recv_timeout(WAIT), Ok((3, 1)));
    rig.release.send(PresentOutcome::Detached).unwrap();
    let reports = wait_reports(&mut rig.thread, 2);
    let summary: Vec<_> = reports
        .iter()
        .map(|r| (r.id, r.outcome.clone(), r.buffer.clone()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, SHOWN, vec![2; 8]),
            (2, PresentOutcome::Detached, vec![3; 12])
        ]
    );
    assert!(reports[0].at <= reports[1].at && reports[0].at > Duration::ZERO);
}

/// Dropping the owner while a present is blocked waits for that present, drops queued frames,
/// joins the thread and releases the presenter (no leaked thread or presenter).
#[test]
fn drop_mid_present_joins_and_releases_presenter() {
    let rig = rig();
    rig.thread.submit(1, PresentFrame::Cpu(frame(2)), None);
    rig.thread.submit(2, PresentFrame::Cpu(frame(3)), None);
    assert_eq!(rig.started.recv_timeout(WAIT), Ok((2, 1)));
    let alive = Arc::clone(&rig.alive);
    let release = rig.release.clone();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        release.send(PresentOutcome::Failed("surface destroyed".into()))
    });
    let started = rig.started;
    drop(rig.thread);
    assert_eq!(
        Arc::strong_count(&alive),
        2,
        "presenter not dropped after join"
    );
    assert!(
        started.recv_timeout(Duration::from_millis(20)).is_err(),
        "queued frame presented after stop"
    );
    releaser.join().unwrap().unwrap();
    drop(rig.alive);
}

/// A presenter whose window comes and goes (Surface destroyed and recreated) keeps the thread
/// alive: detached outcomes are reported and presenting resumes on the new window.
#[test]
fn surface_destroy_and_recreate_keeps_presenting() {
    struct WindowPresenter(Arc<Mutex<Option<(u32, u32)>>>);
    impl FramePresenter for WindowPresenter {
        fn present(&mut self, _frame: &mut PresentFrame) -> PresentOutcome {
            match *self.0.lock().unwrap() {
                Some(window) => PresentOutcome::Shown {
                    window,
                    refresh: None,
                    present_us: 0,
                    path: PresentPathTag::ACpu,
                    why: "cpu",
                },
                None => PresentOutcome::Detached,
            }
        }
    }
    let window = Arc::new(Mutex::new(Some((4, 4))));
    let mut thread = PresentThread::spawn(WindowPresenter(Arc::clone(&window)), CompositorWake::new().unwrap()).expect("spawn");
    let mut outcomes = Vec::new();
    for (id, attached) in [(1, Some((4, 4))), (2, None), (3, Some((6, 2)))] {
        *window.lock().unwrap() = attached;
        thread.submit(id, PresentFrame::Cpu(frame(1)), None);
        outcomes.extend(wait_reports(&mut thread, 1).into_iter().map(|r| r.outcome));
    }
    assert_eq!(
        outcomes,
        vec![
            PresentOutcome::Shown {
                window: (4, 4),
                refresh: None,
                present_us: 0,
                path: PresentPathTag::ACpu,
                why: "cpu",
            },
            PresentOutcome::Detached,
            PresentOutcome::Shown {
                window: (6, 2),
                refresh: None,
                present_us: 0,
                path: PresentPathTag::ACpu,
                why: "cpu",
            },
        ]
    );
    drop(thread);
    assert_eq!(Arc::strong_count(&window), 1, "presenter leaked");
}
