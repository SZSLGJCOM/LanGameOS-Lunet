//! 315-5313 control / data port logic (MAME 315_5313.cpp).

use super::{Dma68k, Sega315_5313, TOTAL_SCANLINES, VRAM_WORDS, v_counter};

const CODE_DMA: u8 = 0x20;

impl Sega315_5313 {
    /// MAME `device_reset`: command, fill and status state; registers and memory kept.
    pub fn reset(&mut self) {
        self.command_pending = false;
        self.command_part1 = 0;
        self.command_part2 = 0;
        self.code = 0;
        self.address = 0;
        self.fill_pending = false;
        self.fill_length = 0;
        self.sprite_collision = false;
        self.irq6_pending = false;
        self.irq4_pending = false;
        self.irq4_counter = -1;
        self.imode = 0;
        self.imode_odd_frame = false;
        self.vblank_flag = false;
        self.total_scanlines = TOTAL_SCANLINES;
        // MAME `device_reset_old`, called from the System 18 machine reset.
        self.irq6_scanline = 224;
        self.z80irq_scanline = 226;
    }

    fn update_code_and_address(&mut self) {
        self.code =
            (((self.command_part1 & 0xc000) >> 14) | ((self.command_part2 & 0x00f0) >> 2)) as u8;
        self.address = (self.command_part1 & 0x3fff) | ((self.command_part2 & 0x0003) << 14);
    }

    /// MAME `vdp_set_register`, including the delayed IRQ re-raise on regs 0 and 1.
    fn set_register(&mut self, regnum: usize, value: u8) {
        if self.regs[0x01] & 0x04 == 0 && regnum > 10 {
            return;
        }
        self.regs[regnum] = value;
        if regnum == 0x00 {
            if self.irq4_pending && value & 0x10 != 0 {
                self.irq4_timer = Some(16);
            } else {
                self.lv4_line = false;
            }
        }
        if regnum == 0x01 {
            if self.irq6_pending && value & 0x20 != 0 {
                self.irq6_timer = Some(16);
            } else {
                self.lv6_line = false;
            }
        }
    }

    pub(super) fn increment_address(&mut self) {
        self.address = self.address.wrapping_add(u16::from(self.regs[0x0f]));
    }

    /// MAME `handle_dma_bits`: 68000 DMA (types 0/1, latched for `run_pending_68k_dma`),
    /// VRAM fill (type 2) and VRAM copy (type 3).
    fn handle_dma_bits(&mut self) {
        let dma_type = self.regs[0x17] >> 6;
        let enabled = self.regs[0x01] & 0x10 != 0;
        let length = u16::from(self.regs[0x13]) | (u16::from(self.regs[0x14]) << 8);
        match dma_type {
            0 | 1 if enabled && matches!(self.code & 0x0f, 0x01 | 0x03 | 0x05) => {
                let source = (u32::from(self.regs[0x15])
                    | (u32::from(self.regs[0x16]) << 8)
                    | (u32::from(self.regs[0x17] & 0x7f) << 16))
                    << 1;
                self.pending_68k_dma = Some(Dma68k {
                    target: self.code & 0x0f,
                    source,
                    length: length << 1,
                });
            }
            2 if enabled && matches!(self.code & 0x0f, 0x01 | 0x03 | 0x05) => {
                self.fill_pending = true;
                self.fill_length = length;
            }
            3 if enabled && (self.code & 0x10 != 0 || self.code & 0x0f == 0x01) => {
                let source = u16::from(self.regs[0x15]) | (u16::from(self.regs[0x16]) << 8);
                self.vram_copy(source, length);
            }
            _ => {}
        }
    }

    /// MAME `insta_vram_copy`: `length` bytes, source +1 per byte, destination by reg 0xf.
    fn vram_copy(&mut self, mut source: u16, length: u16) {
        for _ in 0..length {
            let word = self.vram[usize::from(source >> 1)];
            let byte = if source & 1 != 0 {
                word & 0x00ff
            } else {
                word >> 8
            };
            if self.address & 1 != 0 {
                self.vram_w(self.address >> 1, byte, 0x00ff);
            } else {
                self.vram_w(self.address >> 1, byte << 8, 0xff00);
            }
            source = source.wrapping_add(1);
            self.increment_address();
        }
    }

    pub fn ctrl_port_w(&mut self, data: u16) {
        self.fill_pending = false;
        if self.command_pending {
            self.command_pending = false;
            self.command_part2 = data;
            self.update_code_and_address();
            if self.code & CODE_DMA != 0 {
                self.handle_dma_bits();
            }
        } else if data & 0xc000 == 0x8000 {
            self.set_register(usize::from((data >> 8) & 0x1f), data as u8);
            self.code = 0;
            self.address = 0;
        } else {
            self.command_pending = true;
            self.command_part1 = data;
            self.update_code_and_address();
        }
    }

    fn vram_w(&mut self, word: u16, data: u16, mask: u16) {
        let cell = &mut self.vram[usize::from(word) & (VRAM_WORDS - 1)];
        *cell = (*cell & !mask) | (data & mask);
    }

