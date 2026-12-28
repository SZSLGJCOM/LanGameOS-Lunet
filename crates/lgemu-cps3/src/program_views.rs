//! Explicit CPS-3 raw-data and opcode views for the main CPU bus.
//!
//! Explicit preparation supplies a CPU-visible program view independently from installed storage.
//! This module keeps raw storage inspectable while using a prepared view for CPU accesses to
//! mapped program devices; it does not discover media or model other CPS-3 hardware.

pub(crate) mod state;

use std::{fmt, sync::Arc};

use lgemu_sh2::{Sh2Bus, Sh2Endianness};

use crate::{
    CPS3_BOOT_FLASH_BASE_ADDRESS, CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES, CPS3_SH7604_CCR_ADDRESS,
    Cps3BusError, Cps3DmacTransferBoundary, Cps3InstalledMedia, Cps3InstalledMediaMember,
    Cps3MemoryMapError, Cps3MemoryRegion, Cps3ProgramImage, Cps3SecurityKey, Cps3Sh7604BscState,
    Cps3Sh7604CcrState, Cps3Sh7604DmacState, Cps3Sh7604FmrSbycrState, Cps3Sh7604FrtState,
    Cps3Sh7604IntcState, Cps3Sh7604WtcntState, Cps3SimmLocation, Cps3SimmSlot, Cps3WritableRam,
    graphics_flash::{Cps3GraphicsFlash, Cps3GraphicsFlashError},
    memory::{AddressRange, mapped_range},
    program_flash::{Cps3ProgramFlash, Cps3ProgramFlashError},
    security::Cps3SecurityTransform,
};
use crate::{
    cache_ram::{Cps3CacheRam, Cps3CacheRamOpcodeTransform},
    cps3_eeprom::{Cps3Eeprom, Cps3EepromStorage},
    cps3_scsi_trace::{Cps3ScsiTraceAccess, Cps3ScsiTraceState},
    io::{Cps3Io, Cps3IoState},
    irq_ack::{Cps3IrqAckLine, Cps3IrqAckState, Cps3IrqAcks, Cps3IrqLines, Cps3IrqState},
    ppu::{Cps3Ppu, Cps3PpuRenderView, Cps3PpuState},
    ppu_timer_clock::Cps3ReferenceBoardClock,
    score_screen::{Cps3ScoreScreen, Cps3ScoreScreenRenderView, Cps3ScoreScreenState},
    sh7604::{
        CPS3_SH7604_DMAC_CHANNEL_COUNT, CPS3_SH7604_INTC_ICR_ADDRESS, Cps3Sh7604Bsc, Cps3Sh7604Ccr,
        Cps3Sh7604Dmac, Cps3Sh7604DmacPlanError, Cps3Sh7604DmacTransferPlan,
        Cps3Sh7604DmacTransferRequest, Cps3Sh7604FmrSbycr, Cps3Sh7604Frt, Cps3Sh7604Intc,
        Cps3Sh7604InterruptResolution, Cps3Sh7604StartupHandshake, Cps3Sh7604Wtcnt,
        sh7604_a5_readback_u8, sh7604_a5_readback_u16, sh7604_a5_readback_u32,
        sh7604_external_address, sh7604_fmr_sbycr_byte_lane, sh7604_fmr_sbycr_is_word_address,
        sh7604_wtcnt_byte_lane, sh7604_wtcnt_is_word_address,
    },
    sound::{Cps3Sound, Cps3SoundState},
    video_timing::{Cps3ReferenceVideoTiming, Cps3ReferenceVideoTimingState},
};

const DMA_INTERRUPT_ENABLE_BIT: u32 = 0x04;
const CPS3_BOOT_ROM_END_EXCLUSIVE_ADDRESS: u32 =
    CPS3_BOOT_FLASH_BASE_ADDRESS + CPS3_BOOT_FLASH_PHYSICAL_APERTURE_BYTES as u32;
// These are observed individual DMA longword destinations, not a contiguous memory aperture.
const CPS3_BOOT_DMA_DISCARDED_LONGWORD_DESTINATIONS: [u32; 4] =
    [0x07ff_0000, 0x07ff_0004, 0x07ff_0008, 0x07ff_000c];
/// MAME `map(0x07ff0048, 0x07ff004b).nopw()` — bit 0 toggles during flash programming.
/// Observed live as SH-2 DMAC destination once BIOS mode-index leaves 0 (sfiii3n A[0]→A[1]→A[2]).
const CPS3_BOOT_DMA_DISCARDED_PROGRAMMING_STROBE_BASE: u32 = 0x07ff_0048;
const CPS3_BOOT_DMA_DISCARDED_PROGRAMMING_STROBE_END_EXCLUSIVE: u32 = 0x07ff_004c;
const CPS3_GRAPHICS_FLASH_BANKS_PER_SIMM_SLOT: u32 = 8;
const CPS3_GRAPHICS_FLASH_PAIR_HALF_BYTE_LEN: u32 = 0x0020_0000;
pub const CPS3_FRAM_BASE_ADDRESS: u32 = 0x0300_0000;
pub const CPS3_FRAM_END_EXCLUSIVE_ADDRESS: u32 = 0x0300_0400;
pub const CPS3_FRAM_BYTE_LEN: usize =
    (CPS3_FRAM_END_EXCLUSIVE_ADDRESS - CPS3_FRAM_BASE_ADDRESS) as usize;
pub const CPS3_GRAPHICS_FLASH_BASE_ADDRESS: u32 = 0x0420_0000;
pub const CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS: u32 = 0x0440_0000;
pub const CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS: u32 = 0x040c_008c;
pub const CPS3_UNSELECTED_PPU_BUS_END_EXCLUSIVE_ADDRESS: u32 = 0x040c_0094;
pub const CPS3_UNSELECTED_IO_BUS_BASE_ADDRESS: u32 = 0x0500_0a20;
pub const CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS: u32 = 0x0500_1000;
pub const CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS: u32 = 0x0515_0000;
pub const CPS3_UNSELECTED_0515_BUS_END_EXCLUSIVE_ADDRESS: u32 = 0x0515_0004;
/// Exact no-handler byte read observed during the local `sfiiin` bootstrap.
///
/// This is deliberately not a score-screen register extension or a general open-bus aperture.
pub const CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS: u32 = 0x0505_0033;

/// Width of one observed main-CPU bus transaction.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Cps3BusAccessWidth {
    Byte,
    Word,
    Long,
}

/// Direction of one CPU transaction that reached no mapped CPS-3 bus target.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Cps3UnmappedBusAccessDirection {
    InstructionFetch,
    Read,
    Write,
}

/// Bounded context for one CPU transaction rejected because its target is not mapped.
///
/// This intentionally records addresses and transaction shape only. It never retains opcode,
/// media, key, or write-value bytes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3UnmappedBusAccess {
    requested_address: u32,
    normalized_address: u32,
    width: Cps3BusAccessWidth,
    direction: Cps3UnmappedBusAccessDirection,
}

impl Cps3UnmappedBusAccess {
    /// CPU-visible address before SH7604 external-address normalization.
    pub const fn requested_address(self) -> u32 {
        self.requested_address
    }

    /// Physical CPS-3 address after SH7604 external-address normalization.
    pub const fn normalized_address(self) -> u32 {
        self.normalized_address
    }

    pub const fn width(self) -> Cps3BusAccessWidth {
        self.width
    }

    pub const fn direction(self) -> Cps3UnmappedBusAccessDirection {
        self.direction
    }
}

/// One bounded diagnostic record for a discarded write to mapped boot ROM.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3BootRomWriteAccess {
    address: u32,
    width: Cps3BusAccessWidth,
}

impl Cps3BootRomWriteAccess {
    /// Returns the normalized physical address selected by the write.
    pub const fn address(self) -> u32 {
        self.address
    }

    pub const fn width(self) -> Cps3BusAccessWidth {
        self.width
    }
}

/// Saturating diagnostics for writes discarded by the mapped boot-ROM boundary.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3BootRomWriteState {
    write_count: u32,
    last_write: Option<Cps3BootRomWriteAccess>,
}

impl Cps3BootRomWriteState {
    pub const fn write_count(self) -> u32 {
        self.write_count
    }

    pub const fn last_write(self) -> Option<Cps3BootRomWriteAccess> {
        self.last_write
    }

    fn record_write(&mut self, address: u32, width: Cps3BusAccessWidth) {
        self.write_count = self.write_count.saturating_add(1);
        self.last_write = Some(Cps3BootRomWriteAccess { address, width });
    }
}

/// Research-only producer of a watched work-RAM byte write.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub enum Cps3WorkRamWatchSource {
    /// Ordinary SH-2 store through the main CPU bus.
    Cpu,
    /// Synchronous SH7604 DMAC transfer destination write.
    Dmac,
}

/// One bounded diagnostic record for a watched work-RAM byte write.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3WorkRamWatchWrite {
    address: u32,
    value: u8,
    source: Cps3WorkRamWatchSource,
    /// PC of the SH-2 instruction that issued the store when known; `None` for DMAC.
    instruction_pc: Option<u32>,
}

impl Cps3WorkRamWatchWrite {
    pub const fn address(self) -> u32 {
        self.address
    }

    pub const fn value(self) -> u8 {
        self.value
    }

    pub const fn source(self) -> Cps3WorkRamWatchSource {
        self.source
    }

    pub const fn instruction_pc(self) -> Option<u32> {
        self.instruction_pc
    }
}

/// Inclusive start of the sfiii3n busy-wait threshold-block watch window.
pub const CPS3_WORK_RAM_WATCH_BASE_ADDRESS: u32 = 0x0202_b620;
/// Exclusive end of the sfiii3n busy-wait threshold-block watch window.
pub const CPS3_WORK_RAM_WATCH_END_EXCLUSIVE_ADDRESS: u32 = 0x0202_b650;
/// Flag / threshold word observed sticky at `*(0x0202b626) == 0x0800` (written at PC 0xcb24).
pub const CPS3_WORK_RAM_WATCH_FLAG_ADDRESS: u32 = 0x0202_b626;
/// Legacy mis-decode target (`r1+28`); retained for comparison only.
pub const CPS3_WORK_RAM_WATCH_PROGRESS_ADDRESS: u32 = 0x0202_b642;
/// Inclusive start of the r14-relative busy-wait accumulator block (`r14==0x02025620`).
pub const CPS3_WORK_RAM_WATCH_R14_BASE_ADDRESS: u32 = 0x0202_5610;
/// Exclusive end of the r14-relative busy-wait accumulator block.
pub const CPS3_WORK_RAM_WATCH_R14_END_EXCLUSIVE_ADDRESS: u32 = 0x0202_5680;
/// True progress word loaded by `0x85e1` = MOV.W @(2,R14),R0 while r14=0x02025620.
pub const CPS3_WORK_RAM_WATCH_R14_PROGRESS_ADDRESS: u32 = 0x0202_5622;

const CPS3_WORK_RAM_WATCH_FIRST_CAPACITY: usize = 32;

/// Saturating diagnostics for guest/DMAC writes into the busy-wait work-RAM window.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3WorkRamWatchState {
    write_count: u32,
    flag_slot_write_count: u32,
    progress_slot_write_count: u32,
    first_writes: Vec<Cps3WorkRamWatchWrite>,
    flag_slot_writes: Vec<Cps3WorkRamWatchWrite>,
    progress_slot_writes: Vec<Cps3WorkRamWatchWrite>,
    r14_block_writes: Vec<Cps3WorkRamWatchWrite>,
    last_write: Option<Cps3WorkRamWatchWrite>,
}

impl Cps3WorkRamWatchState {
    pub const fn write_count(&self) -> u32 {
        self.write_count
    }

    pub const fn flag_slot_write_count(&self) -> u32 {
        self.flag_slot_write_count
    }

    pub const fn progress_slot_write_count(&self) -> u32 {
        self.progress_slot_write_count
    }

    pub fn first_writes(&self) -> &[Cps3WorkRamWatchWrite] {
        &self.first_writes
    }

    pub fn flag_slot_writes(&self) -> &[Cps3WorkRamWatchWrite] {
        &self.flag_slot_writes
    }

    pub fn progress_slot_writes(&self) -> &[Cps3WorkRamWatchWrite] {
        &self.progress_slot_writes
    }

    pub fn r14_block_writes(&self) -> &[Cps3WorkRamWatchWrite] {
        &self.r14_block_writes
    }

    pub const fn last_write(&self) -> Option<Cps3WorkRamWatchWrite> {
        self.last_write
    }

    fn watched(address: u32) -> bool {
        (CPS3_WORK_RAM_WATCH_BASE_ADDRESS..CPS3_WORK_RAM_WATCH_END_EXCLUSIVE_ADDRESS)
            .contains(&address)
            || (CPS3_WORK_RAM_WATCH_R14_BASE_ADDRESS..CPS3_WORK_RAM_WATCH_R14_END_EXCLUSIVE_ADDRESS)
                .contains(&address)
    }

    fn is_flag_slot(address: u32) -> bool {
        address == CPS3_WORK_RAM_WATCH_FLAG_ADDRESS
            || address == CPS3_WORK_RAM_WATCH_FLAG_ADDRESS.wrapping_add(1)
    }

    fn is_progress_slot(address: u32) -> bool {
        address == CPS3_WORK_RAM_WATCH_PROGRESS_ADDRESS
            || address == CPS3_WORK_RAM_WATCH_PROGRESS_ADDRESS.wrapping_add(1)
            || address == CPS3_WORK_RAM_WATCH_R14_PROGRESS_ADDRESS
            || address == CPS3_WORK_RAM_WATCH_R14_PROGRESS_ADDRESS.wrapping_add(1)
    }

    #[inline]
    fn record_byte(
        &mut self,
        address: u32,
        value: u8,
        source: Cps3WorkRamWatchSource,
        instruction_pc: Option<u32>,
    ) {
        if Self::watched(address) {
            self.record_watched_byte(address, value, source, instruction_pc);
        }
    }

    #[inline(never)]
    fn record_watched_byte(
        &mut self,
        address: u32,
        value: u8,
        source: Cps3WorkRamWatchSource,
        instruction_pc: Option<u32>,
    ) {
        let record = Cps3WorkRamWatchWrite {
            address,
            value,
            source,
            instruction_pc,
        };
        self.write_count = self.write_count.saturating_add(1);
        if Self::is_flag_slot(address) {
            self.flag_slot_write_count = self.flag_slot_write_count.saturating_add(1);
            if self.flag_slot_writes.len() < CPS3_WORK_RAM_WATCH_FIRST_CAPACITY {
                self.flag_slot_writes.push(record);
            }
        }
        if Self::is_progress_slot(address) {
            self.progress_slot_write_count = self.progress_slot_write_count.saturating_add(1);
            if self.progress_slot_writes.len() < CPS3_WORK_RAM_WATCH_FIRST_CAPACITY {
                self.progress_slot_writes.push(record);
            }
        }
        if (CPS3_WORK_RAM_WATCH_R14_BASE_ADDRESS..CPS3_WORK_RAM_WATCH_R14_END_EXCLUSIVE_ADDRESS)
            .contains(&address)
            && value != 0
            && value != 0xff
            && self.r14_block_writes.len() < 96
        {
            // Interesting nonzero producers only (skip bulk 0xff memset fills).
            self.r14_block_writes.push(record);
        }
        if self.first_writes.len() < CPS3_WORK_RAM_WATCH_FIRST_CAPACITY {
            self.first_writes.push(record);
        }
        self.last_write = Some(record);
    }
}

/// One bounded diagnostic record for an access where no PPU device is selected.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3UnselectedPpuBusAccess {
    address: u32,
    width: Cps3BusAccessWidth,
}

impl Cps3UnselectedPpuBusAccess {
    pub const fn address(self) -> u32 {
        self.address
    }

    pub const fn width(self) -> Cps3BusAccessWidth {
        self.width
    }
}

/// Saturating counters and last-access records for the exact unselected PPU bus range.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3UnselectedPpuBusState {
    read_count: u32,
    write_count: u32,
    last_read: Option<Cps3UnselectedPpuBusAccess>,
    last_write: Option<Cps3UnselectedPpuBusAccess>,
}

impl Cps3UnselectedPpuBusState {
    pub const fn read_count(self) -> u32 {
        self.read_count
    }

    pub const fn write_count(self) -> u32 {
        self.write_count
    }

    pub const fn last_read(self) -> Option<Cps3UnselectedPpuBusAccess> {
        self.last_read
    }

    pub const fn last_write(self) -> Option<Cps3UnselectedPpuBusAccess> {
        self.last_write
    }

    fn record_read(&mut self, address: u32, width: Cps3BusAccessWidth) {
        self.read_count = self.read_count.saturating_add(1);
        self.last_read = Some(Cps3UnselectedPpuBusAccess { address, width });
    }

    fn record_write(&mut self, address: u32, width: Cps3BusAccessWidth) {
        self.write_count = self.write_count.saturating_add(1);
        self.last_write = Some(Cps3UnselectedPpuBusAccess { address, width });
    }
}

/// One bounded diagnostic record for the exact unselected I/O bus range.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, langameos_codec::SchemaWrite, langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3UnselectedIoBusAccess {
    address: u32,
    width: Cps3BusAccessWidth,
}

impl Cps3UnselectedIoBusAccess {
    pub const fn address(self) -> u32 {
        self.address
    }

    pub const fn width(self) -> Cps3BusAccessWidth {
        self.width
    }
}

/// Saturating counters and last-access records for the exact unselected I/O bus range.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    langameos_codec::SchemaWrite,
    langameos_codec::SchemaRead,
)]
#[wincode(crate = "langameos_codec::__wincode")]
pub struct Cps3UnselectedIoBusState {
    read_count: u32,
    write_count: u32,
    last_read: Option<Cps3UnselectedIoBusAccess>,
    last_write: Option<Cps3UnselectedIoBusAccess>,
}

