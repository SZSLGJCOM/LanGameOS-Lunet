//! Generic Neo Geo MVS MC68000 motherboard bus.
//!
//! A production-visible bus can be created only from independently verified
//! cartridge and system-firmware media through [`NeoGeoMvsBoardWiring`]. The
//! generic map keeps BIOS vectors separate from cartridge vectors and rejects
//! protection apertures, all input/output except the one-way sound command,
//! video, timing, and interrupts until those devices have their own board
//! contracts. The Audio/Coin read aperture combines caller-owned raw low-byte
//! inputs with the Z80-owned sound-response high byte.

use std::fmt;
use std::sync::Arc;

use lgemu_m68k::M68kBus;

use crate::{
    MVS_MAIN_BIOS_VISIBLE_BYTES, NeoGeoMvsBoardWiring, NeoGeoMvsExecutableMedia,
    NeoGeoMvsInputPort, NeoGeoMvsPaletteRam, NeoGeoMvsRtc, NeoGeoMvsVectorSource,
    NeoGeoMvsVideoRegisters, board::is_system_control_word_address,
    sound_latch::is_audio_command_word_address,
};

/// First fixed cartridge-program byte visible to the main CPU.
pub const MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS: u32 = 0x0000_0080;
/// Last fixed cartridge-program byte visible to the main CPU.
pub const MVS_MAIN_CPU_FIXED_PROGRAM_END_ADDRESS: u32 = 0x000f_ffff;
/// First byte of the generic banked cartridge-program window.
pub const MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS: u32 = 0x0020_0000;
/// Last byte of the generic banked cartridge-program window.
pub const MVS_MAIN_CPU_BANKED_PROGRAM_END_ADDRESS: u32 = 0x002f_ffff;
/// First physical byte of the 64 KiB main-CPU work RAM.
pub const MVS_MAIN_CPU_WORK_RAM_START_ADDRESS: u32 = 0x0010_0000;
/// Last mirrored byte of the main-CPU work RAM aperture.
pub const MVS_MAIN_CPU_WORK_RAM_END_ADDRESS: u32 = 0x001f_ffff;
/// Physical size of the MVS main-CPU work RAM.
pub const MVS_MAIN_CPU_WORK_RAM_BYTES: usize = 0x1_0000;
/// First byte of the mirrored main BIOS aperture.
pub const MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS: u32 = 0x00c0_0000;
/// Last byte of the mirrored main BIOS aperture.
pub const MVS_MAIN_CPU_MAIN_BIOS_END_ADDRESS: u32 = 0x00cf_ffff;
/// First byte of the MVS save-RAM aperture.
pub const MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS: u32 = 0x00d0_0000;
/// Last mirrored byte of the MVS save-RAM aperture.
pub const MVS_MAIN_CPU_SAVE_RAM_END_ADDRESS: u32 = 0x00df_ffff;
/// Physical size of the MVS save RAM behind the Q6 write gate.
pub const MVS_MAIN_CPU_SAVE_RAM_BYTES: usize = 0x1_0000;
/// First byte of the always-inserted virtual memory-card window.
pub const MVS_MEMORY_CARD_WINDOW_START_ADDRESS: u32 = 0x0080_0000;
/// Last byte of the virtual memory-card window (4 MiB, mirrored).
pub const MVS_MEMORY_CARD_WINDOW_END_ADDRESS: u32 = 0x00bf_ffff;
/// Physical size of the virtual MVS memory card (8-bit, odd-byte lane).
pub const MVS_MEMORY_CARD_BYTES: usize = 0x0800;
/// First byte of the mirrored MVS video-register aperture.
pub const MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS: u32 = 0x003c_0000;
/// Last byte of the mirrored MVS video-register aperture.
pub const MVS_MAIN_CPU_VIDEO_REGISTER_END_ADDRESS: u32 = 0x003d_ffff;
/// First byte of the Player One/Test raw input aperture.
pub const MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS: u32 = 0x0030_0000;
/// Last byte of the Player One/Test raw input aperture.
pub const MVS_MAIN_CPU_PLAYER_ONE_INPUT_END_ADDRESS: u32 = 0x0031_ffff;
/// First byte of the Audio/Coin and sound-response input aperture.
pub const MVS_MAIN_CPU_AUDIO_COIN_INPUT_START_ADDRESS: u32 = 0x0032_0000;
/// Last byte of the Audio/Coin and sound-response input aperture.
pub const MVS_MAIN_CPU_AUDIO_COIN_INPUT_END_ADDRESS: u32 = 0x0033_ffff;
/// First byte of the Player Two raw input aperture.
pub const MVS_MAIN_CPU_PLAYER_TWO_INPUT_START_ADDRESS: u32 = 0x0034_0000;
/// Last byte of the Player Two raw input aperture.
pub const MVS_MAIN_CPU_PLAYER_TWO_INPUT_END_ADDRESS: u32 = 0x0035_ffff;
/// First byte of the System raw input aperture.
pub const MVS_MAIN_CPU_SYSTEM_INPUT_START_ADDRESS: u32 = 0x0038_0000;
/// Last byte of the System raw input aperture.
pub const MVS_MAIN_CPU_SYSTEM_INPUT_END_ADDRESS: u32 = 0x0039_ffff;
/// First byte of the mirrored MVS palette-RAM aperture.
pub const MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS: u32 = 0x0040_0000;
/// Last byte of the mirrored MVS palette-RAM aperture.
pub const MVS_MAIN_CPU_PALETTE_RAM_END_ADDRESS: u32 = 0x007f_ffff;

const RESET_VECTOR_END_ADDRESS: u32 = 0x0000_007f;
const BANK_SELECT_START_ADDRESS: u32 = 0x002f_fff0;
const BANK_SELECT_END_ADDRESS: u32 = 0x002f_ffff;
const PROGRAM_BANK_BYTES: usize = 0x10_0000;

/// Failure while accessing the generic MVS MC68000 bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeoGeoMvsMainCpuBusError {
    MissingMainProgram,
    SyntheticResetVectorUnavailable {
        required: usize,
        available: usize,
    },
    UnalignedAccess {
        operation: &'static str,
        address: u32,
    },
    AddressOverflow {
        address: u32,
        width: u8,
    },
    MotherboardBiosVectorsUnmodeled {
        address: u32,
        width: u8,
    },
    MediaInvariantUnavailable {
        reason: String,
    },
    BoardControlUnavailable {
        reason: String,
    },
    MainBiosReadOutOfBounds {
        address: u32,
        bios_offset: usize,
        bios_bytes: usize,
    },
    ProgramReadOutOfBounds {
        address: u32,
        program_offset: usize,
        program_bytes: usize,
    },
    ProgramWriteDenied {
        address: u32,
        width: u8,
    },
    SystemControlRequiresLowByte {
        address: u32,
    },
    SystemControlRequiresWord {
        address: u32,
    },
    AudioCommandRequiresLowByte {
        address: u32,
    },
    AudioCommandRequiresWord {
        address: u32,
    },
    SaveRamWriteLocked {
        address: u32,
        width: u8,
    },
    VideoRegistersRequireWord {
        operation: &'static str,
        address: u32,
    },
    VideoRegisterUnmodeled {
        address: u32,
        register: u8,
    },
    PaletteRamRequiresWord {
        operation: &'static str,
        address: u32,
    },
    PaletteRamAddressInvalid {
        address: u32,
        bank: usize,
        offset: usize,
    },
    InputRegistersRequireWord {
        operation: &'static str,
        address: u32,
    },
    UnmappedRead {
        address: u32,
        width: u8,
    },
    UnmappedWrite {
        address: u32,
        width: u8,
    },
    BankSelectRequiresWord {
        address: u32,
    },
    InvalidGenericBankSelection {
        value: u16,
        program_bytes: usize,
        requested_offset: usize,
    },
}

