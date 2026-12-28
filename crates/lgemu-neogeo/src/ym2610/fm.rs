//! Four-channel OPNB FM synthesis at the chip's clock / 144 cadence.
//! Envelope, SSG-EG and LFO AM/PM follow MAME ymfm integer logic (see fm/envelope.rs and
//! fm/lfo.rs), as do detune and the channel-3 per-operator frequency mode. Operators use
//! ymfm's OPN die log-sin / power tables and 14-bit integer outputs; operator-1 feedback
//! averages the last two outputs (ymfm_fm.ipp fm_channel::clock / output_4op, rshift 1,
//! clip 32767). The 16-bit channel result is scaled by 1/32768 into the f32 mix.

mod envelope;
mod lfo;

use envelope::{EG_QUIET, EnvParams, Envelope};

/// ymfm `abs_sin_attenuation` table: 4.8 log attenuation of a quarter sine (OPN die).
const SIN_TABLE: [u16; 256] = [
    0x859, 0x6c3, 0x607, 0x58b, 0x52e, 0x4e4, 0x4a6, 0x471, 0x443, 0x41a, 0x3f5, 0x3d3, 0x3b5,
    0x398, 0x37e, 0x365, 0x34e, 0x339, 0x324, 0x311, 0x2ff, 0x2ed, 0x2dc, 0x2cd, 0x2bd, 0x2af,
    0x2a0, 0x293, 0x286, 0x279, 0x26d, 0x261, 0x256, 0x24b, 0x240, 0x236, 0x22c, 0x222, 0x218,
    0x20f, 0x206, 0x1fd, 0x1f5, 0x1ec, 0x1e4, 0x1dc, 0x1d4, 0x1cd, 0x1c5, 0x1be, 0x1b7, 0x1b0,
    0x1a9, 0x1a2, 0x19b, 0x195, 0x18f, 0x188, 0x182, 0x17c, 0x177, 0x171, 0x16b, 0x166, 0x160,
    0x15b, 0x155, 0x150, 0x14b, 0x146, 0x141, 0x13c, 0x137, 0x133, 0x12e, 0x129, 0x125, 0x121,
    0x11c, 0x118, 0x114, 0x10f, 0x10b, 0x107, 0x103, 0x0ff, 0x0fb, 0x0f8, 0x0f4, 0x0f0, 0x0ec,
    0x0e9, 0x0e5, 0x0e2, 0x0de, 0x0db, 0x0d7, 0x0d4, 0x0d1, 0x0cd, 0x0ca, 0x0c7, 0x0c4, 0x0c1,
    0x0be, 0x0bb, 0x0b8, 0x0b5, 0x0b2, 0x0af, 0x0ac, 0x0a9, 0x0a7, 0x0a4, 0x0a1, 0x09f, 0x09c,
    0x099, 0x097, 0x094, 0x092, 0x08f, 0x08d, 0x08a, 0x088, 0x086, 0x083, 0x081, 0x07f, 0x07d,
    0x07a, 0x078, 0x076, 0x074, 0x072, 0x070, 0x06e, 0x06c, 0x06a, 0x068, 0x066, 0x064, 0x062,
    0x060, 0x05e, 0x05c, 0x05b, 0x059, 0x057, 0x055, 0x053, 0x052, 0x050, 0x04e, 0x04d, 0x04b,
    0x04a, 0x048, 0x046, 0x045, 0x043, 0x042, 0x040, 0x03f, 0x03e, 0x03c, 0x03b, 0x039, 0x038,
    0x037, 0x035, 0x034, 0x033, 0x031, 0x030, 0x02f, 0x02e, 0x02d, 0x02b, 0x02a, 0x029, 0x028,
    0x027, 0x026, 0x025, 0x024, 0x023, 0x022, 0x021, 0x020, 0x01f, 0x01e, 0x01d, 0x01c, 0x01b,
    0x01a, 0x019, 0x018, 0x017, 0x017, 0x016, 0x015, 0x014, 0x014, 0x013, 0x012, 0x011, 0x011,
    0x010, 0x00f, 0x00f, 0x00e, 0x00d, 0x00d, 0x00c, 0x00c, 0x00b, 0x00a, 0x00a, 0x009, 0x009,
    0x008, 0x008, 0x007, 0x007, 0x007, 0x006, 0x006, 0x005, 0x005, 0x005, 0x004, 0x004, 0x004,
    0x003, 0x003, 0x003, 0x002, 0x002, 0x002, 0x002, 0x001, 0x001, 0x001, 0x001, 0x001, 0x001,
    0x001, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000,
];

