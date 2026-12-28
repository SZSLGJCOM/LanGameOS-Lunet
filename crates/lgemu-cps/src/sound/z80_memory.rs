//! Z80 side of the CPS-1 sound board: the MAME `cps1.cpp` `sub_map` (fixed
//! and banked audio ROM, work RAM, YM2151, MSM6295 and the two sound
//! latches) and its save state.

use std::convert::Infallible;
use std::sync::Arc;

use lgemu_ym2151::{Ym2151, Ym2151StereoFrameRenderer};
use lgemu_z80::Z80Bus;
use serde::{Deserialize, Serialize};

use super::Z80_CLOCK_HZ;
use super::msm6295::{Msm6295, Msm6295State};

pub(super) const Z80_FIXED_ROM_END: usize = 0x8000;
pub(super) const Z80_BANKED_ROM_START: usize = 0x8000;
pub(super) const Z80_BANKED_ROM_END: usize = 0xC000;
pub(super) const Z80_BANKED_ROM_SOURCE: usize = 0x10_000;
pub(super) const Z80_BANKED_ROM_SIZE: usize = Z80_BANKED_ROM_END - Z80_BANKED_ROM_START;
pub(super) const Z80_WORK_RAM_START: usize = 0xD000;
pub(super) const Z80_WORK_RAM_SIZE: usize = 0x0800;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Z80MemoryState {
    pub(super) work_ram: Vec<u8>,
    pub(super) audio_bank: u8,
    pub(super) ym_selected_reg: u8,
    pub(super) ym: Ym2151,
    pub(super) oki: Msm6295State,
    pub(super) sound_latch: u8,
    pub(super) sound_latch2: u8,
    pub(super) sound_latch_pending: bool,
    pub(super) sound_latch2_pending: bool,
    pub(super) sound_latch_consumptions: u64,
    pub(super) sound_latch2_consumptions: u64,
}

#[derive(Debug, Clone)]
pub(super) struct Z80Memory {
    pub(super) audio_rom: Arc<[u8]>,
    pub(super) work_ram: Box<[u8; Z80_WORK_RAM_SIZE]>,
    pub(super) audio_bank: u8,
    pub(super) ym_selected_reg: u8,
    pub(super) ym: Ym2151,
    pub(super) ym_frame: Ym2151StereoFrameRenderer,
    pub(super) oki: Msm6295,
    pub(super) sound_latch: u8,
    pub(super) sound_latch2: u8,
    pub(super) sound_latch_pending: bool,
    pub(super) sound_latch2_pending: bool,
    pub(super) sound_latch_consumptions: u64,
    pub(super) sound_latch2_consumptions: u64,
}

impl Z80Memory {
    pub(super) fn new(audio_rom: Arc<[u8]>, oki_rom: Arc<[u8]>, sample_rate: u32) -> Self {
        Self {
            oki: Msm6295::from_shared_rom(oki_rom, 0, sample_rate, Z80_CLOCK_HZ),
            audio_rom,
            work_ram: Box::new([0; Z80_WORK_RAM_SIZE]),
            audio_bank: 0,
            ym_selected_reg: 0,
            ym: Ym2151::new(sample_rate),
            ym_frame: Ym2151StereoFrameRenderer::default(),
            sound_latch: 0,
            sound_latch2: 0,
            sound_latch_pending: false,
            sound_latch2_pending: false,
            sound_latch_consumptions: 0,
            sound_latch2_consumptions: 0,
        }
    }

    fn work_ram_offset(address: usize) -> Option<usize> {
        (Z80_WORK_RAM_START..Z80_WORK_RAM_START + Z80_WORK_RAM_SIZE)
            .contains(&address)
            .then(|| address - Z80_WORK_RAM_START)
    }

    fn map_io_read(&mut self, address: u16) -> Option<u8> {
        match address {
            0xF000 => Some(0xFF),
            0xF001 => Some(self.ym.read_status()),
            0xF002 => Some(self.oki.read_status()),
            0xF008 => {
                let value = self.sound_latch;
                if self.sound_latch_pending {
                    self.sound_latch_pending = false;
                    self.sound_latch_consumptions = self.sound_latch_consumptions.saturating_add(1);
                }
                Some(value)
            }
            0xF00A => {
                let value = self.sound_latch2;
                if self.sound_latch2_pending {
                    self.sound_latch2_pending = false;
                    self.sound_latch2_consumptions =
                        self.sound_latch2_consumptions.saturating_add(1);
                }
                Some(value)
            }
            _ => None,
        }
    }

    fn map_io_write(&mut self, address: u16, value: u8) -> bool {
        match address {
            0xF000 => {
                self.ym_selected_reg = value;
                true
            }
            0xF001 => {
                self.ym_frame
                    .write(&mut self.ym, self.ym_selected_reg, value);
                true
            }
            0xF002 => {
                self.oki.write_command(value);
                true
            }
            0xF004 => {
                self.audio_bank = value & 0x01;
                true
            }
            0xF006 => {
                self.oki.set_pin7(value & 0x01 != 0);
                true
            }
            _ => false,
        }
    }

