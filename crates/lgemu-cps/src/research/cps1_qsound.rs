//! CPS-1 QSound D-board Z80 front-end research probe.
//!
//! This is a bounded board-level probe for byte-verified QSound media. It
//! models the Kabuki fixed-ROM views, Z80-visible RAM and bank windows, the
//! 250 Hz interrupt source, and the three QSound command latches. The DL-1425
//! DSP path is optional: without caller-supplied firmware the front end acts as
//! a silent DSP that acknowledges every host transaction (ready stays high) but
//! produces no samples, so the Z80 program can finish its own start-up work
//! (Slam Masters' Q-RAM protection table depends on it); with firmware the same
//! latches drive the shared Capcom QSound HLE used by CPS-2 research. This
//! module still does not provide cabinet input product surfaces, EEPROM product
//! save, audible sinks, or a product launch route.
//!
//! Board observations used for this self-authored implementation are recorded
//! in `crates/lgemu-cps/REFERENCE.md`. In particular, the narrow reference
//! scope covers the CPS-1 QSound Z80 memory map and Kabuki's separately
//! decrypted opcode/data views; no MAME runtime or source is linked here.

use crate::eeprom::{Eeprom93C46, Eeprom93C46Organization, Eeprom93C46State};
#[cfg(test)]
use lgemu_cps2::Cps2QSoundDspFirmware;
use lgemu_cps2::{
    Cps2QSoundHle, Cps2QSoundHleState, Cps2QSoundMode, Cps2QSoundProgram, Cps2QSoundStereoSample,
};
use lgemu_z80::{Z80Bus, Z80Cpu, Z80StepKind};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use zeroize::{Zeroize, Zeroizing};

/// The exact Z80 clock fitted to the CPS-1 QSound D-board.
pub const CPS1_QSOUND_AUDIO_CPU_HZ: u64 = 8_000_000;
/// The board's measured periodic Z80 interrupt rate.
pub const CPS1_QSOUND_AUDIO_CPU_IRQ_HZ: u64 = 250;
/// CPS-1's fixed 8 MHz pixel timing yields this exact 8 MHz Z80 frame budget.
pub const CPS1_QSOUND_AUDIO_CPU_T_STATES_PER_FRAME: u32 = 134_144;
/// Defensive execution bound for one headless probe frame.
pub const CPS1_QSOUND_AUDIO_CPU_MAX_T_STATES_PER_FRAME: u32 = 140_000;
/// A 4 T-state NOP stream cannot reach this bound in a CPS-1 frame.
pub const CPS1_QSOUND_AUDIO_CPU_MAX_STEPS_PER_FRAME: u32 = 50_000;

const FIXED_ROM_BYTES: usize = 0x8000;
const BANKED_ROM_START: usize = 0x1_0000;
const BANKED_ROM_BYTES: usize = 0x4000;
const SHARED_RAM_BANK_BYTES: usize = 0x1000;
const MINIMUM_AUDIO_ROM_BYTES: usize = BANKED_ROM_START + BANKED_ROM_BYTES;

/// Size of the process-local encoded Kabuki key input. It is intentionally a
/// transport boundary only: neither the key type nor this module exposes the
/// key bytes after construction.
pub const CPS1_QSOUND_KABUKI_KEY_BYTES: usize = 11;

/// Re-export of the shared Capcom DL-1425 firmware validator used by the
/// optional CPS-1 QSound HLE path. Firmware is never embedded or discovered.
pub use lgemu_cps2::{
    CPS2_QSOUND_DSP_DUMP_BYTES, CPS2_QSOUND_DSP_REGION_BYTES, CPS2_QSOUND_DSP_WORDS,
    Cps2QSoundDspFirmware as Cps1QSoundDspFirmware,
    Cps2QSoundFirmwareError as Cps1QSoundFirmwareError,
};

/// Aggregate Q-RAM activity observed by the isolated QSound board runtime.
///
/// Counters deliberately retain no guest memory payload. They let the local
/// headless probe establish that the two CPUs are using the shared board RAM
/// without turning that RAM into an external inspection interface.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cps1QSoundSharedRamObservation {
    pub main_reads: u64,
    pub main_writes: u64,
    pub audio_reads: u64,
    pub audio_writes: u64,
}

/// Q-RAM bytes and activity counters. Each cell is an atomic so the runtime
/// stays `Send`; the board clocks its CPUs serially, so an access needs no
/// lock round trip. Acquire loads and release stores keep the per-byte
/// ordering a lock gave.
#[derive(Debug)]
struct Cps1QSoundSharedRamImage {
    banks: [Box<[AtomicU8]>; 2],
    main_reads: AtomicU64,
    main_writes: AtomicU64,
    audio_reads: AtomicU64,
    audio_writes: AtomicU64,
}

impl Cps1QSoundSharedRamImage {
    fn new(
        banks: &[[u8; SHARED_RAM_BANK_BYTES]; 2],
        observation: Cps1QSoundSharedRamObservation,
    ) -> Self {
        Self {
            banks: banks.map(|bank| bank.iter().map(|&byte| AtomicU8::new(byte)).collect()),
            main_reads: AtomicU64::new(observation.main_reads),
            main_writes: AtomicU64::new(observation.main_writes),
            audio_reads: AtomicU64::new(observation.audio_reads),
            audio_writes: AtomicU64::new(observation.audio_writes),
        }
    }

    fn observation(&self) -> Cps1QSoundSharedRamObservation {
        Cps1QSoundSharedRamObservation {
            main_reads: self.main_reads.load(Ordering::Acquire),
            main_writes: self.main_writes.load(Ordering::Acquire),
            audio_reads: self.audio_reads.load(Ordering::Acquire),
            audio_writes: self.audio_writes.load(Ordering::Acquire),
        }
    }

    fn bank_bytes(&self, bank: usize) -> [u8; SHARED_RAM_BANK_BYTES] {
        let mut bytes = [0; SHARED_RAM_BANK_BYTES];
        for (target, byte) in bytes.iter_mut().zip(self.banks[bank].iter()) {
            *target = byte.load(Ordering::Acquire);
        }
        bytes
    }

    fn read(&self, counter: &AtomicU64, bank: usize, offset: usize) -> u8 {
        count(counter);
        self.banks
            .get(bank)
            .and_then(|bytes| bytes.get(offset))
            .map_or(0xff, |byte| byte.load(Ordering::Acquire))
    }

    fn write(&self, counter: &AtomicU64, bank: usize, offset: usize, value: u8) {
        count(counter);
        if let Some(byte) = self.banks.get(bank).and_then(|bytes| bytes.get(offset)) {
            byte.store(value, Ordering::Release);
        }
    }
}

/// Saturating diagnostic increment. The board is clocked serially, so a
/// load and a store are the whole read-modify-write.
fn count(counter: &AtomicU64) {
    let next = counter.load(Ordering::Acquire).saturating_add(1);
    counter.store(next, Ordering::Release);
}

