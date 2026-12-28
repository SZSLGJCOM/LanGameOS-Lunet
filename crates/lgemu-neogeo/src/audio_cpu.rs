//! Generic MVS Z80 audio-program bus.
//!
//! The fixed program aperture follows the shared MVS system latch, selecting
//! the system SM1 firmware or the cartridge M program without copying either
//! image. Generic cartridge banking, RAM, the one-way main-to-audio command
//! latch, and YM2610 address/data write transactions are implemented. YM2610
//! status, synthesis and timer IRQs are supplied by the caller-clocked YM2610
//! HLE. Cartridge-specific M1 transforms remain unmodeled.

use std::fmt;
use std::sync::Arc;

use lgemu_z80::Z80Bus;

use crate::{
    NeoGeoMvsAudioProgramSource, NeoGeoMvsBoardWiring, NeoGeoMvsYm2610PortSnapshot,
    audio::{NeoGeoMvsYm2610Port, NeoGeoMvsYm2610PortState},
    sound_latch::{audio_nmi_enable_from_port, is_sound_command_port, is_sound_response_port},
};

pub const MVS_AUDIO_CPU_FIXED_PROGRAM_END_ADDRESS: u16 = 0x7fff;
pub const MVS_AUDIO_CPU_BANK_8000_START_ADDRESS: u16 = 0x8000;
pub const MVS_AUDIO_CPU_BANK_8000_END_ADDRESS: u16 = 0xbfff;
pub const MVS_AUDIO_CPU_BANK_C000_START_ADDRESS: u16 = 0xc000;
pub const MVS_AUDIO_CPU_BANK_C000_END_ADDRESS: u16 = 0xdfff;
pub const MVS_AUDIO_CPU_BANK_E000_START_ADDRESS: u16 = 0xe000;
pub const MVS_AUDIO_CPU_BANK_E000_END_ADDRESS: u16 = 0xefff;
pub const MVS_AUDIO_CPU_BANK_F000_START_ADDRESS: u16 = 0xf000;
pub const MVS_AUDIO_CPU_BANK_F000_END_ADDRESS: u16 = 0xf7ff;
pub const MVS_AUDIO_CPU_RAM_START_ADDRESS: u16 = 0xf800;
pub const MVS_AUDIO_CPU_RAM_END_ADDRESS: u16 = 0xffff;
pub const MVS_AUDIO_CPU_RAM_BYTES: usize = 0x0800;

/// NEO-ZMC power-on bank latches for the F000/E000/C000/8000 windows. They
/// map the first 64 KiB linearly, which drivers that never bank rely on.
const AUDIO_BANK_RESET: [u8; 4] = [0x1e, 0x0e, 0x06, 0x02];
const AUDIO_BANK_ADDRESS_MASK: usize = 0x3_ffff;

/// Failure while accessing the generic MVS Z80 audio-program bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsAudioCpuBusError {
    MissingAudioProgram,
    AudioBiosProgramUnmodeled {
        address: u16,
    },
    MediaInvariantUnavailable {
        reason: String,
    },
    AudioBiosReadOutOfBounds {
        address: u16,
        bios_offset: usize,
        bios_bytes: usize,
    },
    ProgramReadOutOfBounds {
        address: u16,
        program_offset: usize,
        program_bytes: usize,
    },
    ProgramWriteDenied {
        address: u16,
    },
    UnmappedMemoryRead {
        address: u16,
    },
    UnmappedMemoryWrite {
        address: u16,
    },
    UnmodeledPortRead {
        port: u16,
    },
    UnmodeledPortWrite {
        port: u16,
    },
    BankedProgramUnavailable {
        region: u8,
        program_bytes: usize,
    },
}

