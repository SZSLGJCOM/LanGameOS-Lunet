//! CPS-2 68000 address bus.
//!
//! Data and opcode ROM views are intentionally separate. Original CPS-2 hardware transforms only
//! instruction fetches; treating the decrypted opcode image as ordinary data changes guest
//! behavior and invalidates save-state determinism.

#[path = "bus_state.rs"]
pub(crate) mod state;

use crate::eeprom::Cps2EepromPort;
use crate::raster::{Cps2RasterScanlineEvents, Cps2RasterTiming};
use crate::regions::CPS2_MAX_MAIN_CPU_BYTES;
use r68k::ram::{AddressBus, AddressSpace, SUPERVISOR_PROGRAM, USER_PROGRAM};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

const ADDRESS_MASK: u32 = 0x00ff_ffff;
const PROGRAM_ROM_START: u32 = 0x000000;
// CPS-2 decodes a four-megabyte 68000 ROM aperture. A smaller admitted program
// image leaves its upper portion electrically undriven instead of exposing an
// unrelated media region through the CPU data bus.
const PROGRAM_ROM_END: u32 = 0x3f_ffff;
const OUTPUT_START: u32 = 0x400000;
const OUTPUT_BYTES: usize = 12;
const QSOUND_SHARED_START: u32 = 0x618000;
const QSOUND_SHARED_END: u32 = 0x619fff;
const QSOUND_SHARED_BYTES: usize = 0x1000;
const NETWORK_RAM_START: u32 = 0x660000;
const NETWORK_RAM_END: u32 = 0x663fff;
const NETWORK_RAM_BYTES: usize = 0x4000;
// CPS-2 maps an additional two-byte RAM cell immediately after the optional
// 16 KiB board RAM. Its board-level purpose is not yet established, but games
// that select the larger window must observe ordinary read/write RAM here.
const AUXILIARY_RAM_START: u32 = 0x664000;
const AUXILIARY_RAM_END: u32 = 0x664001;
const AUXILIARY_RAM_BYTES: usize = 2;
const OBJECT_RAM0_START: u32 = 0x700000;
const OBJECT_RAM1_START: u32 = 0x708000;
const OBJECT_RAM1_MIRROR_END: u32 = 0x70ffff;
const OBJECT_RAM_BYTES: usize = 0x2000;
const CPS_A_START: u32 = 0x800100;
const CPS_A_END: u32 = 0x80013f;
const CPS_A_PALETTE_BASE_OFFSET: u32 = 0x0a;
const CPS_B_START: u32 = 0x800140;
const CPS_B_END: u32 = 0x80017f;
const CPS_B_MULTIPLY_FACTOR_1_OFFSET: usize = 0x00;
const CPS_B_MULTIPLY_FACTOR_2_OFFSET: usize = 0x02;
const CPS_B_MULTIPLY_RESULT_LOW_OFFSET: u32 = 0x04;
const CPS_B_MULTIPLY_RESULT_HIGH_OFFSET: u32 = 0x06;
const CPS_B_PALETTE_CONTROL_OFFSET: usize = 0x30;
const INPUT0_START: u32 = 0x804000;
const INPUT1_START: u32 = 0x804010;
const INPUT2_START: u32 = 0x804020;
const VOLUME_NETWORK_START: u32 = 0x804030;
// The disconnected network and expansion-memory lines remain high, while the
// digital volume encoder powers on at its maximum position: MAME cps2.cpp
// init_digital_volume sets level 39 and cps2_qsound_volume_r returns
// cps2_vol_states[39] = 0xe021 (0xf010 is level 0, the minimum).  An all-high
// open-bus value makes otherwise ordinary CPS-2 software observe a nonexistent
// volume state.
const CPS2_DIGITAL_VOLUME_MAX_STATE: u16 = 0xe021;
const EEPROM_START: u32 = 0x804040;
const STARTUP_RESET_NOP_WRITE_START: u32 = 0x8040a0;
const STARTUP_RESET_NOP_WRITE_END: u32 = 0x8040a1;
const DEVELOPMENT_DIP_START: u32 = 0x8040b0;
const OBJECT_RAM_BANK_START: u32 = 0x8040e0;
const OBJECT_RAM_BANK_END: u32 = 0x8040e1;
const REGISTER_COPY_A_START: u32 = 0x804100;
const REGISTER_COPY_B_START: u32 = 0x804140;
const GFX_RAM_START: u32 = 0x900000;
const GFX_RAM_END: u32 = 0x92ffff;
const GFX_RAM_BYTES: usize = 0x30000;
// qndream deliberately issues four stride-separated writes through the first
// 0x200 bytes after graphics RAM. The board has no mapped storage here; keep
// the observed disconnected write-only aperture separate from unknown MMIO.
const VERIFIED_DISCONNECTED_GFX_WRITE_START: u32 = 0x930000;
const VERIFIED_DISCONNECTED_GFX_WRITE_END: u32 = 0x9301ff;
const GFX_ADDRESS_MASK: usize = 0x3ffff;
const PALETTE_PAGE_BYTES: usize = 0x400;
const PALETTE_PAGES: usize = 6;
const PALETTE_RAM_BYTES: usize = PALETTE_PAGE_BYTES * PALETTE_PAGES;
const WORK_RAM_START: u32 = 0xff0000;
const WORK_RAM_END: u32 = 0xffffff;
const WORK_RAM_BYTES: usize = 0x10000;
// Every currently admitted original CPS-2 layout exposes this entire range as
// work RAM. The top-of-RAM output alias belongs only to Phoenix/dead-board
// maps, which are not an admitted board variant and must not shadow an IRQ
// frame in a standard encrypted board.
const UNMAPPED_ACCESS_SAMPLE_LIMIT: usize = 16;

/// One bounded byte-addressable RAM window shared by the CPS-2 main and
/// audio CPUs. `Clone` deliberately snapshots contents for probe checkpoints;
/// a caller must opt into a live shared handle with `shared_handle`.
///
/// Each byte is an atomic so research sessions can move onto a worker
/// thread (`EmulatorCore: Send`). The board clocks its CPUs serially, so a
/// byte access needs no lock: acquire loads and release stores keep the
/// per-byte ordering a lock gave, without a lock round trip on every Z80 or
/// 68000 access.
pub(crate) struct Cps2QSoundSharedRam {
    bytes: Arc<[AtomicU8]>,
    write_generation: Arc<AtomicU64>,
}

impl std::fmt::Debug for Cps2QSoundSharedRam {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cps2QSoundSharedRam")
            .field("bytes", &self.snapshot().as_slice())
            .finish()
    }
}

impl Clone for Cps2QSoundSharedRam {
    fn clone(&self) -> Self {
        Self::from_snapshot(&self.snapshot())
    }
}

impl Cps2QSoundSharedRam {
    pub(crate) fn new() -> Self {
        Self::from_snapshot(&[0; QSOUND_SHARED_BYTES])
    }

    fn from_snapshot(snapshot: &[u8; QSOUND_SHARED_BYTES]) -> Self {
        Self {
            bytes: snapshot.iter().map(|&byte| AtomicU8::new(byte)).collect(),
            write_generation: Arc::new(AtomicU64::new(0)),
        }
    }

    fn snapshot(&self) -> [u8; QSOUND_SHARED_BYTES] {
        let mut snapshot = [0; QSOUND_SHARED_BYTES];
        for (target, byte) in snapshot.iter_mut().zip(self.bytes.iter()) {
            *target = byte.load(Ordering::Acquire);
        }
        snapshot
    }

    /// Returns another handle to the same physical RAM. This is intentionally
    /// separate from `Clone` so checkpoint construction cannot alias live
    /// machine state.
    pub(crate) fn shared_handle(&self) -> Self {
        Self {
            bytes: Arc::clone(&self.bytes),
            write_generation: Arc::clone(&self.write_generation),
        }
    }

    pub(crate) fn read(&self, offset: usize) -> u8 {
        self.bytes[offset].load(Ordering::Acquire)
    }

    pub(crate) fn get(&self, offset: usize) -> Option<u8> {
        self.bytes
            .get(offset)
            .map(|byte| byte.load(Ordering::Acquire))
    }

    pub(crate) fn write(&self, offset: usize, value: u8) {
        self.bytes[offset].store(value, Ordering::Release);
        self.write_generation.fetch_add(1, Ordering::Release);
    }

    pub(crate) fn write_generation(&self) -> u64 {
        self.write_generation.load(Ordering::Acquire)
    }

    fn copy_contents_from(&self, other: &Self) {
        if Arc::ptr_eq(&self.bytes, &other.bytes) {
            return;
        }
        for (target, byte) in self.bytes.iter().zip(other.snapshot()) {
            target.store(byte, Ordering::Release);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cps2InputPorts {
    pub input0: u16,
    pub input1: u16,
    pub input2: u16,
    pub volume_network: u16,
    pub development_dips: [u8; 3],
}

impl Default for Cps2InputPorts {
    fn default() -> Self {
        Self {
            input0: 0xffff,
            input1: 0xffff,
            input2: 0xffff,
            volume_network: CPS2_DIGITAL_VOLUME_MAX_STATE,
            development_dips: [0xff; 3],
        }
    }
}

/// Bounded evidence collected from one CPS-2 research-bus lifetime.
///
/// The sample list is capped so unimplemented MMIO observation cannot turn
/// malformed guest traffic into an unbounded allocation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Cps2BusAccessDiagnostics {
    pub input0_read_count: u64,
    pub input1_read_count: u64,
    pub input2_read_count: u64,
    /// IN0 reads answered with the paddle or spinner word instead of the joystick word.
    pub analog_input0_read_count: u64,
    pub unmapped_read_count: u64,
    pub unmapped_write_count: u64,
    pub unmapped_access_samples: Vec<Cps2UnmappedBusAccess>,
    pub discarded_open_bus_write_count: u64,
    pub discarded_open_bus_write_samples: Vec<u32>,
}

/// Redacted main-CPU bus regions sampled by test-only diagnostics. The
/// categories expose board topology but never an address, access value, ROM
/// byte, or RAM content.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Cps2ResearchBusCategory {
    ProgramData,
    Output,
    QSoundSharedRam,
    NetworkRam,
    AuxiliaryRam,
    ObjectRam,
    CpsARegisters,
    CpsBRegisters,
    Input0,
    Input1,
    Input2EepromDo,
    VolumeNetwork,
    EepromOutput,
    DevelopmentDip,
    RegisterCopyA,
    RegisterCopyB,
    GraphicsRam,
    WorkRam,
    Unmapped,
}

#[cfg(test)]
impl Cps2ResearchBusCategory {
    const ALL: [Self; 19] = [
        Self::ProgramData,
        Self::Output,
        Self::QSoundSharedRam,
        Self::NetworkRam,
        Self::AuxiliaryRam,
        Self::ObjectRam,
        Self::CpsARegisters,
        Self::CpsBRegisters,
        Self::Input0,
        Self::Input1,
        Self::Input2EepromDo,
        Self::VolumeNetwork,
        Self::EepromOutput,
        Self::DevelopmentDip,
        Self::RegisterCopyA,
        Self::RegisterCopyB,
        Self::GraphicsRam,
        Self::WorkRam,
        Self::Unmapped,
    ];

