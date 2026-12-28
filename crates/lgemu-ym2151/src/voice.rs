//! FM voices: per-FM-sample operator phase, envelope, algorithm routing and
//! output mix of the YM2151, with ymfm's modulation, feedback, noise and DAC
//! clamp scaling. Phase, envelopes, sine lookup and the L/R mix are a
//! deterministic integer / fixed-point model; register decoding of pitch
//! (key code, KF, DT2, LFO PM) follows ymfm.
//!
//! Transcendental values that depend only on registers (2^(n/12) pitch,
//! total level, sustain level, AM attenuation) live in compile-time integer
//! tables, so a given register file always yields the same phase increment
//! and operator levels with no runtime `sin` / `exp`.

use super::noise_lfo::{NOISE_ENABLE, NOISE_REGISTER};
use super::tables::{
    ATTENUATION_GAIN_Q16, ENV_TO_ATTENUATION, INC_A4, PHASE_FRAC_BITS, PHASE_PERIOD,
    POW2_768_Q16, SINE, SUSTAIN_GAIN_Q16, TOTAL_LEVEL_GAIN_Q16, detune1_scale_q16,
};
use super::{
    CHANNEL_COUNT, ENVELOPE_ATTACK, ENVELOPE_DECAY, ENVELOPE_OFF, ENVELOPE_RELEASE,
    ENVELOPE_SUSTAIN, OPERATOR_COUNT, OPERATOR_REGISTER_OFFSETS, OPERATORS_PER_CHANNEL, Ym2151,
};

/// Channel 8 operator 4 (C2) outputs noise while register 0x0F D7 is set.
const NOISE_CHANNEL: usize = 7;
const NOISE_OPERATOR: usize = 3;
/// Operator register 0xA0-0xBF D7: the operator follows LFO AM.
pub(crate) const AMS_ENABLE: u8 = 0x80;
const MAX_ATTENUATION: i32 = 1023;
/// ymfm `attenuation_to_volume(0)`: a full-level sine peak, which this model
/// renders as [`SINE_PEAK_I`] before the output gain.
pub(crate) const SINE_PEAK: f32 = 8168.0;
pub(crate) const SINE_PEAK_I: i32 = 8168;
/// Linear gain of a full-level envelope or operator, in Q16.
pub(crate) const GAIN_ONE: i32 = 65_536;
/// Clamp of each output side (L, R) at the 16-bit YM3012 DAC input.
const DAC_CLAMP: i32 = 32_767;
/// Mono output level of one full-level carrier, used by the compatibility
/// `write_samples` path and the speaker stage.
pub(crate) const CARRIER_OUTPUT_LEVEL: f32 = 0.08;
/// Algorithm output clamp, in sine units (four full-level carriers).
const CHANNEL_OUTPUT_CLAMP: i32 = 4 * SINE_PEAK_I;
/// DT2 pitch offsets in 1/64 semitones (ymfm `s_detune2_delta`: the manual's
/// 0 / 600 / 781 / 950 cents).
const DETUNE2_DELTA: [i32; 4] = [0, 384, 500, 608];
const STEP_KEY_VALID: u64 = 1 << 63;

/// Per-operator memo of the 10.16 phase step and the pitch inputs it was
/// computed from. A miss recomputes with the same integer formula. The step
/// itself is independent of the chip clock (pitch scale and the FM rate
/// cancel); clock only changes how many FM samples fall in one output sample.
#[derive(Clone, Default)]
pub(crate) struct PhaseStepCache {
    keys: [u64; OPERATOR_COUNT],
    steps: [u32; OPERATOR_COUNT],
}

impl std::fmt::Debug for PhaseStepCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PhaseStepCache")
    }
}