impl fmt::Display for NeoGeoMvsAudioCpuBusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAudioProgram => {
                formatter.write_str("MVS audio-CPU bus requires a non-empty audio-program image")
            }
            Self::AudioBiosProgramUnmodeled { address } => write!(
                formatter,
                "MVS audio BIOS/cartridge program selection is not modeled for read at {address:#06x}"
            ),
            Self::MediaInvariantUnavailable { reason } => {
                write!(
                    formatter,
                    "MVS executable-media invariant is unavailable: {reason}"
                )
            }
            Self::AudioBiosReadOutOfBounds {
                address,
                bios_offset,
                bios_bytes,
            } => write!(
                formatter,
                "MVS audio BIOS read at {address:#06x} resolves to firmware byte {bios_offset:#x}, outside its {bios_bytes:#x}-byte image"
            ),
            Self::ProgramReadOutOfBounds {
                address,
                program_offset,
                program_bytes,
            } => write!(
                formatter,
                "MVS audio-program read at {address:#06x} resolves to cartridge byte {program_offset:#x}, outside its {program_bytes:#x}-byte image"
            ),
            Self::ProgramWriteDenied { address } => write!(
                formatter,
                "MVS audio-program storage is read-only; rejected write at {address:#06x}"
            ),
            Self::UnmappedMemoryRead { address } => {
                write!(formatter, "unmodeled MVS Z80 memory read at {address:#06x}")
            }
            Self::UnmappedMemoryWrite { address } => {
                write!(
                    formatter,
                    "unmodeled MVS Z80 memory write at {address:#06x}"
                )
            }
            Self::UnmodeledPortRead { port } => {
                write!(
                    formatter,
                    "unmodeled MVS Z80 input port read at {port:#06x}"
                )
            }
            Self::UnmodeledPortWrite { port } => {
                write!(
                    formatter,
                    "unmodeled MVS Z80 output port write at {port:#06x}"
                )
            }
            Self::BankedProgramUnavailable {
                region,
                program_bytes,
            } => write!(
                formatter,
                "MVS Z80 bank region {region} needs a non-empty audio-program image, but it has only {program_bytes:#x} bytes"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsAudioCpuBusError {}

#[derive(Clone)]
enum AudioCpuMedia {
    Bound {
        wiring: NeoGeoMvsBoardWiring,
        // The bound media is immutable: its M1/BIOS apertures and ADPCM sample regions are
        // resolved once here instead of region-map lookups on every bus access and sound step.
        program: Arc<[u8]>,
        bios: Arc<[u8]>,
        adpcm_a: Option<Arc<[u8]>>,
        adpcm_b: Option<Arc<[u8]>>,
    },
    #[cfg(test)]
    Synthetic {
        audio_program: Box<[u8]>,
        cartridge_fixed_program: bool,
    },
}

/// Generic MVS Z80 program-window bus.
#[derive(Clone)]
pub struct NeoGeoMvsAudioCpuBus {
    media: AudioCpuMedia,
    ram: Box<[u8]>,
    bank_select: [u8; 4],
    ym2610_ports: NeoGeoMvsYm2610PortState,
    ym2610: crate::ym2610::Ym2610,
}

impl fmt::Debug for NeoGeoMvsAudioCpuBus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let media_kind = match &self.media {
            AudioCpuMedia::Bound { .. } => "bound",
            #[cfg(test)]
            AudioCpuMedia::Synthetic { .. } => "synthetic",
        };
        formatter
            .debug_struct("NeoGeoMvsAudioCpuBus")
            .field("media_kind", &media_kind)
            .field("program", &"<redacted>")
            .field("ram_bytes", &self.ram.len())
            .field("bank_select", &self.bank_select)
            .field("ym2610_ports", &self.ym2610_ports.snapshot())
            .finish()
    }
}