    const fn index(self) -> usize {
        match self {
            Self::ProgramData => 0,
            Self::Output => 1,
            Self::QSoundSharedRam => 2,
            Self::NetworkRam => 3,
            Self::AuxiliaryRam => 4,
            Self::ObjectRam => 5,
            Self::CpsARegisters => 6,
            Self::CpsBRegisters => 7,
            Self::Input0 => 8,
            Self::Input1 => 9,
            Self::Input2EepromDo => 10,
            Self::VolumeNetwork => 11,
            Self::EepromOutput => 12,
            Self::DevelopmentDip => 13,
            Self::RegisterCopyA => 14,
            Self::RegisterCopyB => 15,
            Self::GraphicsRam => 16,
            Self::WorkRam => 17,
            Self::Unmapped => 18,
        }
    }
}

/// One aggregated redacted address category. Counts are byte-lane accesses,
/// matching the 68000 data-bus interface, and deliberately do not retain an
/// access order or physical address.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cps2ResearchBusCategoryCount {
    pub(crate) category: Cps2ResearchBusCategory,
    pub(crate) count: u64,
}

/// Bounded device-poll facts for the post-privilege window. `input_state_changed`
/// carries only whether a port's observed word changed, never the word itself.
#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Cps2ResearchPostPrivilegeBusFacts {
    pub(crate) read_categories: Vec<Cps2ResearchBusCategoryCount>,
    pub(crate) input_state_changed: [bool; 3],
}

/// Aggregate traffic from the first privilege-vector entry through the current
/// probe lifetime. Unlike the short instruction-window evidence, this keeps
/// only fixed-size counters so a long local-media diagnostic can establish
/// which board regions the guest actually exercises after its startup delays.
#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Cps2ResearchPostPrivilegeLifetimeBusFacts {
    pub(crate) read_categories: Vec<Cps2ResearchBusCategoryCount>,
    pub(crate) write_categories: Vec<Cps2ResearchBusCategoryCount>,
    pub(crate) input_state_changed: [bool; 3],
}

#[cfg(test)]
#[derive(Clone, Default, Eq, PartialEq)]
struct Cps2ResearchPostPrivilegeReadLedger {
    active: bool,
    read_counts: [u64; 19],
    input_state_changed: [bool; 3],
    previous_input_state: [Option<u16>; 3],
}

/// Fixed-size lifecycle aggregate that begins with the bounded post-privilege
/// capture but intentionally remains active after its instruction sample ends.
#[cfg(test)]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Cps2ResearchPostPrivilegeLifetimeBusLedger {
    active: bool,
    read_counts: [u64; 19],
    write_counts: [u64; 19],
    input_state_changed: [bool; 3],
    previous_input_state: [Option<u16>; 3],
}

#[cfg(test)]
impl std::fmt::Debug for Cps2ResearchPostPrivilegeReadLedger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cps2ResearchPostPrivilegeReadLedger")
            .field("active", &self.active)
            .field("read_counts", &self.read_counts)
            .field("input_state_changed", &self.input_state_changed)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
impl Cps2ResearchPostPrivilegeReadLedger {
    fn begin(&mut self) {
        *self = Self {
            active: true,
            ..Self::default()
        };
    }

    fn finish(&mut self) {
        self.active = false;
    }

    fn record_read_category(&mut self, category: Cps2ResearchBusCategory) {
        if self.active {
            let count = &mut self.read_counts[category.index()];
            *count = count.saturating_add(1);
        }
    }

    fn record_input_state(&mut self, port: Cps2InputPort, state: u16) {
        if !self.active {
            return;
        }
        let index = match port {
            Cps2InputPort::Input0 => 0,
            Cps2InputPort::Input1 => 1,
            Cps2InputPort::Input2 => 2,
        };
        if let Some(previous) = self.previous_input_state[index] {
            self.input_state_changed[index] |= previous != state;
        }
        self.previous_input_state[index] = Some(state);
    }

    fn facts(&self) -> Cps2ResearchPostPrivilegeBusFacts {
        Cps2ResearchPostPrivilegeBusFacts {
            read_categories: research_category_counts(&self.read_counts),
            input_state_changed: self.input_state_changed,
        }
    }
}

#[cfg(test)]
impl Cps2ResearchPostPrivilegeLifetimeBusLedger {
    fn begin(&mut self) {
        *self = Self {
            active: true,
            ..Self::default()
        };
    }

    fn record_read_category(&mut self, category: Cps2ResearchBusCategory) {
        if self.active {
            let count = &mut self.read_counts[category.index()];
            *count = count.saturating_add(1);
        }
    }

    fn record_write_category(&mut self, category: Cps2ResearchBusCategory) {
        if self.active {
            let count = &mut self.write_counts[category.index()];
            *count = count.saturating_add(1);
        }
    }

    fn record_input_state(&mut self, port: Cps2InputPort, state: u16) {
        if !self.active {
            return;
        }
        let index = match port {
            Cps2InputPort::Input0 => 0,
            Cps2InputPort::Input1 => 1,
            Cps2InputPort::Input2 => 2,
        };
        if let Some(previous) = self.previous_input_state[index] {
            self.input_state_changed[index] |= previous != state;
        }
        self.previous_input_state[index] = Some(state);
    }

    fn facts(&self) -> Cps2ResearchPostPrivilegeLifetimeBusFacts {
        Cps2ResearchPostPrivilegeLifetimeBusFacts {
            read_categories: research_category_counts(&self.read_counts),
            write_categories: research_category_counts(&self.write_counts),
            input_state_changed: self.input_state_changed,
        }
    }
}

#[cfg(test)]
fn research_category_counts(counts: &[u64; 19]) -> Vec<Cps2ResearchBusCategoryCount> {
    Cps2ResearchBusCategory::ALL
        .into_iter()
        .filter_map(|category| {
            let count = counts[category.index()];
            (count != 0).then_some(Cps2ResearchBusCategoryCount { category, count })
        })
        .collect()
}

/// Test-only write-presence ledger for bounded CPS-2 video-pipeline research.
///
/// Each graphics-RAM byte records only whether it was written and whether any
/// such write carried a nonzero byte. It deliberately retains neither values
/// nor write order, so local-media diagnostics can classify tile-map traffic
/// without exposing ROM or guest-memory contents.
#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Cps2ResearchVideoWriteLedger {
    gfx_write_flags: Box<[u8]>,
    cps_a_byte_writes: u64,
    cps_a_nonzero_byte_writes: u64,
    cps_b_byte_writes: u64,
    cps_b_nonzero_byte_writes: u64,
    object_byte_writes: u64,
    object_nonzero_byte_writes: u64,
}

#[cfg(test)]
impl Default for Cps2ResearchVideoWriteLedger {
    fn default() -> Self {
        Self {
            gfx_write_flags: vec![0; GFX_RAM_BYTES].into_boxed_slice(),
            cps_a_byte_writes: 0,
            cps_a_nonzero_byte_writes: 0,
            cps_b_byte_writes: 0,
            cps_b_nonzero_byte_writes: 0,
            object_byte_writes: 0,
            object_nonzero_byte_writes: 0,
        }
    }
}

#[cfg(test)]
impl Cps2ResearchVideoWriteLedger {
    const WRITTEN: u8 = 1;
    const NONZERO_WRITTEN: u8 = 1 << 1;

    fn record_gfx_write(&mut self, offset: usize, value: u8) {
        let flags = &mut self.gfx_write_flags[offset];
        *flags |= Self::WRITTEN;
        if value != 0 {
            *flags |= Self::NONZERO_WRITTEN;
        }
    }

    fn record_cps_a_write(&mut self, value: u8) {
        self.cps_a_byte_writes = self.cps_a_byte_writes.saturating_add(1);
        self.cps_a_nonzero_byte_writes = self
            .cps_a_nonzero_byte_writes
            .saturating_add(u64::from(value != 0));
    }

    fn record_cps_b_write(&mut self, value: u8) {
        self.cps_b_byte_writes = self.cps_b_byte_writes.saturating_add(1);
        self.cps_b_nonzero_byte_writes = self
            .cps_b_nonzero_byte_writes
            .saturating_add(u64::from(value != 0));
    }

    fn record_object_write(&mut self, value: u8) {
        self.object_byte_writes = self.object_byte_writes.saturating_add(1);
        self.object_nonzero_byte_writes = self
            .object_nonzero_byte_writes
            .saturating_add(u64::from(value != 0));
    }

    pub(crate) fn gfx_byte_was_written(&self, offset: usize) -> bool {
        self.gfx_write_flags
            .get(offset)
            .is_some_and(|flags| flags & Self::WRITTEN != 0)
    }

    pub(crate) fn gfx_byte_was_written_nonzero(&self, offset: usize) -> bool {
        self.gfx_write_flags
            .get(offset)
            .is_some_and(|flags| flags & Self::NONZERO_WRITTEN != 0)
    }

    pub(crate) const fn cps_a_byte_writes(&self) -> u64 {
        self.cps_a_byte_writes
    }

    pub(crate) const fn cps_a_nonzero_byte_writes(&self) -> u64 {
        self.cps_a_nonzero_byte_writes
    }

    pub(crate) const fn cps_b_byte_writes(&self) -> u64 {
        self.cps_b_byte_writes
    }

    pub(crate) const fn cps_b_nonzero_byte_writes(&self) -> u64 {
        self.cps_b_nonzero_byte_writes
    }

    pub(crate) const fn object_byte_writes(&self) -> u64 {
        self.object_byte_writes
    }

    pub(crate) const fn object_nonzero_byte_writes(&self) -> u64 {
        self.object_nonzero_byte_writes
    }
}

/// One bounded sample of a data-bus address not modeled by the CPS-2 probe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2UnmappedBusAccess {
    pub address: u32,
    pub is_write: bool,
}

/// Non-sensitive facts about one exception-vector target view.
///
/// This intentionally excludes the target address and all underlying ROM
/// bytes. It is only for bounded research diagnosis of whether an existing
/// bus view could supply a usable 68000 instruction-fetch target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2ResearchExceptionVectorTargetFacts {
    /// Whether the hidden target satisfies the 68000 word-alignment rule.
    pub word_aligned: bool,
    /// Whether a complete instruction word beginning at the hidden target fits
    /// inside the prepared opcode program image after the CPS-2 24-bit address
    /// mask, independent of alignment.
    pub instruction_word_in_program_image: bool,
}

/// Non-sensitive facts about the current target of one 68000 opcode fetch.
///
/// This intentionally excludes the target address, opcode, and all underlying
/// program bytes. It lets a research caller associate a retained
/// last-instruction context with the subsequent fetch state without changing
/// the selected opcode view, retrying a fault, or emulating an exception.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2ResearchInstructionFetchTargetFacts {
    /// Whether the hidden target satisfies the 68000 word-alignment rule.
    pub word_aligned: bool,
    /// Whether a complete instruction word beginning at the hidden target fits
    /// inside the prepared opcode program image after the CPS-2 24-bit address
    /// mask, independent of alignment.
    pub instruction_word_in_program_image: bool,
}

/// Side-by-side, non-sensitive facts for the existing CPS-2 exception-vector
/// data and opcode views.
///
/// This is a diagnostic snapshot only. It does not select a view, alter an
/// exception transfer, or make either view a fallback for the other.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cps2ResearchExceptionVectorViewFacts {
    pub data_view: Cps2ResearchExceptionVectorTargetFacts,
    pub opcode_view: Cps2ResearchExceptionVectorTargetFacts,
}

#[derive(Clone, Copy)]
enum Cps2InputPort {
    Input0,
    Input1,
    Input2,
}

