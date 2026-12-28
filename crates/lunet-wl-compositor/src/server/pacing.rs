//! Frame pacing between client commits and the present thread.
//!
//! A commit of a toplevel tree does not complete its `wl_surface.frame` callbacks; they ride with
//! the next frame handed to the present thread and complete when that frame was presented (or
//! the presenter reported it could not show it). This keeps the frame-callback contract: "now is
//! a good time to draw the next frame" is sent after the previous frame reached the window.
//!
//! At most [`MAX_IN_FLIGHT`] frames are with the present thread: one being presented and one
//! queued behind it, so the copy of frame N+1 overlaps the present of frame N. A new commit is
//! copied as soon as fewer frames are in flight. Only when both slots are taken does a commit
//! stay pending, and a later commit then replaces it before it was ever copied.
//!
//! FIFO versus mailbox is not negotiated on the wire, so it is told apart by behaviour: a
//! FIFO-paced client (Mesa WSI FIFO, or any client waiting for its frame callback) has at most
//! one commit outstanding before its callback completes, so it never meets two frames in flight
//! and every commit is presented. Replacement only happens to a client that committed again
//! while two of its frames were still unpresented, i.e. one that does not wait for frame
//! callbacks (mailbox/immediate); for it the newest content wins, as wl_surface.commit defines.

use std::collections::VecDeque;
use std::time::Duration;

use crate::frame_limiter::FrameLimiter;

/// Frames handed to the present thread and not yet reported back.
pub(super) const MAX_IN_FLIGHT: usize = 2;

/// Identifier of one frame handed to the present thread.
pub(super) type FrameId = u64;

/// Frame callbacks and presentation feedback submitted with the same content.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Riders<C, F> {
    pub(super) callbacks: Vec<C>,
    pub(super) feedback: Vec<F>,
}

impl<C, F> Default for Riders<C, F> {
    fn default() -> Self {
        Self {
            callbacks: Vec::new(),
            feedback: Vec::new(),
        }
    }
}

/// Result of one commit for the pacer's caller.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Committed<F> {
    /// Feedback of a pending commit that was replaced before it was copied: report discarded.
    pub(super) discarded: Vec<F>,
    /// Whether this commit replaced a pending one (counted as a dropped mailbox frame).
    pub(super) replaced: bool,
}

/// Pacing state; generic over the callback types so it is testable without a Wayland client.
#[derive(Debug)]
pub(super) struct Pacer<C, F> {
    pending: Option<Riders<C, F>>,
    in_flight: VecDeque<(FrameId, Riders<C, F>)>,
    next_id: FrameId,
    replaced: u64,
    limiter: FrameLimiter,
}

impl<C, F> Default for Pacer<C, F> {
    fn default() -> Self {
        Self {
            pending: None,
            in_flight: VecDeque::new(),
            next_id: 1,
            replaced: 0,
            limiter: FrameLimiter::default(),
        }
    }
}

impl<C, F> Pacer<C, F> {
    pub(super) fn with_fps_limit(fps: Option<u32>) -> Self {
        Self {
            limiter: FrameLimiter::new(fps),
            ..Self::default()
        }
    }

    pub(super) fn set_fps_limit(&mut self, fps: Option<u32>) {
        self.limiter.set_fps(fps);
    }

    pub(super) fn fps_limit(&self) -> Option<u32> {
        self.limiter.fps()
    }

    pub(super) fn reset_limiter(&mut self) {
        self.limiter.reset();
    }
    /// A toplevel tree committed new content with these callbacks and feedback.
    pub(super) fn committed(&mut self, callbacks: Vec<C>, feedback: Vec<F>) -> Committed<F> {
        let replaced = self.pending.is_some();
        self.replaced += u64::from(replaced);
        let pending = self.pending.get_or_insert_with(Riders::default);
        // Frame callbacks of replaced content still complete with the frame that replaces it:
        // the client asked to hear when drawing again is useful, and that moment is unchanged.
        pending.callbacks.extend(callbacks);
        let discarded = std::mem::replace(&mut pending.feedback, feedback);
        Committed {
            discarded,
            replaced,
        }
    }

    /// Whether the pending content should be copied and handed over now (in-flight slots only).
    pub(super) fn can_submit(&self) -> bool {
        self.pending.is_some() && self.in_flight.len() < MAX_IN_FLIGHT
    }

    /// Whether the pending content can be submitted at monotonic time `now`, respecting both
    /// [`MAX_IN_FLIGHT`] and the optional FPS ceiling.
    pub(super) fn can_submit_at(&self, now: Duration) -> bool {
        self.can_submit() && self.limiter.is_ready(now)
    }

    /// Remaining time before a pending frame becomes eligible under the FPS limit.
    /// Returns [`Duration::ZERO`] if uncapped, already ready, or no pending frame can submit.
    pub(super) fn wait_duration(&self, now: Duration) -> Duration {
        if !self.can_submit() {
            return Duration::ZERO;
        }
        self.limiter.wait_duration(now)
    }

    /// The pending content was copied and handed to the present thread as frame `id`.
    pub(super) fn submit(&mut self) -> Option<FrameId> {
        if !self.can_submit() {
            return None;
        }
        let riders = self.pending.take()?;
        let id = self.next_id;
        self.next_id += 1;
        self.in_flight.push_back((id, riders));
        Some(id)
    }

    /// Rate-limited variant of [`Self::submit`] using monotonic timestamp `now`.
    pub(super) fn submit_at(&mut self, now: Duration) -> Option<FrameId> {
        if !self.can_submit_at(now) {
            return None;
        }
        let id = self.submit()?;
        self.limiter.note_submitted(now);
        Some(id)
    }

    /// The pending content could not be copied (unsupported or broken buffer): complete its
    /// callbacks now so the client is not stalled, and discard its feedback.
    pub(super) fn abandon_pending(&mut self) -> Riders<C, F> {
        self.pending.take().unwrap_or_default()
    }

    pub(super) fn requests_feedback(&self, id: FrameId) -> bool {
        self.in_flight
            .iter()
            .any(|(frame, riders)| *frame == id && !riders.feedback.is_empty())
    }

    /// The present thread finished frame `id`. Frames complete in submission order; an id that
    /// is not the oldest in flight is a presenter bug and completes nothing.
    pub(super) fn completed(&mut self, id: FrameId) -> Option<Riders<C, F>> {
        match self.in_flight.front() {
            Some((front, _)) if *front == id => self.in_flight.pop_front().map(|(_, r)| r),
            _ => None,
        }
    }

    /// The present thread is gone: everything in flight completes without being shown.
    pub(super) fn drain_in_flight(&mut self) -> Vec<Riders<C, F>> {
        self.in_flight.drain(..).map(|(_, r)| r).collect()
    }

    /// Commits whose content was replaced before it was copied.
    pub(super) fn replaced(&self) -> u64 {
        self.replaced
    }
}

#[cfg(test)]
#[path = "pacing_tests.rs"]
mod tests;
