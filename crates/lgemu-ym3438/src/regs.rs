//! OPN2 register file (ymfm `opn_registers_base<true>`), LFO included.

use serde::{Deserialize, Serialize};

use crate::tables::LFO_MAX_COUNT;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Registers {
    data: Vec<u8>,
    lfo_counter: u32,
    lfo_am: u32,
}

impl Registers {
    pub(crate) fn valid(&self) -> bool {
        self.data.len() == 0x200 && self.lfo_am <= 0x3f
    }

    pub(crate) fn new() -> Self {
        let mut regs = Self { data: vec![0; 0x200], lfo_counter: 0, lfo_am: 0 };
        regs.reset();
        regs
    }

    /// `opn_registers_base::reset`: everything zero except the pan bits.
    pub(crate) fn reset(&mut self) {
        self.data.fill(0);
        for offset in [0xb4, 0xb5, 0xb6, 0x1b4, 0x1b5, 0x1b6] {
            self.data[offset] = 0xc0;
        }
        self.lfo_counter = 0;
        self.lfo_am = 0;
    }

    /// `opn_registers_base::write`; returns `Some((channel, opmask))` for a
    /// valid key on/off write to 0x28.
    pub(crate) fn write(&mut self, index: u32, data: u8) -> Option<(u32, u32)> {
        let index = index & 0x1ff;
        if index & 0xf0 == 0xa0 {
            if index & 3 == 3 {
                return None;
            }
            let latch = (0xb8 | ((index >> 3) & 1)) as usize;
            if index & 4 != 0 {
                self.data[latch] = data & 0x3f;
            } else {
                self.data[index as usize] = data;
                self.data[(index | 4) as usize] = self.data[latch];
            }
            return None;
        }
        if index & 0xf8 == 0xb8 {
            return None;
        }
        self.data[index as usize] = data;
        if index == 0x28 {
            let mut channel = u32::from(data & 3);
            if channel == 3 {
                return None;
            }
            channel += u32::from((data >> 2) & 1) * 3;
            return Some((channel, u32::from(data >> 4)));
        }
        None
    }

    fn byte(&self, index: u32, start: u32, count: u32, offset: u32) -> u32 {
        (u32::from(self.data[((index + offset) & 0x1ff) as usize]) >> start) & ((1 << count) - 1)
    }

    pub(crate) fn op_byte(&self, index: u32, start: u32, count: u32, opoffs: u32) -> u32 {
        self.byte(index, start, count, opoffs)
    }

    pub(crate) fn ch_byte(&self, index: u32, start: u32, count: u32, choffs: u32) -> u32 {
        self.byte(index, start, count, choffs)
    }

    pub(crate) fn lfo_enable(&self) -> bool {
        self.byte(0x22, 3, 1, 0) != 0
    }

    pub(crate) fn timer_a_value(&self) -> u32 {
        (self.byte(0x24, 0, 8, 0) << 2) | self.byte(0x25, 0, 2, 0)
    }

    pub(crate) fn timer_b_value(&self) -> u32 {
        self.byte(0x26, 0, 8, 0)
    }

    pub(crate) fn mode_bit(&self, bit: u32) -> bool {
        self.byte(0x27, bit, 1, 0) != 0
    }

    pub(crate) fn multi_freq(&self) -> bool {
        self.byte(0x27, 6, 2, 0) != 0
    }

    pub(crate) fn multi_block_freq(&self, num: u32) -> u32 {
        (self.byte(0xac, 0, 6, num) << 8) | self.byte(0xa8, 0, 8, num)
    }

    pub(crate) fn ch_block_freq(&self, choffs: u32) -> u32 {
        (self.byte(0xa4, 0, 6, choffs) << 8) | self.byte(0xa0, 0, 8, choffs)
    }

    pub(crate) fn ch_lfo_pm_sens(&self, choffs: u32) -> u32 {
        self.byte(0xb4, 0, 3, choffs)
    }

    /// `opn_registers_base::clock_noise_and_lfo` (OPNA/OPN2 variant).
    pub(crate) fn clock_noise_and_lfo(&mut self) -> i32 {
        if !self.lfo_enable() {
            self.lfo_counter = 0;
            self.lfo_am = 0x3f;
            return 0;
        }
        let subcount = self.lfo_counter & 0xff;
        self.lfo_counter = self.lfo_counter.wrapping_add(1);
        if subcount >= u32::from(LFO_MAX_COUNT[self.byte(0x22, 0, 3, 0) as usize]) {
            self.lfo_counter = self.lfo_counter.wrapping_add(0x101 - subcount);
        }
        self.lfo_am = (self.lfo_counter >> 8) & 0x3f;
        if (self.lfo_counter >> 14) & 1 == 0 {
            self.lfo_am ^= 0x3f;
        }
        let mut pm = ((self.lfo_counter >> 10) & 7) as i32;
        if (self.lfo_counter >> 13) & 1 != 0 {
            pm ^= 7;
        }
        if (self.lfo_counter >> 14) & 1 != 0 { -pm } else { pm }
    }

    pub(crate) fn lfo_am_offset(&self, choffs: u32) -> u32 {
        let am_shift = (1u32 << (self.byte(0xb4, 4, 2, choffs) ^ 3)) - 1;
        (self.lfo_am << 1) >> am_shift
    }
}