#[cfg(test)]
fn research_bus_category(address: u32) -> Cps2ResearchBusCategory {
    match address {
        PROGRAM_ROM_START..=PROGRAM_ROM_END => Cps2ResearchBusCategory::ProgramData,
        OUTPUT_START..=0x40000b => Cps2ResearchBusCategory::Output,
        QSOUND_SHARED_START..=QSOUND_SHARED_END => Cps2ResearchBusCategory::QSoundSharedRam,
        NETWORK_RAM_START..=NETWORK_RAM_END => Cps2ResearchBusCategory::NetworkRam,
        AUXILIARY_RAM_START..=AUXILIARY_RAM_END => Cps2ResearchBusCategory::AuxiliaryRam,
        OBJECT_RAM0_START..=0x701fff | OBJECT_RAM1_START..=OBJECT_RAM1_MIRROR_END => {
            Cps2ResearchBusCategory::ObjectRam
        }
        CPS_A_START..=CPS_A_END => Cps2ResearchBusCategory::CpsARegisters,
        CPS_B_START..=CPS_B_END => Cps2ResearchBusCategory::CpsBRegisters,
        INPUT0_START..=0x804001 => Cps2ResearchBusCategory::Input0,
        INPUT1_START..=0x804011 => Cps2ResearchBusCategory::Input1,
        INPUT2_START..=0x804021 => Cps2ResearchBusCategory::Input2EepromDo,
        VOLUME_NETWORK_START..=0x804031 => Cps2ResearchBusCategory::VolumeNetwork,
        EEPROM_START..=0x804041 => Cps2ResearchBusCategory::EepromOutput,
        DEVELOPMENT_DIP_START..=0x8040b5 => Cps2ResearchBusCategory::DevelopmentDip,
        REGISTER_COPY_A_START..=0x80413f => Cps2ResearchBusCategory::RegisterCopyA,
        REGISTER_COPY_B_START..=0x80417f => Cps2ResearchBusCategory::RegisterCopyB,
        GFX_RAM_START..=GFX_RAM_END => Cps2ResearchBusCategory::GraphicsRam,
        WORK_RAM_START..=WORK_RAM_END => Cps2ResearchBusCategory::WorkRam,
        _ => Cps2ResearchBusCategory::Unmapped,
    }
}

#[derive(Debug)]
pub struct Cps2Bus {
    program_data: Arc<[u8]>,
    program_opcodes: Arc<[u8]>,
    output: [u8; OUTPUT_BYTES],
    qsound_shared: Cps2QSoundSharedRam,
    network_ram: Vec<u8>,
    auxiliary_ram: [u8; AUXILIARY_RAM_BYTES],
    object_ram: [Vec<u8>; 2],
    cps_a: [u8; 0x40],
    cps_b: [u8; 0x40],
    gfx_ram: Vec<u8>,
    palette_ram: Vec<u8>,
    work_ram: Vec<u8>,
    input: Cps2InputPorts,
    paddle_mux_enabled: bool,
    paddle_mux_joystick_selected: bool,
    paddle_positions: [u8; 2],
    /// Eco Fighters spinner multiplexer (MAME `joy_or_paddle_ecofghtr_r`).
    spinner_mux_enabled: bool,
    /// EEPROM output word bit 8: selects the dial word on IN0.
    spinner_read_dial: bool,
    /// 12-bit dial counters (MAME DIAL0/DIAL1, mask 0x0fff).
    spinner_dial: [u16; 2],
    spinner_dial_last: Cell<[u16; 2]>,
    spinner_direction: Cell<[u8; 2]>,
    eeprom_port: Cps2EepromPort,
    object_ram_bank: u8,
    raster: Cps2RasterTiming,
    access_diagnostics: RefCell<Cps2BusAccessDiagnostics>,
    #[cfg(test)]
    research_post_privilege_read_ledger: RefCell<Cps2ResearchPostPrivilegeReadLedger>,
    #[cfg(test)]
    research_post_privilege_lifetime_bus_ledger:
        RefCell<Cps2ResearchPostPrivilegeLifetimeBusLedger>,
    #[cfg(test)]
    research_video_write_ledger: Cps2ResearchVideoWriteLedger,
}

// Spelled out so `clone_from` can reuse the RAM allocations of a rollback checkpoint; the
// exhaustive destructuring keeps both in step with the field list.
impl Clone for Cps2Bus {
    fn clone(&self) -> Self {
        Self {
            program_data: self.program_data.clone(),
            program_opcodes: self.program_opcodes.clone(),
            output: self.output,
            qsound_shared: self.qsound_shared.clone(),
            network_ram: self.network_ram.clone(),
            auxiliary_ram: self.auxiliary_ram,
            object_ram: self.object_ram.clone(),
            cps_a: self.cps_a,
            cps_b: self.cps_b,
            gfx_ram: self.gfx_ram.clone(),
            palette_ram: self.palette_ram.clone(),
            work_ram: self.work_ram.clone(),
            input: self.input,
            paddle_mux_enabled: self.paddle_mux_enabled,
            paddle_mux_joystick_selected: self.paddle_mux_joystick_selected,
            paddle_positions: self.paddle_positions,
            spinner_mux_enabled: self.spinner_mux_enabled,
            spinner_read_dial: self.spinner_read_dial,
            spinner_dial: self.spinner_dial,
            spinner_dial_last: self.spinner_dial_last.clone(),
            spinner_direction: self.spinner_direction.clone(),
            eeprom_port: self.eeprom_port.clone(),
            object_ram_bank: self.object_ram_bank,
            raster: self.raster,
            access_diagnostics: self.access_diagnostics.clone(),
            #[cfg(test)]
            research_post_privilege_read_ledger: self.research_post_privilege_read_ledger.clone(),
            #[cfg(test)]
            research_post_privilege_lifetime_bus_ledger: self
                .research_post_privilege_lifetime_bus_ledger
                .clone(),
            #[cfg(test)]
            research_video_write_ledger: self.research_video_write_ledger.clone(),
        }
    }

    fn clone_from(&mut self, source: &Self) {
        let Self {
            program_data,
            program_opcodes,
            output,
            qsound_shared,
            network_ram,
            auxiliary_ram,
            object_ram,
            cps_a,
            cps_b,
            gfx_ram,
            palette_ram,
            work_ram,
            input,
            paddle_mux_enabled,
            paddle_mux_joystick_selected,
            paddle_positions,
            spinner_mux_enabled,
            spinner_read_dial,
            spinner_dial,
            spinner_dial_last,
            spinner_direction,
            eeprom_port,
            object_ram_bank,
            raster,
            access_diagnostics,
            #[cfg(test)]
            research_post_privilege_read_ledger,
            #[cfg(test)]
            research_post_privilege_lifetime_bus_ledger,
            #[cfg(test)]
            research_video_write_ledger,
        } = self;
        program_data.clone_from(&source.program_data);
        program_opcodes.clone_from(&source.program_opcodes);
        *output = source.output;
        qsound_shared.clone_from(&source.qsound_shared);
        network_ram.clone_from(&source.network_ram);
        *auxiliary_ram = source.auxiliary_ram;
        object_ram.clone_from(&source.object_ram);
        *cps_a = source.cps_a;
        *cps_b = source.cps_b;
        gfx_ram.clone_from(&source.gfx_ram);
        palette_ram.clone_from(&source.palette_ram);
        work_ram.clone_from(&source.work_ram);
        *input = source.input;
        *paddle_mux_enabled = source.paddle_mux_enabled;
        *paddle_mux_joystick_selected = source.paddle_mux_joystick_selected;
        *paddle_positions = source.paddle_positions;
        *spinner_mux_enabled = source.spinner_mux_enabled;
        *spinner_read_dial = source.spinner_read_dial;
        *spinner_dial = source.spinner_dial;
        spinner_dial_last.clone_from(&source.spinner_dial_last);
        spinner_direction.clone_from(&source.spinner_direction);
        eeprom_port.clone_from(&source.eeprom_port);
        *object_ram_bank = source.object_ram_bank;
        *raster = source.raster;
        access_diagnostics.clone_from(&source.access_diagnostics);
        #[cfg(test)]
        research_post_privilege_read_ledger.clone_from(&source.research_post_privilege_read_ledger);
        #[cfg(test)]
        research_post_privilege_lifetime_bus_ledger
            .clone_from(&source.research_post_privilege_lifetime_bus_ledger);
        #[cfg(test)]
        research_video_write_ledger.clone_from(&source.research_video_write_ledger);
    }
}

/// CPS-A object/scroll base registers observed at power-on on the local research
/// oracle. Cold construction must match this hardware-visible default instead of
/// leaving the write-only register file zeroed.
fn cps_a_power_on_base_registers() -> [u8; 0x40] {
    let mut cps_a = [0; 0x40];
    for (offset, value) in [
        (0x00, 0x9200_u16),
        (0x02, 0x9000_u16),
        (0x04, 0x9040_u16),
        (0x06, 0x9080_u16),
        (0x08, 0x9100_u16),
    ] {
        let [high, low] = value.to_be_bytes();
        cps_a[offset] = high;
        cps_a[offset + 1] = low;
    }
    cps_a
}

impl Cps2Bus {
    pub(crate) fn rebind_qsound_ram(&mut self, ram: Cps2QSoundSharedRam) {
        self.qsound_shared = ram;
    }
    pub(crate) fn new_with_qsound_shared(
        program_data: Arc<[u8]>,
        program_opcodes: Arc<[u8]>,
        qsound_shared: Cps2QSoundSharedRam,
    ) -> Result<Self, String> {
        if program_data.len() < 8 || program_data.len() > CPS2_MAX_MAIN_CPU_BYTES {
            return Err(
                "CPS-2 program data must contain reset vectors and fit the ROM window".to_owned(),
            );
        }
        if program_opcodes.len() != program_data.len() {
            return Err("CPS-2 opcode and data ROM views must have identical lengths".to_owned());
        }
        Ok(Self {
            program_data,
            program_opcodes,
            output: [0; OUTPUT_BYTES],
            qsound_shared,
            network_ram: vec![0; NETWORK_RAM_BYTES],
            auxiliary_ram: [0; AUXILIARY_RAM_BYTES],
            object_ram: [vec![0; OBJECT_RAM_BYTES], vec![0; OBJECT_RAM_BYTES]],
            cps_a: cps_a_power_on_base_registers(),
            cps_b: [0; 0x40],
            gfx_ram: vec![0; GFX_RAM_BYTES],
            palette_ram: vec![0; PALETTE_RAM_BYTES],
            work_ram: vec![0; WORK_RAM_BYTES],
            input: Cps2InputPorts::default(),
            paddle_mux_enabled: false,
            paddle_mux_joystick_selected: false,
            paddle_positions: [0; 2],
            spinner_mux_enabled: false,
            spinner_read_dial: false,
            spinner_dial: [0; 2],
            spinner_dial_last: Cell::new([0; 2]),
            spinner_direction: Cell::new([0; 2]),
            eeprom_port: Cps2EepromPort::default(),
            object_ram_bank: 0,
            raster: Cps2RasterTiming::default(),
            access_diagnostics: RefCell::new(Cps2BusAccessDiagnostics::default()),
            #[cfg(test)]
            research_post_privilege_read_ledger: RefCell::new(
                Cps2ResearchPostPrivilegeReadLedger::default(),
            ),
            #[cfg(test)]
            research_post_privilege_lifetime_bus_ledger: RefCell::new(
                Cps2ResearchPostPrivilegeLifetimeBusLedger::default(),
            ),
            #[cfg(test)]
            research_video_write_ledger: Cps2ResearchVideoWriteLedger::default(),
        })
    }

    pub fn set_input_ports(&mut self, input: Cps2InputPorts) {
        self.input = input;
    }

    /// Enables the Puzz Loop 2 IN0 multiplexer. When enabled, the board's
    /// EEPROM low-byte bit 1 selects joystick input; the released state reads
    /// the two physical paddle positions instead.
    pub(crate) fn configure_paddle_mux(&mut self, enabled: bool) {
        self.paddle_mux_enabled = enabled;
        self.paddle_mux_joystick_selected = false;
    }

