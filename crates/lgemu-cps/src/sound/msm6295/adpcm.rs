//! One MSM6295 ADPCM voice: the OKI step tables, the predictor and the
//! attenuation steps of the start command.

use serde::{Deserialize, Serialize};

pub(super) const OKI_SIGNAL_MIN: i16 = -2048;
pub(super) const OKI_SIGNAL_MAX: i16 = 2047;
pub(super) const OKI_MAX_STEP_INDEX: u8 = 48;

pub(super) const OKI_VOLUME_TABLE: [f32; 16] = [
    1.0,
    22.0 / 32.0,
    16.0 / 32.0,
    11.0 / 32.0,
    8.0 / 32.0,
    6.0 / 32.0,
    4.0 / 32.0,
    3.0 / 32.0,
    2.0 / 32.0,
    0.0,
    0.0,
    0.0,
    0.0,
    0.0,
    0.0,
    0.0,
];

const OKI_STEP_TABLE: [i32; 49] = [
    16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130,
    143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796,
    876, 963, 1060, 1166, 1282, 1411, 1552,
];

const OKI_INDEX_SHIFT: [i8; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Voice {
    pub(super) playing: bool,
    pub(super) base_offset: u32,
    pub(super) nibble_index: u32,
    pub(super) nibble_count: u32,
    pub(super) signal: i16,
    pub(super) step_index: u8,
    pub(super) volume_index: u8,
    pub(super) holding_output: bool,
}

impl Voice {
    pub(super) fn clock_adpcm(&mut self, nibble: u8) -> i16 {
        let nibble = nibble & 0x0F;
        let step = OKI_STEP_TABLE[usize::from(self.step_index)];
        let mut difference = step / 8;
        if nibble & 0x01 != 0 {
            difference += step / 4;
        }
        if nibble & 0x02 != 0 {
            difference += step / 2;
        }
        if nibble & 0x04 != 0 {
            difference += step;
        }
        if nibble & 0x08 != 0 {
            difference = -difference;
        }

        self.signal = (i32::from(self.signal) + difference)
            .clamp(i32::from(OKI_SIGNAL_MIN), i32::from(OKI_SIGNAL_MAX))
            as i16;
        self.step_index = (i16::from(self.step_index)
            + i16::from(OKI_INDEX_SHIFT[usize::from(nibble & 0x07)]))
        .clamp(0, i16::from(OKI_MAX_STEP_INDEX)) as u8;
        self.signal
    }

    pub(super) fn volume(self) -> f32 {
        OKI_VOLUME_TABLE[usize::from(self.volume_index)]
    }
}
