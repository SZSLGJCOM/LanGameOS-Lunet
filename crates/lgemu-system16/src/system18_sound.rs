//! Sega System 18 sound board (MAME `segas18.cpp`): Z80 @ 8 MHz with
//! `sound_map` (ROM 0x0000-0x9fff, 8K bank window 0xa000 over the 256-entry
//! `soundbank` of the 0x200000 sound region, RF5C68 `map` at 0xc000, RAM
//! 0xe000) and `sound_portmap` (0x80 / 0x90 YM3438 #1 / #2 mirror 0x0c, 0xa0
//! `soundbank_w` mirror 0x1f, 0xc0 315-5195 `pread` / `pwrite` mirror 0x1f).
//! YM #1 drives Z80 IRQ0; the mapper's PBF output drives the Z80 NMI.
//!
//! The shared chips are used through their public APIs: YM3438 timers advance
//! one sample per 144 Z80 T-states (both 8 MHz); the RF5C68 (10 MHz, one
//! sample per 384 clocks) ticks at 10/8 of the Z80 clock.
//!
//! Audio follows the MAME routes to the mono speaker (YM #1 and #2 at 0.40,
//! RF5C68 at 1.0, all outputs): each chip's level is box-filtered from its own
//! clock to [`SYSTEM16_AUDIO_SAMPLE_RATE`] and the two streams are summed.

use std::sync::Arc;

use lgemu_rf5c68::{RF5C68_CLOCK_DIVIDER, Rf5c68};
use lgemu_ym3438::{YM3438_CLOCKS_PER_SAMPLE, Ym3438};
use lgemu_z80::{Z80Bus, Z80Cpu};
use serde::{Deserialize, Serialize};

use crate::mix::LevelResampler;
use crate::sound::SYSTEM16_AUDIO_SAMPLE_RATE;

/// MAME `ROM_REGION( 0x200000, "soundcpu", ROMREGION_ERASEFF )`.
pub const SYSTEM18_SOUND_ROM_BYTES: usize = 0x20_0000;
/// Z80 RAM at 0xe000-0xffff.
pub const SYSTEM18_SOUND_RAM_BYTES: usize = 0x2000;
const BANK_BYTES: usize = 0x2000;
/// RF5C68 clocks per Z80 T-state = 10 MHz / 8 MHz.
const PCM_CLOCK_NUM: u32 = 10;
const PCM_CLOCK_DEN: u32 = 8;
/// YM3438 input clock (= Z80 clock) and RF5C68 clock.
const YM_CLOCK_HZ: u64 = 8_000_000;
const PCM_CLOCK_HZ: u64 = 10_000_000;
/// MAME `add_route(ALL_OUTPUTS, "mono", 0.40)` per YM3438, 1.0 for the RF5C68.
const YM_ROUTE_GAIN: f32 = 0.40;
const PCM_ROUTE_GAIN: f32 = 1.0;
/// 16-bit chip output full scale.
const FULL_SCALE: f32 = 32768.0;

fn route_level(sum: i32, gain: f32) -> f32 {
    (sum as f32 * gain / FULL_SCALE).clamp(-1.0, 1.0)
}

fn empty_rom() -> Arc<[u8]> {
    Arc::from(Vec::new())
}

/// Z80 memory and I/O space of the System 18 sound board.
#[derive(Clone, Serialize, Deserialize)]
pub struct System18SoundBus {
    #[serde(skip, default = "empty_rom")]
    rom: Arc<[u8]>,
    bank: u8,
    ram: Vec<u8>,
    ym1: Ym3438,
    ym2: Ym3438,
    pcm: Rf5c68,
    /// 315-5195 `m_to_sound` (main CPU register 3 write).
    to_sound: u8,
    /// 315-5195 `m_from_sound` (Z80 `pwrite`, main CPU register 3 read).
    from_sound: u8,
    /// PBF: a command the Z80 has not read through `pread`.
    pbf: bool,
    /// Evidence tap: (Z80 T-state, port, value) of YM writes and `pread`s.
    #[serde(skip)]
    port_log: Option<Vec<(u64, u8, u8)>>,
    #[serde(skip)]
    log_clock: u64,
}

