//! 315-5313 68000 DMA and scanline / IRQ timing (MAME 315_5313.cpp, alternate timing).
//!
//! Timer delays are in VDP `clock() / 4` ticks (MAME `attotime::from_ticks(n, clock() / 4)`);
//! the caller advances them with [`Sega315_5313::advance_ticks`]. On System 18 MAME leaves
//! the VINT / HINT / sound IRQ callbacks empty, so the lines are exposed but drive nothing.

use super::{Dma68k, Sega315_5313};

impl Sega315_5313 {
    pub fn pending_68k_dma(&self) -> bool {
        self.pending_68k_dma.is_some()
    }

    /// Runs the 68000 -> VRAM/CRAM/VSRAM transfer latched by the last control port write.
    /// MAME runs it inside `ctrl_port_w`; the bus must call this before the next VDP access.
    pub fn run_pending_68k_dma(&mut self, read_word: &mut dyn FnMut(u32) -> u16) -> bool {
        let Some(Dma68k {
            target,
            mut source,
            length,
        }) = self.pending_68k_dma.take()
        else {
            return false;
        };
        let length = if length == 0 { 0xffff } else { length };
        let wrap = if target == 0x01 { 0xe00000 } else { 0xfe0000 };
        for _ in 0..(length >> 1) {
            if target == 0x05 && self.address >= 0x80 {
                return true;
            }
            let word = read_68k_word(read_word, source);
            match target {
                0x01 => self.vram_write(word),
                0x03 => self.cram_write(word),
                _ => {
                    self.vsram[usize::from((self.address & 0x7e) >> 1)] = word;
                    self.increment_address();
                }
            }
            source += 2;
            if source > 0xffffff {
                source = wrap;
            }
        }
        self.regs[0x13] = 0;
        self.regs[0x14] = 0;
        self.regs[0x15] = (source >> 1) as u8;
        self.regs[0x16] = (source >> 9) as u8;
        self.regs[0x17] = (source >> 17) as u8;
        true
    }

    /// MAME `megadriv_scanline_timer_callback_alt_timing(param = line)`.
    pub fn scanline(&mut self, line: i32) {
        if line == 0 {
            self.end_of_frame();
        }
        if line == self.total_scanlines - 1 {
            return;
        }
        if line == self.irq6_scanline {
            self.irq6_timer = Some(32);
            self.irq6_pending = true;
            self.vblank_flag = true;
        }
        let reload = i32::from(self.regs[0x0a]) * if self.imode == 3 { 2 } else { 1 };
        if line <= 224 {
            self.irq4_counter -= 1;
            if self.irq4_counter == -1 {
                self.irq4_counter = reload;
                self.irq4_pending = true;
                self.irq4_timer = if self.regs[0x00] & 0x10 != 0 {
                    Some(32)
                } else {
                    None
                };
            }
        } else {
            self.irq4_counter = reload;
        }
        if line == self.z80irq_scanline {
            self.snd_line = true;
        }
        if line == self.z80irq_scanline + 1 {
            self.snd_line = false;
        }
    }

    /// MAME `vdp_handle_eof` (state part; screen geometry is not modeled).
    fn end_of_frame(&mut self) {
        self.vblank_flag = false;
        self.sprite_collision = false;
        self.imode = (self.regs[0x0c] & 0x06) >> 1;
        self.imode_odd_frame = !self.imode_odd_frame;
        let shift = u32::from(self.imode == 3);
        let vblank_line = if self.regs[0x01] & 0x08 != 0 {
            240
        } else {
            224
        };
        self.total_scanlines = super::TOTAL_SCANLINES << shift;
        self.irq6_scanline = vblank_line << shift;
        self.z80irq_scanline = vblank_line << shift;
    }

    /// Fires the IRQ timers (MAME `irq6_on_timer_callback`, `irq4_on_timer_callback`).
    pub fn advance_ticks(&mut self, ticks: u32) {
        if let Some(remaining) = self.irq6_timer {
            if ticks >= remaining {
                self.irq6_timer = None;
                if self.regs[0x01] & 0x20 != 0 {
                    self.lv6_line = true;
                }
            } else {
                self.irq6_timer = Some(remaining - ticks);
            }
        }
        if let Some(remaining) = self.irq4_timer {
            if ticks >= remaining {
                self.irq4_timer = None;
                self.lv4_line = true;
            } else {
                self.irq4_timer = Some(remaining - ticks);
            }
        }
    }

    /// MAME `irq_ack` (68000 interrupt acknowledge).
    pub fn irq_ack(&mut self) {
        if self.irq6_pending && self.regs[0x01] & 0x20 != 0 {
            self.irq6_pending = false;
            self.lv6_line = false;
        } else if self.irq4_pending && self.regs[0x00] & 0x10 != 0 {
            self.irq4_pending = false;
            self.lv4_line = false;
        }
    }

    pub fn irq4_pending(&self) -> bool {
        self.irq4_pending
    }

    pub fn irq6_pending(&self) -> bool {
        self.irq6_pending
    }

    /// MAME `m_irq4counter` (HINT line counter).
    pub fn irq4_counter(&self) -> i32 {
        self.irq4_counter
    }

    pub fn lv4_line(&self) -> bool {
        self.lv4_line
    }

    pub fn lv6_line(&self) -> bool {
        self.lv6_line
    }

    pub fn snd_line(&self) -> bool {
        self.snd_line
    }
}

/// MAME `vdp_get_word_from_68k_mem` (`m_dma_delay` is 0 on System 18).
fn read_68k_word(read_word: &mut dyn FnMut(u32) -> u16, source: u32) -> u16 {
    if source <= 0x3fffff || (0xe00000..=0xffffff).contains(&source) {
        read_word(source)
    } else {
        // MAME returns machine().rand() for unmapped DMA sources; 0 keeps the core
        // deterministic (replays, save states and netplay must not depend on a RNG).
        0
    }
}