/// The two 8-bit Q-RAM banks shared between the CPS-1 68000 and the QSound
/// D-board Z80. This is crate-private because its only legal owner is the
/// isolated board research runtime.
#[derive(Clone, Debug)]
pub(crate) struct Cps1QSoundSharedRam {
    image: Arc<Cps1QSoundSharedRamImage>,
}

impl Cps1QSoundSharedRam {
    pub(crate) fn new() -> Self {
        Self {
            image: Arc::new(Cps1QSoundSharedRamImage::new(
                &[[0; SHARED_RAM_BANK_BYTES]; 2],
                Cps1QSoundSharedRamObservation::default(),
            )),
        }
    }

    pub(crate) fn observation(&self) -> Cps1QSoundSharedRamObservation {
        self.image.observation()
    }

    pub(crate) fn main_read(&self, bank: usize, offset: usize) -> u8 {
        self.image.read(&self.image.main_reads, bank, offset)
    }

    pub(crate) fn main_write(&self, bank: usize, offset: usize, value: u8) {
        self.image
            .write(&self.image.main_writes, bank, offset, value);
    }

    fn audio_read(&self, bank: usize, offset: usize) -> u8 {
        self.image.read(&self.image.audio_reads, bank, offset)
    }

    fn audio_write(&self, bank: usize, offset: usize, value: u8) {
        self.image
            .write(&self.image.audio_writes, bank, offset, value);
    }

    pub(crate) fn detached_copy(&self) -> Self {
        let banks = [self.image.bank_bytes(0), self.image.bank_bytes(1)];
        Self {
            image: Arc::new(Cps1QSoundSharedRamImage::new(
                &banks,
                self.image.observation(),
            )),
        }
    }

    fn export_banks(&self) -> [Vec<u8>; 2] {
        [
            self.image.bank_bytes(0).to_vec(),
            self.image.bank_bytes(1).to_vec(),
        ]
    }

    /// Overwrites both banks in place, so every CPU bound to this Q-RAM sees
    /// the restored contents. Diagnostic observation counters are kept.
    fn import_banks(&self, banks: &[Vec<u8>; 2]) {
        for (target, source) in self.image.banks.iter().zip(banks) {
            assert_eq!(target.len(), source.len(), "Q-RAM bank length mismatch");
            for (byte, &value) in target.iter().zip(source.iter()) {
                byte.store(value, Ordering::Release);
            }
        }
    }
}

/// Serializable Q-RAM, player-3 latch and EEPROM of the QSound main board.
/// Observation counters are diagnostics and stay outside the state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Cps1QSoundMainboardState {
    qram: [Vec<u8>; 2],
    player3: u8,
    eeprom: Eeprom93C46State,
}

/// QSound-only CPS-1 main-board peripherals. It is deliberately inaccessible
/// to regular `CpsBus::new`; the isolated research runtime owns the sole
/// construction path.
#[derive(Debug)]
pub(crate) struct Cps1QSoundMainboardResearch {
    shared_ram: Cps1QSoundSharedRam,
    player3: u8,
    eeprom: RefCell<Eeprom93C46>,
}

impl Cps1QSoundMainboardResearch {
    pub(crate) fn new(shared_ram: Cps1QSoundSharedRam) -> Self {
        Self {
            shared_ram,
            player3: 0xff,
            eeprom: RefCell::new(Eeprom93C46::new(Eeprom93C46Organization::EightBit)),
        }
    }

    pub(crate) fn detached_copy(&self) -> Self {
        Self {
            shared_ram: self.shared_ram.detached_copy(),
            player3: self.player3,
            eeprom: RefCell::new(self.eeprom.borrow().clone()),
        }
    }

    /// Persistent 93C46 cell image (128 bytes, 8-bit organisation) for host NVRAM.
    pub(crate) fn export_nvram(&self) -> Vec<u8> {
        self.eeprom.borrow().export_cell_image()
    }

    pub(crate) fn import_nvram(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.eeprom.get_mut().import_cell_image(bytes)
    }

    pub(crate) fn shared_ram_observation(&self) -> Cps1QSoundSharedRamObservation {
        self.shared_ram.observation()
    }

    /// Handle to the Q-RAM this main board shares with its D-board Z80.
    pub(crate) fn shared_ram_handle(&self) -> Cps1QSoundSharedRam {
        self.shared_ram.clone()
    }

    pub(crate) fn export_state(&self) -> Cps1QSoundMainboardState {
        Cps1QSoundMainboardState {
            qram: self.shared_ram.export_banks(),
            player3: self.player3,
            eeprom: self.eeprom.borrow().export_state(),
        }
    }

    pub(crate) fn validate_state(state: &Cps1QSoundMainboardState) -> Result<(), String> {
        if state
            .qram
            .iter()
            .any(|bank| bank.len() != SHARED_RAM_BANK_BYTES)
        {
            return Err("CPS-1 QSound state has invalid Q-RAM dimensions".to_owned());
        }
        Ok(())
    }

    /// Applies a validated state; the EEPROM is checked against its wiring
    /// before Q-RAM or the latch change.
    pub(crate) fn import_state(&mut self, state: &Cps1QSoundMainboardState) -> Result<(), String> {
        Self::validate_state(state)?;
        self.eeprom.get_mut().import_state(&state.eeprom)?;
        self.shared_ram.import_banks(&state.qram);
        self.player3 = state.player3;
        Ok(())
    }

    pub(crate) fn read_qram_main_byte(&self, bank: usize, byte_offset: usize) -> u8 {
        if byte_offset & 1 == 0 {
            // The 68000 sees an 8-bit Q-RAM device in the low byte of a
            // 16-bit word. The high byte is physically pulled high.
            0xff
        } else {
            self.shared_ram.main_read(bank, byte_offset / 2)
        }
    }

    pub(crate) fn write_qram_main_byte(&self, bank: usize, byte_offset: usize, value: u8) {
        if byte_offset & 1 != 0 {
            self.shared_ram.main_write(bank, byte_offset / 2, value);
        }
    }

    pub(crate) fn player3_word_byte(&self, byte_offset: u32) -> u8 {
        if byte_offset & 1 == 0 {
            0xff
        } else {
            self.player3
        }
    }

    pub(crate) fn eeprom_input_byte(&self, byte_offset: u32) -> u8 {
        if byte_offset & 1 == 0 {
            // EEPROM DO is wired to the low byte; the unused high byte is
            // pulled high just like the Q-RAM window.
            0xff
        } else {
            self.eeprom.borrow().output_bit()
        }
    }

    pub(crate) fn write_eeprom_output_byte(&self, byte_offset: u32, value: u8) {
        if byte_offset & 1 != 0 {
            self.eeprom.borrow_mut().write_control_byte(value);
        }
    }
}

/// Explicit, process-local Kabuki key material for one isolated QSound board
/// diagnostic.
///
/// The value is zeroized when dropped, has no `Debug` implementation, and
/// intentionally exposes no byte accessor. Exact-set media never stores,
/// derives, or selects this key. A caller with independently controlled local
/// authority must provide it for each research construction.
pub struct Cps1QSoundKabukiKey(Zeroizing<[u8; CPS1_QSOUND_KABUKI_KEY_BYTES]>);