impl System18SoundBus {
    pub fn new(rom: Arc<[u8]>) -> Self {
        Self {
            rom,
            bank: 0,
            ram: vec![0; SYSTEM18_SOUND_RAM_BYTES],
            ym1: Ym3438::new(),
            ym2: Ym3438::new(),
            pcm: Rf5c68::new(),
            to_sound: 0,
            from_sound: 0,
            pbf: false,
            port_log: None,
            log_clock: 0,
        }
    }

    /// Device resets; Z80 RAM is not cleared (MAME `ram()` keeps contents).
    pub fn reset(&mut self) {
        self.bank = 0;
        self.ym1.reset();
        self.ym2.reset();
        self.pcm = Rf5c68::new();
        self.to_sound = 0;
        self.from_sound = 0;
        self.pbf = false;
    }

    pub fn bank(&self) -> u8 {
        self.bank
    }

    pub fn pbf(&self) -> bool {
        self.pbf
    }

    pub fn from_sound(&self) -> u8 {
        self.from_sound
    }

    pub fn pcm(&self) -> &Rf5c68 {
        &self.pcm
    }

    pub fn ym(&self, index: usize) -> &Ym3438 {
        if index == 0 { &self.ym1 } else { &self.ym2 }
    }

    /// Byte of Z80 RAM at `address` (0xe000-0xffff).
    pub fn read_ram(&self, address: u16) -> u8 {
        self.ram[usize::from(address) % SYSTEM18_SOUND_RAM_BYTES]
    }

    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// YM #1 IRQ output (`ym1.irq_handler` -> soundcpu IRQ0); YM #2's is
    /// not connected.
    pub fn irq_asserted(&self) -> bool {
        self.ym1.irq()
    }

    /// 315-5195 `write_to_sound`: latches the command and raises PBF.
    pub fn write_command(&mut self, data: u8) {
        self.to_sound = data;
        self.pbf = true;
    }

    /// One YM3438 output sample from both chips (advances their timers).
    pub fn generate_ym_sample(&mut self) -> i32 {
        let (l1, r1) = self.ym1.generate();
        let (l2, r2) = self.ym2.generate();
        l1 + r1 + l2 + r2
    }

    fn rom_byte(&self, offset: usize) -> u8 {
        self.rom.get(offset).copied().unwrap_or(0xff)
    }
}

impl Z80Bus for System18SoundBus {
    type Error = std::convert::Infallible;

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        Ok(match address {
            0x0000..=0x9fff => self.rom_byte(usize::from(address)),
            0xa000..=0xbfff => {
                self.rom_byte(usize::from(self.bank) * BANK_BYTES + usize::from(address - 0xa000))
            }
            // `rf5c68_device::map`: 0x0000-0x0fff registers, 0x1000-0x1fff wave RAM.
            0xc000..=0xcfff => self.pcm.read((address & 0x0f) as u8),
            0xd000..=0xdfff => self.pcm.mem_read(address & 0x0fff),
            0xe000..=0xffff => self.ram[usize::from(address - 0xe000)],
        })
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        match address {
            0xc000..=0xcfff => {
                let offset = address & 0x0fff;
                if offset <= 0x08 {
                    self.pcm.write(offset as u8, value);
                }
            }
            0xd000..=0xdfff => self.pcm.mem_write(address & 0x0fff, value),
            0xe000..=0xffff => self.ram[usize::from(address - 0xe000)] = value,
            _ => {}
        }
        Ok(())
    }

    fn input_port(&mut self, port: u16) -> Result<u8, Self::Error> {
        let port = port as u8;
        Ok(match port & 0xf0 {
            0x80 => self.ym1.read(port & 3),
            0x90 => self.ym2.read(port & 3),
            0xc0 | 0xd0 => {
                // `pread`: clears PBF.
                self.pbf = false;
                if let Some(log) = self.port_log.as_mut() {
                    log.push((self.log_clock, port, self.to_sound));
                }
                self.to_sound
            }
            _ => 0xff,
        })
    }

    fn output_port(&mut self, port: u16, value: u8) -> Result<(), Self::Error> {
        let port = port as u8;
        if let (Some(log), 0x80 | 0x90) = (self.port_log.as_mut(), port & 0xf0) {
            log.push((self.log_clock, port, value));
        }
        match port & 0xf0 {
            0x80 => self.ym1.write(port & 3, value),
            0x90 => self.ym2.write(port & 3, value),
            0xa0 | 0xb0 => self.bank = value,
            0xc0 | 0xd0 => self.from_sound = value,
            _ => {}
        }
        Ok(())
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        Ok(0xff)
    }
}

