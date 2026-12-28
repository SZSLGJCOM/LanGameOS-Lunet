//! Per-family main-CPU and i8751 frame budgets at the MAME screen rate.
//!
//! 16A refreshes at 60/1 Hz (`segas16a.cpp` `set_refresh_hz(60)`); 16B at
//! 25.1748 MHz / (4 * 400 * 262) = 62_937 / 1_048 Hz (`segas16b.cpp`
//! `set_raw`). Fractional cycles carry into the next frame, so the running
//! totals equal the exact rational time with no drift.

use crate::media::System16BoardFamily;
use crate::sound::clock::{FrameDivider, FrameRate};
use crate::sound::{SYSTEM16A_FRAME_RATE, SYSTEM16B_FRAME_RATE};

/// Main 68000 clock in MAME `segas16a`/`segas16b`: 10 MHz (20 MHz XTAL / 2).
const MAIN_CPU_CLOCK_HZ: u64 = 10_000_000;
/// Intel 8751 oscillator (8 MHz); one machine cycle is 12 oscillator periods.
const MCU_OSCILLATOR_HZ: u64 = 8_000_000;
const MCU_OSCILLATOR_PERIODS_PER_CYCLE: u64 = 12;

/// The screen refresh of `family`, as an exact rational rate.
pub(crate) const fn frame_rate(family: System16BoardFamily) -> FrameRate {
    match family {
        System16BoardFamily::System18 => {
            panic!("System 18 is rejected by System16ExecutionProbe::try_new")
        }
        System16BoardFamily::System16A => SYSTEM16A_FRAME_RATE,
        System16BoardFamily::System16B => SYSTEM16B_FRAME_RATE,
    }
}

/// Whole main-CPU and MCU cycles granted to successive frames.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct System16FrameClock {
    main: FrameDivider,
    mcu: FrameDivider,
}

/// Cycle budgets of one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct System16FrameBudget {
    pub main_cycles: u64,
    pub mcu_cycles: u64,
}

impl System16FrameClock {
    pub(crate) fn new(family: System16BoardFamily) -> Self {
        let rate = frame_rate(family);
        // MCU cycles per second are 8 MHz / 12; fold the 12 into the rate.
        let mcu_rate = FrameRate {
            numerator: rate.numerator * MCU_OSCILLATOR_PERIODS_PER_CYCLE,
            denominator: rate.denominator,
        };
        Self {
            main: FrameDivider::new(MAIN_CPU_CLOCK_HZ, rate),
            mcu: FrameDivider::new(MCU_OSCILLATOR_HZ, mcu_rate),
        }
    }

    pub(crate) fn next_frame(&mut self) -> System16FrameBudget {
        System16FrameBudget {
            main_cycles: self.main.next_frame(),
            mcu_cycles: self.mcu.next_frame(),
        }
    }

    /// Rejects a restored clock with another rate or an out-of-range phase.
    pub(crate) fn validate_state(&self, candidate: &Self) -> Result<(), String> {
        self.main.validate_state(&candidate.main)?;
        self.mcu.validate_state(&candidate.mcu)
    }
}

#[cfg(test)]
#[path = "frame_clock_tests.rs"]
mod tests;