impl Cps3UnselectedIoBusState {
    pub const fn read_count(self) -> u32 {
        self.read_count
    }

    pub const fn write_count(self) -> u32 {
        self.write_count
    }

    pub const fn last_read(self) -> Option<Cps3UnselectedIoBusAccess> {
        self.last_read
    }

    pub const fn last_write(self) -> Option<Cps3UnselectedIoBusAccess> {
        self.last_write
    }

    fn record_read(&mut self, address: u32, width: Cps3BusAccessWidth) {
        self.read_count = self.read_count.saturating_add(1);
        self.last_read = Some(Cps3UnselectedIoBusAccess { address, width });
    }

    fn record_write(&mut self, address: u32, width: Cps3BusAccessWidth) {
        self.write_count = self.write_count.saturating_add(1);
        self.last_write = Some(Cps3UnselectedIoBusAccess { address, width });
    }
}

/// Explicitly prepared bytes that the SH-2 may fetch as instructions.
///
/// This is an alias rather than a general decryption implementation. Its bytes must already be
/// the exact opcode view that the board owner intends to expose to the CPU. They can be supplied
/// directly by a caller or prepared by the bounded [`crate::Cps3SecurityProfile`] stage.
pub type Cps3OpcodeImage = Cps3ProgramImage;

/// An installed-media source that may be mapped into the raw main-CPU data view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cps3RawDataSource {
    BootFlash,
    SimmLane(Cps3SimmLocation),
    /// Four byte lanes read as consecutive big-endian dword bytes.
    ///
    /// Construction validates that lanes 0 through 3 are all present and equal-sized. It does
    /// not interpret any optional lanes 4 through 7.
    SimmSlot(Cps3SimmSlot),
}

impl fmt::Display for Cps3RawDataSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BootFlash => formatter.write_str("boot flash"),
            Self::SimmLane(location) => location.fmt(formatter),
            Self::SimmSlot(slot) => slot.fmt(formatter),
        }
    }
}

/// An explicit raw-data mapping from an installed-media source to one board address range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cps3RawDataMapping {
    source: Cps3RawDataSource,
    base_address: u32,
}

/// One caller-selected pair of physical graphics-SIMM lanes in the character-DMA source space.
///
/// CPS-3 presents each adjacent flash pair as alternating logical bytes. The caller supplies the
/// source-space base explicitly; no game profile or missing-media fill is inferred here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cps3GraphicsSimmPairMapping {
    base_address: u32,
    first_lane: Cps3SimmLocation,
    second_lane: Cps3SimmLocation,
}

impl Cps3GraphicsSimmPairMapping {
    pub const fn new(
        base_address: u32,
        first_lane: Cps3SimmLocation,
        second_lane: Cps3SimmLocation,
    ) -> Self {
        Self {
            base_address,
            first_lane,
            second_lane,
        }
    }

    pub const fn base_address(self) -> u32 {
        self.base_address
    }

    pub const fn first_lane(self) -> Cps3SimmLocation {
        self.first_lane
    }

    pub const fn second_lane(self) -> Cps3SimmLocation {
        self.second_lane
    }
}

impl Cps3RawDataMapping {
    pub const fn new(source: Cps3RawDataSource, base_address: u32) -> Self {
        Self {
            source,
            base_address,
        }
    }

    pub const fn source(&self) -> Cps3RawDataSource {
        self.source
    }

    pub const fn base_address(&self) -> u32 {
        self.base_address
    }
}

/// One mutable program-SIMM mapping paired with its CPU-side security treatment.
///
/// The flash retains the physical raw response while this view derives instruction and operand
/// bytes for the same dword on demand. It never materializes a second whole-SIMM opcode image.
#[derive(Clone)]
struct Cps3ProgramFlashView {
    range: AddressRange,
    flash: Cps3ProgramFlash,
    transform: Cps3SecurityTransform,
    key: Cps3SecurityKey,
    cpu_words: Cps3CpuWordCache,
}

/// Lazily memoized CPU-visible dwords of one program-flash view.
///
/// An entry holds exactly what [`Cps3ProgramFlashView::read_main_cpu_dword`] returned for the
/// current flash state. Every flash mutation (write transaction or state restore) clears all
/// entries, because a command sequence can change the data response at any address. Clones
/// start empty; the cache is never part of saved state.
#[derive(Default)]
struct Cps3CpuWordCache {
    words: Vec<u32>,
    valid: Vec<u64>,
    /// Advanced by every [`Self::invalidate`]; feeds the SH-2 block-cache code epoch.
    generation: u64,
}

impl Clone for Cps3CpuWordCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Cps3CpuWordCache {
    #[inline]
    fn get(&self, index: usize) -> Option<u32> {
        let bits = *self.valid.get(index >> 6)?;
        if bits >> (index & 63) & 1 != 0 {
            self.words.get(index).copied()
        } else {
            None
        }
    }

    fn insert(&mut self, index: usize, word: u32, word_count: usize) {
        if self.words.is_empty() {
            let mut words = Vec::new();
            let mut valid = Vec::new();
            if words.try_reserve_exact(word_count).is_err()
                || valid.try_reserve_exact(word_count.div_ceil(64)).is_err()
            {
                return;
            }
            words.resize(word_count, 0);
            valid.resize(word_count.div_ceil(64), 0);
            self.words = words;
            self.valid = valid;
        }
        if index < self.words.len() {
            self.words[index] = word;
            self.valid[index >> 6] |= 1 << (index & 63);
        }
    }

    fn invalidate(&mut self) {
        self.valid.fill(0);
        self.generation = self.generation.wrapping_add(1);
    }
}

impl Cps3ProgramFlashView {
    fn new(
        flash: Cps3ProgramFlash,
        transform: Cps3SecurityTransform,
        key: Cps3SecurityKey,
    ) -> Result<Self, Cps3ProgramViewsError> {
        let base_address = flash.base_address();
        let byte_len = flash.byte_len();
        let range =
            mapped_range(Cps3MemoryRegion::Program, base_address, byte_len).map_err(|reason| {
                Cps3ProgramViewsError::InvalidProgramFlashRange {
                    base_address,
                    byte_len,
                    reason,
                }
            })?;
        Ok(Self {
            range,
            flash,
            transform,
            key,
            cpu_words: Cps3CpuWordCache::default(),
        })
    }

    fn range(&self) -> AddressRange {
        self.range
    }

    fn base_address(&self) -> u32 {
        self.flash.base_address()
    }

    fn byte_len(&self) -> usize {
        self.flash.byte_len()
    }

    fn contains_span(&self, address: u32, byte_len: u32) -> bool {
        self.range.contains_span(address, byte_len)
    }

    fn read_data_u8(&self, address: u32) -> Option<u8> {
        self.range
            .contains_byte(address)
            .then(|| self.flash.read_data_byte(address))
            .flatten()
    }

    fn read_main_cpu_u8(&self, address: u32) -> Option<u8> {
        self.read_main_cpu_dword(address)
            .and_then(|cpu_word| cpu_word.to_be_bytes().get((address & 3) as usize).copied())
    }

    /// CPU-visible big-endian dword containing `address`, or `None` exactly when
    /// [`Self::read_main_cpu_u8`] would return `None` for any byte of that dword.
    #[inline]
    fn read_main_cpu_dword(&self, address: u32) -> Option<u32> {
        if !self.range.contains_byte(address) {
            return None;
        }
        let dword_address = address & !3;
        if !self.range.contains_span(dword_address, 4) {
            return None;
        }
        let raw_word = u32::from_be_bytes([
            self.flash.read_data_byte(dword_address)?,
            self.flash.read_data_byte(dword_address.checked_add(1)?)?,
            self.flash.read_data_byte(dword_address.checked_add(2)?)?,
            self.flash.read_data_byte(dword_address.checked_add(3)?)?,
        ]);
        let cpu_word = match self.transform {
            Cps3SecurityTransform::Raw => raw_word,
            Cps3SecurityTransform::AddressMaskXor
            | Cps3SecurityTransform::AddressMaskXorOpcodesOnly => {
                raw_word ^ self.key.mask_for_aligned_dword(dword_address)
            }
        };
        Some(cpu_word)
    }

    /// Converts an instruction-view dword into the dword seen by ordinary CPU operand reads.
    #[inline]
    fn operand_from_opcode_dword(&self, address: u32, opcode_word: u32) -> u32 {
        match self.transform {
            Cps3SecurityTransform::AddressMaskXorOpcodesOnly => {
                opcode_word ^ self.key.mask_for_aligned_dword(address & !3)
            }
            Cps3SecurityTransform::AddressMaskXor | Cps3SecurityTransform::Raw => opcode_word,
        }
    }

    fn read_main_cpu_operand_u8(&self, address: u32) -> Option<u8> {
        let word = self.operand_from_opcode_dword(address, self.read_main_cpu_dword(address)?);
        word.to_be_bytes().get((address & 3) as usize).copied()
    }

    #[inline]
    fn read_main_cpu_operand_dword_cached(&mut self, address: u32) -> Option<u32> {
        let word = self.read_main_cpu_dword_cached(address)?;
        Some(self.operand_from_opcode_dword(address, word))
    }

    /// [`Self::read_main_cpu_dword`] through the per-view memo.
    #[inline]
    fn read_main_cpu_dword_cached(&mut self, address: u32) -> Option<u32> {
        if !self.range.contains_byte(address) {
            return None;
        }
        let dword_address = address & !3;
        let start = self.range.start_address();
        if dword_address < start {
            return self.read_main_cpu_dword(address);
        }
        let index = ((dword_address - start) >> 2) as usize;
        if let Some(word) = self.cpu_words.get(index) {
            return Some(word);
        }
        let word = self.read_main_cpu_dword(address)?;
        let word_count = self.flash.byte_len() / 4;
        self.cpu_words.insert(index, word, word_count);
        Some(word)
    }

    fn invalidate_cpu_word_cache(&mut self) {
        self.cpu_words.invalidate();
    }

    fn read_main_cpu_u32_be(&self, address: u32) -> Option<u32> {
        if !self.range.contains_span(address, 4) {
            return None;
        }
        Some(u32::from_be_bytes([
            self.read_main_cpu_u8(address)?,
            self.read_main_cpu_u8(address.checked_add(1)?)?,
            self.read_main_cpu_u8(address.checked_add(2)?)?,
            self.read_main_cpu_u8(address.checked_add(3)?)?,
        ]))
    }

    fn write_transaction(
        &mut self,
        address: u32,
        bytes: &[u8],
    ) -> Result<(), Cps3ProgramFlashError> {
        self.cpu_words.invalidate();
        self.flash.write_transaction(address, bytes)
    }
}

/// Independently mapped raw-data and opcode views for a CPS-3 main CPU.
#[derive(Clone)]
pub struct Cps3ProgramViews {
    installed_media: Arc<Cps3InstalledMedia>,
    content_identity_sha256: [u8; 32],
    data_regions: Vec<Cps3RawDataRegion>,
    opcode_images: Vec<Cps3OpcodeImage>,
    program_flash_views: Vec<Cps3ProgramFlashView>,
    cache_ram_opcode_transform: Option<Cps3CacheRamOpcodeTransform>,
    graphics_source_regions: Vec<Cps3GraphicsSourceRegion>,
    graphics_flash: Option<Cps3GraphicsFlash>,
}

impl fmt::Debug for Cps3ProgramViews {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cps3ProgramViews")
            .field("data_mapping_count", &self.data_regions.len())
            .field("opcode_image_count", &self.opcode_images.len())
            .field("program_flash_view_count", &self.program_flash_views.len())
            .field(
                "cache_ram_opcode_view_enabled",
                &self.cache_ram_opcode_transform.is_some(),
            )
            .field(
                "graphics_source_mapping_count",
                &self.graphics_source_regions.len(),
            )
            .field("graphics_flash_attached", &self.graphics_flash.is_some())
            .finish_non_exhaustive()
    }
}

impl Cps3ProgramViews {
    /// (slot, lane, bytes) for every flash-backed SIMM lane, program then graphics.
    pub(crate) fn dump_flash_lanes(&self) -> Vec<(u8, u8, Vec<u8>)> {
        let mut out: Vec<(u8, u8, Vec<u8>)> = Vec::new();
        let mut push = |lanes: Vec<(crate::media::Cps3SimmLocation, Vec<u8>)>| {
            for (location, bytes) in lanes {
                if !out
                    .iter()
                    .any(|(s, l, _)| (*s, *l) == (location.slot(), location.lane()))
                {
                    out.push((location.slot(), location.lane(), bytes));
                }
            }
        };
        for view in &self.program_flash_views {
            push(view.flash.dump_lanes());
        }
        if let Some(flash) = &self.graphics_flash {
            push(flash.dump_lanes());
        }
        out.sort_by_key(|(s, l, _)| (*s, *l));
        out
    }

    /// Binds explicitly selected installed-media ranges and caller-provided opcode images.
    ///
    /// Data and opcode ranges may overlap one another deliberately. Overlap is rejected only
    /// within a single view, where it would make that view ambiguous.
    pub fn from_installed_media(
        installed_media: Cps3InstalledMedia,
        data_mappings: Vec<Cps3RawDataMapping>,
        opcode_images: Vec<Cps3OpcodeImage>,
    ) -> Result<Self, Cps3ProgramViewsError> {
        Self::from_shared_installed_media(Arc::new(installed_media), data_mappings, opcode_images)
    }

    /// Builds views over installed media that is shared with a session-local mutable flash overlay.
    ///
    /// This remains crate-local because callers outside the research boundary must not acquire a
    /// second ownership route to verified installed media.
    pub(crate) fn from_shared_installed_media(
        installed_media: Arc<Cps3InstalledMedia>,
        data_mappings: Vec<Cps3RawDataMapping>,
        opcode_images: Vec<Cps3OpcodeImage>,
    ) -> Result<Self, Cps3ProgramViewsError> {
        if data_mappings.is_empty() {
            return Err(Cps3ProgramViewsError::NoDataMappings);
        }
        if opcode_images.is_empty() {
            return Err(Cps3ProgramViewsError::NoOpcodeImages);
        }

        let mut data_regions = Vec::with_capacity(data_mappings.len());
        for mapping in data_mappings {
            let normalized_base_address = sh7604_external_address(mapping.base_address);
            if mapping.base_address != normalized_base_address {
                return Err(Cps3ProgramViewsError::AliasedDataMapping {
                    mapping,
                    normalized_base_address,
                });
            }
            let byte_len = raw_source_byte_len(&installed_media, mapping.source)?;
            let range = mapped_range(Cps3MemoryRegion::Program, mapping.base_address, byte_len)
                .map_err(|reason| Cps3ProgramViewsError::InvalidDataRange {
                    mapping,
                    byte_len,
                    reason,
                })?;
            if let Some(existing) = data_regions
                .iter()
                .find(|existing: &&Cps3RawDataRegion| existing.range.overlaps(range))
            {
                return Err(Cps3ProgramViewsError::OverlappingDataMappings {
                    first: existing.mapping,
                    second: mapping,
                });
            }
            data_regions.push(Cps3RawDataRegion { mapping, range });
        }

        for (index, image) in opcode_images.iter().enumerate() {
            let range = image.range();
            if let Some(existing) = opcode_images[..index]
                .iter()
                .find(|existing| existing.range().overlaps(range))
            {
                return Err(Cps3ProgramViewsError::OverlappingOpcodeImages {
                    first_base_address: existing.base_address(),
                    first_byte_len: existing.byte_len(),
                    second_base_address: image.base_address(),
                    second_byte_len: image.byte_len(),
                });
            }
        }

        Ok(Self {
            content_identity_sha256: *installed_media.content_identity_sha256(),
            installed_media,
            data_regions,
            opcode_images,
            program_flash_views: Vec::new(),
            cache_ram_opcode_transform: None,
            graphics_source_regions: Vec::new(),
            graphics_flash: None,
        })
    }

    /// Explicitly enables the fixed CPS-3 cache-RAM instruction-fetch view for these views.
    ///
    /// The key has no implicit game, archive, or media association. The resulting board maps
    /// only the CPS-3 cache-RAM segment and keeps ordinary reads there raw; instruction fetches
    /// use the address-mask/XOR result derived after each raw write.
    pub fn with_cps3_cache_ram_opcode_view(mut self, key: Cps3SecurityKey) -> Self {
        self.cache_ram_opcode_transform = Some(Cps3CacheRamOpcodeTransform::new(key));
        self
    }

    /// Attaches one explicitly mapped session-local program flash view.
    ///
    /// The mutable range must exactly match an existing raw four-lane SIMM mapping and cannot
    /// overlap a static opcode image or another mutable program-SIMM view. This keeps the static
    /// media path unchanged while making only the explicitly selected device writable.
    pub(crate) fn attach_program_flash(
        &mut self,
        flash: Cps3ProgramFlash,
        transform: Cps3SecurityTransform,
        key: Cps3SecurityKey,
    ) -> Result<(), Cps3ProgramViewsError> {
        let candidate = Cps3ProgramFlashView::new(flash, transform, key)?;
        let raw_mapping = self
            .data_regions
            .iter()
            .find(|region| region.range == candidate.range())
            .map(|region| region.mapping)
            .ok_or(Cps3ProgramViewsError::MissingProgramFlashDataMapping {
                base_address: candidate.base_address(),
                byte_len: candidate.byte_len(),
            })?;
        if !matches!(raw_mapping.source, Cps3RawDataSource::SimmSlot(_)) {
            return Err(Cps3ProgramViewsError::ProgramFlashRequiresSimmDataMapping {
                source: raw_mapping.source,
            });
        }
        if let Some(image) = self
            .opcode_images
            .iter()
            .find(|image| image.range().overlaps(candidate.range()))
        {
            return Err(Cps3ProgramViewsError::ProgramFlashOverlapsOpcodeImage {
                program_flash_base_address: candidate.base_address(),
                program_flash_byte_len: candidate.byte_len(),
                opcode_base_address: image.base_address(),
                opcode_byte_len: image.byte_len(),
            });
        }
        if let Some(existing) = self
            .program_flash_views
            .iter()
            .find(|existing| existing.range().overlaps(candidate.range()))
        {
            return Err(Cps3ProgramViewsError::OverlappingProgramFlashViews {
                first_base_address: existing.base_address(),
                first_byte_len: existing.byte_len(),
                second_base_address: candidate.base_address(),
                second_byte_len: candidate.byte_len(),
            });
        }
        self.program_flash_views.try_reserve(1).map_err(|_| {
            Cps3ProgramViewsError::ProgramFlashViewAllocationFailed {
                base_address: candidate.base_address(),
                byte_len: candidate.byte_len(),
            }
        })?;
        self.program_flash_views.push(candidate);
        Ok(())
    }