    pub(super) fn banked_rom_source(&self, address: usize) -> Option<usize> {
        (Z80_BANKED_ROM_START..Z80_BANKED_ROM_END)
            .contains(&address)
            .then(|| {
                Z80_BANKED_ROM_SOURCE
                    + usize::from(self.audio_bank) * Z80_BANKED_ROM_SIZE
                    + (address - Z80_BANKED_ROM_START)
            })
    }

    fn read_rom(&self, address: usize) -> Option<u8> {
        let source = match address {
            0..Z80_FIXED_ROM_END => address,
            _ => self.banked_rom_source(address)?,
        };
        self.audio_rom.get(source).copied()
    }

    pub(super) fn read_mapped(&mut self, address: u16) -> u8 {
        if let Some(value) = self.map_io_read(address) {
            return value;
        }
        let address = usize::from(address);
        if let Some(offset) = Self::work_ram_offset(address) {
            return self.work_ram[offset];
        }
        self.read_rom(address).unwrap_or(0xFF)
    }

    pub(super) fn write_mapped(&mut self, address: u16, value: u8) {
        if self.map_io_write(address, value) {
            return;
        }
        if let Some(offset) = Self::work_ram_offset(usize::from(address)) {
            self.work_ram[offset] = value;
        }
    }

    #[cfg(test)]
    pub(super) fn read_byte(&mut self, address: u16) -> u8 {
        self.read_mapped(address)
    }

    #[cfg(test)]
    pub(super) fn write_byte(&mut self, address: u16, value: u8) {
        self.write_mapped(address, value);
    }

    pub(super) fn export_state(&self) -> Z80MemoryState {
        Z80MemoryState {
            work_ram: self.work_ram.to_vec(),
            audio_bank: self.audio_bank,
            ym_selected_reg: self.ym_selected_reg,
            ym: self.ym.clone(),
            oki: self.oki.export_state(),
            sound_latch: self.sound_latch,
            sound_latch2: self.sound_latch2,
            sound_latch_pending: self.sound_latch_pending,
            sound_latch2_pending: self.sound_latch2_pending,
            sound_latch_consumptions: self.sound_latch_consumptions,
            sound_latch2_consumptions: self.sound_latch2_consumptions,
        }
    }

    #[cfg(test)]
    pub(super) fn export_state_into(&self, state: &mut Z80MemoryState) {
        state.work_ram.clear();
        state.work_ram.extend_from_slice(&self.work_ram[..]);
        state.audio_bank = self.audio_bank;
        state.ym_selected_reg = self.ym_selected_reg;
        state.ym.clone_from(&self.ym);
        self.oki.export_state_into(&mut state.oki);
        state.sound_latch = self.sound_latch;
        state.sound_latch2 = self.sound_latch2;
        state.sound_latch_pending = self.sound_latch_pending;
        state.sound_latch2_pending = self.sound_latch2_pending;
        state.sound_latch_consumptions = self.sound_latch_consumptions;
        state.sound_latch2_consumptions = self.sound_latch2_consumptions;
    }

    pub(super) fn validate_state(&self, state: &Z80MemoryState) -> Result<(), String> {
        if state.work_ram.len() != Z80_WORK_RAM_SIZE {
            return Err(format!(
                "CPS sound state work RAM has length {}; expected {Z80_WORK_RAM_SIZE}",
                state.work_ram.len()
            ));
        }
        if state.audio_bank > 1 {
            return Err("CPS sound state has an invalid audio ROM bank".to_string());
        }
        self.ym.validate_state(&state.ym)?;
        self.oki.validate_state(&state.oki)
    }

    pub(super) fn import_state(&mut self, state: &Z80MemoryState) -> Result<(), String> {
        self.validate_state(state)?;
        self.oki.import_state(&state.oki)?;
        self.work_ram.copy_from_slice(&state.work_ram);
        self.audio_bank = state.audio_bank;
        self.ym_selected_reg = state.ym_selected_reg;
        self.ym = state.ym.clone();
        self.sound_latch = state.sound_latch;
        self.sound_latch2 = state.sound_latch2;
        self.sound_latch_pending = state.sound_latch_pending;
        self.sound_latch2_pending = state.sound_latch2_pending;
        self.sound_latch_consumptions = state.sound_latch_consumptions;
        self.sound_latch2_consumptions = state.sound_latch2_consumptions;
        Ok(())
    }

    pub(super) fn advance_cycles(&mut self, cycles: u32) {
        self.ym.advance_cycles(cycles);
        self.oki.advance_cycles(cycles);
    }
}

impl Z80Bus for Z80Memory {
    type Error = Infallible;

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        Ok(self.read_mapped(address))
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        self.write_mapped(address, value);
        Ok(())
    }

    fn input_port(&mut self, _port: u16) -> Result<u8, Self::Error> {
        Ok(0xFF)
    }

    fn output_port(&mut self, _port: u16, _value: u8) -> Result<(), Self::Error> {
        Ok(())
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        Ok(0xFF)
    }
}
