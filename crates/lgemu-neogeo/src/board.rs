//! Generic MVS motherboard wiring shared by the main and audio CPU buses.
//!
//! This owns only the generic system-latch state that crosses the CPU
//! boundary. It is not a scheduler, renderer, input device, or product
//! machine. Every caller still has to advance its CPUs explicitly.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use crate::{
    NeoGeoMvsAudioCpuBus, NeoGeoMvsAudioCpuBusError, NeoGeoMvsExecutableMedia, NeoGeoMvsInputPort,
    NeoGeoMvsInputSnapshot, NeoGeoMvsMainCpuBus, NeoGeoMvsMainCpuBusError,
    NeoGeoMvsSoundCommandSnapshot, NeoGeoMvsSoundResponseSnapshot,
    input::NeoGeoMvsInputPorts,
    sound_latch::{NeoGeoMvsSoundCommandLatch, NeoGeoMvsSoundResponseLatch},
};

pub const MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS: u32 = 0x003a_0000;
pub const MVS_MAIN_CPU_SYSTEM_CONTROL_END_ADDRESS: u32 = 0x003b_ffff;

/// Source selected for the MC68000 vector aperture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeoGeoMvsVectorSource {
    SystemFirmware,
    Cartridge,
}

/// Source selected for the Z80's fixed `0x0000..=0x7fff` program window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeoGeoMvsAudioProgramSource {
    SystemFirmware,
    Cartridge,
}

/// Source selected for the standard fixed-layer graphics window.
///
/// The MVS system latch shares this selection with the Z80 fixed program
/// window. The enum keeps the video-facing contract explicit instead of
/// leaking the audio-oriented name into a future renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeoGeoMvsFixedLayerSource {
    SystemFirmware,
    Cartridge,
}

/// Immutable view of generic MVS system-latch state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeoGeoMvsSystemControlSnapshot {
    pub vector_source: NeoGeoMvsVectorSource,
    pub audio_program_source: NeoGeoMvsAudioProgramSource,
    pub fixed_layer_source: NeoGeoMvsFixedLayerSource,
    pub screen_shadow_enabled: bool,
    pub save_ram_write_enabled: bool,
    pub palette_bank: u8,
    pub memory_card_latch_levels: [bool; 3],
}

/// Shared immutable media and lock-free generic system controls used by MVS
/// CPU bus adapters. Cloning this value shares media bytes and latch state; it
/// never duplicates a cartridge image or locks the Z80 instruction-fetch path.
#[derive(Clone)]
pub struct NeoGeoMvsBoardWiring {
    media: Arc<NeoGeoMvsExecutableMedia>,
    control: Arc<NeoGeoMvsSystemControl>,
    sound_command: Arc<NeoGeoMvsSoundCommandLatch>,
    sound_response: Arc<NeoGeoMvsSoundResponseLatch>,
    inputs: Arc<NeoGeoMvsInputPorts>,
}

impl fmt::Debug for NeoGeoMvsBoardWiring {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NeoGeoMvsBoardWiring")
            .field("media", &"<redacted>")
            .field("control", &self.system_control_snapshot())
            .field("sound_command", &self.sound_command_snapshot())
            .field("sound_response", &self.sound_response_snapshot())
            .field("inputs", &self.input_snapshot())
            .finish()
    }
}

impl NeoGeoMvsBoardWiring {
    pub(crate) fn runtime_latches(&self) -> [u16; 8] {
        let input = self.inputs.snapshot();
        [
            self.control.state.load(Ordering::Acquire),
            self.sound_command.raw(),
            u16::from(self.sound_response.read()),
            input.player_one,
            input.player_two,
            input.test,
            input.audio_coin,
            input.system,
        ]
    }
    pub(crate) fn restore_runtime_latches(&self, state: [u16; 8]) -> Result<(), String> {
        if state[0] > 0x1ff || state[1] > 0x3ff || state[2] > 255 {
            return Err("Invalid NeoGeo board latch state".to_owned());
        }
        self.control.state.store(state[0], Ordering::Release);
        self.sound_command.restore_raw(state[1]);
        self.sound_response.write(state[2] as u8);
        self.inputs.write_snapshot(NeoGeoMvsInputSnapshot {
            player_one: state[3],
            player_two: state[4],
            test: state[5],
            audio_coin: state[6],
            system: state[7],
        });
        Ok(())
    }
    /// Copies mutable latches for an isolated machine branch. Ordinary wiring
    /// Clone remains a live handle for buses of the same machine.
    pub(crate) fn fork(&self) -> Self {
        let response = NeoGeoMvsSoundResponseLatch::default();
        response.write(self.sound_response.read());
        let inputs = NeoGeoMvsInputPorts::default();
        inputs.write_snapshot(self.inputs.snapshot());
        Self {
            media: Arc::clone(&self.media),
            control: Arc::new(NeoGeoMvsSystemControl {
                state: AtomicU16::new(self.control.state.load(Ordering::Acquire)),
            }),
            sound_command: Arc::new(self.sound_command.fork()),
            sound_response: Arc::new(response),
            inputs: Arc::new(inputs),
        }
    }
    pub fn new(media: NeoGeoMvsExecutableMedia) -> Self {
        Self {
            media: Arc::new(media),
            control: Arc::new(NeoGeoMvsSystemControl::default()),
            sound_command: Arc::new(NeoGeoMvsSoundCommandLatch::default()),
            sound_response: Arc::new(NeoGeoMvsSoundResponseLatch::default()),
            inputs: Arc::new(NeoGeoMvsInputPorts::default()),
        }
    }

