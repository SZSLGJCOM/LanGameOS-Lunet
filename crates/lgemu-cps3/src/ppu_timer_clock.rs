//! Bounded conversion from documented SH7604 core cycles to existing PPU timer microseconds.
//!
//! This is deliberately narrower than a CPS-3 board clock: it excludes bus wait states, does not
//! advance reference-video/VBlank timing, and only feeds the PPU's existing microsecond timers.

/// Reference internal SH7604 core frequency used by the bounded CPS-3 PPU timer runner.
///
/// The reviewed CPS-3 reference configuration supplies a 6.25 MHz external clock and an internal
/// four-times multiplier. This constant therefore describes the resulting 25 MHz core reference,
/// not a complete board timing model.
pub const CPS3_REFERENCE_MAIN_CPU_INTERNAL_CORE_HZ: u32 = 25_000_000;

/// Whole reference core cycles in one PPU timer microsecond.
pub const CPS3_REFERENCE_MAIN_CPU_CORE_CYCLES_PER_PPU_MICROSECOND: u8 =
    (CPS3_REFERENCE_MAIN_CPU_INTERNAL_CORE_HZ / 1_000_000) as u8;

const CPS3_REFERENCE_VIDEO_TICK_NUMERATOR_PER_CORE_CYCLE: u64 = 42_954_545;
const CPS3_REFERENCE_VIDEO_TICK_DENOMINATOR_PER_CORE_CYCLE: u64 = 125_000_000;

/// Caller-owned fractional state for the bounded PPU timer clock.
///
/// Keep one instance for the lifetime of a running board. Resetting it is an explicit host choice:
/// CPU reset alone does not establish a new board-time phase.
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
pub struct Cps3PpuTimerClock {
    residual_core_cycles: u8,
}

impl Cps3PpuTimerClock {
    pub const fn new() -> Self {
        Self {
            residual_core_cycles: 0,
        }
    }

    /// Returns the accumulated reference core cycles that have not yet formed one microsecond.
    pub const fn residual_core_cycles(self) -> u8 {
        self.residual_core_cycles
    }

    /// Converts documented minimum core cycles into whole PPU timer microseconds.
    ///
    /// The source core accounting deliberately excludes bus wait states, so callers must treat
    /// this as a bounded timer-driving reference rather than a cycle-accurate board clock.
    pub fn advance_minimum_core_cycles(&mut self, core_cycles: u8) -> u32 {
        let total_cycles = u16::from(self.residual_core_cycles) + u16::from(core_cycles);
        let cycles_per_microsecond =
            u16::from(CPS3_REFERENCE_MAIN_CPU_CORE_CYCLES_PER_PPU_MICROSECOND);
        let elapsed_microseconds = total_cycles / cycles_per_microsecond;
        self.residual_core_cycles = (total_cycles % cycles_per_microsecond) as u8;
        u32::from(elapsed_microseconds)
    }
}

/// Caller-owned fractional state for the initial CPS-3 PPU-timer and reference-video clocks.
///
/// It converts documented SH7604 minimum core cycles into the existing PPU microsecond timers and
/// the existing reference-video tick unit. It intentionally does not model bus waits, rendering,
/// audio, input sampling, or a complete hardware event loop.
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
pub struct Cps3ReferenceBoardClock {
    ppu_timer_clock: Cps3PpuTimerClock,
    video_tick_numerator_remainder: u64,
}

/// One bounded conversion from documented SH7604 core cycles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cps3ReferenceBoardClockAdvance {
    /// Whole microseconds supplied to the existing bounded PPU timers.
    pub ppu_elapsed_microseconds: u32,
    /// Whole ticks supplied to the existing bounded reference-video profile.
    pub reference_video_ticks: u64,
}

impl Cps3ReferenceBoardClock {
    pub(crate) fn validate_state(&self) -> Result<(), crate::Cps3StateError> {
        crate::state::require(
            self.ppu_timer_clock.residual_core_cycles < 25
                && self.video_tick_numerator_remainder < 125_000_000,
            "board clock remainder",
        )
    }

    pub const fn new() -> Self {
        Self {
            ppu_timer_clock: Cps3PpuTimerClock::new(),
            video_tick_numerator_remainder: 0,
        }
    }

