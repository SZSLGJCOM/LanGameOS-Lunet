//! Test-only research observers of the CPS-1 sound Z80's audio-bank window.

use std::convert::Infallible;

use lgemu_z80::Z80Bus;

use super::z80_memory::{Z80_BANKED_ROM_END, Z80_BANKED_ROM_START, Z80Memory};

const MAX_RESEARCH_Z80_AUDIO_BANK_OBSERVATIONS: usize = 16;

/// One memory-mapped Z80 audio-bank write observed by a local research probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CpsResearchZ80AudioBankWriteObservation {
    pub raw_value: u8,
    pub previous_bank: u8,
    pub selected_bank: u8,
}

/// One bank-window read observed through the `Z80Bus` callback.
///
/// `missing` describes whether the selected source offset fell outside the assembled audio ROM;
/// it does not describe the byte value returned by a valid ROM location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CpsResearchZ80BankedReadObservation {
    pub address: u16,
    pub bank: u8,
    pub source_offset: usize,
    pub missing: bool,
}

/// Bounded facts captured from the Z80 bank window during a local research probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CpsResearchZ80AudioBankSnapshot {
    pub f004_write_count: u64,
    pub bank_window_pc_entry_count: u64,
    pub banked_rom_read_count: u64,
    pub banked_rom_miss_count: u64,
    pub f004_writes: Vec<CpsResearchZ80AudioBankWriteObservation>,
    pub bank_window_pc_entries: Vec<u16>,
    pub banked_rom_reads: Vec<CpsResearchZ80BankedReadObservation>,
}

/// Test-only observer for the existing Z80 machine callback surface.
///
/// This observer never becomes part of `CpsSoundState`, rollback data, or product runtime. It
/// counts `Machine::peek` calls in the bank window and instruction-boundary PC transitions; it
/// must not be interpreted as a hardware bus-cycle trace.
#[derive(Debug, Default)]
pub(crate) struct CpsResearchZ80AudioBankRecorder {
    f004_write_count: u64,
    bank_window_pc_entry_count: u64,
    banked_rom_read_count: u64,
    banked_rom_miss_count: u64,
    f004_writes: Vec<CpsResearchZ80AudioBankWriteObservation>,
    bank_window_pc_entries: Vec<u16>,
    banked_rom_reads: Vec<CpsResearchZ80BankedReadObservation>,
}

impl CpsResearchZ80AudioBankRecorder {
    pub(super) fn record_f004_write(
        &mut self,
        raw_value: u8,
        previous_bank: u8,
        selected_bank: u8,
    ) {
        self.f004_write_count = self.f004_write_count.saturating_add(1);
        if self.f004_writes.len() < MAX_RESEARCH_Z80_AUDIO_BANK_OBSERVATIONS {
            self.f004_writes
                .push(CpsResearchZ80AudioBankWriteObservation {
                    raw_value,
                    previous_bank,
                    selected_bank,
                });
        }
    }

    pub(super) fn record_bank_window_pc_transition(&mut self, previous_pc: u16, current_pc: u16) {
        let was_in_window =
            (Z80_BANKED_ROM_START as u16..Z80_BANKED_ROM_END as u16).contains(&previous_pc);
        let is_in_window =
            (Z80_BANKED_ROM_START as u16..Z80_BANKED_ROM_END as u16).contains(&current_pc);
        if !was_in_window && is_in_window {
            self.bank_window_pc_entry_count = self.bank_window_pc_entry_count.saturating_add(1);
            if self.bank_window_pc_entries.len() < MAX_RESEARCH_Z80_AUDIO_BANK_OBSERVATIONS {
                self.bank_window_pc_entries.push(current_pc);
            }
        }
    }

    pub(super) fn record_banked_rom_read(
        &mut self,
        address: u16,
        bank: u8,
        source_offset: usize,
        missing: bool,
    ) {
        self.banked_rom_read_count = self.banked_rom_read_count.saturating_add(1);
        if missing {
            self.banked_rom_miss_count = self.banked_rom_miss_count.saturating_add(1);
        }
        if self.banked_rom_reads.len() < MAX_RESEARCH_Z80_AUDIO_BANK_OBSERVATIONS {
            self.banked_rom_reads
                .push(CpsResearchZ80BankedReadObservation {
                    address,
                    bank,
                    source_offset,
                    missing,
                });
        }
    }

    pub(crate) fn snapshot(&self) -> CpsResearchZ80AudioBankSnapshot {
        CpsResearchZ80AudioBankSnapshot {
            f004_write_count: self.f004_write_count,
            bank_window_pc_entry_count: self.bank_window_pc_entry_count,
            banked_rom_read_count: self.banked_rom_read_count,
            banked_rom_miss_count: self.banked_rom_miss_count,
            f004_writes: self.f004_writes.clone(),
            bank_window_pc_entries: self.bank_window_pc_entries.clone(),
            banked_rom_reads: self.banked_rom_reads.clone(),
        }
    }
}

/// A test-only proxy which observes the existing `Z80Bus` calls without changing the
/// memory map.
pub(super) struct ResearchZ80Machine<'a> {
    pub(super) memory: &'a mut Z80Memory,
    pub(super) recorder: &'a mut CpsResearchZ80AudioBankRecorder,
}

impl Z80Bus for ResearchZ80Machine<'_> {
    type Error = Infallible;

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        let address_as_usize = usize::from(address);
        let banked_read = self
            .memory
            .banked_rom_source(address_as_usize)
            .map(|source_offset| {
                (
                    self.memory.audio_bank,
                    source_offset,
                    self.memory.audio_rom.get(source_offset).is_none(),
                )
            });
        let value = self.memory.read_mapped(address);
        if let Some((bank, source_offset, missing)) = banked_read {
            self.recorder
                .record_banked_rom_read(address, bank, source_offset, missing);
        }
        Ok(value)
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        let previous_bank = self.memory.audio_bank;
        self.memory.write_mapped(address, value);
        if address == 0xf004 {
            self.recorder
                .record_f004_write(value, previous_bank, self.memory.audio_bank);
        }
        Ok(())
    }

    fn input_port(&mut self, port: u16) -> Result<u8, Self::Error> {
        self.memory.input_port(port)
    }

    fn output_port(&mut self, port: u16, value: u8) -> Result<(), Self::Error> {
        self.memory.output_port(port, value)
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        self.memory.acknowledge_interrupt()
    }
}