/// ymfm `attenuation_to_volume` mantissas (10 bits, stored reversed as in ymfm); the implied
/// 0x400 and the << 2 are applied in [`attenuation_to_volume`].
const POWER_MANTISSA: [u16; 256] = [
    0x3fa, 0x3f5, 0x3ef, 0x3ea, 0x3e4, 0x3df, 0x3da, 0x3d4, 0x3cf, 0x3c9, 0x3c4, 0x3bf, 0x3b9,
    0x3b4, 0x3ae, 0x3a9, 0x3a4, 0x39f, 0x399, 0x394, 0x38f, 0x38a, 0x384, 0x37f, 0x37a, 0x375,
    0x370, 0x36a, 0x365, 0x360, 0x35b, 0x356, 0x351, 0x34c, 0x347, 0x342, 0x33d, 0x338, 0x333,
    0x32e, 0x329, 0x324, 0x31f, 0x31a, 0x315, 0x310, 0x30b, 0x306, 0x302, 0x2fd, 0x2f8, 0x2f3,
    0x2ee, 0x2e9, 0x2e5, 0x2e0, 0x2db, 0x2d6, 0x2d2, 0x2cd, 0x2c8, 0x2c4, 0x2bf, 0x2ba, 0x2b5,
    0x2b1, 0x2ac, 0x2a8, 0x2a3, 0x29e, 0x29a, 0x295, 0x291, 0x28c, 0x288, 0x283, 0x27f, 0x27a,
    0x276, 0x271, 0x26d, 0x268, 0x264, 0x25f, 0x25b, 0x257, 0x252, 0x24e, 0x249, 0x245, 0x241,
    0x23c, 0x238, 0x234, 0x230, 0x22b, 0x227, 0x223, 0x21e, 0x21a, 0x216, 0x212, 0x20e, 0x209,
    0x205, 0x201, 0x1fd, 0x1f9, 0x1f5, 0x1f0, 0x1ec, 0x1e8, 0x1e4, 0x1e0, 0x1dc, 0x1d8, 0x1d4,
    0x1d0, 0x1cc, 0x1c8, 0x1c4, 0x1c0, 0x1bc, 0x1b8, 0x1b4, 0x1b0, 0x1ac, 0x1a8, 0x1a4, 0x1a0,
    0x19c, 0x199, 0x195, 0x191, 0x18d, 0x189, 0x185, 0x181, 0x17e, 0x17a, 0x176, 0x172, 0x16f,
    0x16b, 0x167, 0x163, 0x160, 0x15c, 0x158, 0x154, 0x151, 0x14d, 0x149, 0x146, 0x142, 0x13e,
    0x13b, 0x137, 0x134, 0x130, 0x12c, 0x129, 0x125, 0x122, 0x11e, 0x11b, 0x117, 0x114, 0x110,
    0x10c, 0x109, 0x106, 0x102, 0x0ff, 0x0fb, 0x0f8, 0x0f4, 0x0f1, 0x0ed, 0x0ea, 0x0e7, 0x0e3,
    0x0e0, 0x0dc, 0x0d9, 0x0d6, 0x0d2, 0x0cf, 0x0cc, 0x0c8, 0x0c5, 0x0c2, 0x0be, 0x0bb, 0x0b8,
    0x0b5, 0x0b1, 0x0ae, 0x0ab, 0x0a8, 0x0a4, 0x0a1, 0x09e, 0x09b, 0x098, 0x094, 0x091, 0x08e,
    0x08b, 0x088, 0x085, 0x082, 0x07e, 0x07b, 0x078, 0x075, 0x072, 0x06f, 0x06c, 0x069, 0x066,
    0x063, 0x060, 0x05d, 0x05a, 0x057, 0x054, 0x051, 0x04e, 0x04b, 0x048, 0x045, 0x042, 0x03f,
    0x03c, 0x039, 0x036, 0x033, 0x030, 0x02d, 0x02a, 0x028, 0x025, 0x022, 0x01f, 0x01c, 0x019,
    0x016, 0x014, 0x011, 0x00e, 0x00b, 0x008, 0x006, 0x003, 0x000,
];