/// Z80 + chips, run by T-state budgets.
#[derive(Clone, Serialize, Deserialize)]
pub struct System18SoundBoard {
    cpu: Z80Cpu,
    bus: System18SoundBus,
    /// Last PBF level seen, so each raised PBF delivers one NMI edge.
    nmi_line: bool,
    ym_phase: u32,
    pcm_phase: u32,
    /// Remaining T-states granted by [`Self::run`] (negative: overrun).
    credit: i64,
    t_states: u64,
    ym_samples: u64,
    pcm_samples: u64,
    fault: Option<String>,
    ym_audio: LevelResampler,
    pcm_audio: LevelResampler,
    /// Evidence tap: routed per-chip levels at native rates (YM, PCM); not saved.
    #[serde(skip)]
    chip_tap: Option<(Vec<f32>, Vec<f32>)>,
}

impl System18SoundBoard {
    pub fn new(rom: Arc<[u8]>) -> Self {
        let mut board = Self {
            cpu: Z80Cpu::new(),
            bus: System18SoundBus::new(rom),
            nmi_line: false,
            ym_phase: 0,
            pcm_phase: 0,
            credit: 0,
            t_states: 0,
            ym_samples: 0,
            pcm_samples: 0,
            fault: None,
            ym_audio: LevelResampler::new(YM_CLOCK_HZ, SYSTEM16_AUDIO_SAMPLE_RATE),
            pcm_audio: LevelResampler::new(PCM_CLOCK_HZ, SYSTEM16_AUDIO_SAMPLE_RATE),
            chip_tap: None,
        };
        board.reset();
        board
    }

    pub fn reset(&mut self) {
        self.cpu.reset();
        self.bus.reset();
        self.nmi_line = false;
        self.credit = 0;
        self.fault = None;
    }

    /// Re-attaches the (not serialized) sound ROM after a state load.
    pub fn restore_rom(&mut self, rom: Arc<[u8]>) -> Result<(), String> {
        if !rom.is_empty() && rom.len() != SYSTEM18_SOUND_ROM_BYTES {
            return Err(format!(
                "System18 sound ROM must be {SYSTEM18_SOUND_ROM_BYTES:#x} bytes"
            ));
        }
        if self.bus.ram.len() != SYSTEM18_SOUND_RAM_BYTES {
            return Err("System18 sound RAM size mismatch".into());
        }
        self.bus.rom = rom;
        Ok(())
    }

    pub(crate) fn rom(&self) -> Arc<[u8]> {
        Arc::clone(&self.bus.rom)
    }

    pub fn bus(&self) -> &System18SoundBus {
        &self.bus
    }

    pub fn write_command(&mut self, data: u8) {
        self.bus.write_command(data);
    }

    pub fn from_sound(&self) -> u8 {
        self.bus.from_sound
    }

    pub fn program_counter(&self) -> u16 {
        self.cpu.state().pc
    }

    pub fn t_states(&self) -> u64 {
        self.t_states
    }

    pub fn ym_samples(&self) -> u64 {
        self.ym_samples
    }

    pub fn pcm_samples(&self) -> u64 {
        self.pcm_samples
    }

    pub fn fault(&self) -> Option<&str> {
        self.fault.as_deref()
    }