    /// Returns the nested PPU timer fractional state without permitting an implicit reset.
    pub const fn ppu_timer_clock(self) -> Cps3PpuTimerClock {
        self.ppu_timer_clock
    }

    /// Converts documented minimum core cycles into both existing bounded timer domains.
    ///
    /// The video ratio comes from the reviewed initial reference configuration's
    /// `42_954_545 / 5` video clock and 25 MHz internal SH7604 core reference. Residual numerator
    /// state preserves the fractional ratio across interval boundaries.
    pub fn advance_minimum_core_cycles(
        &mut self,
        core_cycles: u8,
    ) -> Cps3ReferenceBoardClockAdvance {
        let ppu_elapsed_microseconds = self
            .ppu_timer_clock
            .advance_minimum_core_cycles(core_cycles);
        let video_tick_numerator = self.video_tick_numerator_remainder
            + u64::from(core_cycles) * CPS3_REFERENCE_VIDEO_TICK_NUMERATOR_PER_CORE_CYCLE;
        let reference_video_ticks =
            video_tick_numerator / CPS3_REFERENCE_VIDEO_TICK_DENOMINATOR_PER_CORE_CYCLE;
        self.video_tick_numerator_remainder =
            video_tick_numerator % CPS3_REFERENCE_VIDEO_TICK_DENOMINATOR_PER_CORE_CYCLE;

        Cps3ReferenceBoardClockAdvance {
            ppu_elapsed_microseconds,
            reference_video_ticks,
        }
    }

    /// Converts a batch of minimum core cycles at once.
    ///
    /// Both domains only accumulate a remainder, so this returns the sums of, and leaves the
    /// same state as, advancing the batch's instructions one at a time with
    /// [`Self::advance_minimum_core_cycles`].
    pub(crate) fn advance_core_cycle_batch(
        &mut self,
        core_cycles: u32,
    ) -> Cps3ReferenceBoardClockAdvance {
        let cycles_per_microsecond =
            u64::from(CPS3_REFERENCE_MAIN_CPU_CORE_CYCLES_PER_PPU_MICROSECOND);
        let total_cycles =
            u64::from(self.ppu_timer_clock.residual_core_cycles) + u64::from(core_cycles);
        self.ppu_timer_clock.residual_core_cycles = (total_cycles % cycles_per_microsecond) as u8;
        let video_tick_numerator = self.video_tick_numerator_remainder
            + u64::from(core_cycles) * CPS3_REFERENCE_VIDEO_TICK_NUMERATOR_PER_CORE_CYCLE;
        self.video_tick_numerator_remainder =
            video_tick_numerator % CPS3_REFERENCE_VIDEO_TICK_DENOMINATOR_PER_CORE_CYCLE;
        Cps3ReferenceBoardClockAdvance {
            ppu_elapsed_microseconds: (total_cycles / cycles_per_microsecond) as u32,
            reference_video_ticks: video_tick_numerator
                / CPS3_REFERENCE_VIDEO_TICK_DENOMINATOR_PER_CORE_CYCLE,
        }
    }

    /// Fewest core cycles from this state whose conversion yields at least `microseconds`
    /// (at least one) PPU microseconds.
    pub(crate) fn core_cycles_until_ppu_microseconds(&self, microseconds: u32) -> u64 {
        u64::from(microseconds.max(1))
            * u64::from(CPS3_REFERENCE_MAIN_CPU_CORE_CYCLES_PER_PPU_MICROSECOND)
            - u64::from(self.ppu_timer_clock.residual_core_cycles)
    }

    /// Fewest core cycles from this state whose conversion yields at least `ticks` (at least
    /// one) reference video ticks.
    pub(crate) fn core_cycles_until_video_ticks(&self, ticks: u32) -> u64 {
        (u64::from(ticks.max(1)) * CPS3_REFERENCE_VIDEO_TICK_DENOMINATOR_PER_CORE_CYCLE
            - self.video_tick_numerator_remainder)
            .div_ceil(CPS3_REFERENCE_VIDEO_TICK_NUMERATOR_PER_CORE_CYCLE)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CPS3_REFERENCE_MAIN_CPU_CORE_CYCLES_PER_PPU_MICROSECOND,
        CPS3_REFERENCE_MAIN_CPU_INTERNAL_CORE_HZ, Cps3PpuTimerClock, Cps3ReferenceBoardClock,
        Cps3ReferenceBoardClockAdvance,
    };