/// ymfm OPN waveform: `abs_sin_attenuation(index) | bit 9 << 15` (sign of the half wave).
pub(super) fn waveform(phase: u32) -> u32 {
    let index = if phase & 0x100 != 0 { !phase } else { phase };
    u32::from(SIN_TABLE[(index & 0xff) as usize]) | (((phase >> 9) & 1) << 15)
}

/// ymfm `attenuation_to_volume`: 5.8 log attenuation to 13-bit linear volume.
pub(super) fn attenuation_to_volume(input: u32) -> i32 {
    let power = (u32::from(POWER_MANTISSA[(input & 0xff) as usize]) | 0x400) << 2;
    power.checked_shr(input >> 8).unwrap_or(0) as i32
}

/// ymfm `s_algorithm_ops` (OPN algorithms 0-7): op2/op3/op4 inputs and summed outputs.
const ALGORITHM_OPS: [u16; 8] = [
    algorithm(1, 2, 3, 0, 0, 0),
    algorithm(0, 5, 3, 0, 0, 0),
    algorithm(0, 2, 6, 0, 0, 0),
    algorithm(1, 0, 7, 0, 0, 0),
    algorithm(1, 0, 3, 0, 1, 0),
    algorithm(1, 1, 1, 0, 1, 1),
    algorithm(1, 0, 0, 0, 1, 1),
    algorithm(0, 0, 0, 1, 1, 1),
];

const fn algorithm(
    op2in: u16,
    op3in: u16,
    op4in: u16,
    op1out: u16,
    op2out: u16,
    op3out: u16,
) -> u16 {
    op2in | (op3in << 1) | (op4in << 4) | (op1out << 7) | (op2out << 8) | (op3out << 9)
}

/// Operator register offsets for slots 1..4 (ymfm OPN operator order).
const SLOT_OFFSETS: [usize; 4] = [0, 8, 4, 12];

/// Largest operator magnitude: `attenuation_to_volume(0)`.
const MAX_VOLUME: u16 = (0x3fa | 0x400) << 2;

/// ymfm `s_detune_adjustment` (ymfm_fm.ipp detune_adjustment), indexed by keycode.
const DETUNE: [[u8; 4]; 32] = [
    [0, 0, 1, 2],
    [0, 0, 1, 2],
    [0, 0, 1, 2],
    [0, 0, 1, 2],
    [0, 1, 2, 2],
    [0, 1, 2, 3],
    [0, 1, 2, 3],
    [0, 1, 2, 3],
    [0, 1, 2, 4],
    [0, 1, 3, 4],
    [0, 1, 3, 4],
    [0, 1, 3, 5],
    [0, 2, 4, 5],
    [0, 2, 4, 6],
    [0, 2, 4, 6],
    [0, 2, 5, 7],
    [0, 2, 5, 8],
    [0, 3, 6, 8],
    [0, 3, 6, 9],
    [0, 3, 7, 10],
    [0, 4, 8, 11],
    [0, 4, 8, 12],
    [0, 4, 9, 13],
    [0, 5, 10, 14],
    [0, 5, 11, 16],
    [0, 6, 12, 17],
    [0, 6, 13, 19],
    [0, 7, 14, 20],
    [0, 8, 16, 22],
    [0, 8, 16, 22],
    [0, 8, 16, 22],
    [0, 8, 16, 22],
];

fn detune_adjustment(detune: u8, keycode: u32) -> i32 {
    let result = i32::from(DETUNE[keycode as usize][usize::from(detune & 3)]);
    if detune & 4 != 0 { -result } else { result }
}

/// 5-bit key code from a 14-bit block/fnum (ymfm_opn.cpp cache_operator_data).
fn keycode(block_freq: u32) -> u32 {
    (((block_freq >> 10) & 15) << 1) | ((0xfe80u32 >> ((block_freq >> 7) & 15)) & 1)
}