impl NeoGeoMvsAudioCpuBus {
    pub(crate) fn save_runtime(&self) -> AudioBusState {
        AudioBusState {
            ram: self.ram.clone(),
            banks: self.bank_select,
            ports: self.ym2610_ports.clone(),
            ym: self.ym2610.clone(),
        }
    }
    pub(crate) fn restore_runtime(&mut self, state: AudioBusState) -> Result<(), String> {
        let ports = state.ports.snapshot();
        if state.ram.len() != self.ram.len()
            || ports.selected_register > 511
            || ports
                .last_data_write
                .is_some_and(|write| write.register > 511)
            || !state.ym.valid_state()
        {
            return Err("Invalid NeoGeo audio bus state".to_owned());
        }
        self.ram = state.ram;
        self.bank_select = state.banks;
        self.ym2610_ports = state.ports;
        self.ym2610 = state.ym;
        Ok(())
    }
    pub(crate) fn rebind_wiring(&mut self, replacement: NeoGeoMvsBoardWiring) {
        match &mut self.media {
            AudioCpuMedia::Bound { wiring, .. } => *wiring = replacement,
            #[cfg(test)]
            AudioCpuMedia::Synthetic { .. } => {}
        }
    }
    pub(crate) fn from_board_wiring(
        wiring: &NeoGeoMvsBoardWiring,
    ) -> Result<Self, NeoGeoMvsAudioCpuBusError> {
        let media = wiring.media_handle();
        let program = media.audio_program_shared().map_err(|error| {
            NeoGeoMvsAudioCpuBusError::MediaInvariantUnavailable {
                reason: error.to_string(),
            }
        })?;
        let bios = media.audio_bios_shared().map_err(|error| {
            NeoGeoMvsAudioCpuBusError::MediaInvariantUnavailable {
                reason: error.to_string(),
            }
        })?;
        let adpcm_a = media.cartridge_region_shared(crate::NeoGeoMvsCartridgeRegion::AdpcmA);
        let adpcm_b = media.cartridge_region_shared(crate::NeoGeoMvsCartridgeRegion::AdpcmB);
        Ok(Self {
            media: AudioCpuMedia::Bound {
                wiring: wiring.clone(),
                program,
                bios,
                adpcm_a,
                adpcm_b,
            },
            ram: vec![0; MVS_AUDIO_CPU_RAM_BYTES].into_boxed_slice(),
            bank_select: AUDIO_BANK_RESET,
            ym2610_ports: NeoGeoMvsYm2610PortState::default(),
            ym2610: crate::ym2610::Ym2610::default(),
        })
    }

    #[cfg(test)]
    fn without_bios(audio_program: Vec<u8>) -> Result<Self, NeoGeoMvsAudioCpuBusError> {
        Self::synthetic(audio_program, false)
    }

    #[cfg(test)]
    fn synthetic_cartridge_program(
        audio_program: Vec<u8>,
    ) -> Result<Self, NeoGeoMvsAudioCpuBusError> {
        Self::synthetic(audio_program, true)
    }

    #[cfg(test)]
    fn synthetic(
        audio_program: Vec<u8>,
        cartridge_fixed_program: bool,
    ) -> Result<Self, NeoGeoMvsAudioCpuBusError> {
        if audio_program.is_empty() {
            return Err(NeoGeoMvsAudioCpuBusError::MissingAudioProgram);
        }
        Ok(Self {
            media: AudioCpuMedia::Synthetic {
                audio_program: audio_program.into_boxed_slice(),
                cartridge_fixed_program,
            },
            ram: vec![0; MVS_AUDIO_CPU_RAM_BYTES].into_boxed_slice(),
            bank_select: AUDIO_BANK_RESET,
            ym2610_ports: NeoGeoMvsYm2610PortState::default(),
            ym2610: crate::ym2610::Ym2610::default(),
        })
    }

    /// Returns only the bounded YM2610 write-port transaction state.
    ///
    /// The snapshot never represents synthesized sound, register effects,
    /// status reads, timers, or IRQ delivery.
    pub fn ym2610_port_snapshot(&self) -> NeoGeoMvsYm2610PortSnapshot {
        self.ym2610_ports.snapshot()
    }

    pub(crate) fn sound_irq(&self) -> bool {
        self.ym2610.irq()
    }