impl Ym2151 {
    /// Advances the chip by one FM sample and returns the 16-bit YM3012 L/R
    /// DAC input, already clamped per side.
    pub(crate) fn clock_fm_sample_stereo(&mut self) -> [i16; 2] {
        self.noise_lfo.tick(&self.regs);
        let noise = self.noise_sign();
        let noise_enabled = self.regs[NOISE_REGISTER] & NOISE_ENABLE != 0;
        let (mut left, mut right) = (0_i32, 0_i32);
        for channel in 0..CHANNEL_COUNT {
            let sensitivity = self.regs[0x38 + channel];
            let am_offset = self.noise_lfo.am_offset(sensitivity & 0x03);
            let pm_delta = self.noise_lfo.pm_delta((sensitivity >> 4) & 0x07);
            let mut phases = [0_u32; OPERATORS_PER_CHANNEL];
            let mut levels = [0_i32; OPERATORS_PER_CHANNEL];
            let mut noise_output = None;
            for operator in 0..OPERATORS_PER_CHANNEL {
                let index = Self::operator_index(channel, operator);
                let register_offset = channel + OPERATOR_REGISTER_OFFSETS[operator];
                let envelope = self.advance_envelope(index, register_offset);
                if self.envelope_stage[index] == ENVELOPE_OFF {
                    continue;
                }

                let step = self.phase_step(index, channel, register_offset, pm_delta);
                self.phase[index] = wrap_phase(self.phase[index], step);
                phases[operator] = self.phase[index];
                let am = if self.regs[0xA0 + register_offset] & AMS_ENABLE != 0 {
                    am_offset
                } else {
                    0
                };
                let am_gain = attenuation_gain_q16(am);
                levels[operator] =
                    q16_mul(q16_mul(envelope, self.operator_level_q16(register_offset)), am_gain);
                if noise_enabled && channel == NOISE_CHANNEL && operator == NOISE_OPERATOR {
                    let total_level = self.regs[0x60 + register_offset] & 0x7F;
                    noise_output = Some(noise * noise_amplitude(envelope, total_level, am));
                }
            }

            let algorithm = self.regs[0x20 + channel] & 0x07;
            let feedback = (self.regs[0x20 + channel] >> 3) & 0x07;
            let history = self.feedback_history[channel];
            let (channel_sample, feedback_sample) =
                Self::algorithm_output(phases, levels, algorithm, feedback, history, noise_output);
            self.feedback_history[channel] = [history[1], feedback_sample];
            let pan = self.regs[0x20 + channel] >> 6;
            if pan & 1 != 0 {
                left += channel_sample;
            }
            if pan & 2 != 0 {
                right += channel_sample;
            }
        }
        [clamp_dac(left), clamp_dac(right)]
    }

    fn noise_sign(&self) -> i32 {
        if self.noise_lfo.noise_state() == 0 {
            1
        } else {
            -1
        }
    }

    /// 10.16 phase increment per FM sample, from the memo when the pitch
    /// registers and PM delta match the ones it was computed with.
    fn phase_step(
        &mut self,
        index: usize,
        channel: usize,
        register_offset: usize,
        pm_delta: i32,
    ) -> u32 {
        let key = STEP_KEY_VALID
            | u64::from(self.regs[0x28 + channel] & 0x7F) << 48
            | u64::from(self.regs[0x30 + channel] >> 2) << 40
            | u64::from(self.regs[0xC0 + register_offset] >> 6) << 32
            | u64::from(self.regs[0x40 + register_offset]) << 24
            | u64::from(pm_delta as u32 & 0x00ff_ffff);
        if self.phase_steps.keys[index] == key {
            return self.phase_steps.steps[index];
        }
        let step = self.operator_phase_increment(channel, register_offset, pm_delta);
        self.phase_steps.keys[index] = key;
        self.phase_steps.steps[index] = step;
        step
    }

    /// Phase increment in 10.16 units. As in ymfm `compute_phase_step`, the
    /// key fraction, DT2 and LFO PM offsets are summed in 1/64 semitones on
    /// top of the key code before DT1 and MUL apply. The chip clock cancels
    /// between the note's Hertz scale and the FM sample rate.
    fn operator_phase_increment(
        &self,
        channel: usize,
        register_offset: usize,
        pm_delta: i32,
    ) -> u32 {
        let key_code = self.regs[0x28 + channel] & 0x7F;
        let block = (key_code >> 4) & 0x07;
        // The 4-bit note field maps 12 notes over 16 codes, starting at C#.
        let gapped_note = key_code & 0x0F;
        let note = gapped_note - (gapped_note >> 2);
        let fraction = i32::from(self.regs[0x30 + channel] >> 2);
        let detune2 = DETUNE2_DELTA[usize::from(self.regs[0xC0 + register_offset] >> 6)];
        let semitone_64 =
            (i32::from(block) - 4) * 768 + (i32::from(note) - 8) * 64 + fraction + detune2 + pm_delta;

        let detune_multiple = self.regs[0x40 + register_offset];
        let multiple_x2 = match detune_multiple & 0x0F {
            0 => 1,
            value => u32::from(value) << 1,
        };
        phase_increment(semitone_64, multiple_x2, (detune_multiple >> 4) & 0x07)
    }