/// Block/fnum for one slot: in channel-3 multi-frequency mode (0x27 bits 6-7 non-zero)
/// slots 1-3 of choffs 2 read 0xa9/0xaa/0xa8 with 0xad/0xae/0xac (ymfm_opn.cpp
/// cache_operator_data, ymfm_opn.h multi_block_freq).
fn slot_block_freq(regs: &[u8; 512], base: usize, slot: usize) -> u32 {
    let special = base == 2 && regs[0x27] & 0xc0 != 0;
    let index = match slot {
        0 if special => Some(1),
        1 if special => Some(2),
        2 if special => Some(0),
        _ => None,
    };
    let (high, low) = match index {
        Some(num) => (0xac + num, 0xa8 + num),
        None => (0xa4 + base, 0xa0 + base),
    };
    (u32::from(regs[high] & 0x3f) << 8) | u32::from(regs[low])
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Operator {
    phase: u32,
    envelope: Envelope,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Fm {
    operators: [[Operator; 4]; 6],
    /// Latched key-on bits per channel (register 0x28 bits 4-7).
    keys: [u8; 6],
    /// ymfm `m_feedback`: the two previous operator-1 outputs per channel.
    feedback: [[i16; 2]; 6],
    /// ymfm `m_feedback_in`: operator 1's latest output, shifted in on the next clock.
    feedback_in: [i16; 6],
    /// ymfm x.2 envelope counter, EG clock divider 3 (ymfm_fm.ipp:1306-1309).
    env_counter: u32,
    lfo: lfo::Lfo,
}

impl Fm {
    #[cfg(test)]
    pub(super) fn attenuation(&self, channel: usize, slot: usize) -> f64 {
        f64::from(self.operators[channel][slot].envelope.attenuation)
    }
    #[cfg(test)]
    pub(super) fn phase(&self, channel: usize, slot: usize) -> u32 {
        self.operators[channel][slot].phase
    }
    #[cfg(test)]
    pub(super) fn feedback_history(&self, channel: usize) -> [i16; 3] {
        let [first, second] = self.feedback[channel];
        [first, second, self.feedback_in[channel]]
    }
    pub(super) fn valid_state(&self) -> bool {
        let in_range = |value: &i16| value.unsigned_abs() <= MAX_VOLUME;
        self.keys.iter().all(|key| *key <= 15)
            && self.lfo.valid_state()
            && self
                .feedback
                .iter()
                .flatten()
                .chain(&self.feedback_in)
                .all(in_range)
            && self
                .operators
                .iter()
                .flatten()
                .all(|op| op.envelope.valid_state())
    }
    pub fn key(&mut self, value: u8) {
        if value & 3 == 3 {
            return;
        }
        let channel = usize::from(value & 3) + if value & 4 != 0 { 3 } else { 0 };
        self.keys[channel] = value >> 4;
    }

    pub fn clock(&mut self, regs: &[u8; 512]) -> [f32; 2] {
        if self.env_counter.wrapping_add(1) & 3 == 3 {
            self.env_counter = self.env_counter.wrapping_add(2);
        } else {
            self.env_counter = self.env_counter.wrapping_add(1);
        }
        let raw_pm = self.lfo.clock(regs[0x22]);
        let mut mixed = [0.0; 2];
        // YM2610 (unlike YM2610B) has channels 0 and 3 physically disabled.
        for ch in [1, 2, 4, 5] {
            let base = if ch >= 3 { 256 + ch - 3 } else { ch };
            let pan = regs[0xb4 + base];
            self.clock_channel(ch, base, regs, raw_pm);
            let out = self.channel_output(ch, base, regs) as f32 / 32768.0;
            if pan & 0x80 != 0 {
                mixed[0] += out;
            }
            if pan & 0x40 != 0 {
                mixed[1] += out;
            }
        }
        mixed
    }

    /// Key state, SSG-EG, envelope and phase for one channel (ymfm_fm.ipp:446-458).
    fn clock_channel(&mut self, ch: usize, base: usize, regs: &[u8; 512], raw_pm: i32) {
        let pm_sensitivity = if regs[0x22] & 8 != 0 {
            u32::from(regs[0xb4 + base] & 7)
        } else {
            0
        };
        // ymfm fm_channel::clock: clock the feedback through before the operators.
        self.feedback[ch] = [self.feedback[ch][1], self.feedback_in[ch]];
        let env_tick = self.env_counter & 3 == 0;
        for (slot, offset) in SLOT_OFFSETS.into_iter().enumerate() {
            let offset = base + offset;
            let block_freq = slot_block_freq(regs, base, slot);
            let keycode = keycode(block_freq);
            let params = EnvParams::read(regs, offset, keycode);
            let key = self.keys[ch] & (1 << slot) != 0;
            let op = &mut self.operators[ch][slot];
            let mut reset = op.envelope.clock_keystate(key, &params);
            reset |= op.envelope.clock_ssg_eg(&params);
            if reset {
                op.phase = 0;
            }
            if env_tick {
                op.envelope.clock(self.env_counter >> 2, &params);
            }
            let dt_mul = regs[0x30 + offset];
            let detune = detune_adjustment((dt_mul >> 4) & 7, keycode);
            let step = lfo::phase_step(block_freq, detune, dt_mul & 15, pm_sensitivity, raw_pm);
            op.phase = op.phase.wrapping_add(step << 12);
        }
    }

    /// ymfm `output_4op` with rshift 1 and clip 32767 (YM2610 `generate`).
    fn channel_output(&mut self, ch: usize, base: usize, regs: &[u8; 512]) -> i32 {
        let config = regs[0xb0 + base];
        let feedback = (config >> 3) & 7;
        let am = self.lfo.am_offset((regs[0xb4 + base] >> 4) & 3);
        let opmod = if feedback == 0 {
            0
        } else {
            (i32::from(self.feedback[ch][0]) + i32::from(self.feedback[ch][1])) >> (10 - feedback)
        };
        let op1 = self.operator_volume(ch, 0, base, opmod, am, regs);
        self.feedback_in[ch] = op1 as i16;
        if regs[0xb4 + base] & 0xc0 == 0 {
            return 0;
        }
        let ops = ALGORITHM_OPS[usize::from(config & 7)];
        let mut opout = [0_i16; 8];
        opout[1] = op1 as i16;
        let input = |opout: &[i16; 8], shift: u16, bits: u16| {
            i32::from(opout[usize::from((ops >> shift) & bits)]) >> 1
        };
        opout[2] = self.operator_volume(ch, 1, base, input(&opout, 0, 1), am, regs) as i16;
        opout[5] = opout[1].wrapping_add(opout[2]);
        opout[3] = self.operator_volume(ch, 2, base, input(&opout, 1, 7), am, regs) as i16;
        opout[6] = opout[1].wrapping_add(opout[3]);
        opout[7] = opout[2].wrapping_add(opout[3]);
        let mut result = self.operator_volume(ch, 3, base, input(&opout, 4, 7), am, regs) >> 1;
        for (bit, slot) in [(7, 1), (8, 2), (9, 3)] {
            if ops & (1 << bit) != 0 {
                result = (result + (i32::from(opout[slot]) >> 1)).clamp(-32768, 32767);
            }
        }
        result
    }

    /// ymfm `fm_operator::compute_volume(phase() + modulation, am_offset)`.
    fn operator_volume(
        &self,
        ch: usize,
        slot: usize,
        base: usize,
        modulation: i32,
        am: u32,
        regs: &[u8; 512],
    ) -> i32 {
        let offset = base + SLOT_OFFSETS[slot];
        let op = &self.operators[ch][slot];
        if op.envelope.attenuation > EG_QUIET {
            return 0;
        }
        let am = if regs[0x60 + offset] & 0x80 != 0 {
            am
        } else {
            0
        };
        let env = op
            .envelope
            .output_attenuation(am, u32::from(regs[0x40 + offset] & 127) << 3)
            << 2;
        let phase = ((op.phase >> 22) as i32).wrapping_add(modulation) as u32 & 0x3ff;
        let sin = waveform(phase);
        let volume = attenuation_to_volume((sin & 0x7fff) + env);
        if sin & 0x8000 != 0 { -volume } else { volume }
    }
}