    pub(crate) fn advance_sound(&mut self, z80_cycles: u16) {
        let (a, b) = match &self.media {
            AudioCpuMedia::Bound {
                adpcm_a, adpcm_b, ..
            } => {
                let a = adpcm_a.as_deref().unwrap_or(&[]);
                (a, adpcm_b.as_deref().unwrap_or(a))
            }
            #[cfg(test)]
            AudioCpuMedia::Synthetic { .. } => (&[][..], &[][..]),
        };
        // MVS Z80 is 4 MHz and the YM2610 is 8 MHz.
        self.ym2610.advance(u32::from(z80_cycles) * 2, a, b);
    }

    #[cfg(test)]
    pub(crate) fn debug_ym2610_registers(&self) -> &[u8; 512] {
        self.ym2610.debug_registers()
    }

    /// Board soft reset: the YM2610 returns to its power-on state.
    pub(crate) fn reset_sound_chip(&mut self) {
        self.ym2610 = crate::ym2610::Ym2610::default();
    }

    pub fn drain_audio_samples(&mut self) -> Vec<f32> {
        self.ym2610.drain()
    }

    fn read_memory(&self, address: u16) -> Result<u8, NeoGeoMvsAudioCpuBusError> {
        if address <= MVS_AUDIO_CPU_FIXED_PROGRAM_END_ADDRESS {
            return match self.fixed_program_source()? {
                NeoGeoMvsAudioProgramSource::SystemFirmware => {
                    self.audio_bios_byte(address, address as usize)
                }
                NeoGeoMvsAudioProgramSource::Cartridge => {
                    self.program_byte(address, address as usize)
                }
            };
        }
        if let Some((region, window_start)) = bank_window(address) {
            let source_offset = self
                .bank_base(region)?
                .checked_add((address - window_start) as usize)
                .ok_or(NeoGeoMvsAudioCpuBusError::ProgramReadOutOfBounds {
                    address,
                    program_offset: usize::MAX,
                    program_bytes: self.audio_program()?.len(),
                })?;
            return self.program_byte(address, source_offset);
        }
        if (MVS_AUDIO_CPU_RAM_START_ADDRESS..=MVS_AUDIO_CPU_RAM_END_ADDRESS).contains(&address) {
            return Ok(self.ram[(address - MVS_AUDIO_CPU_RAM_START_ADDRESS) as usize]);
        }
        Err(NeoGeoMvsAudioCpuBusError::UnmappedMemoryRead { address })
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), NeoGeoMvsAudioCpuBusError> {
        if (MVS_AUDIO_CPU_RAM_START_ADDRESS..=MVS_AUDIO_CPU_RAM_END_ADDRESS).contains(&address) {
            self.ram[(address - MVS_AUDIO_CPU_RAM_START_ADDRESS) as usize] = value;
            return Ok(());
        }
        if address <= MVS_AUDIO_CPU_FIXED_PROGRAM_END_ADDRESS || bank_window(address).is_some() {
            // The M1 ROM ignores the write strobe.
            return Ok(());
        }
        Err(NeoGeoMvsAudioCpuBusError::UnmappedMemoryWrite { address })
    }

    fn input_port(&mut self, port: u16) -> Result<u8, NeoGeoMvsAudioCpuBusError> {
        if is_sound_command_port(port) {
            return self.read_sound_command(port);
        }
        if NeoGeoMvsYm2610Port::from_z80_port(port).is_some() {
            return Ok(self.ym2610.read(port as u8));
        }
        let Some(region) = bank_select_region(port) else {
            // Undecoded I/O reads float high.
            return Ok(0xff);
        };
        self.bank_select[region] = (port >> 8) as u8;
        Ok(0)
    }

    fn output_port(&mut self, port: u16, value: u8) -> Result<(), NeoGeoMvsAudioCpuBusError> {
        if is_sound_command_port(port) {
            return self.acknowledge_sound_command(port);
        }
        if is_sound_response_port(port) {
            return self.write_sound_response(port, value);
        }
        if let Some(ym2610_port) = NeoGeoMvsYm2610Port::from_z80_port(port) {
            self.ym2610_ports.write(ym2610_port, value);
            self.ym2610.write(port as u8, value);
            return Ok(());
        }
        if let Some(enabled) = audio_nmi_enable_from_port(port) {
            return self.set_audio_nmi_enabled(port, enabled);
        }
        // Undecoded I/O writes have no consumer on the MVS board.
        Ok(())
    }