impl fmt::Display for NeoGeoMvsMainCpuBusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingMainProgram => {
                formatter.write_str("MVS main-CPU bus requires a non-empty main-program image")
            }
            Self::SyntheticResetVectorUnavailable {
                required,
                available,
            } => write!(
                formatter,
                "synthetic MVS reset-vector fixture requires {required:#x} program bytes but received {available:#x}"
            ),
            Self::UnalignedAccess { operation, address } => write!(
                formatter,
                "unaligned MVS main-CPU {operation} at {address:#010x}"
            ),
            Self::AddressOverflow { address, width } => write!(
                formatter,
                "MVS main-CPU {width}-byte access starting at {address:#010x} overflows the address space"
            ),
            Self::MotherboardBiosVectorsUnmodeled { address, width } => write!(
                formatter,
                "MVS motherboard BIOS vector source is not modeled for {width}-byte access at {address:#010x}"
            ),
            Self::MediaInvariantUnavailable { reason } => {
                write!(
                    formatter,
                    "MVS executable-media invariant is unavailable: {reason}"
                )
            }
            Self::BoardControlUnavailable { reason } => {
                write!(
                    formatter,
                    "MVS shared board control is unavailable: {reason}"
                )
            }
            Self::MainBiosReadOutOfBounds {
                address,
                bios_offset,
                bios_bytes,
            } => write!(
                formatter,
                "MVS main BIOS read at {address:#010x} resolves to firmware byte {bios_offset:#x}, outside its {bios_bytes:#x}-byte image"
            ),
            Self::ProgramReadOutOfBounds {
                address,
                program_offset,
                program_bytes,
            } => write!(
                formatter,
                "MVS main-program read at {address:#010x} resolves to cartridge byte {program_offset:#x}, outside its {program_bytes:#x}-byte image"
            ),
            Self::ProgramWriteDenied { address, width } => write!(
                formatter,
                "MVS program or firmware storage is read-only; rejected {width}-byte write at {address:#010x}"
            ),
            Self::SystemControlRequiresLowByte { address } => write!(
                formatter,
                "MVS system-control byte write at {address:#010x} must target the low data lane"
            ),
            Self::SystemControlRequiresWord { address } => write!(
                formatter,
                "MVS system-control write at {address:#010x} must use one 16-bit latch transaction"
            ),
            Self::AudioCommandRequiresLowByte { address } => write!(
                formatter,
                "MVS audio-command byte write at {address:#010x} must target the low data lane"
            ),
            Self::AudioCommandRequiresWord { address } => write!(
                formatter,
                "MVS audio-command write at {address:#010x} must use one 16-bit command transaction"
            ),
            Self::SaveRamWriteLocked { address, width } => write!(
                formatter,
                "MVS save RAM write gate is closed; rejected {width}-byte write at {address:#010x}"
            ),
            Self::VideoRegistersRequireWord { operation, address } => write!(
                formatter,
                "MVS video-register {operation} at {address:#010x} must use one 16-bit transaction"
            ),
            Self::VideoRegisterUnmodeled { address, register } => write!(
                formatter,
                "MVS video register {register} at {address:#010x} is not modeled"
            ),
            Self::PaletteRamRequiresWord { operation, address } => write!(
                formatter,
                "MVS palette RAM {operation} at {address:#010x} must use one 16-bit transaction"
            ),
            Self::PaletteRamAddressInvalid {
                address,
                bank,
                offset,
            } => write!(
                formatter,
                "MVS palette RAM {address:#010x} resolves outside raw bank {bank} at word {offset:#x}"
            ),
            Self::InputRegistersRequireWord { operation, address } => write!(
                formatter,
                "MVS raw input-register {operation} at {address:#010x} must use one 16-bit read transaction"
            ),
            Self::UnmappedRead { address, width } => write!(
                formatter,
                "unmodeled MVS main-CPU {width}-byte read at {address:#010x}"
            ),
            Self::UnmappedWrite { address, width } => write!(
                formatter,
                "unmodeled MVS main-CPU {width}-byte write at {address:#010x}"
            ),
            Self::BankSelectRequiresWord { address } => write!(
                formatter,
                "MVS generic bank selector does not model byte or longword write at {address:#010x}"
            ),
            Self::InvalidGenericBankSelection {
                value,
                program_bytes,
                requested_offset,
            } => write!(
                formatter,
                "MVS generic bank value {value:#06x} selects cartridge byte {requested_offset:#x}, outside its {program_bytes:#x}-byte main-program image"
            ),
        }
    }
}

impl std::error::Error for NeoGeoMvsMainCpuBusError {}

#[derive(Clone)]
enum MainCpuMedia {
    Bound {
        media: Arc<NeoGeoMvsExecutableMedia>,
        wiring: NeoGeoMvsBoardWiring,
        // `media` is immutable: its P ROM and BIOS apertures are resolved once here instead
        // of two region-map lookups per bus byte. `bios` is `None` when the media has no
        // valid BIOS view; accesses then report the media error as before.
        program: Arc<[u8]>,
        bios: Option<Arc<[u8]>>,
    },
    #[cfg(test)]
    Synthetic {
        main_program: Box<[u8]>,
        cartridge_vectors: bool,
    },
}

/// Generic MC68000 MVS bus. It has no device implementation beyond the
/// explicitly modeled program/RAM/firmware/control apertures.
#[derive(Clone)]
pub struct NeoGeoMvsMainCpuBus {
    media: MainCpuMedia,
    work_ram: Box<[u8]>,
    save_ram: Box<[u8]>,
    /// Always-inserted 2 KiB virtual memory card. Host NVRAM; not part of
    /// [`MainBusState`] / `NEOGEO_STATE_FORMAT`.
    memory_card: Box<[u8]>,
    video_registers: NeoGeoMvsVideoRegisters,
    palette_ram: NeoGeoMvsPaletteRam,
    bank_base: usize,
    halt_requested: bool,
    last_raised_irq: Option<u8>,
    rtc: NeoGeoMvsRtc,
    watchdog_kicked: bool,
    /// kof98 header overlay state (`None` for every other cartridge).
    kof98_overlay: Option<u8>,
    /// Metal Slug X protection device (`None` for every other cartridge).
    mslugx: Option<crate::protection::MslugxProtection>,
    fatfury2: Option<crate::protection::Fatfury2Protection>,
    sma: Option<crate::sma::SmaProtection>,
}

impl fmt::Debug for NeoGeoMvsMainCpuBus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let media_kind = match &self.media {
            MainCpuMedia::Bound { .. } => "bound",
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => "synthetic",
        };
        formatter
            .debug_struct("NeoGeoMvsMainCpuBus")
            .field("media_kind", &media_kind)
            .field("program", &"<redacted>")
            .field("work_ram_bytes", &self.work_ram.len())
            .field("save_ram_bytes", &self.save_ram.len())
            .field("video_registers", &self.video_registers)
            .field("palette_ram", &self.palette_ram)
            .field("bank_base", &format_args!("{:#x}", self.bank_base))
            .field("halt_requested", &self.halt_requested)
            .field("last_raised_irq", &self.last_raised_irq)
            .finish()
    }
}

impl NeoGeoMvsMainCpuBus {
    pub(crate) fn save_runtime(&self) -> MainBusState {
        MainBusState {
            work_ram: self.work_ram.clone(),
            save_ram: self.save_ram.clone(),
            video: self.video_registers.clone(),
            palette: self.palette_ram.clone(),
            bank_base: self.bank_base,
            halt_requested: self.halt_requested,
            last_raised_irq: self.last_raised_irq,
            rtc: self.rtc.clone(),
            watchdog_kicked: self.watchdog_kicked,
            protection: self.protection_state(),
        }
    }

    fn protection_state(&self) -> crate::protection::ProtectionState {
        crate::protection::ProtectionState {
            kof98_overlay: self.kof98_overlay,
            mslugx: self.mslugx.as_ref().map(|device| device.snapshot()),
            fatfury2_shift: self.fatfury2.map(|device| device.shift()),
            sma_rng: self.sma.as_ref().map(|device| device.rng()),
        }
    }

    pub(crate) fn restore_runtime(&mut self, state: MainBusState) -> Result<(), String> {
        let program_bytes = self
            .main_program()
            .map_err(|error| error.to_string())?
            .len();
        let valid_bank = if self.sma.is_some() {
            // SMA bank tables are not megabyte aligned.
            state.bank_base >= PROGRAM_BANK_BYTES && state.bank_base < program_bytes
        } else if program_bytes <= PROGRAM_BANK_BYTES {
            state.bank_base == 0
        } else {
            state.bank_base >= PROGRAM_BANK_BYTES
                && state.bank_base <= 8 * PROGRAM_BANK_BYTES
                && state.bank_base.is_multiple_of(PROGRAM_BANK_BYTES)
                && state.bank_base < program_bytes
        };
        if state.work_ram.len() != self.work_ram.len()
            || state.save_ram.len() != self.save_ram.len()
            || !valid_bank
            || state.last_raised_irq.is_some_and(|irq| irq > 7)
            || !state.video.valid_state()
            || !state.palette.valid_state()
            || !state.rtc.valid_state()
            || !state.protection.matches_devices(&self.protection_state())
        {
            return Err("Invalid NeoGeo main bus state".to_owned());
        }
        self.work_ram = state.work_ram;
        self.save_ram = state.save_ram;
        self.video_registers = state.video;
        self.palette_ram = state.palette;
        self.bank_base = state.bank_base;
        self.halt_requested = state.halt_requested;
        self.last_raised_irq = state.last_raised_irq;
        self.watchdog_kicked = state.watchdog_kicked;
        self.rtc = state.rtc;
        let protection = state.protection;
        self.kof98_overlay = protection.kof98_overlay;
        self.mslugx = protection
            .mslugx
            .map(crate::protection::MslugxProtection::from_snapshot);
        self.fatfury2 = protection
            .fatfury2_shift
            .map(crate::protection::Fatfury2Protection::from_shift);
        if let (Some(sma), Some(rng)) = (self.sma.as_ref(), protection.sma_rng) {
            sma.set_rng(rng);
        }
        Ok(())
    }
    pub(crate) fn rebind_wiring(&mut self, replacement: NeoGeoMvsBoardWiring) {
        match &mut self.media {
            MainCpuMedia::Bound { wiring, .. } => *wiring = replacement,
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => {}
        }
    }
    pub(crate) fn from_board_wiring(
        wiring: &NeoGeoMvsBoardWiring,
    ) -> Result<Self, NeoGeoMvsMainCpuBusError> {
        let media = wiring.media_handle();
        let program = media.main_program_shared().map_err(|error| {
            NeoGeoMvsMainCpuBusError::MediaInvariantUnavailable {
                reason: error.to_string(),
            }
        })?;
        let bios = media.main_bios_shared().ok();
        let bank_base = initial_bank_base(program.len());
        Ok(Self {
            media: MainCpuMedia::Bound {
                media,
                wiring: wiring.clone(),
                program,
                bios,
            },
            work_ram: vec![0; MVS_MAIN_CPU_WORK_RAM_BYTES].into_boxed_slice(),
            save_ram: vec![0; MVS_MAIN_CPU_SAVE_RAM_BYTES].into_boxed_slice(),
            memory_card: vec![0; MVS_MEMORY_CARD_BYTES].into_boxed_slice(),
            video_registers: NeoGeoMvsVideoRegisters::default(),
            palette_ram: NeoGeoMvsPaletteRam::default(),
            bank_base,
            halt_requested: false,
            last_raised_irq: None,
            rtc: NeoGeoMvsRtc::default(),
            watchdog_kicked: false,
            kof98_overlay: crate::protection::has_kof98_overlay(
                wiring.media().cartridge().selected_set_id(),
            )
            .then_some(0),
            mslugx: crate::protection::has_mslugx_protection(
                wiring.media().cartridge().selected_set_id(),
            )
            .then(crate::protection::MslugxProtection::default),
            fatfury2: crate::protection::has_fatfury2_protection(
                wiring.media().cartridge().selected_set_id(),
            )
            .then(crate::protection::Fatfury2Protection::default),
            sma: crate::sma::sma_kind(wiring.media().cartridge().selected_set_id())
                .map(crate::sma::SmaProtection::new),
        })
    }