    pub fn media(&self) -> &NeoGeoMvsExecutableMedia {
        &self.media
    }

    pub fn system_control_snapshot(&self) -> NeoGeoMvsSystemControlSnapshot {
        self.control.snapshot()
    }

    pub fn sound_command_snapshot(&self) -> NeoGeoMvsSoundCommandSnapshot {
        self.sound_command.snapshot()
    }

    pub fn sound_response_snapshot(&self) -> NeoGeoMvsSoundResponseSnapshot {
        self.sound_response.snapshot()
    }

    /// Returns the caller-owned raw MVS input words observed by the generic
    /// main-CPU input apertures.
    pub fn input_snapshot(&self) -> NeoGeoMvsInputSnapshot {
        self.inputs.snapshot()
    }

    /// Replaces all raw MVS input words without assigning player/button
    /// semantics or binding an external input source.
    pub fn set_input_snapshot(&self, snapshot: NeoGeoMvsInputSnapshot) {
        self.inputs.write_snapshot(snapshot);
    }

    /// Replaces one raw MVS input word.
    pub fn set_input_word(&self, port: NeoGeoMvsInputPort, value: u16) {
        self.inputs.write_word(port, value);
    }

    /// Creates a generic main-CPU bus using the same immutable media and
    /// control latches as any audio bus created from this wiring.
    pub fn main_cpu_bus(&self) -> Result<NeoGeoMvsMainCpuBus, NeoGeoMvsMainCpuBusError> {
        NeoGeoMvsMainCpuBus::from_board_wiring(self)
    }

    /// Creates a generic audio-CPU bus using the same immutable media and
    /// control latches as any main bus created from this wiring.
    pub fn audio_cpu_bus(&self) -> Result<NeoGeoMvsAudioCpuBus, NeoGeoMvsAudioCpuBusError> {
        NeoGeoMvsAudioCpuBus::from_board_wiring(self)
    }

    pub(crate) fn media_handle(&self) -> Arc<NeoGeoMvsExecutableMedia> {
        Arc::clone(&self.media)
    }

    pub(crate) fn vector_source(&self) -> NeoGeoMvsVectorSource {
        self.system_control_snapshot().vector_source
    }

    pub(crate) fn audio_program_source(&self) -> NeoGeoMvsAudioProgramSource {
        self.system_control_snapshot().audio_program_source
    }

    /// The HC259 system latch is addressed, not data driven: A1-A3 select
    /// the output and A4 is the level written (e.g. `REG_SWPBIOS` 0x3a0003
    /// clears Q1, `REG_SWPROM` 0x3a0013 sets it). The data bus is ignored.
    pub(crate) fn write_system_control_word(
        &self,
        address: u32,
        _value: u16,
    ) -> Result<(), NeoGeoMvsBoardWiringError> {
        let latch = system_latch_index_for_word_address(address)
            .ok_or(NeoGeoMvsBoardWiringError::SystemControlAddressUnmapped { address })?;
        let level = (address - MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS) & 0x10 != 0;
        self.control.write_latch(latch, level);
        #[cfg(test)]
        debug_event(format!("latch {address:06x}"));
        Ok(())
    }

