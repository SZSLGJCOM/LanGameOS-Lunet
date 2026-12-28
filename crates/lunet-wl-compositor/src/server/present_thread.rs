//! The present thread: takes copied frames from the protocol thread, hands each to the
//! embedding app's [`FramePresenter`] (which may block on the window's buffer queue), and reports
//! back so the protocol thread can complete frame callbacks and presentation feedback.
//!
//! The protocol thread retains Wayland objects. The presenter receives packed pixels or a
//! dma-buf and may exchange a submitted pixel buffer for the previous replay buffer.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use super::pacing::FrameId;
use super::present_pipe::{PresentPipe, emit_if_ready};
use super::{CompositorWake, PresentFrame, PresentPathTag};

/// What the presenter did with one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresentOutcome {
    /// Posted to the window.
    Shown {
        /// Window size in pixels, for the output mode and xdg configure.
        window: (u32, u32),
        /// Display refresh period, when the platform reports it.
        refresh: Option<Duration>,
        /// Wall time spent inside the presenter for this frame (microseconds).
        present_us: u64,
        /// Which present path produced this frame (`B1-gpu` or `A-cpu`).
        path: PresentPathTag,
        /// Import/fallback reason code (ahb-alloc-gpu / ahb-alloc-cpu / dmabuf-egl / dmabuf-vk / cpu).
        why: &'static str,
    },
    /// This frame missed its read deadline. Keep the backend for the next one.
    Skipped,
    /// No window is attached; the frame was dropped and the guest keeps running.
    Detached,
    /// Presenting failed; the embedding app decides whether the session survives.
    Failed(String),
}

/// Presents frames into the embedding app's window. Runs on the present thread only.
///
/// Implementations may block (for example on `ANativeWindow_lock`) but must return: the
/// protocol thread joins the present thread on shutdown. A [`PresentOutcome::Detached`] answer
/// should be paced by the implementation (it is what throttles a guest without a window).
pub trait FramePresenter: Send + 'static {
    /// Invoked once on the dedicated `lunet-wl-present` thread right after it spawns.
    fn on_thread_start(&mut self) {}

    fn present(&mut self, frame: &mut PresentFrame) -> PresentOutcome;

    /// Invoked on the present thread when the host requests a safe replay of the last frame
    /// (for example after an Android Surface swap when GPU/EGL owns the window BufferQueue).
    fn replay_last_frame(&mut self) {}
    /// The last visible toplevel was unmapped without a replacement.
    fn clear_frame(&mut self) {}
}

/// One finished frame reported to the protocol thread.
#[derive(Debug)]
pub(super) struct PresentReport {
    pub(super) scanout: Option<super::presentation::ScanoutReceipt>,
    pub(super) id: FrameId,
    pub(super) outcome: PresentOutcome,
    /// `CLOCK_MONOTONIC` time the presenter returned (the post time, not scan-out).
    pub(super) at: Duration,
    /// Reusable storage, empty for dma-bufs and the first replay cache swap.
    pub(super) buffer: Vec<u8>,
}

enum Work {
    Frame(FrameId, PresentFrame, Option<u64>),
    Replay,
    Clear,
}

#[derive(Default)]
struct Queue {
    frames: VecDeque<Work>,
    reports: Vec<PresentReport>,
    stop: bool,
}