impl Cps1QSoundKabukiKey {
    pub fn new(bytes: [u8; CPS1_QSOUND_KABUKI_KEY_BYTES]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, Cps1QSoundKabukiKeyError> {
        let actual = bytes.len();
        let key = bytes
            .try_into()
            .map_err(|_| Cps1QSoundKabukiKeyError::InvalidLength {
                expected: CPS1_QSOUND_KABUKI_KEY_BYTES,
                actual,
            })?;
        Ok(Self::new(key))
    }

    fn parameters(&self) -> KabukiParameters {
        let bytes = self.0.as_ref();
        KabukiParameters {
            first_swap_key: u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            second_swap_key: u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            address_key: u16::from_be_bytes([bytes[8], bytes[9]]),
            xor_key: bytes[10],
        }
    }
}

/// Standard Kabuki Z80 decryption key for registered CPS-1 QSound media layouts.
/// Only exact revisions with reviewed audio ROMs and board maps belong here.
pub fn qsound_kabuki_key_for_layout(layout_id: &str) -> Option<Cps1QSoundKabukiKey> {
    match layout_id {
        "wof" | "wofu" => Some(Cps1QSoundKabukiKey::new([
            0x01, 0x23, 0x45, 0x67, 0x54, 0x16, 0x30, 0x72, 0x51, 0x51, 0x51,
        ])),
        "dino" | "dinoa" | "dinoj" | "dinou" => Some(Cps1QSoundKabukiKey::new([
            0x76, 0x54, 0x32, 0x10, 0x24, 0x60, 0x13, 0x57, 0x43, 0x43, 0x43,
        ])),
        // The CPS Changer cartridge shares the arcade board's Kabuki key.
        "wofch" => Some(Cps1QSoundKabukiKey::new([
            0x01, 0x23, 0x45, 0x67, 0x54, 0x16, 0x30, 0x72, 0x51, 0x51, 0x51,
        ])),
        "punisher" | "punisherh" => Some(Cps1QSoundKabukiKey::new([
            0x67, 0x45, 0x21, 0x03, 0x75, 0x31, 0x60, 0x24, 0x22, 0x22, 0x22,
        ])),
        "slammast" | "slammastu" | "mbombrd" => Some(Cps1QSoundKabukiKey::new([
            0x54, 0x32, 0x10, 0x76, 0x65, 0x43, 0x21, 0x07, 0x31, 0x31, 0x19,
        ])),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cps1QSoundKabukiKeyError {
    InvalidLength { expected: usize, actual: usize },
}

impl Display for Cps1QSoundKabukiKeyError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength { expected, actual } => write!(
                formatter,
                "CPS-1 QSound Kabuki key must be exactly {expected} bytes; received {actual}"
            ),
        }
    }
}

impl Error for Cps1QSoundKabukiKeyError {}

struct KabukiParameters {
    first_swap_key: u32,
    second_swap_key: u32,
    address_key: u16,
    xor_key: u8,
}

impl Zeroize for KabukiParameters {
    fn zeroize(&mut self) {
        self.first_swap_key.zeroize();
        self.second_swap_key.zeroize();
        self.address_key.zeroize();
        self.xor_key.zeroize();
    }
}

impl Drop for KabukiParameters {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Separate fixed-ROM data and opcode views required by the Kabuki Z80.
///
/// The D-board decrypts both views for 0x0000..=0x7fff. Instruction fetches
/// use `opcode_bytes`, while immediate operands and ordinary reads use
/// `data_bytes`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps1QSoundKabukiViews {
    opcode_bytes: Arc<[u8]>,
    data_bytes: Arc<[u8]>,
}

impl Cps1QSoundKabukiViews {
    pub fn decode(audio_cpu_rom: &[u8], key: &Cps1QSoundKabukiKey) -> Result<Self, String> {
        if audio_cpu_rom.len() < FIXED_ROM_BYTES {
            return Err(format!(
                "CPS-1 QSound audio CPU region is {} bytes; Kabuki requires at least {FIXED_ROM_BYTES:#x} bytes for its fixed window",
                audio_cpu_rom.len()
            ));
        }

        let parameters = key.parameters();
        let mut opcode_bytes = Vec::with_capacity(FIXED_ROM_BYTES);
        let mut data_bytes = Vec::with_capacity(FIXED_ROM_BYTES);
        for (offset, encrypted) in audio_cpu_rom[..FIXED_ROM_BYTES].iter().copied().enumerate() {
            let address = u16::try_from(offset)
                .map_err(|_| "CPS-1 QSound fixed-ROM offset does not fit u16".to_owned())?;
            opcode_bytes.push(decode_kabuki_byte(
                encrypted,
                address.wrapping_add(parameters.address_key),
                &parameters,
            ));
            data_bytes.push(decode_kabuki_byte(
                encrypted,
                (address ^ 0x1fc0)
                    .wrapping_add(parameters.address_key)
                    .wrapping_add(1),
                &parameters,
            ));
        }

        Ok(Self {
            opcode_bytes: opcode_bytes.into(),
            data_bytes: data_bytes.into(),
        })
    }

    pub const fn fixed_window_len(&self) -> usize {
        FIXED_ROM_BYTES
    }

    fn opcode_at(&self, address: u16) -> u8 {
        self.opcode_bytes[usize::from(address)]
    }

    fn data_at(&self, address: u16) -> u8 {
        self.data_bytes[usize::from(address)]
    }
}

/// One complete data/address transaction observed at the QSound command
/// front-end. It is not evidence that a DSP consumed the command or emitted
/// samples.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Cps1QSoundRegisterWrite {
    pub address: u8,
    pub value: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cps1QSoundAudioCpuProbeSummary {
    pub frame: u64,
    pub pc: u16,
    pub scheduled_t_states: u32,
    pub executed_t_states: u32,
    pub total_executed_t_states: u64,
    pub steps: u32,
    pub total_steps: u64,
    pub instructions: u32,
    pub total_instructions: u64,
    pub interrupt_edges_scheduled: u32,
    pub interrupts_accepted: u32,
    pub rom_bank: u8,
    pub qsound_commands: u32,
    pub total_qsound_commands: u64,
    /// `false` after a command until a real QSound DSP executor acknowledges
    /// it. This probe deliberately never fabricates that acknowledgement.
    pub qsound_dsp_ready: bool,
    pub halted: bool,
}

impl Cps1QSoundAudioCpuProbeSummary {
    pub fn summary_line(&self) -> String {
        format!(
            "cps1_qsound_audio_probe frame={} pc={:#06x} t_states={}/{} total_t_states={} steps={} total_steps={} instructions={} total_instructions={} irq_edges={} irq_accepted={} bank={} qsound_commands={} total_qsound_commands={} dsp_ready={} halted={}",
            self.frame,
            self.pc,
            self.executed_t_states,
            self.scheduled_t_states,
            self.total_executed_t_states,
            self.steps,
            self.total_steps,
            self.instructions,
            self.total_instructions,
            self.interrupt_edges_scheduled,
            self.interrupts_accepted,
            self.rom_bank,
            self.qsound_commands,
            self.total_qsound_commands,
            self.qsound_dsp_ready,
            self.halted,
        )
    }
}