    pub(crate) fn write_system_control_low_byte(
        &self,
        address: u32,
        value: u8,
    ) -> Result<(), NeoGeoMvsBoardWiringError> {
        if address & 1 == 0 {
            return Err(NeoGeoMvsBoardWiringError::SystemControlRequiresLowByte { address });
        }
        self.write_system_control_word(address - 1, u16::from(value))
    }

    pub(crate) fn publish_audio_command(&self, value: u8) {
        #[cfg(test)]
        debug_event(format!("cmd {value:02x}"));
        self.sound_command.publish(value);
    }

    pub(crate) fn read_audio_command(&self) -> u8 {
        self.sound_command.read()
    }

    pub(crate) fn acknowledge_audio_command(&self) {
        self.sound_command.acknowledge();
    }

    /// Board soft reset (watchdog): the HC259 clears every latch, selecting
    /// BIOS vectors and BIOS audio/fixed media, and both sound latches clear.
    pub(crate) fn soft_reset_latches(&self) {
        self.control.state.store(0, Ordering::Release);
        self.sound_command.restore_raw(0);
        self.sound_response.write(0);
    }

    /// Real-board power-on: the LS259 clears, so Q5 selects the SM1 system
    /// driver and SFIX until the BIOS writes REG_CRTFIX (MAME
    /// `device_reset` -> `clear_outputs(0)` fires the Q5 callback). Product
    /// boots call this before reset; booting the cartridge M1 instead left
    /// SM1 uninitialised after the BIOS's REG_BRDFIX write, and ADK carts
    /// (crsword, wh1, ninjamas, ...) stopped at "Z80 ERROR".
    pub fn apply_power_on_latch_reset(&self) {
        self.control.state.store(0, Ordering::Release);
    }

    pub(crate) fn clear_audio_command(&self) {
        self.sound_command.clear_value();
    }

    pub(crate) fn set_audio_nmi_enabled(&self, enabled: bool) {
        self.sound_command.set_audio_nmi_enabled(enabled);
    }

    pub(crate) fn write_audio_response(&self, value: u8) {
        #[cfg(test)]
        debug_event(format!("reply {value:02x}"));
        self.sound_response.write(value);
    }

    pub(crate) fn read_audio_response(&self) -> u8 {
        self.sound_response.read()
    }

    pub(crate) fn input_word(&self, port: NeoGeoMvsInputPort) -> u16 {
        self.inputs.word(port)
    }
}

/// Failure while validating a generic board-control transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsBoardWiringError {
    SystemControlAddressUnmapped { address: u32 },
    SystemControlRequiresLowByte { address: u32 },
}

impl fmt::Display for NeoGeoMvsBoardWiringError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SystemControlAddressUnmapped { address } => write!(
                formatter,
                "MVS system-control write at {address:#010x} is outside the generic latch aperture"
            ),
            Self::SystemControlRequiresLowByte { address } => write!(
                formatter,
                "MVS system-control byte write at {address:#010x} must target the low data lane"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsBoardWiringError {}

struct NeoGeoMvsSystemControl {
    state: AtomicU16,
}

impl Default for NeoGeoMvsSystemControl {
    fn default() -> Self {
        Self {
            // Bit 8 records the shared audio/fixed-layer initial cartridge
            // source; lower bits retain the eight observable HC259 latch
            // levels.
            state: AtomicU16::new(1 << 8),
        }
    }
}

impl NeoGeoMvsSystemControl {
    fn write_latch(&self, latch: usize, level: bool) {
        let latch_mask = 1_u16 << latch;
        let audio_fixed_source_mask = 1_u16 << 8;
        let _ = self
            .state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                let mut next = if level {
                    state | latch_mask
                } else {
                    state & !latch_mask
                };
                if latch == 5 {
                    next = if level {
                        next | audio_fixed_source_mask
                    } else {
                        next & !audio_fixed_source_mask
                    };
                }
                Some(next)
            });
    }

    fn snapshot(&self) -> NeoGeoMvsSystemControlSnapshot {
        let state = self.state.load(Ordering::Acquire);
        let latch_levels = state as u8;
        let audio_fixed_source_is_cartridge = state & (1 << 8) != 0;
        NeoGeoMvsSystemControlSnapshot {
            vector_source: if latch_levels & (1 << 1) != 0 {
                NeoGeoMvsVectorSource::Cartridge
            } else {
                NeoGeoMvsVectorSource::SystemFirmware
            },
            audio_program_source: if audio_fixed_source_is_cartridge {
                NeoGeoMvsAudioProgramSource::Cartridge
            } else {
                NeoGeoMvsAudioProgramSource::SystemFirmware
            },
            fixed_layer_source: if audio_fixed_source_is_cartridge {
                NeoGeoMvsFixedLayerSource::Cartridge
            } else {
                NeoGeoMvsFixedLayerSource::SystemFirmware
            },
            screen_shadow_enabled: latch_levels & (1 << 0) != 0,
            save_ram_write_enabled: latch_levels & (1 << 6) != 0,
            palette_bank: u8::from(latch_levels & (1 << 7) != 0),
            memory_card_latch_levels: [
                latch_levels & (1 << 2) != 0,
                latch_levels & (1 << 3) != 0,
                latch_levels & (1 << 4) != 0,
            ],
        }
    }
}