    /// Latches the two board-visible absolute paddle positions for the next
    /// main-CPU frame. Values are not active-low.
    pub(crate) fn set_paddle_positions(&mut self, positions: [u8; 2]) {
        if self.spinner_mux_enabled {
            for (i, position) in positions.into_iter().enumerate() {
                let delta = i32::from(position.wrapping_sub(self.paddle_positions[i]) as i8);
                self.spinner_dial[i] = ((i32::from(self.spinner_dial[i]) + delta) & 0x0fff) as u16;
            }
        }
        self.paddle_positions = positions;
    }

    /// Enables the Eco Fighters IN0 spinner multiplexer.
    pub(crate) fn configure_spinner_mux(&mut self, enabled: bool) {
        self.spinner_mux_enabled = enabled;
        self.spinner_read_dial = false;
    }

    /// MAME `joy_or_paddle_ecofghtr_r`. `update` applies the read side effect
    /// (direction latch) once per 16-bit access.
    fn spinner_input0_word(&self, update: bool) -> u16 {
        let spinners_enabled = self.input.input1 & 0x0010 == 0;
        if !self.spinner_read_dial || !spinners_enabled {
            let mut ret = self.input.input0;
            if spinners_enabled {
                let direction = self.spinner_direction.get();
                ret &= 0xdfdf;
                ret |= u16::from(direction[1]) << 13;
                ret |= u16::from(direction[0]) << 5;
            }
            return ret;
        }
        let dial = self.spinner_dial;
        let ret = (dial[0] & 0xff) | ((dial[1] & 0xff) << 8);
        if update {
            let mut last = self.spinner_dial_last.get();
            let mut direction = self.spinner_direction.get();
            for i in 0..2 {
                if dial[i] & 0x800 == last[i] & 0x800 {
                    direction[i] = u8::from(dial[i] > last[i]);
                } else if dial[i] & 0x800 > last[i] & 0x800 {
                    direction[i] = 0;
                } else {
                    direction[i] = 1;
                }
                last[i] = dial[i];
            }
            self.spinner_dial_last.set(last);
            self.spinner_direction.set(direction);
        }
        ret
    }

    pub const fn input_ports(&self) -> Cps2InputPorts {
        self.input
    }

    fn input0_word_at(&self, address: u32) -> u16 {
        let analog =
            (self.spinner_mux_enabled && self.spinner_read_dial && self.input.input1 & 0x0010 == 0)
                || (self.paddle_mux_enabled && !self.paddle_mux_joystick_selected);
        if analog && address & 1 == 0 {
            let mut diagnostics = self.access_diagnostics.borrow_mut();
            diagnostics.analog_input0_read_count =
                diagnostics.analog_input0_read_count.saturating_add(1);
        }
        if self.spinner_mux_enabled {
            return self.spinner_input0_word(address & 1 == 0);
        }
        self.input0_word()
    }

    const fn input0_word(&self) -> u16 {
        if self.paddle_mux_enabled && !self.paddle_mux_joystick_selected {
            u16::from_le_bytes(self.paddle_positions)
        } else {
            self.input.input0
        }
    }

    /// Current state of the board's active-low Z80 reset line. This is a
    /// board signal, not an audio scheduling decision.
    pub(crate) const fn audio_cpu_reset_asserted(&self) -> bool {
        self.eeprom_port.audio_cpu_reset_asserted()
    }

    pub(crate) fn qsound_shared_write_generation(&self) -> u64 {
        self.qsound_shared.write_generation()
    }

    #[cfg(test)]
    pub fn object_ram(&self, bank: usize) -> Option<&[u8]> {
        self.object_ram.get(bank).map(Vec::as_slice)
    }

    pub(crate) fn gfx_ram(&self) -> &[u8] {
        &self.gfx_ram
    }

    pub(crate) fn palette_ram(&self) -> &[u8] {
        &self.palette_ram
    }

    pub(crate) const fn cps_a_registers(&self) -> &[u8; 0x40] {
        &self.cps_a
    }

    pub(crate) const fn cps_b_registers(&self) -> &[u8; 0x40] {
        &self.cps_b
    }

    pub(crate) const fn output_registers(&self) -> &[u8; OUTPUT_BYTES] {
        &self.output
    }

    pub(crate) fn selected_object_ram(&self) -> &[u8] {
        &self.object_ram[self.object_ram_bank()]
    }

    /// Selected CPS-2 object-RAM bank. The board's low-byte write latch owns
    /// only bit 0; video still has to sample this state at its VBlank boundary.
    pub(crate) const fn object_ram_bank(&self) -> usize {
        self.object_ram_bank as usize
    }

    const fn object_ram_window_bank(&self, window_xor: usize) -> usize {
        self.object_ram_bank() ^ window_xor
    }