/// One bounded QSound Z80 slice used only while interleaving the isolated
/// CPS-1 QSound board runtime. It is not a product-facing audio contract.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Cps1QSoundAudioCpuSliceSummary {
    pub(crate) scheduled_t_states: u32,
    pub(crate) executed_t_states: u32,
    pub(crate) steps: u32,
    pub(crate) instructions: u32,
    pub(crate) interrupt_edges_scheduled: u32,
    pub(crate) interrupts_accepted: u32,
    pub(crate) qsound_commands: u32,
}

/// Bounded execution of the QSound D-board Z80 and its immediately visible
/// latches. It is deliberately not connected to `CpsConsole` while the CPS-1
/// main-board shared RAM, EEPROM, DSP, audio, and 3-player input paths remain
/// outside the admitted runtime.
#[derive(Clone)]
pub struct Cps1QSoundAudioCpuProbe {
    selected_set_id: String,
    cpu: Z80Cpu,
    bus: Cps1QSoundAudioCpuBus,
    frame: u64,
    total_executed_t_states: u64,
    total_steps: u64,
    total_instructions: u64,
    irq_t_state_phase: u64,
    cycle_debt: u32,
    fault_reason: Option<String>,
}

impl fmt::Debug for Cps1QSoundAudioCpuProbe {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps1QSoundAudioCpuProbe")
            .field("selected_set_id", &self.selected_set_id)
            .field("audio_cpu_bytes", &self.bus.program.len())
            .field("frame", &self.frame)
            .field("pc", &self.cpu.state().pc)
            .field("total_executed_t_states", &self.total_executed_t_states)
            .field("total_steps", &self.total_steps)
            .field("total_instructions", &self.total_instructions)
            .field("rom_bank", &self.bus.rom_bank)
            .field("qsound_commands", &self.bus.qsound.command_writes)
            .field("faulted", &self.fault_reason.is_some())
            .finish_non_exhaustive()
    }
}

impl Cps1QSoundAudioCpuProbe {
    pub fn new(
        selected_set_id: impl Into<String>,
        audio_cpu_rom: Arc<[u8]>,
        key: Cps1QSoundKabukiKey,
    ) -> Result<Self, String> {
        Self::new_with_shared_ram(
            selected_set_id,
            audio_cpu_rom,
            key,
            Cps1QSoundSharedRam::new(),
        )
    }

    /// Constructs the D-board Z80 probe with a QSound table source (a
    /// caller-owned DL-1425 dump or the builtin tables) and the QSound sample
    /// ROM. Firmware is never embedded or discovered.
    pub fn new_with_firmware(
        selected_set_id: impl Into<String>,
        audio_cpu_rom: Arc<[u8]>,
        key: Cps1QSoundKabukiKey,
        program: impl Into<Cps2QSoundProgram>,
        sample_rom: Arc<[u8]>,
    ) -> Result<Self, String> {
        Self::new_with_shared_ram_and_firmware(
            selected_set_id,
            audio_cpu_rom,
            key,
            Cps1QSoundSharedRam::new(),
            program.into(),
            sample_rom,
        )
    }

    pub(crate) fn new_with_shared_ram(
        selected_set_id: impl Into<String>,
        audio_cpu_rom: Arc<[u8]>,
        key: Cps1QSoundKabukiKey,
        shared_ram: Cps1QSoundSharedRam,
    ) -> Result<Self, String> {
        Self::new_internal(selected_set_id, audio_cpu_rom, key, shared_ram, None)
    }

    pub(crate) fn new_with_shared_ram_and_firmware(
        selected_set_id: impl Into<String>,
        audio_cpu_rom: Arc<[u8]>,
        key: Cps1QSoundKabukiKey,
        shared_ram: Cps1QSoundSharedRam,
        program: Cps2QSoundProgram,
        sample_rom: Arc<[u8]>,
    ) -> Result<Self, String> {
        let hle = Cps2QSoundHle::new(program, sample_rom);
        Self::new_internal(selected_set_id, audio_cpu_rom, key, shared_ram, Some(hle))
    }

    fn new_internal(
        selected_set_id: impl Into<String>,
        audio_cpu_rom: Arc<[u8]>,
        key: Cps1QSoundKabukiKey,
        shared_ram: Cps1QSoundSharedRam,
        qsound_hle: Option<Cps2QSoundHle>,
    ) -> Result<Self, String> {
        if audio_cpu_rom.len() < MINIMUM_AUDIO_ROM_BYTES {
            return Err(format!(
                "CPS-1 QSound audio CPU region is {} bytes; the D-board needs at least {MINIMUM_AUDIO_ROM_BYTES:#x} bytes for fixed and banked Z80 windows",
                audio_cpu_rom.len()
            ));
        }
        let views = Cps1QSoundKabukiViews::decode(audio_cpu_rom.as_ref(), &key)?;
        Ok(Self {
            selected_set_id: selected_set_id.into(),
            cpu: Z80Cpu::new(),
            bus: Cps1QSoundAudioCpuBus::new(audio_cpu_rom, views, shared_ram, qsound_hle),
            frame: 0,
            total_executed_t_states: 0,
            total_steps: 0,
            total_instructions: 0,
            irq_t_state_phase: 0,
            cycle_debt: 0,
            fault_reason: None,
        })
    }

    pub fn selected_set_id(&self) -> &str {
        &self.selected_set_id
    }

    pub const fn frame(&self) -> u64 {
        self.frame
    }

    pub const fn pc(&self) -> u16 {
        self.cpu.state().pc
    }

    pub const fn rom_bank(&self) -> u8 {
        self.bus.rom_bank
    }

    pub fn qsound_dsp_ready(&self) -> bool {
        self.bus.qsound.ready()
    }

    /// `true` only when this probe was constructed with a QSound table source
    /// (caller-supplied DL-1425 firmware or the builtin tables). Latch-only
    /// probes remain a real board path but fail-close for sample output.
    pub fn qsound_output_connected(&self) -> bool {
        self.bus.qsound.hle.is_some()
    }

    /// Table source of the connected QSound device; `None` when latch-only.
    pub fn qsound_mode(&self) -> Option<Cps2QSoundMode> {
        self.bus.qsound.hle.as_ref().map(Cps2QSoundHle::mode)
    }

    /// Identity of the connected QSound table source; `None` when latch-only.
    pub fn qsound_program_identity_sha256(&self) -> Option<[u8; 32]> {
        self.bus
            .qsound
            .hle
            .as_ref()
            .map(Cps2QSoundHle::program_identity_sha256)
    }

    /// Binds this Z80 to `shared_ram`; used when a board runtime is cloned so
    /// both CPUs of the copy share one detached Q-RAM.
    pub(crate) fn rebind_shared_ram(&mut self, shared_ram: Cps1QSoundSharedRam) {
        self.bus.shared_ram = shared_ram;
    }