struct Inner {
    queue: Mutex<Queue>,
    work: Condvar,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        // A panicking presenter poisons nothing we rely on: the queue stays structurally valid.
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Owner of the present thread; dropping it stops and joins the thread.
pub(super) struct PresentThread {
    inner: Arc<Inner>,
    handle: Option<JoinHandle<()>>,
    pub(super) wake: CompositorWake,
}

impl PresentThread {
    pub(super) fn spawn(mut presenter: impl FramePresenter, wake: CompositorWake) -> std::io::Result<Self> {
        let notify = wake.clone();
        let inner = Arc::new(Inner {
            queue: Mutex::new(Queue::default()),
            work: Condvar::new(),
        });
        let worker = Arc::clone(&inner);
        let handle = std::thread::Builder::new()
            .name("lunet-wl-present".into())
            .spawn(move || {
                let mut pipe = PresentPipe::new();
                let mut last_upload = None;
                presenter.on_thread_start();
                loop {
                    let next_item = {
                        let mut queue = worker.lock();
                        loop {
                            if queue.stop {
                                return;
                            }
                            if let Some(next) = queue.frames.pop_front() {
                                break next;
                            }
                            queue = worker
                                .work
                                .wait(queue)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                    };
                    let (id, mut frame, copy_us) = match next_item {
                        Work::Frame(id, frame, copy_us) => (id, frame, copy_us),
                        Work::Replay => {
                            last_upload = None;
                            presenter.replay_last_frame();
                            continue;
                        }
                        Work::Clear => {
                            last_upload = None;
                            presenter.clear_frame();
                            continue;
                        }
                    };
                    // The protocol thread can submit the next partial frame before learning
                    // that this one failed, lost the window or used the CPU fallback.
                    let upload = match &mut frame {
                        PresentFrame::Cpu(shm) => {
                            let layout = (shm.width, shm.height, shm.swizzle);
                            if last_upload != Some(layout) {
                                shm.dirty_y = None;
                            }
                            Some(layout)
                        }
                        PresentFrame::Dmabuf { .. } => None,
                    };
                    let outcome = presenter.present(&mut frame);
                    last_upload = match &outcome {
                        PresentOutcome::Shown { path: PresentPathTag::B1Gpu, .. } => upload,
                        _ => None,
                    };
                    let queued = worker.lock().frames.len() as u64;
                    pipe.record(id, &frame, &outcome, queued, copy_us);
                    emit_if_ready(&mut pipe);
                    let scanout = match &mut frame {
                        PresentFrame::Dmabuf { read, .. } => read.take_presentation(),
                        PresentFrame::Cpu(_) => None,
                    };
                    let buffer = frame.into_reuse_buffer();
                    let report = PresentReport {
                        scanout,
                        id,
                        outcome,
                        at: monotonic_now(),
                        buffer,
                    };
                    worker.lock().reports.push(report);
                    notify.notify();
                }
            })?;
        Ok(Self {
            inner,
            handle: Some(handle),
            wake,
        })
    }

    pub(super) fn submit(&self, id: FrameId, frame: PresentFrame, copy_us: Option<u64>) {
        let mut queue = self.inner.lock();
        if matches!(queue.frames.back(), Some(Work::Replay)) {
            queue.frames.pop_back();
        }
        queue.frames.push_back(Work::Frame(id, frame, copy_us));
        self.inner.work.notify_one();
    }

    pub(super) fn request_replay(&self) {
        let mut queue = self.inner.lock();
        if queue.frames.is_empty() {
            queue.frames.push_back(Work::Replay);
            self.inner.work.notify_one();
        }
    }

    pub(super) fn clear_frame(&self) {
        let mut queue = self.inner.lock();
        if matches!(queue.frames.back(), Some(Work::Replay)) {
            queue.frames.pop_back();
        }
        if !matches!(queue.frames.back(), Some(Work::Clear)) {
            queue.frames.push_back(Work::Clear);
            self.inner.work.notify_one();
        }
    }

    /// Reports finished since the last call, in submission order.
    pub(super) fn take_reports(&self, batch: &mut Vec<PresentReport>) {
        debug_assert!(batch.is_empty());
        // Acknowledge before reading either queue. Later arrivals stay readable
        // for the next poll, including input submitted during this dispatch.
        self.wake.acknowledge();
        std::mem::swap(batch, &mut self.inner.lock().reports);
    }
}

impl Drop for PresentThread {
    fn drop(&mut self) {
        {
            let mut queue = self.inner.lock();
            queue.stop = true;
            queue.frames.clear();
        }
        self.inner.work.notify_all();
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            eprintln!("lunet-wl: present thread panicked");
        }
    }
}

pub(super) fn monotonic_now() -> Duration {
    let ts = smithay::reexports::rustix::time::clock_gettime(
        smithay::reexports::rustix::time::ClockId::Monotonic,
    );
    Duration::new(
        u64::try_from(ts.tv_sec).unwrap_or(0),
        u32::try_from(ts.tv_nsec).unwrap_or(0),
    )
}

#[cfg(test)]
#[path = "present_thread_tests.rs"]
mod tests;