    #[cfg(test)]
    pub(crate) fn without_bios(main_program: Vec<u8>) -> Result<Self, NeoGeoMvsMainCpuBusError> {
        Self::synthetic(main_program, false)
    }

    #[cfg(test)]
    fn synthetic_reset_vectors(main_program: Vec<u8>) -> Result<Self, NeoGeoMvsMainCpuBusError> {
        Self::synthetic(main_program, true)
    }

    #[cfg(test)]
    fn synthetic(
        main_program: Vec<u8>,
        cartridge_vectors: bool,
    ) -> Result<Self, NeoGeoMvsMainCpuBusError> {
        if main_program.is_empty() {
            return Err(NeoGeoMvsMainCpuBusError::MissingMainProgram);
        }
        if cartridge_vectors && main_program.len() < 8 {
            return Err(NeoGeoMvsMainCpuBusError::SyntheticResetVectorUnavailable {
                required: 8,
                available: main_program.len(),
            });
        }
        let bank_base = initial_bank_base(main_program.len());
        Ok(Self {
            media: MainCpuMedia::Synthetic {
                main_program: main_program.into_boxed_slice(),
                cartridge_vectors,
            },
            work_ram: vec![0; MVS_MAIN_CPU_WORK_RAM_BYTES].into_boxed_slice(),
            save_ram: vec![0; MVS_MAIN_CPU_SAVE_RAM_BYTES].into_boxed_slice(),
            memory_card: vec![0; MVS_MEMORY_CARD_BYTES].into_boxed_slice(),
            video_registers: NeoGeoMvsVideoRegisters::default(),
            palette_ram: NeoGeoMvsPaletteRam::default(),
            bank_base,
            halt_requested: false,
            last_raised_irq: None,
            rtc: NeoGeoMvsRtc::default(),
            watchdog_kicked: false,
            kof98_overlay: None,
            mslugx: None,
            fatfury2: None,
            sma: None,
        })
    }

    fn read_reset_vector32(&self, address: u32) -> Result<u32, NeoGeoMvsMainCpuBusError> {
        let end = next_address(address, 3, 4)?;
        if address > RESET_VECTOR_END_ADDRESS || end > RESET_VECTOR_END_ADDRESS {
            return Err(NeoGeoMvsMainCpuBusError::MotherboardBiosVectorsUnmodeled {
                address,
                width: 4,
            });
        }
        self.read32(address)
    }

    /// Where a ROM or work-RAM byte lives when no device, protection overlay or bank latch
    /// decodes `address`: nearly all 68000 traffic. `None` sends the access through the full
    /// decode chain, which then yields the same byte or reports the same error.
    #[inline]
    fn memory_aperture(&self, address: u32) -> Option<(&[u8], usize)> {
        if address <= MVS_MAIN_CPU_FIXED_PROGRAM_END_ADDRESS {
            if address < MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS
                || (self.kof98_overlay.is_some() && (0x100..=0x103).contains(&address))
            {
                return None;
            }
            return Some((self.main_program().ok()?, address as usize));
        }
        if address <= MVS_MAIN_CPU_WORK_RAM_END_ADDRESS {
            return Some((&self.work_ram, work_ram_offset(address)?));
        }
        if address <= MVS_MAIN_CPU_BANKED_PROGRAM_END_ADDRESS {
            if self.mslugx.is_some() || self.fatfury2.is_some() || self.sma.is_some() {
                return None;
            }
            let window_offset = (address - MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS) as usize;
            return Some((
                self.main_program().ok()?,
                self.bank_base.checked_add(window_offset)?,
            ));
        }
        if (MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS..=MVS_MAIN_CPU_MAIN_BIOS_END_ADDRESS)
            .contains(&address)
        {
            let offset = ((address - MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS) as usize)
                & (MVS_MAIN_BIOS_VISIBLE_BYTES - 1);
            return Some((self.main_bios().ok()?, offset));
        }
        None
    }

    /// An even-address word of [`Self::memory_aperture`]; both bytes share the aperture.
    #[inline]
    fn read_memory_word_fast(&self, address: u32) -> Option<u16> {
        let (bytes, offset) = self.memory_aperture(address)?;
        let pair = bytes.get(offset..offset.checked_add(2)?)?;
        Some(u16::from_be_bytes([pair[0], pair[1]]))
    }

    fn read_byte(&self, address: u32) -> Result<u8, NeoGeoMvsMainCpuBusError> {
        if let Some(byte) = self
            .memory_aperture(address)
            .and_then(|(bytes, offset)| bytes.get(offset).copied())
        {
            return Ok(byte);
        }
        let word_address = address & !1;
        if let Some(port) = input_port_for_byte_address(address) {
            return Ok(byte_lane(
                self.read_input_word(word_address, port)?,
                address,
            ));
        }
        if let Some(offset) = palette_ram_word_offset(word_address) {
            return Ok(byte_lane(
                self.read_palette_word(word_address, offset)?,
                address,
            ));
        }
        if is_video_register_byte_address(address) {
            // Only the upper byte lane is decoded; LSB-only reads float.
            if address & 1 != 0 {
                return Ok(OPEN_BUS_BYTE);
            }
            let register = video_read_register_index(address)
                .ok_or(NeoGeoMvsMainCpuBusError::UnmappedRead { address, width: 1 })?;
            return Ok((self.read_video_register(address, register)? >> 8) as u8);
        }
        if is_open_bus_address(address) {
            return Ok(OPEN_BUS_BYTE);
        }
        if address <= RESET_VECTOR_END_ADDRESS {
            return self.vector_byte(address);
        }
        if let Some(word) = self.mslugx_protection_read(word_address) {
            return Ok(byte_lane(word, address));
        }
        if let Some(word) = self.fatfury2_protection_read(word_address) {
            return Ok(byte_lane(word, address));
        }
        if let Some(word) = self.sma.as_ref().and_then(|sma| sma.read(word_address)) {
            return Ok(byte_lane(word, address));
        }
        if let Some(state) = self.kof98_overlay
            && (0x100..=0x103).contains(&address)
            && let Some(word) = crate::protection::kof98_overlay_word(state, word_address)
        {
            return Ok(byte_lane(word, address));
        }
        if (MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS..=MVS_MAIN_CPU_FIXED_PROGRAM_END_ADDRESS)
            .contains(&address)
        {
            return self.program_byte(address, address as usize);
        }
        if let Some(offset) = work_ram_offset(address) {
            return Ok(self.work_ram[offset]);
        }
        if let Some(offset) = save_ram_offset(address) {
            return Ok(self.save_ram[offset]);
        }
        if memory_card_window_contains(address) {
            return Ok(self.read_memory_card_byte(address));
        }
        if (MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS..=MVS_MAIN_CPU_BANKED_PROGRAM_END_ADDRESS)
            .contains(&address)
        {
            let window_offset = (address - MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS) as usize;
            let program_offset = self
                .bank_base
                .checked_add(window_offset)
                .ok_or(NeoGeoMvsMainCpuBusError::AddressOverflow { address, width: 1 })?;
            return self.program_byte(address, program_offset);
        }
        if (MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS..=MVS_MAIN_CPU_MAIN_BIOS_END_ADDRESS)
            .contains(&address)
        {
            let offset = ((address - MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS) as usize)
                & (MVS_MAIN_BIOS_VISIBLE_BYTES - 1);
            return self.main_bios_byte(address, offset);
        }
        Err(NeoGeoMvsMainCpuBusError::UnmappedRead { address, width: 1 })
    }

