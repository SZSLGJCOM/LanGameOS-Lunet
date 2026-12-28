//! Session totals for game-source frames successfully posted to Android.
//! SurfaceFlinger latching is a separate, system-observed measurement.

use lunet_pc_runtime::host_export_swapchain::FrameCopy;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TransferCounts {
    pub direct: u64,
    pub gpu_blit: u64,
    pub cpu: u64,
    pub unknown: u64,
    pub synth: u64,
    pub host_real: u64,
    pub last: Option<FrameCopy>,
    pub fallback_reason: Option<&'static str>,
    pub host_export_end: Option<&'static str>,
}

impl TransferCounts {
    pub fn total(&self) -> u64 {
        self.direct + self.gpu_blit + self.cpu + self.unknown
    }

    fn record(&mut self, copy: FrameCopy) {
        match copy {
            FrameCopy::Direct => self.direct += 1,
            FrameCopy::GpuBlit(_) => self.gpu_blit += 1,
            FrameCopy::CpuCopy(_) => self.cpu += 1,
            FrameCopy::Unknown(_) => self.unknown += 1,
        }
        self.last = Some(copy);
        if let Some(reason) = copy.reason() {
            self.fallback_reason = Some(reason);
        }
    }
}

impl std::fmt::Display for TransferCounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "copy_total={} copy_direct={} copy_gpu_blit={} copy_cpu={} copy_unknown={} copy_synth={} copy_path={} copy_reason={} hexp_end={}",
            self.total(), self.direct, self.gpu_blit, self.cpu, self.unknown, self.synth,
            self.last.map_or("none", FrameCopy::as_str), self.fallback_reason.unwrap_or("none"),
            self.host_export_end.unwrap_or("none"))
    }
}

/// Host submissions since the last drain, including generated frames. A late
/// worker still counts, but cannot replace a newer Surface's extent or mark it ready.
#[derive(Debug, Default)]
pub struct HostPresents {
    pub count: u64,
    pub generation: u64,
    pub extent: (u32, u32),
    pub present_us: u64,
    pub(crate) samples: Vec<HostSample>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HostSample {
    pub at: Duration,
    pub guest_commit: bool,
}

#[derive(Debug, Default)]
struct SessionTransfers {
    totals: TransferCounts,
    pending: HostPresents,
}

/// Each game session owns its tracker. Late workers keep the original tracker.
#[derive(Debug, Clone, Default)]
pub struct TransferTracker(Arc<Mutex<SessionTransfers>>);

impl TransferTracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, SessionTransfers> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self) -> TransferCounts {
        self.lock().totals
    }

    pub fn record_wayland(&self, why: &'static str) {
        let copy = match why {
            "ahb-direct-host-test" => return,
            "cpu" | "shm-egl" | "ahb-alloc-cpu" => FrameCopy::CpuCopy(why),
            "dmabuf-egl" | "dmabuf-vk" | "ahb-alloc-gpu" | "ahb-import-cfh"
            | "ahb-pool-share-fd" | "ahb-vk" => FrameCopy::GpuBlit(why),
            // Wayland supplies a buffer but does not describe how the producer filled it.
            "ahb-dmabuf-scanout" | "ahb-host-export-scanout" => FrameCopy::Unknown("producer_unreported"),
            _ => FrameCopy::Unknown("presenter_unknown"),
        };
        self.lock().totals.record(copy);
    }

    /// A synthesized frame has no producer. Unknown producer paths still
    /// supply FrameCopy::Unknown and count as real game frames.
    #[cfg(any(test, target_os = "android"))]
    pub(crate) fn record_host_post(
        &self,
        producer: Option<FrameCopy>,
        generation: u64,
        extent: (u32, u32),
        present_us: u64,
        at: Duration,
    ) {
        let mut state = self.lock();
        let SessionTransfers { totals, pending } = &mut *state;
        if let Some(copy) = producer {
            totals.host_real += 1;
            totals.record(copy);
        } else {
            totals.synth += 1;
        }
        if pending.count == 0 || generation >= pending.generation {
            pending.extent = extent;
            pending.generation = generation;
            pending.present_us = present_us;
        }
        pending.count = pending.count.saturating_add(1);
        if pending.samples.len() < 64 {
            // The first real buffer may be blank. Only further real frames
            // count towards sustained guest activity, even with interpolation.
            pending.samples.push(HostSample {
                at,
                guest_commit: producer.is_some() && totals.host_real > 1,
            });
        }
    }

    /// Exchange the two timestamp buffers under the same lock as the count.
    /// The compositor consumes the batch outside the producer's critical section.
    pub fn take_host_presents(&self, batch: &mut HostPresents) -> bool {
        batch.samples.clear();
        batch.count = 0;
        let mut state = self.lock();
        if state.pending.count == 0 {
            return false;
        }
        std::mem::swap(batch, &mut state.pending);
        true
    }

    #[cfg(any(unix, test))]
    pub(crate) fn record_end(&self, reason: &'static str) {
        self.lock().totals.host_export_end = Some(reason);
    }
}

