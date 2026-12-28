//! Caller-clocked YM2610 HLE: FM, SSG, ADPCM-A/Delta-T, timers and stereo PCM.
//! No ROM discovery or fake audio. FM precision limits are documented in fm.rs.

mod adpcm;
mod fm;
mod ssg;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
pub const MVS_AUDIO_SAMPLE_RATE: u32 = 44_100;
const MASTER_CLOCK: u32 = 8_000_000;
const MAX_PENDING_SAMPLES: usize = 8192;

/// YM2610 FM/ADPCM mix rate: `MASTER_CLOCK / 144` (~55.555 kHz).
const NATIVE_SAMPLE_CLOCK: u32 = 144;
/// Second-order Butterworth section cutoff used by the cascaded anti-alias
/// low-pass. The bilinear section places a zero at the native Nyquist, so a
/// +1/-1 native-rate hold is rejected before 44.1 kHz decimation.
const ANTIALIAS_CUTOFF_HZ: f32 = 19_500.0;
const _: () = assert!(ANTIALIAS_CUTOFF_HZ as u32 == 19_500);
// Precomputed Transposed Direct Form II coefficients for one Butterworth
// section at Fs = 8_000_000 / 144 and Fc = ANTIALIAS_CUTOFF_HZ, Q = 1/sqrt(2).
// y = b0*x + z1; z1 = b1*x - a1*y + z2; z2 = b2*x - a2*y.
const ANTIALIAS_B0: f32 = f32::from_bits(0x3f01_e8f1);
const ANTIALIAS_B1: f32 = f32::from_bits(0x3f81_e8f1);
const ANTIALIAS_B2: f32 = f32::from_bits(0x3f01_e8f1);
const ANTIALIAS_A1: f32 = f32::from_bits(0x3f41_6890);
const ANTIALIAS_A2: f32 = f32::from_bits(0x3e8c_766c);

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct BiquadDirectForm2 {
    z1: f32,
    z2: f32,
}

impl Default for BiquadDirectForm2 {
    fn default() -> Self {
        Self { z1: 0.0, z2: 0.0 }
    }
}

impl BiquadDirectForm2 {
    fn process(&mut self, input: f32) -> f32 {
        let output = ANTIALIAS_B0 * input + self.z1;
        // A decaying IIR can otherwise feed the smallest subnormal back
        // forever on targets without hardware flush-to-zero.
        let output = if output.is_subnormal() { 0.0 } else { output };
        self.z1 = ANTIALIAS_B1 * input - ANTIALIAS_A1 * output + self.z2;
        self.z2 = ANTIALIAS_B2 * input - ANTIALIAS_A2 * output;
        output
    }

    fn is_finite(self) -> bool {
        self.z1.is_finite() && self.z2.is_finite()
    }
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct StereoAntialiasLowpass {
    left: [BiquadDirectForm2; 2],
    right: [BiquadDirectForm2; 2],
}

impl StereoAntialiasLowpass {
    fn process(&mut self, input: [f32; 2]) -> [f32; 2] {
        [
            self.left
                .iter_mut()
                .fold(input[0], |sample, section| section.process(sample)),
            self.right
                .iter_mut()
                .fold(input[1], |sample, section| section.process(sample)),
        ]
    }