    /// Installs an explicit raw graphics-SIMM source layout for character DMA.
    ///
    /// Every mapping must name one adjacent even/odd lane pair from the same physical SIMM. Lane
    /// lengths and source-space overlap are validated before any mapping becomes visible. Missing
    /// source ranges remain unmapped rather than reading as zero-filled media.
    pub fn with_graphics_simm_sources(
        mut self,
        mappings: Vec<Cps3GraphicsSimmPairMapping>,
    ) -> Result<Self, Cps3ProgramViewsError> {
        if mappings.is_empty() {
            return Err(Cps3ProgramViewsError::NoGraphicsSourceMappings);
        }

        let mut regions = Vec::with_capacity(mappings.len());
        for mapping in mappings {
            if mapping.first_lane.slot() != mapping.second_lane.slot()
                || mapping.first_lane.lane() & 1 != 0
                || mapping.second_lane.lane() != mapping.first_lane.lane() + 1
            {
                return Err(Cps3ProgramViewsError::InvalidGraphicsSimmPair { mapping });
            }
            let first = self.installed_media.simm_lane(mapping.first_lane).ok_or(
                Cps3ProgramViewsError::MissingGraphicsSimmLane {
                    location: mapping.first_lane,
                },
            )?;
            let second = self.installed_media.simm_lane(mapping.second_lane).ok_or(
                Cps3ProgramViewsError::MissingGraphicsSimmLane {
                    location: mapping.second_lane,
                },
            )?;
            if first.bytes().len() != second.bytes().len() {
                return Err(Cps3ProgramViewsError::UnequalGraphicsSimmLaneLength {
                    first_location: mapping.first_lane,
                    first_byte_len: first.bytes().len(),
                    second_location: mapping.second_lane,
                    second_byte_len: second.bytes().len(),
                });
            }
            let byte_len = first.bytes().len().checked_mul(2).ok_or(
                Cps3ProgramViewsError::GraphicsSourceByteLengthOverflow {
                    mapping,
                    lane_byte_len: first.bytes().len(),
                },
            )?;
            let byte_len_u32 = u32::try_from(byte_len).map_err(|_| {
                Cps3ProgramViewsError::GraphicsSourceAddressOverflow { mapping, byte_len }
            })?;
            let end_exclusive_address = mapping.base_address.checked_add(byte_len_u32).ok_or(
                Cps3ProgramViewsError::GraphicsSourceAddressOverflow { mapping, byte_len },
            )?;
            let region = Cps3GraphicsSourceRegion {
                mapping,
                end_exclusive_address,
            };
            if let Some(existing) = regions.iter().find(|existing: &&Cps3GraphicsSourceRegion| {
                existing.mapping.base_address < region.end_exclusive_address
                    && region.mapping.base_address < existing.end_exclusive_address
            }) {
                return Err(Cps3ProgramViewsError::OverlappingGraphicsSourceMappings {
                    first: existing.mapping,
                    second: mapping,
                });
            }
            regions.push(region);
        }
        regions.sort_unstable_by_key(|region| region.mapping.base_address);
        let lane_pairs: Vec<_> = regions
            .iter()
            .map(|region| (region.mapping.first_lane, region.mapping.second_lane))
            .collect();
        let graphics_flash =
            Cps3GraphicsFlash::from_lane_pairs(Arc::clone(&self.installed_media), &lane_pairs)
                .map_err(Cps3ProgramViewsError::GraphicsFlash)?;
        self.graphics_source_regions = regions;
        self.graphics_flash = Some(graphics_flash);
        Ok(self)
    }

    pub const fn content_identity_sha256(&self) -> &[u8; 32] {
        &self.content_identity_sha256
    }

    pub fn data_mappings(&self) -> impl ExactSizeIterator<Item = &Cps3RawDataMapping> {
        self.data_regions.iter().map(|region| &region.mapping)
    }

    pub fn opcode_images(&self) -> &[Cps3OpcodeImage] {
        &self.opcode_images
    }

    pub fn graphics_source_mappings(
        &self,
    ) -> impl ExactSizeIterator<Item = Cps3GraphicsSimmPairMapping> + '_ {
        self.graphics_source_regions
            .iter()
            .map(|region| region.mapping)
    }

    /// Reads the physical raw-data view.
    ///
    /// Immutable boot flash and unselected SIMMs expose their installed bytes exactly as supplied.
    /// An explicitly attached research flash overlay instead exposes its current device response.
    /// This remains separate from [`Self::read_main_cpu_operand_u8`], which applies the CPS-3
    /// main-board CPU program-view policy.
    pub fn read_data_u8(&self, address: u32) -> Option<u8> {
        if let Some(value) = self
            .program_flash_views
            .iter()
            .find_map(|flash| flash.read_data_u8(address))
        {
            return Some(value);
        }
        let region = self
            .data_regions
            .iter()
            .find(|region| region.range.contains_byte(address))?;
        let offset = region.range.offset_of(address)?;
        raw_source_byte(&self.installed_media, region.mapping.source, offset)
    }

    /// Reads one ordinary CPS-3 main-CPU operand byte.
    ///
    /// A prepared CPU program image governs both instruction fetches and ordinary CPU data reads
    /// within the matching physical program-device mapping. This covers boot flash and selected
    /// program SIMMs without changing the immutable raw installed-media view. A mapped raw device
    /// with no prepared program image remains readable as raw data, which preserves explicit
    /// data-only mappings.
    pub fn read_main_cpu_operand_u8(&self, address: u32) -> Option<u8> {
        if let Some(value) = self
            .program_flash_views
            .iter()
            .find_map(|flash| flash.read_main_cpu_operand_u8(address))
        {
            return Some(value);
        }
        let region = self
            .data_regions
            .iter()
            .find(|region| region.range.contains_byte(address))?;
        self.fetch_opcode_u8(address).or_else(|| {
            let offset = region.range.offset_of(address)?;
            raw_source_byte(&self.installed_media, region.mapping.source, offset)
        })
    }

    /// Fetches a caller-provided static opcode view or a dynamically transformed program flash.
    pub fn fetch_opcode_u8(&self, address: u32) -> Option<u8> {
        self.opcode_images
            .iter()
            .find_map(|image| image.byte_at(address))
            .or_else(|| {
                self.program_flash_views
                    .iter()
                    .find_map(|flash| flash.read_main_cpu_u8(address))
            })
    }

    /// Fetches an aligned opcode byte pair exactly as two [`Self::fetch_opcode_u8`] calls would.
    ///
    /// Returns `None` whenever the two bytes could resolve through different sources, so callers
    /// fall back to the byte path.
    #[inline]
    pub(crate) fn fetch_opcode_pair(&mut self, address: u32) -> Option<[u8; 2]> {
        if address & 1 != 0 {
            return None;
        }
        let second = address.checked_add(1)?;
        for image in &self.opcode_images {
            match (image.byte_at(address), image.byte_at(second)) {
                (Some(first), Some(next)) => return Some([first, next]),
                (None, None) => {}
                _ => return None,
            }
        }
        // Both bytes share one aligned dword, so the first flash view answering one answers both.
        self.program_flash_views
            .iter_mut()
            .find_map(|flash| flash.read_main_cpu_dword_cached(address))
            .map(|word| {
                let bytes = word.to_be_bytes();
                let lane = (address & 3) as usize;
                [bytes[lane], bytes[lane + 1]]
            })
    }

    /// Reads an operand span within one aligned dword exactly as per-byte
    /// [`Self::read_main_cpu_operand_u8`] calls would, but only when a program-flash view answers
    /// it; every other case returns `None` for the caller's byte path.
    #[inline]
    pub(crate) fn read_main_cpu_operand_dword_span(
        &mut self,
        address: u32,
        byte_len: u32,
    ) -> Option<[u8; 4]> {
        let last = address.checked_add(byte_len.checked_sub(1)?)?;
        if address & !3 != last & !3 {
            return None;
        }
        let word = self
            .program_flash_views
            .iter_mut()
            .find_map(|flash| flash.read_main_cpu_operand_dword_cached(address))?;
        let bytes = word.to_be_bytes();
        let lane = (address & 3) as usize;
        let mut out = [0; 4];
        out[..byte_len as usize].copy_from_slice(&bytes[lane..lane + byte_len as usize]);
        Some(out)
    }

    /// Reads one complete big-endian dword from a single prepared opcode image.
    ///
    /// Reset vectors are an atomic boot-image declaration: adjacent opcode images may form
    /// separate executable regions, but they must not be stitched together to manufacture a
    /// vector. This keeps boot admission tied to one caller-prepared image rather than to an
    /// accidental boundary between independently supplied opcode ranges.
    pub(crate) fn fetch_opcode_u32_be(&self, address: u32) -> Option<u32> {
        if let Some(value) = self
            .program_flash_views
            .iter()
            .find_map(|flash| flash.read_main_cpu_u32_be(address))
        {
            return Some(value);
        }
        let image = self
            .opcode_images
            .iter()
            .find(|image| image.range().contains_span(address, 4))?;
        let bytes = [
            image.byte_at(address)?,
            image.byte_at(address + 1)?,
            image.byte_at(address + 2)?,
            image.byte_at(address + 3)?,
        ];
        Some(u32::from_be_bytes(bytes))
    }

    /// Flash views whose opcode fetches only they can answer: no cache-RAM aperture, static
    /// opcode image, or other flash view overlaps them.
    fn unshadowed_flash_fetch_views(&self) -> Vec<(u32, u32, usize)> {
        let cache_ram = AddressRange::from_bounds(
            u64::from(crate::cache_ram::CPS3_CACHE_RAM_BASE_ADDRESS),
            u64::from(crate::cache_ram::CPS3_CACHE_RAM_END_EXCLUSIVE),
        );
        let mut views = Vec::new();
        for (index, flash) in self.program_flash_views.iter().enumerate() {
            let range = flash.range();
            let shadowed = range.overlaps(cache_ram)
                || self
                    .opcode_images
                    .iter()
                    .any(|image| image.range().overlaps(range))
                || self
                    .program_flash_views
                    .iter()
                    .enumerate()
                    .any(|(other, view)| other != index && view.range().overlaps(range));
            let Some(end_exclusive) = range.end_exclusive_address() else {
                continue;
            };
            if !shadowed {
                views.push((range.start_address(), end_exclusive, index));
            }
        }
        views
    }

    /// Sum of every program-flash view's invalidation generation. Any flash mutation (write
    /// transaction, command sequence, state restore) advances it.
    #[inline]
    pub(crate) fn code_generation(&self) -> u64 {
        self.program_flash_views.iter().fold(0_u64, |sum, view| {
            sum.wrapping_add(view.cpu_words.generation)
        })
    }

    /// Memoized CPU dword of one flash view, for callers that already proved the view is the
    /// only fetch source at `address`.
    #[inline]
    fn flash_view_dword_cached(&mut self, index: usize, address: u32) -> Option<u32> {
        self.program_flash_views
            .get_mut(index)?
            .read_main_cpu_dword_cached(address)
    }

    pub fn opcode_contains_instruction(&self, address: u32) -> bool {
        self.program_flash_views
            .iter()
            .any(|flash| flash.contains_span(address, 2))
            || self
                .opcode_images
                .iter()
                .any(|image| image.range().contains_span(address, 2))
    }

    pub(crate) const fn cache_ram_opcode_transform(&self) -> Option<Cps3CacheRamOpcodeTransform> {
        self.cache_ram_opcode_transform
    }

    fn contains_data_address(&self, address: u32) -> bool {
        self.data_regions
            .iter()
            .any(|region| region.range.contains_byte(address))
    }

    fn program_flash_contains_span(&self, address: u32, byte_len: u32) -> bool {
        self.program_flash_views
            .iter()
            .any(|flash| flash.contains_span(address, byte_len))
    }

    /// Routes one all-or-nothing CPU or DMAC byte group to an explicitly attached flash SIMM.
    ///
    /// This is crate-local: normal product-facing media preparation remains read-only, while
    /// no-CD research may opt into this device model deliberately.
    pub(crate) fn write_program_flash_transaction(
        &mut self,
        address: u32,
        bytes: &[u8],
    ) -> Result<(), Cps3ProgramFlashError> {
        if bytes.is_empty() {
            return Err(Cps3ProgramFlashError::InvalidTransactionByteLength { byte_len: 0 });
        }
        let byte_len = u32::try_from(bytes.len()).map_err(|_| {
            Cps3ProgramFlashError::InvalidTransactionByteLength {
                byte_len: bytes.len(),
            }
        })?;
        self.program_flash_views
            .iter_mut()
            .find(|flash| flash.contains_span(address, byte_len))
            .ok_or(Cps3ProgramFlashError::TransactionOutsideProgramSimm {
                address,
                byte_len: bytes.len(),
            })?
            .write_transaction(address, bytes)
    }

    /// Returns whether one complete transaction lands inside the canonical physical boot-ROM
    /// aperture. ROM immutability is independent of the transaction's alignment once the CPS-3
    /// board has admitted the transaction, so this intentionally imposes no alignment mask.
    fn physical_boot_flash_contains_span(&self, address: u32, byte_len: u32) -> bool {
        let Some(end_exclusive_address) = address.checked_add(byte_len) else {
            return false;
        };
        end_exclusive_address <= CPS3_BOOT_ROM_END_EXCLUSIVE_ADDRESS
            && self.data_regions.iter().any(|region| {
                region.mapping.source == Cps3RawDataSource::BootFlash
                    && region.mapping.base_address == CPS3_BOOT_FLASH_BASE_ADDRESS
                    && region.range.contains_span(address, byte_len)
            })
    }

    fn data_mapping_intersects_span(&self, address: u32, byte_len: u32) -> bool {
        (0..byte_len).any(|offset| {
            address
                .checked_add(offset)
                .is_some_and(|address| self.contains_data_address(address))
        })
    }

    fn data_regions(&self) -> impl ExactSizeIterator<Item = &Cps3RawDataRegion> {
        self.data_regions.iter()
    }

    pub(crate) fn read_graphics_source_u8(&self, address: u32) -> Option<u8> {
        let region = self.graphics_source_regions.iter().find(|region| {
            region.mapping.base_address <= address && address < region.end_exclusive_address
        })?;
        let offset = usize::try_from(address - region.mapping.base_address).ok()?;
        let location = if offset & 1 == 0 {
            region.mapping.first_lane
        } else {
            region.mapping.second_lane
        };
        self.installed_media
            .simm_lane(location)?
            .bytes()
            .get(offset / 2)
            .copied()
    }

    /// Returns a byte reader with the same results as [`Self::read_graphics_source_u8`] for
    /// one PPU DMA pass.
    ///
    /// Character DMA decodes up to megabytes byte by byte while alternating between its
    /// compressed stream and a dictionary table in another SIMM pair, so the reader resolves
    /// every region's two lane slices once (on first use) instead of rescanning regions and
    /// hashing lane locations for every byte.
    pub(crate) fn graphics_source_reader(&self) -> impl FnMut(u32) -> Option<u8> + '_ {
        type Resolved<'a> = (u32, u32, Option<&'a [u8]>, Option<&'a [u8]>);
        let lane = |location| {
            self.installed_media
                .simm_lane(location)
                .map(|member| member.bytes())
        };
        let resolve = move || -> Vec<Resolved<'_>> {
            self.graphics_source_regions
                .iter()
                .map(|region| {
                    (
                        region.mapping.base_address,
                        region.end_exclusive_address,
                        lane(region.mapping.first_lane),
                        lane(region.mapping.second_lane),
                    )
                })
                .collect()
        };
        // Built on the first read only: every PPU register write creates a reader, but only a
        // pending DMA ever reads through it.
        let mut regions: Option<Vec<Resolved<'_>>> = None;
        // Regions are disjoint, so remembering the last two hits (stream and table) cannot
        // change which region an address resolves to.
        let mut recent: [Option<Resolved<'_>>; 2] = [None, None];
        move |address| {
            let contains = |region: &Resolved<'_>| region.0 <= address && address < region.1;
            let (base, _, first, second) = match recent {
                [Some(hit), _] if contains(&hit) => hit,
                [previous, Some(hit)] if contains(&hit) => {
                    recent = [Some(hit), previous];
                    hit
                }
                [previous, _] => {
                    let hit = *regions
                        .get_or_insert_with(resolve)
                        .iter()
                        .find(|region| contains(region))?;
                    recent = [Some(hit), previous];
                    hit
                }
            };
            let offset = usize::try_from(address - base).ok()?;
            let lane = if offset & 1 == 0 { first } else { second };
            lane?.get(offset / 2).copied()
        }
    }

    /// Reads one raw byte through the fixed main-CPU graphics-flash window.
    ///
    /// The PPU owns the current bank register. This method only translates that register value
    /// to one caller-declared physical graphics lane pair and never creates a missing-source
    /// value or flash-programming state.
    pub(crate) fn read_main_cpu_graphics_flash_u8(
        &self,
        graphics_flash_bank: u32,
        window_offset: u32,
    ) -> Option<u8> {
        if let Some(flash) = self.graphics_flash.as_ref() {
            return flash.read_window_u8(graphics_flash_bank, window_offset);
        }
        if window_offset >= CPS3_GRAPHICS_FLASH_PAIR_HALF_BYTE_LEN {
            return None;
        }
        let simm_slot_offset =
            u8::try_from(graphics_flash_bank / CPS3_GRAPHICS_FLASH_BANKS_PER_SIMM_SLOT).ok()?;
        let simm_slot = simm_slot_offset.checked_add(3)?;
        let first_lane_index =
            u8::try_from(graphics_flash_bank % CPS3_GRAPHICS_FLASH_BANKS_PER_SIMM_SLOT).ok()? & !1;
        let first_lane = Cps3SimmLocation::new(simm_slot, first_lane_index).ok()?;
        let second_lane = Cps3SimmLocation::new(simm_slot, first_lane_index | 1).ok()?;
        let region = self.graphics_source_regions.iter().find(|region| {
            region.mapping.first_lane == first_lane && region.mapping.second_lane == second_lane
        })?;
        let pair_offset = (graphics_flash_bank & 1)
            .checked_mul(CPS3_GRAPHICS_FLASH_PAIR_HALF_BYTE_LEN)?
            .checked_add(window_offset)?;
        let source_address = region.mapping.base_address.checked_add(pair_offset)?;
        self.read_graphics_source_u8(source_address)
    }

    pub(crate) fn write_graphics_flash_transaction(
        &mut self,
        graphics_flash_bank: u32,
        address: u32,
        bytes: &[u8],
    ) -> Result<(), Cps3GraphicsFlashError> {
        let flash = self.graphics_flash.as_mut().ok_or(
            Cps3GraphicsFlashError::TransactionOutsideWindow {
                address,
                byte_len: bytes.len(),
            },
        )?;
        flash.write_window_transaction(graphics_flash_bank, address, bytes)
    }

    #[allow(dead_code)] // research/soak helper; wired for future probes
    pub(crate) fn graphics_flash_is_attached(&self) -> bool {
        self.graphics_flash.is_some()
    }
}

