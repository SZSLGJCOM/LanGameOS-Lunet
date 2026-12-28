//! Exact integer time bases of the sound board: frame rates, whole ticks
//! per frame, and conversion between clock domains without drift.

/// Frame rate expressed as `numerator / denominator` Hz.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct FrameRate {
    pub(crate) numerator: u64,
    pub(crate) denominator: u64,
}

/// Splits a per-second tick count into whole ticks per frame, carrying the remainder.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct FrameDivider {
    ticks_per_second: u64,
    rate: FrameRate,
    remainder: u64,
}

impl FrameDivider {
    pub(crate) const fn new(ticks_per_second: u64, rate: FrameRate) -> Self {
        Self {
            ticks_per_second,
            rate,
            remainder: 0,
        }
    }

    pub(crate) fn next_frame(&mut self) -> u64 {
        let total = self.ticks_per_second * self.rate.denominator + self.remainder;
        self.remainder = total % self.rate.numerator;
        total / self.rate.numerator
    }
}

/// Converts Z80 T-states into sound-chip clock cycles without losing fractions.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct ClockConverter {
    source_hz: u64,
    target_hz: u64,
    remainder: u64,
}

impl ClockConverter {
    pub(crate) const fn new(source_hz: u64, target_hz: u32) -> Self {
        Self {
            source_hz,
            target_hz: target_hz as u64,
            remainder: 0,
        }
    }

    pub(crate) fn convert(&mut self, source_ticks: u32) -> u32 {
        let total = u64::from(source_ticks) * self.target_hz + self.remainder;
        self.remainder = total % self.source_hz;
        (total / self.source_hz) as u32
    }
}

impl FrameDivider {
    pub(crate) fn validate_state(&self, candidate: &Self) -> Result<(), String> {
        if candidate.ticks_per_second != self.ticks_per_second
            || candidate.rate.numerator != self.rate.numerator
            || candidate.rate.denominator != self.rate.denominator
            || candidate.rate.numerator == 0
            || candidate.remainder >= candidate.rate.numerator
        {
            return Err("System16 frame clock or phase mismatch".into());
        }
        Ok(())
    }
}

impl ClockConverter {
    pub(crate) fn validate_state(&self, candidate: &Self) -> Result<(), String> {
        if candidate.source_hz != self.source_hz
            || candidate.target_hz != self.target_hz
            || candidate.source_hz == 0
            || candidate.remainder >= candidate.source_hz
        {
            return Err("System16 sound clock or phase mismatch".into());
        }
        Ok(())
    }
}