    fn is_finite(self) -> bool {
        self.left
            .into_iter()
            .chain(self.right)
            .all(BiquadDirectForm2::is_finite)
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Ym2610 {
    #[serde(with = "langameos_codec::serde_array")]
    regs: [u8; 512],
    address: usize,
    fm: fm::Fm,
    ssg: ssg::Ssg,
    a: [adpcm::Voice; 6],
    b: adpcm::Voice,
    fm_ticks: u32,
    ssg_ticks: u32,
    adpcm_ticks: u32,
    sample_phase: u32,
    timer_ticks: [u32; 2],
    status: u8,
    eos: u8,
    flags: u8,
    busy: u32,
    mixed: [f32; 2],
    filtered: [f32; 2],
    lpf: StereoAntialiasLowpass,
    #[serde(
        deserialize_with = "langameos_codec::serde_bounded::deque::<_, _, MAX_PENDING_SAMPLES>"
    )]
    pending: VecDeque<f32>,
}

impl Default for Ym2610 {
    fn default() -> Self {
        Self {
            regs: [0; 512],
            address: 0,
            fm: fm::Fm::default(),
            ssg: ssg::Ssg::default(),
            a: std::array::from_fn(|_| adpcm::Voice::default()),
            b: adpcm::Voice::default(),
            fm_ticks: 0,
            ssg_ticks: 0,
            adpcm_ticks: 0,
            sample_phase: 0,
            timer_ticks: [0; 2],
            status: 0,
            eos: 0,
            flags: 0xbf,
            busy: 0,
            mixed: [0.0; 2],
            filtered: [0.0; 2],
            lpf: StereoAntialiasLowpass::default(),
            pending: VecDeque::new(),
        }
    }
}

impl Ym2610 {
    pub fn valid_state(&self) -> bool {
        self.address < 512
            && self.fm_ticks < NATIVE_SAMPLE_CLOCK
            && self.ssg_ticks < 32
            && self.adpcm_ticks < 432
            && self.sample_phase < MASTER_CLOCK
            && self.timer_ticks[0] < 147_456
            && self.timer_ticks[1] < 589_824
            && self.busy <= 192
            && self.status <= 3
            && self.pending.len() <= MAX_PENDING_SAMPLES
            && self.pending.len().is_multiple_of(2)
            && self
                .pending
                .iter()
                .chain(&self.mixed)
                .chain(&self.filtered)
                .all(|value| value.is_finite())
            && self.lpf.is_finite()
            && self.fm.valid_state()
            && self.ssg.valid_state()
            && self.a.iter().all(|voice| voice.valid_state(false))
            && self.b.valid_state(true)
    }
    pub fn read(&self, port: u8) -> u8 {
        match port & 3 {
            0 => self.status | if self.busy != 0 { 0x80 } else { 0 },
            1 => match self.address {
                0..=13 => self.regs[self.address],
                14..=15 => 0xff,
                255 => 1,
                _ => 0,
            },
            2 => self.eos & self.flags,
            _ => 0,
        }
    }
    pub fn write(&mut self, port: u8, value: u8) {
        match port & 3 {
            0 => {
                self.address = usize::from(value);
                return;
            }
            2 => {
                self.address = 256 + usize::from(value);
                return;
            }
            1 if self.address >= 256 => return,
            3 if self.address < 256 => return,
            _ => {}
        }
        let reg = self.address;
        // ymfm opn_registers_base::write: 0xa0-0xaf are latched pairs held in the spare
        // 0xb8-0xbf slots; the upper half only latches, the lower half applies the latch.
        let local = reg & 0xff;
        if local & 0xf0 == 0xa0 || local & 0xf8 == 0xb8 {
            self.busy = 192;
            if local & 0xf0 == 0xa0 && local & 3 != 3 {
                let latch = (reg & 0x100) | 0xb8 | ((local >> 3) & 1);
                if local & 4 != 0 {
                    self.regs[latch] = value & 0x3f;
                } else {
                    self.regs[reg] = value;
                    self.regs[reg | 4] = self.regs[latch];
                }
            }
            return;
        }
        let before = self.regs[reg];
        self.regs[reg] = value;
        self.busy = 192;
        match reg {
            13 => self.ssg.restart_envelope(),
            0x10 => {
                if value & 1 != 0 {
                    self.b.key(false, 0, true);
                } else if value & 0x80 != 0 {
                    self.b.key(true, self.word(0x12, 0x13) << 8, true);
                    self.eos &= !0x80;
                } else {
                    self.b.key(false, 0, true);
                }
            }
            0x1c => {
                self.flags = !value & 0xbf;
                self.eos &= !value;
            }
            0x27 => {
                if value & 0x10 != 0 {
                    self.status &= !1;
                }
                if value & 0x20 != 0 {
                    self.status &= !2;
                }
                for i in 0..2 {
                    if value & (1 << i) != 0 && before & (1 << i) == 0 {
                        self.timer_ticks[i] = 0;
                    }
                }
            }
            0x28 => self.fm.key(value),
            0x100 => {
                for ch in 0..6 {
                    if value & (1 << ch) != 0 {
                        let start = self.word(0x110 + ch, 0x118 + ch) << 8;
                        self.a[ch].key(value & 0x80 == 0, start, false);
                        self.eos &= !(1 << ch);
                    }
                }
            }
            _ => {}
        }
    }
    #[cfg(test)]
    pub(crate) fn debug_registers(&self) -> &[u8; 512] {
        &self.regs
    }
    pub fn irq(&self) -> bool {
        self.status & 3 != 0
    }
    fn word(&self, low: usize, high: usize) -> u32 {
        u32::from(self.regs[low]) | (u32::from(self.regs[high]) << 8)
    }
    pub fn advance(&mut self, cycles: u32, rom_a: &[u8], rom_b: &[u8]) {
        self.busy = self.busy.saturating_sub(cycles);
        let timer_a =
            (1024 - ((u32::from(self.regs[0x24]) << 2) | u32::from(self.regs[0x25] & 3))) * 144;
        let timer_b = (256 - u32::from(self.regs[0x26])) * 2304;
        for (i, period) in [timer_a, timer_b].into_iter().enumerate() {
            if self.regs[0x27] & (1 << i) != 0 {
                self.timer_ticks[i] += cycles;
                if self.timer_ticks[i] >= period {
                    self.timer_ticks[i] %= period;
                    if self.regs[0x27] & (4 << i) != 0 {
                        self.status |= 1 << i;
                    }
                }
            }
        }
        // Event-stepped: jump straight to the next cycle on which an SSG (/32), ADPCM-A (/432)
        // or FM/Delta-T (/144) clock or an output sample falls, then run that cycle's work in
        // the per-cycle order (SSG, ADPCM-A, FM + mix, sample). Same results as stepping every
        // master cycle, without the per-cycle loop.
        let mut remaining = cycles;
        while remaining != 0 {
            let to_sample = (MASTER_CLOCK - self.sample_phase).div_ceil(MVS_AUDIO_SAMPLE_RATE);
            let step = remaining
                .min(32 - self.ssg_ticks)
                .min(432 - self.adpcm_ticks)
                .min(NATIVE_SAMPLE_CLOCK - self.fm_ticks)
                .min(to_sample);
            remaining -= step;
            self.ssg_ticks += step;
            self.fm_ticks += step;
            self.adpcm_ticks += step;
            self.sample_phase += step * MVS_AUDIO_SAMPLE_RATE;
            if self.ssg_ticks == 32 {
                self.ssg_ticks = 0;
                self.ssg.clock(&self.regs);
            }
            if self.adpcm_ticks == 432 {
                self.adpcm_ticks = 0;
                for ch in 0..6 {
                    let end = (self.word(0x120 + ch, 0x128 + ch) + 1) << 8;
                    if self.a[ch].clock_a(rom_a, end) {
                        self.eos |= 1 << ch;
                    }
                }
            }
            if self.fm_ticks == NATIVE_SAMPLE_CLOCK {
                self.fm_ticks = 0;
                let start = self.word(0x12, 0x13) << 8;
                let end = (self.word(0x14, 0x15) + 1) << 8;
                let delta = self.word(0x19, 0x1a) as u16;
                if self
                    .b
                    .clock_b(rom_b, start, end, delta, self.regs[0x10] & 16 != 0)
                {
                    self.eos |= 0x80;
                }
                self.mixed = self.fm.clock(&self.regs);
                for ch in 0..6 {
                    let pan = self.regs[0x108 + ch];
                    let sample = self.a[ch].output_a(pan, self.regs[0x101]);
                    pan_mix(&mut self.mixed, sample, pan);
                }
                pan_mix(
                    &mut self.mixed,
                    self.b.output_b(self.regs[0x1b]),
                    self.regs[0x11],
                );
                let ssg = self.ssg.output(&self.regs);
                self.filtered = self.lpf.process([self.mixed[0] + ssg, self.mixed[1] + ssg]);
            }
            self.emit_output_sample_if_due();
        }
    }
    pub fn drain(&mut self) -> Vec<f32> {
        self.pending.drain(..).collect()
    }

    fn emit_output_sample_if_due(&mut self) {
        if self.sample_phase >= MASTER_CLOCK {
            self.sample_phase -= MASTER_CLOCK;
            if self.pending.len() >= MAX_PENDING_SAMPLES {
                self.pending.pop_front();
                self.pending.pop_front();
            }
            self.pending
                .extend(self.filtered.map(|value| value.clamp(-1.0, 1.0)));
        }
    }

    /// Test helper: clock the anti-alias filter at the native mix rate and
    /// decimate with the same `sample_phase` path used by [`Self::advance`].
    #[cfg(test)]
    fn clock_native_held(&mut self, sample: [f32; 2], ticks: u32) {
        for _ in 0..ticks {
            self.filtered = self.lpf.process(sample);
            self.sample_phase += NATIVE_SAMPLE_CLOCK * MVS_AUDIO_SAMPLE_RATE;
            self.emit_output_sample_if_due();
        }
    }
}
fn pan_mix(output: &mut [f32; 2], sample: f32, pan: u8) {
    if pan & 0x80 != 0 {
        output[0] += sample;
    }
    if pan & 0x40 != 0 {
        output[1] += sample;
    }
}