    /// Grants `t_states` and runs the Z80 until they are spent (an
    /// instruction's overrun is carried into the next grant). A fault stops
    /// the Z80 until reset.
    pub fn run(&mut self, t_states: u64) {
        self.credit = self.credit.saturating_add(t_states as i64);
        while self.credit > 0 && self.fault.is_none() {
            match self.step() {
                Ok(spent) => self.credit -= i64::from(spent),
                Err(error) => self.fault = Some(error),
            }
        }
        if self.fault.is_some() {
            self.credit = 0;
        }
    }

    /// Mono samples at [`SYSTEM16_AUDIO_SAMPLE_RATE`], oldest first; samples
    /// not yet produced hold silence.
    pub fn take_audio(&mut self, output: &mut [f32]) {
        let mut pcm = vec![0.0_f32; output.len()];
        self.ym_audio.write_samples(output, 0.0);
        self.pcm_audio.write_samples(&mut pcm, 0.0);
        for (sample, pcm) in output.iter_mut().zip(pcm) {
            *sample = (*sample + pcm).clamp(-1.0, 1.0);
        }
    }

    /// Starts (or stops) recording each chip's routed level at its native rate.
    pub fn set_chip_tap(&mut self, enabled: bool) {
        self.chip_tap = enabled.then(|| (Vec::new(), Vec::new()));
    }

    /// Takes the YM and PCM levels recorded since the last take, if tapping.
    /// Evidence tap: logs YM port writes and command reads with the Z80 T-state.
    pub fn set_port_log(&mut self, enabled: bool) {
        self.bus.port_log = enabled.then(Vec::new);
    }

    /// (T-state, port, value) entries since the last take, if logging.
    pub fn take_port_log(&mut self) -> Option<Vec<(u64, u8, u8)>> {
        self.bus.port_log.as_mut().map(std::mem::take)
    }

    pub fn take_chip_tap(&mut self) -> Option<(Vec<f32>, Vec<f32>)> {
        self.chip_tap
            .as_mut()
            .map(|(ym, pcm)| (std::mem::take(ym), std::mem::take(pcm)))
    }

    /// Rejects a loaded board whose resampler clocks or samples are invalid.
    pub(crate) fn validate_audio(&self, candidate: &Self) -> Result<(), String> {
        self.ym_audio.validate_state(&candidate.ym_audio)?;
        self.pcm_audio.validate_state(&candidate.pcm_audio)
    }

    fn step(&mut self) -> Result<u32, String> {
        let pbf = self.bus.pbf;
        if pbf && !self.nmi_line {
            self.cpu.request_non_maskable_interrupt();
        }
        self.nmi_line = pbf;
        self.cpu.state_mut().maskable_interrupt_pending = self.bus.irq_asserted();
        self.bus.log_clock = self.t_states;
        let step = self
            .cpu
            .step(&mut self.bus)
            .map_err(|error| format!("System18 Z80: {error}"))?;
        let spent = u32::from(step.t_states).max(1);
        self.t_states += u64::from(spent);
        self.ym_phase += spent;
        while self.ym_phase >= YM3438_CLOCKS_PER_SAMPLE {
            self.ym_phase -= YM3438_CLOCKS_PER_SAMPLE;
            let level = route_level(self.bus.generate_ym_sample(), YM_ROUTE_GAIN);
            if let Some((ym, _)) = self.chip_tap.as_mut() {
                ym.push(level);
            }
            self.ym_audio.advance(level, YM3438_CLOCKS_PER_SAMPLE);
            self.ym_samples += 1;
        }
        self.pcm_phase += spent * PCM_CLOCK_NUM;
        while self.pcm_phase >= RF5C68_CLOCK_DIVIDER * PCM_CLOCK_DEN {
            self.pcm_phase -= RF5C68_CLOCK_DIVIDER * PCM_CLOCK_DEN;
            let (left, right) = self.bus.pcm.tick();
            let level = route_level(left + right, PCM_ROUTE_GAIN);
            if let Some((_, pcm)) = self.chip_tap.as_mut() {
                pcm.push(level);
            }
            self.pcm_audio.advance(level, RF5C68_CLOCK_DIVIDER);
            self.pcm_samples += 1;
        }
        Ok(spent)
    }
}

#[cfg(test)]
#[path = "system18_sound_tests.rs"]
mod tests;