    fn operator_level_q16(&self, register_offset: usize) -> i32 {
        TOTAL_LEVEL_GAIN_Q16[usize::from(self.regs[0x60 + register_offset] & 0x7F)] as i32
    }

    fn advance_envelope(&mut self, index: usize, register_offset: usize) -> i32 {
        let clock = self.chip_clock;
        match self.envelope_stage[index] {
            ENVELOPE_ATTACK => {
                let rate = self.regs[0x80 + register_offset] & 0x1F;
                if rate != 0 {
                    let step = envelope_step(u32::from(rate + 1).pow(2), 524_288, clock);
                    self.envelope[index] = (self.envelope[index] + step).min(GAIN_ONE);
                    if self.envelope[index] >= GAIN_ONE {
                        self.envelope_stage[index] = ENVELOPE_DECAY;
                    }
                }
            }
            ENVELOPE_DECAY => {
                let rate = self.regs[0xA0 + register_offset] & 0x1F;
                let target = Self::sustain_level_q16(self.regs[0xE0 + register_offset] >> 4);
                if rate != 0 {
                    let step = envelope_step(u32::from(rate).pow(2), 32_768, clock);
                    self.envelope[index] = (self.envelope[index] - step).max(target);
                    if self.envelope[index] <= target {
                        self.envelope_stage[index] = ENVELOPE_SUSTAIN;
                    }
                }
            }
            ENVELOPE_SUSTAIN => {
                let rate = self.regs[0xC0 + register_offset] & 0x1F;
                if rate != 0 {
                    let step = envelope_step(u32::from(rate).pow(2), 16_384, clock);
                    self.envelope[index] = (self.envelope[index] - step).max(0);
                    if self.envelope[index] == 0 {
                        self.envelope_stage[index] = ENVELOPE_OFF;
                    }
                }
            }
            ENVELOPE_RELEASE => {
                let rate = u32::from((self.regs[0xE0 + register_offset] & 0x0F) * 4 + 2);
                let step = envelope_step(rate * rate, 16_384, clock);
                self.envelope[index] = (self.envelope[index] - step).max(0);
                if self.envelope[index] == 0 {
                    self.envelope_stage[index] = ENVELOPE_OFF;
                }
            }
            _ => {}
        }
        self.envelope[index]
    }

    fn sustain_level_q16(value: u8) -> i32 {
        SUSTAIN_GAIN_Q16[usize::from(value & 0x0F)] as i32
    }

    /// Channel output for `algorithm` in sine units; `noise` replaces
    /// operator 4's output (ymfm `output_4op`: the noise operator takes no
    /// modulation). Modulation and operator 1 feedback use ymfm's scaling:
    /// `output >> 1` and `(f0 + f1) << (feedback + 6)` in 10.16 phase units.
    pub(crate) fn algorithm_output(
        phase: [u32; OPERATORS_PER_CHANNEL],
        level: [i32; OPERATORS_PER_CHANNEL],
        algorithm: u8,
        feedback: u8,
        feedback_history: [i32; 2],
        noise: Option<i32>,
    ) -> (i32, i32) {
        let wave = |operator: usize, modulation: i32| match noise {
            Some(noise) if operator == NOISE_OPERATOR => noise,
            _ => operator_wave(phase[operator], level[operator], modulation),
        };
        let feedback_modulation = if feedback == 0 {
            0
        } else {
            // (h0 + h1) << (feedback + 6) added to a 10.16 accumulator is
            // the same as a sine-unit modulation of (h0 + h1) >> (9 - fb).
            (feedback_history[0] + feedback_history[1]) >> (9 - feedback)
        };
        let op0 = wave(0, feedback_modulation);
        let output = match algorithm {
            0 => wave(3, wave(2, wave(1, op0))),
            1 => wave(3, wave(2, op0 + wave(1, 0))),
            2 => wave(3, op0 + wave(2, wave(1, 0))),
            3 => wave(3, wave(1, op0) + wave(2, 0)),
            4 => wave(1, op0) + wave(3, wave(2, 0)),
            5 => wave(1, op0) + wave(2, op0) + wave(3, op0),
            6 => wave(1, op0) + wave(2, 0) + wave(3, 0),
            _ => op0 + wave(1, 0) + wave(2, 0) + wave(3, 0),
        }
        .clamp(-CHANNEL_OUTPUT_CLAMP, CHANNEL_OUTPUT_CLAMP);
        (output, op0)
    }
}

