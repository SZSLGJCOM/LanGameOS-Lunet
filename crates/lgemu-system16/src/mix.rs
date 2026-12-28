//! Output-rate helper for the System 16 sound paths: resampling a chip DAC
//! level to the host rate. The speaker mix is `lgemu_ym2151::speaker`.

use std::collections::VecDeque;

/// Box-filters a piecewise-constant DAC level, advanced in source ticks, into
/// samples at the output rate. Positions are kept in exact integer units
/// (`source_hz * sample_rate` per second), so no time is lost across frames.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct LevelResampler {
    source_hz: u64,
    sample_rate: u64,
    /// Progress through the current output sample, in units of
    /// `1 / (source_hz * sample_rate)` s; a sample completes at `source_hz`.
    phase: u64,
    accumulator: f64,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::deque::<_, f32, 44100>")]
    pending: VecDeque<f32>,
}

impl LevelResampler {
    pub(crate) fn new(source_hz: u64, sample_rate: u32) -> Self {
        Self {
            source_hz,
            sample_rate: u64::from(sample_rate),
            phase: 0,
            accumulator: 0.0,
            pending: VecDeque::new(),
        }
    }

    /// Holds `level` for `ticks` source ticks.
    pub(crate) fn advance(&mut self, level: f32, ticks: u32) {
        let level = f64::from(level);
        let mut units = u64::from(ticks) * self.sample_rate;
        while units > 0 {
            let needed = self.source_hz - self.phase;
            if units < needed {
                self.accumulator += level * units as f64;
                self.phase += units;
                return;
            }
            self.accumulator += level * needed as f64;
            self.pending
                .push_back((self.accumulator / self.source_hz as f64) as f32);
            self.accumulator = 0.0;
            self.phase = 0;
            units -= needed;
        }
    }

    /// Fills `output` with completed samples, oldest first; if the source has
    /// not been advanced far enough the rest holds `hold`.
    pub(crate) fn write_samples(&mut self, output: &mut [f32], hold: f32) {
        for sample in output {
            *sample = self.pending.pop_front().unwrap_or(hold);
        }
    }

    #[cfg(test)]
    pub(crate) fn pending_len(&self) -> usize {
        self.pending.len()
    }
}

impl LevelResampler {
    pub(crate) fn validate_state(&self, candidate: &Self) -> Result<(), String> {
        if candidate.source_hz != self.source_hz
            || candidate.sample_rate != self.sample_rate
            || candidate.source_hz == 0
            || candidate.sample_rate == 0
            || candidate.phase >= candidate.source_hz
            || !candidate.accumulator.is_finite()
            || candidate.accumulator.abs() > candidate.phase as f64
            || candidate.pending.len() > candidate.sample_rate as usize
            || candidate
                .pending
                .iter()
                .any(|v| !v.is_finite() || !(-1.0..=1.0).contains(v))
        {
            return Err("System16 DAC resampler state has invalid clock, phase or samples".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_averages_levels_over_each_output_sample() {
        // 4 source ticks per output sample.
        let mut resampler = LevelResampler::new(400, 100);
        resampler.advance(1.0, 2);
        resampler.advance(-1.0, 2);
        resampler.advance(0.5, 5);
        let mut output = [9.0; 3];
        resampler.write_samples(&mut output, 0.25);
        assert_eq!(output, [0.0, 0.5, 0.25]);
    }

    #[test]
    fn resampler_keeps_exact_time_for_non_integer_ratios() {
        // 400 kHz MCU cycles to 44.1 kHz: 60 frames of 6666.67 cycles.
        let mut resampler = LevelResampler::new(400_000, 44_100);
        let mut cycle_remainder = 0_u64;
        for _ in 0..60 {
            let total = 400_000 + cycle_remainder;
            cycle_remainder = total % 60;
            for _ in 0..(total / 60) {
                resampler.advance(0.5, 1);
            }
        }
        assert_eq!(resampler.pending_len(), 44_100);
    }
}