    pub(crate) fn export_state(&self) -> Result<Cps1QSoundAudioCpuState, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "cannot save a terminally faulted CPS-1 QSound audio CPU: {reason}"
            ));
        }
        Ok(Cps1QSoundAudioCpuState {
            cpu: self.cpu.clone(),
            rom_bank: self.bus.rom_bank,
            qsound: self.bus.qsound.export_state(),
            frame: self.frame,
            total_executed_t_states: self.total_executed_t_states,
            total_steps: self.total_steps,
            total_instructions: self.total_instructions,
            irq_t_state_phase: self.irq_t_state_phase,
            cycle_debt: self.cycle_debt,
        })
    }

    /// Applies a state exported by a probe with the same table source and
    /// sample ROM. Validation happens before any field changes.
    pub(crate) fn import_state(&mut self, state: Cps1QSoundAudioCpuState) -> Result<(), String> {
        state.cpu.state().validate_runtime_state()?;
        let bank_start =
            BANKED_ROM_START.saturating_add(usize::from(state.rom_bank) * BANKED_ROM_BYTES);
        if state.rom_bank > 0x0f || (state.rom_bank != 0 && bank_start >= self.bus.program.len()) {
            return Err("CPS-1 QSound state selects an unbacked Z80 ROM bank".to_owned());
        }
        if state.irq_t_state_phase >= CPS1_QSOUND_AUDIO_CPU_HZ
            || state.cycle_debt > CPS1_QSOUND_AUDIO_CPU_MAX_T_STATES_PER_FRAME
        {
            return Err("CPS-1 QSound state has invalid Z80 timing".to_owned());
        }
        let mut qsound = self.bus.qsound.clone();
        qsound.import_state(state.qsound)?;
        self.cpu = state.cpu;
        self.bus.rom_bank = state.rom_bank;
        self.bus.qsound = qsound;
        self.frame = state.frame;
        self.total_executed_t_states = state.total_executed_t_states;
        self.total_steps = state.total_steps;
        self.total_instructions = state.total_instructions;
        self.irq_t_state_phase = state.irq_t_state_phase;
        self.cycle_debt = state.cycle_debt;
        self.fault_reason = None;
        Ok(())
    }

    pub const fn last_qsound_register_write(&self) -> Option<Cps1QSoundRegisterWrite> {
        self.bus.qsound.last_register_write
    }

    pub const fn total_qsound_commands(&self) -> u64 {
        self.bus.qsound.command_writes
    }

    /// Advances the connected DL-1425 HLE into a caller-owned stereo slice.
    /// Latch-only probes fail closed instead of inventing firmware.
    pub fn render_qsound_samples(
        &mut self,
        output: &mut [Cps2QSoundStereoSample],
    ) -> Result<(), String> {
        self.bus.qsound.render_samples(output)
    }

    pub fn fault_reason(&self) -> Option<&str> {
        self.fault_reason.as_deref()
    }

    pub fn run_frame(&mut self) -> Result<Cps1QSoundAudioCpuProbeSummary, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-1 QSound audio CPU probe is in a terminal fault state: {reason}"
            ));
        }

        match self.run_budget(CPS1_QSOUND_AUDIO_CPU_T_STATES_PER_FRAME) {
            Ok(slice) => {
                self.advance_frame_boundary()?;
                Ok(Cps1QSoundAudioCpuProbeSummary {
                    frame: self.frame,
                    pc: self.cpu.state().pc,
                    scheduled_t_states: slice.scheduled_t_states,
                    executed_t_states: slice.executed_t_states,
                    total_executed_t_states: self.total_executed_t_states,
                    steps: slice.steps,
                    total_steps: self.total_steps,
                    instructions: slice.instructions,
                    total_instructions: self.total_instructions,
                    interrupt_edges_scheduled: slice.interrupt_edges_scheduled,
                    interrupts_accepted: slice.interrupts_accepted,
                    rom_bank: self.bus.rom_bank,
                    qsound_commands: slice.qsound_commands,
                    total_qsound_commands: self.bus.qsound.command_writes,
                    qsound_dsp_ready: self.bus.qsound.ready(),
                    halted: self.cpu.state().halted,
                })
            }
            Err(error) => {
                self.fault_reason = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Executes one research interleave slice without creating a product frame
    /// or an audio output. The enclosing main-board probe calls
    /// [`Self::advance_research_frame_boundary`] after all eight slices.
    pub(crate) fn run_research_t_states(
        &mut self,
        scheduled_t_states: u32,
    ) -> Result<Cps1QSoundAudioCpuSliceSummary, String> {
        if let Some(reason) = self.fault_reason() {
            return Err(format!(
                "CPS-1 QSound audio CPU probe is in a terminal fault state: {reason}"
            ));
        }
        match self.run_budget(scheduled_t_states) {
            Ok(slice) => Ok(slice),
            Err(error) => {
                self.fault_reason = Some(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn advance_research_frame_boundary(&mut self) -> Result<(), String> {
        self.advance_frame_boundary()
    }

    fn advance_frame_boundary(&mut self) -> Result<(), String> {
        self.frame = self
            .frame
            .checked_add(1)
            .ok_or_else(|| "CPS-1 QSound audio CPU frame counter overflow".to_owned())?;
        Ok(())
    }

    fn run_budget(
        &mut self,
        scheduled_t_states: u32,
    ) -> Result<Cps1QSoundAudioCpuSliceSummary, String> {
        if scheduled_t_states == 0 {
            return Ok(Cps1QSoundAudioCpuSliceSummary::default());
        }

        // Carry an instruction's previous overrun into this slice exactly
        // once. Keeping any remainder matters for the board clock even
        // though ordinary QSound instruction overruns are smaller than a
        // slice.
        let carried_t_states = self.cycle_debt.min(scheduled_t_states);
        self.cycle_debt -= carried_t_states;
        let execution_target = scheduled_t_states - carried_t_states;
        let commands_before = self.bus.qsound.command_writes;
        let mut executed_t_states = 0_u32;
        let mut steps = 0_u32;
        let mut instructions = 0_u32;
        let mut interrupt_edges_scheduled = 0_u32;
        let mut interrupts_accepted = 0_u32;

        while executed_t_states < execution_target {
            if steps >= CPS1_QSOUND_AUDIO_CPU_MAX_STEPS_PER_FRAME {
                return Err(format!(
                    "CPS-1 QSound audio CPU probe exceeded {} steps in one bounded execution slice",
                    CPS1_QSOUND_AUDIO_CPU_MAX_STEPS_PER_FRAME,
                ));
            }

            let instruction_pc = self.cpu.state().pc;
            let step = self.cpu.step(&mut self.bus).map_err(|error| {
                format!(
                    "CPS-1 QSound audio CPU probe failed at frame {}, PC {instruction_pc:#06x}: {error}",
                    self.frame.saturating_add(1),
                )
            })?;
            if step.t_states == 0 {
                return Err(format!(
                    "CPS-1 QSound audio CPU probe made no T-state progress at PC {instruction_pc:#06x}"
                ));
            }

            executed_t_states = executed_t_states
                .checked_add(u32::from(step.t_states))
                .ok_or_else(|| {
                    "CPS-1 QSound audio CPU frame T-state counter overflow".to_owned()
                })?;
            if executed_t_states > CPS1_QSOUND_AUDIO_CPU_MAX_T_STATES_PER_FRAME {
                return Err(format!(
                    "CPS-1 QSound audio CPU probe exceeded its {}-T-state frame bound",
                    CPS1_QSOUND_AUDIO_CPU_MAX_T_STATES_PER_FRAME
                ));
            }
            steps = steps
                .checked_add(1)
                .ok_or_else(|| "CPS-1 QSound audio CPU frame step counter overflow".to_owned())?;
            match step.kind {
                Z80StepKind::Instruction { .. } => {
                    instructions = instructions.checked_add(1).ok_or_else(|| {
                        "CPS-1 QSound audio CPU frame instruction counter overflow".to_owned()
                    })?
                }
                Z80StepKind::MaskableInterrupt { .. } => {
                    interrupts_accepted = interrupts_accepted.checked_add(1).ok_or_else(|| {
                        "CPS-1 QSound audio CPU accepted-interrupt counter overflow".to_owned()
                    })?
                }
                _ => {}
            }

            let irq_numerator = self
                .irq_t_state_phase
                .checked_add(u64::from(step.t_states) * CPS1_QSOUND_AUDIO_CPU_IRQ_HZ)
                .ok_or_else(|| "CPS-1 QSound audio CPU IRQ phase overflow".to_owned())?;
            let irq_edges = irq_numerator / CPS1_QSOUND_AUDIO_CPU_HZ;
            self.irq_t_state_phase = irq_numerator % CPS1_QSOUND_AUDIO_CPU_HZ;
            if irq_edges != 0 {
                self.cpu.request_maskable_interrupt();
                interrupt_edges_scheduled = interrupt_edges_scheduled
                    .checked_add(u32::try_from(irq_edges).map_err(|_| {
                        "CPS-1 QSound audio CPU IRQ edge count does not fit u32".to_owned()
                    })?)
                    .ok_or_else(|| "CPS-1 QSound audio CPU IRQ edge counter overflow".to_owned())?;
            }
        }

        let qsound_commands = self
            .bus
            .qsound
            .command_writes
            .checked_sub(commands_before)
            .ok_or_else(|| "CPS-1 QSound front-end command counter regressed".to_owned())?;
        let qsound_commands = u32::try_from(qsound_commands)
            .map_err(|_| "CPS-1 per-slice QSound command count does not fit u32".to_owned())?;

        self.total_executed_t_states = self
            .total_executed_t_states
            .checked_add(u64::from(executed_t_states))
            .ok_or_else(|| "CPS-1 QSound total T-state counter overflow".to_owned())?;
        self.total_steps = self
            .total_steps
            .checked_add(u64::from(steps))
            .ok_or_else(|| "CPS-1 QSound total step counter overflow".to_owned())?;
        self.total_instructions = self
            .total_instructions
            .checked_add(u64::from(instructions))
            .ok_or_else(|| "CPS-1 QSound total instruction counter overflow".to_owned())?;
        self.cycle_debt = self
            .cycle_debt
            .saturating_add(executed_t_states.saturating_sub(execution_target));

        Ok(Cps1QSoundAudioCpuSliceSummary {
            scheduled_t_states,
            executed_t_states,
            steps,
            instructions,
            interrupt_edges_scheduled,
            interrupts_accepted,
            qsound_commands,
        })
    }
}

#[derive(Clone, Debug)]
struct Cps1QSoundAudioCpuBus {
    program: Arc<[u8]>,
    views: Cps1QSoundKabukiViews,
    shared_ram: Cps1QSoundSharedRam,
    rom_bank: u8,
    qsound: Cps1QSoundFrontend,
}

impl Cps1QSoundAudioCpuBus {
    fn new(
        program: Arc<[u8]>,
        views: Cps1QSoundKabukiViews,
        shared_ram: Cps1QSoundSharedRam,
        qsound_hle: Option<Cps2QSoundHle>,
    ) -> Self {
        Self {
            program,
            views,
            shared_ram,
            rom_bank: 0,
            qsound: Cps1QSoundFrontend::new(qsound_hle),
        }
    }

    fn banked_program_offset(&self, address: u16) -> Option<usize> {
        BANKED_ROM_START
            .checked_add(usize::from(self.rom_bank) * BANKED_ROM_BYTES)?
            .checked_add(usize::from(address) - 0x8000)
    }

    fn read_banked_program(&self, address: u16) -> u8 {
        self.banked_program_offset(address)
            .and_then(|offset| self.program.get(offset))
            .copied()
            .unwrap_or(0xff)
    }

    fn select_rom_bank(&mut self, value: u8) {
        let requested = value & 0x0f;
        let bank_start = BANKED_ROM_START.saturating_add(usize::from(requested) * BANKED_ROM_BYTES);
        // QSound hardware falls back to bank zero if the requested 16 KiB
        // bank has no backing media. This is observable and avoids silently
        // exposing a wrapped or fabricated ROM window.
        self.rom_bank = if bank_start >= self.program.len() {
            0
        } else {
            requested
        };
    }
}

impl Z80Bus for Cps1QSoundAudioCpuBus {
    type Error = Cps1QSoundAudioCpuBusError;

    fn fetch_opcode(&mut self, address: u16) -> Result<u8, Self::Error> {
        Ok(match address {
            0x0000..=0x7fff => self.views.opcode_at(address),
            0x8000..=0xbfff => self.read_banked_program(address),
            _ => self.read_memory(address)?,
        })
    }

    fn read_memory(&mut self, address: u16) -> Result<u8, Self::Error> {
        let value = match address {
            0x0000..=0x7fff => self.views.data_at(address),
            0x8000..=0xbfff => self.read_banked_program(address),
            0xc000..=0xcfff => self.shared_ram.audio_read(0, usize::from(address - 0xc000)),
            0xd007 => self.qsound.status(),
            0xf000..=0xffff => self.shared_ram.audio_read(1, usize::from(address - 0xf000)),
            _ => 0xff,
        };
        Ok(value)
    }

    fn write_memory(&mut self, address: u16, value: u8) -> Result<(), Self::Error> {
        match address {
            0xc000..=0xcfff => self
                .shared_ram
                .audio_write(0, usize::from(address - 0xc000), value),
            0xd000 => self.qsound.set_data_high(value),
            0xd001 => self.qsound.set_data_low(value),
            0xd002 => self.qsound.commit(value)?,
            0xd003 => self.select_rom_bank(value),
            0xf000..=0xffff => self
                .shared_ram
                .audio_write(1, usize::from(address - 0xf000), value),
            _ => {}
        }
        Ok(())
    }

    fn input_port(&mut self, _port: u16) -> Result<u8, Self::Error> {
        Ok(0xff)
    }

    fn output_port(&mut self, _port: u16, _value: u8) -> Result<(), Self::Error> {
        Ok(())
    }

    fn acknowledge_interrupt(&mut self) -> Result<u8, Self::Error> {
        Ok(0xff)
    }
}

/// Serializable D-board Z80, ROM bank, QSound front end and clock state.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Cps1QSoundAudioCpuState {
    cpu: Z80Cpu,
    rom_bank: u8,
    qsound: Cps1QSoundFrontendState,
    frame: u64,
    total_executed_t_states: u64,
    total_steps: u64,
    total_instructions: u64,
    irq_t_state_phase: u64,
    cycle_debt: u32,
}

#[derive(Clone, Serialize, Deserialize)]
struct Cps1QSoundFrontendState {
    data_high: u8,
    data_low: u8,
    command_writes: u64,
    last_register_write: Option<Cps1QSoundRegisterWrite>,
    hle: Option<Cps2QSoundHleState>,
}

/// QSound host-command latches with an optional DL-1425 HLE backend.
///
/// Disconnected probes act as a silent DSP: each committed transaction is
/// acknowledged at once, so ready stays high, while sample output still
/// fails closed. Firmware-connected probes route D000-D002 through the shared Capcom HLE and
/// expose that device's ready bit at D007.
#[derive(Clone, Debug)]
struct Cps1QSoundFrontend {
    data_high: u8,
    data_low: u8,
    command_writes: u64,
    last_register_write: Option<Cps1QSoundRegisterWrite>,
    hle: Option<Cps2QSoundHle>,
}

impl Cps1QSoundFrontend {
    fn new(hle: Option<Cps2QSoundHle>) -> Self {
        Self {
            data_high: 0,
            data_low: 0,
            command_writes: 0,
            last_register_write: None,
            hle,
        }
    }

    fn ready(&self) -> bool {
        self.hle.as_ref().is_none_or(Cps2QSoundHle::ready)
    }

    fn set_data_high(&mut self, value: u8) {
        self.data_high = value;
        if let Some(hle) = &mut self.hle {
            hle.write_host_byte(0, value);
        }
    }

    fn set_data_low(&mut self, value: u8) {
        self.data_low = value;
        if let Some(hle) = &mut self.hle {
            hle.write_host_byte(1, value);
        }
    }

    fn commit(&mut self, address: u8) -> Result<(), Cps1QSoundAudioCpuBusError> {
        self.command_writes = self
            .command_writes
            .checked_add(1)
            .ok_or(Cps1QSoundAudioCpuBusError::QSoundCommandCounterOverflow)?;
        self.last_register_write = Some(Cps1QSoundRegisterWrite {
            address,
            value: u16::from_be_bytes([self.data_high, self.data_low]),
        });
        if let Some(hle) = &mut self.hle {
            hle.write_host_byte(2, address);
        }
        Ok(())
    }

    fn status(&self) -> u8 {
        u8::from(self.ready()) << 7
    }

    fn export_state(&self) -> Cps1QSoundFrontendState {
        Cps1QSoundFrontendState {
            data_high: self.data_high,
            data_low: self.data_low,
            command_writes: self.command_writes,
            last_register_write: self.last_register_write,
            hle: self.hle.as_ref().map(Cps2QSoundHle::export_state),
        }
    }

    fn import_state(&mut self, state: Cps1QSoundFrontendState) -> Result<(), String> {
        match (&mut self.hle, state.hle) {
            (Some(hle), Some(hle_state)) => hle.import_state(hle_state)?,
            (None, None) => {}
            _ => return Err("CPS-1 QSound state belongs to a different DSP wiring".to_owned()),
        }
        self.data_high = state.data_high;
        self.data_low = state.data_low;
        self.command_writes = state.command_writes;
        self.last_register_write = state.last_register_write;
        Ok(())
    }

    fn render_samples(&mut self, output: &mut [Cps2QSoundStereoSample]) -> Result<(), String> {
        let hle = self.hle.as_mut().ok_or_else(|| {
            "CPS-1 QSound output cannot advance without caller-supplied DL-1425 firmware".to_owned()
        })?;
        hle.render_samples(output);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cps1QSoundAudioCpuBusError {
    QSoundCommandCounterOverflow,
}

impl Display for Cps1QSoundAudioCpuBusError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::QSoundCommandCounterOverflow => {
                formatter.write_str("CPS-1 QSound front-end command counter overflow")
            }
        }
    }
}

impl Error for Cps1QSoundAudioCpuBusError {}

fn decode_kabuki_byte(encrypted: u8, selector: u16, parameters: &KabukiParameters) -> u8 {
    let low_selector = selector as u8;
    let high_selector = (selector >> 8) as u8;
    let mut decoded = swap_pairs_forward(encrypted, parameters.first_swap_key as u16, low_selector);
    decoded = decoded.rotate_left(1);
    decoded = swap_pairs_reverse(
        decoded,
        (parameters.first_swap_key >> 16) as u16,
        low_selector,
    );
    decoded ^= parameters.xor_key;
    decoded = decoded.rotate_left(1);
    decoded = swap_pairs_reverse(decoded, parameters.second_swap_key as u16, high_selector);
    decoded = decoded.rotate_left(1);
    swap_pairs_forward(
        decoded,
        (parameters.second_swap_key >> 16) as u16,
        high_selector,
    )
}

fn swap_pairs_forward(mut value: u8, key: u16, selector: u8) -> u8 {
    for (pair, key_shift) in [(0_u8, 0_u8), (1, 4), (2, 8), (3, 12)] {
        if selector & (1 << ((key >> key_shift) & 7)) != 0 {
            value = swap_adjacent_bits(value, pair);
        }
    }
    value
}

fn swap_pairs_reverse(mut value: u8, key: u16, selector: u8) -> u8 {
    for (pair, key_shift) in [(0_u8, 12_u8), (1, 8), (2, 4), (3, 0)] {
        if selector & (1 << ((key >> key_shift) & 7)) != 0 {
            value = swap_adjacent_bits(value, pair);
        }
    }
    value
}

fn swap_adjacent_bits(value: u8, pair: u8) -> u8 {
    let bit = pair * 2;
    let low = 1_u8 << bit;
    let high = low << 1;
    (value & !(low | high)) | ((value & low) << 1) | ((value & high) >> 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio_rom() -> Arc<[u8]> {
        let mut bytes = vec![0xff; 0x28000];
        for (index, byte) in bytes[..FIXED_ROM_BYTES].iter_mut().enumerate() {
            *byte = (index as u8).wrapping_mul(37).wrapping_add(11);
        }
        bytes[0x10012] = 0x22;
        bytes[0x14012] = 0x33;
        bytes.into()
    }

    fn synthetic_test_key() -> Cps1QSoundKabukiKey {
        // This is deliberately generated test-only material, not a key for
        // any physical set. Exact Kabuki material is never retained here.
        let mut bytes = [0; CPS1_QSOUND_KABUKI_KEY_BYTES];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = (index as u8).wrapping_mul(17).wrapping_add(3);
        }
        Cps1QSoundKabukiKey::new(bytes)
    }

    #[test]
    fn kabuki_exposes_independent_opcode_and_data_views() {
        let rom = audio_rom();
        let key = synthetic_test_key();
        let views = Cps1QSoundKabukiViews::decode(rom.as_ref(), &key).unwrap();

        assert_eq!(views.fixed_window_len(), FIXED_ROM_BYTES);
        assert_ne!(views.opcode_at(0x0123), views.data_at(0x0123));
    }

    #[test]
    fn z80_bus_maps_raw_banked_rom_split_qram_and_qsound_latches() {
        let rom = audio_rom();
        let key = synthetic_test_key();
        let views = Cps1QSoundKabukiViews::decode(rom.as_ref(), &key).unwrap();
        let mut bus = Cps1QSoundAudioCpuBus::new(rom, views, Cps1QSoundSharedRam::new(), None);

        assert_eq!(bus.read_memory(0x8012).unwrap(), 0x22);
        bus.write_memory(0xd003, 1).unwrap();
        assert_eq!(bus.read_memory(0x8012).unwrap(), 0x33);
        bus.write_memory(0xd003, 0x0f).unwrap();
        assert_eq!(bus.rom_bank, 0);
        assert_eq!(bus.read_memory(0x8012).unwrap(), 0x22);

        bus.write_memory(0xc123, 0x44).unwrap();
        bus.write_memory(0xf123, 0x55).unwrap();
        assert_eq!(bus.read_memory(0xc123).unwrap(), 0x44);
        assert_eq!(bus.read_memory(0xf123).unwrap(), 0x55);
        assert_eq!(bus.read_memory(0xd007).unwrap(), 0x80);

        bus.write_memory(0xd000, 0x12).unwrap();
        bus.write_memory(0xd001, 0x34).unwrap();
        bus.write_memory(0xd002, 0x56).unwrap();
        // Without firmware the silent DSP acknowledges the transaction at once.
        assert_eq!(bus.read_memory(0xd007).unwrap(), 0x80);
        assert_eq!(
            bus.qsound.last_register_write,
            Some(Cps1QSoundRegisterWrite {
                address: 0x56,
                value: 0x1234,
            })
        );
    }

    #[test]
    fn qsound_research_memory_preserves_the_arcade_runtime_send_boundary() {
        fn assert_send<T: Send>() {}

        assert_send::<Cps1QSoundSharedRam>();
        assert_send::<Cps1QSoundMainboardResearch>();
    }

    #[test]
    fn main_68000_and_audio_z80_share_the_low_qram_byte_lanes() {
        let shared_ram = Cps1QSoundSharedRam::new();
        let mainboard = Cps1QSoundMainboardResearch::new(shared_ram.clone());

        // Q-RAM is an eight-bit device on the low half of the 68000 word.
        // High-byte accesses must neither alter nor expose its storage.
        assert_eq!(mainboard.read_qram_main_byte(0, 0), 0xff);
        mainboard.write_qram_main_byte(0, 0, 0x11);
        assert_eq!(shared_ram.audio_read(0, 0), 0x00);
        mainboard.write_qram_main_byte(0, 1, 0x42);
        assert_eq!(mainboard.read_qram_main_byte(0, 1), 0x42);
        assert_eq!(shared_ram.audio_read(0, 0), 0x42);

        shared_ram.audio_write(1, 0x123, 0x7e);
        assert_eq!(mainboard.read_qram_main_byte(1, 0x246), 0xff);
        assert_eq!(mainboard.read_qram_main_byte(1, 0x247), 0x7e);

        let observation = mainboard.shared_ram_observation();
        assert!(observation.main_reads > 0);
        assert!(observation.main_writes > 0);
        assert!(observation.audio_reads > 0);
        assert!(observation.audio_writes > 0);
    }

    #[test]
    fn undersized_audio_region_is_rejected_before_cpu_execution() {
        let error = Cps1QSoundAudioCpuProbe::new(
            "dino",
            Arc::<[u8]>::from(vec![0; MINIMUM_AUDIO_ROM_BYTES - 1]),
            synthetic_test_key(),
        )
        .unwrap_err();

        assert!(error.contains("at least 0x14000 bytes"), "{error}");
    }

    fn synthetic_firmware() -> Cps2QSoundDspFirmware {
        // Zeroed synthetic device region only: never a real DL-1425 dump.
        Cps2QSoundDspFirmware::from_dump_bytes(&vec![0; lgemu_cps2::CPS2_QSOUND_DSP_REGION_BYTES])
            .expect("synthetic firmware region must validate by length")
    }

    #[test]
    fn disconnected_frontend_acknowledges_commands_and_rejects_sample_render() {
        let mut frontend = Cps1QSoundFrontend::new(None);
        assert!(frontend.ready());
        frontend.set_data_high(0x12);
        frontend.set_data_low(0x34);
        frontend.commit(0x56).unwrap();
        assert!(frontend.ready());
        assert_eq!(frontend.status(), 0x80);
        assert_eq!(frontend.command_writes, 1);
        let err = frontend
            .render_samples(&mut [[0; 2]; 1])
            .expect_err("disconnected frontend must fail closed");
        assert!(
            err.contains("without caller-supplied DL-1425 firmware"),
            "{err}"
        );
    }

    #[test]
    fn firmware_connected_frontend_routes_host_commands_through_hle() {
        let firmware = synthetic_firmware();
        let mut frontend =
            Cps1QSoundFrontend::new(Some(Cps2QSoundHle::new(firmware, Arc::from([]))));
        // Shared Capcom HLE boots not-ready until its initialize/refresh path runs.
        assert!(!frontend.ready());
        frontend.render_samples(&mut [[0; 2]; 5]).unwrap();
        assert!(frontend.ready());

        frontend.set_data_high(0x12);
        frontend.set_data_low(0x34);
        frontend.commit(0x56).unwrap();
        assert!(!frontend.ready());
        frontend.render_samples(&mut [[0; 2]; 1]).unwrap();
        assert!(frontend.ready());
        assert!(frontend.hle.is_some());
        assert_eq!(
            frontend.last_register_write,
            Some(Cps1QSoundRegisterWrite {
                address: 0x56,
                value: 0x1234,
            })
        );
    }

    #[test]
    fn probe_with_firmware_exposes_connected_chip_path() {
        let mut probe = Cps1QSoundAudioCpuProbe::new_with_firmware(
            "dino",
            audio_rom(),
            synthetic_test_key(),
            synthetic_firmware(),
            Arc::from(vec![0u8; 0x100]),
        )
        .unwrap();
        assert!(probe.qsound_output_connected());
        // Boot samples bring the DL-1425 HLE to ready without inventing firmware.
        assert!(!probe.qsound_dsp_ready());
        probe.render_qsound_samples(&mut [[0; 2]; 5]).unwrap();
        assert!(probe.qsound_dsp_ready());
    }

    #[test]
    fn probe_without_firmware_rejects_sample_render() {
        let mut probe =
            Cps1QSoundAudioCpuProbe::new("wof", audio_rom(), synthetic_test_key()).unwrap();
        assert!(!probe.qsound_output_connected());
        let err = probe
            .render_qsound_samples(&mut [[0; 2]; 1])
            .expect_err("latch-only probe must fail closed");
        assert!(
            err.contains("without caller-supplied DL-1425 firmware"),
            "{err}"
        );
    }
}
