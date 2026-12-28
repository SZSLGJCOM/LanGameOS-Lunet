//! Wayland presentation feedback uses CLOCK_MONOTONIC. A SurfaceControl
//! transaction can reach the display after its frame callback has completed.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, OnceLock};
use std::task::Poll;
use std::time::Duration;

use smithay::output::{Output, PhysicalProperties, Subpixel};
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Clock, Monotonic, Time};
use smithay::wayland::compositor::with_states;
use smithay::wayland::presentation::{
    PresentationFeedbackCachedState, PresentationFeedbackCallback, PresentationState, Refresh,
};

use super::{CompositorWake, LunetCompositor};

#[derive(Debug)]
enum ScanoutResult {
    Observed(Duration),
    Fence(OwnedFd),
    Discarded,
}

/// Shared only by the report for one transaction and its completion callback.
#[derive(Debug, Clone, Default)]
pub(super) struct ScanoutReceipt(Arc<OnceLock<ScanoutResult>>);

/// Completes the display feedback for one transaction. Dropping the token
/// without a completion discards the feedback.
#[must_use]
#[derive(Debug)]
pub struct ScanoutPresentation {
    receipt: ScanoutReceipt,
    wake: CompositorWake,
}

impl ScanoutPresentation {
    pub(super) fn track(
        slot: &OnceLock<ScanoutReceipt>,
        wake: &CompositorWake,
    ) -> Option<Self> {
        let receipt = ScanoutReceipt::default();
        slot.set(receipt.clone()).ok()?;
        Some(Self { receipt, wake: wake.clone() })
    }

    /// Supply a present fence, or the MONOTONIC observation time if the
    /// platform confirmed display without providing a fence.
    pub fn presented(self, fence: Option<OwnedFd>, observed: Duration) {
        let result = fence.map_or(ScanoutResult::Observed(observed), ScanoutResult::Fence);
        let _ = self.receipt.0.set(result);
    }
}

impl Drop for ScanoutPresentation {
    fn drop(&mut self) {
        self.receipt.0.get_or_init(|| ScanoutResult::Discarded);
        self.wake.notify();
    }
}

struct Pending {
    receipt: ScanoutReceipt,
    feedback: Vec<PresentationFeedbackCallback>,
    refresh: Option<Duration>,
}

impl Pending {
    fn display_time(&self) -> Poll<Option<Duration>> {
        match self.receipt.0.get() {
            None => Poll::Pending,
            Some(ScanoutResult::Observed(at)) => Poll::Ready(Some(*at)),
            Some(ScanoutResult::Discarded) => Poll::Ready(None),
            Some(ScanoutResult::Fence(fd)) => crate::sync_file::poll_signal_time_ns(fd.as_raw_fd())
                .map(|time| time.map(Duration::from_nanos)),
        }
    }
}

/// Presentation-time global; the feedback itself is paced by [`super::pacing::Pacer`].
pub(super) struct Presentation {
    _global: PresentationState,
    output: Output,
    pending: Vec<Pending>,
}

impl Presentation {
    pub(super) fn new(dh: &DisplayHandle) -> Self {
        let clk_id = Clock::<Monotonic>::new().id() as u32;
        let output = Output::new(
            "lunet-android".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Lunet".into(),
                model: "Android window".into(),
            },
        );
        Self {
            _global: PresentationState::new::<LunetCompositor>(dh, clk_id),
            output,
            pending: Vec::new(),
        }
    }

    /// Take the feedback committed with `surface`'s new content.
    pub(super) fn take_feedback(surface: &WlSurface) -> Vec<PresentationFeedbackCallback> {
        with_states(surface, |states| {
            std::mem::take(
                &mut states
                    .cached_state
                    .get::<PresentationFeedbackCachedState>()
                    .current()
                    .callbacks,
            )
        })
    }

    pub(super) fn reported(
        &mut self,
        feedback: Vec<PresentationFeedbackCallback>,
        at: Duration,
        refresh: Option<Duration>,
        scanout: Option<ScanoutReceipt>,
    ) {
        if let Some(receipt) = scanout {
            self.pending.push(Pending { receipt, feedback, refresh });
        } else {
            self.presented(feedback, at, refresh);
        }
    }

    pub(super) fn fences(&self) -> impl Iterator<Item = &OwnedFd> {
        self.pending.iter().filter_map(|item| match item.receipt.0.get()? {
            ScanoutResult::Fence(fd) => Some(fd),
            _ => None,
        })
    }

    pub(super) fn collect(&mut self) {
        let mut index = 0;
        while index < self.pending.len() {
            let Poll::Ready(at) = self.pending[index].display_time() else {
                index += 1;
                continue;
            };
            let item = self.pending.remove(index);
            match at {
                Some(at) => self.presented(item.feedback, at, item.refresh),
                None => Self::discarded(item.feedback),
            }
        }
    }

    pub(super) fn stop(&mut self) {
        self.collect();
        for pending in self.pending.drain(..) {
            Self::discarded(pending.feedback);
        }
    }

    fn presented(
        &self,
        feedback: Vec<PresentationFeedbackCallback>,
        at: Duration,
        refresh: Option<Duration>,
    ) {
        if feedback.is_empty() {
            return;
        }
        let refresh = refresh.map_or(Refresh::Unknown, Refresh::Fixed);
        for callback in feedback {
            callback.presented(
                &self.output,
                Time::<Monotonic>::from(at),
                refresh,
                // No hardware retrace counter is available for this output.
                0,
                wp_presentation_feedback::Kind::empty(),
            );
        }
    }

    pub(super) fn discarded(feedback: Vec<PresentationFeedbackCallback>) {
        for callback in feedback {
            callback.discarded();
        }
    }
}