/// Mean of the integer L/R DAC values, scaled to the historical mono peak
/// of one full-level centred carrier (`CARRIER_OUTPUT_LEVEL`).
pub(crate) fn stereo_to_mono_f32(sample: [i16; 2]) -> f32 {
    let sum = i32::from(sample[0]) + i32::from(sample[1]);
    sum as f32 * (0.5 * CARRIER_OUTPUT_LEVEL / SINE_PEAK)
}

fn clamp_dac(sample: i32) -> i16 {
    sample.clamp(-DAC_CLAMP, DAC_CLAMP) as i16
}

fn q16_mul(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b)) >> 16) as i32
}

fn wrap_phase(phase: u32, step: u32) -> u32 {
    ((u64::from(phase) + u64::from(step)) % u64::from(PHASE_PERIOD)) as u32
}

fn phase_increment(semitone_64: i32, multiple_x2: u32, detune1: u8) -> u32 {
    let octaves = semitone_64.div_euclid(768);
    let frac = semitone_64.rem_euclid(768) as usize;
    let mut acc = (u64::from(INC_A4) * u64::from(POW2_768_Q16[frac])) >> 16;
    acc = (acc * u64::from(detune1_scale_q16(detune1))) >> 16;
    acc = acc * u64::from(multiple_x2) / 2;
    if octaves >= 0 {
        let shift = octaves.min(31) as u32;
        acc = if shift == 0 {
            acc
        } else if shift >= 64 || acc > u64::MAX >> shift {
            u64::MAX
        } else {
            acc << shift
        };
    } else {
        let shift = (-octaves) as u32;
        acc = if shift >= 64 { 0 } else { acc >> shift };
    }
    acc.min(u64::from(u32::MAX)) as u32
}

fn operator_wave(phase: u32, level_q16: i32, modulation: i32) -> i32 {
    // ymfm feeds `output >> 1` into the next operator's 10-bit phase, which
    // is `modulation << (FRAC - 1)` in 10.16 units.
    let phase = phase.wrapping_add(((i64::from(modulation)) << (PHASE_FRAC_BITS - 1)) as u32);
    q16_mul(sine_at(phase), level_q16)
}

fn sine_at(phase: u32) -> i32 {
    let index = ((phase >> PHASE_FRAC_BITS) & 1023) as usize;
    let frac = (phase & ((1 << PHASE_FRAC_BITS) - 1)) as i32;
    let first = i32::from(SINE[index]);
    let second = i32::from(SINE[(index + 1) & 1023]);
    first + (((second - first) * frac) >> PHASE_FRAC_BITS)
}

fn attenuation_gain_q16(steps: u32) -> i32 {
    match usize::try_from(steps) {
        Ok(index) if index < ATTENUATION_GAIN_Q16.len() => ATTENUATION_GAIN_Q16[index] as i32,
        _ => 0,
    }
}

fn envelope_step(rate_term: u32, weight: u32, chip_clock: u32) -> i32 {
    if chip_clock == 0 || rate_term == 0 {
        return 0;
    }
    ((u64::from(rate_term) * u64::from(weight)) / u64::from(chip_clock)) as i32
}

/// ymfm `compute_noise_volume`: the noise operator skips the log-to-linear
/// transform, so its amplitude falls linearly with the operator's 10-bit
/// attenuation (envelope + total level + AM) from 2046 against the sine's
/// 8168 peak. The result is already in sine units.
fn noise_amplitude(envelope_q16: i32, total_level: u8, am_offset: u32) -> i32 {
    let env_index = if envelope_q16 <= 0 {
        0
    } else if envelope_q16 >= GAIN_ONE {
        ENV_TO_ATTENUATION.len() - 1
    } else {
        (envelope_q16 >> 6) as usize
    };
    let attenuation = (i32::from(ENV_TO_ATTENUATION[env_index])
        + i32::from(total_level) * 8
        + am_offset as i32)
        .min(MAX_ATTENUATION);
    (MAX_ATTENUATION - attenuation) * 2
}
