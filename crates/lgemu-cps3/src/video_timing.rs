//! Caller-driven CPS-3 reference video timing for VBlank-source latching.
//!
//! The profile records only a version-locked mature-emulator starting geometry: 546 reference
//! ticks by 264 lines, with VBlank starting at line 224. A reference tick is not a hardware time
//! unit. It is not a claim about CPS-3 hardware reset phase, CRTC timing, or rendered scanlines.

/// Reference video ticks in one initial CPS-3 frame profile (`546 * 264`).
pub const CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME: u32 = 144_144;
/// Reference tick at which the initial profile enters VBlank (`546 * 224`).
pub const CPS3_REFERENCE_VIDEO_VBLANK_START_TICK: u32 = 122_304;

/// Observable phase within the caller-driven reference video profile.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3ReferenceVideoTimingState {
    tick_in_frame: u32,
}

impl Cps3ReferenceVideoTimingState {
    /// Returns the current tick phase within the reference frame.
    pub const fn tick_in_frame(self) -> u32 {
        self.tick_in_frame
    }

    /// Returns whether the current reference phase is inside VBlank.
    pub const fn in_vblank(self) -> bool {
        self.tick_in_frame >= CPS3_REFERENCE_VIDEO_VBLANK_START_TICK
    }
}

#[derive(Debug, Default, Clone, langameos_codec::SchemaWrite, langameos_codec::SchemaRead)]
#[wincode(crate = "langameos_codec::__wincode")]
pub(crate) struct Cps3ReferenceVideoTiming {
    tick_in_frame: u32,
}

impl Cps3ReferenceVideoTiming {
    /// Returns the current phase; `Default` begins at the reference visible-origin phase, not a
    /// claimed hardware reset phase.
    pub(crate) const fn state(&self) -> Cps3ReferenceVideoTimingState {
        Cps3ReferenceVideoTimingState {
            tick_in_frame: self.tick_in_frame,
        }
    }

    /// Ticks until the next VBlank rising edge; an advance by at least this many crosses it.
    #[inline]
    pub(crate) const fn ticks_until_vblank(&self) -> u32 {
        if self.tick_in_frame < CPS3_REFERENCE_VIDEO_VBLANK_START_TICK {
            CPS3_REFERENCE_VIDEO_VBLANK_START_TICK - self.tick_in_frame
        } else {
            CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME - self.tick_in_frame
                + CPS3_REFERENCE_VIDEO_VBLANK_START_TICK
        }
    }

    /// Advances a caller-provided count of reference video ticks.
    ///
    /// Returns `true` exactly when this interval crosses one or more VBlank rising edges. The
    /// arithmetic is constant-time even when the caller advances many frames at once. Callers get
    /// only that level-latch fact: this clock has no event queue and does not retain edge counts.
    pub(crate) fn advance(&mut self, ticks: u64) -> bool {
        if ticks == 0 {
            return false;
        }

        let ticks_until_vblank = self.ticks_until_vblank();
        let vblank_risen = ticks >= u64::from(ticks_until_vblank);
        let frame_ticks = u64::from(CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME);
        self.tick_in_frame =
            ((u64::from(self.tick_in_frame) + ticks % frame_ticks) % frame_ticks) as u32;
        vblank_risen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advancing_to_the_reference_boundary_latches_one_vblank_rising_edge() {
        let mut timing = Cps3ReferenceVideoTiming::default();

        assert!(!timing.advance(u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK - 1)));
        assert_eq!(
            timing.state(),
            Cps3ReferenceVideoTimingState {
                tick_in_frame: CPS3_REFERENCE_VIDEO_VBLANK_START_TICK - 1
            }
        );
        assert!(!timing.state().in_vblank());

        assert!(timing.advance(1));
        assert!(timing.state().in_vblank());
        assert_eq!(
            timing.state().tick_in_frame(),
            CPS3_REFERENCE_VIDEO_VBLANK_START_TICK
        );
    }

    #[test]
    fn large_advances_wrap_in_constant_space_and_detect_future_vblank_edges() {
        let mut timing = Cps3ReferenceVideoTiming::default();
        let frame_ticks = u64::from(CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME);

        assert!(timing.advance(frame_ticks * 1_000_000 + 7));
        assert_eq!(timing.state().tick_in_frame(), 7);
        assert!(!timing.state().in_vblank());
        assert!(!timing.advance(0));
        assert_eq!(timing.state().tick_in_frame(), 7);
    }

    #[test]
    fn next_vblank_edge_is_not_repeated_while_the_profile_remains_in_vblank() {
        let mut timing = Cps3ReferenceVideoTiming::default();
        let frame_ticks = u64::from(CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME);

        assert!(timing.advance(u64::from(CPS3_REFERENCE_VIDEO_VBLANK_START_TICK)));
        assert!(timing.state().in_vblank());
        assert!(!timing.advance(frame_ticks - 1));
        assert_eq!(
            timing.state().tick_in_frame(),
            CPS3_REFERENCE_VIDEO_VBLANK_START_TICK - 1
        );
        assert!(timing.advance(1));
        assert_eq!(
            timing.state().tick_in_frame(),
            CPS3_REFERENCE_VIDEO_VBLANK_START_TICK
        );
    }

    #[test]
    fn maximum_advance_has_a_bounded_phase_and_only_reports_a_latched_edge() {
        let mut timing = Cps3ReferenceVideoTiming::default();
        let frame_ticks = u64::from(CPS3_REFERENCE_VIDEO_TICKS_PER_FRAME);

        assert!(timing.advance(u64::MAX));
        assert_eq!(
            timing.state().tick_in_frame(),
            (u64::MAX % frame_ticks) as u32
        );
    }
}