#[derive(Debug, Clone, Copy)]
struct Cps3RawDataRegion {
    mapping: Cps3RawDataMapping,
    range: AddressRange,
}

#[derive(Debug, Clone, Copy)]
struct Cps3GraphicsSourceRegion {
    mapping: Cps3GraphicsSimmPairMapping,
    end_exclusive_address: u32,
}

fn installed_member(
    installed_media: &Cps3InstalledMedia,
    source: Cps3RawDataSource,
) -> Option<&Cps3InstalledMediaMember> {
    match source {
        Cps3RawDataSource::BootFlash => Some(installed_media.boot_flash()),
        Cps3RawDataSource::SimmLane(location) => installed_media.simm_lane(location),
        Cps3RawDataSource::SimmSlot(_) => None,
    }
}

fn raw_source_byte_len(
    installed_media: &Cps3InstalledMedia,
    source: Cps3RawDataSource,
) -> Result<usize, Cps3ProgramViewsError> {
    match source {
        Cps3RawDataSource::BootFlash | Cps3RawDataSource::SimmLane(_) => {
            installed_member(installed_media, source)
                .map(|member| member.bytes().len())
                .ok_or(Cps3ProgramViewsError::MissingInstalledSource { source })
        }
        Cps3RawDataSource::SimmSlot(slot) => interleaved_simm_byte_len(installed_media, slot),
    }
}

fn interleaved_simm_byte_len(
    installed_media: &Cps3InstalledMedia,
    slot: Cps3SimmSlot,
) -> Result<usize, Cps3ProgramViewsError> {
    let mut expected_byte_len = None;
    for lane in 0..4 {
        let location = Cps3SimmLocation::new(slot.slot(), lane)
            .map_err(|_| Cps3ProgramViewsError::MissingInterleavedSimmLane { slot, lane })?;
        let member = installed_media
            .simm_lane(location)
            .ok_or(Cps3ProgramViewsError::MissingInterleavedSimmLane { slot, lane })?;
        let byte_len = member.bytes().len();
        if let Some(expected_byte_len) = expected_byte_len {
            if byte_len != expected_byte_len {
                return Err(Cps3ProgramViewsError::UnequalInterleavedSimmLaneLength {
                    slot,
                    expected_lane: 0,
                    expected_byte_len,
                    lane,
                    byte_len,
                });
            }
        } else {
            expected_byte_len = Some(byte_len);
        }
    }

    let lane_byte_len = expected_byte_len.unwrap_or(0);
    lane_byte_len
        .checked_mul(4)
        .ok_or(Cps3ProgramViewsError::InterleavedSimmByteLengthOverflow {
            slot,
            lane_byte_len,
        })
}

fn raw_source_byte(
    installed_media: &Cps3InstalledMedia,
    source: Cps3RawDataSource,
    offset: usize,
) -> Option<u8> {
    match source {
        Cps3RawDataSource::BootFlash | Cps3RawDataSource::SimmLane(_) => {
            installed_member(installed_media, source)?
                .bytes()
                .get(offset)
                .copied()
        }
        Cps3RawDataSource::SimmSlot(slot) => {
            let lane = u8::try_from(offset % 4).ok()?;
            let location = Cps3SimmLocation::new(slot.slot(), lane).ok()?;
            installed_media
                .simm_lane(location)?
                .bytes()
                .get(offset / 4)
                .copied()
        }
    }
}

/// A failed explicit raw-data/opcode view construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps3ProgramViewsError {
    NoDataMappings,
    NoOpcodeImages,
    NoGraphicsSourceMappings,
    GraphicsFlash(Cps3GraphicsFlashError),
    InvalidProgramFlashRange {
        base_address: u32,
        byte_len: usize,
        reason: Cps3MemoryMapError,
    },
    MissingProgramFlashDataMapping {
        base_address: u32,
        byte_len: usize,
    },
    ProgramFlashRequiresSimmDataMapping {
        source: Cps3RawDataSource,
    },
    ProgramFlashOverlapsOpcodeImage {
        program_flash_base_address: u32,
        program_flash_byte_len: usize,
        opcode_base_address: u32,
        opcode_byte_len: usize,
    },
    OverlappingProgramFlashViews {
        first_base_address: u32,
        first_byte_len: usize,
        second_base_address: u32,
        second_byte_len: usize,
    },
    ProgramFlashViewAllocationFailed {
        base_address: u32,
        byte_len: usize,
    },
    AliasedDataMapping {
        mapping: Cps3RawDataMapping,
        normalized_base_address: u32,
    },
    MissingInstalledSource {
        source: Cps3RawDataSource,
    },
    MissingInterleavedSimmLane {
        slot: Cps3SimmSlot,
        lane: u8,
    },
    UnequalInterleavedSimmLaneLength {
        slot: Cps3SimmSlot,
        expected_lane: u8,
        expected_byte_len: usize,
        lane: u8,
        byte_len: usize,
    },
    InterleavedSimmByteLengthOverflow {
        slot: Cps3SimmSlot,
        lane_byte_len: usize,
    },
    InvalidGraphicsSimmPair {
        mapping: Cps3GraphicsSimmPairMapping,
    },
    MissingGraphicsSimmLane {
        location: Cps3SimmLocation,
    },
    UnequalGraphicsSimmLaneLength {
        first_location: Cps3SimmLocation,
        first_byte_len: usize,
        second_location: Cps3SimmLocation,
        second_byte_len: usize,
    },
    GraphicsSourceByteLengthOverflow {
        mapping: Cps3GraphicsSimmPairMapping,
        lane_byte_len: usize,
    },
    GraphicsSourceAddressOverflow {
        mapping: Cps3GraphicsSimmPairMapping,
        byte_len: usize,
    },
    OverlappingGraphicsSourceMappings {
        first: Cps3GraphicsSimmPairMapping,
        second: Cps3GraphicsSimmPairMapping,
    },
    InvalidDataRange {
        mapping: Cps3RawDataMapping,
        byte_len: usize,
        reason: Cps3MemoryMapError,
    },
    OverlappingDataMappings {
        first: Cps3RawDataMapping,
        second: Cps3RawDataMapping,
    },
    OverlappingOpcodeImages {
        first_base_address: u32,
        first_byte_len: usize,
        second_base_address: u32,
        second_byte_len: usize,
    },
}

impl fmt::Display for Cps3ProgramViewsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDataMappings => {
                formatter.write_str("CPS-3 program views need raw-data mappings")
            }
            Self::NoOpcodeImages => formatter.write_str("CPS-3 program views need opcode images"),
            Self::NoGraphicsSourceMappings => {
                formatter.write_str("CPS-3 graphics source needs at least one explicit SIMM pair")
            }
            Self::InvalidProgramFlashRange {
                base_address,
                byte_len,
                reason,
            } => write!(
                formatter,
                "CPS-3 program flash at {base_address:#010x} with {byte_len} bytes is invalid: {reason}"
            ),
            Self::MissingProgramFlashDataMapping {
                base_address,
                byte_len,
            } => write!(
                formatter,
                "CPS-3 program flash at {base_address:#010x} with {byte_len} bytes has no exact raw-data mapping"
            ),
            Self::ProgramFlashRequiresSimmDataMapping { source } => write!(
                formatter,
                "CPS-3 mutable program flash requires a four-lane SIMM mapping, not raw {source}"
            ),
            Self::ProgramFlashOverlapsOpcodeImage {
                program_flash_base_address,
                program_flash_byte_len,
                opcode_base_address,
                opcode_byte_len,
            } => write!(
                formatter,
                "CPS-3 program flash at {program_flash_base_address:#010x} ({program_flash_byte_len} bytes) overlaps static opcode image at {opcode_base_address:#010x} ({opcode_byte_len} bytes)"
            ),
            Self::OverlappingProgramFlashViews {
                first_base_address,
                first_byte_len,
                second_base_address,
                second_byte_len,
            } => write!(
                formatter,
                "CPS-3 mutable program flash views at {first_base_address:#010x} ({first_byte_len} bytes) and {second_base_address:#010x} ({second_byte_len} bytes) overlap"
            ),
            Self::ProgramFlashViewAllocationFailed {
                base_address,
                byte_len,
            } => write!(
                formatter,
                "could not retain CPS-3 program flash view at {base_address:#010x} with {byte_len} bytes"
            ),
            Self::AliasedDataMapping {
                mapping,
                normalized_base_address,
            } => write!(
                formatter,
                "CPS-3 raw {source} mapping base {base:#010x} is an SH7604 alias; use physical {normalized_base_address:#010x}",
                source = mapping.source,
                base = mapping.base_address,
            ),
            Self::MissingInstalledSource { source } => {
                write!(formatter, "CPS-3 installed media does not contain {source}")
            }
            Self::MissingInterleavedSimmLane { slot, lane } => {
                write!(
                    formatter,
                    "CPS-3 {slot} needs lane {lane} for a four-lane data view"
                )
            }
            Self::UnequalInterleavedSimmLaneLength {
                slot,
                expected_lane,
                expected_byte_len,
                lane,
                byte_len,
            } => write!(
                formatter,
                "CPS-3 {slot} lane {lane} has {byte_len} bytes; lane {expected_lane} has {expected_byte_len} bytes"
            ),
            Self::InterleavedSimmByteLengthOverflow {
                slot,
                lane_byte_len,
            } => write!(
                formatter,
                "CPS-3 {slot} lane length {lane_byte_len} cannot form a four-lane data view"
            ),
            Self::GraphicsFlash(error) => write!(formatter, "{error}"),
            Self::InvalidGraphicsSimmPair { mapping } => write!(
                formatter,
                "CPS-3 graphics source at {:#010x} must select adjacent even/odd lanes from one SIMM, not {} and {}",
                mapping.base_address, mapping.first_lane, mapping.second_lane
            ),
            Self::MissingGraphicsSimmLane { location } => write!(
                formatter,
                "CPS-3 installed media does not contain graphics source {location}"
            ),
            Self::UnequalGraphicsSimmLaneLength {
                first_location,
                first_byte_len,
                second_location,
                second_byte_len,
            } => write!(
                formatter,
                "CPS-3 graphics lanes {first_location} ({first_byte_len} bytes) and {second_location} ({second_byte_len} bytes) differ in length"
            ),
            Self::GraphicsSourceByteLengthOverflow {
                mapping,
                lane_byte_len,
            } => write!(
                formatter,
                "CPS-3 graphics pair {} and {} at {:#010x} cannot interleave lane length {lane_byte_len}",
                mapping.first_lane, mapping.second_lane, mapping.base_address
            ),
            Self::GraphicsSourceAddressOverflow { mapping, byte_len } => write!(
                formatter,
                "CPS-3 graphics pair {} and {} at {:#010x} with {byte_len} bytes exceeds its source address space",
                mapping.first_lane, mapping.second_lane, mapping.base_address
            ),
            Self::OverlappingGraphicsSourceMappings { first, second } => write!(
                formatter,
                "CPS-3 graphics source mappings at {:#010x} and {:#010x} overlap",
                first.base_address, second.base_address
            ),
            Self::InvalidDataRange {
                mapping,
                byte_len,
                reason,
            } => write!(
                formatter,
                "CPS-3 raw {source} mapping at {base:#010x} with {byte_len} bytes is invalid: {reason}",
                source = mapping.source,
                base = mapping.base_address,
            ),
            Self::OverlappingDataMappings { first, second } => write!(
                formatter,
                "CPS-3 raw-data mappings {first_source} at {first_base:#010x} and {second_source} at {second_base:#010x} overlap",
                first_source = first.source,
                first_base = first.base_address,
                second_source = second.source,
                second_base = second.base_address,
            ),
            Self::OverlappingOpcodeImages {
                first_base_address,
                first_byte_len,
                second_base_address,
                second_byte_len,
            } => write!(
                formatter,
                "CPS-3 opcode images at {first_base_address:#010x} ({first_byte_len} bytes) and {second_base_address:#010x} ({second_byte_len} bytes) overlap"
            ),
        }
    }
}

impl std::error::Error for Cps3ProgramViewsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidDataRange { reason, .. }
            | Self::InvalidProgramFlashRange { reason, .. } => Some(reason),
            Self::GraphicsFlash(error) => Some(error),
            Self::NoDataMappings
            | Self::NoOpcodeImages
            | Self::NoGraphicsSourceMappings
            | Self::MissingProgramFlashDataMapping { .. }
            | Self::ProgramFlashRequiresSimmDataMapping { .. }
            | Self::ProgramFlashOverlapsOpcodeImage { .. }
            | Self::OverlappingProgramFlashViews { .. }
            | Self::ProgramFlashViewAllocationFailed { .. }
            | Self::AliasedDataMapping { .. }
            | Self::MissingInstalledSource { .. }
            | Self::MissingInterleavedSimmLane { .. }
            | Self::UnequalInterleavedSimmLaneLength { .. }
            | Self::InterleavedSimmByteLengthOverflow { .. }
            | Self::InvalidGraphicsSimmPair { .. }
            | Self::MissingGraphicsSimmLane { .. }
            | Self::UnequalGraphicsSimmLaneLength { .. }
            | Self::GraphicsSourceByteLengthOverflow { .. }
            | Self::GraphicsSourceAddressOverflow { .. }
            | Self::OverlappingGraphicsSourceMappings { .. }
            | Self::OverlappingDataMappings { .. }
            | Self::OverlappingOpcodeImages { .. } => None,
        }
    }
}

/// The minimal SH-2 bus for explicitly mapped CPS-3 raw-data and opcode views.
#[derive(Clone)]
pub struct Cps3MainCpuBus {
    program_views: Cps3ProgramViews,
    ram: Cps3WritableRam,
    fram: Cps3WritableRam,
    eeprom: Cps3Eeprom,
    scsi_trace: Cps3ScsiTraceState,
    scsi_cd: Option<Box<crate::scsi_cd::Cps3Wd33c93>>,
    sh7604_ccr: Cps3Sh7604Ccr,
    sh7604_wtcnt: Cps3Sh7604Wtcnt,
    sh7604_frt: Cps3Sh7604Frt,
    sh7604_fmr_sbycr: Cps3Sh7604FmrSbycr,
    sh7604_dmac: Cps3Sh7604Dmac,
    sh7604_bsc: Cps3Sh7604Bsc,
    sh7604_intc: Cps3Sh7604Intc,
    sh7604_startup_handshake: Cps3Sh7604StartupHandshake,
    ppu: Cps3Ppu,
    reference_video_timing: Cps3ReferenceVideoTiming,
    sound: Cps3Sound,
    io: Cps3Io,
    score_screen: Cps3ScoreScreen,
    irq_acks: Cps3IrqAcks,
    irq_lines: Cps3IrqLines,
    unselected_ppu_bus: Cps3UnselectedPpuBusState,
    unselected_io_bus: Cps3UnselectedIoBusState,
    unselected_0515_bus: Cps3UnselectedIoBusState,
    observed_score_screen_read_bus: Cps3UnselectedIoBusState,
    boot_rom_writes: Cps3BootRomWriteState,
    work_ram_watch: Cps3WorkRamWatchState,
    research_instruction_pc: Option<u32>,
    last_unmapped_access: Option<Cps3UnmappedBusAccess>,
    cache_ram: Option<Box<Cps3CacheRam>>,
    /// Work RAM lies wholly inside a [`CPS3_DEVICE_FREE_BANDS`] band and no program-flash view
    /// overlaps it, so only RAM can answer a CPU access there (see [`Self::fast_ram_offset`]).
    ram_fast_path: bool,
    /// `(start, end_exclusive, view index)` of program-flash views that no cache-RAM aperture,
    /// static opcode image, or other flash view overlaps, so the view alone answers an aligned
    /// opcode fetch there (see [`Cps3ProgramViews::fetch_opcode_pair`]).
    flash_fetch_fast: Vec<(u32, u32, usize)>,
    /// Extra SH-2 block-cache epoch for cache-control writes and DMAC transfers.
    code_epoch_extra: u64,
    /// Advanced by every device access (all of which sync deferred time) and every IRQ source
    /// assertion, i.e. whenever the SH7604 IRL resolution may change. Block execution re-resolves
    /// interrupts whenever it moves; see `Cps3MainCpuBoard` block-level execution.
    block_break_generation: u64,
    /// Reference-clocked time of the running clocked interval (see
    /// [`Self::defer_core_cycles`]); idle with nothing pending between intervals.
    deferred_clock: Cps3DeferredClock,
}