    fn write_byte(&mut self, address: u32, value: u8) -> Result<(), NeoGeoMvsMainCpuBusError> {
        // Work RAM is decoded by nothing else; most writes land here.
        if let Some(offset) = work_ram_offset(address) {
            self.work_ram[offset] = value;
            return Ok(());
        }
        let word_address = address & !1;
        if let Some(offset) = palette_ram_word_offset(word_address) {
            let current = self.read_palette_word(word_address, offset)?;
            let merged = if address & 1 == 0 {
                (current & 0x00ff) | (u16::from(value) << 8)
            } else {
                (current & 0xff00) | u16::from(value)
            };
            return self.write_palette_word(word_address, offset, merged);
        }
        if is_video_register_byte_address(address) {
            // An MSB-only write drives the same byte on both lanes; LSB-only
            // writes are not decoded by the LSPC.
            if address & 1 != 0 {
                return Ok(());
            }
            let register = video_write_register_index(address)
                .ok_or(NeoGeoMvsMainCpuBusError::UnmappedWrite { address, width: 1 })?;
            return self.write_video_register(
                address,
                register,
                u16::from_be_bytes([value, value]),
            );
        }
        if (MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS..=MVS_MAIN_CPU_PLAYER_ONE_INPUT_END_ADDRESS)
            .contains(&address)
        {
            // Odd bytes kick the watchdog; even bytes are not decoded.
            if address & 1 == 1 {
                self.watchdog_kicked = true;
            }
            return Ok(());
        }
        if (MVS_MAIN_CPU_SYSTEM_INPUT_START_ADDRESS..=MVS_MAIN_CPU_SYSTEM_INPUT_END_ADDRESS)
            .contains(&address)
        {
            // Odd-byte I/O control outputs; only the RTC latch has a
            // consumer (controller select, LEDs and lockouts are cabinet-side).
            if address & 1 == 1 && is_rtc_control_address(address) {
                self.rtc.write_control(value);
            }
            return Ok(());
        }
        // 0x3a0000-0x3bffff reads float, but its writes drive the system latch.
        if is_open_bus_address(address) && !is_system_control_word_address(address & !1) {
            return Ok(());
        }
        if let Some(offset) = work_ram_offset(address) {
            self.work_ram[offset] = value;
            return Ok(());
        }
        if let Some(offset) = save_ram_offset(address) {
            return self.write_save_ram_byte(offset, value);
        }
        if memory_card_window_contains(address) {
            self.write_memory_card_byte(address, value);
            return Ok(());
        }
        if address & 1 == 0 && is_audio_command_word_address(address) {
            // REG_SOUND is decoded on the upper byte lane only.
            return self.publish_audio_command(address, value);
        }
        if address & 1 == 1 && is_audio_command_word_address(address - 1) {
            return Ok(());
        }
        if address & 1 == 1 && is_system_control_word_address(address - 1) {
            return self.write_system_control_low_byte(address, value);
        }
        if address & 1 == 0 && is_system_control_word_address(address) {
            // The system latch is wired to the lower byte lane only.
            return Ok(());
        }
        if let Some(sma) = self.sma.as_ref()
            && word_address == sma.bank_select_address()
        {
            // write16smo: only the low byte lane reaches the selector.
            let data = if address & 1 == 0 {
                0
            } else {
                u16::from(value)
            };
            return self.select_sma_program_bank(data);
        }
        if let Some(protection) = self.fatfury2.as_mut()
            && (crate::protection::FATFURY2_PROTECTION_START
                ..=crate::protection::FATFURY2_PROTECTION_END)
                .contains(&word_address)
        {
            let data = if address & 1 == 0 {
                u16::from(value) << 8
            } else {
                u16::from(value)
            };
            protection.write(word_address, data);
            return Ok(());
        }
        if (BANK_SELECT_START_ADDRESS..=BANK_SELECT_END_ADDRESS).contains(&address) {
            // The selector latches D0-D2; an MSB-only write leaves them low.
            let lanes = if address & 1 == 0 { 0 } else { value };
            return self.select_generic_program_bank(u16::from(lanes));
        }
        if let Some(protection) = self.mslugx.as_mut()
            && (crate::protection::MSLUGX_PROTECTION_START
                ..=crate::protection::MSLUGX_PROTECTION_END)
                .contains(&word_address)
        {
            let data = if address & 1 == 0 {
                u16::from(value) << 8
            } else {
                u16::from(value)
            };
            protection.write(word_address, data);
            return Ok(());
        }
        if let Some(state) = self.kof98_overlay
            && word_address == crate::protection::KOF98_PROTECTION_WRITE_ADDRESS
        {
            let data = if address & 1 == 0 {
                u16::from(value) << 8
            } else {
                u16::from(value)
            };
            self.kof98_overlay = Some(crate::protection::kof98_overlay_write(state, data));
            return Ok(());
        }
        if is_program_or_firmware_address(address) {
            // ROM chip selects ignore the write strobe.
            return Ok(());
        }
        Err(NeoGeoMvsMainCpuBusError::UnmappedWrite { address, width: 1 })
    }

    fn read16(&self, address: u32) -> Result<u16, NeoGeoMvsMainCpuBusError> {
        ensure_even("halfword read", address)?;
        if let Some(word) = self.read_memory_word_fast(address) {
            return Ok(word);
        }
        if let Some(register) = video_read_register_index(address) {
            return self.read_video_register(address, register);
        }
        if let Some(port) = input_port_for_word_address(address) {
            return self.read_input_word(address, port);
        }
        if let Some(offset) = palette_ram_word_offset(address) {
            return self.read_palette_word(address, offset);
        }
        if let Some(word) = self.mslugx_protection_read(address) {
            return Ok(word);
        }
        if let Some(word) = self.fatfury2_protection_read(address) {
            return Ok(word);
        }
        if let Some(word) = self.sma.as_ref().and_then(|sma| sma.read(address)) {
            return Ok(word);
        }
        let low_address = next_address(address, 1, 2)?;
        Ok(u16::from_be_bytes([
            self.read_byte(address)?,
            self.read_byte(low_address)?,
        ]))
    }

    fn read32(&self, address: u32) -> Result<u32, NeoGeoMvsMainCpuBusError> {
        ensure_even("longword read", address)?;
        let low_address = next_address(address, 2, 4)?;
        Ok((u32::from(self.read16(address)?) << 16) | u32::from(self.read16(low_address)?))
    }

    fn write16(&mut self, address: u32, value: u16) -> Result<(), NeoGeoMvsMainCpuBusError> {
        ensure_even("halfword write", address)?;
        if let Some(offset) = work_ram_offset(address) {
            // Even address: both bytes are in the same work-RAM mirror.
            let [high, low] = value.to_be_bytes();
            self.work_ram[offset] = high;
            self.work_ram[offset + 1] = low;
            return Ok(());
        }
        let low_address = next_address(address, 1, 2)?;
        if is_audio_command_word_address(address) {
            return self.publish_audio_command(address, (value >> 8) as u8);
        }
        if let Some(register) = video_write_register_index(address) {
            return self.write_video_register(address, register, value);
        }
        if let Some(offset) = palette_ram_word_offset(address) {
            return self.write_palette_word(address, offset, value);
        }
        if save_ram_offset(address).is_some() {
            return self.write_save_ram_word(address, low_address, value);
        }
        if let Some(protection) = self.mslugx.as_mut()
            && (crate::protection::MSLUGX_PROTECTION_START
                ..=crate::protection::MSLUGX_PROTECTION_END)
                .contains(&address)
        {
            protection.write(address, value);
            return Ok(());
        }
        if let Some(protection) = self.fatfury2.as_mut()
            && (crate::protection::FATFURY2_PROTECTION_START
                ..=crate::protection::FATFURY2_PROTECTION_END)
                .contains(&address)
        {
            protection.write(address, value);
            return Ok(());
        }
        if self
            .sma
            .as_ref()
            .is_some_and(|sma| address == sma.bank_select_address())
        {
            return self.select_sma_program_bank(value);
        }
        if is_system_control_word_address(address) {
            return self.write_system_control_word(address, value);
        }
        if (BANK_SELECT_START_ADDRESS..=BANK_SELECT_END_ADDRESS).contains(&address)
            && (BANK_SELECT_START_ADDRESS..=BANK_SELECT_END_ADDRESS).contains(&low_address)
        {
            return self.select_generic_program_bank(value);
        }

        let [high, low] = value.to_be_bytes();
        self.write_byte(address, high)?;
        self.write_byte(low_address, low)
    }

    fn write32(&mut self, address: u32, value: u32) -> Result<(), NeoGeoMvsMainCpuBusError> {
        ensure_even("longword write", address)?;
        let low_address = next_address(address, 2, 4)?;
        self.write16(address, (value >> 16) as u16)?;
        self.write16(low_address, value as u16)
    }

    /// Metal Slug X protection read at `word_address`, if that device is
    /// fitted and decodes it.
    fn mslugx_protection_read(&self, word_address: u32) -> Option<u16> {
        let protection = self.mslugx.as_ref()?;
        if !(crate::protection::MSLUGX_PROTECTION_START..=crate::protection::MSLUGX_PROTECTION_END)
            .contains(&word_address)
        {
            return None;
        }
        Some(protection.read(
            |address| self.program_byte(address, address as usize).unwrap_or(0xff),
            |address| {
                work_ram_offset(address)
                    .map(|offset| {
                        u16::from_be_bytes([self.work_ram[offset], self.work_ram[offset + 1]])
                    })
                    .unwrap_or(0)
            },
        ))
    }

    /// Fatal Fury 2 PRO-CT0 read at `word_address`, if fitted and decoded.
    fn fatfury2_protection_read(&self, word_address: u32) -> Option<u16> {
        let protection = self.fatfury2.as_ref()?;
        (crate::protection::FATFURY2_PROTECTION_START..=crate::protection::FATFURY2_PROTECTION_END)
            .contains(&word_address)
            .then(|| protection.read(word_address))
    }

    fn vector_byte(&self, address: u32) -> Result<u8, NeoGeoMvsMainCpuBusError> {
        match self.vector_source()? {
            NeoGeoMvsVectorSource::SystemFirmware => self.main_bios_byte(address, address as usize),
            NeoGeoMvsVectorSource::Cartridge => self.program_byte(address, address as usize),
        }
    }

    fn vector_source(&self) -> Result<NeoGeoMvsVectorSource, NeoGeoMvsMainCpuBusError> {
        match &self.media {
            MainCpuMedia::Bound { wiring, .. } => Ok(wiring.vector_source()),
            #[cfg(test)]
            MainCpuMedia::Synthetic {
                cartridge_vectors, ..
            } => {
                if *cartridge_vectors {
                    Ok(NeoGeoMvsVectorSource::Cartridge)
                } else {
                    Err(NeoGeoMvsMainCpuBusError::MotherboardBiosVectorsUnmodeled {
                        address: 0,
                        width: 1,
                    })
                }
            }
        }
    }