    pub fn access_diagnostics(&self) -> Cps2BusAccessDiagnostics {
        self.access_diagnostics.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn research_video_write_ledger(&self) -> &Cps2ResearchVideoWriteLedger {
        &self.research_video_write_ledger
    }

    #[cfg(test)]
    pub(crate) fn begin_research_post_privilege_read_capture(&self) {
        self.research_post_privilege_read_ledger
            .borrow_mut()
            .begin();
        self.research_post_privilege_lifetime_bus_ledger
            .borrow_mut()
            .begin();
    }

    #[cfg(test)]
    pub(crate) fn finish_research_post_privilege_read_capture(&self) {
        self.research_post_privilege_read_ledger
            .borrow_mut()
            .finish();
    }

    #[cfg(test)]
    pub(crate) fn research_post_privilege_bus_facts(&self) -> Cps2ResearchPostPrivilegeBusFacts {
        self.research_post_privilege_read_ledger.borrow().facts()
    }

    #[cfg(test)]
    pub(crate) fn research_post_privilege_lifetime_bus_facts(
        &self,
    ) -> Cps2ResearchPostPrivilegeLifetimeBusFacts {
        self.research_post_privilege_lifetime_bus_ledger
            .borrow()
            .facts()
    }

    /// Re-applies the same CPS-A power-on base registers that cold bus
    /// construction installs. Kept for research diagnostics that want an explicit
    /// re-seed after guest writes; it is not a second set of bases.
    #[cfg(test)]
    pub(crate) fn apply_research_cps_a_power_on_defaults(&mut self) {
        self.cps_a = cps_a_power_on_base_registers();
    }

    pub(crate) fn begin_scanline(&mut self, scanline: u16) -> Cps2RasterScanlineEvents {
        self.raster.begin_scanline(scanline)
    }

    pub(crate) fn set_main_cpu_cycle_in_scanline(&mut self, cycle: u32) {
        self.raster.set_main_cpu_cycle_in_scanline(cycle);
    }

    /// Advances only time-based board peripherals after an elapsed main-CPU
    /// slice. It must be called for scheduled time even while the 68000 is in
    /// `STOP`, because device completion is not instruction retirement.
    pub(crate) fn advance_main_cpu_cycles(&mut self, cycles: u32) {
        self.eeprom_port.advance_main_cpu_cycles(cycles);
    }

    pub fn read_data8(&self, address: u32) -> u8 {
        let address = address & ADDRESS_MASK;
        #[cfg(test)]
        self.record_research_post_privilege_read_category(research_bus_category(address));
        if let Some(value) = self.program_data.get(address as usize) {
            return *value;
        }
        match address {
            PROGRAM_ROM_START..=PROGRAM_ROM_END => 0xff,
            OUTPUT_START..=0x40000b => self.output[(address - OUTPUT_START) as usize],
            QSOUND_SHARED_START..=QSOUND_SHARED_END if address & 1 != 0 => self
                .qsound_shared
                .read(((address - QSOUND_SHARED_START) / 2) as usize),
            QSOUND_SHARED_START..=QSOUND_SHARED_END => 0xff,
            NETWORK_RAM_START..=NETWORK_RAM_END => {
                self.network_ram[(address - NETWORK_RAM_START) as usize]
            }
            AUXILIARY_RAM_START..=AUXILIARY_RAM_END => {
                self.auxiliary_ram[(address - AUXILIARY_RAM_START) as usize]
            }
            // The first CPU aperture is write-only on the board. Reads see the
            // unselected bus even though the retained storage feeds video.
            OBJECT_RAM0_START..=0x701fff => {
                self.record_unmapped_access(address, false);
                0xff
            }
            OBJECT_RAM1_START..=OBJECT_RAM1_MIRROR_END => {
                self.object_ram[self.object_ram_window_bank(1)]
                    [((address - OBJECT_RAM1_START) as usize) & (OBJECT_RAM_BYTES - 1)]
            }
            CPS_A_START..=CPS_A_END => 0xff,
            CPS_B_START..=CPS_B_END => self.read_cps_b8(address - CPS_B_START),
            INPUT0_START..=0x804001 => {
                self.record_input_read(Cps2InputPort::Input0);
                let input0 = self.input0_word_at(address);
                #[cfg(test)]
                self.record_research_post_privilege_input_state(Cps2InputPort::Input0, input0);
                word_lane(input0, address)
            }
            INPUT1_START..=0x804011 => {
                self.record_input_read(Cps2InputPort::Input1);
                #[cfg(test)]
                self.record_research_post_privilege_input_state(
                    Cps2InputPort::Input1,
                    self.input.input1,
                );
                word_lane(self.input.input1, address)
            }
            INPUT2_START..=0x804021 => {
                self.record_input_read(Cps2InputPort::Input2);
                let input2 = self.input2_with_eeprom_do();
                #[cfg(test)]
                self.record_research_post_privilege_input_state(Cps2InputPort::Input2, input2);
                word_lane(input2, address)
            }
            VOLUME_NETWORK_START..=0x804031 => word_lane(self.input.volume_network, address),
            // This is a write-only board port. EEPROM DO is wired into IN2
            // rather than read back through the output register.
            EEPROM_START..=0x804041 => 0xff,
            DEVELOPMENT_DIP_START..=0x8040b5 => {
                let index = ((address - DEVELOPMENT_DIP_START) / 2) as usize;
                word_lane(
                    u16::from(self.input.development_dips[index]) << 8 | 0xff,
                    address,
                )
            }
            REGISTER_COPY_A_START..=0x80413f => 0xff,
            REGISTER_COPY_B_START..=0x80417f => self.read_cps_b8(address - REGISTER_COPY_B_START),
            GFX_RAM_START..=GFX_RAM_END => self.gfx_ram[(address - GFX_RAM_START) as usize],
            WORK_RAM_START..=WORK_RAM_END => self.work_ram[(address - WORK_RAM_START) as usize],
            _ => {
                self.record_unmapped_access(address, false);
                0xff
            }
        }
    }

    pub fn read_data16(&self, address: u32) -> Result<u16, String> {
        require_word_alignment(address)?;
        Ok(u16::from_be_bytes([
            self.read_data8(address),
            self.read_data8(address.wrapping_add(1)),
        ]))
    }

    pub fn read_data32(&self, address: u32) -> Result<u32, String> {
        require_word_alignment(address)?;
        Ok(u32::from_be_bytes([
            self.read_data8(address),
            self.read_data8(address.wrapping_add(1)),
            self.read_data8(address.wrapping_add(2)),
            self.read_data8(address.wrapping_add(3)),
        ]))
    }

    pub fn read_opcode16(&self, address: u32) -> Result<u16, String> {
        require_word_alignment(address)?;
        let address = (address & ADDRESS_MASK) as usize;
        if let Some(bytes) = self.program_opcodes.get(address..address.saturating_add(2)) {
            return Ok(u16::from_be_bytes([bytes[0], bytes[1]]));
        }
        self.read_data16(address as u32)
    }

    fn read_opcode8(&self, address: u32) -> u8 {
        let address = address & ADDRESS_MASK;
        self.program_opcodes
            .get(address as usize)
            .copied()
            .unwrap_or_else(|| self.read_data8(address))
    }

    /// Reports non-sensitive properties of two existing views of one 68000
    /// exception vector without changing the CPU's data-view exception path.
    pub(crate) fn research_exception_vector_view_facts(
        &self,
        vector: u8,
    ) -> Result<Cps2ResearchExceptionVectorViewFacts, String> {
        let vector_address = u32::from(vector) * 4;
        let data_target = self.read_data32(vector_address)?;
        let opcode_target = self.read_opcode32(vector_address)?;

        Ok(Cps2ResearchExceptionVectorViewFacts {
            data_view: self.research_exception_vector_target_facts(data_target),
            opcode_view: self.research_exception_vector_target_facts(opcode_target),
        })
    }

    /// Projects only non-sensitive facts about a possible next opcode fetch.
    ///
    /// This is deliberately a pure classification. It neither reads a word
    /// nor alters diagnostics, so it cannot make an invalid target executable.
    pub(crate) fn research_instruction_fetch_target_facts(
        &self,
        target: u32,
    ) -> Cps2ResearchInstructionFetchTargetFacts {
        // Match the opcode word reader: the board decodes only the physical
        // 24-bit bus address before looking up the opcode image.
        let physical_target = target & ADDRESS_MASK;
        let instruction_word_in_program_image = usize::try_from(physical_target)
            .ok()
            .and_then(|start| start.checked_add(2))
            .map(|end| end <= self.program_opcodes.len())
            .unwrap_or(false);

        Cps2ResearchInstructionFetchTargetFacts {
            word_aligned: target & 1 == 0,
            instruction_word_in_program_image,
        }
    }

    fn read_opcode32(&self, address: u32) -> Result<u32, String> {
        let high = self.read_opcode16(address)?;
        let low = self.read_opcode16(address.wrapping_add(2))?;
        Ok((u32::from(high) << 16) | u32::from(low))
    }

    fn research_exception_vector_target_facts(
        &self,
        target: u32,
    ) -> Cps2ResearchExceptionVectorTargetFacts {
        let fetch_target = self.research_instruction_fetch_target_facts(target);

        Cps2ResearchExceptionVectorTargetFacts {
            word_aligned: fetch_target.word_aligned,
            instruction_word_in_program_image: fetch_target.instruction_word_in_program_image,
        }
    }

    pub fn write_data8(&mut self, address: u32, value: u8) {
        let address = address & ADDRESS_MASK;
        #[cfg(test)]
        self.record_research_post_privilege_write_category(research_bus_category(address));
        if (address as usize) < self.program_data.len() {
            return;
        }
        match address {
            PROGRAM_ROM_START..=PROGRAM_ROM_END => {}
            OUTPUT_START..=0x40000b => self.output[(address - OUTPUT_START) as usize] = value,
            QSOUND_SHARED_START..=QSOUND_SHARED_END if address & 1 != 0 => {
                self.qsound_shared
                    .write(((address - QSOUND_SHARED_START) / 2) as usize, value);
            }
            // The byte-wide QSound RAM is connected to the 68000 low data
            // lane. High-lane writes are electrically ignored rather than
            // unmapped board accesses.
            QSOUND_SHARED_START..=QSOUND_SHARED_END => {}
            NETWORK_RAM_START..=NETWORK_RAM_END => {
                self.network_ram[(address - NETWORK_RAM_START) as usize] = value;
            }
            AUXILIARY_RAM_START..=AUXILIARY_RAM_END => {
                self.auxiliary_ram[(address - AUXILIARY_RAM_START) as usize] = value;
            }
            OBJECT_RAM0_START..=0x701fff => {
                let bank = self.object_ram_window_bank(0);
                #[cfg(test)]
                self.research_video_write_ledger.record_object_write(value);
                self.object_ram[bank][(address - OBJECT_RAM0_START) as usize] = value;
            }
            OBJECT_RAM1_START..=OBJECT_RAM1_MIRROR_END => {
                let bank = self.object_ram_window_bank(1);
                #[cfg(test)]
                self.research_video_write_ledger.record_object_write(value);
                self.object_ram[bank]
                    [((address - OBJECT_RAM1_START) as usize) & (OBJECT_RAM_BYTES - 1)] = value;
            }
            CPS_A_START..=CPS_A_END => self.write_cps_a8(address - CPS_A_START, value),
            CPS_B_START..=CPS_B_END => self.write_cps_b8(address - CPS_B_START, value),
            EEPROM_START => {
                self.eeprom_port.write_upper_byte(value);
                if self.spinner_mux_enabled {
                    // MAME ecofghtr: m_readpaddle = BIT(data, 8).
                    self.spinner_read_dial = value & 0x01 != 0;
                }
            }
            0x804041 => {
                self.eeprom_port.write_lower_byte(value);
                if self.paddle_mux_enabled {
                    self.paddle_mux_joystick_selected = value & 0x02 != 0;
                }
            }
            STARTUP_RESET_NOP_WRITE_START..=STARTUP_RESET_NOP_WRITE_END => {}
            OBJECT_RAM_BANK_START => {}
            OBJECT_RAM_BANK_END => self.object_ram_bank = value & 1,
            REGISTER_COPY_A_START..=0x80413f => {
                self.write_cps_a8(address - REGISTER_COPY_A_START, value);
            }
            REGISTER_COPY_B_START..=0x80417f => {
                self.write_cps_b8(address - REGISTER_COPY_B_START, value);
            }
            GFX_RAM_START..=GFX_RAM_END => {
                let offset = (address - GFX_RAM_START) as usize;
                #[cfg(test)]
                self.research_video_write_ledger
                    .record_gfx_write(offset, value);
                self.gfx_ram[offset] = value;
            }
            VERIFIED_DISCONNECTED_GFX_WRITE_START..=VERIFIED_DISCONNECTED_GFX_WRITE_END => {
                self.record_discarded_open_bus_write(address);
            }
            WORK_RAM_START..=WORK_RAM_END => {
                let index = (address - WORK_RAM_START) as usize;
                self.work_ram[index] = value;
            }
            _ => self.record_unmapped_access(address, true),
        }
    }

    #[cfg(test)]
    fn write_data16(&mut self, address: u32, value: u16) -> Result<(), String> {
        require_word_alignment(address)?;
        let [high, low] = value.to_be_bytes();
        self.write_data8(address, high);
        self.write_data8(address.wrapping_add(1), low);
        Ok(())
    }

    fn read_cps_b8(&self, byte_offset: u32) -> u8 {
        let word_offset = byte_offset & !1;
        let index = word_offset as usize;
        let stored = u16::from_be_bytes([self.cps_b[index], self.cps_b[index + 1]]);
        let value = match word_offset {
            CPS_B_MULTIPLY_RESULT_LOW_OFFSET => self.cps_b_multiply_result() as u16,
            CPS_B_MULTIPLY_RESULT_HIGH_OFFSET => (self.cps_b_multiply_result() >> 16) as u16,
            _ => self
                .raster
                .read_cps_b_word(word_offset, stored)
                .unwrap_or(0xffff),
        };
        word_lane(value, byte_offset)
    }

    fn cps_b_multiply_result(&self) -> u32 {
        let factor_1 = u16::from_be_bytes([
            self.cps_b[CPS_B_MULTIPLY_FACTOR_1_OFFSET],
            self.cps_b[CPS_B_MULTIPLY_FACTOR_1_OFFSET + 1],
        ]);
        let factor_2 = u16::from_be_bytes([
            self.cps_b[CPS_B_MULTIPLY_FACTOR_2_OFFSET],
            self.cps_b[CPS_B_MULTIPLY_FACTOR_2_OFFSET + 1],
        ]);
        u32::from(factor_1) * u32::from(factor_2)
    }

    fn write_cps_b8(&mut self, byte_offset: u32, value: u8) {
        #[cfg(test)]
        self.research_video_write_ledger.record_cps_b_write(value);
        self.cps_b[byte_offset as usize] = value;
        let word_offset = byte_offset & !1;
        let index = word_offset as usize;
        let stored = u16::from_be_bytes([self.cps_b[index], self.cps_b[index + 1]]);
        self.raster.write_cps_b_word(word_offset, stored);
    }

    fn write_cps_a8(&mut self, byte_offset: u32, value: u8) {
        #[cfg(test)]
        self.research_video_write_ledger.record_cps_a_write(value);
        self.cps_a[byte_offset as usize] = value;
        if byte_offset & !1 == CPS_A_PALETTE_BASE_OFFSET {
            self.copy_enabled_palette_pages();
        }
    }

    fn copy_enabled_palette_pages(&mut self) {
        let palette_base = usize::from(u16::from_be_bytes([
            self.cps_a[CPS_A_PALETTE_BASE_OFFSET as usize],
            self.cps_a[CPS_A_PALETTE_BASE_OFFSET as usize + 1],
        ]));
        let mut source_offset =
            ((palette_base << 8) & GFX_ADDRESS_MASK) & !(PALETTE_PAGE_BYTES - 1);
        let control = u16::from_be_bytes([
            self.cps_b[CPS_B_PALETTE_CONTROL_OFFSET],
            self.cps_b[CPS_B_PALETTE_CONTROL_OFFSET + 1],
        ]);
        let mut copied_any_page = false;

        for page in 0..PALETTE_PAGES {
            if control & (1 << page) != 0 {
                let destination_offset = page * PALETTE_PAGE_BYTES;
                if let (Some(source), Some(destination)) = (
                    self.gfx_ram
                        .get(source_offset..source_offset.saturating_add(PALETTE_PAGE_BYTES)),
                    self.palette_ram.get_mut(
                        destination_offset..destination_offset.saturating_add(PALETTE_PAGE_BYTES),
                    ),
                ) {
                    destination.copy_from_slice(source);
                }
                copied_any_page = true;
                source_offset = source_offset.saturating_add(PALETTE_PAGE_BYTES);
            } else if copied_any_page {
                source_offset = source_offset.saturating_add(PALETTE_PAGE_BYTES);
            }
        }
    }

    fn record_input_read(&self, port: Cps2InputPort) {
        let mut diagnostics = self.access_diagnostics.borrow_mut();
        let counter = match port {
            Cps2InputPort::Input0 => &mut diagnostics.input0_read_count,
            Cps2InputPort::Input1 => &mut diagnostics.input1_read_count,
            Cps2InputPort::Input2 => &mut diagnostics.input2_read_count,
        };
        *counter = counter.saturating_add(1);
    }

    #[cfg(test)]
    fn record_research_post_privilege_read_category(&self, category: Cps2ResearchBusCategory) {
        self.research_post_privilege_read_ledger
            .borrow_mut()
            .record_read_category(category);
        self.research_post_privilege_lifetime_bus_ledger
            .borrow_mut()
            .record_read_category(category);
    }

    #[cfg(test)]
    fn record_research_post_privilege_write_category(&self, category: Cps2ResearchBusCategory) {
        self.research_post_privilege_lifetime_bus_ledger
            .borrow_mut()
            .record_write_category(category);
    }

    #[cfg(test)]
    fn record_research_post_privilege_input_state(&self, port: Cps2InputPort, state: u16) {
        self.research_post_privilege_read_ledger
            .borrow_mut()
            .record_input_state(port, state);
        self.research_post_privilege_lifetime_bus_ledger
            .borrow_mut()
            .record_input_state(port, state);
    }

    pub(crate) fn eeprom_nvram(&self) -> [u8; crate::eeprom::CPS2_EEPROM_NVRAM_BYTES] {
        self.eeprom_port.nvram_bytes()
    }

    pub(crate) fn load_eeprom_nvram(
        &mut self,
        bytes: &[u8; crate::eeprom::CPS2_EEPROM_NVRAM_BYTES],
    ) {
        self.eeprom_port.load_nvram(bytes);
    }

    fn input2_with_eeprom_do(&self) -> u16 {
        (self.input.input2 & !1) | u16::from(self.eeprom_port.do_read())
    }

    fn record_unmapped_access(&self, address: u32, is_write: bool) {
        let mut diagnostics = self.access_diagnostics.borrow_mut();
        let counter = if is_write {
            &mut diagnostics.unmapped_write_count
        } else {
            &mut diagnostics.unmapped_read_count
        };
        *counter = counter.saturating_add(1);
        if diagnostics.unmapped_access_samples.len() < UNMAPPED_ACCESS_SAMPLE_LIMIT {
            diagnostics
                .unmapped_access_samples
                .push(Cps2UnmappedBusAccess { address, is_write });
        }
    }

    fn record_discarded_open_bus_write(&self, address: u32) {
        let mut diagnostics = self.access_diagnostics.borrow_mut();
        diagnostics.discarded_open_bus_write_count =
            diagnostics.discarded_open_bus_write_count.saturating_add(1);
        if diagnostics.discarded_open_bus_write_samples.len() < UNMAPPED_ACCESS_SAMPLE_LIMIT {
            diagnostics.discarded_open_bus_write_samples.push(address);
        }
    }
}

impl AddressBus for Cps2Bus {
    fn copy_from(&mut self, other: &Self) {
        self.program_data = Arc::clone(&other.program_data);
        self.program_opcodes = Arc::clone(&other.program_opcodes);
        self.output = other.output;
        self.qsound_shared.copy_contents_from(&other.qsound_shared);
        self.network_ram.clone_from(&other.network_ram);
        self.auxiliary_ram = other.auxiliary_ram;
        self.object_ram.clone_from(&other.object_ram);
        self.cps_a = other.cps_a;
        self.cps_b = other.cps_b;
        self.gfx_ram.clone_from(&other.gfx_ram);
        self.palette_ram.clone_from(&other.palette_ram);
        self.work_ram.clone_from(&other.work_ram);
        self.input = other.input;
        self.eeprom_port.clone_from(&other.eeprom_port);
        self.object_ram_bank = other.object_ram_bank() as u8;
        self.raster = other.raster;
        *self.access_diagnostics.borrow_mut() = other.access_diagnostics.borrow().clone();
        #[cfg(test)]
        {
            *self.research_post_privilege_read_ledger.borrow_mut() =
                other.research_post_privilege_read_ledger.borrow().clone();
            *self
                .research_post_privilege_lifetime_bus_ledger
                .borrow_mut() = other
                .research_post_privilege_lifetime_bus_ledger
                .borrow()
                .clone();
            self.research_video_write_ledger = other.research_video_write_ledger.clone();
        }
    }