/// Minimum core cycles retired inside one reference-clocked interval but not yet converted and
/// applied to the PPU timers and reference video profile.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Cps3DeferredClock {
    /// The caller's reference clock, advanced only when pending cycles are applied.
    clock: Cps3ReferenceBoardClock,
    /// Unconverted cycles; always below `deadline_cycles` after each deferral.
    pending_cycles: u32,
    /// Fewest pending cycles whose conversion reaches the next PPU DMA completion or VBlank
    /// edge. Zero makes the next deferral apply its cycles and recompute the deadline.
    deadline_cycles: u32,
    /// Interval totals of the applied conversions and whether one crossed a VBlank edge.
    ppu_microseconds: u32,
    video_ticks: u64,
    vblank_risen: bool,
}

/// What one reference-clocked interval applied; see [`Cps3MainCpuBus::finish_clocked_interval`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cps3ClockedIntervalTotals {
    pub clock: Cps3ReferenceBoardClock,
    pub ppu_microseconds: u32,
    pub video_ticks: u64,
    pub vblank_risen: bool,
}

/// Normalized external-address bands that contain no fixed CPS-3 device aperture, SH7604
/// on-chip register, boot-ROM/strobe window, FRAM, cache RAM or A5 readback window. Inside
/// them every ordered device check of the CPU bus misses, so an access is answered only by
/// work RAM or the program views. RAM/flash fast paths are restricted to these bands.
const CPS3_DEVICE_FREE_BANDS: [(u32, u32); 2] =
    [(0x0100_0000, 0x0300_0000), (0x0600_0000, 0x07ff_0000)];

#[inline]
fn device_free_span(address: u32, byte_len: u32) -> bool {
    let Some(end) = address.checked_add(byte_len) else {
        return false;
    };
    CPS3_DEVICE_FREE_BANDS
        .iter()
        .any(|&(start, end_exclusive)| start <= address && end <= end_exclusive)
}

impl Cps3MainCpuBus {
    /// Creates a CPU bus after proving that installed-media data reads have no RAM or FRAM overlap.
    ///
    /// Opcode images are intentionally allowed to overlap data and RAM ranges because SH-2 fetches
    /// use the separate prepared CPU-program view. An explicitly configured CPS-3 security profile
    /// additionally enables only the fixed cache-RAM staging segment. This bus owns bounded DMAC
    /// register state and can complete validated synchronous transfers. It retains ICR's exact
    /// external-IRL vector-mode configuration and resolves the mapped source latches only for
    /// board-owned delivery: reset-default VECMD selects an autovector, while VECMD requires
    /// unavailable external D7-D0 data. It has no asynchronous DMA scheduler, NMI input, other
    /// on-chip interrupt-controller features, full cache, other peripheral, or other security
    /// behavior.
    pub fn new(
        program_views: Cps3ProgramViews,
        ram: Cps3WritableRam,
    ) -> Result<Self, Cps3MainCpuBusError> {
        let fram = Cps3WritableRam::new(CPS3_FRAM_BASE_ADDRESS, CPS3_FRAM_BYTE_LEN)
            .map_err(|source| Cps3MainCpuBusError::FramInitialization { source })?;
        for region in program_views.data_regions() {
            for mapped_ram in [&ram, &fram] {
                if region.range.overlaps(mapped_ram.range()) {
                    return Err(Cps3MainCpuBusError::DataAndRamOverlap {
                        mapping: region.mapping,
                        ram_base_address: mapped_ram.base_address(),
                        ram_byte_len: mapped_ram.byte_len(),
                    });
                }
            }
        }
        let cache_ram = program_views
            .cache_ram_opcode_transform()
            .map(Cps3CacheRam::new)
            .map(Box::new);
        let ram_fast_path = u32::try_from(ram.byte_len())
            .is_ok_and(|byte_len| device_free_span(ram.base_address(), byte_len))
            && !program_views
                .program_flash_views
                .iter()
                .any(|flash| flash.range().overlaps(ram.range()));
        let flash_fetch_fast = program_views.unshadowed_flash_fetch_views();
        Ok(Self {
            program_views,
            ram,
            fram,
            eeprom: Cps3Eeprom::default(),
            scsi_trace: Cps3ScsiTraceState::default(),
            scsi_cd: None,
            sh7604_ccr: Cps3Sh7604Ccr::default(),
            sh7604_wtcnt: Cps3Sh7604Wtcnt::default(),
            sh7604_frt: Cps3Sh7604Frt::default(),
            sh7604_fmr_sbycr: Cps3Sh7604FmrSbycr::default(),
            sh7604_dmac: Cps3Sh7604Dmac::default(),
            sh7604_bsc: Cps3Sh7604Bsc::default(),
            sh7604_intc: Cps3Sh7604Intc::default(),
            sh7604_startup_handshake: Cps3Sh7604StartupHandshake::default(),
            ppu: Cps3Ppu::default(),
            reference_video_timing: Cps3ReferenceVideoTiming::default(),
            sound: Cps3Sound::default(),
            io: Cps3Io::default(),
            score_screen: Cps3ScoreScreen::default(),
            irq_acks: Cps3IrqAcks::default(),
            irq_lines: Cps3IrqLines::default(),
            unselected_ppu_bus: Cps3UnselectedPpuBusState::default(),
            unselected_io_bus: Cps3UnselectedIoBusState::default(),
            unselected_0515_bus: Cps3UnselectedIoBusState::default(),
            observed_score_screen_read_bus: Cps3UnselectedIoBusState::default(),
            boot_rom_writes: Cps3BootRomWriteState::default(),
            work_ram_watch: Cps3WorkRamWatchState::default(),
            research_instruction_pc: None,
            last_unmapped_access: None,
            cache_ram,
            ram_fast_path,
            flash_fetch_fast,
            code_epoch_extra: 0,
            block_break_generation: 0,
            deferred_clock: Cps3DeferredClock::default(),
        })
    }

    /// RAM offset of a CPU access that the ordered slow path would resolve to work RAM.
    #[inline]
    fn fast_ram_offset(&self, address: u32, byte_len: u32) -> Option<usize> {
        if !self.ram_fast_path {
            return None;
        }
        self.ram.span_offset(address, byte_len)
    }

    /// Bytes of a program-view operand span (one aligned dword at most) inside a device-free
    /// band; `None` defers to the ordered slow path.
    #[inline]
    fn fast_program_operand(&mut self, address: u32, byte_len: u32) -> Option<[u8; 4]> {
        if !device_free_span(address, byte_len) {
            return None;
        }
        self.program_views
            .read_main_cpu_operand_dword_span(address, byte_len)
    }

    /// Starts a reference-clocked interval that converts retired core cycles with `clock`.
    ///
    /// Must be paired with [`Self::finish_clocked_interval`], which hands the advanced clock back.
    pub(crate) fn begin_clocked_interval(&mut self, clock: Cps3ReferenceBoardClock) {
        debug_assert_eq!(self.deferred_clock.pending_cycles, 0);
        self.deferred_clock = Cps3DeferredClock {
            clock,
            ..Cps3DeferredClock::default()
        };
    }

    /// Defers one instruction's (or interrupt entry's) minimum core cycles.
    ///
    /// The cycles are converted and applied to the PPU timers and reference video profile only
    /// once the pending total reaches the next PPU DMA completion or VBlank edge. Until then no
    /// device-visible event can occur: both clock domains only accumulate remainders, so
    /// converting the pending total at the deadline instruction and applying it (PPU first, then
    /// video, as per-instruction advancing does) yields the same clock, timers, and IRQ10/IRQ12
    /// latching at the same instruction. Every device access outside work RAM and program flash
    /// first applies the pending cycles (see [`Self::sync_deferred_clocked_time`]), so devices
    /// never observe stale timers.
    #[inline]
    pub(crate) fn defer_core_cycles(&mut self, core_cycles: u8) {
        let pending = self
            .deferred_clock
            .pending_cycles
            .saturating_add(u32::from(core_cycles));
        self.deferred_clock.pending_cycles = pending;
        if pending >= self.deferred_clock.deadline_cycles {
            self.apply_deferred_core_cycles();
            self.deferred_clock.deadline_cycles = self.next_clocked_event_cycles();
        }
    }

    /// Converts and applies all pending cycles.
    fn apply_deferred_core_cycles(&mut self) {
        let cycles = std::mem::take(&mut self.deferred_clock.pending_cycles);
        if cycles == 0 {
            return;
        }
        let advance = self.deferred_clock.clock.advance_core_cycle_batch(cycles);
        let deferred = &mut self.deferred_clock;
        deferred.ppu_microseconds = deferred
            .ppu_microseconds
            .saturating_add(advance.ppu_elapsed_microseconds);
        deferred.video_ticks = deferred
            .video_ticks
            .saturating_add(advance.reference_video_ticks);
        if advance.ppu_elapsed_microseconds > 0 {
            self.advance_ppu_time(advance.ppu_elapsed_microseconds);
        }
        if advance.reference_video_ticks > 0
            && self.advance_reference_video_ticks_with_edge(advance.reference_video_ticks)
        {
            self.deferred_clock.vblank_risen = true;
        }
    }

    /// Fewest core cycles from the current clock state whose conversion reaches the next PPU
    /// DMA completion or reference VBlank edge.
    fn next_clocked_event_cycles(&self) -> u32 {
        let clock = &self.deferred_clock.clock;
        let video =
            clock.core_cycles_until_video_ticks(self.reference_video_timing.ticks_until_vblank());
        let ppu = self
            .ppu
            .next_dma_completion_microseconds()
            .map_or(u64::MAX, |remaining| {
                clock.core_cycles_until_ppu_microseconds(remaining)
            });
        u32::try_from(video.min(ppu)).unwrap_or(u32::MAX)
    }

    /// Applies the cycles still pending (always short of the next event) and ends the interval.
    pub(crate) fn finish_clocked_interval(&mut self) -> Cps3ClockedIntervalTotals {
        self.apply_deferred_core_cycles();
        let deferred = std::mem::take(&mut self.deferred_clock);
        Cps3ClockedIntervalTotals {
            clock: deferred.clock,
            ppu_microseconds: deferred.ppu_microseconds,
            video_ticks: deferred.video_ticks,
            vblank_risen: deferred.vblank_risen,
        }
    }

    /// Brings PPU and video time up to date before a device access. Pending cycles are always
    /// short of the next event, so this never latches an IRQ; the access itself may reschedule
    /// a PPU DMA, so the deadline is recomputed after the current instruction.
    #[inline]
    fn sync_deferred_clocked_time(&mut self) {
        self.block_break_generation = self.block_break_generation.wrapping_add(1);
        if self.deferred_clock.pending_cycles != 0 {
            let vblank_risen = self.deferred_clock.vblank_risen;
            self.apply_deferred_core_cycles();
            debug_assert_eq!(
                self.deferred_clock.vblank_risen, vblank_risen,
                "pending cycles never reach a VBlank edge unapplied"
            );
        }
        self.deferred_clock.deadline_cycles = 0;
    }

    /// Answers an ordinary data read from work RAM or a program-flash operand exactly as the
    /// first two steps of the ordered [`Sh2Bus`] read path would; `None` defers to that path.
    #[inline]
    pub(crate) fn read_fast<const N: usize>(&mut self, address: u32) -> Option<[u8; N]> {
        let address = sh7604_external_address(address);
        let mut out = [0; N];
        if let Some(offset) = self.fast_ram_offset(address, N as u32) {
            out.copy_from_slice(&self.ram.bytes()[offset..offset + N]);
            return Some(out);
        }
        let bytes = self.fast_program_operand(address, N as u32)?;
        out.copy_from_slice(&bytes[..N]);
        Some(out)
    }

    /// Performs an ordinary data write to work RAM exactly as the first step of the ordered
    /// [`Sh2Bus`] write path would; `false` defers to that path without side effects.
    #[inline]
    pub(crate) fn write_fast(&mut self, address: u32, bytes: &[u8]) -> bool {
        let address = sh7604_external_address(address);
        let Some(offset) = self.fast_ram_offset(address, bytes.len() as u32) else {
            return false;
        };
        self.write_ram_fast(offset, address, bytes);
        true
    }

    /// Stores a span already validated by [`Self::fast_ram_offset`] and records each byte in the
    /// work-RAM watch exactly as the ordered byte path would.
    #[inline]
    fn write_ram_fast(&mut self, offset: usize, address: u32, bytes: &[u8]) {
        self.ram.bytes_mut()[offset..offset + bytes.len()].copy_from_slice(bytes);
        for (index, &value) in bytes.iter().enumerate() {
            let byte_address = address.wrapping_add(index as u32);
            self.note_work_ram_watch_write(byte_address, value, Cps3WorkRamWatchSource::Cpu);
        }
    }

    pub fn program_views(&self) -> &Cps3ProgramViews {
        &self.program_views
    }

    /// Returns the persistent 128-byte mainboard EEPROM image.
    ///
    /// The EEPROM's proxy read latch is intentionally volatile and excluded from this snapshot.
    /// The core does not choose a host path, board identity, or save-state format.
    pub const fn eeprom_storage(&self) -> Cps3EepromStorage {
        self.eeprom.storage()
    }

    /// Replaces only the persistent mainboard EEPROM image.
    ///
    /// A host owns persistence isolation. This preserves the proxy's current volatile read latch,
    /// matching a backing-store replacement rather than fabricating a device reset.
    pub fn replace_eeprom_storage(&mut self, storage: Cps3EepromStorage) {
        self.eeprom.replace_storage(storage);
    }

    /// Returns bounded trace-only diagnostics for selected WD33C93 byte lanes.
    ///
    /// The board does not return a controller value or retain controller register state. Every
    /// selected trace access remains an execution error until a caller-provided real-media trace
    /// establishes the required SCSI behavior.
    pub const fn scsi_trace_state(&self) -> Cps3ScsiTraceState {
        self.scsi_trace
    }

    /// Returns the observable state of the exact byte-wide SH7604 CCR segment.
    pub const fn sh7604_ccr_state(&self) -> Cps3Sh7604CcrState {
        self.sh7604_ccr.state()
    }

    /// Returns the observable state of the exact two-byte SH7604 WTCNT segment.
    pub const fn sh7604_wtcnt_state(&self) -> Cps3Sh7604WtcntState {
        self.sh7604_wtcnt.state()
    }

    /// Returns the observable state of the bounded SH7604 FRT register window.
    pub const fn sh7604_frt_state(&self) -> Cps3Sh7604FrtState {
        self.sh7604_frt.state()
    }

    /// Returns the observable state of the exact two-byte SH7604 FMR/SBYCR segment.
    pub const fn sh7604_fmr_sbycr_state(&self) -> Cps3Sh7604FmrSbycrState {
        self.sh7604_fmr_sbycr.state()
    }

    /// Returns the CPU-visible state of the bounded SH7604 BSC register block.
    pub const fn sh7604_bsc_state(&self) -> Cps3Sh7604BscState {
        self.sh7604_bsc.state()
    }

    /// Returns the bounded SH7604 ICR configuration state.
    pub const fn sh7604_intc_state(&self) -> Cps3Sh7604IntcState {
        self.sh7604_intc.state()
    }

    /// Returns the CPU-visible SH7604 DMAC register checkpoint.
    ///
    /// This checkpoint records register-visible state; it is not a transfer history or timing log.
    pub const fn sh7604_dmac_state(&self) -> Cps3Sh7604DmacState {
        self.sh7604_dmac.state()
    }

    /// Returns the register-visible sprite-list DMA checkpoint.
    ///
    /// A pending snapshot stays busy until a board scheduler provides the completion event.
    pub const fn ppu_state(&self) -> Cps3PpuState {
        self.ppu.state()
    }