/// The FG worker blitted the real input into a history texture. Preserve an earlier
/// known CPU copy or the producer's specific GPU fallback reason.
#[cfg(any(test, target_os = "android"))]
pub(crate) fn after_history_blit(copy: FrameCopy) -> FrameCopy {
    match copy {
        FrameCopy::CpuCopy(_) | FrameCopy::GpuBlit(_) => copy,
        FrameCopy::Direct | FrameCopy::Unknown(_) => FrameCopy::GpuBlit("framegen_history"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_known_transfers_and_keeps_synth_and_disconnect_out_of_denominator() {
        let tracker = TransferTracker::default();
        for copy in [
            FrameCopy::Direct,
            FrameCopy::Unknown("producer_unreported"),
            FrameCopy::GpuBlit("format_mismatch"),
            after_history_blit(FrameCopy::Direct),
            after_history_blit(FrameCopy::CpuCopy("producer_cpu_copy")),
        ] {
            tracker.record_host_post(Some(copy), 1, (640, 480), 0, Duration::ZERO);
        }
        tracker.record_wayland("shm-egl");
        tracker.record_wayland("dmabuf-egl");
        tracker.record_wayland("ahb-dmabuf-scanout");
        tracker.record_wayland("ahb-direct-host-test");
        tracker.record_wayland("unrecognized");
        tracker.record_host_post(None, 1, (640, 480), 0, Duration::ZERO);
        tracker.record_end("eof");
        let n = tracker.snapshot();
        assert_eq!((n.total(), n.direct, n.gpu_blit, n.cpu, n.unknown), (9, 1, 3, 2, 3));
        assert_eq!((n.host_real, n.synth), (5, 1));
        assert_eq!(n.host_export_end, Some("eof"));
        assert_eq!(n.fallback_reason, Some("presenter_unknown"));
        assert_eq!(TransferTracker::default().snapshot(), TransferCounts::default());
    }

    #[test]
    fn posts_keep_their_session_and_surface_even_when_the_worker_finishes_late() {
        let session = TransferTracker::default();
        let worker = session.clone();
        let next = TransferTracker::default();
        let mut batch = HostPresents::default();
        let post = |generation, extent, ms| {
            worker.record_host_post(Some(FrameCopy::Direct), generation, extent, ms * 1000, Duration::from_millis(ms));
        };
        assert!(!session.take_host_presents(&mut batch));
        post(1, (1280, 800), 1);
        post(1, (2322, 1038), 2);
        assert!(session.take_host_presents(&mut batch));
        assert_eq!((batch.count, batch.extent), (2, (2322, 1038)));
        assert!(!batch.samples[0].guest_commit);
        assert!(batch.samples[1].guest_commit);
        let storage = batch.samples.as_ptr();
        post(2, (800, 600), 3);
        session.record_host_post(None, 2, (800, 600), 71, Duration::from_millis(4));
        post(1, (1280, 800), 5);
        assert!(session.take_host_presents(&mut batch));
        assert_eq!((batch.count, session.snapshot().host_real, batch.generation), (3, 4, 2));
        assert_eq!((batch.extent, batch.present_us), ((800, 600), 71));
        assert_eq!(batch.samples, [(3, true), (4, false), (5, true)].map(|(ms, guest_commit)| {
            HostSample { at: Duration::from_millis(ms), guest_commit }
        }));
        post(1, (640, 480), 6);
        assert!(!next.take_host_presents(&mut batch));
        assert!(session.take_host_presents(&mut batch));
        assert_eq!((batch.count, batch.generation), (1, 1));
        assert_eq!(batch.samples.as_ptr(), storage);
        assert!(!session.take_host_presents(&mut batch));
        assert!(batch.samples.is_empty());
    }

    #[test]
    fn stalled_consumers_bound_samples_but_keep_all_submissions_and_last_extent() {
        let tracker = TransferTracker::default();
        let mut batch = HostPresents::default();
        for i in 1..=100 {
            tracker.record_host_post(None, 0, (i, 32), 4, Duration::from_millis(i.into()));
        }
        assert!(tracker.take_host_presents(&mut batch));
        assert_eq!((batch.count, tracker.snapshot().host_real, batch.extent), (100, 0, (100, 32)));
        assert_eq!(batch.samples.len(), 64);
        assert!(batch.samples.iter().all(|sample| !sample.guest_commit));
        tracker.lock().pending.count = u64::MAX;
        tracker.record_host_post(None, 0, (1, 2), 3, Duration::ZERO);
        assert!(tracker.take_host_presents(&mut batch));
        assert_eq!((batch.count, batch.extent), (u64::MAX, (1, 2)));
    }
}