    fn read_byte(&self, address_space: AddressSpace, address: u32) -> u32 {
        if is_program_space(address_space) {
            u32::from(self.read_opcode8(address))
        } else {
            u32::from(self.read_data8(address))
        }
    }

    fn read_word(&self, address_space: AddressSpace, address: u32) -> u32 {
        let high = self.read_byte(address_space, address);
        let low = self.read_byte(address_space, address.wrapping_add(1));
        (high << 8) | low
    }

    fn read_long(&self, address_space: AddressSpace, address: u32) -> u32 {
        (self.read_word(address_space, address) << 16)
            | self.read_word(address_space, address.wrapping_add(2))
    }

    fn write_byte(&mut self, _address_space: AddressSpace, address: u32, value: u32) {
        self.write_data8(address, value as u8);
    }

    fn write_word(&mut self, _address_space: AddressSpace, address: u32, value: u32) {
        let [high, low] = (value as u16).to_be_bytes();
        self.write_data8(address, high);
        self.write_data8(address.wrapping_add(1), low);
    }

    fn write_long(&mut self, _address_space: AddressSpace, address: u32, value: u32) {
        let [byte0, byte1, byte2, byte3] = value.to_be_bytes();
        self.write_data8(address, byte0);
        self.write_data8(address.wrapping_add(1), byte1);
        self.write_data8(address.wrapping_add(2), byte2);
        self.write_data8(address.wrapping_add(3), byte3);
    }
}

fn is_program_space(address_space: AddressSpace) -> bool {
    address_space == SUPERVISOR_PROGRAM || address_space == USER_PROGRAM
}

fn require_word_alignment(address: u32) -> Result<(), String> {
    if address & 1 != 0 {
        return Err(format!("unaligned CPS-2 word access at {address:#010x}"));
    }
    Ok(())
}

fn word_lane(value: u16, address: u32) -> u8 {
    if address & 1 == 0 {
        (value >> 8) as u8
    } else {
        value as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use r68k::ram::{SUPERVISOR_DATA, USER_DATA};

    fn bus() -> Cps2Bus {
        let mut data = vec![0xff; 0x200];
        data[0..8].copy_from_slice(&[0, 0xff, 0xff, 0, 0, 0, 1, 0]);
        let mut opcodes = data.clone();
        opcodes[0x100..0x102].copy_from_slice(&[0x4e, 0x71]);
        Cps2Bus::new_with_qsound_shared(data.into(), opcodes.into(), Cps2QSoundSharedRam::new())
            .unwrap()
    }

    fn write_eeprom_lines(bus: &mut Cps2Bus, data_in: bool, clock: bool, chip_select: bool) {
        let value =
            (u8::from(data_in) << 4) | (u8::from(clock) << 5) | (u8::from(chip_select) << 6);
        bus.write_data8(EEPROM_START, value);
    }

    fn eeprom_clock(bus: &mut Cps2Bus, bit: bool) {
        write_eeprom_lines(bus, bit, false, true);
        write_eeprom_lines(bus, bit, true, true);
        write_eeprom_lines(bus, bit, false, true);
    }

    fn select_eeprom_read(bus: &mut Cps2Bus, address: u8) {
        write_eeprom_lines(bus, false, false, false);
        write_eeprom_lines(bus, false, false, true);
        eeprom_clock(bus, true);
        let command = (0b10_u8 << 6) | address;
        for bit in (0..8).rev() {
            eeprom_clock(bus, command & (1 << bit) != 0);
        }
    }

    #[test]
    fn opcode_and_data_views_are_separate() {
        let bus = bus();

        assert_eq!(bus.read_data16(0x100).unwrap(), 0xffff);
        assert_eq!(bus.read_opcode16(0x100).unwrap(), 0x4e71);
    }

    #[test]
    fn r68k_function_codes_select_opcode_and_data_views() {
        let bus = bus();

        assert_eq!(
            AddressBus::read_word(&bus, SUPERVISOR_PROGRAM, 0x100),
            0x4e71
        );
        assert_eq!(AddressBus::read_word(&bus, USER_PROGRAM, 0x100), 0x4e71);
        assert_eq!(AddressBus::read_word(&bus, SUPERVISOR_DATA, 0x100), 0xffff);
        assert_eq!(AddressBus::read_word(&bus, USER_DATA, 0x100), 0xffff);
    }

    #[test]
    fn instruction_fetch_target_facts_use_the_opcode_image_boundary_without_bus_access() {
        let bus = bus();
        let diagnostics_before = bus.access_diagnostics();

        let masked_odd_target = bus.research_instruction_fetch_target_facts(0x0100_0101);
        let past_image_target = bus.research_instruction_fetch_target_facts(0x0000_0200);

        assert_eq!(
            masked_odd_target,
            Cps2ResearchInstructionFetchTargetFacts {
                word_aligned: false,
                instruction_word_in_program_image: true,
            }
        );
        assert_eq!(
            past_image_target,
            Cps2ResearchInstructionFetchTargetFacts {
                word_aligned: true,
                instruction_word_in_program_image: false,
            }
        );
        assert_eq!(bus.access_diagnostics(), diagnostics_before);
    }

    #[test]
    fn qsound_shared_ram_uses_the_low_68000_lane_without_unmapped_diagnostics() {
        let mut bus = bus();

        bus.write_data16(0x618000, 0xaa11).unwrap();
        bus.write_data8(0x618002, 0xbb);
        bus.write_data8(0x618003, 0x22);

        assert_eq!(bus.qsound_shared.read(0), 0x11);
        assert_eq!(bus.qsound_shared.read(1), 0x22);
        assert_eq!(bus.read_data16(0x618000).unwrap(), 0xff11);
        assert_eq!(bus.read_data16(0x618002).unwrap(), 0xff22);
        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.unmapped_read_count, 0);
        assert_eq!(diagnostics.unmapped_write_count, 0);
    }

    #[test]
    fn auxiliary_ram_is_a_two_byte_read_write_board_window() {
        let mut bus = bus();

        bus.write_data16(AUXILIARY_RAM_START, 0x5aa5).unwrap();

        assert_eq!(bus.read_data16(AUXILIARY_RAM_START), Ok(0x5aa5));
        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.unmapped_read_count, 0);
        assert_eq!(diagnostics.unmapped_write_count, 0);
    }

    #[test]
    fn post_privilege_lifetime_bus_facts_continue_after_the_short_read_window() {
        let mut bus = bus();

        bus.begin_research_post_privilege_read_capture();
        assert_eq!(bus.read_data8(INPUT0_START), 0xff);
        bus.write_data8(GFX_RAM_START, 0x5a);
        bus.finish_research_post_privilege_read_capture();

        assert_eq!(bus.read_data8(INPUT1_START), 0xff);
        bus.write_data8(WORK_RAM_START, 0xa5);

        let short_window = bus.research_post_privilege_bus_facts();
        assert_eq!(
            short_window.read_categories,
            vec![Cps2ResearchBusCategoryCount {
                category: Cps2ResearchBusCategory::Input0,
                count: 1,
            }]
        );
        let lifetime = bus.research_post_privilege_lifetime_bus_facts();
        assert_eq!(
            lifetime.read_categories,
            vec![
                Cps2ResearchBusCategoryCount {
                    category: Cps2ResearchBusCategory::Input0,
                    count: 1,
                },
                Cps2ResearchBusCategoryCount {
                    category: Cps2ResearchBusCategory::Input1,
                    count: 1,
                },
            ]
        );
        assert_eq!(
            lifetime.write_categories,
            vec![
                Cps2ResearchBusCategoryCount {
                    category: Cps2ResearchBusCategory::GraphicsRam,
                    count: 1,
                },
                Cps2ResearchBusCategoryCount {
                    category: Cps2ResearchBusCategory::WorkRam,
                    count: 1,
                },
            ]
        );
    }

