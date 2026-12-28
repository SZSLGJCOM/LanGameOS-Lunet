//! ROM board 171-5797 math chips (MAME `segaic16_m.cpp`): the 315-5248
//! hardware multiplier and the 315-5250 compare/timer.
//!
//! Both are 16-bit devices addressed by word offset; writes merge the bytes
//! selected by `mem_mask` (MAME `COMBINE_DATA`).

fn combine(register: &mut u16, data: u16, mem_mask: u16) {
    *register = (*register & !mem_mask) | (data & mem_mask);
}

/// MAME `sega_315_5248_multiplier_device`: two operand registers and their
/// signed 32-bit product.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Sega315_5248Multiplier {
    regs: [u16; 2],
}

impl Sega315_5248Multiplier {
    /// `device_reset`.
    pub fn reset(&mut self) {
        self.regs = [0; 2];
    }

    /// `read`: offsets 0/1 return the operands, 2/3 the product's high/low word.
    pub fn read(&self, offset: usize) -> u16 {
        let product = i32::from(self.regs[0] as i16) * i32::from(self.regs[1] as i16);
        match offset & 3 {
            0 => self.regs[0],
            1 => self.regs[1],
            2 => (product >> 16) as u16,
            _ => product as u16,
        }
    }

    /// `write`: only offset bit 0 selects the operand.
    pub fn write(&mut self, offset: usize, data: u16, mem_mask: u16) {
        combine(&mut self.regs[offset & 1], data, mem_mask);
    }
}

/// MAME `sega_315_5250_compare_timer_device`: the bounds compare unit and its
/// register file. System 16B clocks no EXCK input and wires neither interrupt
/// output nor the sound-side read port (`rom_5797_fragment` sets no
/// callbacks), so the timer counter and sound latch are not observable there.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Sega315_5250CompareTimer {
    regs: [u16; 16],
    /// Next bit of the in-range history in register 4.
    bit: u32,
}

impl Sega315_5250CompareTimer {
    /// `device_reset`.
    pub fn reset(&mut self) {
        self.regs = [0; 16];
        self.bit = 0;
    }

    /// `read`: offset 5/6 alias the bound/value registers; the rest read 0xffff.
    pub fn read(&self, offset: usize) -> u16 {
        match offset & 15 {
            0x0..=0x4 | 0x7 => self.regs[offset & 15],
            0x5 => self.regs[1],
            0x6 => self.regs[2],
            _ => 0xffff,
        }
    }

    /// `write`: bounds and value writes run the compare; offset 2 also shifts
    /// the in-range result into the register 4 history, offset 4 clears it.
    pub fn write(&mut self, offset: usize, data: u16, mem_mask: u16) {
        match offset & 15 {
            0x0 | 0x1 => {
                combine(&mut self.regs[offset & 1], data, mem_mask);
                self.execute(false);
            }
            0x2 => {
                combine(&mut self.regs[2], data, mem_mask);
                self.execute(true);
            }
            0x4 => {
                self.regs[4] = 0;
                self.bit = 0;
            }
            0x6 => {
                combine(&mut self.regs[2], data, mem_mask);
                self.execute(false);
            }
            0x8 | 0xc => combine(&mut self.regs[8], data, mem_mask),
            0xa | 0xe => combine(&mut self.regs[10], data, mem_mask),
            _ => {}
        }
    }

    /// `execute`: register 7 = value clamped to the bounds, register 3 = 0x8000
    /// below, 0x4000 above, 0 inside.
    fn execute(&mut self, update_history: bool) {
        let bound1 = self.regs[0] as i16;
        let bound2 = self.regs[1] as i16;
        let value = self.regs[2] as i16;
        let min = bound1.min(bound2);
        let max = bound1.max(bound2);
        let (clamped, status) = if value < min {
            (min, 0x8000)
        } else if value > max {
            (max, 0x4000)
        } else {
            (value, 0x0000)
        };
        self.regs[7] = clamped as u16;
        self.regs[3] = status;
        if update_history {
            let inside = u16::from(status == 0);
            self.regs[4] |= inside.checked_shl(self.bit).unwrap_or(0);
            self.bit = self.bit.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplier_returns_operands_and_the_signed_product() {
        let mut multiplier = Sega315_5248Multiplier::default();
        multiplier.write(0, 0xfffd, 0xffff); // -3
        multiplier.write(1, 0x000c, 0xffff);
        assert_eq!(multiplier.read(0), 0xfffd);
        assert_eq!(multiplier.read(1), 0x000c);
        assert_eq!(multiplier.read(2), 0xffff);
        assert_eq!(multiplier.read(3), 0xffdc); // -36
        // Offsets mirror every four words; only bit 0 selects a write target.
        multiplier.write(3, 0x1234, 0xffff);
        assert_eq!(multiplier.read(5), 0x1234);
        assert_eq!(multiplier.read(7), (-3_i32 * 0x1234) as u16);

        multiplier.write(0, 0x7f00, 0xff00);
        assert_eq!(multiplier.read(0), 0x7ffd);
        multiplier.reset();
        assert_eq!(multiplier.read(3), 0);
    }

    #[test]
    fn compare_clamps_to_the_bounds_and_records_in_range_history() {
        let mut timer = Sega315_5250CompareTimer::default();
        timer.write(4, 0, 0xffff);
        timer.write(1, 0x0000, 0xffff);
        timer.write(0, 0x0020, 0xffff);

        timer.write(2, 0x0010, 0xffff);
        assert_eq!((timer.read(3), timer.read(7)), (0x0000, 0x0010));
        timer.write(2, 0x0110, 0xffff);
        assert_eq!((timer.read(3), timer.read(7)), (0x4000, 0x0020));
        timer.write(2, 0xfff0, 0xffff);
        assert_eq!((timer.read(3), timer.read(7)), (0x8000, 0x0000));
        timer.write(2, 0x0020, 0xffff);
        assert_eq!(timer.read(4), 0b1001);

        // Offset 6 compares without touching the history.
        timer.write(6, 0x0005, 0xffff);
        assert_eq!((timer.read(3), timer.read(4)), (0x0000, 0b1001));
        assert_eq!((timer.read(5), timer.read(6)), (0x0000, 0x0005));
        assert_eq!(timer.read(9), 0xffff);

        timer.write(4, 0, 0xffff);
        assert_eq!(timer.read(4), 0);
        timer.reset();
        assert_eq!(timer.read(0), 0);
    }
}