    fn write_system_control_word(
        &self,
        address: u32,
        value: u16,
    ) -> Result<(), NeoGeoMvsMainCpuBusError> {
        match &self.media {
            MainCpuMedia::Bound { wiring, .. } => wiring
                .write_system_control_word(address, value)
                .map_err(|error| NeoGeoMvsMainCpuBusError::BoardControlUnavailable {
                    reason: error.to_string(),
                }),
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => {
                Err(NeoGeoMvsMainCpuBusError::UnmappedWrite { address, width: 2 })
            }
        }
    }

    fn write_system_control_low_byte(
        &self,
        address: u32,
        value: u8,
    ) -> Result<(), NeoGeoMvsMainCpuBusError> {
        match &self.media {
            MainCpuMedia::Bound { wiring, .. } => wiring
                .write_system_control_low_byte(address, value)
                .map_err(|error| NeoGeoMvsMainCpuBusError::BoardControlUnavailable {
                    reason: error.to_string(),
                }),
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => {
                Err(NeoGeoMvsMainCpuBusError::UnmappedWrite { address, width: 1 })
            }
        }
    }

    fn publish_audio_command(
        &self,
        _address: u32,
        value: u8,
    ) -> Result<(), NeoGeoMvsMainCpuBusError> {
        match &self.media {
            MainCpuMedia::Bound { wiring, .. } => {
                wiring.publish_audio_command(value);
                Ok(())
            }
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => Err(NeoGeoMvsMainCpuBusError::UnmappedWrite {
                address: _address,
                width: 1,
            }),
        }
    }

    fn write_save_ram_byte(
        &mut self,
        offset: usize,
        value: u8,
    ) -> Result<(), NeoGeoMvsMainCpuBusError> {
        if !self.save_ram_write_enabled() {
            // The write-protect latch gates the RAM write strobe silently.
            return Ok(());
        }
        self.save_ram[offset] = value;
        Ok(())
    }

    fn write_save_ram_word(
        &mut self,
        address: u32,
        low_address: u32,
        value: u16,
    ) -> Result<(), NeoGeoMvsMainCpuBusError> {
        if !self.save_ram_write_enabled() {
            return Ok(());
        }
        let high_offset = save_ram_offset(address)
            .ok_or(NeoGeoMvsMainCpuBusError::UnmappedWrite { address, width: 2 })?;
        let low_offset = save_ram_offset(low_address)
            .ok_or(NeoGeoMvsMainCpuBusError::UnmappedWrite { address, width: 2 })?;
        let [high, low] = value.to_be_bytes();
        self.save_ram[high_offset] = high;
        self.save_ram[low_offset] = low;
        Ok(())
    }

    fn save_ram_write_enabled(&self) -> bool {
        match &self.media {
            MainCpuMedia::Bound { wiring, .. } => {
                wiring.system_control_snapshot().save_ram_write_enabled
            }
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => false,
        }
    }

    fn read_video_register(
        &self,
        address: u32,
        register: u8,
    ) -> Result<u16, NeoGeoMvsMainCpuBusError> {
        self.video_registers
            .read_register(register)
            .ok_or(NeoGeoMvsMainCpuBusError::VideoRegisterUnmodeled { address, register })
    }

    fn write_video_register(
        &mut self,
        address: u32,
        register: u8,
        value: u16,
    ) -> Result<(), NeoGeoMvsMainCpuBusError> {
        if self.video_registers.write_register(register, value) {
            Ok(())
        } else {
            Err(NeoGeoMvsMainCpuBusError::VideoRegisterUnmodeled { address, register })
        }
    }

    fn read_palette_word(
        &self,
        address: u32,
        offset: usize,
    ) -> Result<u16, NeoGeoMvsMainCpuBusError> {
        let bank = self.current_palette_bank();
        self.palette_ram.read(bank, offset).ok_or(
            NeoGeoMvsMainCpuBusError::PaletteRamAddressInvalid {
                address,
                bank,
                offset,
            },
        )
    }

    fn write_palette_word(
        &mut self,
        address: u32,
        offset: usize,
        value: u16,
    ) -> Result<(), NeoGeoMvsMainCpuBusError> {
        let bank = self.current_palette_bank();
        if self.palette_ram.write(bank, offset, value) {
            Ok(())
        } else {
            Err(NeoGeoMvsMainCpuBusError::PaletteRamAddressInvalid {
                address,
                bank,
                offset,
            })
        }
    }

    fn current_palette_bank(&self) -> usize {
        match &self.media {
            MainCpuMedia::Bound { wiring, .. } => {
                usize::from(wiring.system_control_snapshot().palette_bank)
            }
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => 0,
        }
    }

    fn read_input_word(
        &self,
        _address: u32,
        port: NeoGeoMvsInputPort,
    ) -> Result<u16, NeoGeoMvsMainCpuBusError> {
        match &self.media {
            MainCpuMedia::Bound { wiring, .. } => {
                let input = wiring.input_word(port);
                if port == NeoGeoMvsInputPort::AudioCoin {
                    let rtc_bits =
                        (u16::from(self.rtc.data_out()) << 7) | (u16::from(self.rtc.tp()) << 6);
                    Ok(
                        (input & 0x003f)
                            | rtc_bits
                            | (u16::from(wiring.read_audio_response()) << 8),
                    )
                } else {
                    Ok(input)
                }
            }
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => Err(NeoGeoMvsMainCpuBusError::UnmappedRead {
                address: _address,
                width: 2,
            }),
        }
    }

    /// Returns raw generic video-register state. It is intentionally not a
    /// palette, framebuffer, sprite list, or display timing API.
    pub fn video_registers(&self) -> &NeoGeoMvsVideoRegisters {
        &self.video_registers
    }

    /// Advances board-clocked devices (the RTC) by main-CPU cycles.
    /// Returns and clears whether the watchdog was kicked since the last call.
    pub(crate) fn take_watchdog_kick(&mut self) -> bool {
        std::mem::take(&mut self.watchdog_kicked)
    }

    pub(crate) fn advance_devices(&mut self, main_cycles: u64) {
        self.rtc.advance(main_cycles);
    }

    pub fn rtc(&self) -> &NeoGeoMvsRtc {
        &self.rtc
    }

    /// 64 KiB MVS backup SRAM image. The CPU write gate is not applied to this host view.
    pub fn sram_bytes(&self) -> &[u8] {
        &self.save_ram
    }

    pub fn load_sram(&mut self, bytes: &[u8]) -> Result<(), crate::nvram::NeoGeoMvsNvramError> {
        if bytes.len() != MVS_MAIN_CPU_SAVE_RAM_BYTES {
            return Err(crate::nvram::NeoGeoMvsNvramError::InvalidLength {
                what: "SRAM",
                expected: MVS_MAIN_CPU_SAVE_RAM_BYTES,
                actual: bytes.len(),
            });
        }
        self.save_ram.copy_from_slice(bytes);
        Ok(())
    }

    /// 2 KiB virtual memory-card image (odd-byte lane of 0x800000-0xBFFFFF).
    pub fn memory_card_bytes(&self) -> &[u8] {
        &self.memory_card
    }

    pub fn load_memory_card(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), crate::nvram::NeoGeoMvsNvramError> {
        if bytes.len() != MVS_MEMORY_CARD_BYTES {
            return Err(crate::nvram::NeoGeoMvsNvramError::InvalidLength {
                what: "memory card",
                expected: MVS_MEMORY_CARD_BYTES,
                actual: bytes.len(),
            });
        }
        self.memory_card.copy_from_slice(bytes);
        Ok(())
    }

    pub fn rtc_time(&self) -> crate::NeoGeoMvsRtcTime {
        self.rtc.time()
    }

    pub fn rtc_second_phase(&self) -> u64 {
        self.rtc.second_phase()
    }

    pub fn set_rtc_time(
        &mut self,
        time: crate::NeoGeoMvsRtcTime,
    ) -> Result<(), crate::nvram::NeoGeoMvsNvramError> {
        self.set_rtc_datetime(time, 0)
    }

    pub fn set_rtc_datetime(
        &mut self,
        time: crate::NeoGeoMvsRtcTime,
        second_phase: u64,
    ) -> Result<(), crate::nvram::NeoGeoMvsNvramError> {
        self.rtc
            .set_time_and_second_phase(time, second_phase)
            .map_err(|reason| crate::nvram::NeoGeoMvsNvramError::InvalidRtc { reason })
    }

    fn read_memory_card_byte(&self, address: u32) -> u8 {
        memory_card_byte_offset(address)
            .map(|offset| self.memory_card[offset])
            .unwrap_or(OPEN_BUS_BYTE)
    }

    fn write_memory_card_byte(&mut self, address: u32, value: u8) {
        if let Some(offset) = memory_card_byte_offset(address) {
            self.memory_card[offset] = value;
        }
    }

    pub(crate) fn video_registers_mut(&mut self) -> &mut NeoGeoMvsVideoRegisters {
        &mut self.video_registers
    }

    /// Returns raw palette words. It does not expose color conversion,
    /// shadow behavior, or a rendering API.
    pub fn palette_ram(&self) -> &NeoGeoMvsPaletteRam {
        &self.palette_ram
    }

    /// Generic cartridges decode D0-D2. Like the hardware (and MAME's
    /// generic board), a selection past the image falls back to the first
    /// banked megabyte; single-megabyte images have no bank switching.
    fn select_generic_program_bank(&mut self, value: u16) -> Result<(), NeoGeoMvsMainCpuBusError> {
        let bank = usize::from(value & 0x0007);
        let program_bytes = self.main_program()?.len();
        if program_bytes <= PROGRAM_BANK_BYTES {
            return Ok(());
        }
        let requested_offset = (bank + 1) * PROGRAM_BANK_BYTES;
        self.bank_base = if requested_offset < program_bytes {
            requested_offset
        } else {
            PROGRAM_BANK_BYTES
        };
        Ok(())
    }