    fn read_sound_command(&self, _port: u16) -> Result<u8, NeoGeoMvsAudioCpuBusError> {
        match &self.media {
            // The latch acknowledges on read (MAME `set_separate_acknowledge(false)`):
            // the read drops the pending flag and therefore the NMI line.
            AudioCpuMedia::Bound { wiring, .. } => {
                let value = wiring.read_audio_command();
                wiring.acknowledge_audio_command();
                Ok(value)
            }
            #[cfg(test)]
            AudioCpuMedia::Synthetic { .. } => {
                Err(NeoGeoMvsAudioCpuBusError::UnmodeledPortRead { port: _port })
            }
        }
    }

    fn acknowledge_sound_command(&self, _port: u16) -> Result<(), NeoGeoMvsAudioCpuBusError> {
        match &self.media {
            // OUT (0x00) clears the latched byte; pending is unaffected.
            AudioCpuMedia::Bound { wiring, .. } => {
                wiring.clear_audio_command();
                Ok(())
            }
            #[cfg(test)]
            AudioCpuMedia::Synthetic { .. } => {
                Err(NeoGeoMvsAudioCpuBusError::UnmodeledPortWrite { port: _port })
            }
        }
    }

    fn set_audio_nmi_enabled(
        &self,
        _port: u16,
        enabled: bool,
    ) -> Result<(), NeoGeoMvsAudioCpuBusError> {
        match &self.media {
            AudioCpuMedia::Bound { wiring, .. } => {
                wiring.set_audio_nmi_enabled(enabled);
                Ok(())
            }
            #[cfg(test)]
            AudioCpuMedia::Synthetic { .. } => {
                Err(NeoGeoMvsAudioCpuBusError::UnmodeledPortWrite { port: _port })
            }
        }
    }

    fn write_sound_response(&self, _port: u16, value: u8) -> Result<(), NeoGeoMvsAudioCpuBusError> {
        match &self.media {
            AudioCpuMedia::Bound { wiring, .. } => {
                wiring.write_audio_response(value);
                Ok(())
            }
            #[cfg(test)]
            AudioCpuMedia::Synthetic { .. } => {
                Err(NeoGeoMvsAudioCpuBusError::UnmodeledPortWrite { port: _port })
            }
        }
    }

    fn fixed_program_source(
        &self,
    ) -> Result<NeoGeoMvsAudioProgramSource, NeoGeoMvsAudioCpuBusError> {
        match &self.media {
            AudioCpuMedia::Bound { wiring, .. } => Ok(wiring.audio_program_source()),
            #[cfg(test)]
            AudioCpuMedia::Synthetic {
                cartridge_fixed_program,
                ..
            } => {
                if *cartridge_fixed_program {
                    Ok(NeoGeoMvsAudioProgramSource::Cartridge)
                } else {
                    Err(NeoGeoMvsAudioCpuBusError::AudioBiosProgramUnmodeled { address: 0 })
                }
            }
        }
    }

    fn bank_base(&self, region: usize) -> Result<usize, NeoGeoMvsAudioCpuBusError> {
        let program_bytes = self.audio_program()?.len();
        // Bank offsets index the M1 image itself (`(bank << (11 + region)) &
        // (len - 1)`), matching the cartridge's address decoding.
        let Some(mask_seed) = program_bytes.checked_sub(1) else {
            return Err(NeoGeoMvsAudioCpuBusError::BankedProgramUnavailable {
                region: region as u8,
                program_bytes,
            });
        };
        let address_mask = mask_seed & AUDIO_BANK_ADDRESS_MASK;
        let bank_offset = (usize::from(self.bank_select[region]) << (11 + region)) & address_mask;
        Ok(bank_offset)
    }

