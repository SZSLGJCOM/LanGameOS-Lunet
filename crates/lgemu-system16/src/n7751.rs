//! System 16A N7751 voice board: a NEC uPD7751 (8048-family MCU with the
//! speech program in its 1 KiB internal ROM, shared `lgemu-mcs48` core), an
//! 8243 expander that drives the sample-ROM address, and an 8-bit R-2R DAC on
//! port 1.
//!
//! Wiring follows MAME `segas16a.cpp` (`system16a` machine config and the
//! `upd7751_*` handlers):
//! - Z80 port 0x80 (`upd7751_command_w`): D0 is sample-ROM A14, D1-D4 the
//!   ROM chip selects (one 32 KiB ROM on shinobi, so they add nothing) and
//!   D7-D5 the 3-bit command the MCU reads on P24-P26.
//! - YM2151 CT1/CT2 (`upd7751_control_w`): CT1 low holds the MCU in reset,
//!   CT2 low asserts its `/INT`.
//! - `INS A,BUS` reads the sample ROM at the current address; the 8243 ports
//!   P4-P7 set address bits 0-3, 4-7, 8-11 and 12-13.
//! - P2 reads `0x80 | command << 4 | expander nibble`; T1 is grounded.
//! - P1 drives the DAC (`DAC_8BIT_R2R`: code / 256 of the -1..1 range).

use crate::mix::LevelResampler;
use lgemu_mcs48::{I8243, MCS48_CLOCKS_PER_CYCLE, Mcs48Bus, Mcs48Cpu, Mcs48Port};
use std::sync::Arc;

/// MAME `UPD7751(config, m_upd7751, 6000000)`.
const N7751_CLOCK_HZ: u32 = 6_000_000;
/// MCS-48 machine cycles per second (6 MHz / 15).
pub(crate) const N7751_CYCLE_HZ: u32 = N7751_CLOCK_HZ / MCS48_CLOCKS_PER_CYCLE;
/// uPD7751: 64 bytes of data RAM.
const N7751_RAM_BYTES: usize = 64;
/// Address bits 0-13 come from the 8243; bit 14 from the Z80 command port.
const ROM_ADDRESS_EXPANDER_MASK: u32 = 0x3fff;
/// Value read from unpopulated sample-ROM space.
const OPEN_BUS: u8 = 0xff;

/// MAME `dac_mapper_unsigned` over the default -1..1 output range.
pub(crate) fn dac_level(code: u8) -> f32 {
    f32::from(code) / 128.0 - 1.0
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct N7751Io {
    /// Internal mask ROM (`7751.bin`); program space outside it reads 0.
    #[serde(skip)]
    program: Arc<[u8]>,
    /// Sample ROM (`upd7751data`).
    #[serde(skip)]
    data: Arc<[u8]>,
    rom_address: u32,
    command: u8,
    expander: I8243,
    dac: u8,
}

impl Mcs48Bus for N7751Io {
    fn read_program(&mut self, address: u16) -> u8 {
        self.program.get(usize::from(address)).copied().unwrap_or(0)
    }

    fn read_bus(&mut self) -> u8 {
        self.data
            .get(self.rom_address as usize)
            .copied()
            .unwrap_or(OPEN_BUS)
    }

    fn read_port(&mut self, port: Mcs48Port) -> u8 {
        match port {
            Mcs48Port::P1 => 0xff,
            Mcs48Port::P2 => 0x80 | ((self.command & 0x07) << 4) | (self.expander.p2_r() & 0x0f),
        }
    }

    fn write_port(&mut self, port: Mcs48Port, value: u8) {
        match port {
            Mcs48Port::P1 => self.dac = value,
            Mcs48Port::P2 => self.expander.p2_w(value & 0x0f),
        }
    }

    fn write_prog(&mut self, high: bool) {
        if let Some(output) = self.expander.prog_w(high) {
            let shift = u32::from(output.port) * 4;
            let mask = (0x0f << shift) & ROM_ADDRESS_EXPANDER_MASK;
            self.rom_address =
                (self.rom_address & !mask) | ((u32::from(output.value) << shift) & mask);
        }
    }
}

/// The voice MCU, its ROM/expander wiring and its DAC output stream.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct N7751Voice {
    cpu: Mcs48Cpu,
    io: N7751Io,
    /// CT1 low: the MCU is held in reset and restarts when it is released.
    held_in_reset: bool,
    /// MCU cycles owed to elapsed board time; an instruction that overruns
    /// the owed time leaves it negative.
    cycle_debt: i64,
    last_command: u8,
    output: LevelResampler,
}

impl N7751Voice {
    pub(crate) fn new(program: &[u8], data: &[u8], sample_rate: u32) -> Self {
        let mut io = N7751Io {
            program: Arc::from(program),
            data: Arc::from(data),
            rom_address: 0,
            command: 0,
            expander: I8243::default(),
            dac: 0,
        };
        let mut cpu = Mcs48Cpu::new(N7751_RAM_BYTES);
        cpu.reset(&mut io);
        Self {
            cpu,
            io,
            held_in_reset: false,
            cycle_debt: 0,
            last_command: 0,
            output: LevelResampler::new(u64::from(N7751_CYCLE_HZ), sample_rate),
        }
    }

    /// MAME `upd7751_command_w`.
    pub(crate) fn write_command(&mut self, data: u8) {
        self.last_command = data;
        self.io.rom_address =
            (self.io.rom_address & ROM_ADDRESS_EXPANDER_MASK) | (u32::from(data & 0x01) << 14);
        self.io.command = data >> 5;
    }