    /// NEO-SMA selector: an unscrambled table entry; an out-of-image entry
    /// leaves the current bank in place.
    fn select_sma_program_bank(&mut self, value: u16) -> Result<(), NeoGeoMvsMainCpuBusError> {
        let program_bytes = self.main_program()?.len();
        if let Some(sma) = self.sma.as_ref() {
            let base = sma.bank_base(value);
            if base < program_bytes {
                self.bank_base = base;
            }
        }
        Ok(())
    }

    fn main_program(&self) -> Result<&[u8], NeoGeoMvsMainCpuBusError> {
        match &self.media {
            MainCpuMedia::Bound { program, .. } => Ok(program),
            #[cfg(test)]
            MainCpuMedia::Synthetic { main_program, .. } => Ok(main_program),
        }
    }

    fn main_bios(&self) -> Result<&[u8], NeoGeoMvsMainCpuBusError> {
        match &self.media {
            MainCpuMedia::Bound {
                bios: Some(bios), ..
            } => Ok(bios),
            MainCpuMedia::Bound { media, .. } => media.main_bios_bytes().map_err(|error| {
                NeoGeoMvsMainCpuBusError::MediaInvariantUnavailable {
                    reason: error.to_string(),
                }
            }),
            #[cfg(test)]
            MainCpuMedia::Synthetic { .. } => {
                Err(NeoGeoMvsMainCpuBusError::MotherboardBiosVectorsUnmodeled {
                    address: 0,
                    width: 1,
                })
            }
        }
    }

    fn program_byte(
        &self,
        address: u32,
        program_offset: usize,
    ) -> Result<u8, NeoGeoMvsMainCpuBusError> {
        let program = self.main_program()?;
        program.get(program_offset).copied().ok_or(
            NeoGeoMvsMainCpuBusError::ProgramReadOutOfBounds {
                address,
                program_offset,
                program_bytes: program.len(),
            },
        )
    }

    fn main_bios_byte(
        &self,
        address: u32,
        bios_offset: usize,
    ) -> Result<u8, NeoGeoMvsMainCpuBusError> {
        let bios = self.main_bios()?;
        bios.get(bios_offset)
            .copied()
            .ok_or(NeoGeoMvsMainCpuBusError::MainBiosReadOutOfBounds {
                address,
                bios_offset,
                bios_bytes: bios.len(),
            })
    }
}

/// Runtime snapshot for `LGNEOST1` / `LGNEORS1`. The 2 KiB virtual memory
/// card is intentionally omitted so this field layout stays unchanged.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct MainBusState {
    #[serde(deserialize_with = "langameos_codec::serde_bounded::boxed::<_, _, 65536>")]
    work_ram: Box<[u8]>,
    #[serde(deserialize_with = "langameos_codec::serde_bounded::boxed::<_, _, 65536>")]
    save_ram: Box<[u8]>,
    video: NeoGeoMvsVideoRegisters,
    palette: NeoGeoMvsPaletteRam,
    bank_base: usize,
    halt_requested: bool,
    last_raised_irq: Option<u8>,
    rtc: NeoGeoMvsRtc,
    watchdog_kicked: bool,
    protection: crate::protection::ProtectionState,
}

/// The 68000 drives only A1-A23: the top address byte never reaches the MVS
/// decoders, so (for example) `0x3f0f_0fd8` reads cartridge ROM at
/// `0x0f_0fd8`. Several cartridges (kof94, fatfury3, rbff1, samsho4) rely on it.
const M68K_ADDRESS_BUS_MASK: u32 = 0x00ff_ffff;

impl M68kBus for NeoGeoMvsMainCpuBus {
    fn read8(&self, address: u32) -> Result<u8, String> {
        self.read_byte(address & M68K_ADDRESS_BUS_MASK)
            .map_err(|error| error.to_string())
    }

    fn read16(&self, address: u32) -> Result<u16, String> {
        Self::read16(self, address & M68K_ADDRESS_BUS_MASK).map_err(|error| error.to_string())
    }

    fn read32(&self, address: u32) -> Result<u32, String> {
        Self::read32(self, address & M68K_ADDRESS_BUS_MASK).map_err(|error| error.to_string())
    }

    fn read_reset_supervisor32(&self, address: u32) -> Result<u32, String> {
        self.read_reset_vector32(address)
            .map_err(|error| error.to_string())
    }

    fn write8(&mut self, address: u32, value: u8) -> Result<(), String> {
        self.write_byte(address & M68K_ADDRESS_BUS_MASK, value)
            .map_err(|error| error.to_string())
    }

    fn write16(&mut self, address: u32, value: u16) -> Result<(), String> {
        Self::write16(self, address & M68K_ADDRESS_BUS_MASK, value)
            .map_err(|error| error.to_string())
    }

    fn write32(&mut self, address: u32, value: u32) -> Result<(), String> {
        Self::write32(self, address & M68K_ADDRESS_BUS_MASK, value)
            .map_err(|error| error.to_string())
    }

    fn halt_requested(&self) -> bool {
        self.halt_requested
    }

    fn set_halt_requested(&mut self, halted: bool) {
        self.halt_requested = halted;
    }

    fn raise_irq_pending(&mut self, level: u8) {
        self.last_raised_irq = Some(level.clamp(1, 7));
    }
}

fn initial_bank_base(program_bytes: usize) -> usize {
    if program_bytes > PROGRAM_BANK_BYTES {
        PROGRAM_BANK_BYTES
    } else {
        0
    }
}

fn ensure_even(operation: &'static str, address: u32) -> Result<(), NeoGeoMvsMainCpuBusError> {
    if address & 1 == 0 {
        Ok(())
    } else {
        Err(NeoGeoMvsMainCpuBusError::UnalignedAccess { operation, address })
    }
}

fn next_address(address: u32, increment: u32, width: u8) -> Result<u32, NeoGeoMvsMainCpuBusError> {
    address
        .checked_add(increment)
        .ok_or(NeoGeoMvsMainCpuBusError::AddressOverflow { address, width })
}

fn work_ram_offset(address: u32) -> Option<usize> {
    if !(MVS_MAIN_CPU_WORK_RAM_START_ADDRESS..=MVS_MAIN_CPU_WORK_RAM_END_ADDRESS).contains(&address)
    {
        return None;
    }
    Some(
        ((address - MVS_MAIN_CPU_WORK_RAM_START_ADDRESS) as usize)
            & (MVS_MAIN_CPU_WORK_RAM_BYTES - 1),
    )
}

fn save_ram_offset(address: u32) -> Option<usize> {
    if !(MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS..=MVS_MAIN_CPU_SAVE_RAM_END_ADDRESS).contains(&address)
    {
        return None;
    }
    Some(
        ((address - MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS) as usize)
            & (MVS_MAIN_CPU_SAVE_RAM_BYTES - 1),
    )
}

fn is_program_or_firmware_address(address: u32) -> bool {
    address <= RESET_VECTOR_END_ADDRESS
        || (MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS..=MVS_MAIN_CPU_FIXED_PROGRAM_END_ADDRESS)
            .contains(&address)
        || (MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS..=MVS_MAIN_CPU_BANKED_PROGRAM_END_ADDRESS)
            .contains(&address)
        || (MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS..=MVS_MAIN_CPU_MAIN_BIOS_END_ADDRESS)
            .contains(&address)
}

/// `REG_RTCCTRL`: word offsets 0x28-0x2f of the mirrored 0x380000 block.
fn is_rtc_control_address(address: u32) -> bool {
    ((address & 0xff) >> 1) & 0x78 == 0x28
}

fn is_video_register_byte_address(address: u32) -> bool {
    (MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS..=MVS_MAIN_CPU_VIDEO_REGISTER_END_ADDRESS)
        .contains(&address)
}

fn video_read_register_index(address: u32) -> Option<u8> {
    if address & 1 != 0 || !is_video_register_byte_address(address) {
        return None;
    }
    Some((((address - MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS) & 0x0007) >> 1) as u8)
}

fn video_write_register_index(address: u32) -> Option<u8> {
    if address & 1 != 0 || !is_video_register_byte_address(address) {
        return None;
    }
    Some((((address - MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS) & 0x000f) >> 1) as u8)
}

fn input_port_for_byte_address(address: u32) -> Option<NeoGeoMvsInputPort> {
    input_port_for_word_address(address & !1)
}

fn input_port_for_word_address(address: u32) -> Option<NeoGeoMvsInputPort> {
    if address & 1 != 0 {
        return None;
    }
    if (MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS..=MVS_MAIN_CPU_PLAYER_ONE_INPUT_END_ADDRESS)
        .contains(&address)
    {
        return Some(if address & 0x80 == 0 {
            NeoGeoMvsInputPort::PlayerOne
        } else {
            NeoGeoMvsInputPort::Test
        });
    }
    if (MVS_MAIN_CPU_AUDIO_COIN_INPUT_START_ADDRESS..=MVS_MAIN_CPU_AUDIO_COIN_INPUT_END_ADDRESS)
        .contains(&address)
    {
        return Some(NeoGeoMvsInputPort::AudioCoin);
    }
    if (MVS_MAIN_CPU_PLAYER_TWO_INPUT_START_ADDRESS..=MVS_MAIN_CPU_PLAYER_TWO_INPUT_END_ADDRESS)
        .contains(&address)
    {
        return Some(NeoGeoMvsInputPort::PlayerTwo);
    }
    if (MVS_MAIN_CPU_SYSTEM_INPUT_START_ADDRESS..=MVS_MAIN_CPU_SYSTEM_INPUT_END_ADDRESS)
        .contains(&address)
    {
        return Some(NeoGeoMvsInputPort::System);
    }
    None
}

