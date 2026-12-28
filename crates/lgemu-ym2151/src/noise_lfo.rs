//! YM2151 noise generator and LFO, clocked once per FM sample (chip clock /
//! 64), as MAME's ymfm models them (`opm_registers::clock_noise_and_lfo`,
//! `lfo_am_offset` and the PM term of `compute_phase_step` in
//! `ymfm_opm.cpp`).
//!
//! Registers: 0x0F noise enable (D7) and frequency (D4-D0); 0x18 LFO rate;
//! 0x19 AM depth, stored by [`crate::Ym2151::write`] at 0x19 (D7 = 0) or PM
//! depth at 0x1A (D7 = 1); 0x1B D1-D0 LFO waveform; 0x01 D1 holds the LFO in
//! reset; 0x38-0x3F per-channel PMS (D6-D4) and AMS (D1-D0).

use serde::{Deserialize, Serialize};

pub(crate) const NOISE_REGISTER: usize = 0x0f;
const TEST_REGISTER: usize = 0x01;
const LFO_RESET: u8 = 0x02;
const LFO_RATE_REGISTER: usize = 0x18;
pub(crate) const LFO_AM_DEPTH_REGISTER: usize = 0x19;
pub(crate) const LFO_PM_DEPTH_REGISTER: usize = 0x1a;
const LFO_WAVEFORM_REGISTER: usize = 0x1b;
pub(crate) const NOISE_ENABLE: u8 = 0x80;
/// Largest latched noise-frequency counter value (NFRQ 0 counts to 31).
const NOISE_COUNTER_MAX: u8 = 0x1f;
/// `(0xff * 0x7f) >> 7`: the AM value at full waveform and full depth.
const LFO_AM_MAX: u8 = 253;
const LFO_PM_RANGE: std::ops::RangeInclusive<i16> = -127..=126;

/// Noise LFSR and LFO state; everything else lives in the register file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NoiseLfo {
    lfo_counter: u32,
    /// Bits 8-24 hold the 17-bit LFSR, bits 0-7 its last eight outputs.
    noise_lfsr: u32,
    noise_counter: u8,
    noise_state: u8,
    lfo_am: u8,
    lfo_pm: i16,
    /// Waveform 3 (noise) samples: each LFO step latches the LFSR one entry
    /// ahead, so the value read stays stable for a whole LFO step.
    #[serde(with = "crate::byte_table")]
    lfo_noise: [u8; 256],
}

impl Default for NoiseLfo {
    fn default() -> Self {
        Self {
            lfo_counter: 0,
            noise_lfsr: 1,
            noise_counter: 0,
            noise_state: 0,
            lfo_am: 0,
            lfo_pm: 0,
            lfo_noise: [0; 256],
        }
    }
}

impl NoiseLfo {
    /// One FM sample (64 chip clocks).
    pub(crate) fn tick(&mut self, regs: &[u8]) {
        // The noise counter runs at twice the FM sample rate; the LFSR is
        // clocked continually and sampled at the noise frequency.
        let frequency = (regs[NOISE_REGISTER] & 0x1f) ^ 0x1f;
        for _ in 0..2 {
            self.noise_lfsr <<= 1;
            self.noise_lfsr |= ((self.noise_lfsr >> 17) ^ (self.noise_lfsr >> 14) ^ 1) & 1;
            let count = self.noise_counter;
            self.noise_counter = count.wrapping_add(1);
            if count >= frequency {
                self.noise_counter = 0;
                self.noise_state = ((self.noise_lfsr >> 17) & 1) as u8;
            }
        }

        // The rate is a 4.4 floating-point step with an implied leading 1.
        let rate = u32::from(regs[LFO_RATE_REGISTER]);
        self.lfo_counter = self
            .lfo_counter
            .wrapping_add((0x10 | (rate & 0x0f)) << (rate >> 4));
        if regs[TEST_REGISTER] & LFO_RESET != 0 {
            self.lfo_counter = 0;
        }
        let index = (self.lfo_counter >> 22) as u8;
        self.lfo_noise[usize::from(index.wrapping_add(1))] = (self.noise_lfsr >> 17) as u8;

        let (am, pm) = match regs[LFO_WAVEFORM_REGISTER] & 0x03 {
            // Sawtooth.
            0 => (index ^ 0xff, index),
            // Square.
            1 => {
                let am = if index & 0x80 != 0 { 0 } else { 0xff };
                (am, am ^ 0x80)
            }
            // Triangle.
            2 => {
                let am = if index & 0x80 != 0 {
                    index << 1
                } else {
                    (index ^ 0xff) << 1
                };
                (am, if index & 0x40 != 0 { am } else { !am })
            }
            // Noise.
            _ => {
                let noise = self.lfo_noise[usize::from(index)];
                (noise, noise)
            }
        };
        // AM is unsigned; PM is the waveform byte read as signed.
        let am_depth = u32::from(regs[LFO_AM_DEPTH_REGISTER] & 0x7f);
        let pm_depth = i32::from(regs[LFO_PM_DEPTH_REGISTER] & 0x7f);
        self.lfo_am = ((u32::from(am) * am_depth) >> 7) as u8;
        self.lfo_pm = ((i32::from(pm as i8) * pm_depth) >> 7) as i16;
    }

