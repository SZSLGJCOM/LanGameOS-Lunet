//! YM2610 ADPCM-A and Delta-T decoding. Device arithmetic and register layout
//! follow Aaron Giles' BSD-3-Clause ymfm; see ../../NOTICE-ymfm.txt.

const STEPS: [i32; 49] = [
    16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130,
    143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796,
    876, 963, 1060, 1166, 1282, 1411, 1552,
];
const INDEX: [i32; 8] = [-1, -1, -1, -1, 2, 5, 7, 9];

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Voice {
    pub playing: bool,
    nibble: u32,
    accumulator: i32,
    previous: i32,
    step: i32,
    phase: u32,
}

impl Voice {
    pub(super) fn valid_state(&self, delta_t: bool) -> bool {
        self.nibble <= 0x02000000
            && self.phase < 65536
            && if delta_t {
                (self.step == 0 && !self.playing || (127..=24576).contains(&self.step))
                    && (-32768..=32767).contains(&self.accumulator)
                    && (-32768..=32767).contains(&self.previous)
            } else {
                (0..=48).contains(&self.step) && (0..=4095).contains(&self.accumulator)
            }
    }
    pub fn key(&mut self, on: bool, start: u32, delta_t: bool) {
        *self = Self {
            playing: on,
            nibble: start * 2,
            step: if delta_t { 127 } else { 0 },
            ..Self::default()
        };
    }

    pub fn clock_a(&mut self, rom: &[u8], end: u32) -> bool {
        if !self.playing {
            return false;
        }
        if self.nibble & 1 == 0 && ((self.nibble / 2) ^ end) & 0xfffff == 0 {
            self.playing = false;
            self.accumulator = 0;
            return true;
        }
        let Some(data) = self.next_nibble(rom) else {
            return true;
        };
        let delta = (2 * i32::from(data & 7) + 1) * STEPS[self.step as usize] / 8;
        self.accumulator = (self.accumulator + if data & 8 != 0 { -delta } else { delta }) & 0xfff;
        self.step = (self.step + INDEX[usize::from(data & 7)]).clamp(0, 48);
        false
    }

    pub fn clock_b(&mut self, rom: &[u8], start: u32, end: u32, delta: u16, repeat: bool) -> bool {
        if !self.playing {
            return false;
        }
        self.phase += u32::from(delta);
        if self.phase < 65536 {
            return false;
        }
        self.phase -= 65536;
        let Some(data) = self.next_nibble(rom) else {
            return true;
        };
        self.previous = self.accumulator;
        let change = (2 * i32::from(data & 7) + 1) * self.step / 8;
        self.accumulator =
            (self.accumulator + if data & 8 != 0 { -change } else { change }).clamp(-32768, 32767);
        self.step = (self.step * [57, 57, 57, 57, 77, 102, 128, 153][usize::from(data & 7)] / 64)
            .clamp(127, 24576);
        if self.nibble / 2 >= end {
            self.key(repeat, start, true);
            return !repeat;
        }
        false
    }

    fn next_nibble(&mut self, rom: &[u8]) -> Option<u8> {
        let Some(byte) = rom.get((self.nibble / 2) as usize) else {
            self.playing = false;
            self.accumulator = 0;
            return None;
        };
        let value = if self.nibble & 1 == 0 {
            byte >> 4
        } else {
            byte & 15
        };
        self.nibble = (self.nibble + 1) & 0x1ff_ffff;
        Some(value)
    }

    pub fn output_a(&self, level: u8, total: u8) -> f32 {
        if !self.playing {
            return 0.0;
        }
        let attenuation = u32::from((level & 31) ^ 31) + u32::from((total & 63) ^ 63);
        if attenuation >= 63 {
            return 0.0;
        }
        let signed = (self.accumulator << 20) >> 20;
        let sample = ((signed << 4) * (15 - (attenuation & 7) as i32)) >> (5 + (attenuation >> 3));
        (sample & !3) as f32 / 32768.0
    }

    pub fn output_b(&self, volume: u8) -> f32 {
        if !self.playing {
            return 0.0;
        }
        let mixed = (i64::from(self.previous) * i64::from(65536 - self.phase)
            + i64::from(self.accumulator) * i64::from(self.phase))
            >> 16;
        mixed as f32 * f32::from(volume) / (512.0 * 32768.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adpcm_a_known_nibbles_wrap_and_end_at_inclusive_byte() {
        let mut v = Voice::default();
        v.key(true, 0, false);
        assert!(!v.clock_a(&[0x17], 1));
        assert_eq!(v.accumulator, 6);
        assert!(!v.clock_a(&[0x17], 1));
        assert_eq!(v.accumulator, 36);
        assert!(v.clock_a(&[0x17], 1));
        assert!(!v.playing);
    }
    #[test]
    fn delta_t_repeat_restarts_decoder_and_bounds_missing_rom() {
        let mut v = Voice::default();
        v.key(true, 0, true);
        for _ in 0..4 {
            assert!(!v.clock_b(&[0x17], 0, 1, 65535, true));
        }
        assert!(v.playing);
        assert!(v.clock_b(&[], 0, 1, 65535, false));
        assert!(!v.playing);
    }
}