pub(crate) fn is_system_control_word_address(address: u32) -> bool {
    address & 1 == 0
        && (MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS..=MVS_MAIN_CPU_SYSTEM_CONTROL_END_ADDRESS)
            .contains(&address)
}

fn system_latch_index_for_word_address(address: u32) -> Option<usize> {
    if !is_system_control_word_address(address) {
        return None;
    }
    Some((((address - MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS) >> 1) & 0x7) as usize)
}

#[cfg(test)]
mod tests {
    use super::{
        MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS, NeoGeoMvsAudioProgramSource,
        NeoGeoMvsFixedLayerSource, NeoGeoMvsSystemControl, NeoGeoMvsVectorSource,
        system_latch_index_for_word_address,
    };

    #[test]
    fn latch_addresses_repeat_every_eight_words_and_project_board_sources() {
        assert_eq!(
            system_latch_index_for_word_address(MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 2),
            Some(1)
        );
        assert_eq!(
            system_latch_index_for_word_address(MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x12),
            Some(1)
        );

        let control = NeoGeoMvsSystemControl::default();
        assert_eq!(
            control.snapshot().vector_source,
            NeoGeoMvsVectorSource::SystemFirmware
        );
        assert_eq!(
            control.snapshot().audio_program_source,
            NeoGeoMvsAudioProgramSource::Cartridge
        );
        assert_eq!(
            control.snapshot().fixed_layer_source,
            NeoGeoMvsFixedLayerSource::Cartridge
        );

        control.write_latch(1, true);
        control.write_latch(5, false);
        control.write_latch(6, true);
        assert_eq!(
            control.snapshot().vector_source,
            NeoGeoMvsVectorSource::Cartridge
        );
        assert_eq!(
            control.snapshot().audio_program_source,
            NeoGeoMvsAudioProgramSource::SystemFirmware
        );
        assert_eq!(
            control.snapshot().fixed_layer_source,
            NeoGeoMvsFixedLayerSource::SystemFirmware
        );
        assert!(control.snapshot().save_ram_write_enabled);
    }

    #[test]
    fn power_on_latch_reset_selects_system_audio_and_fixed_media() {
        let control = NeoGeoMvsSystemControl::default();
        control.write_latch(1, true);
        control.state.store(0, std::sync::atomic::Ordering::Release);
        let snapshot = control.snapshot();
        assert_eq!(
            snapshot.vector_source,
            NeoGeoMvsVectorSource::SystemFirmware
        );
        assert_eq!(
            snapshot.audio_program_source,
            NeoGeoMvsAudioProgramSource::SystemFirmware
        );
        assert_eq!(
            snapshot.fixed_layer_source,
            NeoGeoMvsFixedLayerSource::SystemFirmware
        );
        control.write_latch(5, true);
        assert_eq!(
            control.snapshot().audio_program_source,
            NeoGeoMvsAudioProgramSource::Cartridge
        );
    }
}

#[cfg(test)]
thread_local! {
    static DEBUG_EVENTS: std::cell::RefCell<Option<Vec<String>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test-only board event log (sound latch traffic and HC259 writes), enabled
/// per thread with [`debug_events_enable`].
#[cfg(test)]
fn debug_event(event: String) {
    DEBUG_EVENTS.with(|log| {
        if let Some(log) = log.borrow_mut().as_mut()
            && log.len() < 4096
        {
            log.push(event);
        }
    });
}

#[cfg(test)]
pub(crate) fn debug_events_enable() {
    DEBUG_EVENTS.with(|log| *log.borrow_mut() = Some(Vec::new()));
}

#[cfg(test)]
pub(crate) fn debug_events_take() -> Vec<String> {
    DEBUG_EVENTS.with(|log| {
        log.borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    })
}
