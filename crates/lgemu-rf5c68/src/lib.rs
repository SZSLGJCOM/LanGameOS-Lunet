//! Ricoh RF5C68 8-channel PCM (MAME `devices/sound/rf5c68.cpp`), as used by
//! Sega System 18 at 10 MHz (segas18.cpp:1428). One stereo sample per
//! 384 input clocks; 64 KiB wave RAM; output limited to 10 bits.

use serde::{Deserialize, Serialize};

pub const RF5C68_CLOCK_DIVIDER: u32 = 384;
pub const RF5C68_RAM_BYTES: usize = 0x10000;
const OUTPUT_BITS: u32 = 10;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Channel {
    enable: bool,
    env: u8,
    pan: u8,
    start: u8,
    addr: u32,
    step: u16,
    loopst: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rf5c68 {
    channels: [Channel; 8],
    cbank: u8,
    wbank: u16,
    enable: bool,
    ram: Vec<u8>,
}

impl Default for Rf5c68 {
    fn default() -> Self {
        Self::new()
    }
}

impl Rf5c68 {
    pub fn new() -> Self {
        Self { channels: [Channel::default(); 8], cbank: 0, wbank: 0, enable: false, ram: vec![0; RF5C68_RAM_BYTES] }
    }

    /// `rf5c68_r`: current address high/low byte of channel `(offset & 0x0e) >> 1`.
    pub fn read(&self, offset: u8) -> u8 {
        let shift = if offset & 1 != 0 { 11 + 8 } else { 11 };
        (self.channels[usize::from((offset & 0x0e) >> 1)].addr >> shift) as u8
    }

    /// `rf5c68_w`.
    pub fn write(&mut self, offset: u8, data: u8) {
        let chan = &mut self.channels[usize::from(self.cbank)];
        match offset {
            0x00 => chan.env = data,
            0x01 => chan.pan = data,
            0x02 => chan.step = (chan.step & 0xff00) | u16::from(data),
            0x03 => chan.step = (chan.step & 0x00ff) | (u16::from(data) << 8),
            0x04 => chan.loopst = (chan.loopst & 0xff00) | u16::from(data),
            0x05 => chan.loopst = (chan.loopst & 0x00ff) | (u16::from(data) << 8),
            0x06 => {
                chan.start = data;
                if !chan.enable {
                    chan.addr = u32::from(chan.start) << (8 + 11);
                }
            }
            0x07 => {
                self.enable = data & 0x80 != 0;
                if data & 0x40 != 0 {
                    self.cbank = data & 7;
                } else {
                    self.wbank = u16::from(data & 0x0f) << 12;
                }
            }
            0x08 => {
                for (i, c) in self.channels.iter_mut().enumerate() {
                    c.enable = (!data >> i) & 1 != 0;
                    if !c.enable {
                        c.addr = u32::from(c.start) << (8 + 11);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn mem_read(&self, offset: u16) -> u8 {
        self.ram[usize::from(self.wbank | (offset & 0x0fff))]
    }

    pub fn mem_write(&mut self, offset: u16, data: u8) {
        self.ram[usize::from(self.wbank | (offset & 0x0fff))] = data;
    }

    /// One stereo output sample (`sound_stream_update` for one sample).
    pub fn tick(&mut self) -> (i32, i32) {
        if !self.enable {
            return (0, 0);
        }
        let (mut left, mut right) = (0i32, 0i32);
        for chan in self.channels.iter_mut().filter(|c| c.enable) {
            let lv = i32::from(chan.pan & 0x0f) * i32::from(chan.env);
            let rv = i32::from((chan.pan >> 4) & 0x0f) * i32::from(chan.env);
            let mut sample = self.ram[((chan.addr >> 11) & 0xffff) as usize];
            if sample == 0xff {
                chan.addr = u32::from(chan.loopst) << 11;
                sample = self.ram[((chan.addr >> 11) & 0xffff) as usize];
                if sample == 0xff {
                    continue;
                }
            }
            chan.addr = chan.addr.wrapping_add(u32::from(chan.step));
            let magnitude = i32::from(sample & 0x7f);
            if sample & 0x80 != 0 {
                left += (magnitude * lv) >> 5;
                right += (magnitude * rv) >> 5;
            } else {
                left -= (magnitude * lv) >> 5;
                right -= (magnitude * rv) >> 5;
            }
        }
        let mask = !((1i32 << (16 - OUTPUT_BITS)) - 1);
        ((left & mask).clamp(-32768, 32767), (right & mask).clamp(-32768, 32767))
    }
}

#[cfg(test)]
mod tests;