    #[test]
    fn eeprom_port_is_write_only_routes_do_to_input2_and_separates_z80_reset_lane() {
        let mut bus = bus();
        let ports = Cps2InputPorts {
            input2: 0x5afe,
            ..Cps2InputPorts::default()
        };
        bus.set_input_ports(ports);

        assert_eq!(bus.read_data16(EEPROM_START), Ok(0xffff));
        assert_eq!(bus.read_data16(INPUT2_START), Ok(0x5aff));

        select_eeprom_read(&mut bus, 0);
        assert_eq!(bus.read_data16(INPUT2_START), Ok(0x5afe));
        eeprom_clock(&mut bus, false);
        assert_eq!(bus.read_data16(INPUT2_START), Ok(0x5aff));

        bus.write_data8(EEPROM_START + 1, 0x00);
        assert!(bus.audio_cpu_reset_asserted());
        bus.write_data8(EEPROM_START + 1, 0x08);
        assert!(!bus.audio_cpu_reset_asserted());

        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.input2_read_count, 6);
        assert_eq!(diagnostics.unmapped_read_count, 0);
        assert_eq!(diagnostics.unmapped_write_count, 0);
    }

    #[test]
    fn pzloop2_paddle_mux_switches_in0_with_the_eeprom_low_byte_latch() {
        let mut bus = bus();
        bus.set_input_ports(Cps2InputPorts {
            input0: 0x5a3c,
            ..Cps2InputPorts::default()
        });
        bus.set_paddle_positions([0x27, 0xd4]);
        bus.configure_paddle_mux(true);

        assert_eq!(bus.read_data16(INPUT0_START), Ok(0xd427));

        bus.write_data8(EEPROM_START + 1, 0x02);
        assert_eq!(bus.read_data16(INPUT0_START), Ok(0x5a3c));

        bus.write_data8(EEPROM_START + 1, 0x00);
        assert_eq!(bus.read_data16(INPUT0_START), Ok(0xd427));
        assert_eq!(bus.access_diagnostics().input0_read_count, 6);
    }

    #[test]
    fn ecofghtr_spinner_mux_matches_mame_joy_or_paddle_ecofghtr_r() {
        let mut bus = bus();
        bus.configure_spinner_mux(true);
        // IN1 0x10 low: "Use Spinners: Yes".
        bus.set_input_ports(Cps2InputPorts {
            input0: 0xffff,
            input1: 0xffef,
            ..Cps2InputPorts::default()
        });
        // Joystick word: button-2 lines (0x20/0x2000) carry the latched direction.
        assert_eq!(bus.read_data16(INPUT0_START), Ok(0xdfdf));

        bus.set_paddle_positions([0x10, 0x00]);
        bus.write_data8(EEPROM_START, 0x01); // output bit 8: dial word
        assert_eq!(bus.read_data16(INPUT0_START), Ok(0x0010));
        bus.write_data8(EEPROM_START, 0x00);
        assert_eq!(
            bus.read_data16(INPUT0_START),
            Ok(0xdfff),
            "P1 turned clockwise"
        );

        // P1 backwards, P2 forwards; dial values wrap at 12 bits (0x000 -> 0xfff).
        bus.set_paddle_positions([0x08, 0x00u8.wrapping_sub(3)]);
        bus.write_data8(EEPROM_START, 0x01);
        assert_eq!(bus.read_data16(INPUT0_START), Ok(0xfd08));
        bus.write_data8(EEPROM_START, 0x00);
        assert_eq!(
            bus.read_data16(INPUT0_START),
            Ok(0xdfdf),
            "0x000 -> 0xffd counts as backwards"
        );
        bus.set_paddle_positions([0x08, 0x00]);
        bus.write_data8(EEPROM_START, 0x01);
        assert_eq!(bus.read_data16(INPUT0_START), Ok(0x0008));
        bus.write_data8(EEPROM_START, 0x00);
        assert_eq!(
            bus.read_data16(INPUT0_START),
            Ok(0xffdf),
            "0xffd -> 0x000 counts as forwards"
        );

        // Spinners disabled: IN0 is the plain joystick word regardless of bit 8.
        bus.set_input_ports(Cps2InputPorts {
            input0: 0x1234,
            input1: 0xffff,
            ..Cps2InputPorts::default()
        });
        bus.write_data8(EEPROM_START, 0x01);
        assert_eq!(bus.read_data16(INPUT0_START), Ok(0x1234));
    }

    #[test]
    fn spinner_state_survives_a_bus_state_round_trip() {
        let mut other = bus();
        other.configure_spinner_mux(true);
        let mut bus = bus();
        bus.configure_spinner_mux(true);
        bus.set_input_ports(Cps2InputPorts {
            input0: 0xffff,
            input1: 0xffef,
            ..Cps2InputPorts::default()
        });
        bus.set_paddle_positions([0x30, 0x05]);
        bus.write_data8(EEPROM_START, 0x01);
        let _ = bus.read_data16(INPUT0_START);
        let state = bus.save_runtime();
        other.restore_runtime(state).unwrap();
        assert_eq!(
            other.read_data16(INPUT0_START),
            bus.read_data16(INPUT0_START)
        );
    }

    #[test]
    fn address_bus_copy_preserves_eeprom_serial_and_audio_reset_state() {
        let program: Arc<[u8]> = vec![0xff; 8].into();
        let mut source = Cps2Bus::new_with_qsound_shared(
            Arc::clone(&program),
            Arc::clone(&program),
            Cps2QSoundSharedRam::new(),
        )
        .unwrap();
        let mut destination = Cps2Bus::new_with_qsound_shared(
            Arc::clone(&program),
            program,
            Cps2QSoundSharedRam::new(),
        )
        .unwrap();

        select_eeprom_read(&mut source, 0);
        source.write_data8(EEPROM_START + 1, 0x00);
        source.write_data16(AUXILIARY_RAM_START, 0x5aa5).unwrap();
        AddressBus::copy_from(&mut destination, &source);

        assert!(destination.audio_cpu_reset_asserted());
        assert_eq!(destination.read_data16(INPUT2_START), Ok(0xfffe));
        assert_eq!(destination.read_data16(AUXILIARY_RAM_START), Ok(0x5aa5));
    }

    #[test]
    fn address_bus_copy_preserves_the_destination_qsound_live_handle() {
        let destination_shared = Cps2QSoundSharedRam::new();
        let source_shared = Cps2QSoundSharedRam::new();
        let program: Arc<[u8]> = vec![0xff; 8].into();
        let mut destination = Cps2Bus::new_with_qsound_shared(
            Arc::clone(&program),
            Arc::clone(&program),
            destination_shared.shared_handle(),
        )
        .unwrap();
        let mut source = Cps2Bus::new_with_qsound_shared(
            Arc::clone(&program),
            program,
            source_shared.shared_handle(),
        )
        .unwrap();
        source.write_data8(QSOUND_SHARED_START + 1, 0x5a);
        source.write_data8(OBJECT_RAM_BANK_END, 0xff);

        AddressBus::copy_from(&mut destination, &source);

        assert_eq!(destination_shared.read(0), 0x5a);
        assert_eq!(destination.object_ram_bank(), 1);
        destination.write_data8(QSOUND_SHARED_START + 1, 0x6b);
        assert_eq!(destination_shared.read(0), 0x6b);
        assert_eq!(source_shared.read(0), 0x5a);
    }

    #[test]
    fn object_ram_bank_latches_only_low_byte_bit_zero_and_reads_stay_open_bus() {
        let mut bus = bus();
        assert_eq!(bus.object_ram_bank(), 0);

        bus.write_data8(OBJECT_RAM_BANK_START, 0xff);
        assert_eq!(bus.object_ram_bank(), 0);
        bus.write_data8(OBJECT_RAM_BANK_END, 0xfe);
        assert_eq!(bus.object_ram_bank(), 0);
        bus.write_data8(OBJECT_RAM_BANK_END, 0xff);
        assert_eq!(bus.object_ram_bank(), 1);

        let cloned = bus.clone();
        bus.write_data8(OBJECT_RAM_BANK_END, 0x02);
        assert_eq!(bus.object_ram_bank(), 0);
        assert_eq!(cloned.object_ram_bank(), 1);

        assert_eq!(bus.read_data16(OBJECT_RAM_BANK_START).unwrap(), 0xffff);
        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.unmapped_read_count, 2);
        assert_eq!(diagnostics.unmapped_write_count, 0);
        assert_eq!(
            diagnostics.unmapped_access_samples,
            vec![
                Cps2UnmappedBusAccess {
                    address: OBJECT_RAM_BANK_START,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: OBJECT_RAM_BANK_END,
                    is_write: false,
                },
            ]
        );
    }

    #[test]
    fn object_gfx_and_work_ram_windows_are_independent() {
        let mut bus = bus();
        bus.write_data8(0x700000, 0x10);
        bus.write_data8(0x708000, 0x20);
        bus.write_data8(0x900000, 0x30);
        bus.write_data8(0xff0000, 0x40);

        assert_eq!(bus.object_ram(0).unwrap()[0], 0x10);
        assert_eq!(bus.object_ram(1).unwrap()[0], 0x20);
        assert_eq!(bus.gfx_ram()[0], 0x30);
        assert_eq!(bus.read_data8(0xff0000), 0x40);
    }

    #[test]
    fn second_object_ram_bank_is_mirrored_through_the_full_board_aperture() {
        let mut bus = bus();

        bus.write_data8(0x70e123, 0x5a);

        assert_eq!(bus.read_data8(0x708123), 0x5a);
        assert_eq!(bus.read_data8(0x70a123), 0x5a);
        assert_eq!(bus.read_data8(0x70c123), 0x5a);
        assert_eq!(bus.read_data8(0x70e123), 0x5a);
        assert_eq!(bus.access_diagnostics().unmapped_write_count, 0);
    }

    #[test]
    fn object_ram_cpu_windows_swap_with_selector_while_video_keeps_the_selected_front_bank() {
        let mut bus = bus();
        bus.write_data8(OBJECT_RAM0_START, 0x10);
        bus.write_data8(OBJECT_RAM1_START, 0x20);
        assert_eq!(bus.object_ram(0).unwrap()[0], 0x10);
        assert_eq!(bus.object_ram(1).unwrap()[0], 0x20);
        assert_eq!(bus.selected_object_ram()[0], 0x10);

        bus.write_data8(OBJECT_RAM_BANK_END, 1);

        assert_eq!(bus.object_ram_bank(), 1);
        assert_eq!(bus.read_data8(OBJECT_RAM0_START), 0xff);
        assert_eq!(bus.read_data8(OBJECT_RAM1_START), 0x10);
        bus.write_data8(OBJECT_RAM0_START, 0x30);
        bus.write_data8(OBJECT_RAM1_START, 0x40);
        assert_eq!(bus.object_ram(0).unwrap()[0], 0x40);
        assert_eq!(bus.object_ram(1).unwrap()[0], 0x30);
        assert_eq!(bus.selected_object_ram()[0], 0x30);
        assert_eq!(bus.read_data8(OBJECT_RAM1_START), 0x40);

        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.unmapped_read_count, 1);
        assert_eq!(diagnostics.unmapped_write_count, 0);
    }

    #[test]
    fn verified_disconnected_gfx_writes_do_not_hide_unknown_neighbor_accesses() {
        let mut bus = bus();

        bus.write_data8(VERIFIED_DISCONNECTED_GFX_WRITE_START, 0x12);
        bus.write_data8(VERIFIED_DISCONNECTED_GFX_WRITE_END, 0x34);
        assert_eq!(bus.read_data8(VERIFIED_DISCONNECTED_GFX_WRITE_START), 0xff);
        bus.write_data8(VERIFIED_DISCONNECTED_GFX_WRITE_END + 1, 0x56);

        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.discarded_open_bus_write_count, 2);
        assert_eq!(
            diagnostics.discarded_open_bus_write_samples,
            vec![
                VERIFIED_DISCONNECTED_GFX_WRITE_START,
                VERIFIED_DISCONNECTED_GFX_WRITE_END,
            ]
        );
        assert_eq!(diagnostics.unmapped_read_count, 1);
        assert_eq!(diagnostics.unmapped_write_count, 1);
        assert_eq!(
            diagnostics.unmapped_access_samples,
            vec![
                Cps2UnmappedBusAccess {
                    address: VERIFIED_DISCONNECTED_GFX_WRITE_START,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: VERIFIED_DISCONNECTED_GFX_WRITE_END + 1,
                    is_write: true,
                },
            ]
        );
    }

    #[test]
    fn cold_construction_installs_cps_a_power_on_base_registers() {
        let bus = bus();
        let cps_a = bus.cps_a_registers();
        assert_eq!(u16::from_be_bytes([cps_a[0x00], cps_a[0x01]]), 0x9200);
        assert_eq!(u16::from_be_bytes([cps_a[0x02], cps_a[0x03]]), 0x9000);
        assert_eq!(u16::from_be_bytes([cps_a[0x04], cps_a[0x05]]), 0x9040);
        assert_eq!(u16::from_be_bytes([cps_a[0x06], cps_a[0x07]]), 0x9080);
        assert_eq!(u16::from_be_bytes([cps_a[0x08], cps_a[0x09]]), 0x9100);
    }

    #[test]
    fn register_windows_retain_video_state_without_echoing_unhandled_cps_b_ports() {
        let mut bus = bus();
        bus.write_data8(0x804100, 0x12);
        bus.write_data8(0x804140, 0x34);
        bus.write_data8(0x400000, 0x56);

        assert_eq!(bus.cps_a_registers()[0], 0x12);
        assert_eq!(bus.read_data8(0x800100), 0xff);
        assert_eq!(bus.read_data8(0x804100), 0xff);
        assert_eq!(bus.cps_b_registers()[0], 0x34);
        assert_eq!(bus.read_data8(0x800140), 0xff);
        assert_eq!(bus.read_data8(0x804140), 0xff);
        assert_eq!(bus.read_data8(0x400000), 0x56);
    }

    #[test]
    fn regular_cps2_top_work_ram_never_aliases_the_dead_board_output_window() {
        let mut bus = bus();
        bus.write_data8(0x400000, 0x56);
        bus.write_data8(0xfffff0, 0xa5);
        bus.write_data8(0xfffffb, 0x5a);

        assert_eq!(bus.read_data8(0xfffff0), 0xa5);
        assert_eq!(bus.read_data8(0xfffffb), 0x5a);
        assert_eq!(bus.read_data8(0x400000), 0x56);
    }

    #[test]
    fn palette_base_write_copies_only_enabled_pages_with_hardware_compaction() {
        let mut bus = bus();
        let source_base = 0x10000;
        bus.write_data8(GFX_RAM_START + source_base, 0x11);
        bus.write_data8(
            GFX_RAM_START + source_base + (PALETTE_PAGE_BYTES * 2) as u32,
            0x33,
        );
        bus.write_data16(CPS_B_START + CPS_B_PALETTE_CONTROL_OFFSET as u32, 0x000a)
            .unwrap();

        bus.write_data16(
            REGISTER_COPY_A_START + CPS_A_PALETTE_BASE_OFFSET,
            (source_base >> 8) as u16,
        )
        .unwrap();

        assert_eq!(bus.palette_ram()[0], 0);
        assert_eq!(bus.palette_ram()[PALETTE_PAGE_BYTES], 0x11);
        assert_eq!(bus.palette_ram()[PALETTE_PAGE_BYTES * 2], 0);
        assert_eq!(bus.palette_ram()[PALETTE_PAGE_BYTES * 3], 0x33);
    }

    #[test]
    fn disabled_palette_pages_retain_their_previous_snapshot() {
        let mut bus = bus();
        bus.write_data8(GFX_RAM_START, 0x5a);
        bus.write_data16(CPS_B_START + CPS_B_PALETTE_CONTROL_OFFSET as u32, 0x0001)
            .unwrap();
        bus.write_data16(CPS_A_START + CPS_A_PALETTE_BASE_OFFSET, 0)
            .unwrap();
        assert_eq!(bus.palette_ram()[0], 0x5a);

        bus.write_data8(GFX_RAM_START, 0xa5);
        bus.write_data16(CPS_B_START + CPS_B_PALETTE_CONTROL_OFFSET as u32, 0x0002)
            .unwrap();
        bus.write_data16(CPS_A_START + CPS_A_PALETTE_BASE_OFFSET, 0)
            .unwrap();

        assert_eq!(bus.palette_ram()[0], 0x5a);
        assert_eq!(bus.palette_ram()[PALETTE_PAGE_BYTES], 0xa5);
    }

    #[test]
    fn out_of_range_palette_source_is_bounded_and_retains_snapshot() {
        let mut bus = bus();
        bus.write_data16(CPS_B_START + CPS_B_PALETTE_CONTROL_OFFSET as u32, 0x003f)
            .unwrap();

        bus.write_data16(CPS_A_START + CPS_A_PALETTE_BASE_OFFSET, 0x03ff)
            .unwrap();

        assert!(bus.palette_ram().iter().all(|byte| *byte == 0));
        assert_eq!(bus.access_diagnostics().unmapped_write_count, 0);
    }

    #[test]
    fn cps_b_raster_register_aliases_expose_live_counters_and_irq_delay() {
        let mut bus = bus();
        bus.write_data16(CPS_B_START + 0x0e, 0x0006).unwrap();
        bus.write_data16(CPS_B_START + 0x10, 0x8002).unwrap();
        bus.write_data16(REGISTER_COPY_B_START + 0x12, 0x8045)
            .unwrap();

        assert_eq!(bus.begin_scanline(0).raster_irq4_delay_cycles, None);
        assert_eq!(bus.read_data16(REGISTER_COPY_B_START + 0x10), Ok(2));
        assert_eq!(bus.read_data16(CPS_B_START + 0x12), Ok(0x45));
        assert_eq!(bus.begin_scanline(1).raster_irq4_delay_cycles, None);
        let events = bus.begin_scanline(2);
        assert_eq!(events.raster_irq4_delay_cycles, Some(12));

        bus.set_main_cpu_cycle_in_scanline(4);
        assert_eq!(bus.read_data16(REGISTER_COPY_B_START + 0x0e), Ok(4));

        bus.write_data16(CPS_B_START + 0x0e, 0x0007).unwrap();
        bus.begin_scanline(3);
        bus.set_main_cpu_cycle_in_scanline(4);
        assert_eq!(bus.read_data16(CPS_B_START + 0x0e), Ok(5));
        assert_eq!(bus.access_diagnostics().unmapped_read_count, 0);
        assert_eq!(bus.access_diagnostics().unmapped_write_count, 0);
    }

    #[test]
    fn cps_b_multiplier_exposes_live_unsigned_product_through_both_register_windows() {
        let mut bus = bus();
        bus.write_data16(CPS_B_START, 0xffff).unwrap();
        bus.write_data16(REGISTER_COPY_B_START + 0x02, 0x8001)
            .unwrap();

        assert_eq!(bus.read_data16(CPS_B_START + 0x04), Ok(0x7fff));
        assert_eq!(bus.read_data16(REGISTER_COPY_B_START + 0x06), Ok(0x8000));
        assert_eq!(bus.read_data8(CPS_B_START + 0x04), 0x7f);
        assert_eq!(bus.read_data8(CPS_B_START + 0x05), 0xff);
        assert_eq!(bus.read_data16(CPS_B_START), Ok(0xffff));
        assert_eq!(bus.read_data16(REGISTER_COPY_B_START + 0x02), Ok(0xffff));
        assert_eq!(bus.access_diagnostics().unmapped_read_count, 0);
        assert_eq!(bus.access_diagnostics().unmapped_write_count, 0);
    }

    #[test]
    fn diagnostics_record_input_reads_and_bound_unmapped_samples() {
        let mut bus = bus();

        let _ = bus.read_data16(INPUT0_START).unwrap();
        let _ = bus.read_data8(0x500000);
        bus.write_data8(0x500000, 0x12);

        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.input0_read_count, 2);
        assert_eq!(diagnostics.unmapped_read_count, 1);
        assert_eq!(diagnostics.unmapped_write_count, 1);
        assert_eq!(
            diagnostics.unmapped_access_samples,
            vec![
                Cps2UnmappedBusAccess {
                    address: 0x500000,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500000,
                    is_write: true,
                },
            ]
        );
    }

    #[test]
    fn unselected_board_bus_preserves_byte_word_and_longword_lane_semantics() {
        let mut bus = bus();

        assert_eq!(AddressBus::read_byte(&bus, USER_DATA, 0x500000), 0xff);
        assert_eq!(AddressBus::read_word(&bus, USER_DATA, 0x500010), 0xffff);
        assert_eq!(
            AddressBus::read_long(&bus, USER_DATA, 0x500020),
            0xffff_ffff
        );
        AddressBus::write_byte(&mut bus, USER_DATA, 0x500030, 0x12);
        AddressBus::write_word(&mut bus, USER_DATA, 0x500040, 0x3456);
        AddressBus::write_long(&mut bus, USER_DATA, 0x500050, 0x789a_bcde);

        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.unmapped_read_count, 7);
        assert_eq!(diagnostics.unmapped_write_count, 7);
        assert_eq!(
            diagnostics.unmapped_access_samples,
            vec![
                Cps2UnmappedBusAccess {
                    address: 0x500000,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500010,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500011,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500020,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500021,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500022,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500023,
                    is_write: false,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500030,
                    is_write: true,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500040,
                    is_write: true,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500041,
                    is_write: true,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500050,
                    is_write: true,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500051,
                    is_write: true,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500052,
                    is_write: true,
                },
                Cps2UnmappedBusAccess {
                    address: 0x500053,
                    is_write: true,
                },
            ]
        );
    }

    #[test]
    fn unselected_board_bus_diagnostic_samples_are_bounded_for_reads_and_writes() {
        let access_count = UNMAPPED_ACCESS_SAMPLE_LIMIT + 5;
        let read_bus = bus();
        let mut write_bus = bus();

        for lane in 0..access_count {
            let address = 0x500100 + lane as u32;
            assert_eq!(read_bus.read_data8(address), 0xff);
            write_bus.write_data8(address, lane as u8);
        }

        let read_diagnostics = read_bus.access_diagnostics();
        assert_eq!(read_diagnostics.unmapped_read_count, access_count as u64);
        assert_eq!(
            read_diagnostics.unmapped_access_samples.len(),
            UNMAPPED_ACCESS_SAMPLE_LIMIT
        );
        assert_eq!(
            read_diagnostics.unmapped_access_samples.last(),
            Some(&Cps2UnmappedBusAccess {
                address: 0x500100 + UNMAPPED_ACCESS_SAMPLE_LIMIT as u32 - 1,
                is_write: false,
            })
        );

        let write_diagnostics = write_bus.access_diagnostics();
        assert_eq!(write_diagnostics.unmapped_write_count, access_count as u64);
        assert_eq!(
            write_diagnostics.unmapped_access_samples.len(),
            UNMAPPED_ACCESS_SAMPLE_LIMIT
        );
        assert_eq!(
            write_diagnostics.unmapped_access_samples.last(),
            Some(&Cps2UnmappedBusAccess {
                address: 0x500100 + UNMAPPED_ACCESS_SAMPLE_LIMIT as u32 - 1,
                is_write: true,
            })
        );
    }

    #[test]
    fn unpopulated_program_aperture_is_not_reported_as_unmapped_bus_access() {
        let mut bus = bus();

        assert_eq!(bus.read_data8(0x200000), 0xff);
        bus.write_data8(0x200000, 0x12);

        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.unmapped_read_count, 0);
        assert_eq!(diagnostics.unmapped_write_count, 0);
        assert!(diagnostics.unmapped_access_samples.is_empty());
    }

    #[test]
    fn startup_reset_nop_write_is_explicit_and_does_not_pollute_diagnostics() {
        let mut bus = bus();

        bus.write_data16(STARTUP_RESET_NOP_WRITE_START, 0x5aa5)
            .unwrap();

        let diagnostics = bus.access_diagnostics();
        assert_eq!(diagnostics.unmapped_write_count, 0);
        assert!(diagnostics.unmapped_access_samples.is_empty());
    }
}