/// Value returned by decoded areas with no driver on the data bus.
const OPEN_BUS_BYTE: u8 = 0xff;

fn byte_lane(word: u16, address: u32) -> u8 {
    if address & 1 == 0 {
        (word >> 8) as u8
    } else {
        word as u8
    }
}

/// Decoded MVS areas with no device driving the bus: the 0x36xxxx and
/// 0x3exxxx gaps, system-latch reads, and the top 2 MiB. The former
/// 0x800000-0xBFFFFF "absent card" window is the always-inserted 2 KiB
/// virtual memory card.
fn is_open_bus_address(address: u32) -> bool {
    matches!(
        address,
        0x0036_0000..=0x0037_ffff
            | 0x003a_0000..=0x003b_ffff
            | 0x003e_0000..=0x003f_ffff
            | 0x00e0_0000..=0x00ff_ffff
    )
}

fn memory_card_window_contains(address: u32) -> bool {
    (MVS_MEMORY_CARD_WINDOW_START_ADDRESS..=MVS_MEMORY_CARD_WINDOW_END_ADDRESS).contains(&address)
}

/// Odd (low) byte of each 16-bit word maps into the 2 KiB card; even-lane
/// accesses are open-bus reads / ignored writes.
fn memory_card_byte_offset(address: u32) -> Option<usize> {
    if !memory_card_window_contains(address) || address & 1 == 0 {
        return None;
    }
    Some(
        (((address - MVS_MEMORY_CARD_WINDOW_START_ADDRESS) >> 1) as usize)
            & (MVS_MEMORY_CARD_BYTES - 1),
    )
}

fn is_palette_ram_byte_address(address: u32) -> bool {
    (MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS..=MVS_MAIN_CPU_PALETTE_RAM_END_ADDRESS)
        .contains(&address)
}

fn palette_ram_word_offset(address: u32) -> Option<usize> {
    if address & 1 != 0 || !is_palette_ram_byte_address(address) {
        return None;
    }
    Some((((address - MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS) & 0x1fff) >> 1) as usize)
}

#[cfg(test)]
mod tests {
    use lgemu_m68k::{Cpu68000Lite, M68kBus};
    use lgemu_z80::Z80Bus;

    use super::{
        MVS_MAIN_CPU_AUDIO_COIN_INPUT_START_ADDRESS, MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS,
        MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS, MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS,
        MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS,
        MVS_MAIN_CPU_PLAYER_TWO_INPUT_START_ADDRESS, MVS_MAIN_CPU_SAVE_RAM_BYTES,
        MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS, MVS_MAIN_CPU_SYSTEM_INPUT_START_ADDRESS,
        MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS, MVS_MAIN_CPU_WORK_RAM_START_ADDRESS,
        NeoGeoMvsMainCpuBus,
    };
    use crate::{
        MVS_AUDIO_BIOS_VISIBLE_BYTES, MVS_MAIN_BIOS_VISIBLE_BYTES,
        MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS, MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS,
        NeoGeoMvsBoardWiring, NeoGeoMvsExecutableMedia, NeoGeoMvsInputSnapshot,
    };

    #[test]
    fn synthetic_reset_vectors_start_the_shared_68000_core_from_fixed_program() {
        let mut program = vec![0; 0x100];
        program[0..4].copy_from_slice(&0x0010_fffe_u32.to_be_bytes());
        program[4..8].copy_from_slice(&MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS.to_be_bytes());
        program[0x80..0x82].copy_from_slice(&0x4e71_u16.to_be_bytes());
        let mut bus = NeoGeoMvsMainCpuBus::synthetic_reset_vectors(program).unwrap();
        let mut cpu = Cpu68000Lite::new(0);

        cpu.apply_reset_vectors(&mut bus).unwrap();

        assert_eq!(cpu.a[7], 0x0010_fffe);
        assert_eq!(cpu.pc, MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS);
        assert_eq!(cpu.step(&mut bus).unwrap(), 4);
        assert_eq!(cpu.pc, MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS + 2);
    }

    #[test]
    fn vectors_remain_bios_owned_outside_the_synthetic_reset_fixture() {
        let bus = NeoGeoMvsMainCpuBus::without_bios(vec![0; 0x100]).unwrap();

        let error = M68kBus::read32(&bus, 0).unwrap_err();

        assert!(error.contains("BIOS vector source is not modeled"));
    }

    #[test]
    fn fixed_program_and_work_ram_use_big_endian_bytes_with_ram_mirroring() {
        let mut program = vec![0; 0x100];
        program[0x80..0x84].copy_from_slice(&0x1234_5678_u32.to_be_bytes());
        let mut bus = NeoGeoMvsMainCpuBus::without_bios(program).unwrap();

        assert_eq!(
            M68kBus::read32(&bus, MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS).unwrap(),
            0x1234_5678
        );
        M68kBus::write16(&mut bus, MVS_MAIN_CPU_WORK_RAM_START_ADDRESS, 0xabcd).unwrap();
        assert_eq!(M68kBus::read16(&bus, 0x0011_0000).unwrap(), 0xabcd);
        M68kBus::write8(&mut bus, 0x001f_ffff, 0x5a).unwrap();
        assert_eq!(M68kBus::read8(&bus, 0x0010_ffff).unwrap(), 0x5a);
    }

