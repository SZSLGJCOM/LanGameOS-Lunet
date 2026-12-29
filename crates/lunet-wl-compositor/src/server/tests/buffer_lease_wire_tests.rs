//! Real Wayland clients, a controlled present worker and delayed read fences.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use smithay::reexports::rustix;

use super::{has, request, u32_at, Event, Harness};
use crate::server::{
    FramePresenter, PresentFrame, PresentOutcome, PresentPathTag, ScanoutPresentation, ScanoutRead,
};
use crate::shm_damage::RowBand;

/// DRM fourcc `XR24` (`DRM_FORMAT_XRGB8888`).
const DRM_FORMAT_XRGB8888: u32 = 0x3432_5258;

fn count(events: &[Event], object: u32, opcode: u16) -> usize {
    events.iter().filter(|e| e.0 == object && e.1 == opcode).count()
}

/// Presenter that enters `present` and waits until the test allows that step to finish.
struct StepGate {
    entered: mpsc::Sender<u32>,
    step: Arc<(Mutex<u32>, Condvar)>,
    seen: u32,
}

impl crate::server::FramePresenter for StepGate {
    fn present(&mut self, frame: &mut crate::server::PresentFrame) -> crate::server::PresentOutcome {
        self.seen += 1;
        let n = self.seen;
        let _ = self.entered.send(n);
        let (lock, cv) = &*self.step;
        let mut allowed = lock.lock().expect("gate lock");
        while *allowed < n {
            allowed = cv.wait(allowed).expect("gate wait");
        }
        crate::server::PresentOutcome::Shown {
            window: (frame.width(), frame.height()),
            refresh: None,
            present_us: 0,
            path: crate::server::PresentPathTag::ACpu,
            why: "cpu",
        }
    }
}

fn attach_gate(h: &mut Harness) -> (Receiver<u32>, Arc<(Mutex<u32>, Condvar)>) {
    let (tx, rx) = mpsc::channel();
    let step = Arc::new((Mutex::new(0_u32), Condvar::new()));
    let gate = StepGate {
        entered: tx,
        step: Arc::clone(&step),
        seen: 0,
    };
    h.server.attach_presenter(gate).expect("present thread");
    (rx, step)
}

fn allow(step: &Arc<(Mutex<u32>, Condvar)>, n: u32) {
    let (lock, cv) = &**step;
    *lock.lock().expect("gate lock") = n;
    cv.notify_all();
}

fn wait_entered(rx: &Receiver<u32>, want: u32) {
    let got = rx.recv_timeout(Duration::from_secs(5)).expect("present entered");
    assert_eq!(got, want, "unexpected present step");
}

