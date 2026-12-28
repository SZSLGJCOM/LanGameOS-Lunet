//! Only the protocol thread owns Smithay buffers. A present report retires
//! frame callbacks. A compositor or GL read can outlive that report and retire
//! independently, including after the presenter has detached.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex};

use smithay::backend::renderer::utils::Buffer;
use smithay::reexports::wayland_server::Resource;

use super::CompositorWake;
use super::pacing::FrameId;
use crate::sync_file::{FenceStatus, fence_status};

#[derive(Debug)]
enum ReadEvent {
    Begin(FrameId),
    End(FrameId, Option<OwnedFd>),
    Fence(FrameId, OwnedFd),
}

#[derive(Debug)]
struct ReadQueue {
    events: Mutex<Vec<ReadEvent>>,
    wake: CompositorWake,
}

impl ReadQueue {
    fn push(&self, event: ReadEvent) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event);
    }
}

/// Borrowed by the presenter for one dma-buf submission. Synchronous reads
/// require no registration and finish with the normal present report.
#[derive(Debug)]
pub struct FrameRead {
    id: FrameId,
    queue: Arc<ReadQueue>,
    presentation: Option<std::sync::OnceLock<super::presentation::ScanoutReceipt>>,
}

impl FrameRead {
    /// Register only after the transaction is known to be submitted.
    pub fn track_presentation(&self) -> Option<super::ScanoutPresentation> {
        super::ScanoutPresentation::track(self.presentation.as_ref()?, &self.queue.wake)
    }

    pub(super) fn take_presentation(&mut self) -> Option<super::presentation::ScanoutReceipt> {
        self.presentation.take()?.into_inner()
    }

    /// The GPU is still reading. The present report will wake the server.
    pub fn release_after(&self, fence: OwnedFd) {
        self.queue.push(ReadEvent::Fence(self.id, fence));
    }

    /// SurfaceControl returns the release fence in a later transaction.
    pub fn retain(&self) -> ScanoutRead {
        self.queue.push(ReadEvent::Begin(self.id));
        ScanoutRead {
            id: self.id,
            queue: self.queue.clone(),
        }
    }
}

/// A read registered before posting a transaction. Complete it once, on
/// rejection or when the replacement transaction returns its release fence.
#[must_use]
#[derive(Debug)]
pub struct ScanoutRead {
    id: FrameId,
    queue: Arc<ReadQueue>,
}

impl ScanoutRead {
    pub fn finish(self, fence: Option<OwnedFd>) {
        self.queue.push(ReadEvent::End(self.id, fence));
        self.queue.wake.notify();
    }
}

struct Lease {
    id: FrameId,
    buffer: Buffer,
    reported: bool,
    readers: usize,
}

impl Lease {
    fn ready(&self) -> bool {
        self.reported && self.readers == 0
    }

    fn can_drop(&self, leases: &[Self]) -> bool {
        if !self.ready() {
            return false;
        }

        // Smithay sends release when the last clone of a Buffer is dropped.
        // Consecutive attaches share that owner. A -> B -> A can create two
        // owners for the same wl_buffer, each of which must survive all readers.
        let mut busy = false;
        for other in leases {
            if self.id == other.id {
                continue;
            }
            if std::ptr::eq(&*self.buffer, &*other.buffer) {
                return true;
            }
            busy |= !other.ready() && self.buffer.id() == other.buffer.id();
        }
        !busy
    }
}

pub(super) struct BufferLeases {
    leases: Vec<Lease>,
    queue: Arc<ReadQueue>,
    fences: Vec<(FrameId, OwnedFd)>,
    samples: u64,
    sum: u64,
    max: usize,
}

impl BufferLeases {
    pub(super) fn new() -> std::io::Result<Self> {
        Ok(Self {
            leases: Vec::new(),
            queue: Arc::new(ReadQueue {
                events: Mutex::new(Vec::new()),
                wake: CompositorWake::new()?,
            }),
            fences: Vec::new(),
            samples: 0,
            sum: 0,
            max: 0,
        })
    }

    pub(super) fn wake(&self) -> &CompositorWake {
        &self.queue.wake
    }

    pub(super) fn fences(&self) -> impl ExactSizeIterator<Item = &OwnedFd> {
        self.fences.iter().map(|(_, fd)| fd)
    }

    fn note(&mut self) {
        let n = self.leases.len();
        self.samples = self.samples.saturating_add(1);
        self.sum = self.sum.saturating_add(n as u64);
        self.max = self.max.max(n);
    }

    pub(super) fn insert(&mut self, id: FrameId, buffer: Buffer, feedback: bool) -> FrameRead {
        self.leases.push(Lease {
            id,
            buffer,
            reported: false,
            readers: 0,
        });
        self.note();
        FrameRead {
            id,
            queue: self.queue.clone(),
            presentation: feedback.then(std::sync::OnceLock::new),
        }
    }

    pub(super) fn reported(&mut self, id: FrameId) {
        if let Some(lease) = self.leases.iter_mut().find(|lease| lease.id == id) {
            lease.reported = true;
        }
    }

    pub(super) fn presenter_stopped(&mut self) {
        // Joining cancels queued frames but cannot cancel a submitted scanout.
        for lease in &mut self.leases {
            lease.reported = true;
        }
        self.collect();
    }

    /// Drain after taking the report batch. Every read begins before its
    /// worker publishes that report, even if the release callback races it.
    pub(super) fn collect(&mut self) {
        if self.leases.is_empty() {
            return;
        }
        {
            let mut events = self.queue.events.lock().unwrap_or_else(|e| e.into_inner());
            for event in events.drain(..) {
                let id = match &event {
                    ReadEvent::Begin(id) | ReadEvent::End(id, _) | ReadEvent::Fence(id, _) => *id,
                };
                let lease = self
                    .leases
                    .iter_mut()
                    .find(|l| l.id == id)
                    .expect("live frame read");
                match event {
                    ReadEvent::Begin(_) => lease.readers += 1,
                    ReadEvent::End(_, None) => lease.readers -= 1,
                    ReadEvent::End(_, Some(fd)) => self.fences.push((id, fd)),
                    ReadEvent::Fence(_, fd) => {
                        lease.readers += 1;
                        self.fences.push((id, fd));
                    }
                }
            }
        }
        self.fences.retain(|(id, fd)| {
            if fence_status(fd.as_raw_fd()) == FenceStatus::Pending {
                return true;
            }
            let lease = self
                .leases
                .iter_mut()
                .find(|l| l.id == *id)
                .expect("live fence");
            lease.readers -= 1;
            false
        });

        let mut index = 0;
        while index < self.leases.len() {
            if self.leases[index].can_drop(&self.leases) {
                self.leases.swap_remove(index);
                self.note();
            } else {
                index += 1;
            }
        }
    }

    pub(super) fn len(&self) -> usize {
        self.leases.len()
    }

    pub(super) fn max(&self) -> usize {
        self.max
    }

    pub(super) fn samples(&self) -> u64 {
        self.samples
    }

    pub(super) fn avg_milli(&self) -> u64 {
        self.sum
            .saturating_mul(1000)
            .checked_div(self.samples)
            .unwrap_or(0)
    }
}
