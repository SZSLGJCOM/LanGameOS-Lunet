//! Board-side view of the latest published frame, without a per-frame copy.
//!
//! Every product core (CPS-2, CPS-3, NeoGeo MVS, System 16) owns an RGBA output buffer that is
//! only rewritten while it runs a frame, so the board borrows that buffer directly. The board
//! owns pixels only when the core cannot be their source:
//!
//! - the placeholder published before the first completed frame, and
//! - the frame captured by a loaded checkpoint (core states carry machine state, not the
//!   presentation buffer), which stays published until the next completed frame.
//!
//! Save states read the frame through [`PublishedFrame::resolve`] at save time, so the
//! checkpoint stores exactly the pixels the board was publishing.

/// The frame a board publishes. Frames are no longer copied: after a completed frame the board
/// borrows the core's output buffer directly.
///
/// Intentional trade-off: if a core's `run_frame` returns an error after it has started drawing,
/// the published frame is the core's partially drawn (or freshly drawn) buffer, not the last
/// completed frame as the former per-frame copy kept. After a state load, the frame stored in
/// the checkpoint stays published until the next frame completes.
#[derive(Clone, Debug)]
pub(super) struct PublishedFrame {
    held: Option<Vec<u8>>,
}

impl PublishedFrame {
    /// Publishes board-owned `pixels` until the core completes its first frame.
    pub fn placeholder(pixels: Vec<u8>) -> Self {
        Self { held: Some(pixels) }
    }

    /// The core completed a frame: its own output buffer is the published frame from now on.
    pub fn core_completed_frame(&mut self) {
        self.held = None;
    }

    /// Publishes a loaded checkpoint's captured frame until the next completed frame.
    pub fn restore(&mut self, pixels: Vec<u8>) {
        self.held = Some(pixels);
    }

    /// Returns the published frame; `core` is the core's current output buffer.
    pub fn resolve<'a>(&'a self, core: &'a [u8]) -> &'a [u8] {
        self.held.as_deref().unwrap_or(core)
    }
}

#[cfg(test)]
mod tests {
    use super::PublishedFrame;

    #[test]
    fn placeholder_then_core_buffer_then_restored_frame_until_next_completed_frame() {
        let core = [1_u8, 2, 3, 4];
        let mut frame = PublishedFrame::placeholder(vec![0, 0, 0, 0xff]);
        assert_eq!(frame.resolve(&core), &[0, 0, 0, 0xff]);

        frame.core_completed_frame();
        assert_eq!(frame.resolve(&core).as_ptr(), core.as_ptr());

        frame.restore(vec![9, 9, 9, 9]);
        assert_eq!(frame.resolve(&core), &[9, 9, 9, 9]);
        let cloned = frame.clone();
        assert_eq!(cloned.resolve(&core), &[9, 9, 9, 9]);

        frame.core_completed_frame();
        assert_eq!(frame.resolve(&core).as_ptr(), core.as_ptr());
    }
}