    /// Latched noise output: 1 drives the noise operator negative.
    pub(crate) fn noise_state(&self) -> u8 {
        self.noise_state
    }

    /// Attenuation added to AM-enabled operators, in 10-bit envelope units
    /// (0.09375 dB), for channel AM sensitivity `ams` (0-3).
    pub(crate) fn am_offset(&self, ams: u8) -> u32 {
        match ams {
            0 => 0,
            _ => u32::from(self.lfo_am) << (ams - 1),
        }
    }

    /// Pitch offset in 1/64 semitones for channel PM sensitivity `pms`
    /// (0-7): the raw value spans about +-200 cents, shifted per the
    /// manual's 5 / 10 / 20 / 50 / 100 / 400 / 700 cent steps.
    pub(crate) fn pm_delta(&self, pms: u8) -> i32 {
        let pm = i32::from(self.lfo_pm);
        match pms {
            0 => 0,
            1..=5 => pm >> (6 - pms),
            _ => pm << (pms - 5),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.noise_counter > NOISE_COUNTER_MAX || self.noise_state > 1 {
            return Err("YM2151 state has an invalid noise counter or output".to_owned());
        }
        if self.lfo_am > LFO_AM_MAX || !LFO_PM_RANGE.contains(&self.lfo_pm) {
            return Err("YM2151 state has an invalid LFO output".to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registers(writes: &[(usize, u8)]) -> [u8; 256] {
        let mut regs = [0; 256];
        for &(reg, value) in writes {
            regs[reg] = value;
        }
        regs
    }

    // Expected values below come from the real ymfm `opm_registers`
    // (aaronsgiles/ymfm `ymfm_opm.cpp`) driven with the same registers.

    #[test]
    fn noise_output_follows_the_ymfm_lfsr_at_each_noise_frequency() {
        for (nfrq, expected) in [
            (0x1f, 0x6ae1_f40e_de3f_7f00_u64),
            (0x1b, 0xffc1_fc1c_183f_fe00),
            (0x10, 0x7fff_807f_8000_0000),
            (0x00, 0x7fff_ffff_8000_0000),
        ] {
            let regs = registers(&[(NOISE_REGISTER, NOISE_ENABLE | nfrq)]);
            let mut lfo = NoiseLfo::default();
            let mut bits = 0_u64;
            for tick in 0..64 {
                lfo.tick(&regs);
                bits |= u64::from(lfo.noise_state()) << tick;
            }
            assert_eq!(bits, expected, "NFRQ {nfrq:#04x}");
        }
    }

    #[test]
    fn lfo_waveforms_match_ymfm_am_and_pm() {
        // Rate 0xC8, AMD 127, PMD 127; channel AMS 1 and 3.
        // (tick, AMS 1 offset, AMS 3 offset, raw PM) per waveform.
        let expected: [[(u32, u32, u32, i32); 4]; 3] = [
            [
                (1024, 229, 916, 23),
                (2048, 205, 820, 47),
                (3072, 181, 724, 71),
                (4096, 157, 628, 95),
            ],
            [
                (1024, 204, 816, 48),
                (2048, 156, 624, 96),
                (3072, 109, 436, 109),
                (4096, 61, 244, 61),
            ],
            [
                (1024, 201, 804, -53),
                (2048, 110, 440, 110),
                (3072, 74, 296, 74),
                (4096, 250, 1000, -4),
            ],
        ];
        for (waveform, expected) in [0_u8, 2, 3].into_iter().zip(expected) {
            let regs = registers(&[
                (NOISE_REGISTER, NOISE_ENABLE),
                (LFO_RATE_REGISTER, 0xc8),
                (LFO_AM_DEPTH_REGISTER, 0x7f),
                (LFO_PM_DEPTH_REGISTER, 0xff),
                (LFO_WAVEFORM_REGISTER, waveform),
            ]);
            let mut lfo = NoiseLfo::default();
            let mut tick = 0;
            for (at, am1, am3, pm) in expected {
                while tick < at {
                    lfo.tick(&regs);
                    tick += 1;
                }
                assert_eq!(
                    (lfo.am_offset(1), lfo.am_offset(3), i32::from(lfo.lfo_pm)),
                    (am1, am3, pm),
                    "waveform {waveform} tick {at}"
                );
            }
        }
    }

    #[test]
    fn square_lfo_flips_every_half_period_like_ymfm() {
        let regs = registers(&[
            (LFO_RATE_REGISTER, 0xc8),
            (LFO_AM_DEPTH_REGISTER, 0x7f),
            (LFO_PM_DEPTH_REGISTER, 0x7f),
            (LFO_WAVEFORM_REGISTER, 0x01),
        ]);
        let mut lfo = NoiseLfo::default();
        let mut observed = Vec::new();
        for tick in 1..=16384 {
            lfo.tick(&regs);
            if tick % 5120 == 0 || tick % 6144 == 0 {
                observed.push((tick, lfo.am_offset(1), lfo.pm_delta(7)));
            }
        }
        // ymfm: AM 253 / PM 126 for the first half period, then 0 / -127;
        // PMS 7 shifts PM left by two (1/64 semitones).
        assert_eq!(
            observed,
            [
                (5120, 253, 504),
                (6144, 0, -508),
                (10240, 0, -508),
                (12288, 253, 504),
                (15360, 253, 504),
            ]
        );
    }

    #[test]
    fn depth_scales_and_test_register_holds_the_lfo_in_reset() {
        let mut regs = registers(&[
            (LFO_RATE_REGISTER, 0xff),
            (LFO_AM_DEPTH_REGISTER, 0x40),
            (LFO_PM_DEPTH_REGISTER, 0x20),
        ]);
        let mut lfo = NoiseLfo::default();
        let mut observed = Vec::new();
        for tick in 1..=64 {
            lfo.tick(&regs);
            if tick % 32 == 0 {
                observed.push((lfo.am_offset(2), lfo.lfo_pm));
            }
        }
        // ymfm: ticks 32 and 64 give AMS-2 offsets 248 / 240, PM 1 / 3.
        assert_eq!(observed, [(248, 1), (240, 3)]);
        regs[TEST_REGISTER] = LFO_RESET;
        lfo.tick(&regs);
        assert_eq!((lfo.am_offset(2), lfo.lfo_pm), (254, 0));
        regs[TEST_REGISTER] = 0;
        lfo.tick(&regs);
        assert_eq!((lfo.am_offset(2), lfo.lfo_pm), (254, 0));
    }

    #[test]
    fn pm_sensitivity_shifts_follow_ymfm_compute_phase_step() {
        let lfo = NoiseLfo {
            lfo_pm: -100,
            ..NoiseLfo::default()
        };
        let deltas: Vec<i32> = (0..8).map(|pms| lfo.pm_delta(pms)).collect();
        assert_eq!(deltas, [0, -4, -7, -13, -25, -50, -200, -400]);
    }

    #[test]
    fn validation_rejects_out_of_range_noise_and_lfo_state() {
        assert!(NoiseLfo::default().validate().is_ok());
        let counter = NoiseLfo {
            noise_counter: 32,
            ..NoiseLfo::default()
        };
        assert!(counter.validate().unwrap_err().contains("noise"));
        let am = NoiseLfo {
            lfo_am: 254,
            ..NoiseLfo::default()
        };
        assert!(am.validate().unwrap_err().contains("LFO"));
    }
}