    fn audio_program(&self) -> Result<&[u8], NeoGeoMvsAudioCpuBusError> {
        match &self.media {
            AudioCpuMedia::Bound { program, .. } => Ok(program),
            #[cfg(test)]
            AudioCpuMedia::Synthetic { audio_program, .. } => Ok(audio_program),
        }
    }

    fn audio_bios(&self) -> Result<&[u8], NeoGeoMvsAudioCpuBusError> {
        match &self.media {
            AudioCpuMedia::Bound { bios, .. } => Ok(bios),
            #[cfg(test)]
            AudioCpuMedia::Synthetic { .. } => {
                Err(NeoGeoMvsAudioCpuBusError::AudioBiosProgramUnmodeled { address: 0 })
            }
        }
    }

    fn program_byte(
        &self,
        address: u16,
        program_offset: usize,
    ) -> Result<u8, NeoGeoMvsAudioCpuBusError> {
        let program = self.audio_program()?;
        program.get(program_offset).copied().ok_or(
            NeoGeoMvsAudioCpuBusError::ProgramReadOutOfBounds {
                address,
                program_offset,
                program_bytes: program.len(),
            },
        )
    }

    fn audio_bios_byte(
        &self,
        address: u16,
        bios_offset: usize,
    ) -> Result<u8, NeoGeoMvsAudioCpuBusError> {
        let bios = self.audio_bios()?;
        bios.get(bios_offset)
            .copied()
            .ok_or(NeoGeoMvsAudioCpuBusError::AudioBiosReadOutOfBounds {
                address,
                bios_offset,
                bios_bytes: bios.len(),
            })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct AudioBusState {
    #[serde(deserialize_with = "langameos_codec::serde_bounded::boxed::<_, _, 2048>")]
    ram: Box<[u8]>,
    banks: [u8; 4],
    ports: NeoGeoMvsYm2610PortState,
    ym: crate::ym2610::Ym2610,
}

impl Z80Bus for NeoGeoMvsAudioCpuBus {
    type Error = NeoGeoMvsAudioCpuBusError;

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        Self::read_memory(self, address)
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        Self::write_memory(self, address, value)
    }

    fn input_port(&mut self, port: u16) -> Result<u8, Self::Error> {
        Self::input_port(self, port)
    }

    fn output_port(&mut self, port: u16, value: u8) -> Result<(), Self::Error> {
        Self::output_port(self, port, value)
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        Ok(0xff)
    }
}

fn bank_window(address: u16) -> Option<(usize, u16)> {
    match address {
        MVS_AUDIO_CPU_BANK_8000_START_ADDRESS..=MVS_AUDIO_CPU_BANK_8000_END_ADDRESS => {
            Some((3, MVS_AUDIO_CPU_BANK_8000_START_ADDRESS))
        }
        MVS_AUDIO_CPU_BANK_C000_START_ADDRESS..=MVS_AUDIO_CPU_BANK_C000_END_ADDRESS => {
            Some((2, MVS_AUDIO_CPU_BANK_C000_START_ADDRESS))
        }
        MVS_AUDIO_CPU_BANK_E000_START_ADDRESS..=MVS_AUDIO_CPU_BANK_E000_END_ADDRESS => {
            Some((1, MVS_AUDIO_CPU_BANK_E000_START_ADDRESS))
        }
        MVS_AUDIO_CPU_BANK_F000_START_ADDRESS..=MVS_AUDIO_CPU_BANK_F000_END_ADDRESS => {
            Some((0, MVS_AUDIO_CPU_BANK_F000_START_ADDRESS))
        }
        _ => None,
    }
}

fn bank_select_region(port: u16) -> Option<usize> {
    match port & 0x000f {
        0x0008..=0x000b => Some((port & 0x0003) as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use lgemu_m68k::M68kBus;
    use lgemu_z80::{Z80Bus, Z80Cpu, Z80Prefix, Z80StepKind};

    use super::{
        MVS_AUDIO_CPU_BANK_8000_START_ADDRESS, MVS_AUDIO_CPU_RAM_START_ADDRESS,
        NeoGeoMvsAudioCpuBus,
    };
    use crate::{
        MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES,
        MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS, NeoGeoMvsBoardWiring, NeoGeoMvsExecutableMedia,
        NeoGeoMvsYm2610DataWrite,
    };

    #[test]
    fn synthetic_cartridge_program_starts_the_shared_z80_core() {
        let mut program = vec![0; 0x1_4000];
        program[0] = 0x00;
        let mut bus = NeoGeoMvsAudioCpuBus::synthetic_cartridge_program(program).unwrap();
        let mut cpu = Z80Cpu::new();

        let step = cpu.step(&mut bus).unwrap();

        assert_eq!(step.t_states, 4);
        assert_eq!(
            step.kind,
            Z80StepKind::Instruction {
                prefix: Z80Prefix::None,
                opcode: 0x00
            }
        );
        assert_eq!(cpu.state().pc, 1);
    }

    #[test]
    fn bank_select_port_updates_the_matching_rom_window_and_ram_is_writable() {
        let mut program = vec![0; 0x2_0000];
        program[0x8000] = 0x11;
        program[0x1_4000] = 0x22;
        program[0xf000] = 0x33;
        program[0x1_f800] = 0x44;
        let mut bus = NeoGeoMvsAudioCpuBus::without_bios(program).unwrap();

        // Power-on latches map the first 64 KiB linearly.
        assert_eq!(
            Z80Bus::read_memory(&mut bus, MVS_AUDIO_CPU_BANK_8000_START_ADDRESS).unwrap(),
            0x11
        );
        assert_eq!(
            Z80Bus::read_memory(&mut bus, super::MVS_AUDIO_CPU_BANK_F000_START_ADDRESS).unwrap(),
            0x33
        );
        assert_eq!(Z80Bus::input_port(&mut bus, 0x050b).unwrap(), 0);
        assert_eq!(
            Z80Bus::read_memory(&mut bus, MVS_AUDIO_CPU_BANK_8000_START_ADDRESS).unwrap(),
            0x22
        );
        // 2 KiB F000 window: bank 0x3f lands on 0x1f800.
        assert_eq!(Z80Bus::input_port(&mut bus, 0x3f08).unwrap(), 0);
        assert_eq!(
            Z80Bus::read_memory(&mut bus, super::MVS_AUDIO_CPU_BANK_F000_START_ADDRESS).unwrap(),
            0x44
        );
        Z80Bus::write_memory(&mut bus, MVS_AUDIO_CPU_RAM_START_ADDRESS, 0xa5).unwrap();
        assert_eq!(
            Z80Bus::read_memory(&mut bus, MVS_AUDIO_CPU_RAM_START_ADDRESS).unwrap(),
            0xa5
        );
    }

    #[test]
    fn shared_system_latch_selects_audio_firmware_or_cartridge_without_copying() {
        let mut main_program = vec![0; 0x10_0000];
        let mut audio_program = vec![0; 0x01_0000];
        audio_program[0] = 0x11;
        let mut audio_bios = vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES];
        audio_bios[0] = 0x22;
        main_program[0] = 0;
        let media = NeoGeoMvsExecutableMedia::synthetic(
            main_program,
            audio_program,
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            audio_bios,
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        let mut main_bus = wiring.main_cpu_bus().unwrap();
        let mut audio_bus = wiring.audio_cpu_bus().unwrap();

        assert_eq!(Z80Bus::read_memory(&mut audio_bus, 0).unwrap(), 0x11);
        M68kBus::write16(
            &mut main_bus,
            MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 10,
            0,
        )
        .unwrap();
        assert_eq!(Z80Bus::read_memory(&mut audio_bus, 0).unwrap(), 0x22);
        M68kBus::write16(
            &mut main_bus,
            MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x1a,
            1,
        )
        .unwrap();
        assert_eq!(Z80Bus::read_memory(&mut audio_bus, 0).unwrap(), 0x11);
    }

    #[test]
    fn shared_sound_command_is_observable_acknowledged_and_nmi_gated_without_delivery() {
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            vec![0; 0x01_0000],
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        let mut main_bus = wiring.main_cpu_bus().unwrap();
        let mut audio_bus = wiring.audio_cpu_bus().unwrap();

        M68kBus::write16(
            &mut main_bus,
            crate::MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS,
            0xa57e,
        )
        .unwrap();
        assert!(wiring.sound_command_snapshot().pending);
        assert_eq!(Z80Bus::input_port(&mut audio_bus, 0x6b00).unwrap(), 0xa5);
        assert!(!wiring.sound_command_snapshot().pending);

        Z80Bus::output_port(&mut audio_bus, 0x9d08, 0).unwrap();
        assert!(wiring.sound_command_snapshot().audio_nmi_enabled);
        Z80Bus::output_port(&mut audio_bus, 0x0018, 0).unwrap();
        assert!(!wiring.sound_command_snapshot().audio_nmi_enabled);
        Z80Bus::output_port(&mut audio_bus, 0xab00, 0).unwrap();
        assert!(!wiring.sound_command_snapshot().pending);
        assert_eq!(wiring.sound_command_snapshot().value, 0x00);

        Z80Bus::output_port(&mut audio_bus, 0x4d0c, 0x3e).unwrap();
        assert_eq!(wiring.sound_response_snapshot().value, 0x3e);
    }

    #[test]
    fn ym2610_write_window_tracks_transactions_and_returns_busy_status() {
        let mut bus = NeoGeoMvsAudioCpuBus::synthetic_cartridge_program(vec![0; 0x1_4000]).unwrap();

        Z80Bus::output_port(&mut bus, 0x8d04, 0x2d).unwrap();
        Z80Bus::output_port(&mut bus, 0x4b05, 0xaa).unwrap();
        assert_eq!(
            bus.ym2610_port_snapshot().last_data_write,
            Some(NeoGeoMvsYm2610DataWrite {
                register: 0x002d,
                value: 0xaa,
            })
        );

        Z80Bus::output_port(&mut bus, 0x1006, 0x3a).unwrap();
        Z80Bus::output_port(&mut bus, 0x2007, 0x66).unwrap();
        assert_eq!(bus.ym2610_port_snapshot().selected_register, 0x013a);
        assert_eq!(
            bus.ym2610_port_snapshot().last_data_write,
            Some(NeoGeoMvsYm2610DataWrite {
                register: 0x013a,
                value: 0x66,
            })
        );
        assert_eq!(Z80Bus::input_port(&mut bus, 0x7c04).unwrap(), 0x80);
        bus.advance_sound(96);
        assert_eq!(Z80Bus::input_port(&mut bus, 0x7c04).unwrap(), 0);
    }

    #[test]
    fn bios_program_reads_and_other_ports_remain_unmodeled_without_bound_media() {
        let mut bus = NeoGeoMvsAudioCpuBus::without_bios(vec![0; 0x1_4000]).unwrap();

        assert!(
            Z80Bus::read_memory(&mut bus, 0)
                .unwrap_err()
                .to_string()
                .contains("BIOS/cartridge")
        );
        // ROM chip selects ignore writes instead of halting the sound driver.
        Z80Bus::write_memory(&mut bus, MVS_AUDIO_CPU_BANK_8000_START_ADDRESS, 0).unwrap();
        assert_eq!(Z80Bus::input_port(&mut bus, 0x0033).unwrap(), 0xff);
        Z80Bus::output_port(&mut bus, 0x00c0, 0x12).unwrap();
        assert_eq!(Z80Bus::input_port(&mut bus, 0x0004).unwrap(), 0);
        assert!(
            Z80Bus::output_port(&mut bus, 0x000c, 0)
                .unwrap_err()
                .to_string()
                .contains("unmodeled")
        );
    }
}