    #[test]
    fn reference_clock_accumulates_fractional_minimum_core_cycles_without_losing_time() {
        assert_eq!(CPS3_REFERENCE_MAIN_CPU_INTERNAL_CORE_HZ, 25_000_000);
        assert_eq!(CPS3_REFERENCE_MAIN_CPU_CORE_CYCLES_PER_PPU_MICROSECOND, 25);

        let mut clock = Cps3PpuTimerClock::new();
        assert_eq!(clock.advance_minimum_core_cycles(24), 0);
        assert_eq!(clock.residual_core_cycles(), 24);
        assert_eq!(clock.advance_minimum_core_cycles(1), 1);
        assert_eq!(clock.residual_core_cycles(), 0);
        assert_eq!(clock.advance_minimum_core_cycles(255), 10);
        assert_eq!(clock.residual_core_cycles(), 5);
    }

    #[test]
    fn reference_board_clock_preserves_the_video_fraction_across_core_cycle_boundaries() {
        let mut clock = Cps3ReferenceBoardClock::new();

        let first = clock.advance_minimum_core_cycles(2);
        assert_eq!(first.ppu_elapsed_microseconds, 0);
        assert_eq!(first.reference_video_ticks, 0);

        let second = clock.advance_minimum_core_cycles(1);
        assert_eq!(second.ppu_elapsed_microseconds, 0);
        assert_eq!(second.reference_video_ticks, 1);

        let third = clock.advance_minimum_core_cycles(22);
        assert_eq!(third.ppu_elapsed_microseconds, 1);
        assert_eq!(third.reference_video_ticks, 7);
        assert_eq!(clock.ppu_timer_clock().residual_core_cycles(), 0);
    }

    #[test]
    fn batched_core_cycles_match_per_instruction_advancing() {
        let mut seed: u32 = 0x9e37_79b9;
        let mut stepped = Cps3ReferenceBoardClock::new();
        let mut batched = Cps3ReferenceBoardClock::new();
        for _ in 0..2_000 {
            let mut batch = 0_u32;
            let (mut microseconds, mut ticks) = (0_u32, 0_u64);
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            for _ in 0..seed >> 24 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let cycles = (seed >> 16) as u8;
                batch += u32::from(cycles);
                let advance = stepped.advance_minimum_core_cycles(cycles);
                microseconds += advance.ppu_elapsed_microseconds;
                ticks += advance.reference_video_ticks;
            }
            let advance = batched.advance_core_cycle_batch(batch);
            assert_eq!(advance.ppu_elapsed_microseconds, microseconds);
            assert_eq!(advance.reference_video_ticks, ticks);
            assert_eq!(batched, stepped);
        }
    }

    #[test]
    fn core_cycle_deadlines_are_the_exact_first_crossing() {
        let mut seed: u32 = 0x0bad_5eed;
        let mut clock = Cps3ReferenceBoardClock::new();
        for _ in 0..500 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            clock.advance_core_cycle_batch(seed >> 20);
            let target = (seed >> 8) % 700 + 1;
            for (deadline, reached) in [
                (
                    clock.core_cycles_until_ppu_microseconds(target),
                    (|advance: Cps3ReferenceBoardClockAdvance| {
                        u64::from(advance.ppu_elapsed_microseconds)
                    }) as fn(Cps3ReferenceBoardClockAdvance) -> u64,
                ),
                (
                    clock.core_cycles_until_video_ticks(target),
                    |advance: Cps3ReferenceBoardClockAdvance| advance.reference_video_ticks,
                ),
            ] {
                assert!(deadline >= 1);
                let before = reached(clock.clone().advance_core_cycle_batch(deadline as u32 - 1));
                let at = reached(clock.clone().advance_core_cycle_batch(deadline as u32));
                assert!(
                    before < u64::from(target),
                    "one cycle earlier must not reach"
                );
                assert!(at >= u64::from(target), "the deadline must reach");
            }
        }
    }
}