    pub(super) fn vram_write(&mut self, data: u16) {
        let rs1 = self.regs[0x0c] & 0x01 != 0;
        let (base, size) = if rs1 {
            (u32::from(self.regs[0x05] & 0x7e) << 9, 0x400)
        } else {
            (u32::from(self.regs[0x05] & 0x7f) << 9, 0x200)
        };
        let data = if self.address & 1 != 0 {
            data.swap_bytes()
        } else {
            data
        };
        self.vram_w(self.address >> 1, data, 0xffff);
        let address = u32::from(self.address);
        if (base..base + size).contains(&address) {
            self.sprite_table[((address & (size - 1)) >> 1) as usize] = data;
        }
        self.increment_address();
    }

    pub(super) fn cram_write(&mut self, data: u16) {
        let index = usize::from((self.address & 0x7e) >> 1);
        self.cram[index] = data;
        self.palette_lookup[index] =
            ((data & 0x000e) >> 1) | ((data & 0x00e0) >> 2) | ((data & 0x0e00) >> 3);
        self.increment_address();
    }

    fn vsram_write(&mut self, data: u16) {
        self.vsram[usize::from((self.address & 0x7e) >> 1)] = data;
        self.increment_address();
    }

    pub fn data_port_w(&mut self, data: u16) {
        self.command_pending = false;
        if self.fill_pending {
            if self.address & 1 != 0 {
                self.vram_w(self.address >> 1, data & 0x00ff, 0x00ff);
            } else {
                self.vram_w(self.address >> 1, (data & 0x00ff) << 8, 0xff00);
            }
            for _ in 0..=u32::from(self.fill_length) {
                if self.address & 1 != 0 {
                    self.vram_w(self.address >> 1, data & 0xff00, 0xff00);
                } else {
                    self.vram_w(self.address >> 1, (data & 0xff00) >> 8, 0x00ff);
                }
                self.increment_address();
            }
            self.regs[0x13] = 0;
            self.regs[0x14] = 0;
            return;
        }
        match self.code & 0x0f {
            0x01 => self.vram_write(data),
            0x03 => self.cram_write(data),
            0x05 => self.vsram_write(data),
            _ => {}
        }
    }

    pub fn data_port_r(&mut self) -> u16 {
        self.command_pending = false;
        let value = match self.code & 0x0f {
            0x00 => self.vram[usize::from((self.address & 0xfffe) >> 1)],
            0x04 => self.vsram[usize::from((self.address & 0x7e) >> 1)],
            0x08 => self.cram[usize::from((self.address & 0x7e) >> 1)],
            // 0x05 reads 0 as in MAME. For the other codes (write or undefined modes) MAME
            // returns machine().rand(); this returns 0 instead so the core stays
            // deterministic (replays, save states and netplay must not depend on a RNG).
            _ => return 0,
        };
        self.increment_address();
        value
    }

    /// MAME `ctrl_port_r` (NTSC, FIFO always empty).
    pub fn ctrl_port_r(&self, hpos: u16) -> u16 {
        let hblank = (401..=460).contains(&hpos);
        let vblank = self.vblank_flag || self.regs[0x01] & 0x40 == 0;
        let odd_frame = self.imode & 1 != 0 && !self.imode_odd_frame;
        0x3600
            | (u16::from(self.irq6_pending) << 7)
            | (u16::from(self.sprite_collision) << 5)
            | (u16::from(odd_frame) << 4)
            | (u16::from(vblank) << 3)
            | (u16::from(hblank) << 2)
    }

    /// MAME `megadriv_read_hv_counters` with alternate timing: raster `vpos`/`hpos`.
    pub fn hv_counter(&self, vpos: i32, hpos: u16) -> u16 {
        let mut vpos = vpos;
        if hpos > 460 {
            vpos += 1;
        }
        if vpos < 0 {
            vpos = TOTAL_SCANLINES;
        }
        let line = vpos.rem_euclid(TOTAL_SCANLINES) as usize;
        let v = v_counter(line, self.regs[0x01] & 0x08 != 0);
        let h = if hpos > 0xf7 { hpos - 0x49 } else { hpos };
        (u16::from(v) << 8) | (h & 0x00ff)
    }

    /// MAME `vdp_w`, word `offset`. Returns the byte for the SN76496 at 0x10-0x17.
    pub fn write(&mut self, offset: u32, data: u16, mem_mask: u16) -> Option<u8> {
        match offset {
            0 | 1 => {
                let data = if mem_mask & 0xff00 == 0 {
                    (data & 0x00ff) | (data << 8)
                } else if mem_mask & 0x00ff == 0 {
                    (data & 0xff00) | (data >> 8)
                } else {
                    data
                };
                self.data_port_w(data);
                None
            }
            2 | 3 => {
                self.ctrl_port_w(data);
                None
            }
            8..=11 if mem_mask & 0x00ff != 0 => Some(data as u8),
            _ => None,
        }
    }

    /// MAME `vdp_r`, word `offset`; PSG and unmapped offsets read 0.
    pub fn read(&mut self, offset: u32, vpos: i32, hpos: u16) -> u16 {
        match offset {
            0 | 1 => self.data_port_r(),
            2 | 3 => self.ctrl_port_r(hpos),
            4..=7 => self.hv_counter(vpos, hpos),
            _ => 0,
        }
    }
}