    /// Borrows the PPU's DMA-latched display state for one synchronous renderer pass.
    pub fn ppu_render_view(&self) -> Cps3PpuRenderView<'_> {
        self.ppu.render_view()
    }

    /// Returns the register-visible state of the bounded CPS-3 sound device.
    pub const fn sound_state(&self) -> Cps3SoundState {
        self.sound.state()
    }

    /// Writes the research mixer's advanced voice cursors back into the sound device.
    pub(crate) fn store_sound_voice_cursors(
        &mut self,
        cursors: [(u32, u32); crate::sound::CPS3_SOUND_VOICE_COUNT],
    ) {
        self.sound.store_voice_cursors(cursors);
    }

    /// Reads one signed research-audio sample byte from the flat graphics-source window.
    ///
    /// `graphics_source_offset` is the already-decoded linear offset after the
    /// `0x0040_0000` guest bias is removed (and after the research mixer's endian XOR).
    /// Missing mappings contribute `None` so the mixer can treat them as silence.
    pub(crate) fn read_research_audio_sample_i8(&self, graphics_source_offset: u32) -> Option<i8> {
        self.program_views
            .read_graphics_source_u8(graphics_source_offset)
            .map(|byte| byte as i8)
    }

    /// Returns the caller-controlled digital-input and cabinet-output checkpoint.
    pub const fn io_state(&self) -> Cps3IoState {
        self.io.state()
    }

    /// Returns the bounded score-screen register checkpoint.
    pub const fn score_screen_state(&self) -> Cps3ScoreScreenState {
        self.score_screen.state()
    }

    /// Borrows compact score-screen RAM and its retained registers for rendering.
    pub fn score_screen_render_view(&self) -> Cps3ScoreScreenRenderView<'_> {
        self.score_screen.render_view()
    }

    /// Returns write-only interrupt-acknowledge counters for the mapped source latches.
    pub const fn irq_ack_state(&self) -> Cps3IrqAckState {
        self.irq_acks.state()
    }

    /// Returns CPS-3 interrupt-source latch levels before SH7604 external-IRL resolution.
    pub const fn irq_state(&self) -> Cps3IrqState {
        self.irq_lines.state()
    }

    /// Returns the caller-driven phase in the initial reference video timing profile.
    pub const fn reference_video_timing_state(&self) -> Cps3ReferenceVideoTimingState {
        self.reference_video_timing.state()
    }

    /// Reads one logical byte from score-screen RAM without exposing unselected physical lanes.
    pub fn score_screen_ram_byte(&self, offset: usize) -> Option<u8> {
        self.score_screen.ram_byte(offset)
    }

    /// Replaces both active-low digital input ports with caller-supplied values.
    pub fn set_inputs(&mut self, inputs: u32, extra_inputs: u32) {
        self.io.set_inputs(inputs, extra_inputs);
    }

    /// Returns bounded diagnostics for the exact range where no PPU device is selected.
    pub const fn unselected_ppu_bus_state(&self) -> Cps3UnselectedPpuBusState {
        self.unselected_ppu_bus
    }

    /// Returns bounded diagnostics for the exact range where no I/O device is selected.
    pub const fn unselected_io_bus_state(&self) -> Cps3UnselectedIoBusState {
        self.unselected_io_bus
    }

    /// Returns bounded diagnostics for the exact unselected `0x05150000..=0x05150003` range.
    pub const fn unselected_0515_bus_state(&self) -> Cps3UnselectedIoBusState {
        self.unselected_0515_bus
    }

    /// Returns diagnostics for the one observed no-handler score-screen byte read.
    ///
    /// This state does not widen the score-screen map or authorize word, longword, write, or
    /// instruction-fetch behavior.
    pub const fn observed_score_screen_read_bus_state(&self) -> Cps3UnselectedIoBusState {
        self.observed_score_screen_read_bus
    }

    /// Returns bounded diagnostics for discarded writes to mapped boot ROM.
    pub const fn boot_rom_write_state(&self) -> Cps3BootRomWriteState {
        self.boot_rom_writes
    }

    /// Research-only write watch for the sfiii3n busy-wait work-RAM control block.
    pub fn work_ram_watch_state(&self) -> &Cps3WorkRamWatchState {
        &self.work_ram_watch
    }

    /// Stamps the SH-2 instruction PC used to attribute subsequent watched work-RAM stores.
    pub fn set_research_instruction_pc(&mut self, pc: Option<u32>) {
        self.research_instruction_pc = pc;
    }

    #[inline]
    fn note_work_ram_watch_write(
        &mut self,
        address: u32,
        value: u8,
        source: Cps3WorkRamWatchSource,
    ) {
        let instruction_pc = match source {
            Cps3WorkRamWatchSource::Cpu => self.research_instruction_pc,
            Cps3WorkRamWatchSource::Dmac => None,
        };
        self.work_ram_watch
            .record_byte(address, value, source, instruction_pc);
    }

    /// Returns context for the latest rejected CPU transaction since the current execution step.
    ///
    /// Callers that run a CPU instruction should clear this before stepping so a later unrelated
    /// bus failure cannot be associated with stale context.
    pub const fn last_unmapped_access(&self) -> Option<Cps3UnmappedBusAccess> {
        self.last_unmapped_access
    }

    /// Advances only the explicitly scheduled PPU DMA completion timers.
    ///
    /// CPU retirement does not imply elapsed board time; a host scheduler must call this method.
    /// Character/palette completion asserts the mapped IRQ10 source latch. Sprite-list completion
    /// only clears its busy state: it does not synthesize an IRQ source.
    pub fn advance_ppu_time(&mut self, elapsed_microseconds: u32) {
        let completion = self.ppu.advance_time(elapsed_microseconds);
        if completion.character_palette_dma_completed() {
            self.irq_lines.assert(Cps3IrqAckLine::Irq10);
            self.block_break_generation = self.block_break_generation.wrapping_add(1);
        }
    }

    /// Latches CPS-3 VBlank source IRQ12 for one caller-observed VBlank rising edge.
    ///
    /// The source remains asserted until its exact acknowledge aperture is written; leaving
    /// VBlank never clears it.
    pub fn signal_vblank_rising(&mut self) {
        self.irq_lines.assert(Cps3IrqAckLine::Irq12);
        self.block_break_generation = self.block_break_generation.wrapping_add(1);
    }

    /// See the `block_break_generation` field.
    #[inline]
    pub(crate) const fn block_break_generation(&self) -> u64 {
        self.block_break_generation
    }

    /// Advances only the initial mature-oracle reference video profile.
    ///
    /// This is independent from PPU DMA time. A crossing of the profile's VBlank boundary latches
    /// IRQ12; the profile is not a hardware timing or reset-phase claim.
    pub fn advance_reference_video_ticks(&mut self, ticks: u64) {
        let _ = self.advance_reference_video_ticks_with_edge(ticks);
    }

    /// Advances the caller-owned reference-video profile and reports whether this advance crossed
    /// a VBlank boundary. This remains a bounded scheduler fact rather than a hardware clock.
    pub(crate) fn advance_reference_video_ticks_with_edge(&mut self, ticks: u64) -> bool {
        if self.reference_video_timing.advance(ticks) {
            self.signal_vblank_rising();
            true
        } else {
            false
        }
    }

    pub(crate) fn resolve_pending_irl(&self) -> Cps3Sh7604InterruptResolution {
        self.sh7604_intc.resolve_pending_irl(self.irq_lines.state())
    }

    pub fn opcode_contains_instruction(&self, address: u32) -> bool {
        let address = sh7604_external_address(address);
        self.cache_ram
            .as_ref()
            .is_some_and(|cache_ram| cache_ram.contains_instruction(address))
            || self.program_views.opcode_contains_instruction(address)
    }

    /// Reads a big-endian CPS-3 boot vector from the prepared opcode view only.
    ///
    /// CPS-3 boot vectors are CPU-visible instructions/data after the caller-owned security
    /// transform, so raw installed-media reads must never be used here. One vector must also be
    /// wholly contained by a single prepared opcode image; adjacent images cannot be stitched.
    pub(crate) fn opcode_u32_be(&self, address: u32) -> Option<u32> {
        self.program_views.fetch_opcode_u32_be(address)
    }

    pub(crate) fn accepts_initial_stack_pointer(&self, stack_pointer: u32) -> bool {
        self.ram
            .accepts_initial_stack_pointer(sh7604_external_address(stack_pointer))
    }

    pub fn ram_byte(&self, address: u32) -> Result<u8, Cps3BusError> {
        self.ram
            .byte_at(address)
            .ok_or(Cps3BusError::UnmappedAddress { address })
    }

    pub(crate) fn clear_last_unmapped_access(&mut self) {
        self.last_unmapped_access = None;
    }

    fn unmapped_address_error(
        &mut self,
        requested_address: u32,
        normalized_address: u32,
        width: Cps3BusAccessWidth,
        direction: Cps3UnmappedBusAccessDirection,
    ) -> Cps3BusError {
        self.last_unmapped_access = Some(Cps3UnmappedBusAccess {
            requested_address,
            normalized_address,
            width,
            direction,
        });
        Cps3BusError::UnmappedAddress {
            address: requested_address,
        }
    }

    /// Research: current contents of every flash-backed SIMM lane as (slot, lane, bytes).
    pub fn dump_simm_lanes(&self) -> Vec<(u8, u8, Vec<u8>)> {
        self.program_views.dump_flash_lanes()
    }

    /// Attaches a WD33C93 + CD-ROM (CD sets only). Without it the aperture stays a trace stop.
    pub fn attach_scsi_cd(&mut self, image: crate::scsi_cd::Cps3CdImageHandle) {
        self.scsi_cd = Some(Box::new(crate::scsi_cd::Cps3Wd33c93::new(image)));
    }

    pub fn scsi_cd(&self) -> Option<&crate::scsi_cd::Cps3Wd33c93> {
        self.scsi_cd.as_deref()
    }

    /// Fits the WD33C93 with nothing on the SCSI bus (cabinet without a CD drive).
    pub fn attach_scsi_without_drive(&mut self) {
        self.scsi_cd = Some(Box::new(crate::scsi_cd::Cps3Wd33c93::without_drive()));
    }

    /// Byte lanes 1 (address/aux status) and 3 (selected register) of 0x05140000.
    fn scsi_cd_access(
        &mut self,
        address: u32,
        len: usize,
        write: Option<&[u8]>,
    ) -> Option<[u8; 4]> {
        let controller = self.scsi_cd.as_deref_mut()?;
        let base = crate::cps3_scsi_trace::CPS3_SCSI_WD33C93_INDIRECT_BASE_ADDRESS;
        if address.checked_add(len as u32)? <= base || address >= base + 4 {
            return None;
        }
        let mut out = [0_u8; 4];
        for i in 0..len {
            let Some(lane) = (address + i as u32).checked_sub(base).filter(|l| *l < 4) else {
                continue;
            };
            match (lane, write) {
                (1, Some(bytes)) => controller.write_address(bytes[i]),
                (3, Some(bytes)) => controller.write_register(bytes[i]),
                (1, None) => out[i] = controller.read_aux_status(),
                (3, None) => out[i] = controller.read_register(),
                _ => {}
            }
        }
        Some(out)
    }

    fn trace_scsi_read(
        &mut self,
        requested_address: u32,
        normalized_address: u32,
        width: Cps3BusAccessWidth,
    ) -> Option<Cps3BusError> {
        let access = Cps3ScsiTraceAccess::read(requested_address, normalized_address, width)?;
        self.scsi_trace.record(access);
        Some(Cps3BusError::ScsiTraceRequired { access })
    }

    fn trace_scsi_write(
        &mut self,
        requested_address: u32,
        normalized_address: u32,
        width: Cps3BusAccessWidth,
        bytes: &[u8],
    ) -> Option<Cps3BusError> {
        let access =
            Cps3ScsiTraceAccess::write(requested_address, normalized_address, width, bytes)?;
        self.scsi_trace.record(access);
        Some(Cps3BusError::ScsiTraceRequired { access })
    }

    fn read_graphics_flash_bytes<const BYTE_LEN: usize>(
        &self,
        requested_address: u32,
        normalized_address: u32,
    ) -> Result<[u8; BYTE_LEN], Cps3BusError> {
        let graphics_flash_bank = self.ppu.state().graphics_flash_bank();
        let window_offset = normalized_address - CPS3_GRAPHICS_FLASH_BASE_ADDRESS;
        let mut bytes = [0_u8; BYTE_LEN];
        for (offset, byte) in bytes.iter_mut().enumerate() {
            let source_offset = window_offset.checked_add(offset as u32).ok_or(
                Cps3BusError::GraphicsFlashSourceUnmapped {
                    address: requested_address,
                    graphics_flash_bank,
                },
            )?;
            *byte = self
                .program_views
                .read_main_cpu_graphics_flash_u8(graphics_flash_bank, source_offset)
                .ok_or(Cps3BusError::GraphicsFlashSourceUnmapped {
                    address: requested_address,
                    graphics_flash_bank,
                })?;
        }
        Ok(bytes)
    }

    fn finish_ppu_write(
        &mut self,
        result: Result<bool, crate::Cps3PpuError>,
    ) -> Result<bool, Cps3BusError> {
        let mapped = result.map_err(Cps3BusError::Ppu)?;
        if !mapped {
            return Ok(false);
        }
        let program_views = &self.program_views;
        self.ppu
            .run_pending_character_dma(program_views.graphics_source_reader())
            .map_err(Cps3BusError::Ppu)?;
        self.ppu
            .run_pending_palette_dma(program_views.graphics_source_reader())
            .map_err(Cps3BusError::Ppu)?;
        Ok(true)
    }

    fn finish_dmac_write(
        &mut self,
        result: Result<bool, Cps3Sh7604DmacTransferRequest>,
    ) -> Result<bool, Cps3BusError> {
        match result {
            Ok(mapped) => Ok(mapped),
            Err(request) => {
                self.run_pending_dmac_transfers(request)?;
                Ok(true)
            }
        }
    }

    fn run_pending_dmac_transfers(
        &mut self,
        first: Cps3Sh7604DmacTransferRequest,
    ) -> Result<(), Cps3BusError> {
        let mut next = Some(first);
        for _ in 0..CPS3_SH7604_DMAC_CHANNEL_COUNT {
            let Some(request) = next else {
                return Ok(());
            };
            if request.channel_control & DMA_INTERRUPT_ENABLE_BIT != 0 {
                let vector = self
                    .sh7604_dmac
                    .state()
                    .interrupt_vector(usize::from(request.channel))
                    .unwrap_or(0);
                return Err(dmac_transfer_unsupported(
                    request,
                    Cps3DmacTransferBoundary::InterruptControllerUnavailable { vector },
                ));
            }

            let plan = Cps3Sh7604DmacTransferPlan::new(request)
                .map_err(|error| dmac_transfer_unsupported(request, dmac_plan_boundary(error)))?;
            self.validate_dmac_transfer(plan)
                .map_err(|boundary| dmac_transfer_unsupported(request, boundary))?;
            self.execute_dmac_transfer(plan)
                .map_err(|boundary| dmac_transfer_unsupported(request, boundary))?;
            self.sh7604_dmac.complete_transfer(request.channel);
            next = self.sh7604_dmac.next_transfer_request();
        }
        debug_assert!(next.is_none());
        Ok(())
    }

    fn validate_dmac_transfer(
        &self,
        plan: Cps3Sh7604DmacTransferPlan,
    ) -> Result<(), Cps3DmacTransferBoundary> {
        plan.try_for_each_group(|source, destination, byte_len| {
            for offset in 0..byte_len as u32 {
                let source = source.wrapping_add(offset);
                if !self.dmac_source_is_mapped(source) {
                    return Err(Cps3DmacTransferBoundary::UnmappedSource { address: source });
                }
            }
            if dmac_discards_boot_open_bus_longword(destination, byte_len) {
                return Ok(());
            }
            if self
                .program_views
                .program_flash_contains_span(destination, byte_len as u32)
            {
                return Ok(());
            }
            if graphics_flash_contains(destination, byte_len, 0) {
                return Ok(());
            }
            for offset in 0..byte_len as u32 {
                self.validate_dmac_destination(destination.wrapping_add(offset))?;
            }
            Ok(())
        })
    }

    fn execute_dmac_transfer(
        &mut self,
        plan: Cps3Sh7604DmacTransferPlan,
    ) -> Result<(), Cps3DmacTransferBoundary> {
        self.code_epoch_extra = self.code_epoch_extra.wrapping_add(1);
        plan.try_for_each_group(|source, destination, byte_len| {
            let mut bytes = [0_u8; 16];
            for (offset, byte) in bytes[..byte_len].iter_mut().enumerate() {
                *byte = self.dmac_read_u8(source.wrapping_add(offset as u32))?;
            }
            if dmac_discards_boot_open_bus_longword(destination, byte_len) {
                return Ok(());
            }
            if self
                .program_views
                .program_flash_contains_span(destination, byte_len as u32)
            {
                return self
                    .program_views
                    .write_program_flash_transaction(destination, &bytes[..byte_len])
                    .map_err(|_| Cps3DmacTransferBoundary::ProgramFlashWriteRejected {
                        address: destination,
                        byte_len,
                    });
            }
            if graphics_flash_contains(destination, byte_len, 0) {
                let bank = self.ppu.state().graphics_flash_bank();
                return self
                    .program_views
                    .write_graphics_flash_transaction(bank, destination, &bytes[..byte_len])
                    .map_err(|_| Cps3DmacTransferBoundary::ProgramFlashWriteRejected {
                        address: destination,
                        byte_len,
                    });
            }
            for (offset, byte) in bytes[..byte_len].iter().copied().enumerate() {
                self.dmac_write_u8(destination.wrapping_add(offset as u32), byte)?;
            }
            Ok(())
        })
    }

    fn dmac_source_is_mapped(&self, address: u32) -> bool {
        self.cache_ram
            .as_ref()
            .and_then(|cache_ram| cache_ram.read_data_u8(address))
            .is_some()
            || self.program_views.read_data_u8(address).is_some()
            || self.ram.byte_at(address).is_some()
    }

    fn dmac_read_u8(&self, address: u32) -> Result<u8, Cps3DmacTransferBoundary> {
        self.cache_ram
            .as_ref()
            .and_then(|cache_ram| cache_ram.read_data_u8(address))
            .or_else(|| self.program_views.read_data_u8(address))
            .or_else(|| self.ram.byte_at(address))
            .ok_or(Cps3DmacTransferBoundary::UnmappedSource { address })
    }

    fn validate_dmac_destination(&self, address: u32) -> Result<(), Cps3DmacTransferBoundary> {
        if self
            .program_views
            .physical_boot_flash_contains_span(address, 1)
        {
            return Ok(());
        }
        if self.program_views.program_flash_contains_span(address, 1) {
            return Ok(());
        }
        if self.program_views.contains_data_address(address) {
            return Err(Cps3DmacTransferBoundary::ReadOnlyProgramDestination { address });
        }
        if self
            .cache_ram
            .as_ref()
            .and_then(|cache_ram| cache_ram.read_data_u8(address))
            .is_some()
            || self.ram.byte_at(address).is_some()
        {
            return Ok(());
        }
        Err(Cps3DmacTransferBoundary::UnmappedDestination { address })
    }

    fn dmac_write_u8(&mut self, address: u32, value: u8) -> Result<(), Cps3DmacTransferBoundary> {
        if self
            .program_views
            .physical_boot_flash_contains_span(address, 1)
        {
            self.boot_rom_writes
                .record_write(address, Cps3BusAccessWidth::Byte);
            return Ok(());
        }
        if self.program_views.program_flash_contains_span(address, 1) {
            return self
                .program_views
                .write_program_flash_transaction(address, &[value])
                .map_err(|_| Cps3DmacTransferBoundary::ProgramFlashWriteRejected {
                    address,
                    byte_len: 1,
                });
        }
        if self.program_views.contains_data_address(address) {
            return Err(Cps3DmacTransferBoundary::ReadOnlyProgramDestination { address });
        }
        if self
            .cache_ram
            .as_mut()
            .is_some_and(|cache_ram| cache_ram.write_data_u8(address, value))
        {
            return Ok(());
        }
        if self.ram.write_byte(address, value) {
            self.note_work_ram_watch_write(address, value, Cps3WorkRamWatchSource::Dmac);
            return Ok(());
        }
        Err(Cps3DmacTransferBoundary::UnmappedDestination { address })
    }
}