    #[test]
    fn generic_bank_window_uses_valid_low_three_bit_selection() {
        let mut program = vec![0; 3 * 0x10_0000];
        for bank in 0..3 {
            program[bank * 0x10_0000..(bank + 1) * 0x10_0000].fill(bank as u8);
        }
        let mut bus = NeoGeoMvsMainCpuBus::without_bios(program).unwrap();

        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS).unwrap(),
            1
        );
        M68kBus::write16(&mut bus, 0x002f_fff0, 0x0001).unwrap();
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS).unwrap(),
            2
        );

        // A selection past the image falls back to the first banked megabyte.
        M68kBus::write16(&mut bus, 0x002f_fff0, 0x0007).unwrap();
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS).unwrap(),
            1
        );
        // Byte writes reach D0-D2 only through the odd (low) lane.
        M68kBus::write8(&mut bus, 0x002f_fff1, 0x01).unwrap();
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS).unwrap(),
            2
        );
        M68kBus::write8(&mut bus, 0x002f_fff0, 0x01).unwrap();
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_BANKED_PROGRAM_START_ADDRESS).unwrap(),
            1
        );
    }

    #[test]
    fn firmware_vectors_and_system_latch_switch_to_cartridge_without_copying_media() {
        let mut main_program = vec![0; 0x10_0000];
        main_program[0..4].copy_from_slice(&0x0010_fffe_u32.to_be_bytes());
        main_program[4..8].copy_from_slice(&MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS.to_be_bytes());
        main_program[0x80..0x82].copy_from_slice(&0x4e71_u16.to_be_bytes());
        let mut main_bios = vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES];
        main_bios[0..4].copy_from_slice(&0x0010_ffee_u32.to_be_bytes());
        main_bios[4..8]
            .copy_from_slice(&(MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS + 0x80).to_be_bytes());
        main_bios[0x80..0x82].copy_from_slice(&0x4e71_u16.to_be_bytes());
        let media = NeoGeoMvsExecutableMedia::synthetic(
            main_program,
            vec![0; 0x01_0000],
            main_bios,
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        let mut bus = wiring.main_cpu_bus().unwrap();
        let mut cpu = Cpu68000Lite::new(0);

        cpu.apply_reset_vectors(&mut bus).unwrap();
        assert_eq!(cpu.a[7], 0x0010_ffee);
        assert_eq!(cpu.pc, MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS + 0x80);
        assert_eq!(cpu.step(&mut bus).unwrap(), 4);
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_MAIN_BIOS_START_ADDRESS + 0x02_0080).unwrap(),
            0x4e71
        );

        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x12,
            1,
        )
        .unwrap();
        assert_eq!(M68kBus::read32(&bus, 0).unwrap(), 0x0010_fffe);

        // BIOS-style byte writes: REG_SWPBIOS (0x3a0003) / REG_SWPROM
        // (0x3a0013). A4 carries the level; the data byte is ignored.
        M68kBus::write8(
            &mut bus,
            MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x03,
            0xff,
        )
        .unwrap();
        assert_eq!(M68kBus::read32(&bus, 0).unwrap(), 0x0010_ffee);
        M68kBus::write8(
            &mut bus,
            MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x13,
            0x00,
        )
        .unwrap();
        assert_eq!(M68kBus::read32(&bus, 0).unwrap(), 0x0010_fffe);
    }

    #[test]
    fn audio_command_and_save_ram_are_lane_and_q6_gated() {
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            vec![0; 0x01_0000],
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        let mut bus = wiring.main_cpu_bus().unwrap();

        // A closed write gate drops the strobe without faulting the CPU.
        M68kBus::write16(&mut bus, MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS, 0xcafe).unwrap();
        M68kBus::write8(&mut bus, MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS + 1, 0x12).unwrap();
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS).unwrap(),
            0
        );

        // REG_SOUND is decoded on the upper data lane (even address).
        M68kBus::write16(&mut bus, MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS, 0xa512).unwrap();
        assert_eq!(wiring.sound_command_snapshot().value, 0xa5);
        assert!(wiring.sound_command_snapshot().pending);
        M68kBus::write8(&mut bus, MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS, 0x3c).unwrap();
        assert_eq!(wiring.sound_command_snapshot().value, 0x3c);
        M68kBus::write8(&mut bus, MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS + 1, 0x77).unwrap();
        assert_eq!(wiring.sound_command_snapshot().value, 0x3c);
        M68kBus::write32(
            &mut bus,
            MVS_MAIN_CPU_AUDIO_COMMAND_START_ADDRESS,
            0x1100_2200,
        )
        .unwrap();
        assert_eq!(wiring.sound_command_snapshot().value, 0x22);

        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x1c,
            1,
        )
        .unwrap();
        assert!(wiring.system_control_snapshot().save_ram_write_enabled);
        M68kBus::write16(&mut bus, MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS, 0xcafe).unwrap();
        assert_eq!(
            M68kBus::read16(
                &bus,
                MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS + MVS_MAIN_CPU_SAVE_RAM_BYTES as u32,
            )
            .unwrap(),
            0xcafe
        );

        M68kBus::write16(&mut bus, MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 12, 0).unwrap();
        M68kBus::write8(&mut bus, MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS, 0).unwrap();
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_SAVE_RAM_START_ADDRESS).unwrap(),
            0xcafe
        );
    }

    #[test]
    fn video_registers_preserve_vram_addressing_and_reject_unsupported_transactions() {
        let mut bus = NeoGeoMvsMainCpuBus::without_bios(vec![0; 0x100]).unwrap();

        M68kBus::write16(&mut bus, MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS, 0xffff).unwrap();
        assert_eq!(bus.video_registers().vram_offset(), 0x87ff);
        M68kBus::write16(&mut bus, MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 4, 1).unwrap();
        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 2,
            0xa1b2,
        )
        .unwrap();
        assert_eq!(bus.video_registers().vram_word(0x87ff), Some(0xa1b2));
        assert_eq!(bus.video_registers().vram_offset(), 0x8000);

        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 0x10,
            0x87ff,
        )
        .unwrap();
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 8).unwrap(),
            0xa1b2
        );
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 4).unwrap(),
            1
        );
        // Register 3 (LSPC mode) stores the auto-animation speed and timer
        // control; reads return the vertical counter chain.
        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 6,
            0x0300,
        )
        .unwrap();
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 6).unwrap() >> 7,
            0x100
        );
        assert_eq!(bus.video_registers().lspc().pending_irq_level(), 3);
        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 0x0c,
            7,
        )
        .unwrap();
        assert_eq!(bus.video_registers().lspc().pending_irq_level(), 0);
        // Longword writes are two word cycles: VRAM address, then data.
        M68kBus::write16(&mut bus, MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 4, 0).unwrap();
        M68kBus::write32(
            &mut bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS,
            0x0010_beef,
        )
        .unwrap();
        assert_eq!(bus.video_registers().vram_word(0x10), Some(0xbeef));
        // MSB-only byte writes drive both lanes; LSB-only accesses float.
        M68kBus::write8(
            &mut bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 4,
            0x01,
        )
        .unwrap();
        assert_eq!(bus.video_registers().vram_modulo(), 0x0101);
        M68kBus::write8(
            &mut bus,
            MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 5,
            0x22,
        )
        .unwrap();
        assert_eq!(bus.video_registers().vram_modulo(), 0x0101);
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 4).unwrap(),
            0x01
        );
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_VIDEO_REGISTER_START_ADDRESS + 5).unwrap(),
            0xff
        );
    }

    #[test]
    fn board_input_snapshot_maps_only_its_generic_word_apertures() {
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            vec![0; 0x01_0000],
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        wiring.set_input_snapshot(NeoGeoMvsInputSnapshot {
            player_one: 0x1234,
            player_two: 0x2345,
            test: 0x3456,
            audio_coin: 0x4567,
            system: 0x5678,
        });
        let mut bus = wiring.main_cpu_bus().unwrap();
        let mut audio_bus = wiring.audio_cpu_bus().unwrap();
        Z80Bus::output_port(&mut audio_bus, 0x4d0c, 0xa5).unwrap();

        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS).unwrap(),
            0x1234
        );
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS + 0x180).unwrap(),
            0x3456
        );
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_AUDIO_COIN_INPUT_START_ADDRESS + 0x1fffe).unwrap(),
            // Bits 6/7 are the RTC TP and DATA OUT lines (both high at power-on).
            0xa5e7
        );
        // Serial RTC commands on REG_RTCCTRL: TIME READ (3), then SHIFT (1)
        // puts the seconds LSB (0) on DATA OUT.
        for command in [3_u8, 1] {
            for bit in 0..4 {
                let data = command >> bit & 1;
                M68kBus::write8(&mut bus, 0x0038_0051, data).unwrap();
                M68kBus::write8(&mut bus, 0x0038_0051, data | 2).unwrap();
            }
            M68kBus::write8(&mut bus, 0x0038_0051, 4).unwrap();
            M68kBus::write8(&mut bus, 0x0038_0051, 0).unwrap();
        }
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_AUDIO_COIN_INPUT_START_ADDRESS + 1).unwrap() & 0xc0,
            0x40
        );
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_PLAYER_TWO_INPUT_START_ADDRESS + 0x100).unwrap(),
            0x2345
        );
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_SYSTEM_INPUT_START_ADDRESS + 0x1fffe).unwrap(),
            0x5678
        );
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS).unwrap(),
            0x12
        );
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS + 1).unwrap(),
            0x34
        );
        // 0x300001 is the watchdog kick; the write has no data consumer.
        M68kBus::write8(&mut bus, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS + 1, 0).unwrap();
        M68kBus::write16(&mut bus, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS, 0).unwrap();
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_PLAYER_ONE_INPUT_START_ADDRESS).unwrap(),
            0x1234
        );
        // I/O control outputs live on the same aperture's odd bytes.
        M68kBus::write32(&mut bus, MVS_MAIN_CPU_SYSTEM_INPUT_START_ADDRESS, 0).unwrap();
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_SYSTEM_INPUT_START_ADDRESS).unwrap(),
            0x5678
        );
    }

    #[test]
    fn q7_selects_raw_palette_ram_banks_without_color_conversion() {
        let media = NeoGeoMvsExecutableMedia::synthetic(
            vec![0; 0x10_0000],
            vec![0; 0x01_0000],
            vec![0; MVS_MAIN_BIOS_VISIBLE_BYTES],
            vec![0; MVS_AUDIO_BIOS_VISIBLE_BYTES],
        )
        .unwrap();
        let wiring = NeoGeoMvsBoardWiring::new(media);
        let mut bus = wiring.main_cpu_bus().unwrap();

        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS + 0x2000,
            0xa1b2,
        )
        .unwrap();
        assert_eq!(bus.palette_ram().word(0, 0), Some(0xa1b2));
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS).unwrap(),
            0xa1b2
        );

        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 0x1e,
            1,
        )
        .unwrap();
        assert_eq!(wiring.system_control_snapshot().palette_bank, 1);
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS).unwrap(),
            0
        );
        M68kBus::write16(
            &mut bus,
            MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS + 0x1ffe,
            0xc3d4,
        )
        .unwrap();
        assert_eq!(bus.palette_ram().word(1, 0x0fff), Some(0xc3d4));

        M68kBus::write16(&mut bus, MVS_MAIN_CPU_SYSTEM_CONTROL_START_ADDRESS + 14, 0).unwrap();
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS).unwrap(),
            0xa1b2
        );
        assert_eq!(
            M68kBus::read8(&bus, MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS + 1).unwrap(),
            0xb2
        );
        M68kBus::write8(&mut bus, MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS, 0x5c).unwrap();
        assert_eq!(
            M68kBus::read16(&bus, MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS).unwrap(),
            0x5cb2
        );
        M68kBus::write32(
            &mut bus,
            MVS_MAIN_CPU_PALETTE_RAM_START_ADDRESS,
            0x1111_2222,
        )
        .unwrap();
        assert_eq!(bus.palette_ram().word(0, 1), Some(0x2222));
    }

    #[test]
    fn program_writes_are_ignored_and_unmodeled_io_is_rejected() {
        let rom_address = MVS_MAIN_CPU_FIXED_PROGRAM_START_ADDRESS + 0x80;
        let mut program = vec![0; rom_address as usize + 0x80];
        program[rom_address as usize] = 0x4e;
        let mut bus = NeoGeoMvsMainCpuBus::without_bios(program).unwrap();

        M68kBus::write16(&mut bus, rom_address, 0x1234).unwrap();
        assert_eq!(M68kBus::read8(&bus, rom_address).unwrap(), 0x4e);
        M68kBus::write8(&mut bus, 0x002f_fff1, 3).unwrap();
        assert_eq!(bus.bank_base, 0);
        assert!(
            M68kBus::read16(&bus, 0x0032_0000)
                .unwrap_err()
                .contains("unmodeled")
        );
    }

    #[test]
    fn persistent_bank_state_requires_an_existing_aligned_rom_window() {
        use super::PROGRAM_BANK_BYTES;
        let mut bus = NeoGeoMvsMainCpuBus::without_bios(vec![0; 2 * PROGRAM_BANK_BYTES]).unwrap();
        for bank in [0, 1, PROGRAM_BANK_BYTES + 1, 2 * PROGRAM_BANK_BYTES] {
            let mut invalid = bus.save_runtime();
            invalid.bank_base = bank;
            assert!(bus.restore_runtime(invalid).is_err());
            assert_eq!(bus.bank_base, PROGRAM_BANK_BYTES);
        }
        bus.restore_runtime(bus.save_runtime()).unwrap();
    }
}