    /// MAME `upd7751_control_w` with the YM2151 CT2/CT1 pins as bits 1/0.
    /// Releasing a held reset restarts the MCU (MAME `INPUT_LINE_RESET`).
    pub(crate) fn write_control(&mut self, pins: u8) {
        let reset = pins & 0x01 == 0;
        if self.held_in_reset && !reset {
            self.cpu.reset(&mut self.io);
            self.cycle_debt = 0;
        }
        self.held_in_reset = reset;
        self.cpu.set_irq_line(pins & 0x02 == 0);
    }

    pub(crate) fn last_command(&self) -> u8 {
        self.last_command
    }

    /// Current DAC code on port 1.
    pub(crate) fn dac(&self) -> u8 {
        self.io.dac
    }

    /// Runs the MCU for `cycles` machine cycles of board time and records the
    /// DAC level it held over each instruction.
    pub(crate) fn advance(&mut self, cycles: u32) {
        if self.held_in_reset {
            self.output.advance(dac_level(self.io.dac), cycles);
            return;
        }
        self.cycle_debt += i64::from(cycles);
        while self.cycle_debt > 0 {
            let level = dac_level(self.io.dac);
            let used = self.cpu.step(&mut self.io);
            self.output.advance(level, used);
            self.cycle_debt -= i64::from(used);
        }
    }

    /// Output samples produced ahead of the frame that will take them.
    #[cfg(test)]
    pub(crate) fn pending_samples(&self) -> usize {
        self.output.pending_len()
    }

    /// Fills `output` with the DAC level at the output rate.
    pub(crate) fn write_samples(&mut self, output: &mut [f32]) {
        self.output.write_samples(output, dac_level(self.io.dac));
    }
}

impl N7751Voice {
    pub(crate) fn restore_media(&mut self, runtime: &Self) -> Result<(), String> {
        runtime.cpu.validate_state(&self.cpu)?;
        self.io.expander.validate_state()?;
        runtime.output.validate_state(&self.output)?;
        if self.io.rom_address > 0x7fff
            || self.io.command > 7
            || !(-3..=0).contains(&self.cycle_debt)
            || self.io.command != self.last_command >> 5
            || ((self.io.rom_address >> 14) as u8) != self.last_command & 1
        {
            return Err(
                "System16 N7751 state has invalid ROM address, command or cycle debt".into(),
            );
        }
        self.io.program.clone_from(&runtime.io.program);
        self.io.data.clone_from(&runtime.io.data);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sets the sample-ROM address through the 8243, copies the addressed
    /// byte to the DAC, reads P2 into R7 and spins.
    fn fetch_sample_program() -> Vec<u8> {
        let mut program = vec![0_u8; 0x400];
        program[..16].copy_from_slice(&[
            0x23, 0x05, // MOV A,#5
            0x3c, // MOVD P4,A      ; address bits 0-3
            0x23, 0x03, // MOV A,#3
            0x3d, // MOVD P5,A      ; address bits 4-7
            0x23, 0x02, // MOV A,#2
            0x3f, // MOVD P7,A      ; address bits 12-13
            0x08, // INS A,BUS
            0x39, // OUTL P1,A      ; DAC
            0x0a, // IN A,P2
            0xaf, // MOV R7,A
            0x04, 0x0d, // JMP 00Dh
            0x00,
        ]);
        program
    }

    #[test]
    fn expander_and_command_port_address_the_sample_rom() {
        let mut data = vec![0_u8; 0x8000];
        data[0x6035] = 0xc4;
        let mut voice = N7751Voice::new(&fetch_sample_program(), &data, 44_100);
        // D7-D5 = 5 (command), D0 = 1 (A14).
        voice.write_command(0xa1);
        voice.advance(40);
        assert_eq!(voice.io.rom_address, 0x6035);
        assert_eq!(voice.dac(), 0xc4);
        // P2 pins 0x80 | command << 4 | released expander nibble (0xdf),
        // ANDed with the P2 latch the last expander write left at 0xf2.
        assert_eq!(voice.cpu.ram()[7], 0xd2);
        assert_eq!(voice.last_command(), 0xa1);
    }

    #[test]
    fn ct1_low_holds_the_mcu_and_release_restarts_it() {
        let data = vec![0x40_u8; 0x8000];
        let mut voice = N7751Voice::new(&fetch_sample_program(), &data, 44_100);
        voice.advance(40);
        assert_eq!(voice.dac(), 0x40);
        voice.write_control(0x02);
        let pc = voice.cpu.pc();
        voice.advance(100);
        assert_eq!(voice.cpu.pc(), pc);
        voice.write_control(0x03);
        // Reset put port 1 back to 0xff; the program writes the DAC again.
        assert_eq!(voice.dac(), 0xff);
        assert_eq!(voice.cpu.pc(), 0);
        voice.advance(40);
        assert_eq!(voice.dac(), 0x40);
    }

    #[test]
    fn dac_stream_follows_board_time_at_the_output_rate() {
        let data = vec![0x00_u8; 0x8000];
        let mut voice = N7751Voice::new(&fetch_sample_program(), &data, 44_100);
        // One second of MCU time in uneven slices.
        let mut remaining = N7751_CYCLE_HZ;
        while remaining > 0 {
            let slice = remaining.min(7);
            voice.advance(slice);
            remaining -= slice;
        }
        let pending = voice.output.pending_len();
        assert!((44_100..=44_101).contains(&pending), "{pending}");
        let mut output = vec![0.0; 44_100];
        voice.write_samples(&mut output);
        // DAC code 0 is the bottom of the R-2R range once the program runs.
        assert_eq!(output[44_000], -1.0);
    }

    #[test]
    fn dac_level_maps_codes_over_the_r2r_range() {
        assert_eq!(dac_level(0x00), -1.0);
        assert_eq!(dac_level(0x80), 0.0);
        assert!((dac_level(0xff) - 0.992_187_5).abs() < 1e-7);
    }
}