impl Sh2Bus for Cps3MainCpuBus {
    type Error = Cps3BusError;

    #[inline(always)]
    fn code_cache_epoch(&self) -> Option<u64> {
        Some(
            self.program_views
                .code_generation()
                .wrapping_add(self.code_epoch_extra),
        )
    }

    /// Only unshadowed program-flash fetches are cacheable: their opcode bytes come solely from
    /// one flash view whose every mutation advances [`Cps3ProgramViews::code_generation`].
    #[inline(always)]
    fn code_cacheable(&self, address: u32) -> bool {
        let address = sh7604_external_address(address);
        address & 1 == 0
            && self
                .flash_fetch_fast
                .iter()
                .any(|&(start, end_exclusive, _)| address >= start && address < end_exclusive)
    }

    #[inline(always)]
    fn fetch_u16(
        &mut self,
        address: u32,
        endianness: Sh2Endianness,
    ) -> Result<Option<u16>, Self::Error> {
        let address = sh7604_external_address(address);
        if address & 1 != 0 {
            return Ok(None);
        }
        for &(start, end_exclusive, index) in &self.flash_fetch_fast {
            if address >= start && address < end_exclusive {
                if let Some(word) = self.program_views.flash_view_dword_cached(index, address) {
                    let bytes = word.to_be_bytes();
                    let lane = (address & 2) as usize;
                    let pair = [bytes[lane], bytes[lane + 1]];
                    return Ok(Some(match endianness {
                        Sh2Endianness::Big => u16::from_be_bytes(pair),
                        Sh2Endianness::Little => u16::from_le_bytes(pair),
                    }));
                }
                break;
            }
        }
        let pair = match self.cache_ram.as_ref() {
            Some(cache_ram) => match (
                cache_ram.fetch_opcode_u8(address),
                cache_ram.fetch_opcode_u8(address.wrapping_add(1)),
            ) {
                (Some(first), Some(next)) => Some([first, next]),
                (None, None) => self.program_views.fetch_opcode_pair(address),
                _ => None,
            },
            None => self.program_views.fetch_opcode_pair(address),
        };
        Ok(pair.map(|bytes| match endianness {
            Sh2Endianness::Big => u16::from_be_bytes(bytes),
            Sh2Endianness::Little => u16::from_le_bytes(bytes),
        }))
    }

    fn fetch_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        let requested_address = address;
        let address = sh7604_external_address(address);
        if let Some(value) = self
            .cache_ram
            .as_ref()
            .and_then(|cache_ram| cache_ram.fetch_opcode_u8(address))
        {
            return Ok(value);
        }
        self.program_views.fetch_opcode_u8(address).ok_or_else(|| {
            self.unmapped_address_error(
                requested_address,
                address,
                Cps3BusAccessWidth::Byte,
                Cps3UnmappedBusAccessDirection::InstructionFetch,
            )
        })
    }

    fn read_u16(
        &mut self,
        address: u32,
        endianness: Sh2Endianness,
    ) -> Result<Option<u16>, Self::Error> {
        let requested_address = address;
        let address = sh7604_external_address(address);
        if let Some(offset) = self.fast_ram_offset(address, 2) {
            let bytes = [self.ram.bytes()[offset], self.ram.bytes()[offset + 1]];
            return Ok(Some(match endianness {
                Sh2Endianness::Big => u16::from_be_bytes(bytes),
                Sh2Endianness::Little => u16::from_le_bytes(bytes),
            }));
        }
        if let Some(bytes) = self.fast_program_operand(address, 2) {
            let bytes = [bytes[0], bytes[1]];
            return Ok(Some(match endianness {
                Sh2Endianness::Big => u16::from_be_bytes(bytes),
                Sh2Endianness::Little => u16::from_le_bytes(bytes),
            }));
        }
        self.sync_deferred_clocked_time();
        if let Some(bytes) = self.scsi_cd_access(address, 2, None) {
            let bytes: [u8; 2] = bytes[..2].try_into().expect("scsi width");
            return Ok(Some(match endianness {
                Sh2Endianness::Big => u16::from_be_bytes(bytes),
                Sh2Endianness::Little => u16::from_le_bytes(bytes),
            }));
        }
        if let Some(error) =
            self.trace_scsi_read(requested_address, address, Cps3BusAccessWidth::Word)
        {
            return Err(error);
        }
        if graphics_flash_contains(address, 2, 1) {
            let bytes = self.read_graphics_flash_bytes::<2>(requested_address, address)?;
            let value = match endianness {
                Sh2Endianness::Big => u16::from_be_bytes(bytes),
                Sh2Endianness::Little => u16::from_le_bytes(bytes),
            };
            return Ok(Some(value));
        }
        if unselected_ppu_bus_contains(address, 2, 1) {
            self.unselected_ppu_bus
                .record_read(address, Cps3BusAccessWidth::Word);
            return Ok(Some(0));
        }
        if unselected_io_bus_contains(address, 2, 1) {
            self.unselected_io_bus
                .record_read(address, Cps3BusAccessWidth::Word);
            return Ok(Some(0));
        }
        if unselected_0515_bus_contains(address, 2, 1) {
            self.unselected_0515_bus
                .record_read(address, Cps3BusAccessWidth::Word);
            return Ok(Some(0));
        }
        if let Some(value) = self.eeprom.read_u16(address, endianness) {
            return Ok(Some(value));
        }
        if self.irq_acks.contains_u16(address) {
            return Ok(Some(0));
        }
        if let Some(value) = self.score_screen.read_u16(address, endianness) {
            return Ok(Some(value));
        }
        if let Some(value) = self.io.read_u16(address, endianness) {
            return Ok(Some(value));
        }
        if let Some(value) = self.sound.read_u16(address, endianness) {
            return Ok(Some(value));
        }
        if let Some(value) = self.ppu.read_u16(address, endianness) {
            return Ok(Some(value));
        }
        if let Some(value) = self.sh7604_intc.read_u16(address) {
            return Ok(Some(value));
        }
        if address == CPS3_SH7604_CCR_ADDRESS {
            return Ok(Some(self.sh7604_ccr.read_u16()));
        }
        if sh7604_wtcnt_is_word_address(address) {
            return Ok(Some(self.sh7604_wtcnt.read_u16()));
        }
        if let Some(value) = self.sh7604_frt.read_u16(address) {
            return Ok(Some(value));
        }
        if sh7604_fmr_sbycr_is_word_address(address) {
            return Ok(Some(self.sh7604_fmr_sbycr.read_u16()));
        }
        if let Some(value) = self.sh7604_dmac.read_u16(address) {
            return Ok(Some(value));
        }
        if let Some(value) = self.sh7604_bsc.read_u16(address) {
            return Ok(Some(value));
        }
        Ok(sh7604_a5_readback_u16(address))
    }

    fn read_u32(
        &mut self,
        address: u32,
        endianness: Sh2Endianness,
    ) -> Result<Option<u32>, Self::Error> {
        let requested_address = address;
        let address = sh7604_external_address(address);
        if let Some(offset) = self.fast_ram_offset(address, 4) {
            let mut bytes = [0; 4];
            bytes.copy_from_slice(&self.ram.bytes()[offset..offset + 4]);
            return Ok(Some(match endianness {
                Sh2Endianness::Big => u32::from_be_bytes(bytes),
                Sh2Endianness::Little => u32::from_le_bytes(bytes),
            }));
        }
        if let Some(bytes) = self.fast_program_operand(address, 4) {
            return Ok(Some(match endianness {
                Sh2Endianness::Big => u32::from_be_bytes(bytes),
                Sh2Endianness::Little => u32::from_le_bytes(bytes),
            }));
        }
        self.sync_deferred_clocked_time();
        if let Some(bytes) = self.scsi_cd_access(address, 4, None) {
            let bytes: [u8; 4] = bytes[..4].try_into().expect("scsi width");
            return Ok(Some(match endianness {
                Sh2Endianness::Big => u32::from_be_bytes(bytes),
                Sh2Endianness::Little => u32::from_le_bytes(bytes),
            }));
        }
        if let Some(error) =
            self.trace_scsi_read(requested_address, address, Cps3BusAccessWidth::Long)
        {
            return Err(error);
        }
        if address == CPS3_SH7604_INTC_ICR_ADDRESS {
            return Err(self.unmapped_address_error(
                requested_address,
                address,
                Cps3BusAccessWidth::Long,
                Cps3UnmappedBusAccessDirection::Read,
            ));
        }
        if graphics_flash_contains(address, 4, 3) {
            let bytes = self.read_graphics_flash_bytes::<4>(requested_address, address)?;
            let value = match endianness {
                Sh2Endianness::Big => u32::from_be_bytes(bytes),
                Sh2Endianness::Little => u32::from_le_bytes(bytes),
            };
            return Ok(Some(value));
        }
        if unselected_ppu_bus_contains(address, 4, 3) {
            self.unselected_ppu_bus
                .record_read(address, Cps3BusAccessWidth::Long);
            return Ok(Some(0));
        }
        if unselected_io_bus_contains(address, 4, 3) {
            self.unselected_io_bus
                .record_read(address, Cps3BusAccessWidth::Long);
            return Ok(Some(0));
        }
        if unselected_0515_bus_contains(address, 4, 3) {
            self.unselected_0515_bus
                .record_read(address, Cps3BusAccessWidth::Long);
            return Ok(Some(0));
        }
        if let Some(value) = self.eeprom.read_u32(address, endianness) {
            return Ok(Some(value));
        }
        if self.irq_acks.contains_u32(address) {
            return Ok(Some(0));
        }
        if let Some(value) = self.score_screen.read_u32(address, endianness) {
            return Ok(Some(value));
        }
        if let Some(value) = self.io.read_u32(address, endianness) {
            return Ok(Some(value));
        }
        if let Some(value) = self.sound.read_u32(address, endianness) {
            return Ok(Some(value));
        }
        if let Some(value) = self.ppu.read_u32(address, endianness) {
            return Ok(Some(value));
        }
        if let Some(value) = self.sh7604_dmac.read_u32(address) {
            return Ok(Some(value));
        }
        if let Some(value) = self.sh7604_bsc.read_u32(address) {
            return Ok(Some(value));
        }
        Ok(sh7604_a5_readback_u32(address))
    }

    fn read_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        let requested_address = address;
        let address = sh7604_external_address(address);
        if let Some(offset) = self.fast_ram_offset(address, 1) {
            return Ok(self.ram.bytes()[offset]);
        }
        if let Some(bytes) = self.fast_program_operand(address, 1) {
            return Ok(bytes[0]);
        }
        self.sync_deferred_clocked_time();
        if let Some(bytes) = self.scsi_cd_access(address, 1, None) {
            return Ok(u8::from_be_bytes(
                bytes[..1].try_into().expect("scsi width"),
            ));
        }
        if let Some(error) =
            self.trace_scsi_read(requested_address, address, Cps3BusAccessWidth::Byte)
        {
            return Err(error);
        }
        if graphics_flash_contains(address, 1, 0) {
            return self
                .read_graphics_flash_bytes::<1>(requested_address, address)
                .map(|bytes| bytes[0]);
        }
        if unselected_ppu_bus_contains(address, 1, 0) {
            self.unselected_ppu_bus
                .record_read(address, Cps3BusAccessWidth::Byte);
            return Ok(0);
        }
        if unselected_io_bus_contains(address, 1, 0) {
            self.unselected_io_bus
                .record_read(address, Cps3BusAccessWidth::Byte);
            return Ok(0);
        }
        if unselected_0515_bus_contains(address, 1, 0) {
            self.unselected_0515_bus
                .record_read(address, Cps3BusAccessWidth::Byte);
            return Ok(0);
        }
        if address == CPS3_SCORE_SCREEN_OBSERVED_UNSELECTED_READ_ADDRESS {
            self.observed_score_screen_read_bus
                .record_read(address, Cps3BusAccessWidth::Byte);
            return Ok(0);
        }
        if let Some(value) = self.eeprom.read_u8(address) {
            return Ok(value);
        }
        if self.irq_acks.contains_u8(address) {
            return Ok(0);
        }
        if let Some(value) = self.score_screen.read_u8(address) {
            return Ok(value);
        }
        if let Some(value) = self.io.read_u8(address) {
            return Ok(value);
        }
        if let Some(value) = self.sound.read_u8(address) {
            return Ok(value);
        }
        if let Some(value) = self.ppu.read_u8(address) {
            return Ok(value);
        }
        if let Some(value) = self.sh7604_intc.read_u8(address) {
            return Ok(value);
        }
        if address == CPS3_SH7604_CCR_ADDRESS {
            return Ok(self.sh7604_ccr.read_u8());
        }
        if let Some(lane) = sh7604_wtcnt_byte_lane(address) {
            return Ok(self.sh7604_wtcnt.read_u8(lane));
        }
        if let Some(value) = self.sh7604_frt.read_u8(address) {
            return Ok(value);
        }
        if let Some(lane) = sh7604_fmr_sbycr_byte_lane(address) {
            return Ok(self.sh7604_fmr_sbycr.read_u8(lane));
        }
        if let Some(value) = self.sh7604_dmac.read_u8(address) {
            return Ok(value);
        }
        if let Some(value) = self.sh7604_bsc.read_u8(address) {
            return Ok(value);
        }
        if let Some(value) = self.sh7604_startup_handshake.read_u8(address) {
            return Ok(value);
        }
        if let Some(value) = sh7604_a5_readback_u8(address) {
            return Ok(value);
        }
        if let Some(value) = self
            .cache_ram
            .as_ref()
            .and_then(|cache_ram| cache_ram.read_data_u8(address))
        {
            return Ok(value);
        }
        if let Some(value) = self.program_views.read_main_cpu_operand_u8(address) {
            return Ok(value);
        }
        if let Some(value) = self.fram.byte_at(address) {
            return Ok(value);
        }
        self.ram.byte_at(address).ok_or_else(|| {
            self.unmapped_address_error(
                requested_address,
                address,
                Cps3BusAccessWidth::Byte,
                Cps3UnmappedBusAccessDirection::Read,
            )
        })
    }

    fn locked_test_and_set_u8(&mut self, address: u32) -> Result<u8, Self::Error> {
        // `&mut self` is this research board's exclusive main-CPU bus capability: it prevents a
        // second scheduler or bus-master operation from interleaving the two device actions.
        // Individual devices retain their existing read/write behavior, while TAS itself exposes
        // one indivisible CPU transaction to the rest of this foundation.
        let previous = Sh2Bus::read_u8(self, address)?;
        Sh2Bus::write_u8(self, address, previous | 0x80)?;
        Ok(previous)
    }

    fn write_u8(&mut self, address: u32, value: u8) -> Result<(), Self::Error> {
        let requested_address = address;
        let address = sh7604_external_address(address);
        if let Some(offset) = self.fast_ram_offset(address, 1) {
            self.write_ram_fast(offset, address, &[value]);
            return Ok(());
        }
        self.sync_deferred_clocked_time();
        if self.scsi_cd_access(address, 1, Some(&[value])).is_some() {
            return Ok(());
        }
        if let Some(error) = self.trace_scsi_write(
            requested_address,
            address,
            Cps3BusAccessWidth::Byte,
            &[value],
        ) {
            return Err(error);
        }
        if self
            .program_views
            .physical_boot_flash_contains_span(address, 1)
        {
            self.boot_rom_writes
                .record_write(address, Cps3BusAccessWidth::Byte);
            return Ok(());
        }
        if self.program_views.program_flash_contains_span(address, 1) {
            return self
                .program_views
                .write_program_flash_transaction(address, &[value])
                .map_err(|_| Cps3BusError::ProgramFlashWriteRejected {
                    address: requested_address,
                    byte_len: 1,
                });
        }
        if self.program_views.contains_data_address(address) {
            return Err(Cps3BusError::ProgramWrite {
                address: requested_address,
            });
        }
        if graphics_flash_contains(address, 1, 0) {
            let bank = self.ppu.state().graphics_flash_bank();
            return self
                .program_views
                .write_graphics_flash_transaction(bank, address, &[value])
                .map_err(|error| map_graphics_flash_write_error(requested_address, error));
        }
        if boot_programming_strobe_contains(address, 1) {
            return Ok(());
        }
        if unselected_ppu_bus_contains(address, 1, 0) {
            self.unselected_ppu_bus
                .record_write(address, Cps3BusAccessWidth::Byte);
            return Ok(());
        }
        if unselected_io_bus_contains(address, 1, 0) {
            self.unselected_io_bus
                .record_write(address, Cps3BusAccessWidth::Byte);
            return Ok(());
        }
        if unselected_0515_bus_contains(address, 1, 0) {
            self.unselected_0515_bus
                .record_write(address, Cps3BusAccessWidth::Byte);
            return Ok(());
        }
        if self.eeprom.write_u8(address, value) {
            return Ok(());
        }
        if let Some(line) = self.irq_acks.acknowledge_u8(address) {
            self.irq_lines.clear(line);
            return Ok(());
        }
        if self.score_screen.write_u8(address, value) {
            return Ok(());
        }
        if self.io.write_u8(address, value) {
            return Ok(());
        }
        if self.sound.write_u8(address, value) {
            return Ok(());
        }
        let ppu_write = self.ppu.write_u8(address, value);
        if self.finish_ppu_write(ppu_write)? {
            return Ok(());
        }
        if self.sh7604_intc.write_u8(address, value) {
            return Ok(());
        }
        if address == CPS3_SH7604_CCR_ADDRESS {
            self.sh7604_ccr.write_u8(value);
            self.code_epoch_extra = self.code_epoch_extra.wrapping_add(1);
            return Ok(());
        }
        if let Some(lane) = sh7604_wtcnt_byte_lane(address) {
            self.sh7604_wtcnt.write_u8(lane, value);
            return Ok(());
        }
        if self.sh7604_frt.write_u8(address, value) {
            return Ok(());
        }
        if let Some(lane) = sh7604_fmr_sbycr_byte_lane(address) {
            self.sh7604_fmr_sbycr.write_u8(lane, value);
            return Ok(());
        }
        if self.sh7604_startup_handshake.write_u8(address, value) {
            return Ok(());
        }
        let dmac_write = self.sh7604_dmac.write_u8(address, value);
        if self.finish_dmac_write(dmac_write)? {
            return Ok(());
        }
        if self.sh7604_bsc.write_u8(address, value) {
            return Ok(());
        }
        if sh7604_a5_readback_u8(address).is_some() {
            return Ok(());
        }
        if self
            .cache_ram
            .as_mut()
            .is_some_and(|cache_ram| cache_ram.write_data_u8(address, value))
        {
            return Ok(());
        }
        if self.fram.write_byte(address, value) {
            return Ok(());
        }
        if self.ram.write_byte(address, value) {
            self.note_work_ram_watch_write(address, value, Cps3WorkRamWatchSource::Cpu);
            return Ok(());
        }
        Err(self.unmapped_address_error(
            requested_address,
            address,
            Cps3BusAccessWidth::Byte,
            Cps3UnmappedBusAccessDirection::Write,
        ))
    }

    fn write_u16(
        &mut self,
        address: u32,
        value: u16,
        endianness: Sh2Endianness,
    ) -> Result<bool, Self::Error> {
        let requested_address = address;
        let address = sh7604_external_address(address);
        if let Some(offset) = self.fast_ram_offset(address, 2) {
            let bytes = match endianness {
                Sh2Endianness::Big => value.to_be_bytes(),
                Sh2Endianness::Little => value.to_le_bytes(),
            };
            self.write_ram_fast(offset, address, &bytes);
            return Ok(true);
        }
        self.sync_deferred_clocked_time();
        let bytes = match endianness {
            Sh2Endianness::Big => value.to_be_bytes(),
            Sh2Endianness::Little => value.to_le_bytes(),
        };
        if self
            .scsi_cd_access(address, bytes.len(), Some(&bytes))
            .is_some()
        {
            return Ok(true);
        }
        if let Some(error) =
            self.trace_scsi_write(requested_address, address, Cps3BusAccessWidth::Word, &bytes)
        {
            return Err(error);
        }
        if self
            .program_views
            .physical_boot_flash_contains_span(address, 2)
        {
            self.boot_rom_writes
                .record_write(address, Cps3BusAccessWidth::Word);
            return Ok(true);
        }
        if self.program_views.program_flash_contains_span(address, 2) {
            self.program_views
                .write_program_flash_transaction(address, &bytes)
                .map_err(|_| Cps3BusError::ProgramFlashWriteRejected {
                    address: requested_address,
                    byte_len: 2,
                })?;
            return Ok(true);
        }
        if self.program_views.data_mapping_intersects_span(address, 2) {
            return Err(Cps3BusError::ProgramWrite {
                address: requested_address,
            });
        }
        if graphics_flash_contains(address, 2, 1) {
            let bank = self.ppu.state().graphics_flash_bank();
            self.program_views
                .write_graphics_flash_transaction(bank, address, &bytes)
                .map_err(|error| map_graphics_flash_write_error(requested_address, error))?;
            return Ok(true);
        }
        if boot_programming_strobe_contains(address, 2) {
            return Ok(true);
        }
        if unselected_ppu_bus_contains(address, 2, 1) {
            self.unselected_ppu_bus
                .record_write(address, Cps3BusAccessWidth::Word);
            return Ok(true);
        }
        if unselected_io_bus_contains(address, 2, 1) {
            self.unselected_io_bus
                .record_write(address, Cps3BusAccessWidth::Word);
            return Ok(true);
        }
        if unselected_0515_bus_contains(address, 2, 1) {
            self.unselected_0515_bus
                .record_write(address, Cps3BusAccessWidth::Word);
            return Ok(true);
        }
        if self.eeprom.write_u16(address, value, endianness) {
            return Ok(true);
        }
        if let Some(line) = self.irq_acks.acknowledge_u16(address) {
            self.irq_lines.clear(line);
            return Ok(true);
        }
        if self.score_screen.write_u16(address, bytes) {
            return Ok(true);
        }
        if self.io.write_u16(address, bytes) {
            return Ok(true);
        }
        if self.sound.write_u16(address, bytes) {
            return Ok(true);
        }
        let ppu_write = self.ppu.write_u16(address, bytes);
        if self.finish_ppu_write(ppu_write)? {
            return Ok(true);
        }
        if self.sh7604_intc.write_u16(address, value) {
            return Ok(true);
        }
        if address == CPS3_SH7604_CCR_ADDRESS {
            self.sh7604_ccr.write_u16(value);
            self.code_epoch_extra = self.code_epoch_extra.wrapping_add(1);
            return Ok(true);
        }
        if sh7604_wtcnt_is_word_address(address) {
            self.sh7604_wtcnt.write_u16(value);
            return Ok(true);
        }
        if self.sh7604_frt.write_u16(address, value) {
            return Ok(true);
        }
        if sh7604_fmr_sbycr_is_word_address(address) {
            self.sh7604_fmr_sbycr.write_u16(value);
            return Ok(true);
        }
        if self.sh7604_startup_handshake.write_u16(address, value) {
            return Ok(true);
        }
        let dmac_write = self.sh7604_dmac.write_u16(address, value);
        if self.finish_dmac_write(dmac_write)? {
            return Ok(true);
        }
        if self.sh7604_bsc.write_u16(address, value) {
            return Ok(true);
        }
        if sh7604_a5_readback_u16(address).is_some() {
            return Ok(true);
        }
        Ok(false)
    }

    fn write_u32(
        &mut self,
        address: u32,
        value: u32,
        endianness: Sh2Endianness,
    ) -> Result<bool, Self::Error> {
        let requested_address = address;
        let address = sh7604_external_address(address);
        if let Some(offset) = self.fast_ram_offset(address, 4) {
            let bytes = match endianness {
                Sh2Endianness::Big => value.to_be_bytes(),
                Sh2Endianness::Little => value.to_le_bytes(),
            };
            self.write_ram_fast(offset, address, &bytes);
            return Ok(true);
        }
        self.sync_deferred_clocked_time();
        let bytes = match endianness {
            Sh2Endianness::Big => value.to_be_bytes(),
            Sh2Endianness::Little => value.to_le_bytes(),
        };
        if self
            .scsi_cd_access(address, bytes.len(), Some(&bytes))
            .is_some()
        {
            return Ok(true);
        }
        if let Some(error) =
            self.trace_scsi_write(requested_address, address, Cps3BusAccessWidth::Long, &bytes)
        {
            return Err(error);
        }
        if address == CPS3_SH7604_INTC_ICR_ADDRESS {
            return Err(self.unmapped_address_error(
                requested_address,
                address,
                Cps3BusAccessWidth::Long,
                Cps3UnmappedBusAccessDirection::Write,
            ));
        }
        if self
            .program_views
            .physical_boot_flash_contains_span(address, 4)
        {
            self.boot_rom_writes
                .record_write(address, Cps3BusAccessWidth::Long);
            return Ok(true);
        }
        if self.program_views.program_flash_contains_span(address, 4) {
            self.program_views
                .write_program_flash_transaction(address, &bytes)
                .map_err(|_| Cps3BusError::ProgramFlashWriteRejected {
                    address: requested_address,
                    byte_len: 4,
                })?;
            return Ok(true);
        }
        if self.program_views.data_mapping_intersects_span(address, 4) {
            return Err(Cps3BusError::ProgramWrite {
                address: requested_address,
            });
        }
        if graphics_flash_contains(address, 4, 3) {
            let bank = self.ppu.state().graphics_flash_bank();
            self.program_views
                .write_graphics_flash_transaction(bank, address, &bytes)
                .map_err(|error| map_graphics_flash_write_error(requested_address, error))?;
            return Ok(true);
        }
        if boot_programming_strobe_contains(address, 4) {
            return Ok(true);
        }
        if unselected_ppu_bus_contains(address, 4, 3) {
            self.unselected_ppu_bus
                .record_write(address, Cps3BusAccessWidth::Long);
            return Ok(true);
        }
        if unselected_io_bus_contains(address, 4, 3) {
            self.unselected_io_bus
                .record_write(address, Cps3BusAccessWidth::Long);
            return Ok(true);
        }
        if unselected_0515_bus_contains(address, 4, 3) {
            self.unselected_0515_bus
                .record_write(address, Cps3BusAccessWidth::Long);
            return Ok(true);
        }
        if self.eeprom.write_u32(address, value, endianness) {
            return Ok(true);
        }
        if let Some(line) = self.irq_acks.acknowledge_u32(address) {
            self.irq_lines.clear(line);
            return Ok(true);
        }
        if self.score_screen.write_u32(address, bytes) {
            return Ok(true);
        }
        if self.sound.write_u32(address, bytes) {
            return Ok(true);
        }
        let ppu_write = self.ppu.write_u32(address, bytes);
        if self.finish_ppu_write(ppu_write)? {
            return Ok(true);
        }
        let dmac_write = self.sh7604_dmac.write_u32(address, value);
        if self.finish_dmac_write(dmac_write)? {
            return Ok(true);
        }
        if self.sh7604_bsc.write_u32(address, value) {
            return Ok(true);
        }
        if sh7604_a5_readback_u32(address).is_some() {
            return Ok(true);
        }
        Ok(false)
    }
}

