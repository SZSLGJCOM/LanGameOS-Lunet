//! Three AY-compatible tones, 17-bit noise and 32-step envelope.
//! Timing/levels follow BSD-3-Clause ymfm; see ../../NOTICE-ymfm.txt.

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Ssg {
    tones: [u16; 3],
    high: [bool; 3],
    noise_count: u16,
    noise: u32,
    envelope_count: u16,
    envelope_step: u8,
}

impl Default for Ssg {
    fn default() -> Self {
        Self {
            tones: [0; 3],
            high: [false; 3],
            noise_count: 0,
            noise: 1,
            envelope_count: 0,
            envelope_step: 0,
        }
    }
}

impl Ssg {
    pub fn valid_state(&self) -> bool {
        self.tones.iter().all(|count| *count <= 4095)
            && self.noise_count <= 62
            && self.noise <= 0x1ffff
    }
    pub fn restart_envelope(&mut self) {
        self.envelope_count = 0;
        self.envelope_step = 0;
    }
    pub fn clock(&mut self, regs: &[u8; 512]) {
        for ch in 0..3 {
            let period = (u16::from(regs[ch * 2]) | (u16::from(regs[ch * 2 + 1] & 15) << 8)).max(1);
            self.tones[ch] += 1;
            if self.tones[ch] >= period {
                self.tones[ch] = 0;
                self.high[ch] = !self.high[ch];
            }
        }
        self.noise_count += 1;
        if self.noise_count >= u16::from(regs[6] & 31).max(1) * 2 {
            self.noise_count = 0;
            self.noise = (self.noise >> 1) | (((self.noise ^ (self.noise >> 3)) & 1) << 16);
        }
        let period = u16::from_le_bytes([regs[11], regs[12]]).max(1);
        self.envelope_count = self.envelope_count.saturating_add(1);
        if self.envelope_count >= period {
            self.envelope_count = 0;
            let shape = regs[13] & 15;
            if self.envelope_step < 32 || shape & 8 != 0 && shape & 1 == 0 {
                self.envelope_step = self.envelope_step.wrapping_add(1);
            }
        }
    }
    pub fn output(&self, regs: &[u8; 512]) -> f32 {
        const AMPLITUDE: [u16; 32] = [
            0, 32, 78, 141, 178, 222, 262, 306, 369, 441, 509, 585, 701, 836, 965, 1112, 1334,
            1595, 1853, 2146, 2576, 3081, 3576, 4135, 5000, 6006, 7023, 8155, 9963, 11976, 14132,
            16382,
        ];
        let shape = regs[13];
        let attack = shape & 4 != 0;
        let env = if self.envelope_step >= 32 && (shape & 8 == 0 || shape & 1 != 0) {
            if shape & 8 != 0 && attack != (shape & 2 != 0) {
                31
            } else {
                0
            }
        } else {
            let rises = attack ^ (shape & 2 != 0 && self.envelope_step & 32 != 0);
            (self.envelope_step & 31) ^ if rises { 0 } else { 31 }
        };
        let mut out = 0.0;
        for ch in 0..3 {
            if (regs[7] & (1 << ch) != 0 || self.high[ch])
                && (regs[7] & (8 << ch) != 0 || self.noise & 1 != 0)
            {
                let volume = regs[8 + ch];
                let level = if volume & 16 != 0 {
                    env
                } else if volume & 15 == 0 {
                    0
                } else {
                    (volume & 15) * 2 + 1
                };
                out += f32::from(AMPLITUDE[usize::from(level)]) / 32768.0;
            }
        }
        out * 0.25
    }
}