fn create_dmabuf(h: &mut Harness, linux_dmabuf: u32, width: u32, height: u32) -> u32 {
    let bytes = u64::from(width) * u64::from(height) * 4;
    let memfd = rustix::fs::memfd_create("lunet-wl-lease-dmabuf", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd");
    rustix::fs::ftruncate(&memfd, bytes).expect("ftruncate");
    let params = h.client.new_id();
    h.client.send(&request(linux_dmabuf, 1, &[params]));
    h.client
        .send_with_fd(&request(params, 1, &[0, 0, width * 4, 0, 0]), &memfd);
    let buffer = h.client.new_id();
    h.client.send(&request(
        params,
        3,
        &[buffer, width, height, DRM_FORMAT_XRGB8888, 0],
    ));
    h.roundtrip();
    buffer
}

fn create_dmabuf_reuse_id(
    h: &mut Harness,
    linux_dmabuf: u32,
    buffer: u32,
    width: u32,
    height: u32,
) {
    let bytes = u64::from(width) * u64::from(height) * 4;
    let memfd = rustix::fs::memfd_create("lunet-wl-lease-dmabuf-reuse", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd");
    rustix::fs::ftruncate(&memfd, bytes).expect("ftruncate");
    let params = h.client.new_id();
    h.client.send(&request(linux_dmabuf, 1, &[params]));
    h.client
        .send_with_fd(&request(params, 1, &[0, 0, width * 4, 0, 0]), &memfd);
    h.client.send(&request(
        params,
        3,
        &[buffer, width, height, DRM_FORMAT_XRGB8888, 0],
    ));
    h.roundtrip();
}

fn map_shm_pair(h: &mut Harness, shm: u32) -> (u32, u32) {
    let memfd = rustix::fs::memfd_create("lunet-wl-lease-shm", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd");
    rustix::fs::ftruncate(&memfd, 32).expect("ftruncate");
    assert_eq!(rustix::io::pwrite(&memfd, &[1; 16], 0).unwrap(), 16);
    assert_eq!(rustix::io::pwrite(&memfd, &[2; 16], 16).unwrap(), 16);
    let pool = h.client.new_id();
    h.client.send_with_fd(&request(shm, 0, &[pool, 32]), &memfd);
    let first = h.client.new_id();
    h.client.send(&request(pool, 0, &[first, 0, 2, 2, 8, 1]));
    let second = h.client.new_id();
    h.client.send(&request(pool, 0, &[second, 16, 2, 2, 8, 1]));
    (first, second)
}

fn setup_toplevel(h: &mut Harness) -> u32 {
    setup_toplevel_with_role(h).0
}

fn setup_toplevel_with_role(h: &mut Harness) -> (u32, u32) {
    let compositor = h.bind("wl_compositor", 4);
    let wm_base = h.bind("xdg_wm_base", 2);
    let root = h.client.new_id();
    h.client.send(&request(compositor, 0, &[root]));
    let xdg_surface = h.client.new_id();
    h.client.send(&request(wm_base, 2, &[xdg_surface, root]));
    let toplevel = h.client.new_id();
    h.client.send(&request(xdg_surface, 1, &[toplevel]));
    h.client.send(&request(root, 6, &[]));
    let events = h.roundtrip();
    let serial = events
        .iter()
        .find(|e| e.0 == xdg_surface && e.1 == 0)
        .map(|e| u32_at(&e.2, 0))
        .expect("initial xdg_surface.configure");
    h.client.send(&request(xdg_surface, 4, &[serial]));
    h.roundtrip();
    (root, toplevel)
}

fn attach_commit(h: &mut Harness, surface: u32, buffer: u32) -> Vec<Event> {
    h.client.send(&request(surface, 1, &[buffer, 0, 0]));
    h.client.send(&request(surface, 6, &[]));
    h.roundtrip()
}

struct PendingRead {
    presentation: Option<ScanoutPresentation>,
    display: ScanoutRead,
    gpu: UnixStream,
}

impl PendingRead {
    fn finish(mut self) {
        self.gpu.write_all(&[1]).unwrap();
        self.display.finish(None);
    }
}

struct DeferredPresenter(mpsc::Sender<Option<PendingRead>>);

impl FramePresenter for DeferredPresenter {
    fn present(&mut self, frame: &mut PresentFrame) -> PresentOutcome {
        let PresentFrame::Dmabuf { read, .. } = frame else {
            panic!("expected dma-buf")
        };
        let (gpu, fence) = UnixStream::pair().unwrap();
        read.release_after(fence.into());
        let display = read.retain();
        let presentation = read.track_presentation();
        self.0
            .send(Some(PendingRead {
                display,
                gpu,
                presentation,
            }))
            .unwrap();
        PresentOutcome::Shown {
            window: (frame.width(), frame.height()),
            refresh: None,
            present_us: 0,
            path: PresentPathTag::SharedNoCopy,
            why: "scanout",
        }
    }

    fn clear_frame(&mut self) {
        self.0.send(None).unwrap();
    }
}

fn delayed_reads(h: &mut Harness) -> Receiver<Option<PendingRead>> {
    let (tx, rx) = mpsc::channel();
    h.server.set_fps_limit(None);
    h.server.attach_presenter(DeferredPresenter(tx)).unwrap();
    rx
}

fn post(
    h: &mut Harness,
    rx: &Receiver<Option<PendingRead>>,
    root: u32,
    buffer: u32,
) -> (PendingRead, Vec<Event>) {
    let callback = h.client.new_id();
    h.client.send(&request(root, 3, &[callback]));
    h.client.send(&request(root, 1, &[buffer, 0, 0]));
    h.client.send(&request(root, 9, &[0, 0, 2, 2]));
    h.client.send(&request(root, 6, &[]));
    // wl_surface.frame must arrive before the display replaces this buffer.
    let events = h.dispatch_until(|events| has(events, callback, 0));
    let read = rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
    (read, events)
}

fn feedback(h: &mut Harness, presentation: u32, root: u32) -> u32 {
    let id = h.client.new_id();
    h.client.send(&request(presentation, 1, &[root, id]));
    id
}

#[test]
fn display_feedback_follows_the_matching_transaction_before_buffer_release() {
    let mut h = Harness::new("lease-presented");
    let rx = delayed_reads(&mut h);
    let linux = h.bind("zwp_linux_dmabuf_v1", 3);
    let wp = h.bind("wp_presentation", 1);
    let root = setup_toplevel(&mut h);
    let a = create_dmabuf(&mut h, linux, 2, 2);
    let b = create_dmabuf(&mut h, linux, 2, 2);
    let first = feedback(&mut h, wp, root);
    let (mut old, events) = post(&mut h, &rx, root, a);
    assert!(!has(&events, first, 1) && !has(&events, first, 2));
    let second = feedback(&mut h, wp, root);
    let (mut current, events) = post(&mut h, &rx, root, b);
    assert!(!has(&events, first, 1) && !has(&events, second, 1));

    let observed = Duration::new(42, 701);
    current
        .presentation
        .take()
        .unwrap()
        .presented(None, observed);
    assert!(h.server.wait_for_activity(Duration::from_millis(250)));
    let events = h.dispatch_until(|events| has(events, second, 1));
    let (_, _, args) = events.iter().find(|e| e.0 == second && e.1 == 1).unwrap();
    assert_eq!(
        (u32_at(args, 0), u32_at(args, 1), u32_at(args, 2)),
        (0, 42, 701)
    );
    assert_eq!(
        (u32_at(args, 4), u32_at(args, 5), u32_at(args, 6)),
        (0, 0, 0)
    );
    assert_eq!(count(&events, second, 1), 1);
    assert!(!has(&events, first, 1) && !has(&events, first, 2));
    assert!(!has(&events, a, 0) && !has(&events, b, 0));
    assert_eq!(h.server.state().buffer_lease_count(), 2);

    // No transaction stats for the older frame. It must not borrow B's time.
    drop(old.presentation.take().unwrap());
    let events = h.dispatch_until(|events| has(events, first, 2));
    assert_eq!(count(&events, first, 2), 1);
    assert!(!has(&events, first, 1) && !has(&events, second, 2));
    old.finish();
    current.finish();
}

#[test]
fn present_fence_wakes_dispatch_and_invalid_timestamp_is_not_a_presentation() {
    let mut h = Harness::new("lease-present-fence");
    let rx = delayed_reads(&mut h);
    let linux = h.bind("zwp_linux_dmabuf_v1", 3);
    let wp = h.bind("wp_presentation", 1);
    let root = setup_toplevel(&mut h);
    let buffer = create_dmabuf(&mut h, linux, 2, 2);
    let id = feedback(&mut h, wp, root);
    let (mut pending, events) = post(&mut h, &rx, root, buffer);
    assert!(!has(&events, id, 1));
    let (mut signal, fence) = UnixStream::pair().unwrap();
    pending
        .presentation
        .take()
        .unwrap()
        .presented(Some(fence.into()), Duration::from_secs(9));
    h.server.dispatch().unwrap();
    assert!(!h.server.wait_for_activity(Duration::from_millis(5)));
    signal.write_all(&[1]).unwrap();
    assert!(h.server.wait_for_activity(Duration::from_millis(250)));
    // A readable socket is not a sync_file. Neither callback nor submit time is valid here.
    let events = h.dispatch_until(|events| has(events, id, 2));
    assert_eq!(count(&events, id, 2), 1);
    assert!(!has(&events, id, 1) && !has(&events, buffer, 0));
    pending.finish();
}

#[test]
fn detaching_discards_pending_feedback_once_and_ignores_late_stats() {
    let mut h = Harness::new("lease-present-stop");
    let rx = delayed_reads(&mut h);
    let linux = h.bind("zwp_linux_dmabuf_v1", 3);
    let wp = h.bind("wp_presentation", 1);
    let root = setup_toplevel(&mut h);
    let buffer = create_dmabuf(&mut h, linux, 2, 2);
    let id = feedback(&mut h, wp, root);
    let (mut pending, _) = post(&mut h, &rx, root, buffer);
    h.server.detach_presenter();
    let events = h.roundtrip();
    assert_eq!(count(&events, id, 2), 1);
    assert!(!has(&events, id, 1));
    pending
        .presentation
        .take()
        .unwrap()
        .presented(None, Duration::from_secs(7));
    pending.finish();
    let events = h.roundtrip();
    assert!(!has(&events, id, 1) && !has(&events, id, 2));
}

#[test]
fn late_release_and_both_fences_survive_worker_detach() {
    let mut h = Harness::new("lease-fence");
    let rx = delayed_reads(&mut h);
    let linux = h.bind("zwp_linux_dmabuf_v1", 3);
    let root = setup_toplevel(&mut h);
    let first = create_dmabuf(&mut h, linux, 2, 2);
    let next = create_dmabuf(&mut h, linux, 2, 2);
    let (mut old, _) = post(&mut h, &rx, root, first);
    let (current, events) = post(&mut h, &rx, root, next);
    assert!(old.presentation.is_none() && current.presentation.is_none());
    assert!(!has(&events, first, 0));
    h.server.detach_presenter();
    assert!(!has(&h.roundtrip(), first, 0));
    assert_eq!(h.server.state().buffer_lease_count(), 2);

    let (mut signal, fence) = UnixStream::pair().unwrap();
    old.display.finish(Some(fence.into()));
    assert!(h.server.wait_for_activity(Duration::from_millis(250)));
    old.gpu.write_all(&[1]).unwrap();
    assert!(!has(&h.roundtrip(), first, 0));
    assert!(
        !h.server.wait_for_activity(Duration::from_millis(5)),
        "idle fence is not ready"
    );
    signal.write_all(&[1]).unwrap();
    assert!(h.server.wait_for_activity(Duration::from_millis(250)));
    let events = h.dispatch_until(|events| has(events, first, 0));
    assert_eq!(count(&events, first, 0), 1);
    assert!(!has(&events, next, 0));
    current.finish();
    h.roundtrip();
    assert_eq!(h.server.state().buffer_lease_count(), 0);
}

#[test]
fn resubmitting_one_immutable_buffer_only_keeps_outstanding_reads() {
    let mut h = Harness::new("lease-repeat");
    let rx = delayed_reads(&mut h);
    let linux = h.bind("zwp_linux_dmabuf_v1", 3);
    let root = setup_toplevel(&mut h);
    let buffer = create_dmabuf(&mut h, linux, 2, 2);
    let (mut current, _) = post(&mut h, &rx, root, buffer);

    for _ in 0..16 {
        let (next, events) = post(&mut h, &rx, root, buffer);
        assert!(!has(&events, buffer, 0));
        current.finish();
        current = next;
        assert!(!has(&h.roundtrip(), buffer, 0));
        assert_eq!(h.server.state().buffer_lease_count(), 1);
    }

    let events = attach_commit(&mut h, root, 0);
    assert!(!has(&events, buffer, 0));
    current.finish();
    let events = h.dispatch_until(|events| has(events, buffer, 0));
    assert_eq!(count(&events, buffer, 0), 1);
    assert_eq!(h.server.state().buffer_lease_count(), 0);
}

#[test]
fn resubmission_and_unmap_keep_the_last_read_of_each_buffer() {
    let mut h = Harness::new("lease-reuse");
    let rx = delayed_reads(&mut h);
    let linux = h.bind("zwp_linux_dmabuf_v1", 3);
    let root = setup_toplevel(&mut h);
    let first = create_dmabuf(&mut h, linux, 2, 2);
    let other = create_dmabuf(&mut h, linux, 2, 2);
    let (a, _) = post(&mut h, &rx, root, first);
    let (b, _) = post(&mut h, &rx, root, other);
    let (new_a, _) = post(&mut h, &rx, root, first);
    a.finish();
    b.finish();
    let events = h.dispatch_until(|events| has(events, other, 0));
    assert!(
        !has(&events, first, 0),
        "old callback freed a reused buffer"
    );
    let events = attach_commit(&mut h, root, 0);
    assert!(!has(&events, first, 0));
    assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_none());
    new_a.finish();
    h.dispatch_until(|events| has(events, first, 0));
    assert_eq!(h.server.state().buffer_lease_count(), 0);
}

#[test]
fn completed_scanout_does_not_release_a_buffer_still_used_by_the_worker() {
    struct Early {
        entered: mpsc::Sender<()>,
        resume: Receiver<()>,
    }

    impl FramePresenter for Early {
        fn present(&mut self, frame: &mut PresentFrame) -> PresentOutcome {
            let PresentFrame::Dmabuf { read, .. } = frame else {
                panic!("expected dma-buf")
            };
            read.retain().finish(None);
            read.track_presentation()
                .unwrap()
                .presented(None, Duration::from_secs(17));
            self.entered.send(()).unwrap();
            self.resume.recv_timeout(Duration::from_secs(3)).unwrap();
            PresentOutcome::Detached
        }
    }

    let mut h = Harness::new("lease-early");
    let (entered, callback) = mpsc::channel();
    let (step, resume) = mpsc::channel();
    h.server
        .attach_presenter(Early { entered, resume })
        .unwrap();
    let linux = h.bind("zwp_linux_dmabuf_v1", 3);
    let root = setup_toplevel(&mut h);
    let buffer = create_dmabuf(&mut h, linux, 2, 2);
    let wp = h.bind("wp_presentation", 1);
    let id = feedback(&mut h, wp, root);
    let events = attach_commit(&mut h, root, buffer);
    assert!(!has(&events, id, 1) && !has(&events, id, 2));
    callback.recv_timeout(Duration::from_secs(2)).unwrap();
    let events = attach_commit(&mut h, root, 0);
    assert!(!has(&events, buffer, 0));
    assert!(!has(&events, id, 1) && !has(&events, id, 2));
    step.send(()).unwrap();
    let events = h.dispatch_until(|events| has(events, buffer, 0) && has(events, id, 2));
    assert!(!has(&events, id, 1));
    assert_eq!(h.server.state().buffer_lease_count(), 0);
}

/// A later commit cannot release a submitted dma-buf before its presenter reports.
#[test]
fn passthrough_dmabuf_is_not_released_until_present_report() {
    let mut h = Harness::new("lease-delay");
    let (entered, step) = attach_gate(&mut h);
    let linux_dmabuf = h.bind("zwp_linux_dmabuf_v1", 3);
    let root = setup_toplevel(&mut h);
    let first = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    let second = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    h.roundtrip();

    let events = attach_commit(&mut h, root, first);
    assert!(!has(&events, first, 0), "attached buffer released at first commit: {events:?}");
    wait_entered(&entered, 1);
    assert!(h.server.state().buffer_lease_count() >= 1);
    assert!(h.server.state().buffer_lease_count() <= 2);

    let events = attach_commit(&mut h, root, second);
    assert_eq!(count(&events, first, 0), 0, "replaced dma-buf released before present report: {events:?}");
    assert!(!has(&events, second, 0), "current dma-buf released while attached: {events:?}");
    assert!(h.server.state().buffer_lease_count() >= 1);
    assert!(h.server.state().buffer_lease_count() <= 2);

    allow(&step, 1);
    let events = h.dispatch_until(|ev| count(ev, first, 0) > 0);
    assert_eq!(count(&events, first, 0), 1, "replaced dma-buf released more than once: {events:?}");
    assert!(!has(&events, second, 0), "current dma-buf released after first report: {events:?}");
    assert!(h.server.state().buffer_lease_count() <= 1);

    allow(&step, 2);
    let mut events = Vec::new();
    for _ in 0..200 {
        events.extend(h.roundtrip());
        if h.server.state().buffer_lease_count() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(h.server.state().buffer_lease_count(), 0);
    assert!(!has(&events, second, 0), "still-attached dma-buf released after its report: {events:?}");
}

/// A commit that only replaces pending (never submitted) content keeps the old
/// immediate-release contract: that buffer was never leased.
#[test]
fn unsubmitted_mailbox_replace_still_releases_immediately() {
    let mut h = Harness::new("lease-mailbox");
    let (entered, step) = attach_gate(&mut h);
    let linux_dmabuf = h.bind("zwp_linux_dmabuf_v1", 3);
    let root = setup_toplevel(&mut h);
    let a = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    let b = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    let c = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    let d = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    h.roundtrip();

    attach_commit(&mut h, root, a);
    wait_entered(&entered, 1);
    attach_commit(&mut h, root, b);
    // A is presenting and B is only queued (present() not entered yet): both slots full.
    // C stays pending and is not copied, so it must not be leased.
    let events = attach_commit(&mut h, root, c);
    assert_eq!(count(&events, c, 0), 0, "pending current buffer released: {events:?}");
    assert_eq!(count(&events, a, 0), 0, "in-flight A released early: {events:?}");
    assert!(h.server.state().buffer_lease_count() <= 2);

    let events = attach_commit(&mut h, root, d);
    assert_eq!(count(&events, c, 0), 1, "unsubmitted mailbox replace must release immediately: {events:?}");
    assert_eq!(count(&events, a, 0), 0, "in-flight A released by mailbox replace: {events:?}");
    assert_eq!(count(&events, d, 0), 0, "newest pending buffer released: {events:?}");
    assert!(h.server.state().buffer_lease_count() <= 2);

    allow(&step, 2);
    for _ in 0..200 {
        h.roundtrip();
        if h.server.state().buffer_lease_count() <= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    h.server.detach_presenter();
    assert_eq!(h.server.state().buffer_lease_count(), 0);
}

/// CPU shm copies must not be leased and still release the replaced buffer immediately.
#[test]
fn cpu_shm_copy_keeps_early_release_with_presenter() {
    let mut h = Harness::new("lease-shm");
    let (entered, step) = attach_gate(&mut h);
    let shm = h.bind("wl_shm", 1);
    let root = setup_toplevel(&mut h);
    let (first, second) = map_shm_pair(&mut h, shm);

    attach_commit(&mut h, root, first);
    wait_entered(&entered, 1);
    assert_eq!(h.server.state().buffer_lease_count(), 0);

    let events = attach_commit(&mut h, root, second);
    assert!(has(&events, first, 0), "shm replaced buffer not released immediately: {events:?}");
    assert!(!has(&events, second, 0), "current shm buffer released while attached: {events:?}");
    assert_eq!(h.server.state().buffer_lease_count(), 0);

    allow(&step, 2);
    h.server.detach_presenter();
    assert_eq!(h.server.state().buffer_lease_count(), 0);
}

/// Same `wl_buffer` can be resubmitted after release; destroying an in-flight
/// buffer and reusing its object id (ABA) must not leak a lease or error.
#[test]
fn same_dmabuf_resubmit_destroy_and_object_id_reuse() {
    let mut h = Harness::new("lease-aba");
    let (entered, step) = attach_gate(&mut h);
    let linux_dmabuf = h.bind("zwp_linux_dmabuf_v1", 3);
    let root = setup_toplevel(&mut h);
    let first = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    let second = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    h.roundtrip();

    attach_commit(&mut h, root, first);
    wait_entered(&entered, 1);
    attach_commit(&mut h, root, second);
    assert!(h.server.state().buffer_lease_count() >= 1);
    assert!(h.server.state().buffer_lease_count() <= 2);

    allow(&step, 1);
    let events = h.dispatch_until(|ev| count(ev, first, 0) > 0);
    assert_eq!(count(&events, first, 0), 1, "first buffer not released once after report: {events:?}");

    // Resubmit the released buffer (new InnerBuffer / generation vs the prior lease).
    let events = attach_commit(&mut h, root, first);
    assert_eq!(count(&events, first, 0), 0, "resubmitted buffer released immediately: {events:?}");
    assert!(h.server.state().buffer_lease_count() <= 2);

    allow(&step, 3);
    h.roundtrip();

    // Destroy the object (possibly while a later lease is still held) and reuse the id.
    h.client.send(&request(first, 0, &[]));
    create_dmabuf_reuse_id(&mut h, linux_dmabuf, first, 2, 2);
    let events = attach_commit(&mut h, root, first);
    // Destroyed-then-recreated identity: no display error (roundtrip panics on error).
    assert_eq!(count(&events, first, 0), 0);
    // The reused ID can already be in present() for the fourth commit.
    allow(&step, u32::MAX);
    h.server.detach_presenter();
    assert_eq!(h.server.state().buffer_lease_count(), 0);
}

/// Stop joins the present thread first, then drops in-flight leases so leftover count is 0.
#[test]
fn detach_presenter_drains_in_flight_leases_after_join() {
    let mut h = Harness::new("lease-stop");
    let (entered, step) = attach_gate(&mut h);
    let linux_dmabuf = h.bind("zwp_linux_dmabuf_v1", 3);
    let root = setup_toplevel(&mut h);
    let first = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    let second = create_dmabuf(&mut h, linux_dmabuf, 2, 2);
    h.roundtrip();
    attach_commit(&mut h, root, first);
    wait_entered(&entered, 1);
    assert!(h.server.state().buffer_lease_count() >= 1);
    attach_commit(&mut h, root, second);
    assert!(h.server.state().buffer_lease_count() >= 1);
    assert!(h.server.state().buffer_lease_count() <= 2);
    // Unblock the in-flight present after drop starts joining, matching
    // present_thread::drop_mid_present_joins_and_releases_presenter.
    let step = Arc::clone(&step);
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        allow(&step, u32::MAX);
    });
    h.server.detach_presenter();
    releaser.join().expect("releaser");
    assert_eq!(h.server.state().buffer_lease_count(), 0);
}

#[derive(Debug, PartialEq, Eq)]
enum Upload {
    Frame(u8, Option<RowBand>),
    Replay,
    Clear,
}

struct UploadGate {
    events: mpsc::Sender<Upload>,
    outcome: Receiver<PresentOutcome>,
}

impl FramePresenter for UploadGate {
    fn present(&mut self, frame: &mut PresentFrame) -> PresentOutcome {
        let PresentFrame::Cpu(shm) = frame else {
            panic!("expected SHM")
        };
        self.events
            .send(Upload::Frame(shm.rgba[0], shm.dirty_y))
            .unwrap();
        self.outcome
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or(PresentOutcome::Detached)
    }

    fn replay_last_frame(&mut self) {
        self.events.send(Upload::Replay).unwrap();
    }

    fn clear_frame(&mut self) {
        self.events.send(Upload::Clear).unwrap();
    }
}

const GPU: PresentOutcome = PresentOutcome::Shown {
    window: (2, 2),
    refresh: None,
    present_us: 0,
    path: PresentPathTag::B1Gpu,
    why: "shm-egl",
};

fn upload_gate(h: &mut Harness) -> (Receiver<Upload>, mpsc::Sender<PresentOutcome>) {
    let (events, rx) = mpsc::channel();
    let (tx, outcome) = mpsc::channel();
    h.server.set_fps_limit(None);
    h.server
        .attach_presenter(UploadGate { events, outcome })
        .unwrap();
    (rx, tx)
}

fn damage_row(h: &mut Harness, surface: u32, buffer: u32, row: u32) {
    h.client.send(&request(surface, 1, &[buffer, 0, 0]));
    h.client.send(&request(surface, 9, &[0, row, 2, 1])); // wl_surface.damage_buffer
    h.client.send(&request(surface, 6, &[]));
    h.roundtrip();
}

fn expect_upload(h: &mut Harness, events: &Receiver<Upload>, expected: Upload) {
    h.dispatch_until(|_| {
        let Ok(event) = events.try_recv() else {
            return false;
        };
        assert_eq!(event, expected);
        true
    });
}

#[test]
fn same_size_windows_and_revealing_a_static_window_replace_all_rows() {
    let mut h = Harness::new("shm-switch");
    let (events, complete) = upload_gate(&mut h);
    let shm = h.bind("wl_shm", 1);
    let (a, top_a) = setup_toplevel_with_role(&mut h);
    let (b, top_b) = setup_toplevel_with_role(&mut h);
    let (first, second) = map_shm_pair(&mut h, shm);
    for (surface, buffer, row, marker, damage) in [
        (a, first, 0, 1, None),
        (b, second, 1, 2, None),
        (a, first, 1, 1, None),
        (a, first, 0, 1, Some(RowBand { y0: 0, y1: 1 })),
        (b, second, 0, 2, None),
    ] {
        damage_row(&mut h, surface, buffer, row);
        expect_upload(&mut h, &events, Upload::Frame(marker, damage));
        complete.send(GPU).unwrap();
    }

    h.client.send(&request(top_b, 0, &[]));
    expect_upload(&mut h, &events, Upload::Frame(1, None));
    complete.send(GPU).unwrap();
    h.server.request_present_replay();
    expect_upload(&mut h, &events, Upload::Replay);
    h.roundtrip();
    assert_eq!(h.server.state().frames(), 5);
    assert_eq!(h.server.state().buffer_lease_count(), 0);
    assert_eq!(
        std::iter::from_fn(|| h.server.state_mut().next_present_outcome()).count(),
        5
    );

    h.client.send(&request(top_a, 0, &[]));
    expect_upload(&mut h, &events, Upload::Clear);
    h.server.request_present_replay();
    expect_upload(&mut h, &events, Upload::Replay);
}

#[test]
fn damage_accumulates_while_the_queue_is_full_but_never_crosses_a_lost_upload() {
    let mut h = Harness::new("shm-mailbox");
    let (events, complete) = upload_gate(&mut h);
    let shm = h.bind("wl_shm", 1);
    let root = setup_toplevel(&mut h);
    let (buffer, _) = map_shm_pair(&mut h, shm);
    damage_row(&mut h, root, buffer, 0);
    expect_upload(&mut h, &events, Upload::Frame(1, None));
    for row in [1, 0, 1] {
        damage_row(&mut h, root, buffer, row);
    }
    assert_eq!(h.server.state().replaced_frames(), 1);
    complete.send(GPU).unwrap();
    expect_upload(
        &mut h,
        &events,
        Upload::Frame(1, Some(RowBand { y0: 1, y1: 2 })),
    );
    complete.send(GPU).unwrap();
    expect_upload(
        &mut h,
        &events,
        Upload::Frame(1, Some(RowBand { y0: 0, y1: 2 })),
    );

    for lost in [
        PresentOutcome::Detached,
        PresentOutcome::Failed("GPU unavailable".into()),
        PresentOutcome::Shown {
            window: (2, 2),
            refresh: None,
            present_us: 0,
            path: PresentPathTag::ACpu,
            why: "cpu",
        },
    ] {
        damage_row(&mut h, root, buffer, 0);
        complete.send(lost).unwrap();
        expect_upload(&mut h, &events, Upload::Frame(1, None));
    }
    complete.send(GPU).unwrap();
    h.server.request_present_replay();
    expect_upload(&mut h, &events, Upload::Replay);
    damage_row(&mut h, root, buffer, 1);
    expect_upload(&mut h, &events, Upload::Frame(1, None));
    complete.send(GPU).unwrap();
}