fn dmac_discards_boot_open_bus_longword(destination_address: u32, byte_len: usize) -> bool {
    if byte_len == 4 && CPS3_BOOT_DMA_DISCARDED_LONGWORD_DESTINATIONS.contains(&destination_address)
    {
        return true;
    }
    let Ok(byte_len) = u32::try_from(byte_len) else {
        return false;
    };
    let Some(end) = destination_address.checked_add(byte_len) else {
        return false;
    };
    destination_address < CPS3_BOOT_DMA_DISCARDED_PROGRAMMING_STROBE_END_EXCLUSIVE
        && end > CPS3_BOOT_DMA_DISCARDED_PROGRAMMING_STROBE_BASE
}

fn map_graphics_flash_write_error(
    requested_address: u32,
    error: crate::graphics_flash::Cps3GraphicsFlashError,
) -> Cps3BusError {
    match error {
        crate::graphics_flash::Cps3GraphicsFlashError::BankUnmapped {
            graphics_flash_bank,
            ..
        } => Cps3BusError::GraphicsFlashSourceUnmapped {
            address: requested_address,
            graphics_flash_bank,
        },
        _ => Cps3BusError::GraphicsFlashWriteUnsupported {
            address: requested_address,
        },
    }
}

fn graphics_flash_contains(address: u32, byte_len: usize, alignment_mask: u32) -> bool {
    if address & alignment_mask != 0 {
        return false;
    }
    let Ok(byte_len) = u32::try_from(byte_len) else {
        return false;
    };
    let Some(end) = address.checked_add(byte_len) else {
        return false;
    };
    CPS3_GRAPHICS_FLASH_BASE_ADDRESS <= address && end <= CPS3_GRAPHICS_FLASH_END_EXCLUSIVE_ADDRESS
}

fn boot_programming_strobe_contains(address: u32, byte_len: usize) -> bool {
    let Ok(byte_len) = u32::try_from(byte_len) else {
        return false;
    };
    let Some(end) = address.checked_add(byte_len) else {
        return false;
    };
    address < CPS3_BOOT_DMA_DISCARDED_PROGRAMMING_STROBE_END_EXCLUSIVE
        && end > CPS3_BOOT_DMA_DISCARDED_PROGRAMMING_STROBE_BASE
}

fn unselected_ppu_bus_contains(address: u32, byte_len: usize, alignment_mask: u32) -> bool {
    if address & alignment_mask != 0 {
        return false;
    }
    let Ok(byte_len) = u32::try_from(byte_len) else {
        return false;
    };
    let Some(end) = address.checked_add(byte_len) else {
        return false;
    };
    CPS3_UNSELECTED_PPU_BUS_BASE_ADDRESS <= address
        && end <= CPS3_UNSELECTED_PPU_BUS_END_EXCLUSIVE_ADDRESS
}

fn unselected_io_bus_contains(address: u32, byte_len: usize, alignment_mask: u32) -> bool {
    if address & alignment_mask != 0 {
        return false;
    }
    let Ok(byte_len) = u32::try_from(byte_len) else {
        return false;
    };
    let Some(end) = address.checked_add(byte_len) else {
        return false;
    };
    CPS3_UNSELECTED_IO_BUS_BASE_ADDRESS <= address
        && end <= CPS3_UNSELECTED_IO_BUS_END_EXCLUSIVE_ADDRESS
}

fn unselected_0515_bus_contains(address: u32, byte_len: usize, alignment_mask: u32) -> bool {
    if address & alignment_mask != 0 {
        return false;
    }
    let Ok(byte_len) = u32::try_from(byte_len) else {
        return false;
    };
    let Some(end) = address.checked_add(byte_len) else {
        return false;
    };
    CPS3_UNSELECTED_0515_BUS_BASE_ADDRESS <= address
        && end <= CPS3_UNSELECTED_0515_BUS_END_EXCLUSIVE_ADDRESS
}

fn dmac_plan_boundary(error: Cps3Sh7604DmacPlanError) -> Cps3DmacTransferBoundary {
    match error {
        Cps3Sh7604DmacPlanError::InvalidSourceAddressMode { mode } => {
            Cps3DmacTransferBoundary::InvalidSourceAddressMode { mode }
        }
        Cps3Sh7604DmacPlanError::InvalidDestinationAddressMode { mode } => {
            Cps3DmacTransferBoundary::InvalidDestinationAddressMode { mode }
        }
        Cps3Sh7604DmacPlanError::TransferExceedsSynchronousLimit {
            requested_byte_len,
            max_byte_len,
        } => Cps3DmacTransferBoundary::TransferExceedsSynchronousLimit {
            requested_byte_len,
            max_byte_len,
        },
    }
}

fn dmac_transfer_unsupported(
    request: Cps3Sh7604DmacTransferRequest,
    boundary: Cps3DmacTransferBoundary,
) -> Cps3BusError {
    Cps3BusError::DmacTransferUnsupported {
        channel: request.channel,
        source_address: request.source_address,
        destination_address: request.destination_address,
        transfer_count: request.transfer_count,
        channel_control: request.channel_control,
        dma_operation: request.dma_operation,
        boundary,
    }
}

/// A failed assembly of the minimal CPS-3 main CPU bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cps3MainCpuBusError {
    FramInitialization {
        source: Cps3MemoryMapError,
    },
    DataAndRamOverlap {
        mapping: Cps3RawDataMapping,
        ram_base_address: u32,
        ram_byte_len: usize,
    },
}

impl fmt::Display for Cps3MainCpuBusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FramInitialization { source } => {
                write!(
                    formatter,
                    "could not initialize the fixed CPS-3 FRAM aperture: {source}"
                )
            }
            Self::DataAndRamOverlap {
                mapping,
                ram_base_address,
                ram_byte_len,
            } => write!(
                formatter,
                "CPS-3 raw {} mapping at {:#010x} overlaps RAM at {ram_base_address:#010x} ({ram_byte_len} bytes)",
                mapping.source, mapping.base_address,
            ),
        }
    }
}

impl std::error::Error for Cps3MainCpuBusError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::FramInitialization { source } => Some(source),
            Self::DataAndRamOverlap { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cps3BootRomWriteState, Cps3BusAccessWidth};

    #[test]
    fn boot_rom_write_diagnostics_saturate_and_retain_the_latest_access() {
        let mut state = Cps3BootRomWriteState {
            write_count: u32::MAX,
            last_write: None,
        };

        state.record_write(0x20, Cps3BusAccessWidth::Long);

        assert_eq!(state.write_count(), u32::MAX);
        let last_write = state.last_write().expect("the latest write is retained");
        assert_eq!(last_write.address(), 0x20);
        assert_eq!(last_write.width(), Cps3BusAccessWidth::Long);
    }
}

#[cfg(test)]
mod fast_path_tests;
